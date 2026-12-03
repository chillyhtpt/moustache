//! Phase 3 system-audio loopback capture and the echo-canceller boundary.
//!
//! - [`AecProcessor`]: per-10 ms echo canceller interface. The `phase3-meetings`
//!   feature provides the `sonora` (pure-Rust WebRTC AEC3) implementation in
//!   [`crate::aec`].
//! - Windows (feature `phase3-meetings`): WASAPI *endpoint loopback* on the
//!   default render device (communications role, console role as fallback). It
//!   carries all playback on that device, including New Teams. It runs on its own
//!   COM (MTA) thread, is opened only by [`crate::meeting::start_meeting_capture`]
//!   and is closed when the meeting capture handle stops.
//! - Other platforms: loopback capture is not available. Opening it returns
//!   [`AudioError::StreamOpen`].

use crate::AudioError;

/// Echo canceller that processes one aligned 10 ms frame at a time.
///
/// Both slices are 16 kHz mono `f32` in `[-1.0, 1.0]` and must hold exactly
/// `TARGET_SAMPLE_RATE / 100` (160) samples. `render_loopback` is the far-end
/// reference (what the speakers play). `capture_mic` is the near-end microphone
/// frame and is replaced in place by the echo-cancelled signal.
/// Call it once per frame, in stream order, for every frame (also silent ones),
/// so the adaptive filter keeps time.
pub trait AecProcessor: Send {
    fn process_10ms_frame(
        &mut self,
        render_loopback: &[f32],
        capture_mic: &mut [f32],
    ) -> Result<(), AudioError>;
}

/// Alignment-safe, bounds-checked PCM16 stereo -> f32 interleaved decoder used by WASAPI loopback.
#[cfg(any(windows, test))]
pub(crate) fn decode_pcm16_bytes_to_f32(bytes: &[u8], out: &mut Vec<f32>) {
    let aligned_len = bytes.len() - (bytes.len() % 2);
    out.reserve(aligned_len / 2);
    for pair in bytes[..aligned_len].as_chunks::<2>().0 {
        out.push(f32::from(i16::from_le_bytes(*pair)) / 32_768.0);
    }
}

/// Converts linear amplitude `[0.0, 1.0+]` to dBFS (clamped at `-120.0` for silence).
#[cfg(any(windows, test))]
pub(crate) fn linear_to_dbfs(amp: f32) -> f32 {
    if amp <= 1e-6 {
        -120.0
    } else {
        20.0 * amp.log10()
    }
}

/// Downmixes interleaved stereo `f32` samples (`[L0, R0, L1, R1, ...]`) into mono.
#[cfg(any(windows, test))]
#[allow(dead_code)]
pub(crate) fn downmix_stereo_to_mono(interleaved: &[f32], out: &mut Vec<f32>) {
    out.reserve(interleaved.len() / 2);
    for pair in interleaved.as_chunks::<2>().0 {
        out.push(0.5 * (pair[0] + pair[1]));
    }
}

/// Cumulative and per-window telemetry for loopback packet capture.
#[cfg(any(windows, test))]
#[derive(Debug, Default, Clone)]
pub(crate) struct LoopbackTelemetry {
    pub total_packets: u64,
    pub silent_packets: u64,
    pub peak_abs: f32,
    pub sum_sq: f64,
    pub sample_count: u64,
}

#[cfg(any(windows, test))]
impl LoopbackTelemetry {
    pub(crate) fn record_packet(&mut self, silent_flag: bool, samples: &[f32]) {
        self.total_packets = self.total_packets.saturating_add(1);
        if silent_flag {
            self.silent_packets = self.silent_packets.saturating_add(1);
            return;
        }
        for &s in samples {
            let abs = s.abs();
            if abs > self.peak_abs {
                self.peak_abs = abs;
            }
            let d = f64::from(s);
            self.sum_sq += d * d;
        }
        self.sample_count = self.sample_count.saturating_add(samples.len() as u64);
    }

    pub(crate) fn silent_percent(&self) -> f32 {
        if self.total_packets == 0 {
            100.0
        } else {
            (self.silent_packets as f32 * 100.0) / (self.total_packets as f32)
        }
    }

    pub(crate) fn peak_dbfs(&self) -> f32 {
        linear_to_dbfs(self.peak_abs)
    }

    pub(crate) fn rms_dbfs(&self) -> f32 {
        if self.sample_count == 0 {
            -120.0
        } else {
            let rms = (self.sum_sq / (self.sample_count as f64)).sqrt() as f32;
            linear_to_dbfs(rms)
        }
    }
}

/// Block length used by [`SilenceWatchdog`] (100 ms).
#[cfg(any(windows, test))]
const WATCHDOG_BLOCK_MS: usize = 100;
/// A block is quiet when its RMS is below this level (dBFS). 1-LSB dither is about -90 dBFS.
#[cfg(any(windows, test))]
pub(crate) const QUIET_RMS_DBFS: f32 = -65.0;
/// A block is also quiet when its peak is below this level (dBFS).
#[cfg(any(windows, test))]
pub(crate) const QUIET_PEAK_DBFS: f32 = -55.0;
/// Minimum non-quiet time inside a full window. Shorter bursts (chimes) do not count as activity.
#[cfg(any(windows, test))]
const MIN_ACTIVE_BLOCKS: usize = 10;

/// Detects a render endpoint that carries no real call audio.
///
/// Audio is split into 100 ms blocks. A block is *active* when it is not quiet
/// (see [`QUIET_RMS_DBFS`] and [`QUIET_PEAK_DBFS`]). A window of `window` length is
/// *silent* when it holds fewer than one second of active blocks. Isolated chimes
/// therefore do not reset the verdict, and real speech does.
#[cfg(any(windows, test))]
#[derive(Debug, Clone)]
pub(crate) struct SilenceWatchdog {
    block_samples: usize,
    window_blocks: usize,
    blocks: std::collections::VecDeque<bool>,
    active_blocks: usize,
    acc_sum_sq: f64,
    acc_peak: f32,
    acc_len: usize,
}

#[cfg(any(windows, test))]
impl SilenceWatchdog {
    /// `sample_rate` and `channels` describe the interleaved samples passed to [`Self::push`].
    pub(crate) fn new(sample_rate: u32, channels: u16, window: std::time::Duration) -> Self {
        let block_samples =
            (sample_rate as usize * usize::from(channels) * WATCHDOG_BLOCK_MS / 1000).max(1);
        let window_blocks = (window.as_millis() as usize / WATCHDOG_BLOCK_MS).max(1);
        Self {
            block_samples,
            window_blocks,
            blocks: std::collections::VecDeque::with_capacity(window_blocks + 1),
            active_blocks: 0,
            acc_sum_sq: 0.0,
            acc_peak: 0.0,
            acc_len: 0,
        }
    }

    /// Feeds interleaved samples. Returns `true` once per full window in which the
    /// endpoint was silent. The window restarts after every `true` result.
    pub(crate) fn push(&mut self, samples: &[f32]) -> bool {
        let mut silent = false;
        for &s in samples {
            self.acc_sum_sq += f64::from(s) * f64::from(s);
            self.acc_peak = self.acc_peak.max(s.abs());
            self.acc_len += 1;
            if self.acc_len == self.block_samples {
                silent |= self.finish_block();
            }
        }
        silent
    }

    /// Forgets all history, for example after the endpoint was rebound.
    pub(crate) fn reset(&mut self) {
        self.blocks.clear();
        self.active_blocks = 0;
        self.acc_sum_sq = 0.0;
        self.acc_peak = 0.0;
        self.acc_len = 0;
    }

    fn finish_block(&mut self) -> bool {
        let rms = (self.acc_sum_sq / self.acc_len as f64).sqrt() as f32;
        let quiet =
            linear_to_dbfs(rms) < QUIET_RMS_DBFS || linear_to_dbfs(self.acc_peak) < QUIET_PEAK_DBFS;
        self.acc_sum_sq = 0.0;
        self.acc_peak = 0.0;
        self.acc_len = 0;

        let active = !quiet;
        self.blocks.push_back(active);
        if active {
            self.active_blocks += 1;
        }
        if self.blocks.len() < self.window_blocks {
            return false;
        }
        let silent = self.active_blocks < MIN_ACTIVE_BLOCKS;
        // Restart the window so a verdict is given at most once per window.
        self.blocks.clear();
        self.active_blocks = 0;
        silent
    }
}

// Used by the Windows and macOS loopback threads; platform-independent so it is unit tested everywhere.
#[cfg(feature = "phase3-meetings")]
pub(crate) use clock::SilenceClock;

#[cfg(feature = "phase3-meetings")]
mod clock {
    use std::time::Duration;

    /// Keeps a capture stream at wall-clock time when the OS delivers no packets.
    ///
    /// WASAPI loopback can stop delivering packets while nothing plays.
    /// The capture thread records every delivered frame and asks this clock how many
    /// zero frames it must insert so the stream does not fall behind real time by
    /// more than `slack`. Frames delivered late after a zero fill make the stream
    /// lead for a short time; the clock then waits until wall time catches up.
    #[derive(Debug, Clone)]
    pub(crate) struct SilenceClock {
        sample_rate: u32,
        slack: Duration,
        delivered_frames: u64,
    }

    impl SilenceClock {
        pub(crate) fn new(sample_rate: u32, slack: Duration) -> Self {
            Self {
                sample_rate,
                slack,
                delivered_frames: 0,
            }
        }

        /// Records `frames` delivered (real or silent) frames.
        pub(crate) fn record(&mut self, frames: u64) {
            self.delivered_frames = self.delivered_frames.saturating_add(frames);
        }

        /// Returns the number of zero frames to insert now, `elapsed` after stream start,
        /// and records them as delivered.
        pub(crate) fn zero_frames_due(&mut self, elapsed: Duration) -> u64 {
            let Some(behind) = elapsed.checked_sub(self.slack) else {
                return 0;
            };
            let expected = (behind.as_micros() * u128::from(self.sample_rate) / 1_000_000)
                .try_into()
                .unwrap_or(u64::MAX);
            let due = expected.saturating_sub(self.delivered_frames);
            self.record(due);
            due
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn fills_zero_frames_only_beyond_slack() {
            let mut clock = SilenceClock::new(48_000, Duration::from_millis(50));
            assert_eq!(clock.zero_frames_due(Duration::from_millis(40)), 0);
            // 150 ms elapsed, 50 ms slack -> 100 ms of frames expected.
            assert_eq!(clock.zero_frames_due(Duration::from_millis(150)), 4_800);
            // Already filled: nothing more is due at the same time.
            assert_eq!(clock.zero_frames_due(Duration::from_millis(150)), 0);
        }

        #[test]
        fn real_frames_cancel_zero_fill() {
            let mut clock = SilenceClock::new(48_000, Duration::from_millis(50));
            clock.record(48_000);
            // Stream is ahead of wall clock: no zero fill.
            assert_eq!(clock.zero_frames_due(Duration::from_millis(500)), 0);
            // Wall clock overtakes the stream by 100 ms (beyond the slack).
            assert_eq!(clock.zero_frames_due(Duration::from_millis(1_150)), 4_800);
        }

        #[test]
        fn decodes_unaligned_pcm16_bytes_without_ub() {
            // Unaligned offset (starts at index 1 in buffer) safely decodes without UB.
            let raw = [0x99u8, 0x00, 0x40, 0xff, 0x7f, 0x01];
            let mut out = Vec::new();
            super::super::decode_pcm16_bytes_to_f32(&raw[1..5], &mut out);
            assert_eq!(out.len(), 2);
            assert!((out[0] - (16384.0 / 32768.0)).abs() < 1e-4);
            assert!((out[1] - (32767.0 / 32768.0)).abs() < 1e-4);
        }

        #[test]
        fn downmixes_stereo_and_computes_non_silent_rms_telemetry() {
            let stereo = [0.5f32, -0.1, 0.25, 0.25];
            let mut mono = Vec::new();
            super::super::downmix_stereo_to_mono(&stereo, &mut mono);
            assert_eq!(mono.len(), 2);
            assert!((mono[0] - 0.2).abs() < 1e-6);
            assert!((mono[1] - 0.25).abs() < 1e-6);

            let mut stats = super::super::LoopbackTelemetry::default();
            stats.record_packet(true, &[]);
            stats.record_packet(false, &stereo);
            assert_eq!(stats.total_packets, 2);
            assert_eq!(stats.silent_packets, 1);
            assert!((stats.silent_percent() - 50.0).abs() < 1e-3);
            assert!(stats.peak_dbfs() > -10.0);
            assert!(stats.rms_dbfs() > -20.0);
        }
    }
}

#[cfg(test)]
mod watchdog_tests {
    use std::time::Duration;

    use super::SilenceWatchdog;

    const RATE: u32 = 48_000;

    /// Interleaved stereo at `secs` seconds of a sine with the given peak amplitude.
    fn sine_stereo(secs: f32, amp: f32) -> Vec<f32> {
        let frames = (RATE as f32 * secs) as usize;
        (0..frames)
            .flat_map(|i| {
                let v = amp * (std::f32::consts::TAU * 440.0 * i as f32 / RATE as f32).sin();
                [v, v]
            })
            .collect()
    }

    /// Feeds `samples` and returns how many times the watchdog reported silence.
    fn feed(wd: &mut SilenceWatchdog, samples: &[f32]) -> usize {
        samples.chunks(960).filter(|c| wd.push(c)).count()
    }

    #[test]
    fn one_lsb_dither_is_silence() {
        // 1 LSB of 16-bit audio is about -90.3 dBFS.
        let lsb = 1.0 / 32_768.0;
        let dither: Vec<f32> = (0..RATE as usize * 2 * 25)
            .map(|i| if i % 3 == 0 { lsb } else { -lsb })
            .collect();
        let mut wd = SilenceWatchdog::new(RATE, 2, Duration::from_secs(10));
        assert_eq!(feed(&mut wd, &dither), 2, "two full 10 s windows of dither");
    }

    #[test]
    fn isolated_sub_second_chimes_are_silence() {
        // A 0.4 s chime at -9.8 dBFS every 5 s on top of nothing.
        let chime = sine_stereo(0.4, 0.32);
        let mut audio = Vec::new();
        for _ in 0..5 {
            audio.extend(&chime);
            audio.extend(vec![0.0; RATE as usize * 2 * 5 - chime.len()]);
        }
        let mut wd = SilenceWatchdog::new(RATE, 2, Duration::from_secs(10));
        assert!(
            feed(&mut wd, &audio) >= 1,
            "chimes must not count as activity"
        );
    }

    #[test]
    fn real_speech_is_not_silence() {
        let speech = sine_stereo(25.0, 0.1);
        let mut wd = SilenceWatchdog::new(RATE, 2, Duration::from_secs(10));
        assert_eq!(feed(&mut wd, &speech), 0);
    }

    #[test]
    fn reset_restarts_the_window() {
        let silent = vec![0.0f32; RATE as usize * 2 * 8];
        let mut wd = SilenceWatchdog::new(RATE, 2, Duration::from_secs(10));
        assert_eq!(feed(&mut wd, &silent), 0);
        // Without the reset, 16 s of silence would give one verdict at 10 s.
        wd.reset();
        assert_eq!(feed(&mut wd, &silent), 0, "window starts over after reset");
    }
}

#[cfg(feature = "phase3-meetings")]
pub(crate) use platform::spawn_process_loopback;

#[cfg(all(feature = "phase3-meetings", not(any(windows, target_os = "macos"))))]
mod platform {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::thread::JoinHandle;

    use crate::device_events::DeviceChangeSignal;
    use crate::{AudioError, RingProducer};

    /// System-audio loopback exists on Windows and macOS 14.2+.
    pub(crate) fn spawn_process_loopback(
        _prod: RingProducer,
        _stop: Arc<AtomicBool>,
        _remote_segments: Arc<AtomicU64>,
        _signal: Arc<DeviceChangeSignal>,
    ) -> Result<JoinHandle<()>, AudioError> {
        Err(AudioError::StreamOpen(
            "system audio capture needs Windows 10 2004+ or macOS 14.2+".into(),
        ))
    }
}

#[cfg(all(feature = "phase3-meetings", windows))]
#[path = "loopback_wasapi.rs"]
mod platform;

#[cfg(all(feature = "phase3-meetings", target_os = "macos"))]
#[path = "loopback_macos.rs"]
mod platform;
