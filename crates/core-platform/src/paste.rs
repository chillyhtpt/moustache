//! Clipboard-safe synthetic text insertion with configurable restore settle delay.

use serde::{Deserialize, Serialize};
use specta::Type;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PasteConfig {
    /// Settle window before restoring previous clipboard contents cleanly on a background timer.
    pub restore_delay_ms: u32,
    pub restore_clipboard: bool,
    /// Restore the window that held focus when dictation started before sending Ctrl+V.
    #[serde(default = "default_true")]
    pub paste_into_original_app: bool,
}

impl Default for PasteConfig {
    fn default() -> Self {
        Self {
            restore_delay_ms: 280,
            restore_clipboard: true,
            paste_into_original_app: true,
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
    fn insert_text_with_target(
        &self,
        text: &str,
        _target: Option<&crate::PasteTarget>,
        config: PasteConfig,
    ) -> Result<PasteOutcome, PasteError> {
        self.insert_text(text, config)
    }
    fn copy_only(&self, text: &str) -> Result<(), PasteError>;
    fn send_enter(&self) -> Result<(), PasteError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PasteTarget;

    #[test]
    fn paste_config_defaults_and_preserves_legacy_json() {
        let cfg: PasteConfig =
            serde_json::from_str(r#"{"restoreDelayMs":450,"restoreClipboard":true}"#)
                .expect("legacy json");
        assert!(cfg.paste_into_original_app);
        assert_eq!(cfg.restore_delay_ms, 450);

        let def = PasteConfig::default();
        assert!(def.paste_into_original_app);
        assert!(def.restore_delay_ms <= 300);

        let t = PasteTarget {
            hwnd: 1234,
            focus_hwnd: 5678,
            thread_id: 99,
            pid: 42,
        };
        assert_eq!(t.hwnd, 1234);
    }
}
