//! Pre-warmed on-demand audio capture engine.
//!
//! Strict invariant: zero open OS microphone streams while idle.
//! The SPSC `ringbuf`, `rubato` SIMD resampler, cached device endpoint, and
//! worker thread remain warm so stream activation completes within ~15–40 ms.

pub mod capture;
pub mod config;
pub mod loopback;
pub mod resampler;
pub mod ring;

pub use capture::{CaptureEngine, CaptureHandle, OnDemandAudioEngine};
pub use config::{AudioDeviceInfo, TARGET_SAMPLE_RATE, VAD_FRAME_SAMPLES};
pub use loopback::{AecProcessor, DualStreamFrame, LoopbackCapture};
pub use resampler::StreamingResampler;
pub use ring::{PreallocatedAudioRing, RingConsumer, RingProducer};

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("no input device available")]
    NoDevice,
    #[error("failed to open capture stream: {0}")]
    StreamOpen(String),
    #[error("resampler initialization failed: {0}")]
    Resample(String),
    #[error("AEC initialization failed: {0}")]
    Aec(String),
}
