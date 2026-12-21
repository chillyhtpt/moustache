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
#[cfg(feature = "phase3-meetings")]
pub mod device_events;
pub mod file_decode;
#[cfg(all(windows, feature = "media-foundation"))]
mod file_decode_mf;
pub mod loopback;
#[cfg(feature = "phase3-meetings")]
pub mod meeting;
pub mod recovery;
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
    MeetingActivity, MeetingCaptureConfig, MeetingCaptureHandle, MeetingCaptureMode, MeetingFrame,
    start_meeting_capture,
};
pub use recovery::{
    ACTIVE_META_FILENAME, ACTIVE_PCM_FILENAME, CaptureStopOutput, DictationMeta,
    MAX_RECENT_AGE_SECS, MAX_RECENT_ITEMS, PcmSpillWriter, RECENT_DIR_NAME, RecoveryRecording,
    SPILL_FLUSH_SAMPLES, SPILL_RAM_TAIL_SAMPLES, SpillConfig, archive_to_recent_ring,
    discard_recovery_file, encode_wav_header_16k, export_pcm_to_wav, for_each_pcm_chunk,
    inspect_orphaned_dictation, meta_path_for, pcm_sample_count, read_all_pcm_f32,
    read_pcm_f32_range,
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
