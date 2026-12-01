//! Consumer "Style" categories (Work Chat, Email, Notes & Docs, Code & Terminal)
//! that map the focused app to a default AI Polish style. Custom app rules
//! still win over these categories.

use core_platform::ActiveWindow;
use core_voice::PolishStyle;
use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StyleCategory {
    WorkChat,
    Email,
    NotesDocs,
    Code,
    Other,
}

/// Style chosen per category on the Style screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", default)]
pub struct StyleProfile {
    pub work_chat: PolishStyle,
    pub email: PolishStyle,
    pub notes_docs: PolishStyle,
    pub code: PolishStyle,
    pub other: PolishStyle,
}

impl Default for StyleProfile {
    fn default() -> Self {
        Self {
            work_chat: PolishStyle::Casual,
            email: PolishStyle::Formal,
            notes_docs: PolishStyle::Natural,
            code: PolishStyle::Natural,
            other: PolishStyle::Natural,
        }
    }
}

impl StyleProfile {
    pub fn style_for(&self, category: StyleCategory) -> PolishStyle {
        match category {
            StyleCategory::WorkChat => self.work_chat,
            StyleCategory::Email => self.email,
            StyleCategory::NotesDocs => self.notes_docs,
            StyleCategory::Code => self.code,
            StyleCategory::Other => self.other,
        }
    }
}

const WORK_CHAT_APPS: &[&str] = &[
    "slack.exe",
    "teams.exe",
    "ms-teams.exe",
    "discord.exe",
    "whatsapp.exe",
    "telegram.exe",
    "signal.exe",
    "com.tinyspeck.slackmacgap",
    "com.microsoft.teams2",
    "com.hnc.discord",
];
const WORK_CHAT_DOMAINS: &[&str] = &[
    "app.slack.com",
    "teams.microsoft.com",
    "teams.live.com",
    "discord.com",
    "web.whatsapp.com",
    "web.telegram.org",
];
const EMAIL_APPS: &[&str] = &[
    "outlook.exe",
    "olk.exe",
    "hxoutlook.exe",
    "thunderbird.exe",
    "com.microsoft.outlook",
    "com.apple.mail",
];
const EMAIL_DOMAINS: &[&str] = &[
    "mail.google.com",
    "outlook.live.com",
    "outlook.office.com",
    "outlook.office365.com",
    "mail.proton.me",
];
const NOTES_APPS: &[&str] = &[
    "winword.exe",
    "notion.exe",
    "obsidian.exe",
    "onenote.exe",
    "evernote.exe",
    "notepad.exe",
    "com.microsoft.word",
    "notion.id",
    "md.obsidian",
];
const NOTES_DOMAINS: &[&str] = &["docs.google.com", "notion.so", "www.notion.so"];
const CODE_APPS: &[&str] = &[
    "code.exe",
    "cursor.exe",
    "windsurf.exe",
    "devenv.exe",
    "idea64.exe",
    "pycharm64.exe",
    "rider64.exe",
    "windowsterminal.exe",
    "wt.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "conhost.exe",
    "com.microsoft.vscode",
    "com.apple.terminal",
];
const CODE_DOMAINS: &[&str] = &["github.com", "gitlab.com"];

fn matches_any(value: &str, list: &[&str]) -> bool {
    let v = value.trim();
    !v.is_empty() && list.iter().any(|item| item.eq_ignore_ascii_case(v))
}

/// Classifies the focused window. Browser domains win over the browser exe.
pub fn classify_window(window: &ActiveWindow) -> StyleCategory {
    if let Some(domain) = window.browser_domain.as_deref() {
        let d = domain.trim_start_matches("www.");
        let checks = [
            (WORK_CHAT_DOMAINS, StyleCategory::WorkChat),
            (EMAIL_DOMAINS, StyleCategory::Email),
            (NOTES_DOMAINS, StyleCategory::NotesDocs),
            (CODE_DOMAINS, StyleCategory::Code),
        ];
        for (list, category) in checks {
            if matches_any(domain, list) || matches_any(d, list) {
                return category;
            }
        }
    }
    let exe = window.bundle_or_exe.as_str();
    let checks = [
        (WORK_CHAT_APPS, StyleCategory::WorkChat),
        (EMAIL_APPS, StyleCategory::Email),
        (NOTES_APPS, StyleCategory::NotesDocs),
        (CODE_APPS, StyleCategory::Code),
    ];
    for (list, category) in checks {
        if matches_any(exe, list) {
            return category;
        }
    }
    StyleCategory::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(exe: &str, domain: Option<&str>) -> ActiveWindow {
        ActiveWindow {
            bundle_or_exe: exe.into(),
            browser_domain: domain.map(str::to_owned),
            ..ActiveWindow::default()
        }
    }

    #[test]
    fn classifies_common_windows_apps_and_domains() {
        assert_eq!(
            classify_window(&win("Slack.exe", None)),
            StyleCategory::WorkChat
        );
        assert_eq!(
            classify_window(&win("OUTLOOK.EXE", None)),
            StyleCategory::Email
        );
        assert_eq!(
            classify_window(&win("WINWORD.EXE", None)),
            StyleCategory::NotesDocs
        );
        assert_eq!(classify_window(&win("Code.exe", None)), StyleCategory::Code);
        assert_eq!(
            classify_window(&win("chrome.exe", Some("mail.google.com"))),
            StyleCategory::Email
        );
        assert_eq!(
            classify_window(&win("msedge.exe", Some("www.notion.so"))),
            StyleCategory::NotesDocs
        );
        assert_eq!(
            classify_window(&win("chrome.exe", None)),
            StyleCategory::Other
        );
        let profile = StyleProfile::default();
        assert_eq!(profile.style_for(StyleCategory::Email), PolishStyle::Formal);
    }
}
