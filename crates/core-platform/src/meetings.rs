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

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use specta::Type;

/// Continuous absence of `AudioSessionStateActive` before a tracked call auto-stops (16 s, within 15-20 s).
pub const CALL_END_DEBOUNCE: Duration = Duration::from_secs(16);

/// Debounces transient capture-session drops (mute / rejoin) before ending a tracked call.
#[derive(Debug, Clone)]
pub struct CallEndDebouncer {
    threshold: Duration,
    inactive_since: Option<Instant>,
}

impl Default for CallEndDebouncer {
    fn default() -> Self {
        Self::new(CALL_END_DEBOUNCE)
    }
}

impl CallEndDebouncer {
    pub fn new(threshold: Duration) -> Self {
        Self {
            threshold,
            inactive_since: None,
        }
    }

    /// Updates state from the latest active-call probe at `now`.
    /// Returns `true` once `tracked_app` has no `AudioSessionStateActive` session
    /// continuously for `>= threshold`.
    pub fn poll_at(
        &mut self,
        tracked_app: &str,
        detected: Option<&DetectedCall>,
        now: Instant,
    ) -> bool {
        let still_active = detected.is_some_and(|c| c.app.eq_ignore_ascii_case(tracked_app));
        if still_active {
            self.inactive_since = None;
            return false;
        }
        let since = *self.inactive_since.get_or_insert(now);
        now.duration_since(since) >= self.threshold
    }

    pub fn reset(&mut self) {
        self.inactive_since = None;
    }
}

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
    fn call_end_debouncer_requires_continuous_inactivity_of_15_to_20s() {
        let mut debouncer = CallEndDebouncer::new(CALL_END_DEBOUNCE);
        let teams = DetectedCall {
            app: "Microsoft Teams".into(),
        };
        let t0 = Instant::now();

        // Active session keeps recording.
        assert!(!debouncer.poll_at("Microsoft Teams", Some(&teams), t0));
        // Brief drop (< 15s) keeps recording and resets if session returns.
        assert!(!debouncer.poll_at("Microsoft Teams", None, t0 + Duration::from_secs(1)));
        assert!(!debouncer.poll_at("Microsoft Teams", None, t0 + Duration::from_secs(12)));
        assert!(!debouncer.poll_at(
            "Microsoft Teams",
            Some(&teams),
            t0 + Duration::from_secs(13)
        ));

        // Sustained inactivity (>= 16s) triggers auto-stop.
        assert!(!debouncer.poll_at("Microsoft Teams", None, t0 + Duration::from_secs(20)));
        assert!(!debouncer.poll_at("Microsoft Teams", None, t0 + Duration::from_secs(34)));
        assert!(debouncer.poll_at("Microsoft Teams", None, t0 + Duration::from_secs(36)));
    }
}
