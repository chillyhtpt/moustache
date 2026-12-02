//! Voice Activity Detection:
//! - Silero VAD v6.3 routed through `sherpa-onnx` v2.0.3 C-API (`SherpaSileroVad`)
//!   so ASR + VAD live inside one `sherpa-onnx` runtime.

use std::path::Path;

use crate::VoiceError;
use crate::sherpa_ffi::SherpaSileroVad;

const SILERO_FRAME: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VadDecision {
    pub is_speech: bool,
}

pub trait VadDetector: Send {
    fn reset(&mut self);
    fn process_512_samples(&mut self, frame_16k: &[f32]) -> Result<VadDecision, VoiceError>;
    fn drain_speech(&mut self) -> Vec<f32>;
    /// Drops already-completed segments in O(1) without flushing live VAD state.
    fn discard_pending_segments(&mut self) {}
}

/// Silero VAD routed through `sherpa-onnx` C-API (`SherpaOnnxCreateVoiceActivityDetector`).
pub struct SileroVadSession {
    inner: SherpaSileroVad,
}

impl SileroVadSession {
    pub fn load(onnx_path: &Path, threshold: f32) -> Result<Self, VoiceError> {
        let inner = SherpaSileroVad::open(onnx_path, threshold, "cpu")?;
        Ok(Self { inner })
    }
}

impl VadDetector for SileroVadSession {
    fn reset(&mut self) {
        self.inner.reset();
    }

    fn process_512_samples(&mut self, frame_16k: &[f32]) -> Result<VadDecision, VoiceError> {
        if frame_16k.len() != SILERO_FRAME {
            return Err(VoiceError::Inference(format!(
                "Silero VAD expects 512 samples at 16 kHz, got {}",
                frame_16k.len()
            )));
        }
        let is_speech = self.inner.accept_512_samples(frame_16k);
        Ok(VadDecision { is_speech })
    }

    fn drain_speech(&mut self) -> Vec<f32> {
        self.inner.collect_speech_segments()
    }

    fn discard_pending_segments(&mut self) {
        self.inner.pop_completed_segments();
    }
}
