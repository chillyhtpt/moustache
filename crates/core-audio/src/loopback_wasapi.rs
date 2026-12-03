//! WASAPI endpoint loopback for online calls (Windows).
//!
//! The capture thread opens a shared-mode `IAudioClient` with
//! `AUDCLNT_STREAMFLAGS_LOOPBACK` on the default render endpoint for the
//! communications role (`eCommunications`), and falls back to `eConsole`. This
//! captures every app on that endpoint, including Microsoft Teams (`ms-teams.exe`
//! and its WebView2 helpers). The stream runs in 48 kHz stereo 16-bit PCM with
//! `AUTOCONVERTPCM`, so the format never changes and only the endpoint can change.
//!
//! Hot-swap: the thread rebinds to the default endpoint when WASAPI reports
//! `AUDCLNT_E_DEVICE_INVALIDATED` (or any read error), when the default render
//! device changes, and when the [`SilenceWatchdog`] reports the bound endpoint silent
//! while the other role has an active audio session. Output keeps flowing during
//! a rebind because the [`SilenceClock`] zero-fills the gap.
//!
//! Samples are resampled to 16 kHz mono and pushed into the SPSC ring that the
//! meeting worker drains.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AudioSessionStateActive, ERole, IAudioCaptureClient,
    IAudioClient, IAudioSessionControl, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCommunications,
    eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize, STGM_READ,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::core::Interface;

use super::{LoopbackTelemetry, SilenceClock, SilenceWatchdog, decode_pcm16_bytes_to_f32};
use crate::device_events::DeviceChangeSignal;
use crate::{AudioError, RingProducer, StreamingResampler};

const LOOPBACK_RATE: u32 = 48_000;
const LOOPBACK_CHANNELS: u16 = 2;
const BITS_PER_SAMPLE: u16 = 16;
/// Shared-mode buffer duration in 100 ns units (100 ms).
const BUFFER_DURATION_HNS: i64 = 1_000_000;
/// Event wait timeout. A timeout still runs the silence clock.
const WAIT_TIMEOUT_MS: u32 = 20;
/// Polling sleep interval when the client runs without an event handle.
const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Allowed delay behind wall clock before the thread inserts zero frames.
const SILENCE_SLACK: Duration = Duration::from_millis(60);
/// Silence window of 10 s before the bound endpoint is checked against the other role.
const SILENCE_WATCHDOG_WINDOW: Duration = Duration::from_secs(10);
/// Wait before retrying a failed endpoint rebind.
const REBIND_RETRY: Duration = Duration::from_millis(500);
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
    signal: Arc<DeviceChangeSignal>,
) -> Result<JoinHandle<()>, AudioError> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), AudioError>>();
    let handle = std::thread::Builder::new()
        .name("moustache-meeting-loopback".into())
        .spawn(move || loopback_thread(prod, stop, remote_segments, signal, ready_tx))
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

fn loopback_thread(
    prod: RingProducer,
    stop: Arc<AtomicBool>,
    remote_segments: Arc<AtomicU64>,
    signal: Arc<DeviceChangeSignal>,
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
        run_capture(prod, &stop, &remote_segments, &signal, &ready);
    }));
    if res.is_err() {
        tracing::error!("wasapi loopback thread panicked; caught at thread boundary");
        let _ = ready.send(Err(AudioError::StreamOpen(
            "system audio capture encountered an unexpected error".into(),
        )));
    }
    // Every COM object of `run_capture` is dropped here, before `_com`.
}

/// One started loopback client bound to a render endpoint.
struct BoundLoopback {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    event: Option<EventGuard>,
    role: ERole,
    device_id: Option<String>,
    device_name: String,
}

impl BoundLoopback {
    fn stop(&self) {
        // SAFETY: the client was started by `open_render_loopback`.
        let _ = unsafe { self.client.Stop() };
    }
}

impl Drop for BoundLoopback {
    fn drop(&mut self) {
        self.stop();
    }
}

fn role_name(role: ERole) -> &'static str {
    if role == eCommunications {
        "communications"
    } else {
        "console"
    }
}

fn other_role(role: ERole) -> ERole {
    if role == eCommunications {
        eConsole
    } else {
        eCommunications
    }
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
        .and_then(|mut prop: PROPVARIANT| {
            let name = unsafe {
                let inner = &*prop.Anonymous.Anonymous;
                if inner.vt == VT_LPWSTR && !inner.Anonymous.pwszVal.is_null() {
                    inner.Anonymous.pwszVal.to_string().ok()
                } else {
                    None
                }
            };
            // SAFETY: `prop` is a valid PROPVARIANT owned here; clearing releases its memory.
            unsafe {
                let _ = PropVariantClear(&mut prop);
            }
            name
        })
        .unwrap_or_else(|| "(unknown)".to_owned());
    (id, name)
}

fn default_render_device(role: ERole) -> Result<IMMDevice, AudioError> {
    // SAFETY: COM MTA is initialized on this thread.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| win_err("CoCreateInstance(MMDeviceEnumerator)", &e))?;
    unsafe { enumerator.GetDefaultAudioEndpoint(eRender, role) }
        .map_err(|e| win_err("GetDefaultAudioEndpoint(eRender)", &e))
}

/// Opens and starts a loopback client on the default render endpoint for `role`.
fn open_render_loopback(role: ERole) -> Result<BoundLoopback, AudioError> {
    let device = default_render_device(role)?;
    let (device_id, device_name) = read_device_id_and_name(&device);
    tracing::info!(
        role = role_name(role),
        device = %device_name,
        "wasapi loopback: activating render endpoint loopback"
    );
    // SAFETY: COM MTA is initialized on this thread.
    let client = unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None) }
        .map_err(|e| win_err("IMMDevice::Activate(IAudioClient)", &e))?;
    let (capture, event) = match initialize_loopback_client(&client, true) {
        Ok(v) => v,
        Err(err) => {
            tracing::warn!(error = %err, "loopback Initialize with event callback failed; polling");
            initialize_loopback_client(&client, false)?
        }
    };
    // SAFETY: the client is initialized and not yet started.
    unsafe { client.Start() }.map_err(|e| win_err("IAudioClient::Start", &e))?;
    Ok(BoundLoopback {
        client,
        capture,
        event,
        role,
        device_id,
        device_name,
    })
}

/// Communications role first (Teams and most calls), console role as fallback.
fn open_preferred_loopback() -> Result<BoundLoopback, AudioError> {
    match open_render_loopback(eCommunications) {
        Ok(bound) => Ok(bound),
        Err(err) => {
            tracing::warn!(error = %err, "eCommunications loopback unavailable; trying eConsole");
            open_render_loopback(eConsole)
        }
    }
}

/// True when `role`'s default render endpoint has an active audio session that
/// belongs to another process than Moustache.
fn role_has_active_session(role: ERole) -> bool {
    let Ok(device) = default_render_device(role) else {
        return false;
    };
    // SAFETY: COM MTA is initialized on this thread.
    let Ok(manager) = (unsafe { device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) })
    else {
        return false;
    };
    let Ok(sessions) = (unsafe { manager.GetSessionEnumerator() }) else {
        return false;
    };
    let Ok(count) = (unsafe { sessions.GetCount() }) else {
        return false;
    };
    let own_pid = std::process::id();
    (0..count).any(|i| {
        let Ok(control) = (unsafe { sessions.GetSession(i) }) else {
            return false;
        };
        let active = unsafe { control.GetState() }.is_ok_and(|st| st == AudioSessionStateActive);
        active && session_pid(&control).is_some_and(|pid| pid != own_pid)
    })
}

fn session_pid(control: &IAudioSessionControl) -> Option<u32> {
    let control2: IAudioSessionControl2 = control.cast().ok()?;
    unsafe { control2.GetProcessId() }.ok()
}

fn default_device_id(role: ERole) -> Option<String> {
    default_render_device(role)
        .ok()
        .map(|d| read_device_id_and_name(&d).0)
        .unwrap_or(None)
}

fn log_loopback_telemetry(
    phase: &str,
    bound: &BoundLoopback,
    telemetry: &LoopbackTelemetry,
    remote_segments: &AtomicU64,
) {
    tracing::info!(
        phase,
        loopback_mode = "endpoint_loopback",
        role = role_name(bound.role),
        device = %bound.device_name,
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
    signal: &DeviceChangeSignal,
    ready: &Sender<Result<(), AudioError>>,
) {
    let mut bound = match open_preferred_loopback() {
        Ok(b) => b,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    let mut resampler = match StreamingResampler::new(LOOPBACK_RATE, usize::from(LOOPBACK_CHANNELS))
    {
        Ok(r) => r,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    tracing::info!(
        role = role_name(bound.role),
        device = %bound.device_name,
        "loopback capture started"
    );

    let started = Instant::now();
    let mut next_telemetry_at = TELEMETRY_INITIAL_DELAY;
    let mut telemetry = LoopbackTelemetry::default();
    let mut watchdog =
        SilenceWatchdog::new(LOOPBACK_RATE, LOOPBACK_CHANNELS, SILENCE_WATCHDOG_WINDOW);
    let mut clock = SilenceClock::new(LOOPBACK_RATE, SILENCE_SLACK);
    let mut interleaved: Vec<f32> = Vec::with_capacity(48_000);
    let mut out_16k: Vec<f32> = Vec::with_capacity(16_000);
    let mut overflow_warned = false;
    // Set when the bound client failed; reads pause until `retry_at`.
    let mut broken = false;
    let mut retry_at = Instant::now();

    while !stop.load(Ordering::Acquire) {
        if let Some(ev) = bound.event.as_ref() {
            // SAFETY: valid event handle owned by `bound`.
            let _ = unsafe { WaitForSingleObject(ev.0, WAIT_TIMEOUT_MS) };
        } else {
            std::thread::sleep(POLL_INTERVAL);
        }
        interleaved.clear();

        let mut rebind_reason: Option<String> = None;
        // `None` rebinds to the preferred endpoint, `Some(role)` to that role only.
        let mut rebind_role: Option<ERole> = None;
        if broken {
            if Instant::now() >= retry_at {
                rebind_reason = Some("retrying after an endpoint error".into());
            }
        } else {
            match read_packets(&bound.capture, &mut interleaved, &mut clock, &mut telemetry) {
                Ok(()) => {}
                Err(err) => {
                    tracing::warn!("loopback read failed, rebinding endpoint: {err}");
                    broken = true;
                    rebind_reason = Some("device invalidated".into());
                }
            }
        }
        if signal.take_render_changed() {
            rebind_reason = Some("default render device changed".into());
            rebind_role = None;
        }

        let elapsed = started.elapsed();
        if elapsed >= next_telemetry_at {
            log_loopback_telemetry("periodic", &bound, &telemetry, remote_segments);
            next_telemetry_at += TELEMETRY_INTERVAL;
        }
        let zero_frames = clock.zero_frames_due(elapsed);
        if zero_frames > 0 {
            let zeros = usize::try_from(zero_frames)
                .unwrap_or(usize::MAX)
                .saturating_mul(usize::from(LOOPBACK_CHANNELS));
            interleaved.resize(interleaved.len().saturating_add(zeros), 0.0);
        }

        if !broken && rebind_reason.is_none() && watchdog.push(&interleaved) {
            let other = other_role(bound.role);
            if default_device_id(other) != bound.device_id && role_has_active_session(other) {
                rebind_reason = Some("bound endpoint silent while the other role is active".into());
                rebind_role = Some(other);
            } else {
                tracing::debug!("loopback endpoint silent; no other active session to switch to");
            }
        }

        if let Some(reason) = rebind_reason {
            let from = bound.device_name.clone();
            let opened = match rebind_role {
                Some(role) => open_render_loopback(role),
                None => open_preferred_loopback(),
            };
            match opened {
                Ok(next) => {
                    tracing::info!(
                        from = %from,
                        to = %next.device_name,
                        role = role_name(next.role),
                        reason = %reason,
                        "audio device hot-swap: loopback rebound"
                    );
                    bound = next;
                    broken = false;
                    watchdog.reset();
                }
                Err(err) => {
                    tracing::warn!(reason = %reason, "loopback rebind failed, retrying: {err}");
                    broken = true;
                    retry_at = Instant::now() + REBIND_RETRY;
                }
            }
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

    log_loopback_telemetry("stop", &bound, &telemetry, remote_segments);
    bound.stop();
    drop(bound);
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
    // SAFETY: `format` outlives the call; the loopback client must not call `GetMixFormat`.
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
