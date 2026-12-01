//! WASAPI process loopback (Windows 10 2004+) that excludes Moustache's own process tree.
//!
//! The capture thread initializes COM (MTA), activates the virtual
//! `VAD\Process_Loopback` device with `ActivateAudioInterfaceAsync`, opens an
//! event-driven shared-mode `IAudioClient` in 48 kHz stereo 16-bit PCM (process
//! loopback has no mix format) and reads `IAudioCaptureClient` packets until the
//! stop flag is set. Samples are resampled to 16 kHz mono and pushed into the
//! SPSC ring that the meeting worker drains.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVE_FORMAT_PCM, WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{BLOB, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{HRESULT, IUnknown, Interface, Ref, implement};

use super::SilenceClock;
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

fn loopback_thread(
    prod: RingProducer,
    stop: Arc<AtomicBool>,
    ready: Sender<Result<(), AudioError>>,
) {
    // SAFETY: COM init on this dedicated thread; undone by `ComGuard`.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if let Err(err) = hr.ok() {
        let _ = ready.send(Err(win_err("CoInitializeEx", &err)));
        return;
    }
    let _com = ComGuard;
    run_capture(prod, &stop, &ready);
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
        let samples = (frames as usize).saturating_mul(channels);
        let silent = flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
        if silent || data.is_null() {
            // Keep clock time: a silent packet still covers `frames` frames.
            interleaved.resize(interleaved.len().saturating_add(samples), 0.0);
        } else {
            // SAFETY: WASAPI guarantees `frames * nBlockAlign` readable bytes of the
            // requested 16-bit PCM format until `ReleaseBuffer`. The buffer is
            // block-aligned (4 bytes), so the i16 view is aligned.
            let pcm = unsafe { std::slice::from_raw_parts(data.cast::<i16>(), samples) };
            interleaved.extend(pcm.iter().map(|&s| f32::from(s) / 32_768.0));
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

fn open_client() -> Result<(IAudioClient, IAudioCaptureClient, EventGuard), AudioError> {
    let client = activate_process_loopback_client()?;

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
    // SAFETY: `format` outlives the call; process loopback requires an explicit format.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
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
    Ok((client, capture, event))
}

fn activate_process_loopback_client() -> Result<IAudioClient, AudioError> {
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: std::process::id(),
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let mut prop = PROPVARIANT::default();
    // SAFETY: writes the VT_BLOB arm of a zeroed PROPVARIANT. The blob points at
    // `params`, which outlives the activation call. No PropVariantClear: the blob
    // memory belongs to this stack frame.
    unsafe {
        let inner = &mut *prop.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB {
            cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pBlobData: (&raw const params).cast_mut().cast::<u8>(),
        };
    }

    let (done_tx, done_rx) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = ActivationHandler {
        done: Mutex::new(Some(done_tx)),
    }
    .into();

    // SAFETY: all pointers are valid for the duration of the call.
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&raw const prop),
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
    activated
        .ok_or_else(|| AudioError::StreamOpen("system audio capture: no interface".into()))?
        .cast::<IAudioClient>()
        .map_err(|e| win_err("cast to IAudioClient", &e))
}
