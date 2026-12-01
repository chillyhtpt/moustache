//! Meeting and recording transcription pipeline shared by the Moustache app
//! and `moustache-cli`. No Tauri or WebView dependency.

pub mod import;
pub mod notes;
pub mod segmenter;

pub use import::{
    FileImportRequest, ImportContext, ImportError, ImportMode, ImportProgress, ImportResult,
    ImportStage, LocalTranscriber, SpeakerEngine, SttModelChoice, Transcriber, TranscriptLine,
    default_title, format_lines, run_file_import,
};
