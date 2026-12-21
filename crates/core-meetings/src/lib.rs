//! Meeting and recording transcription pipeline shared by the Moustache app
//! and `moustache-cli`. No Tauri or WebView dependency.

pub mod import;
pub mod notes;
pub mod postcall;
pub mod quality;
pub mod segmenter;

pub use import::{
    FileImportRequest, ImportContext, ImportError, ImportMode, ImportProgress, ImportResult,
    ImportStage, ImportTelemetry, LocalTranscriber, SpeakerEngine, SttModelChoice, Transcriber,
    TranscriptLine, default_title, format_lines, run_file_import,
};
pub use notes::{
    NotesGenerationResult, generate_notes, generate_notes_with_metadata, sanitize_and_dedupe_notes,
};
