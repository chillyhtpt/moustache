//! Unified ONNX voice runtime (`sherpa-onnx` v2.0.3 C-API),
//! verified model manifest & lifecycle management, Silero VAD pipeline,
//! STT providers (Parakeet TDT v3 / Whisper Turbo / BYOK cloud), and
//! AI Polish providers (Built-In Local AI via `llama.cpp`, OpenRouter, Ollama).

pub mod chunked;
pub mod diarization;
pub mod lifecycle;
pub mod llm;
pub mod local_llm;
pub mod manifest;
pub mod sherpa_ffi;
pub mod speaker;
pub mod stt;
pub mod vad;
pub mod vbx;
pub mod window_plan;

pub use chunked::{
    AudioGainStats, AudioWindow, CHUNK_THRESHOLD_SAMPLES, ChunkTranscodeProgress,
    ChunkedTranscribeOptions, DICTATION_SAMPLE_RATE, DictationChunker, FrameVad,
    MAX_DECODE_CHUNK_SAMPLES, SAFE_POLISH_MAX_WORDS, SafePolishOutcome,
    compress_long_dead_silence_for_whisper, deduplicate_and_smooth_seam, join_window_transcripts,
    log_dictation_audio_stats, normalize_dictation_gain, polish_text_safely,
    split_16khz_into_chunks, split_16khz_into_windows, split_text_for_polish,
    transcribe_16khz_chunked, transcribe_16khz_chunked_with_options,
    transcribe_pcm16_reader_chunked, transcribe_pcm16_reader_chunked_with_options,
};

pub use diarization::{
    CLUSTER_MERGE_SIMILARITY, ClusterVoice, DEFAULT_CLUSTER_THRESHOLD, DIARIZATION_MERGE_GAP_S,
    DiarizationTurn, DiarizeOptions, MeetingModels, OfflineDiarizer, PHANTOM_SPEAKER_MAX_S,
    SpeakerEmbeddingExtractor, merge_clusters_by_voiceprint, postprocess_diarization_turns,
    refine_turns_with_vbx,
};
pub use lifecycle::{
    DownloadProgress, ExecutionProvider, FileModelManager, ModelLifecycleManager, ModelStatus,
};
pub use llm::{
    LOCAL_POLISH_TIMEOUT, LlmConfig, LlmPreset, LlmProvider, LlmRequest, LlmResponse, LlmTask,
    LocalLlmTier, OpenAiCompatProvider, PolishStyle, REMOTE_POLISH_TIMEOUT, build_cleanup_prompt,
    keyring_account_name, list_ollama_models, list_openrouter_models, migrate_legacy_llm_json,
    purge_legacy_anthropic_key, read_api_key, resolve_llm_target, sanitize_polish_output,
    save_api_key, should_auto_summarize,
};
pub use local_llm::{LOCAL_MODEL_LOAD_TIMEOUT, LocalLlmEngine, LocalLlmProvider};
pub use manifest::{ModelArtifact, ModelId, ModelSpec, ResidencyTier, verified_manifest};
pub use sherpa_ffi::{
    DecodeDetail, ParakeetDecodingPlan, recommended_cpu_threads, resolve_runtime_library,
};
pub use speaker::{
    DEFAULT_SPEAKER_MATCH_MARGIN, DEFAULT_SPEAKER_MATCH_THRESHOLD, SpeakerMatch, SpeakerMatcher,
    cosine_similarity,
};
pub use stt::{
    CloudStt, CloudSttPreset, LocalParakeetStt, LocalWhisperTurboStt, SttProvider, SttRequest,
    TranscriptResult, supports_parakeet_language,
};
pub use vad::{SileroVadSession, VadDecision, VadDetector};
pub use vbx::{VbxParams, vbx_refine};
pub use window_plan::{
    FrameFeature, PLAN_FRAME_SAMPLES, PlannedWindow, feature_of, frame_features,
    plan_decode_windows,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DiagnosticLevel {
    Info,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeDiagnostic {
    pub level: DiagnosticLevel,
    pub source: String,
    pub message: String,
}

#[derive(Debug, thiserror::Error)]
pub enum VoiceError {
    #[error("model not downloaded: {0}")]
    ModelMissing(String),
    #[error("checksum mismatch for {artifact}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        artifact: String,
        expected: String,
        actual: String,
    },
    #[error("inference failed: {0}")]
    Inference(String),
    #[error("provider authentication or request failed: {0}")]
    Provider(String),
    #[error("download cancelled by user: {0}")]
    Cancelled(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
