//! WASAPI process loopback (Windows 10 2004+) that excludes Moustache's own process tree.
//!
//! The capture thread initializes COM (MTA), activates the virtual
//! `VAD\Process_Loopback` device with `ActivateAudioInterfaceAsync`, opens an
//! event-driven shared-mode `IAudioClient` in 48 kHz stereo 16-bit PCM (process
//! loopback has no mix format) and reads `IAudioCaptureClient` packets until the
//! stop flag is set. Samples are resampled to 16 kHz mono and pushed into the
//! SPSC ring that the meeting worker drains.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync, ERole,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVE_FORMAT_PCM, WAVEFORMATEX, eCommunications,
    eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{
    BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemAlloc,
    CoTaskMemFree, CoUninitialize, STGM_READ,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::{VT_BLOB, VT_LPWSTR};
use windows::core::{HRESULT, IUnknown, Interface, Ref, implement};

use super::{
    LoopbackCaptureMode, LoopbackTelemetry, SilenceClock, SilenceWatchdog,
    decode_pcm16_bytes_to_f32, fallback_on_process_loopback_error,
};
use crate::{AudioError, RingProducer, StreamingResampler};

const LOOPBACK_RATE: u32 = 48_000;
const LOOPBACK_CHANNELS: u16 = 2;
const BITS_PER_SAMPLE: u16 = 16;
/// Shared-mode buffer duration in 100 ns units (100 ms).
const BUFFER_DURATION_HNS: i64 = 1_000_000;
/// Event wait timeout. A timeout still runs the silence clock.
const WAIT_TIMEOUT_MS: u32 = 20;
/// Polling sleep interval when endpoint loopback runs without an event handle.
const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Maximum time to wait for `ActivateAudioInterfaceAsync` to complete.
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(5);
/// Allowed delay behind wall clock before the thread inserts zero frames.
const SILENCE_SLACK: Duration = Duration::from_millis(60);
/// Watchdog window: if process loopback is 100% digital silence for this long, switch to endpoint loopback.
const SILENCE_WATCHDOG_WINDOW: Duration = Duration::from_secs(7);
const TELEMETRY_INITIAL_DELAY: Duration = Duration::from_secs(5);
const TELEMETRY_INTERVAL: Duration = Duration::from_secs(60);

/// Spawns the loopback capture thread and waits until the stream has started.
///
/// On success the thread runs until `stop` is set, then stops the client, closes
/// the event handle and uninitializes COM before it exits.
pub(crate) fn spawn_process_loopback(
    prod: RingProducer,
    stop: Arc<AtomicBool>,
    remote_segments: Arc<AtomicU64>,
) -> Result<JoinHandle<()>, AudioError> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), AudioError>>();
    let handle = std::thread::Builder::new()
        .name("moustache-meeting-loopback".into())
        .spawn(move || loopback_thread(prod, stop, remote_segments, ready_tx))
        .map_err(|e| AudioError::StreamOpen(format!("loopback thread spawn failed: {e}")))?;

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(handle),
        Ok(Err(err)) => {
            let _ = handle.join();
            Err(err)
        }
        Err(_) => {
            let _ = handle.join();
            Err(AudioError::StreamOpen(
                "loopback thread exited before start".into(),
            ))
        }
    }
}

fn win_err(context: &str, err: &windows::core::Error) -> AudioError {
    AudioError::StreamOpen(format!("system audio capture: {context}: {err}"))
}

/// Calls `CoUninitialize` when dropped. Declared before any COM object so it drops last.
struct ComGuard;

impl Drop for ComGuard {
    fn drop(&mut self) {
        // SAFETY: paired with the successful `CoInitializeEx` on this same thread.
        unsafe { CoUninitialize() };
    }
}

/// Closes the WASAPI event handle when dropped.
struct EventGuard(HANDLE);

impl Drop for EventGuard {
    fn drop(&mut self) {
        // SAFETY: the handle came from `CreateEventW` and is closed only here.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Frees a `PROPVARIANT` with `PropVariantClear` when dropped so any COM-heap
/// `CoTaskMemAlloc` blob is released cleanly without heap corruption.
struct ComPropVariant(PROPVARIANT);

impl Drop for ComPropVariant {
    fn drop(&mut self) {
        // SAFETY: `self.0` is initialized and any `VT_BLOB` pointer was allocated via `CoTaskMemAlloc`.
        unsafe {
            let _ = PropVariantClear(&mut self.0);
        }
    }
}

fn loopback_thread(
    prod: RingProducer,
    stop: Arc<AtomicBool>,
    remote_segments: Arc<AtomicU64>,
    ready: Sender<Result<(), AudioError>>,
) {
    tracing::info!("wasapi loopback: CoInitializeEx(COINIT_MULTITHREADED)");
    // SAFETY: COM init on this dedicated thread; undone by `ComGuard`.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if let Err(err) = hr.ok() {
        let _ = ready.send(Err(win_err("CoInitializeEx", &err)));
        return;
    }
    let _com = ComGuard;
    let res = catch_unwind(AssertUnwindSafe(|| {
        run_capture(prod, &stop, &remote_segments, &ready);
    }));
    if res.is_err() {
        tracing::error!("wasapi loopback thread panicked; caught at thread boundary");
        let _ = ready.send(Err(AudioError::StreamOpen(
            "system audio capture encountered an unexpected error".into(),
        )));
    }
    // Every COM object of `run_capture` is dropped here, before `_com`.
}

#[derive(Debug, Clone, Default)]
struct RenderEndpointsInfo {
    e_console_id: Option<String>,
    e_console_name: String,
    e_communications_id: Option<String>,
    e_communications_name: String,
}

fn read_device_id_and_name(device: &IMMDevice) -> (Option<String>, String) {
    let id = unsafe { device.GetId() }.ok().and_then(|pwstr| {
        let s = unsafe { pwstr.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(pwstr.0.cast())) };
        s
    });
    let name = unsafe { device.OpenPropertyStore(STGM_READ) }
        .ok()
        .and_then(|store| unsafe { store.GetValue(&PKEY_Device_FriendlyName) }.ok())
        .map(ComPropVariant)
        .and_then(|guard| unsafe {
            let inner = &*guard.0.Anonymous.Anonymous;
            if inner.vt == VT_LPWSTR && !inner.Anonymous.pwszVal.is_null() {
                inner.Anonymous.pwszVal.to_string().ok()
            } else {
                None
            }
        })
        .unwrap_or_else(|| "(unknown)".to_owned());
    (id, name)
}

fn inspect_render_endpoints() -> RenderEndpointsInfo {
    let Ok(enumerator) = (unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
    }) else {
        return RenderEndpointsInfo {
            e_console_name: "(unavailable)".into(),
            e_communications_name: "(unavailable)".into(),
            ..Default::default()
        };
    };
    let (e_console_id, e_console_name) =
        unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
            .map(|d| read_device_id_and_name(&d))
            .unwrap_or_else(|_| (None, "(none)".into()));
    let (e_communications_id, e_communications_name) =
        unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eCommunications) }
            .map(|d| read_device_id_and_name(&d))
            .unwrap_or_else(|_| (None, "(none)".into()));
    RenderEndpointsInfo {
        e_console_id,
        e_console_name,
        e_communications_id,
        e_communications_name,
    }
}

fn log_loopback_telemetry(
    phase: &str,
    mode: LoopbackCaptureMode,
    endpoints: &RenderEndpointsInfo,
    telemetry: &LoopbackTelemetry,
    remote_segments: &AtomicU64,
) {
    tracing::info!(
        phase,
        loopback_mode = mode.as_str(),
        e_console = %endpoints.e_console_name,
        e_communications = %endpoints.e_communications_name,
        total_packets = telemetry.total_packets,
        silent_pct = format_args!("{:.1}", telemetry.silent_percent()),
        peak_dbfs = format_args!("{:.1}", telemetry.peak_dbfs()),
        rms_dbfs = format_args!("{:.1}", telemetry.rms_dbfs()),
        remote_segments = remote_segments.load(Ordering::Relaxed),
        "loopback telemetry"
    );
}

fn run_capture(
    mut prod: RingProducer,
    stop: &AtomicBool,
    remote_segments: &AtomicU64,
    ready: &Sender<Result<(), AudioError>>,
) {
    let endpoints = inspect_render_endpoints();
    let opened = match open_client(&endpoints) {
        Ok(opened) => opened,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    let (mut client, mut capture, mut event, mut mode) = opened;
    let mut resampler = match StreamingResampler::new(LOOPBACK_RATE, usize::from(LOOPBACK_CHANNELS))
    {
        Ok(r) => r,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };

    // SAFETY: the client is initialized and has an event handle if in event mode.
    if let Err(err) = unsafe { client.Start() } {
        let _ = ready.send(Err(win_err("IAudioClient::Start", &err)));
        return;
    }
    let _ = ready.send(Ok(()));
    tracing::info!(
        loopback_mode = mode.as_str(),
        e_console = %endpoints.e_console_name,
        e_communications = %endpoints.e_communications_name,
        "loopback capture started"
    );

    let started = Instant::now();
    let mut next_telemetry_at = TELEMETRY_INITIAL_DELAY;
    let mut telemetry = LoopbackTelemetry::default();
    let mut watchdog = SilenceWatchdog::new(SILENCE_WATCHDOG_WINDOW);
    let mut clock = SilenceClock::new(LOOPBACK_RATE, SILENCE_SLACK);
    let mut interleaved: Vec<f32> = Vec::with_capacity(48_000);
    let mut out_16k: Vec<f32> = Vec::with_capacity(16_000);
    let mut overflow_warned = false;

    while !stop.load(Ordering::Acquire) {
        if let Some(ev) = event.as_ref() {
            // SAFETY: valid event handle owned by `ev`.
            let _ = unsafe { WaitForSingleObject(ev.0, WAIT_TIMEOUT_MS) };
        } else {
            std::thread::sleep(POLL_INTERVAL);
        }
        interleaved.clear();
        if let Err(err) = read_packets(&capture, &mut interleaved, &mut clock, &mut telemetry) {
            tracing::warn!("loopback read failed, stopping loopback: {err}");
            break;
        }
        let elapsed = started.elapsed();
        if watchdog.should_fallback(mode, elapsed, &telemetry) {
            tracing::warn!(
                e_console = %endpoints.e_console_name,
                e_communications = %endpoints.e_communications_name,
                total_packets = telemetry.total_packets,
                silent_pct = format_args!("{:.1}", telemetry.silent_percent()),
                peak_dbfs = format_args!("{:.1}", telemetry.peak_dbfs()),
                "VAD\\Process_Loopback yielded 100% digital silence; falling back to endpoint loopback"
            );
            match open_endpoint_loopback_client(&endpoints) {
                Ok((new_client, new_capture, target_name)) => {
                    if let Err(err) = unsafe { new_client.Start() } {
                        tracing::warn!("endpoint loopback fallback Start failed: {err}");
                    } else {
                        let _ = unsafe { client.Stop() };
                        drop(capture);
                        drop(client);
                        drop(event.take());
                        client = new_client;
                        capture = new_capture;
                        mode = LoopbackCaptureMode::EndpointLoopback;
                        tracing::info!(
                            target = %target_name,
                            "switched to endpoint loopback fallback"
                        );
                    }
                }
                Err(err) => {
                    tracing::warn!("endpoint loopback fallback unavailable: {err}");
                }
            }
        }
        if elapsed >= next_telemetry_at {
            log_loopback_telemetry("periodic", mode, &endpoints, &telemetry, remote_segments);
            next_telemetry_at += TELEMETRY_INTERVAL;
        }

        let zero_frames = clock.zero_frames_due(elapsed);
        if zero_frames > 0 {
            let zeros = usize::try_from(zero_frames)
                .unwrap_or(usize::MAX)
                .saturating_mul(usize::from(LOOPBACK_CHANNELS));
            interleaved.resize(interleaved.len().saturating_add(zeros), 0.0);
        }
        if interleaved.is_empty() {
            continue;
        }
        out_16k.clear();
        resampler.downmix_and_resample(&interleaved, &mut out_16k);
        let pushed = prod.push_mono_slice(&out_16k);
        if pushed < out_16k.len() {
            if !overflow_warned {
                tracing::warn!(
                    dropped = out_16k.len() - pushed,
                    "loopback ring full, meeting worker stalled; dropping loopback audio"
                );
                overflow_warned = true;
            }
        } else {
            overflow_warned = false;
        }
    }

    log_loopback_telemetry("stop", mode, &endpoints, &telemetry, remote_segments);
    // SAFETY: the client was started above.
    if let Err(err) = unsafe { client.Stop() } {
        tracing::warn!("loopback stop failed: {err}");
    }
    drop(capture);
    drop(client);
    drop(event);
    tracing::info!("loopback capture stopped");
}

/// Drains every pending packet into `interleaved` (48 kHz stereo `f32`).
fn read_packets(
    capture: &IAudioCaptureClient,
    interleaved: &mut Vec<f32>,
    clock: &mut SilenceClock,
    telemetry: &mut LoopbackTelemetry,
) -> windows::core::Result<()> {
    let channels = usize::from(LOOPBACK_CHANNELS);
    loop {
        // SAFETY: valid capture client of a started stream.
        let pending = unsafe { capture.GetNextPacketSize() }?;
        if pending == 0 {
            return Ok(());
        }
        let mut data: *mut u8 = std::ptr::null_mut();
        let mut frames: u32 = 0;
        let mut flags: u32 = 0;
        // SAFETY: out-pointers are valid locals; buffer released below.
        unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }?;
        let Some(byte_len) = (frames as usize)
            .checked_mul(channels)
            .and_then(|s| s.checked_mul(std::mem::size_of::<i16>()))
        else {
            let _ = unsafe { capture.ReleaseBuffer(frames) };
            return Ok(());
        };
        let silent = flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
        if silent || data.is_null() {
            // Keep clock time: a silent packet still covers `frames` frames.
            let samples = byte_len / std::mem::size_of::<i16>();
            interleaved.resize(interleaved.len().saturating_add(samples), 0.0);
            telemetry.record_packet(true, &[]);
        } else {
            // SAFETY: WASAPI guarantees `frames * nBlockAlign` readable bytes until `ReleaseBuffer`.
            // Decode via unaligned byte pairs so odd driver alignments can never cause UB.
            let raw = unsafe { std::slice::from_raw_parts(data, byte_len) };
            let start_idx = interleaved.len();
            decode_pcm16_bytes_to_f32(raw, interleaved);
            telemetry.record_packet(false, &interleaved[start_idx..]);
        }
        // SAFETY: releases exactly the frames obtained from `GetBuffer`.
        unsafe { capture.ReleaseBuffer(frames) }?;
        clock.record(u64::from(frames));
    }
}

/// Completion handler for `ActivateAudioInterfaceAsync`. Signals the waiting thread.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct ActivationHandler {
    done: Mutex<Option<Sender<()>>>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
    fn ActivateCompleted(
        &self,
        _operation: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        if let Some(tx) = self.done.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(());
        }
        Ok(())
    }
}

fn initialize_loopback_client(
    client: &IAudioClient,
    use_event_callback: bool,
) -> Result<(IAudioCaptureClient, Option<EventGuard>), AudioError> {
    let block_align = LOOPBACK_CHANNELS * BITS_PER_SAMPLE / 8;
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: LOOPBACK_CHANNELS,
        nSamplesPerSec: LOOPBACK_RATE,
        nAvgBytesPerSec: LOOPBACK_RATE * u32::from(block_align),
        nBlockAlign: block_align,
        wBitsPerSample: BITS_PER_SAMPLE,
        cbSize: 0,
    };
    let mut flags = AUDCLNT_STREAMFLAGS_LOOPBACK
        | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
        | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    if use_event_callback {
        flags |= AUDCLNT_STREAMFLAGS_EVENTCALLBACK;
    }
    tracing::info!(
        use_event_callback,
        "wasapi loopback: IAudioClient::Initialize (48kHz stereo PCM16)"
    );
    // SAFETY: `format` outlives the call; process loopback must NOT call `GetMixFormat`.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags,
            BUFFER_DURATION_HNS,
            0,
            &format,
            None,
        )
    }
    .map_err(|e| win_err("IAudioClient::Initialize", &e))?;

    let event = if use_event_callback {
        // SAFETY: auto-reset unnamed event, closed by `EventGuard`.
        let ev = unsafe { CreateEventW(None, false, false, None) }
            .map(EventGuard)
            .map_err(|e| win_err("CreateEventW", &e))?;
        // SAFETY: initialized client in event-callback mode, valid handle.
        unsafe { client.SetEventHandle(ev.0) }
            .map_err(|e| win_err("IAudioClient::SetEventHandle", &e))?;
        Some(ev)
    } else {
        None
    };
    // SAFETY: initialized client.
    let capture: IAudioCaptureClient =
        unsafe { client.GetService() }.map_err(|e| win_err("IAudioClient::GetService", &e))?;
    Ok((capture, event))
}

fn open_client(
    endpoints: &RenderEndpointsInfo,
) -> Result<
    (
        IAudioClient,
        IAudioCaptureClient,
        Option<EventGuard>,
        LoopbackCaptureMode,
    ),
    AudioError,
> {
    let (client, used_fallback) =
        fallback_on_process_loopback_error(activate_process_loopback_client(), || {
            activate_preferred_render_loopback_client(endpoints).map(|(c, _)| c)
        })?;

    if !used_fallback {
        match initialize_loopback_client(&client, true) {
            Ok((capture, event)) => {
                return Ok((client, capture, event, LoopbackCaptureMode::ProcessLoopback));
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "process loopback Initialize failed; retrying endpoint loopback"
                );
            }
        }
    }
    let (fallback_client, capture, _) = open_endpoint_loopback_client(endpoints)?;
    Ok((
        fallback_client,
        capture,
        None,
        LoopbackCaptureMode::EndpointLoopback,
    ))
}

fn open_endpoint_loopback_client(
    endpoints: &RenderEndpointsInfo,
) -> Result<(IAudioClient, IAudioCaptureClient, String), AudioError> {
    let (client, target_name) = activate_preferred_render_loopback_client(endpoints)?;
    let (capture, _) = initialize_loopback_client(&client, false)?;
    Ok((client, capture, target_name))
}

fn activate_render_role(role: ERole) -> Result<IAudioClient, AudioError> {
    // SAFETY: COM MTA is initialized on this thread.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| win_err("CoCreateInstance(MMDeviceEnumerator)", &e))?;
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, role) }
        .map_err(|e| win_err("GetDefaultAudioEndpoint(eRender)", &e))?;
    // SAFETY: COM MTA is initialized on this thread; `Activate::<IAudioClient>` requests `IAudioClient` directly.
    unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None) }
        .map_err(|e| win_err("IMMDevice::Activate(IAudioClient)", &e))
}

fn activate_preferred_render_loopback_client(
    endpoints: &RenderEndpointsInfo,
) -> Result<(IAudioClient, String), AudioError> {
    let use_comms = endpoints.e_communications_id.is_some()
        && endpoints.e_communications_id != endpoints.e_console_id;
    if use_comms {
        tracing::info!(
            device = %endpoints.e_communications_name,
            "wasapi loopback: activating eCommunications render endpoint loopback"
        );
        if let Ok(client) = activate_render_role(eCommunications) {
            return Ok((client, endpoints.e_communications_name.clone()));
        }
    }
    tracing::info!(
        device = %endpoints.e_console_name,
        "wasapi loopback: activating eConsole render endpoint loopback"
    );
    let client = activate_render_role(eConsole)?;
    Ok((client, endpoints.e_console_name.clone()))
}

fn activate_process_loopback_client() -> Result<IAudioClient, AudioError> {
    tracing::info!("wasapi loopback: activating VAD\\Process_Loopback");
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: std::process::id(),
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let blob_size = std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>();
    // SAFETY: allocate `AUDIOCLIENT_ACTIVATION_PARAMS` with `CoTaskMemAlloc` so `PropVariantClear`
    // (or COM marshaling) frees valid COM heap memory instead of a stack pointer (`0xc0000374`).
    let blob_ptr = unsafe { CoTaskMemAlloc(blob_size) };
    if blob_ptr.is_null() {
        return Err(AudioError::StreamOpen(
            "system audio capture: CoTaskMemAlloc failed".into(),
        ));
    }
    unsafe {
        std::ptr::write_bytes(blob_ptr, 0, blob_size);
        std::ptr::write(blob_ptr.cast::<AUDIOCLIENT_ACTIVATION_PARAMS>(), params);
    }

    let mut prop = PROPVARIANT::default();
    unsafe {
        let inner = &mut *prop.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB {
            cbSize: blob_size as u32,
            pBlobData: blob_ptr.cast::<u8>(),
        };
    }
    let prop_guard = ComPropVariant(prop);

    let (done_tx, done_rx) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = ActivationHandler {
        done: Mutex::new(Some(done_tx)),
    }
    .into();

    // SAFETY: `prop_guard` owns the COM-allocated `VT_BLOB` for the entire activation call.
    tracing::debug!("wasapi loopback: calling ActivateAudioInterfaceAsync");
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&raw const prop_guard.0),
            &handler,
        )
    }
    .map_err(|e| win_err("ActivateAudioInterfaceAsync", &e))?;

    done_rx
        .recv_timeout(ACTIVATION_TIMEOUT)
        .map_err(|_| AudioError::StreamOpen("system audio capture: activation timed out".into()))?;

    let mut activate_hr = HRESULT(0);
    let mut activated: Option<IUnknown> = None;
    // SAFETY: the operation completed; out-pointers are valid locals.
    unsafe { operation.GetActivateResult(&mut activate_hr, &mut activated) }
        .map_err(|e| win_err("GetActivateResult", &e))?;
    activate_hr
        .ok()
        .map_err(|e| win_err("process loopback activation", &e))?;
    tracing::info!("wasapi loopback: ActivateAudioInterfaceAsync succeeded");
    activated
        .ok_or_else(|| AudioError::StreamOpen("system audio capture: no interface".into()))?
        .cast::<IAudioClient>()
        .map_err(|e| win_err("cast to IAudioClient", &e))
}
