//! Unified ONNX voice runtime (`sherpa-onnx` v2.0.3 C-API + `ort` v2),
//! verified model manifest & lifecycle management, VAD/Smart-Turn pipeline,
//! STT providers (Parakeet TDT v3 / Whisper Turbo / BYOK cloud), and
//! BYOK LLM providers (Anthropic, OpenRouter, Ollama).

pub mod lifecycle;
pub mod llm;
pub mod manifest;
pub mod sherpa_ffi;
pub mod stt;
pub mod vad;

pub use lifecycle::{
    DownloadProgress, ExecutionProvider, FileModelManager, ModelLifecycleManager, ModelStatus,
};
pub use llm::{
    AnthropicProvider, LlmConfig, LlmPreset, LlmProvider, LlmRequest, LlmResponse, LlmTask,
    OpenAiCompatProvider, keyring_account_name, read_api_key, resolve_llm_target, save_api_key,
};
pub use manifest::{ModelArtifact, ModelId, ModelSpec, ResidencyTier, verified_manifest};
pub use sherpa_ffi::{resolve_runtime_library, resolve_shared_onnxruntime_path};
pub use stt::{
    CloudStt, CloudSttPreset, LocalParakeetStt, LocalWhisperTurboStt, SttProvider, SttRequest,
    TranscriptResult, supports_parakeet_language,
};
pub use vad::{
    SileroVadSession, SmartTurnSession, TurnDecision, TurnDetector, VadDecision, VadDetector,
    calibrate_turn_decision, extract_smart_turn_features,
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
