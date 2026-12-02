//! Phase 3 system-audio loopback capture and the echo-canceller boundary.
//!
//! - [`AecProcessor`]: per-10 ms echo canceller interface. The `phase3-meetings`
//!   feature provides the `sonora` (pure-Rust WebRTC AEC3) implementation in
//!   [`crate::aec`].
//! - Windows 10 2004+ (feature `phase3-meetings`): WASAPI *process loopback*
//!   with `PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE`, so the stream
//!   carries all system playback except Moustache's own process tree. It runs on
//!   its own COM (MTA) thread, is opened only by
//!   [`crate::meeting::start_meeting_capture`] and is closed when the meeting
//!   capture handle stops.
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

/// Helper deciding whether process-exclude loopback should fall back to default render loopback.
#[cfg(any(windows, test))]
pub(crate) fn fallback_on_process_loopback_error<T, F>(
    primary: Result<T, AudioError>,
    fallback: F,
) -> Result<(T, bool), AudioError>
where
    F: FnOnce() -> Result<T, AudioError>,
{
    match primary {
        Ok(client) => Ok((client, false)),
        Err(primary_err) => {
            tracing::warn!(
                error = %primary_err,
                "process-exclude loopback unavailable; falling back to default render endpoint loopback"
            );
            fallback().map(|c| (c, true))
        }
    }
}

// Used by the Windows and macOS loopback threads; platform-independent so it is unit tested everywhere.
#[cfg(all(feature = "phase3-meetings", any(windows, target_os = "macos")))]
pub(crate) use clock::SilenceClock;

#[cfg(all(feature = "phase3-meetings", any(windows, target_os = "macos", test)))]
mod clock {
    use std::time::Duration;

    /// Keeps a capture stream at wall-clock time when the OS delivers no packets.
    ///
    /// WASAPI process loopback can stop delivering packets while nothing plays.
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
        use crate::AudioError;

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
        fn decodes_unaligned_pcm16_bytes_and_handles_fallback_cleanly() {
            // Unaligned offset (starts at index 1 in buffer) safely decodes without UB.
            let raw = [0x99u8, 0x00, 0x40, 0xff, 0x7f, 0x01];
            let mut out = Vec::new();
            super::super::decode_pcm16_bytes_to_f32(&raw[1..5], &mut out);
            assert_eq!(out.len(), 2);
            assert!((out[0] - (16384.0 / 32768.0)).abs() < 1e-4);
            assert!((out[1] - (32767.0 / 32768.0)).abs() < 1e-4);

            let (val, used_fallback) = super::super::fallback_on_process_loopback_error(
                Err(AudioError::StreamOpen("E_NOTIMPL".into())),
                || Ok(42usize),
            )
            .expect("fallback succeeds");
            assert_eq!(val, 42);
            assert!(used_fallback);
        }
    }
}

#[cfg(feature = "phase3-meetings")]
pub(crate) use platform::spawn_process_loopback;

#[cfg(all(feature = "phase3-meetings", not(any(windows, target_os = "macos"))))]
mod platform {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::thread::JoinHandle;

    use crate::{AudioError, RingProducer};

    /// Process loopback capture exists on Windows 10 2004+ and macOS 14.2+.
    pub(crate) fn spawn_process_loopback(
        _prod: RingProducer,
        _stop: Arc<AtomicBool>,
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
