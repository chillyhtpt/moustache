//! WASAPI process loopback (Windows 10 2004+) that excludes Moustache's own process tree.
//!
//! The capture thread initializes COM (MTA), activates the virtual
//! `VAD\Process_Loopback` device with `ActivateAudioInterfaceAsync`, opens an
//! event-driven shared-mode `IAudioClient` in 48 kHz stereo 16-bit PCM (process
//! loopback has no mix format) and reads `IAudioCaptureClient` packets until the
//! stop flag is set. Samples are resampled to 16 kHz mono and pushed into the
//! SPSC ring that the meeting worker drains.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVE_FORMAT_PCM, WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{
    BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemAlloc,
    CoUninitialize,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{HRESULT, IUnknown, Interface, Ref, implement};

use super::{SilenceClock, decode_pcm16_bytes_to_f32, fallback_on_process_loopback_error};
use crate::{AudioError, RingProducer, StreamingResampler};

const LOOPBACK_RATE: u32 = 48_000;
const LOOPBACK_CHANNELS: u16 = 2;
const BITS_PER_SAMPLE: u16 = 16;
/// Shared-mode buffer duration in 100 ns units (100 ms).
const BUFFER_DURATION_HNS: i64 = 1_000_000;
/// Event wait timeout. A timeout still runs the silence clock.
const WAIT_TIMEOUT_MS: u32 = 20;
/// Maximum time to wait for `ActivateAudioInterfaceAsync` to complete.
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(5);
/// Allowed delay behind wall clock before the thread inserts zero frames.
const SILENCE_SLACK: Duration = Duration::from_millis(60);

/// Spawns the loopback capture thread and waits until the stream has started.
///
/// On success the thread runs until `stop` is set, then stops the client, closes
/// the event handle and uninitializes COM before it exits.
pub(crate) fn spawn_process_loopback(
    prod: RingProducer,
    stop: Arc<AtomicBool>,
) -> Result<JoinHandle<()>, AudioError> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), AudioError>>();
    let handle = std::thread::Builder::new()
        .name("moustache-meeting-loopback".into())
        .spawn(move || loopback_thread(prod, stop, ready_tx))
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
        run_capture(prod, &stop, &ready);
    }));
    if res.is_err() {
        tracing::error!("wasapi loopback thread panicked; caught at thread boundary");
        let _ = ready.send(Err(AudioError::StreamOpen(
            "system audio capture encountered an unexpected error".into(),
        )));
    }
    // Every COM object of `run_capture` is dropped here, before `_com`.
}

fn run_capture(mut prod: RingProducer, stop: &AtomicBool, ready: &Sender<Result<(), AudioError>>) {
    let opened = match open_client() {
        Ok(opened) => opened,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    let (client, capture, event) = opened;
    let mut resampler = match StreamingResampler::new(LOOPBACK_RATE, usize::from(LOOPBACK_CHANNELS))
    {
        Ok(r) => r,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };

    // SAFETY: the client is initialized and has an event handle.
    if let Err(err) = unsafe { client.Start() } {
        let _ = ready.send(Err(win_err("IAudioClient::Start", &err)));
        return;
    }
    let _ = ready.send(Ok(()));
    tracing::info!("process loopback capture started (excluding own process tree)");

    let started = Instant::now();
    let mut clock = SilenceClock::new(LOOPBACK_RATE, SILENCE_SLACK);
    let mut interleaved: Vec<f32> = Vec::with_capacity(48_000);
    let mut out_16k: Vec<f32> = Vec::with_capacity(16_000);
    let mut overflow_warned = false;

    while !stop.load(Ordering::Acquire) {
        // SAFETY: valid event handle owned by `event`.
        let _ = unsafe { WaitForSingleObject(event.0, WAIT_TIMEOUT_MS) };
        interleaved.clear();
        if let Err(err) = read_packets(&capture, &mut interleaved, &mut clock) {
            tracing::warn!("process loopback read failed, stopping loopback: {err}");
            break;
        }
        let zero_frames = clock.zero_frames_due(started.elapsed());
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

    // SAFETY: the client was started above.
    if let Err(err) = unsafe { client.Stop() } {
        tracing::warn!("process loopback stop failed: {err}");
    }
    drop(capture);
    drop(client);
    drop(event);
    tracing::info!("process loopback capture stopped");
}

/// Drains every pending packet into `interleaved` (48 kHz stereo `f32`).
fn read_packets(
    capture: &IAudioCaptureClient,
    interleaved: &mut Vec<f32>,
    clock: &mut SilenceClock,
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
        } else {
            // SAFETY: WASAPI guarantees `frames * nBlockAlign` readable bytes until `ReleaseBuffer`.
            // Decode via unaligned byte pairs so odd driver alignments can never cause UB.
            let raw = unsafe { std::slice::from_raw_parts(data, byte_len) };
            decode_pcm16_bytes_to_f32(raw, interleaved);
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
) -> Result<(IAudioCaptureClient, EventGuard), AudioError> {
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
    tracing::info!("wasapi loopback: IAudioClient::Initialize (48kHz stereo PCM16)");
    // SAFETY: `format` outlives the call; process loopback must NOT call `GetMixFormat`.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            BUFFER_DURATION_HNS,
            0,
            &format,
            None,
        )
    }
    .map_err(|e| win_err("IAudioClient::Initialize", &e))?;

    // SAFETY: auto-reset unnamed event, closed by `EventGuard`.
    let event = unsafe { CreateEventW(None, false, false, None) }
        .map(EventGuard)
        .map_err(|e| win_err("CreateEventW", &e))?;
    // SAFETY: initialized client in event-callback mode, valid handle.
    unsafe { client.SetEventHandle(event.0) }
        .map_err(|e| win_err("IAudioClient::SetEventHandle", &e))?;
    // SAFETY: initialized client.
    let capture: IAudioCaptureClient =
        unsafe { client.GetService() }.map_err(|e| win_err("IAudioClient::GetService", &e))?;
    Ok((capture, event))
}

fn open_client() -> Result<(IAudioClient, IAudioCaptureClient, EventGuard), AudioError> {
    let (client, used_fallback) = fallback_on_process_loopback_error(
        activate_process_loopback_client(),
        activate_default_render_loopback_client,
    )?;

    match initialize_loopback_client(&client) {
        Ok((capture, event)) => Ok((client, capture, event)),
        Err(err) if !used_fallback => {
            tracing::warn!(
                error = %err,
                "process loopback Initialize failed; retrying default render endpoint loopback"
            );
            let fallback_client = activate_default_render_loopback_client()?;
            let (capture, event) = initialize_loopback_client(&fallback_client)?;
            Ok((fallback_client, capture, event))
        }
        Err(err) => Err(err),
    }
}

fn activate_default_render_loopback_client() -> Result<IAudioClient, AudioError> {
    tracing::info!("wasapi loopback: activating default render endpoint loopback fallback");
    // SAFETY: COM MTA is initialized on this thread.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| win_err("CoCreateInstance(MMDeviceEnumerator)", &e))?;
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .map_err(|e| win_err("GetDefaultAudioEndpoint(eRender)", &e))?;
    let mut raw: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe { device.Activate(CLSCTX_ALL.0, &IAudioClient::IID, Some(&mut raw)) }
        .map_err(|e| win_err("IMMDevice::Activate(IAudioClient)", &e))?;
    if raw.is_null() {
        return Err(AudioError::StreamOpen(
            "system audio capture: IMMDevice::Activate returned NULL".into(),
        ));
    }
    // SAFETY: `Activate` succeeded and wrote an owned `IAudioClient` interface pointer into `raw`.
    Ok(unsafe { IAudioClient::from_raw(raw) })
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
