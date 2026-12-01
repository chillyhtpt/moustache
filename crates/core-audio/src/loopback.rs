//! Phase 3 dual-stream loopback + WebRTC AEC3 (`sonora`) interface boundary.
//!
//! Kept trait-only until Phase 3 so Phase 1–2 ship cleanly with zero dead code paths.

use crate::AudioError;

#[derive(Debug, Clone)]
pub struct DualStreamFrame {
    pub mic_16k: Vec<f32>,
    pub loopback_16k: Vec<f32>,
}

/// Captures system playback audio while excluding Moustache's own PID:
/// - macOS 14.2+: `CATapDescription` + ScreenCaptureKit fallback
/// - Windows 10/11: WASAPI `PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE`
pub trait LoopbackCapture: Send + Sync {
    fn start(&mut self) -> Result<(), AudioError>;
    fn stop(&mut self);
}

/// WebRTC AEC3 echo canceller backed by pure-Rust `sonora` (`0.3.0`).
pub trait AecProcessor: Send {
    fn process_10ms_frame(
        &mut self,
        render_loopback: &[f32],
        capture_mic: &mut [f32],
    ) -> Result<(), AudioError>;
}
