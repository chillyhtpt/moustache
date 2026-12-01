//! Unified ONNX voice runtime (`sherpa-onnx` v2.0.3 C-API + `ort` v2),
//! verified model manifest & lifecycle management, VAD/Smart-Turn pipeline,
//! STT providers (Parakeet TDT v3 / Whisper Turbo / BYOK cloud), and
//! AI Polish providers (Built-In Local AI via `llama.cpp`, OpenRouter, Ollama).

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

pub use diarization::{
    DEFAULT_CLUSTER_THRESHOLD, DiarizationTurn, DiarizeOptions, MeetingModels, OfflineDiarizer,
    SpeakerEmbeddingExtractor, refine_turns_with_vbx,
};
pub use lifecycle::{
    DownloadProgress, ExecutionProvider, FileModelManager, ModelLifecycleManager, ModelStatus,
};
pub use llm::{
    LOCAL_POLISH_TIMEOUT, LlmConfig, LlmPreset, LlmProvider, LlmRequest, LlmResponse, LlmTask,
    LocalLlmTier, OpenAiCompatProvider, PolishStyle, REMOTE_POLISH_TIMEOUT, build_cleanup_prompt,
    keyring_account_name, list_ollama_models, list_openrouter_models, migrate_legacy_llm_json,
    purge_legacy_anthropic_key, read_api_key, resolve_llm_target, sanitize_polish_output,
    save_api_key,
};
pub use local_llm::{LOCAL_MODEL_LOAD_TIMEOUT, LocalLlmEngine, LocalLlmProvider};
pub use manifest::{ModelArtifact, ModelId, ModelSpec, ResidencyTier, verified_manifest};
pub use sherpa_ffi::{resolve_runtime_library, resolve_shared_onnxruntime_path};
pub use speaker::{
    DEFAULT_SPEAKER_MATCH_THRESHOLD, SpeakerMatch, SpeakerMatcher, cosine_similarity,
};
pub use stt::{
    CloudStt, CloudSttPreset, LocalParakeetStt, LocalWhisperTurboStt, SttProvider, SttRequest,
    TranscriptResult, supports_parakeet_language,
};
pub use vad::{
    SileroVadSession, SmartTurnSession, TurnDecision, TurnDetector, VadDecision, VadDetector,
    calibrate_turn_decision, extract_smart_turn_features,
};
pub use vbx::{VbxParams, vbx_refine};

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
