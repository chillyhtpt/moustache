//! Pre-warmed on-demand audio capture engine.
//!
//! Strict invariant: zero open OS microphone streams while idle.
//! The SPSC `ringbuf`, `rubato` SIMD resampler, cached device endpoint, and
//! worker thread remain warm so stream activation completes within ~15–40 ms.

#[cfg(feature = "phase3-meetings")]
pub mod aec;
pub mod audio_inspect;
pub mod capture;
pub mod config;
pub mod file_decode;
#[cfg(all(windows, feature = "media-foundation"))]
mod file_decode_mf;
pub mod loopback;
#[cfg(feature = "phase3-meetings")]
pub mod meeting;
pub mod resampler;
pub mod ring;

#[cfg(feature = "phase3-meetings")]
pub use aec::SonoraAec;
pub use audio_inspect::{AudioReport, inspect_audio, inspect_audio_limited};
pub use capture::{CaptureEngine, CaptureHandle, OnDemandAudioEngine};
pub use config::{AudioDeviceInfo, TARGET_SAMPLE_RATE, VAD_FRAME_SAMPLES};
pub use file_decode::{
    MediaInfo, SUPPORTED_EXTENSIONS, ScratchPcm, decode_to_16k_mono, for_each_chunk, probe_media,
};
pub use loopback::AecProcessor;
#[cfg(feature = "phase3-meetings")]
pub use meeting::{
    MeetingCaptureConfig, MeetingCaptureHandle, MeetingCaptureMode, MeetingFrame,
    start_meeting_capture,
};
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
    #[error("could not read the recording: {0}")]
    Decode(String),
    #[error("cancelled")]
    Cancelled,
}
