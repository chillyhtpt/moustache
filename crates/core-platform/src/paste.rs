//! Clipboard-safe synthetic text insertion with configurable restore settle delay.

use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PasteConfig {
    /// Settle window (400–600 ms recommended) before restoring previous clipboard contents
    /// so slow readers (Word, Outlook, Electron apps) consume the pasted text first.
    pub restore_delay_ms: u32,
    pub restore_clipboard: bool,
}

impl Default for PasteConfig {
    fn default() -> Self {
        Self {
            restore_delay_ms: 500,
            restore_clipboard: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteOutcome {
    Pasted,
    /// Target window runs elevated (`is_elevated = true`); text was copied to
    /// clipboard and HUD should display a non-blocking hint.
    CopiedElevatedTarget,
    CopiedNoTarget,
}

#[derive(Debug, thiserror::Error)]
pub enum PasteError {
    #[error("clipboard unavailable: {0}")]
    Clipboard(String),
    #[error("synthetic paste failed: {0}")]
    Input(String),
}

pub trait PasteEngine: Send + Sync {
    fn insert_text(&self, text: &str, config: PasteConfig) -> Result<PasteOutcome, PasteError>;
    fn copy_only(&self, text: &str) -> Result<(), PasteError>;
    fn send_enter(&self) -> Result<(), PasteError>;
}
