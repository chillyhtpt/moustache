//! Compound meeting detector rules (zero false positives by design).
//!
//! A call is reported only when ALL of these hold:
//! 1. Another process (never Moustache itself) has an *active* microphone
//!    session. Moustache never opens its own microphone to probe.
//! 2. That process is a known call app (`Zoom.exe`, `ms-teams.exe`, ...), or a
//!    browser whose window title or domain matches a call web app (Google Meet,
//!    Teams web, Zoom web, Slack huddle).
//! 3. Nothing matches a media exclusion (YouTube, Spotify, Twitch, players).
//!
//! Passive playback never uses the microphone, so it never triggers a prompt.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;

/// Continuous absence of an active audio session of the tracked call app before
/// the call-end signal "app session" fires (16 s, within 15-20 s).
pub const CALL_END_DEBOUNCE: Duration = Duration::from_secs(16);

/// A process that currently records from a microphone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MicUser {
    pub pid: u32,
    /// Executable file name, for example `ms-teams.exe`.
    pub exe: String,
    /// Titles of the visible top-level windows of the same executable.
    pub window_titles: Vec<String>,
    /// Browser domain of the foreground window when it belongs to this executable.
    pub domain: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DetectedCall {
    /// Friendly app name, for example "Microsoft Teams" or "Google Meet".
    pub app: String,
}

const CALL_APPS: &[(&str, &str)] = &[
    // Windows executables
    ("zoom.exe", "Zoom"),
    ("ms-teams.exe", "Microsoft Teams"),
    ("teams.exe", "Microsoft Teams"),
    ("slack.exe", "Slack"),
    ("discord.exe", "Discord"),
    ("ciscocollabhost.exe", "Webex"),
    ("webexmta.exe", "Webex"),
    ("atmgr.exe", "Webex"),
    // macOS bundle IDs / process names
    ("us.zoom.xos", "Zoom"),
    ("zoom.us", "Zoom"),
    ("com.microsoft.teams", "Microsoft Teams"),
    ("com.microsoft.teams2", "Microsoft Teams"),
    ("com.tinyspeck.slackmacgap", "Slack"),
    ("com.hnc.discord", "Discord"),
    ("com.cisco.webexmeetingsapp", "Webex"),
    ("com.cisco.webex.meetings", "Webex"),
    ("com.apple.facetime", "FaceTime"),
];

const BROWSERS: &[&str] = &[
    // Windows
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
    "arc.exe",
    // macOS bundle IDs
    "com.google.chrome",
    "com.apple.safari",
    "com.microsoft.edgemac",
    "org.mozilla.firefox",
    "com.brave.browser",
    "com.operasoftware.opera",
    "com.vivaldi.vivaldi",
    "company.thebrowser.browser",
];

const MEDIA_EXES: &[&str] = &[
    "spotify.exe",
    "vlc.exe",
    "wmplayer.exe",
    "music.ui.exe",
    "applemusic.exe",
    "itunes.exe",
    "obs64.exe",
    "audacity.exe",
    "com.spotify.client",
    "org.videolan.vlc",
    "com.apple.music",
    "com.obsproject.obs-studio",
    "org.audacityteam.audacity",
];

/// Domain rules: (domain suffix, optional required title word, friendly name).
const CALL_DOMAINS: &[(&str, Option<&str>, &str)] = &[
    ("meet.google.com", None, "Google Meet"),
    ("teams.microsoft.com", None, "Microsoft Teams"),
    ("teams.live.com", None, "Microsoft Teams"),
    ("zoom.us", None, "Zoom"),
    ("app.zoom.us", None, "Zoom"),
    ("app.slack.com", Some("huddle"), "Slack Huddle"),
    ("webex.com", None, "Webex"),
];

/// Title rules for browser tabs: (lowercase title fragment, friendly name).
const CALL_TITLES: &[(&str, &str)] = &[
    ("meet - ", "Google Meet"),
    ("google meet", "Google Meet"),
    ("| microsoft teams", "Microsoft Teams"),
    ("microsoft teams meeting", "Microsoft Teams"),
    ("zoom meeting", "Zoom"),
    ("zoom workplace", "Zoom"),
    ("huddle", "Slack Huddle"),
    ("webex meeting", "Webex"),
];

const MEDIA_WORDS: &[&str] = &[
    "youtube",
    "spotify",
    "twitch",
    "netflix",
    "soundcloud",
    "music",
    "podcast",
];

/// True for a known browser executable or bundle ID (lowercase).
#[cfg(target_os = "windows")]
pub(crate) fn is_browser_exe(exe: &str) -> bool {
    BROWSERS.contains(&exe)
}

fn domain_matches(domain: &str, suffix: &str) -> bool {
    domain == suffix || domain.ends_with(&format!(".{suffix}"))
}

fn is_media_text(text: &str) -> bool {
    let lower = text.to_lowercase();
    MEDIA_WORDS.iter().any(|w| lower.contains(w))
}

fn classify_browser(user: &MicUser) -> Option<&'static str> {
    if let Some(domain) = user.domain.as_deref() {
        let domain = domain.to_lowercase();
        let excluded = ["youtube.com", "twitch.tv", "spotify.com", "netflix.com"]
            .iter()
            .any(|d| domain_matches(&domain, d));
        if !excluded {
            for (suffix, needs, name) in CALL_DOMAINS {
                if domain_matches(&domain, suffix) {
                    let title_ok = needs.is_none_or(|word| {
                        user.window_titles
                            .iter()
                            .any(|t| t.to_lowercase().contains(word))
                    });
                    if title_ok {
                        return Some(name);
                    }
                }
            }
        }
    }
    for title in &user.window_titles {
        if is_media_text(title) {
            continue;
        }
        let lower = title.to_lowercase();
        if let Some((_, name)) = CALL_TITLES.iter().find(|(frag, _)| lower.contains(frag)) {
            return Some(name);
        }
    }
    None
}

/// Executable names (lowercase) of a desktop call app, by friendly name.
/// Empty for web-only apps (Google Meet, Slack Huddle).
pub fn call_app_exes(app: &str) -> Vec<&'static str> {
    CALL_APPS
        .iter()
        .filter(|(_, name)| name.eq_ignore_ascii_case(app))
        .map(|(exe, _)| *exe)
        .collect()
}

/// The first known call-app executable in a process chain, starting with the
/// process itself and then its parents. New Teams plays and records audio from
/// `msedgewebview2.exe` children of `ms-teams.exe`, so the chain is needed to
/// map such a session to Teams. Returns `None` when no member is a call app.
pub fn resolve_call_app_exe<S: AsRef<str>>(chain: &[S]) -> Option<&'static str> {
    chain.iter().find_map(|exe| {
        let exe = exe.as_ref().to_lowercase();
        CALL_APPS.iter().find(|(e, _)| *e == exe).map(|(e, _)| *e)
    })
}

/// Teams main-window sections. A title that starts with one of these is the
/// main window, not a meeting window.
const TEAMS_MAIN_SECTIONS: &[&str] = &[
    "activity |",
    "chat |",
    "teams |",
    "calendar |",
    "calls |",
    "files |",
    "apps |",
    "onedrive |",
    "copilot |",
    "people |",
    "communities |",
    "notifications |",
];

/// True when `title` looks like the meeting window of `app` (conservative).
///
/// - Microsoft Teams (desktop or web): "... | Microsoft Teams" titles with
///   "meeting" or "call" that are not a main-window section ("Chat | ...").
/// - Zoom: "Zoom Meeting" / "Zoom Webinar".
/// - Webex: titles with "webex" and "meeting", except the plain app window.
/// - Google Meet (browser tab): "Meet - <code>".
/// - Other apps: never (no reliable title).
pub fn is_meeting_window_title(app: &str, title: &str) -> bool {
    let t = title.trim().to_lowercase();
    if t.is_empty() {
        return false;
    }
    match app {
        "Microsoft Teams" => {
            t.contains("microsoft teams")
                && (t.contains("meeting") || t.contains("call"))
                && !TEAMS_MAIN_SECTIONS.iter().any(|p| t.starts_with(p))
                && !t.starts_with("calls")
        }
        "Zoom" => t.contains("zoom meeting") || t.contains("zoom webinar"),
        "Webex" => {
            t.contains("webex")
                && t.contains("meeting")
                && !matches!(t.as_str(), "webex meetings" | "cisco webex meetings")
        }
        "Google Meet" => t.starts_with("meet - "),
        _ => false,
    }
}

/// True when the app runs in a browser only, so its audio sessions belong to
/// the browser and say nothing about the call (signal "app session" is off).
pub fn is_web_only_app(app: &str) -> bool {
    call_app_exes(app).is_empty()
}

/// What the call-end probe saw for the tracked app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallAppProbe {
    /// An active capture session of the app (or its child processes).
    pub capture_active: bool,
    /// An active render session of the app (or its child processes).
    pub render_active: bool,
    /// False when the session state is not available (web-only app, not Windows).
    pub sessions_known: bool,
    /// Whether a meeting window is open. `None` when the app has no title rule
    /// or the platform cannot list windows.
    pub meeting_window: Option<bool>,
    /// Matching session processes, for the log ("ms-teams.exe:1234 render").
    pub detail: String,
}

/// One audio session on an active endpoint (Windows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSessionInfo {
    pub pid: u32,
    /// Executable of the session process.
    pub exe: String,
    /// Known call-app executable of the process or one of its parents.
    pub call_app_exe: Option<String>,
    pub capture: bool,
    pub active: bool,
}

/// Pure part of the call-end probe: session state and meeting window of `app`.
pub fn evaluate_call_app(
    app: &str,
    sessions: Option<&[AudioSessionInfo]>,
    titles: Option<&[String]>,
) -> CallAppProbe {
    let mut out = CallAppProbe::default();
    let exes = call_app_exes(app);
    if let Some(sessions) = sessions
        && !exes.is_empty()
    {
        out.sessions_known = true;
        let mut parts = Vec::new();
        for s in sessions.iter().filter(|s| {
            s.active
                && s.call_app_exe
                    .as_deref()
                    .is_some_and(|e| exes.contains(&e.to_lowercase().as_str()))
        }) {
            if s.capture {
                out.capture_active = true;
            } else {
                out.render_active = true;
            }
            parts.push(format!(
                "{}:{} {}",
                s.exe,
                s.pid,
                if s.capture { "capture" } else { "render" }
            ));
        }
        parts.sort();
        parts.dedup();
        out.detail = parts.join(", ");
    }
    let has_rule = matches!(app, "Microsoft Teams" | "Zoom" | "Webex" | "Google Meet");
    if has_rule && let Some(titles) = titles {
        out.meeting_window = Some(titles.iter().any(|t| is_meeting_window_title(app, t)));
    }
    out
}

/// Probes session state and windows of `app` for the call-end machine.
/// Windows only; other platforms return an empty probe.
pub fn probe_call_app(app: &str) -> CallAppProbe {
    #[cfg(target_os = "windows")]
    {
        let (sessions, titles) = crate::os::win32::call_app_state(app);
        evaluate_call_app(app, Some(&sessions), Some(&titles))
    }
    #[cfg(not(target_os = "windows"))]
    {
        evaluate_call_app(app, None, None)
    }
}

/// Applies the compound rules to the current microphone users.
pub fn classify_call(mic_users: &[MicUser], own_pid: u32) -> Option<DetectedCall> {
    for user in mic_users.iter().filter(|u| u.pid != own_pid) {
        let exe = user.exe.to_lowercase();
        if MEDIA_EXES.contains(&exe.as_str()) {
            continue;
        }
        if let Some((_, name)) = CALL_APPS.iter().find(|(e, _)| *e == exe) {
            return Some(DetectedCall {
                app: (*name).to_owned(),
            });
        }
        if BROWSERS.contains(&exe.as_str())
            && let Some(name) = classify_browser(user)
        {
            return Some(DetectedCall {
                app: name.to_owned(),
            });
        }
    }
    None
}

/// Probes the system for an active call. Returns `None` on Linux.
pub fn probe_active_call() -> Option<DetectedCall> {
    #[cfg(target_os = "windows")]
    {
        let users = crate::os::win32::mic_users();
        classify_call(&users, std::process::id())
    }
    #[cfg(target_os = "macos")]
    {
        let users = crate::os::macos::mic_users();
        classify_call(&users, std::process::id())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(pid: u32, exe: &str, titles: &[&str], domain: Option<&str>) -> MicUser {
        MicUser {
            pid,
            exe: exe.into(),
            window_titles: titles.iter().map(|t| (*t).to_owned()).collect(),
            domain: domain.map(str::to_owned),
        }
    }

    #[test]
    fn detects_desktop_call_apps() {
        let found = classify_call(&[user(10, "ms-teams.exe", &[], None)], 1).expect("teams");
        assert_eq!(found.app, "Microsoft Teams");
        assert_eq!(
            classify_call(&[user(10, "Zoom.exe", &[], None)], 1).map(|c| c.app),
            Some("Zoom".into())
        );
    }

    #[test]
    fn detects_browser_calls_by_domain_or_title() {
        let meet = user(
            20,
            "chrome.exe",
            &["Meet - abc-defg-hij - Google Chrome"],
            None,
        );
        assert_eq!(
            classify_call(&[meet], 1).map(|c| c.app),
            Some("Google Meet".into())
        );
        let teams = user(21, "msedge.exe", &["Chat"], Some("teams.microsoft.com"));
        assert_eq!(
            classify_call(&[teams], 1).map(|c| c.app),
            Some("Microsoft Teams".into())
        );
        let huddle = user(
            22,
            "chrome.exe",
            &["Huddle with Anna - Slack"],
            Some("app.slack.com"),
        );
        assert_eq!(
            classify_call(&[huddle], 1).map(|c| c.app),
            Some("Slack Huddle".into())
        );
    }

    #[test]
    fn never_triggers_on_media_self_or_plain_slack_web() {
        // Moustache itself recording.
        assert!(classify_call(&[user(1, "moustache-desktop.exe", &[], None)], 1).is_none());
        assert!(classify_call(&[user(1, "ms-teams.exe", &[], None)], 1).is_none());
        // Media apps and pages, even if they hold a microphone.
        assert!(classify_call(&[user(5, "Spotify.exe", &[], None)], 1).is_none());
        assert!(
            classify_call(
                &[user(
                    6,
                    "chrome.exe",
                    &["Lofi beats - YouTube"],
                    Some("youtube.com")
                )],
                1
            )
            .is_none()
        );
        assert!(
            classify_call(
                &[user(
                    7,
                    "chrome.exe",
                    &["Twitch - Google Meet tips"],
                    Some("twitch.tv")
                )],
                1
            )
            .is_none()
        );
        // Slack in a browser without a huddle.
        assert!(
            classify_call(
                &[user(
                    8,
                    "chrome.exe",
                    &["general - Slack"],
                    Some("app.slack.com")
                )],
                1
            )
            .is_none()
        );
        // A browser recording audio on some other site (for example a voice note).
        assert!(
            classify_call(
                &[user(9, "firefox.exe", &["Notes"], Some("example.com"))],
                1
            )
            .is_none()
        );
        // Nothing uses the microphone.
        assert!(classify_call(&[], 1).is_none());
    }

    #[test]
    fn webview2_child_resolves_to_teams() {
        assert_eq!(
            resolve_call_app_exe(&["msedgewebview2.exe", "msedgewebview2.exe", "ms-teams.exe"]),
            Some("ms-teams.exe")
        );
        assert_eq!(resolve_call_app_exe(&["Zoom.exe"]), Some("zoom.exe"));
        // WebView2 of another app (for example new Outlook) is not a call app.
        assert_eq!(
            resolve_call_app_exe(&["msedgewebview2.exe", "olk.exe"]),
            None
        );
        assert_eq!(resolve_call_app_exe::<&str>(&[]), None);
    }

    #[test]
    fn meeting_window_titles_are_conservative() {
        let teams = "Microsoft Teams";
        assert!(is_meeting_window_title(
            teams,
            "Meeting with Anna | Microsoft Teams"
        ));
        assert!(is_meeting_window_title(
            teams,
            "Call with Anna | Microsoft Teams"
        ));
        assert!(!is_meeting_window_title(
            teams,
            "Chat | Meeting with Anna | Microsoft Teams"
        ));
        assert!(!is_meeting_window_title(teams, "Calls | Microsoft Teams"));
        assert!(!is_meeting_window_title(
            teams,
            "Calendar | Calendar | Microsoft Teams"
        ));
        assert!(!is_meeting_window_title(
            teams,
            "How to call an API - Google Chrome"
        ));
        assert!(is_meeting_window_title("Zoom", "Zoom Meeting"));
        assert!(!is_meeting_window_title("Zoom", "Zoom Workplace"));
        assert!(is_meeting_window_title(
            "Google Meet",
            "Meet - abc-defg-hij - Google Chrome"
        ));
        assert!(!is_meeting_window_title(
            "Google Meet",
            "Google Meet - Google Chrome"
        ));
        assert!(!is_meeting_window_title("Webex", "Webex Meetings"));
        assert!(!is_meeting_window_title(
            "Slack",
            "Huddle with Anna - Slack"
        ));
    }

    #[test]
    fn evaluate_call_app_uses_process_tree_sessions_and_titles() {
        let session =
            |exe: &str, app: Option<&str>, capture: bool, active: bool| AudioSessionInfo {
                pid: 42,
                exe: exe.into(),
                call_app_exe: app.map(str::to_owned),
                capture,
                active,
            };
        let sessions = vec![
            session("msedgewebview2.exe", Some("ms-teams.exe"), false, true),
            session("ms-teams.exe", Some("ms-teams.exe"), true, false),
            session("chrome.exe", None, true, true),
        ];
        let titles = vec!["Meeting with Anna | Microsoft Teams".to_owned()];
        let p = evaluate_call_app("Microsoft Teams", Some(&sessions), Some(&titles));
        assert!(p.sessions_known);
        assert!(!p.capture_active);
        assert!(p.render_active);
        assert_eq!(p.meeting_window, Some(true));
        assert_eq!(p.detail, "msedgewebview2.exe:42 render");

        // Web-only apps: browser sessions say nothing about the call.
        let p = evaluate_call_app("Google Meet", Some(&sessions), Some(&[]));
        assert!(!p.sessions_known);
        assert!(!p.capture_active);
        assert_eq!(p.meeting_window, Some(false));
        assert!(is_web_only_app("Google Meet"));
        assert!(!is_web_only_app("Zoom"));

        // No title rule: no window signal.
        assert_eq!(
            evaluate_call_app("Discord", Some(&sessions), Some(&titles)).meeting_window,
            None
        );
        // No OS data (Linux, macOS).
        assert_eq!(
            evaluate_call_app("Microsoft Teams", None, None),
            CallAppProbe::default()
        );
    }
}
