//! Meeting mic mute: a manual mute in Moustache plus a best-effort sync with the
//! mute button of Microsoft Teams.
//!
//! While the mic is muted, the meeting worker feeds silence instead of the mic
//! audio, so nothing you say is transcribed. The loopback (the other people)
//! keeps recording.
//!
//! Teams sync uses the local third-party app API of the Teams desktop client
//! (`ws://127.0.0.1:8124`). The user turns it on in Teams (Settings > Privacy >
//! Third-party app API > Manage API) and allows Moustache once when Teams asks.
//! Microsoft announced the retirement of this API (message center MC1266901).
//! When it is off, gone or does not answer, the sync stays in
//! [`TeamsMuteSync::NotConnected`] and only the manual mute applies.
//!
//! The same connection also reports `meetingState.isInMeeting`, which the
//! call-end detector uses as its first signal. The connection runs for the
//! detector even when the mute sync setting is off; the mute is then ignored.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use specta::Type;
use tokio_tungstenite::tungstenite::Message;

const TEAMS_API_URL: &str = "ws://127.0.0.1:8124";
const TEAMS_PROTOCOL_VERSION: &str = "2.0.0";
const TEAMS_TOKEN_ACCOUNT: &str = "teams_local_api_token";
const RECONNECT_DELAY: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Mute state that Teams reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum TeamsState {
    Unknown = 0,
    Unmuted = 1,
    Muted = 2,
}

/// How far the Teams mute sync got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, Default)]
#[serde(rename_all = "camelCase")]
pub enum TeamsMuteSync {
    /// The setting is off.
    #[default]
    Off,
    /// Teams does not answer on the local API (API off, Teams closed, or retired).
    NotConnected,
    /// Connected, but Teams has not reported a meeting yet (or waits for "Allow").
    Connected,
    /// Teams reports its mute button.
    Synced,
}

impl TeamsMuteSync {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::NotConnected,
            2 => Self::Connected,
            3 => Self::Synced,
            _ => Self::Off,
        }
    }

    fn as_u8(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::NotConnected => 1,
            Self::Connected => 2,
            Self::Synced => 3,
        }
    }
}

/// Shared mute state of the running meeting.
#[derive(Debug, Default)]
pub struct MicMute {
    manual: AtomicBool,
    teams: AtomicU8,
    sync: AtomicU8,
    /// The user wants the Teams mute followed (setting).
    follow: AtomicBool,
    /// `isInMeeting` from Teams: 0 unknown, 1 in a meeting, 2 not in a meeting.
    in_meeting: AtomicU8,
}

impl MicMute {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// True while mic audio must not be transcribed.
    pub fn is_muted(&self) -> bool {
        self.manual.load(Ordering::Relaxed) || self.teams_muted()
    }

    pub fn manual(&self) -> bool {
        self.manual.load(Ordering::Relaxed)
    }

    pub fn teams_muted(&self) -> bool {
        self.follow.load(Ordering::Relaxed)
            && self.teams.load(Ordering::Relaxed) == TeamsState::Muted as u8
    }

    pub fn sync(&self) -> TeamsMuteSync {
        if !self.follow.load(Ordering::Relaxed) {
            return TeamsMuteSync::Off;
        }
        TeamsMuteSync::from_u8(self.sync.load(Ordering::Relaxed))
    }

    /// Whether the Teams local API answers. `None` while no connection was tried.
    pub fn api_available(&self) -> Option<bool> {
        match TeamsMuteSync::from_u8(self.sync.load(Ordering::Relaxed)) {
            TeamsMuteSync::Off => None,
            TeamsMuteSync::NotConnected => Some(false),
            TeamsMuteSync::Connected | TeamsMuteSync::Synced => Some(true),
        }
    }

    /// Last `isInMeeting` that Teams reported. `None` when unknown or disconnected.
    pub fn in_meeting(&self) -> Option<bool> {
        match self.in_meeting.load(Ordering::Relaxed) {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }

    fn set_in_meeting(&self, v: Option<bool>) {
        let raw = match v {
            None => 0,
            Some(true) => 1,
            Some(false) => 2,
        };
        self.in_meeting.store(raw, Ordering::Relaxed);
    }

    /// Returns true when the value changed.
    pub fn set_manual(&self, muted: bool) -> bool {
        self.manual.swap(muted, Ordering::Relaxed) != muted
    }

    /// Clears everything for a new meeting. `sync_enabled`: follow the Teams mute.
    pub fn reset(&self, sync_enabled: bool) {
        self.manual.store(false, Ordering::Relaxed);
        self.follow.store(sync_enabled, Ordering::Relaxed);
        self.set_in_meeting(None);
        self.teams
            .store(TeamsState::Unknown as u8, Ordering::Relaxed);
        let sync = if sync_enabled {
            TeamsMuteSync::NotConnected
        } else {
            TeamsMuteSync::Off
        };
        self.sync.store(sync.as_u8(), Ordering::Relaxed);
    }

    /// Returns true when the visible state changed.
    fn set_teams(&self, state: TeamsState, sync: TeamsMuteSync) -> bool {
        let a = self.teams.swap(state as u8, Ordering::Relaxed) != state as u8;
        let b = self.sync.swap(sync.as_u8(), Ordering::Relaxed) != sync.as_u8();
        (a || b) && self.follow.load(Ordering::Relaxed)
    }
}

/// Fields of a Teams `meetingUpdate` that the sync uses.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ServerMessage {
    token_refresh: Option<String>,
    meeting_update: Option<MeetingUpdate>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MeetingUpdate {
    meeting_state: Option<MeetingState>,
    meeting_permissions: Option<MeetingPermissions>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MeetingState {
    is_muted: bool,
    is_in_meeting: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MeetingPermissions {
    can_pair: bool,
}

/// What one server message means for the sync.
#[derive(Debug, PartialEq, Eq)]
struct Decoded {
    state: Option<TeamsState>,
    in_meeting: Option<bool>,
    token: Option<String>,
    can_pair: bool,
}

fn decode(text: &str) -> Option<Decoded> {
    let msg: ServerMessage = serde_json::from_str(text).ok()?;
    let mut out = Decoded {
        state: None,
        in_meeting: None,
        token: msg.token_refresh.filter(|t| !t.trim().is_empty()),
        can_pair: false,
    };
    if let Some(update) = msg.meeting_update {
        out.can_pair = update.meeting_permissions.is_some_and(|p| p.can_pair);
        if let Some(st) = update.meeting_state {
            out.in_meeting = Some(st.is_in_meeting);
            out.state = Some(match (st.is_in_meeting, st.is_muted) {
                (false, _) => TeamsState::Unknown,
                (true, true) => TeamsState::Muted,
                (true, false) => TeamsState::Unmuted,
            });
        }
    }
    Some(out)
}

fn connect_url(token: &str) -> String {
    let enc = |v: &str| {
        v.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    format!(
        "{TEAMS_API_URL}?token={}&protocol-version={TEAMS_PROTOCOL_VERSION}&manufacturer=Moustache&device=Moustache&app=Moustache&app-version={}",
        enc(token),
        enc(env!("CARGO_PKG_VERSION")),
    )
}

/// Keeps the Teams mute and `isInMeeting` in `mute` up to date until the task is aborted.
/// `on_change` runs after every visible change.
pub async fn run_teams_sync(mute: Arc<MicMute>, on_change: Arc<dyn Fn() + Send + Sync>) {
    let mut logged_unavailable = false;
    loop {
        let token = core_voice::read_api_key(TEAMS_TOKEN_ACCOUNT).unwrap_or_default();
        let url = connect_url(&token);
        let conn =
            tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(url)).await;
        let ws = match conn {
            Ok(Ok((ws, _))) => ws,
            _ => {
                if !logged_unavailable {
                    tracing::info!(
                        "Teams local API not available; meeting mute follows Moustache only"
                    );
                    logged_unavailable = true;
                }
                mute.set_in_meeting(None);
                if mute.set_teams(TeamsState::Unknown, TeamsMuteSync::NotConnected) {
                    on_change();
                }
                tokio::time::sleep(RECONNECT_DELAY).await;
                continue;
            }
        };
        logged_unavailable = false;
        tracing::info!(paired = !token.is_empty(), "Teams local API connected");
        if mute.set_teams(TeamsState::Unknown, TeamsMuteSync::Connected) {
            on_change();
        }
        let (mut tx, mut rx) = ws.split();
        let mut request_id = 1u32;
        let mut pair_requested = !token.is_empty();
        let query =
            serde_json::json!({"action": "query-state", "parameters": {}, "requestId": request_id});
        let _ = tx.send(Message::text(query.to_string())).await;
        while let Some(msg) = rx.next().await {
            let text = match msg {
                Ok(Message::Text(t)) => t.to_string(),
                Ok(Message::Close(_)) | Err(_) => break,
                Ok(_) => continue,
            };
            let Some(d) = decode(&text) else { continue };
            if let Some(t) = d.token {
                if let Err(err) = core_voice::save_api_key(TEAMS_TOKEN_ACCOUNT, &t) {
                    tracing::warn!("could not store the Teams API token: {err}");
                } else {
                    tracing::info!("Teams local API paired");
                }
                pair_requested = true;
            }
            if d.can_pair && !pair_requested {
                // Teams shows "Allow / Block" for Moustache once.
                request_id += 1;
                let pair = serde_json::json!({"action": "pair", "parameters": {}, "requestId": request_id});
                let _ = tx.send(Message::text(pair.to_string())).await;
                pair_requested = true;
            }
            if let Some(in_meeting) = d.in_meeting
                && mute.in_meeting() != Some(in_meeting)
            {
                tracing::info!(
                    in_meeting,
                    "call-end: Teams API meetingState.isInMeeting changed"
                );
                mute.set_in_meeting(Some(in_meeting));
            }
            if let Some(state) = d.state {
                let sync = if state == TeamsState::Unknown {
                    TeamsMuteSync::Connected
                } else {
                    TeamsMuteSync::Synced
                };
                if mute.set_teams(state, sync) {
                    tracing::info!(
                        teams_muted = state == TeamsState::Muted,
                        "Teams mute changed"
                    );
                    on_change();
                }
            }
        }
        tracing::info!("Teams local API disconnected");
        mute.set_in_meeting(None);
        if mute.set_teams(TeamsState::Unknown, TeamsMuteSync::NotConnected) {
            on_change();
        }
        tokio::time::sleep(RECONNECT_DELAY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_mute_state_and_token() {
        let d = decode(
            r#"{"meetingUpdate":{"meetingState":{"isMuted":true,"isInMeeting":true,"isVideoOn":false},"meetingPermissions":{"canToggleMute":true,"canPair":false}}}"#,
        )
        .expect("valid message");
        assert_eq!(d.state, Some(TeamsState::Muted));
        assert_eq!(d.in_meeting, Some(true));
        let d =
            decode(r#"{"meetingUpdate":{"meetingState":{"isMuted":true,"isInMeeting":false}}}"#)
                .expect("valid message");
        assert_eq!(
            d.state,
            Some(TeamsState::Unknown),
            "not in a meeting: no mute"
        );
        assert_eq!(d.in_meeting, Some(false));
        let d = decode(r#"{"tokenRefresh":"abc-123"}"#).expect("valid message");
        assert_eq!(d.token.as_deref(), Some("abc-123"));
        assert_eq!(d.state, None);
        assert!(decode("not json").is_none());
    }

    #[test]
    fn manual_or_teams_mute_silences_the_mic() {
        let m = MicMute::new();
        m.reset(true);
        assert!(!m.is_muted());
        assert_eq!(m.sync(), TeamsMuteSync::NotConnected);
        assert!(m.set_manual(true));
        assert!(m.is_muted());
        assert!(!m.set_manual(true), "no change");
        m.set_manual(false);
        m.set_teams(TeamsState::Muted, TeamsMuteSync::Synced);
        assert!(m.is_muted());
        assert_eq!(m.sync(), TeamsMuteSync::Synced);
        m.set_teams(TeamsState::Unknown, TeamsMuteSync::NotConnected);
        assert!(
            !m.is_muted(),
            "lost connection: the mic is transcribed again"
        );
        m.reset(false);
        assert_eq!(m.sync(), TeamsMuteSync::Off);
    }

    #[test]
    fn without_mute_sync_the_api_only_reports_meeting_state() {
        let m = MicMute::new();
        m.reset(false);
        assert_eq!(m.api_available(), None);
        assert!(!m.set_teams(TeamsState::Muted, TeamsMuteSync::Synced));
        assert!(!m.is_muted(), "the Teams mute is not followed");
        assert_eq!(m.sync(), TeamsMuteSync::Off);
        assert_eq!(m.api_available(), Some(true));
        m.set_in_meeting(Some(true));
        assert_eq!(m.in_meeting(), Some(true));
        m.set_teams(TeamsState::Unknown, TeamsMuteSync::NotConnected);
        assert_eq!(m.api_available(), Some(false));
        m.reset(true);
        assert_eq!(m.in_meeting(), None);
    }

    #[test]
    fn url_carries_the_encoded_token() {
        let u = connect_url("a b&c");
        assert!(u.starts_with("ws://127.0.0.1:8124?token=a%20b%26c&protocol-version=2.0.0"));
    }
}
