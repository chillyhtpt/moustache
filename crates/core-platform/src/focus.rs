//! Active window inspection, browser domain extraction, target-process
//! integrity checks (Windows elevated admin detection), and 15s post-paste
//! accessibility monitoring boundary for auto-learning corrections.

use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, Default)]
#[serde(rename_all = "camelCase")]
pub struct ActiveWindow {
    pub app_name: String,
    /// macOS bundle identifier (e.g. `com.tinyspeck.slackmacgap`) or Windows executable name (`slack.exe`).
    pub bundle_or_exe: String,
    /// Extracted active tab domain when focused in a supported browser (e.g. `mail.google.com`).
    pub browser_domain: Option<String>,
    pub window_title: Option<String>,
    /// True on Windows when target process runs at Higher integrity (Admin/UIPI blocks synthetic paste).
    pub is_elevated: bool,
    pub pid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PasteTarget {
    pub hwnd: isize,
    pub focus_hwnd: isize,
    pub thread_id: u32,
    pub pid: u32,
}

pub trait FocusTracker: Send + Sync {
    fn frontmost(&self) -> Option<ActiveWindow>;

    /// Captures the foreground window + GUI focus control handle for restoring before paste.
    fn frontmost_target(&self) -> Option<PasteTarget> {
        None
    }

    /// Read text from the focused field, returning `None` cleanly on unsupported Electron/Chromium views.
    fn read_focused_text(&self, max_chars: usize) -> Option<String>;

    /// Scoped post-paste listener (10–15s max window) calling `on_text` on OS
    /// `AXValueChangedNotification` / UIA text changes without background polling.
    fn watch_post_paste_edits(
        &self,
        expected_pid: u32,
        window_ms: u64,
        on_text: Box<dyn Fn(String) + Send + Sync>,
    );
}
