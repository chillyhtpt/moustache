//! Phase 3 dual-stream meeting capture: microphone + system-audio loopback.
//!
//! [`start_meeting_capture`] opens the OS streams strictly on demand and
//! [`MeetingCaptureHandle::stop`] (or `Drop`) closes every stream and joins every
//! thread. Threads while active:
//! - `moustache-meeting-worker`: owns the `cpal` mic stream, resamples to 16 kHz
//!   mono, pushes the HUD meter, aligns mic and loopback into 10 ms pairs and runs
//!   the echo canceller.
//! - `moustache-meeting-loopback` (Windows, [`MeetingCaptureMode::OnlineCall`]
//!   only): WASAPI endpoint loopback, see [`crate::loopback`].
//! - `moustache-meeting-delivery`: calls `on_frame` from a bounded queue, so a slow
//!   consumer never stalls capture. When the queue is full the oldest frames are
//!   dropped with a `tracing::warn`.
//!
//! Clock alignment: the microphone is the master clock. Each 10 ms mic frame waits
//! up to [`MAX_LOOPBACK_LAG_SAMPLES`] for its loopback frame. If the loopback has
//! not delivered by then (nothing playing, stream stalled) the loopback frame is
//! zero-filled so both streams stay time-aligned ("silence zero-frame clock
//! sync"). The loopback thread also inserts zero frames by elapsed wall clock when
//! WASAPI delivers no packets. If loopback runs ahead of the mic by more than
//! [`MAX_LOOPBACK_LEAD_SAMPLES`], the oldest loopback samples are dropped.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{JoinHandle, ThreadId};
use std::time::Duration;

use core_platform::WaveformMeter;
use core_platform::call_end::{MIC_VOICE_RMS, REMOTE_VOICE_RMS, frame_rms};

use crate::aec::{AEC_FRAME_SAMPLES, SonoraAec};
use crate::capture::{RING_CAPACITY_SAMPLES, StreamHealth, open_cpal_stream, push_meter_levels};
use crate::device_events::{DeviceChangeSignal, DeviceEventGuard, register_device_events};
use crate::loopback::{SilenceClock, spawn_process_loopback};
use crate::{
    AecProcessor, AudioError, PreallocatedAudioRing, RingConsumer, StreamingResampler,
    TARGET_SAMPLE_RATE,
};

/// Samples in one emitted frame (10 ms at 16 kHz).
pub const MEETING_FRAME_SAMPLES: usize = AEC_FRAME_SAMPLES;
/// How long a mic frame waits for loopback before the loopback is zero-filled (200 ms).
pub const MAX_LOOPBACK_LAG_SAMPLES: usize = (TARGET_SAMPLE_RATE as usize) / 5;
/// How far loopback may run ahead of the mic before its oldest samples are dropped (2 s).
pub const MAX_LOOPBACK_LEAD_SAMPLES: usize = (TARGET_SAMPLE_RATE as usize) * 2;
/// Upper bound of each aligner queue (4 s).
const MAX_ALIGNER_QUEUE_SAMPLES: usize = (TARGET_SAMPLE_RATE as usize) * 4;
/// Upper bound of frames waiting for `on_frame` (3 s).
const MAX_PENDING_FRAMES: usize = 300;
/// 16 kHz loopback ring between the loopback thread and the worker (5 s).
const LOOPBACK_RING_SAMPLES: usize = (TARGET_SAMPLE_RATE as usize) * 5;
const WORKER_TICK: Duration = Duration::from_millis(5);
const WORKER_DRAIN_SLICE: usize = 2048;
/// Wait before retrying a microphone reopen that failed.
const MIC_REOPEN_RETRY: Duration = Duration::from_secs(1);
/// A loopback frame with a peak above this linear level (-50 dBFS) counts as remote audio.
const REMOTE_ACTIVE_PEAK: f32 = 0.003;
/// Mic samples may trail wall-clock time by this much before zero frames are added.
const MIC_SILENCE_SLACK: Duration = Duration::from_millis(60);

/// Where the meeting happens, which decides the opened streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeetingCaptureMode {
    /// Mic plus system-audio loopback (remote participants). Windows only.
    OnlineCall,
    /// Mic only (everyone in the room).
    InPerson,
}

/// Options for [`start_meeting_capture`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingCaptureConfig {
    pub mode: MeetingCaptureMode,
    /// `cpal` device id as listed by `CaptureEngine::list_input_devices`. `None` (or an
    /// unknown id) uses the default input device.
    pub mic_device_id: Option<String>,
    /// Run AEC3 on the mic with the loopback as reference. Ignored in `InPerson` mode.
    pub echo_cancellation: bool,
}

/// One aligned 10 ms frame at 16 kHz mono: `mic` is 160 samples (echo-cancelled when AEC is on),
/// `loopback` is 160 samples in OnlineCall mode and empty in InPerson mode.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeetingFrame {
    pub mic: Vec<f32>,
    pub loopback: Vec<f32>,
}

/// Running totals of 10 ms frames for the call-end detector. Counters only grow.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MeetingActivity {
    /// Frames delivered so far.
    pub frames: u64,
    /// Frames whose loopback RMS is above the remote voice level (about -55 dBFS).
    pub remote_voice_frames: u64,
    /// Frames whose (echo-cancelled) mic RMS is above the mic voice level (about -45 dBFS).
    pub mic_voice_frames: u64,
}

/// Shared counters behind [`MeetingActivity`]. Energy only: the Teams loopback
/// never sets the WASAPI silent flag, so the flag cannot tell silence.
#[derive(Debug, Default)]
struct ActivityCounters {
    frames: AtomicU64,
    remote: AtomicU64,
    mic: AtomicU64,
}

impl ActivityCounters {
    fn record(&self, frame: &MeetingFrame) {
        self.frames.fetch_add(1, Ordering::Relaxed);
        if frame_rms(&frame.loopback) > REMOTE_VOICE_RMS {
            self.remote.fetch_add(1, Ordering::Relaxed);
        }
        if frame_rms(&frame.mic) > MIC_VOICE_RMS {
            self.mic.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn snapshot(&self) -> MeetingActivity {
        MeetingActivity {
            frames: self.frames.load(Ordering::Relaxed),
            remote_voice_frames: self.remote.load(Ordering::Relaxed),
            mic_voice_frames: self.mic.load(Ordering::Relaxed),
        }
    }
}

/// Running meeting capture. Dropping it is the same as [`MeetingCaptureHandle::stop`].
pub struct MeetingCaptureHandle {
    stop: Arc<AtomicBool>,
    remote_segments: Arc<AtomicU64>,
    remote_activity: Arc<AtomicU64>,
    activity: Arc<ActivityCounters>,
    worker: Option<JoinHandle<()>>,
    loopback: Option<JoinHandle<()>>,
    delivery: Option<JoinHandle<()>>,
    delivery_thread: Option<ThreadId>,
    queue: Arc<FrameQueue>,
    /// Keeps the OS device notification client registered until the capture stops.
    _device_events: Option<DeviceEventGuard>,
}

// Compile-time guard: the handle is moved into `spawn_blocking` and async Tauri
// commands, so it must stay `Send + Sync`. Any non-thread-safe field fails the build here.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<MeetingCaptureHandle>();
    assert_send_sync::<DeviceEventGuard>();
};

impl MeetingCaptureHandle {
    /// Records one detected remote speech segment for loopback telemetry.
    pub fn record_remote_segment(&self) {
        self.remote_segments.fetch_add(1, Ordering::Relaxed);
    }

    /// Returns a clonable handle to the remote-segment telemetry counter.
    pub fn remote_segments_counter(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.remote_segments)
    }

    /// Number of loopback frames so far that carried audible remote sound.
    /// It only grows. A change between two reads means remote audio is still flowing,
    /// whatever the local microphone does (for example when the user is muted).
    pub fn remote_activity(&self) -> u64 {
        self.remote_activity.load(Ordering::Relaxed)
    }

    /// Voice-level frame totals of both streams, for the call-end detector.
    pub fn activity(&self) -> MeetingActivity {
        self.activity.snapshot()
    }

    /// Stops and closes every OS stream and joins all capture threads.
    ///
    /// Frames already queued are still delivered before this returns. When called
    /// from inside `on_frame`, the delivery thread is not joined (it exits right
    /// after the callback returns).
    pub fn stop(self) {
        drop(self);
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.loopback.take() {
            let _ = h.join();
        }
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
        self.queue.close();
        if let Some(h) = self.delivery.take() {
            if Some(std::thread::current().id()) == self.delivery_thread {
                drop(h);
            } else {
                let _ = h.join();
            }
        }
    }
}

impl Drop for MeetingCaptureHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Starts meeting capture and calls `on_frame` for every aligned 10 ms frame.
///
/// Opens the mic (and in `OnlineCall` mode the system-audio loopback) only now. Returns
/// [`AudioError::StreamOpen`] for `OnlineCall` on platforms without loopback,
/// without opening any stream.
pub fn start_meeting_capture(
    config: MeetingCaptureConfig,
    meter: Arc<WaveformMeter>,
    on_frame: Box<dyn FnMut(MeetingFrame) + Send + 'static>,
) -> Result<MeetingCaptureHandle, AudioError> {
    let online = config.mode == MeetingCaptureMode::OnlineCall;
    let aec: Option<Box<dyn AecProcessor>> = if online && config.echo_cancellation {
        Some(Box::new(SonoraAec::new()?))
    } else {
        None
    };
    let stop = Arc::new(AtomicBool::new(false));
    let remote_segments = Arc::new(AtomicU64::new(0));
    let signal = DeviceChangeSignal::new();
    let device_events = register_device_events(Arc::clone(&signal));

    // Loopback first: on unsupported platforms this fails before the mic opens.
    let (loopback, lb_cons) = if online {
        let (lb_prod, lb_cons) =
            PreallocatedAudioRing::with_capacity_samples(LOOPBACK_RING_SAMPLES);
        let handle = spawn_process_loopback(
            lb_prod,
            Arc::clone(&stop),
            Arc::clone(&remote_segments),
            Arc::clone(&signal),
        )?;
        (Some(handle), Some(lb_cons))
    } else {
        (None, None)
    };

    let queue = Arc::new(FrameQueue::new(MAX_PENDING_FRAMES));
    let remote_activity = Arc::new(AtomicU64::new(0));
    let activity = Arc::new(ActivityCounters::default());
    let mut handle = MeetingCaptureHandle {
        stop: Arc::clone(&stop),
        remote_segments,
        remote_activity: Arc::clone(&remote_activity),
        activity: Arc::clone(&activity),
        worker: None,
        loopback,
        delivery: None,
        delivery_thread: None,
        queue: Arc::clone(&queue),
        _device_events: device_events,
    };

    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), AudioError>>();
    let worker_ctx = WorkerCtx {
        device_id: config.mic_device_id,
        meter,
        lb_cons,
        aec,
        aligner: FrameAligner::new(online),
        queue: Arc::clone(&queue),
        stop: Arc::clone(&stop),
        signal,
        remote_activity,
        activity,
    };
    let worker = std::thread::Builder::new()
        .name("moustache-meeting-worker".into())
        .spawn(move || worker_ctx.run(ready_tx))
        .map_err(|e| AudioError::StreamOpen(format!("meeting worker spawn failed: {e}")))?;
    handle.worker = Some(worker);
    // On error `handle` drops here and closes the loopback stream.
    ready_rx
        .recv()
        .map_err(|_| AudioError::StreamOpen("meeting worker exited before start".into()))??;

    let delivery = std::thread::Builder::new()
        .name("moustache-meeting-delivery".into())
        .spawn(move || delivery_loop(&queue, on_frame))
        .map_err(|e| AudioError::StreamOpen(format!("meeting delivery spawn failed: {e}")))?;
    handle.delivery_thread = Some(delivery.thread().id());
    handle.delivery = Some(delivery);
    Ok(handle)
}

fn delivery_loop(queue: &FrameQueue, mut on_frame: Box<dyn FnMut(MeetingFrame) + Send + 'static>) {
    if catch_unwind(AssertUnwindSafe(|| {
        while let Some(frame) = queue.pop_blocking() {
            on_frame(frame);
        }
    }))
    .is_err()
    {
        tracing::error!("meeting delivery thread panicked; caught cleanly at thread boundary");
    }
}

struct WorkerCtx {
    device_id: Option<String>,
    meter: Arc<WaveformMeter>,
    lb_cons: Option<RingConsumer>,
    aec: Option<Box<dyn AecProcessor>>,
    aligner: FrameAligner,
    queue: Arc<FrameQueue>,
    stop: Arc<AtomicBool>,
    signal: Arc<DeviceChangeSignal>,
    remote_activity: Arc<AtomicU64>,
    activity: Arc<ActivityCounters>,
}

/// An open microphone stream with its own ring and resampler.
struct MicStream {
    stream: cpal::Stream,
    resampler: StreamingResampler,
    health: Arc<StreamHealth>,
    cons: RingConsumer,
}

fn open_mic(device_id: Option<&str>, meter: &Arc<WaveformMeter>) -> Result<MicStream, AudioError> {
    let (prod, cons) = PreallocatedAudioRing::with_capacity_samples(RING_CAPACITY_SAMPLES);
    let (stream, resampler, health) = open_cpal_stream(device_id, prod, Arc::clone(meter))?;
    Ok(MicStream {
        stream,
        resampler,
        health,
        cons,
    })
}

impl WorkerCtx {
    fn run(mut self, ready: mpsc::Sender<Result<(), AudioError>>) {
        let ready_clone = ready.clone();
        let res = catch_unwind(AssertUnwindSafe(move || {
            self.run_inner(ready_clone);
        }));
        if res.is_err() {
            tracing::error!("meeting audio worker panicked; caught cleanly at thread boundary");
            let _ = ready.send(Err(AudioError::StreamOpen(
                "meeting audio worker encountered an unexpected error".into(),
            )));
        }
    }

    fn run_inner(&mut self, ready: mpsc::Sender<Result<(), AudioError>>) {
        let mut mic: Option<MicStream> = match open_mic(self.device_id.as_deref(), &self.meter) {
            Ok(m) => Some(m),
            Err(err) => {
                let _ = ready.send(Err(err));
                return;
            }
        };
        let _ = ready.send(Ok(()));
        tracing::info!(
            loopback = self.lb_cons.is_some(),
            aec = self.aec.is_some(),
            "meeting capture started"
        );

        let started = std::time::Instant::now();
        // Keeps the mic clock on wall time while no microphone stream is open.
        let mut mic_clock = SilenceClock::new(TARGET_SAMPLE_RATE, MIC_SILENCE_SLACK);
        let mut reopen_at = started;
        let mut scratch = vec![0.0f32; WORKER_DRAIN_SLICE];
        let mut mic_16k: Vec<f32> = Vec::with_capacity(WORKER_DRAIN_SLICE);
        let mut phase = 0.0f32;
        let mut aec_warned = false;
        let mut mic_started = false;
        let mut last_logged_errors = 0u64;

        while !self.stop.load(Ordering::Acquire) {
            let mut mic_lost = self.signal.take_capture_changed();
            let mut reopened = false;
            if let Some(m) = mic.as_mut() {
                loop {
                    let n = m.cons.pop_into(&mut scratch);
                    if n == 0 {
                        break;
                    }
                    push_meter_levels(&self.meter, &scratch[..n], &mut phase);
                    mic_16k.clear();
                    m.resampler
                        .downmix_and_resample(&scratch[..n], &mut mic_16k);
                    self.push_mic_samples(&mut mic_started, &mic_16k, &mut mic_clock);
                }
                if m.health.rebuild_requested.swap(false, Ordering::AcqRel) {
                    mic_lost = true;
                }
                let err_total = m.health.errors.load(Ordering::Relaxed);
                if err_total > last_logged_errors {
                    let delta = err_total - last_logged_errors;
                    if last_logged_errors == 0 || delta >= 10 {
                        tracing::warn!(
                            new_errors = delta,
                            total_errors = err_total,
                            "meeting cpal input stream reported buffer underrun/overrun"
                        );
                        last_logged_errors = err_total;
                    }
                }
            }

            if mic_lost && mic.is_some() {
                // Drain what the old stream still holds, then close it.
                if let Some(mut old) = mic.take() {
                    loop {
                        let n = old.cons.pop_into(&mut scratch);
                        if n == 0 {
                            break;
                        }
                        mic_16k.clear();
                        old.resampler
                            .downmix_and_resample(&scratch[..n], &mut mic_16k);
                        self.push_mic_samples(&mut mic_started, &mic_16k, &mut mic_clock);
                    }
                    mic_16k.clear();
                    old.resampler.flush(&mut mic_16k);
                    self.push_mic_samples(&mut mic_started, &mic_16k, &mut mic_clock);
                    drop(old.stream);
                }
                tracing::warn!("microphone stream lost; reopening on the current default device");
                reopen_at = std::time::Instant::now();
            }

            if mic.is_none() && std::time::Instant::now() >= reopen_at {
                match open_mic(self.device_id.as_deref(), &self.meter) {
                    Ok(m) => {
                        tracing::info!(
                            device = self.device_id.as_deref().unwrap_or("default"),
                            "audio device hot-swap: microphone reopened, meeting audio continues"
                        );
                        mic = Some(m);
                        reopened = true;
                    }
                    Err(err) => {
                        tracing::warn!(
                            "audio device hot-swap: microphone reopen failed, retrying: {err}"
                        );
                        reopen_at = std::time::Instant::now() + MIC_REOPEN_RETRY;
                    }
                }
            }
            if mic.is_none() || reopened {
                // No microphone, or a gap while it reopened: fill the mic clock with zeros.
                let due = mic_clock.zero_frames_due(started.elapsed());
                if due > 0 {
                    let zeros = vec![0.0f32; usize::try_from(due).unwrap_or(usize::MAX)];
                    self.aligner.push_mic(&zeros);
                }
            }

            if let Some(lb) = self.lb_cons.as_mut() {
                if mic_started {
                    loop {
                        let n = lb.pop_into(&mut scratch);
                        if n == 0 {
                            break;
                        }
                        self.aligner.push_loopback(&scratch[..n]);
                    }
                } else {
                    lb.clear();
                }
            }
            while let Some(mut frame) = self.aligner.next_frame() {
                if let Some(aec) = self.aec.as_mut() {
                    if frame.mic.len() == AEC_FRAME_SAMPLES
                        && frame.loopback.len() == AEC_FRAME_SAMPLES
                    {
                        if let Err(err) = aec.process_10ms_frame(&frame.loopback, &mut frame.mic)
                            && !aec_warned
                        {
                            tracing::warn!("meeting AEC frame failed, passing mic through: {err}");
                            aec_warned = true;
                        }
                    } else if !aec_warned {
                        tracing::warn!(
                            mic_len = frame.mic.len(),
                            lb_len = frame.loopback.len(),
                            "unexpected meeting AEC frame length; passing mic through"
                        );
                        aec_warned = true;
                    }
                }
                if frame.loopback.iter().any(|s| s.abs() > REMOTE_ACTIVE_PEAK) {
                    self.remote_activity.fetch_add(1, Ordering::Relaxed);
                }
                self.activity.record(&frame);
                self.queue.push(frame);
            }
            std::thread::sleep(WORKER_TICK);
        }

        // Close the OS mic stream at once so the mic indicator disappears.
        drop(mic);
        self.meter.reset();
        tracing::info!("meeting capture stopped");
    }

    /// Feeds 16 kHz mic samples to the aligner. The first mic samples clear stale loopback.
    fn push_mic_samples(
        &mut self,
        mic_started: &mut bool,
        mic_16k: &[f32],
        clock: &mut SilenceClock,
    ) {
        if mic_16k.is_empty() {
            return;
        }
        if !*mic_started {
            *mic_started = true;
            // Discard loopback samples buffered before the mic stream delivered its first frame.
            if let Some(lb) = self.lb_cons.as_mut() {
                lb.clear();
            }
        }
        clock.record(mic_16k.len() as u64);
        self.aligner.push_mic(mic_16k);
    }
}

/// Bounded frame queue between the worker and the delivery thread (drop-oldest).
struct FrameQueue {
    state: Mutex<FrameQueueState>,
    ready: Condvar,
    capacity: usize,
}

struct FrameQueueState {
    frames: VecDeque<MeetingFrame>,
    closed: bool,
    dropped: u64,
}

impl FrameQueue {
    fn new(capacity: usize) -> Self {
        Self {
            state: Mutex::new(FrameQueueState {
                frames: VecDeque::with_capacity(capacity),
                closed: false,
                dropped: 0,
            }),
            ready: Condvar::new(),
            capacity: capacity.max(1),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FrameQueueState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn push(&self, frame: MeetingFrame) {
        let mut st = self.lock();
        if st.frames.len() >= self.capacity {
            st.frames.pop_front();
            if st.dropped == 0 {
                tracing::warn!("meeting frame consumer stalled; dropping oldest frames");
            }
            st.dropped = st.dropped.saturating_add(1);
        } else if st.dropped > 0 && st.frames.is_empty() {
            tracing::warn!(dropped = st.dropped, "meeting frame consumer recovered");
            st.dropped = 0;
        }
        st.frames.push_back(frame);
        drop(st);
        self.ready.notify_one();
    }

    /// Blocks until a frame is available. Returns `None` once closed and empty.
    fn pop_blocking(&self) -> Option<MeetingFrame> {
        let mut st = self.lock();
        loop {
            if let Some(frame) = st.frames.pop_front() {
                return Some(frame);
            }
            if st.closed {
                return None;
            }
            st = self.ready.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn close(&self) {
        self.lock().closed = true;
        self.ready.notify_all();
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.lock().frames.len()
    }
}

/// Aligns 16 kHz mono mic and loopback samples into lock-step 10 ms pairs.
///
/// Platform independent and free of I/O so it can be unit tested.
pub(crate) struct FrameAligner {
    with_loopback: bool,
    mic: VecDeque<f32>,
    loopback: VecDeque<f32>,
    max_lag: usize,
    max_lead: usize,
    max_queue: usize,
    mic_overflow_warned: bool,
    lead_trim_warned: bool,
}

impl FrameAligner {
    pub(crate) fn new(with_loopback: bool) -> Self {
        Self::with_limits(
            with_loopback,
            MAX_LOOPBACK_LAG_SAMPLES,
            MAX_LOOPBACK_LEAD_SAMPLES,
            MAX_ALIGNER_QUEUE_SAMPLES,
        )
    }

    pub(crate) fn with_limits(
        with_loopback: bool,
        max_lag: usize,
        max_lead: usize,
        max_queue: usize,
    ) -> Self {
        let max_queue = max_queue.max(MEETING_FRAME_SAMPLES);
        Self {
            with_loopback,
            mic: VecDeque::with_capacity(max_queue),
            loopback: VecDeque::with_capacity(if with_loopback { max_queue } else { 0 }),
            max_lag,
            max_lead: max_lead.min(max_queue),
            max_queue,
            mic_overflow_warned: false,
            lead_trim_warned: false,
        }
    }

    /// Appends 16 kHz mono mic samples. Drops the oldest beyond the queue bound.
    pub(crate) fn push_mic(&mut self, samples: &[f32]) {
        self.mic.extend(samples.iter().copied());
        let excess = self.mic.len().saturating_sub(self.max_queue);
        if excess > 0 {
            self.mic.drain(..excess);
            if !self.mic_overflow_warned {
                tracing::warn!(excess, "meeting mic queue full; dropping oldest mic audio");
                self.mic_overflow_warned = true;
            }
        } else {
            self.mic_overflow_warned = false;
        }
    }

    /// Appends 16 kHz mono loopback samples. Ignored without loopback. Drops the
    /// oldest when loopback leads the mic by more than the lead bound.
    pub(crate) fn push_loopback(&mut self, samples: &[f32]) {
        if !self.with_loopback {
            return;
        }
        self.loopback.extend(samples.iter().copied());
        let allowed = self
            .mic
            .len()
            .saturating_add(self.max_lead)
            .min(self.max_queue);
        let excess = self.loopback.len().saturating_sub(allowed);
        if excess > 0 {
            self.loopback.drain(..excess);
            if !self.lead_trim_warned {
                tracing::warn!(
                    excess,
                    "loopback leads the mic; dropping oldest loopback audio"
                );
                self.lead_trim_warned = true;
            }
        } else {
            self.lead_trim_warned = false;
        }
    }

    /// Returns the next aligned frame, or `None` while waiting for more samples.
    pub(crate) fn next_frame(&mut self) -> Option<MeetingFrame> {
        if self.mic.len() < MEETING_FRAME_SAMPLES {
            return None;
        }
        if !self.with_loopback {
            return Some(MeetingFrame {
                mic: self.mic.drain(..MEETING_FRAME_SAMPLES).collect(),
                loopback: Vec::new(),
            });
        }
        if self.loopback.len() >= MEETING_FRAME_SAMPLES {
            return Some(MeetingFrame {
                mic: self.mic.drain(..MEETING_FRAME_SAMPLES).collect(),
                loopback: self.loopback.drain(..MEETING_FRAME_SAMPLES).collect(),
            });
        }
        if self.mic.len() >= MEETING_FRAME_SAMPLES + self.max_lag {
            // Loopback is absent or too late: zero-fill to keep clock time.
            let mut loopback: Vec<f32> = self.loopback.drain(..).collect();
            loopback.resize(MEETING_FRAME_SAMPLES, 0.0);
            return Some(MeetingFrame {
                mic: self.mic.drain(..MEETING_FRAME_SAMPLES).collect(),
                loopback,
            });
        }
        None
    }

    #[cfg(test)]
    fn queued(&self) -> (usize, usize) {
        (self.mic.len(), self.loopback.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHUNKS: [usize; 7] = [37, 211, 5, 160, 99, 413, 1];

    fn ramp(start: usize, len: usize) -> Vec<f32> {
        (start..start + len).map(|i| i as f32).collect()
    }

    /// Pushes `total` ramp samples in odd chunk sizes through `push`.
    fn push_chunked(total: usize, mut push: impl FnMut(&[f32])) {
        let mut pos = 0;
        let mut i = 0;
        while pos < total {
            let n = CHUNKS[i % CHUNKS.len()].min(total - pos);
            push(&ramp(pos, n));
            pos += n;
            i += 1;
        }
    }

    fn drain(aligner: &mut FrameAligner) -> Vec<MeetingFrame> {
        std::iter::from_fn(|| aligner.next_frame()).collect()
    }

    #[test]
    fn activity_counts_voice_level_frames_by_energy() {
        let c = ActivityCounters::default();
        let frame = |mic: f32, lb: f32| MeetingFrame {
            mic: vec![mic; MEETING_FRAME_SAMPLES],
            loopback: vec![lb; MEETING_FRAME_SAMPLES],
        };
        c.record(&frame(0.0, 0.0));
        // Comfort noise (about -66 dBFS) is not remote voice.
        c.record(&frame(0.0, 0.000_5));
        c.record(&frame(0.0, 0.05));
        c.record(&frame(0.05, 0.0));
        c.record(&MeetingFrame {
            mic: vec![0.05; MEETING_FRAME_SAMPLES],
            loopback: Vec::new(),
        });
        assert_eq!(
            c.snapshot(),
            MeetingActivity {
                frames: 5,
                remote_voice_frames: 1,
                mic_voice_frames: 2,
            }
        );
    }

    #[test]
    fn in_person_emits_mic_only_frames_from_odd_chunks() {
        let mut a = FrameAligner::new(false);
        push_chunked(1_650, |s| a.push_mic(s));
        a.push_loopback(&[1.0; 500]);
        let frames = drain(&mut a);
        assert_eq!(frames.len(), 10);
        for (k, f) in frames.iter().enumerate() {
            assert_eq!(f.mic, ramp(k * 160, 160));
            assert!(f.loopback.is_empty());
        }
        assert_eq!(a.queued(), (50, 0));
    }

    #[test]
    fn online_pairs_are_aligned_in_lock_step() {
        let mut a = FrameAligner::new(true);
        let mut frames = Vec::new();
        // Interleave mic and loopback chunks of different odd sizes.
        let mut mic_pos = 0;
        let mut lb_pos = 0;
        for i in 0..200 {
            let m = CHUNKS[i % CHUNKS.len()];
            let l = CHUNKS[(i + 3) % CHUNKS.len()];
            a.push_mic(&ramp(mic_pos, m));
            mic_pos += m;
            a.push_loopback(&ramp(lb_pos, l));
            lb_pos += l;
            frames.extend(drain(&mut a));
        }
        assert!(!frames.is_empty());
        for (k, f) in frames.iter().enumerate() {
            assert_eq!(f.mic.len(), MEETING_FRAME_SAMPLES);
            assert_eq!(f.loopback.len(), MEETING_FRAME_SAMPLES);
            assert_eq!(f.mic, ramp(k * 160, 160), "mic frame {k}");
            assert_eq!(f.loopback, f.mic, "loopback frame {k} misaligned");
        }
    }

    #[test]
    fn late_loopback_within_lag_is_waited_for() {
        let mut a = FrameAligner::new(true);
        push_chunked(800, |s| a.push_mic(s));
        assert!(a.next_frame().is_none(), "must wait for loopback");
        push_chunked(800, |s| a.push_loopback(s));
        let frames = drain(&mut a);
        assert_eq!(frames.len(), 5);
        for (k, f) in frames.iter().enumerate() {
            assert_eq!(f.loopback, ramp(k * 160, 160));
            assert_eq!(f.mic, f.loopback);
        }
    }

    #[test]
    fn absent_loopback_is_zero_filled_by_mic_clock() {
        let mut a = FrameAligner::with_limits(true, 320, 640, 4_000);
        push_chunked(1_600, |s| a.push_mic(s));
        let frames = drain(&mut a);
        // 1600 mic samples, frames emitted until only `max_lag` + partial frame remain.
        assert_eq!(frames.len(), 8);
        for (k, f) in frames.iter().enumerate() {
            assert_eq!(f.mic, ramp(k * 160, 160));
            assert_eq!(f.loopback, vec![0.0; 160]);
        }
        assert_eq!(a.queued(), (320, 0));
    }

    #[test]
    fn partial_loopback_is_padded_with_zeros() {
        let mut a = FrameAligner::with_limits(true, 160, 640, 4_000);
        a.push_mic(&ramp(0, 320));
        a.push_loopback(&[0.5; 40]);
        let f = a.next_frame().expect("zero-filled frame");
        assert_eq!(&f.loopback[..40], &[0.5; 40]);
        assert_eq!(&f.loopback[40..], &[0.0; 120]);
    }

    #[test]
    fn loopback_lead_is_bounded() {
        let mut a = FrameAligner::with_limits(true, 320, 640, 4_000);
        push_chunked(10_000, |s| a.push_loopback(s));
        let (_, lb) = a.queued();
        assert_eq!(lb, 640);
        // The newest samples are kept.
        a.push_mic(&ramp(0, 160));
        let f = a.next_frame().expect("frame");
        assert_eq!(f.loopback, ramp(10_000 - 640, 160));
    }

    #[test]
    fn mic_queue_is_bounded_dropping_oldest() {
        let mut a = FrameAligner::with_limits(false, 320, 640, 1_000);
        push_chunked(5_000, |s| a.push_mic(s));
        assert_eq!(a.queued(), (1_000, 0));
        let f = a.next_frame().expect("frame");
        assert_eq!(f.mic, ramp(4_000, 160));
    }

    #[test]
    fn mic_mute_zeros_keep_remote_frames_flowing() {
        // A muted mic delivers zeros. Remote (loopback) frames must keep coming.
        let mut a = FrameAligner::new(true);
        let mut frames = 0usize;
        for _ in 0..1_000 {
            a.push_mic(&[0.0; 160]);
            a.push_loopback(&[0.2; 160]);
            while let Some(f) = a.next_frame() {
                assert!(f.loopback.iter().all(|&x| x == 0.2));
                frames += 1;
            }
        }
        assert_eq!(
            frames, 1_000,
            "10 s of muted mic must not stall remote frames"
        );
    }

    #[test]
    fn mic_hot_swap_from_48k_stereo_to_16k_mono_keeps_frames_continuous() {
        let mut a = FrameAligner::new(true);
        // Before the swap: 1 s of 48 kHz stereo mic through its own resampler.
        let mut before = StreamingResampler::new(48_000, 2).expect("resampler");
        let stereo: Vec<f32> = (0..48_000)
            .flat_map(|i| {
                let v = 0.1 * (std::f32::consts::TAU * 300.0 * i as f32 / 48_000.0).sin();
                [v, v]
            })
            .collect();
        let mut out = Vec::new();
        before.downmix_and_resample(&stereo, &mut out);
        before.flush(&mut out);
        let before_len = out.len();
        a.push_mic(&out);
        a.push_loopback(&[0.2; 40_000]);
        // The worker zero-fills the swap gap (0.3 s) on the mic clock.
        a.push_mic(&[0.0; 4_800]);
        // After the swap: 1 s of 16 kHz mono mic through a re-initialized resampler.
        let mut after = StreamingResampler::new(16_000, 1).expect("resampler");
        let mono: Vec<f32> = (0..16_000)
            .map(|i| 0.1 * (std::f32::consts::TAU * 300.0 * i as f32 / 16_000.0).sin())
            .collect();
        let mut out2 = Vec::new();
        after.downmix_and_resample(&mono, &mut out2);
        after.flush(&mut out2);
        a.push_mic(&out2);
        let mut frames = 0usize;
        while a.next_frame().is_some() {
            frames += 1;
        }
        let expected_mic = before_len + 4_800 + out2.len();
        assert!(
            frames + 2 >= expected_mic / MEETING_FRAME_SAMPLES,
            "frames {frames} vs mic samples {expected_mic}"
        );
        assert!(frames <= 40_000 / MEETING_FRAME_SAMPLES);
    }

    #[test]
    fn frame_queue_drops_oldest_when_consumer_stalls() {
        let q = FrameQueue::new(3);
        for k in 0..10 {
            q.push(MeetingFrame {
                mic: vec![k as f32],
                loopback: Vec::new(),
            });
        }
        assert_eq!(q.len(), 3);
        q.close();
        let got: Vec<f32> = std::iter::from_fn(|| q.pop_blocking())
            .map(|f| f.mic[0])
            .collect();
        assert_eq!(got, vec![7.0, 8.0, 9.0]);
    }

    #[test]
    fn frame_queue_wakes_consumer_on_close() {
        let q = Arc::new(FrameQueue::new(4));
        let q2 = Arc::clone(&q);
        let t = std::thread::spawn(move || q2.pop_blocking().is_none());
        std::thread::sleep(Duration::from_millis(20));
        q.close();
        assert!(t.join().expect("join"));
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn online_call_fails_without_opening_streams_on_unsupported_os() {
        let meter = WaveformMeter::new();
        let res = start_meeting_capture(
            MeetingCaptureConfig {
                mode: MeetingCaptureMode::OnlineCall,
                mic_device_id: None,
                echo_cancellation: true,
            },
            meter,
            Box::new(|_| {}),
        );
        assert!(matches!(res, Err(AudioError::StreamOpen(_))));
    }
}
