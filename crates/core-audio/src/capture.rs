//! Pre-warmed Strict On-Demand `cpal` 0.18.2 Capture Engine.
//!
//! Zero open microphone stream while idle:
//! - Pre-allocates the lock-free SPSC `ringbuf`, pre-warms worker thread,
//!   and caches preferred endpoint metadata cleanly.
//! - Opens the OS `cpal` stream strictly on `start_capture` (via the pre-warmed
//!   worker thread so hook threads never block) and closes/drops it immediately
//!   on `stop()`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use core_platform::WaveformMeter;
use core_platform::hud::WAVEFORM_BARS;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};

use crate::{
    AudioDeviceInfo, AudioError, CaptureStopOutput, PcmSpillWriter, PreallocatedAudioRing,
    RingConsumer, RingProducer, SPILL_RAM_TAIL_SAMPLES, SpillConfig, StreamingResampler,
};

pub(crate) const RING_CAPACITY_SAMPLES: usize = 48_000 * 10;
const WORKER_DRAIN_SLICE: usize = 2048;

pub trait CaptureHandle: Send {
    fn drain_16khz_mono(&mut self, dst: &mut Vec<f32>);
    /// Non-destructive snapshot of the active buffer (trailing `<= max_samples`) plus current total sample count.
    fn recent_16khz_snapshot(&self, max_samples: usize) -> (usize, Vec<f32>);
    fn stop(self: Box<Self>) -> Vec<f32>;
    fn stop_with_recovery(self: Box<Self>) -> CaptureStopOutput {
        let samples = self.stop();
        let total_samples = samples.len() as u64;
        CaptureStopOutput {
            tail_samples: samples,
            total_samples,
            pcm_path: None,
        }
    }
}

pub trait CaptureEngine: Send + Sync {
    fn list_input_devices(&self) -> Vec<AudioDeviceInfo>;
    fn preferred_device(&self) -> Option<AudioDeviceInfo>;
    fn is_stream_active(&self) -> bool;

    fn start_capture(
        &self,
        device_id: Option<&str>,
        meter: Arc<WaveformMeter>,
    ) -> Result<Box<dyn CaptureHandle>, AudioError>;

    fn start_capture_with_spill(
        &self,
        device_id: Option<&str>,
        meter: Arc<WaveformMeter>,
        _spill: Option<SpillConfig>,
    ) -> Result<Box<dyn CaptureHandle>, AudioError> {
        self.start_capture(device_id, meter)
    }
}

enum WorkerCmd {
    Start {
        device_id: Option<String>,
        meter: Arc<WaveformMeter>,
        spill: Option<SpillConfig>,
        reply: Sender<Result<(), AudioError>>,
    },
    Drain {
        reply: Sender<Vec<f32>>,
    },
    Snapshot {
        max_samples: usize,
        reply: Sender<(usize, Vec<f32>)>,
    },
    Stop {
        reply: Sender<CaptureStopOutput>,
    },
    Shutdown,
}

struct ActiveWorkerState {
    stream: Option<Stream>,
    resampler: StreamingResampler,
    meter: Arc<WaveformMeter>,
    collected_16k: Vec<f32>,
    resample_scratch: Vec<f32>,
    spill: Option<PcmSpillWriter>,
    total_16k_samples: u64,
    phase: f32,
    stream_errors: Arc<StreamHealth>,
    last_logged_errors: u64,
}

pub struct OnDemandAudioEngine {
    stream_active: Arc<AtomicBool>,
    cmd_tx: Sender<WorkerCmd>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Default for OnDemandAudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl OnDemandAudioEngine {
    pub fn new() -> Self {
        let stream_active = Arc::new(AtomicBool::new(false));
        let (prod, cons) = PreallocatedAudioRing::with_capacity_samples(RING_CAPACITY_SAMPLES);
        let prod_slot = Arc::new(Mutex::new(Some(prod)));
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let active_flag = Arc::clone(&stream_active);

        let worker = std::thread::Builder::new()
            .name("moustache-audio-worker".into())
            .spawn(move || audio_worker_loop(cmd_rx, prod_slot, cons, active_flag))
            .ok();

        Self {
            stream_active,
            cmd_tx,
            worker: Mutex::new(worker),
        }
    }
}

impl Drop for OnDemandAudioEngine {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(WorkerCmd::Shutdown);
        if let Some(h) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = h.join();
        }
    }
}

impl CaptureEngine for OnDemandAudioEngine {
    fn list_input_devices(&self) -> Vec<AudioDeviceInfo> {
        let host = cpal::default_host();
        let default_id = host
            .default_input_device()
            .and_then(|d| d.id().ok())
            .map(|id| id.to_string());
        let Ok(devices) = host.input_devices() else {
            return Vec::new();
        };
        devices
            .filter_map(|dev| {
                let desc = dev.description().ok()?;
                let id = dev.id().ok()?.to_string();
                let cfg = dev.default_input_config().ok()?;
                Some(AudioDeviceInfo {
                    is_default: default_id.as_deref() == Some(id.as_str()),
                    id,
                    name: desc.name().to_owned(),
                    sample_rate: cfg.sample_rate(),
                    channels: cfg.channels(),
                })
            })
            .collect()
    }

    fn preferred_device(&self) -> Option<AudioDeviceInfo> {
        let devices = self.list_input_devices();
        devices
            .iter()
            .find(|d| d.is_default)
            .cloned()
            .or_else(|| devices.into_iter().next())
    }

    fn is_stream_active(&self) -> bool {
        self.stream_active.load(Ordering::Acquire)
    }

    fn start_capture(
        &self,
        device_id: Option<&str>,
        meter: Arc<WaveformMeter>,
    ) -> Result<Box<dyn CaptureHandle>, AudioError> {
        self.start_capture_with_spill(device_id, meter, None)
    }

    fn start_capture_with_spill(
        &self,
        device_id: Option<&str>,
        meter: Arc<WaveformMeter>,
        spill: Option<SpillConfig>,
    ) -> Result<Box<dyn CaptureHandle>, AudioError> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(WorkerCmd::Start {
                device_id: device_id.map(str::to_owned),
                meter,
                spill,
                reply: reply_tx,
            })
            .map_err(|_| AudioError::StreamOpen("audio worker stopped".into()))?;

        reply_rx
            .recv()
            .map_err(|_| AudioError::StreamOpen("audio worker dropped reply".into()))??;

        Ok(Box::new(ActiveCaptureHandle {
            cmd_tx: self.cmd_tx.clone(),
        }))
    }
}

struct ActiveCaptureHandle {
    cmd_tx: Sender<WorkerCmd>,
}

impl CaptureHandle for ActiveCaptureHandle {
    fn drain_16khz_mono(&mut self, dst: &mut Vec<f32>) {
        let (tx, rx) = mpsc::channel();
        if self.cmd_tx.send(WorkerCmd::Drain { reply: tx }).is_ok()
            && let Ok(mut chunk) = rx.recv()
        {
            dst.append(&mut chunk);
        }
    }

    fn recent_16khz_snapshot(&self, max_samples: usize) -> (usize, Vec<f32>) {
        let (tx, rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(WorkerCmd::Snapshot {
                max_samples,
                reply: tx,
            })
            .is_ok()
        {
            rx.recv().unwrap_or_else(|_| (0, Vec::new()))
        } else {
            (0, Vec::new())
        }
    }

    fn stop(self: Box<Self>) -> Vec<f32> {
        let out = self.stop_with_recovery();
        out.load_all_f32().unwrap_or(out.tail_samples)
    }

    fn stop_with_recovery(self: Box<Self>) -> CaptureStopOutput {
        let (tx, rx) = mpsc::channel();
        if self.cmd_tx.send(WorkerCmd::Stop { reply: tx }).is_ok() {
            rx.recv().unwrap_or(CaptureStopOutput {
                tail_samples: Vec::new(),
                total_samples: 0,
                pcm_path: None,
            })
        } else {
            CaptureStopOutput {
                tail_samples: Vec::new(),
                total_samples: 0,
                pcm_path: None,
            }
        }
    }
}

fn audio_worker_loop(
    cmd_rx: Receiver<WorkerCmd>,
    prod_slot: Arc<Mutex<Option<RingProducer>>>,
    cons: RingConsumer,
    active_flag: Arc<AtomicBool>,
) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        audio_worker_inner(cmd_rx, prod_slot, cons, Arc::clone(&active_flag));
    }))
    .is_err()
    {
        active_flag.store(false, Ordering::Release);
        tracing::error!("dictation audio worker panicked; caught at thread boundary");
    }
}

fn audio_worker_inner(
    cmd_rx: Receiver<WorkerCmd>,
    prod_slot: Arc<Mutex<Option<RingProducer>>>,
    mut cons: RingConsumer,
    active_flag: Arc<AtomicBool>,
) {
    let mut active: Option<ActiveWorkerState> = None;
    let mut scratch = vec![0.0f32; WORKER_DRAIN_SLICE];
    let mut returned_prod = prod_slot.lock().unwrap_or_else(|e| e.into_inner()).take();

    loop {
        let timeout = if active.is_some() {
            Duration::from_millis(8)
        } else {
            Duration::from_millis(250)
        };

        match cmd_rx.recv_timeout(timeout) {
            Ok(WorkerCmd::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(mut st) = active.take() {
                    drop(st.stream.take());
                    if let Some(w) = st.spill.take() {
                        let _ = w.finish();
                    }
                }
                active_flag.store(false, Ordering::Release);
                break;
            }
            Ok(WorkerCmd::Start {
                device_id,
                meter,
                spill,
                reply,
            }) => {
                if let Some(mut old) = active.take() {
                    drop(old.stream.take());
                    old.meter.reset();
                    if let Some(w) = old.spill.take() {
                        let _ = w.finish();
                    }
                    let (new_prod, new_cons) =
                        PreallocatedAudioRing::with_capacity_samples(RING_CAPACITY_SAMPLES);
                    returned_prod = Some(new_prod);
                    cons = new_cons;
                }
                active_flag.store(false, Ordering::Release);
                cons.clear();
                let Some(prod) = returned_prod.take() else {
                    let _ = reply.send(Err(AudioError::StreamOpen(
                        "ring producer unavailable".into(),
                    )));
                    continue;
                };
                match open_cpal_stream(device_id.as_deref(), prod, Arc::clone(&meter)) {
                    Ok((stream, resampler, stream_errors)) => {
                        let spill_writer = spill.and_then(|cfg| {
                            PcmSpillWriter::create(cfg)
                                .map_err(|e| {
                                    tracing::warn!("failed to create dictation spill file: {e}");
                                })
                                .ok()
                        });
                        active_flag.store(true, Ordering::Release);
                        active = Some(ActiveWorkerState {
                            stream: Some(stream),
                            resampler,
                            meter,
                            collected_16k: Vec::with_capacity(if spill_writer.is_some() {
                                SPILL_RAM_TAIL_SAMPLES
                            } else {
                                16_000 * 30
                            }),
                            resample_scratch: Vec::with_capacity(4096),
                            spill: spill_writer,
                            total_16k_samples: 0,
                            phase: 0.0,
                            stream_errors,
                            last_logged_errors: 0,
                        });
                        let _ = reply.send(Ok(()));
                    }
                    Err(err) => {
                        let (new_prod, new_cons) =
                            PreallocatedAudioRing::with_capacity_samples(RING_CAPACITY_SAMPLES);
                        returned_prod = Some(new_prod);
                        cons = new_cons;
                        let _ = reply.send(Err(err));
                    }
                }
            }
            Ok(WorkerCmd::Drain { reply }) => {
                if let Some(st) = active.as_mut() {
                    drain_ring_into_state(&mut cons, &mut scratch, st);
                    let mut out = Vec::new();
                    std::mem::swap(&mut out, &mut st.collected_16k);
                    let _ = reply.send(out);
                } else {
                    let _ = reply.send(Vec::new());
                }
            }
            Ok(WorkerCmd::Snapshot { max_samples, reply }) => {
                if let Some(st) = active.as_mut() {
                    drain_ring_into_state(&mut cons, &mut scratch, st);
                    let len = st.collected_16k.len();
                    let start = len.saturating_sub(max_samples);
                    let _ = reply.send((
                        st.total_16k_samples as usize,
                        st.collected_16k[start..].to_vec(),
                    ));
                } else {
                    let _ = reply.send((0, Vec::new()));
                }
            }
            Ok(WorkerCmd::Stop { reply }) => {
                if let Some(mut st) = active.take() {
                    // Drop cpal::Stream immediately so OS mic indicator disappears at once.
                    drop(st.stream.take());
                    drain_ring_into_state(&mut cons, &mut scratch, &mut st);
                    st.resample_scratch.clear();
                    st.resampler.flush(&mut st.resample_scratch);
                    append_resampled_output(&mut st);
                    st.meter.reset();
                    active_flag.store(false, Ordering::Release);
                    let (new_prod, new_cons) =
                        PreallocatedAudioRing::with_capacity_samples(RING_CAPACITY_SAMPLES);
                    returned_prod = Some(new_prod);
                    cons = new_cons;
                    let pcm_path = st.spill.take().and_then(|w| {
                        w.finish()
                            .map_err(|e| {
                                tracing::warn!("failed to finalize dictation spill file: {e}");
                            })
                            .ok()
                    });
                    let _ = reply.send(CaptureStopOutput {
                        tail_samples: st.collected_16k,
                        total_samples: st.total_16k_samples,
                        pcm_path,
                    });
                } else {
                    let _ = reply.send(CaptureStopOutput {
                        tail_samples: Vec::new(),
                        total_samples: 0,
                        pcm_path: None,
                    });
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }

        if let Some(st) = active.as_mut() {
            drain_ring_into_state(&mut cons, &mut scratch, st);
            let err_total = st.stream_errors.errors.load(Ordering::Relaxed);
            if err_total > st.last_logged_errors {
                let delta = err_total - st.last_logged_errors;
                if st.last_logged_errors == 0 || delta >= 10 {
                    tracing::warn!(
                        new_errors = delta,
                        total_errors = err_total,
                        "cpal input stream reported buffer underrun/overrun"
                    );
                    st.last_logged_errors = err_total;
                }
            }
        }
    }
}

fn drain_ring_into_state(cons: &mut RingConsumer, scratch: &mut [f32], st: &mut ActiveWorkerState) {
    loop {
        let n = cons.pop_into(scratch);
        if n == 0 {
            break;
        }
        let slice = &scratch[..n];
        push_meter_levels(&st.meter, slice, &mut st.phase);
        st.resample_scratch.clear();
        st.resampler
            .downmix_and_resample(slice, &mut st.resample_scratch);
        append_resampled_output(st);
    }
}

fn append_resampled_output(st: &mut ActiveWorkerState) {
    if st.resample_scratch.is_empty() {
        return;
    }
    st.total_16k_samples += st.resample_scratch.len() as u64;
    if let Some(ref mut spill) = st.spill {
        spill.push_samples(&st.resample_scratch);
        st.collected_16k.extend_from_slice(&st.resample_scratch);
        if st.collected_16k.len() > SPILL_RAM_TAIL_SAMPLES {
            let excess = st.collected_16k.len() - SPILL_RAM_TAIL_SAMPLES;
            st.collected_16k.drain(..excess);
        }
    } else {
        st.collected_16k.extend_from_slice(&st.resample_scratch);
    }
    st.resample_scratch.clear();
}

/// Pushes the RMS level and synthetic waveform bars of one raw input slice to the HUD meter.
///
/// `phase` animates the bar envelope and is advanced on every call.
pub(crate) fn push_meter_levels(meter: &WaveformMeter, slice: &[f32], phase: &mut f32) {
    if slice.is_empty() {
        return;
    }
    let sum_sq: f32 = slice.iter().map(|s| s * s).sum();
    let rms = (sum_sq / (slice.len() as f32)).sqrt();
    let norm = (rms * 8.0).clamp(0.0, 1.0);
    meter.push_level(norm);
    *phase += 0.35;
    let mut bars = [0.0f32; WAVEFORM_BARS];
    for (idx, bar) in bars.iter_mut().enumerate() {
        let env = 0.55 + 0.45 * (*phase + (idx as f32) * 0.45).sin().abs();
        *bar = (norm * env).clamp(0.0, 1.0);
    }
    meter.push_bars(&bars);
}

/// Opens and starts a `cpal` input stream on the device with `device_id`
/// (default input device when `None` or not found) that pushes raw interleaved
/// samples into `prod`. Returns the stream, a resampler for its native format,
/// and a lock-free atomic stream-error counter (zero logging/blocking in callback).
/// Error counters and rebuild requests reported by a cpal input stream.
#[derive(Debug, Default)]
pub(crate) struct StreamHealth {
    /// Every stream error reported by cpal (overruns, underruns, device loss).
    pub(crate) errors: AtomicU64,
    /// Set when the stream lost its device or configuration and must be rebuilt.
    pub(crate) rebuild_requested: AtomicBool,
}

pub(crate) fn open_cpal_stream(
    device_id: Option<&str>,
    mut prod: RingProducer,
    _meter: Arc<WaveformMeter>,
) -> Result<(Stream, StreamingResampler, Arc<StreamHealth>), AudioError> {
    let host = cpal::default_host();
    let device = if let Some(wanted) = device_id {
        host.input_devices()
            .ok()
            .and_then(|mut devs| {
                devs.find(|d| d.id().ok().is_some_and(|id| id.to_string() == wanted))
            })
            .or_else(|| host.default_input_device())
    } else {
        host.default_input_device()
    }
    .ok_or(AudioError::NoDevice)?;

    let supported = device
        .default_input_config()
        .map_err(|e| AudioError::StreamOpen(e.to_string()))?;
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let resampler = StreamingResampler::new(config.sample_rate, usize::from(config.channels))?;

    // Never lock, allocate, or flush log files inside the real-time cpal audio thread.
    let health = Arc::new(StreamHealth::default());
    let err_health = Arc::clone(&health);
    let err_fn = move |err: cpal::Error| {
        err_health.errors.fetch_add(1, Ordering::Relaxed);
        if matches!(
            err.kind(),
            cpal::ErrorKind::DeviceNotAvailable
                | cpal::ErrorKind::StreamInvalidated
                | cpal::ErrorKind::DeviceChanged
        ) {
            err_health.rebuild_requested.store(true, Ordering::Release);
        }
    };

    // Zero heap allocations inside every audio callback variant: push directly to pre-allocated ring.
    let stream = match sample_format {
        SampleFormat::F32 => device.build_input_stream(
            config,
            move |data: &[f32], _| {
                let _ = prod.push_mono_slice(data);
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            config,
            move |data: &[i16], _| {
                let mut buf = [0.0f32; 512];
                for chunk in data.chunks(buf.len()) {
                    for (dst, &src) in buf.iter_mut().zip(chunk) {
                        *dst = f32::from(src) / 32768.0;
                    }
                    let _ = prod.push_mono_slice(&buf[..chunk.len()]);
                }
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            config,
            move |data: &[u16], _| {
                let mut buf = [0.0f32; 512];
                for chunk in data.chunks(buf.len()) {
                    for (dst, &src) in buf.iter_mut().zip(chunk) {
                        *dst = (f32::from(src) - 32768.0) / 32768.0;
                    }
                    let _ = prod.push_mono_slice(&buf[..chunk.len()]);
                }
            },
            err_fn,
            None,
        ),
        other => {
            return Err(AudioError::StreamOpen(format!(
                "unsupported input sample format: {other:?}"
            )));
        }
    }
    .map_err(|e| AudioError::StreamOpen(e.to_string()))?;

    stream
        .play()
        .map_err(|e| AudioError::StreamOpen(e.to_string()))?;
    Ok((stream, resampler, health))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_demand_engine_has_zero_idle_mic_stream() {
        let engine = OnDemandAudioEngine::new();
        assert!(
            !engine.is_stream_active(),
            "microphone stream MUST stay closed while idle"
        );
    }
}
