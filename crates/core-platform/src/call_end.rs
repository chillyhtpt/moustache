//! Call-end decision state machine for meeting auto-stop.
//!
//! Pure logic, no OS calls. The desktop app feeds it timestamped observations
//! (time since the meeting started) and acts on the events it returns. The
//! Windows / macOS probes that produce the observations live elsewhere.
//!
//! Signals, strongest first:
//! 1. [`CallEndSignal::TeamsApi`]: the Teams local API reported
//!    `isInMeeting` true, then false.
//! 2. [`CallEndSignal::AppSession`]: the call app had an active audio session
//!    (capture or render), then none for [`CallEndConfig::session_debounce`].
//! 3. [`CallEndSignal::MeetingWindow`]: a meeting window of the call app was
//!    seen, then none for [`CallEndConfig::window_debounce`], and no voice for
//!    [`CallEndConfig::window_quiet`].
//! 4. [`CallEndSignal::Silence`]: no sustained remote audio and no sustained
//!    mic audio for [`CallEndConfig::silence_stop`] (user setting, default 60 s),
//!    after remote voice was heard at least once.
//!
//! Signals per call app (Windows; macOS and Linux get Teams API + silence only):
//!
//! | App                         | Teams API | App session | Meeting window          | Silence |
//! |-----------------------------|-----------|-------------|-------------------------|---------|
//! | Microsoft Teams (desktop)   | yes       | yes         | "... meeting/call ... \| Microsoft Teams" | yes |
//! | Microsoft Teams (browser)   | yes       | no          | same title rule         | yes     |
//! | Zoom (desktop)              | no        | yes         | "Zoom Meeting"/"Zoom Webinar" | yes |
//! | Webex (desktop)             | no        | yes         | "... Webex ... meeting" | yes     |
//! | Google Meet (browser)       | no        | no          | "Meet - <code>" tab     | yes     |
//! | Slack, Discord (desktop)    | no        | yes         | no                      | yes     |
//! | Slack huddle (browser)      | no        | no          | no                      | yes     |
//! | Manual start, no app found  | yes       | no          | no                      | yes     |
//!
//! Browser audio sessions belong to the browser (any tab), so the app-session
//! signal is off for web apps. A browser window title shows only the active
//! tab, so the meeting-window signal also needs [`CallEndConfig::window_quiet`].
//!
//! A signal arms a stop. The stop happens after [`CallEndConfig::grace`]
//! (15 s) unless the user selects "Keep recording". Keep cancels the armed
//! stop and suppresses that signal for the rest of the meeting. For
//! [`CallEndSignal::Silence`], Keep restarts the silence timer instead.
//!
//! "Voice" means sustained activity: at least [`CallEndConfig::sustained_min`]
//! of active audio inside the last [`CallEndConfig::sustained_window`]. Short
//! sounds, for example notification beeps after the call, are not sustained,
//! so they cannot keep a finished call alive.

use std::collections::VecDeque;
use std::fmt;
use std::time::Duration;

/// Default silence time before the fallback signal fires.
pub const DEFAULT_SILENCE_STOP_SECS: u32 = 60;
/// Lowest allowed silence setting.
pub const MIN_SILENCE_STOP_SECS: u32 = 15;
/// Highest allowed silence setting.
pub const MAX_SILENCE_STOP_SECS: u32 = 600;
/// Time between "Meeting ended" and the stop.
pub const CALL_END_GRACE: Duration = Duration::from_secs(15);
/// Loopback RMS level (about -55 dBFS) above which a 10 ms frame counts as remote audio.
pub const REMOTE_VOICE_RMS: f32 = 0.001_78;
/// Mic RMS level (about -45 dBFS) above which a 10 ms frame counts as mic audio.
pub const MIC_VOICE_RMS: f32 = 0.005_6;

/// Clamps a user value to the allowed silence range.
pub fn clamp_silence_secs(secs: u32) -> u32 {
    secs.clamp(MIN_SILENCE_STOP_SECS, MAX_SILENCE_STOP_SECS)
}

/// Root-mean-square level of one audio frame. Returns 0 for an empty frame.
pub fn frame_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f32 = samples.iter().map(|s| s * s).sum();
    (sum / samples.len() as f32).sqrt()
}

/// Why the machine wants to stop the meeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallEndSignal {
    TeamsApi,
    AppSession,
    MeetingWindow,
    Silence,
}

impl CallEndSignal {
    const ALL: [Self; 4] = [
        Self::TeamsApi,
        Self::AppSession,
        Self::MeetingWindow,
        Self::Silence,
    ];

    fn index(self) -> usize {
        match self {
            Self::TeamsApi => 0,
            Self::AppSession => 1,
            Self::MeetingWindow => 2,
            Self::Silence => 3,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::TeamsApi => "teams-api",
            Self::AppSession => "app-session",
            Self::MeetingWindow => "meeting-window",
            Self::Silence => "silence",
        }
    }
}

impl fmt::Display for CallEndSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Timing of the machine. All values are wall time since the meeting start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallEndConfig {
    /// Fallback: no voice for this long arms a stop.
    pub silence_stop: Duration,
    /// Delay between arm and stop.
    pub grace: Duration,
    /// No active app audio session for this long arms a stop.
    pub session_debounce: Duration,
    /// No meeting window for this long (together with `window_quiet`) arms a stop.
    pub window_debounce: Duration,
    /// The meeting-window signal also needs no voice for this long.
    pub window_quiet: Duration,
    /// Sliding window for the sustained-audio test.
    pub sustained_window: Duration,
    /// Active audio needed inside `sustained_window` to count as voice.
    pub sustained_min: Duration,
}

impl CallEndConfig {
    /// Default timing with the user's silence setting (clamped to 15-600 s).
    pub fn with_silence_secs(secs: u32) -> Self {
        Self {
            silence_stop: Duration::from_secs(u64::from(clamp_silence_secs(secs))),
            ..Self::default()
        }
    }
}

impl Default for CallEndConfig {
    fn default() -> Self {
        Self {
            silence_stop: Duration::from_secs(u64::from(DEFAULT_SILENCE_STOP_SECS)),
            grace: CALL_END_GRACE,
            session_debounce: crate::meetings::CALL_END_DEBOUNCE,
            window_debounce: Duration::from_secs(15),
            window_quiet: Duration::from_secs(30),
            sustained_window: Duration::from_secs(10),
            sustained_min: Duration::from_millis(1_500),
        }
    }
}

/// One timestamped fact about the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observation {
    /// Audio of the period that ends now: how much loopback (remote) and mic
    /// audio was above the voice level. Periods must not overlap.
    Audio {
        remote_active: Duration,
        mic_active: Duration,
    },
    /// Audio sessions of the tracked call app (its process tree). The app
    /// counts as active while either flag is set. The signal is only used after
    /// `capture` was seen once, so the app really held the microphone.
    AppSession { capture: bool, render: bool },
    /// Whether a meeting window of the tracked call app is open.
    MeetingWindow { present: bool },
    /// `meetingState.isInMeeting` from the Teams local API.
    TeamsInMeeting(bool),
}

/// Why an armed stop was cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelReason {
    /// The user selected "Keep recording".
    User,
    /// Sustained voice came back during the grace time (heuristic signals only).
    VoiceResumed,
}

/// Something the caller must log or act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallEndEvent {
    /// An input changed its state. Log it; no action.
    Changed {
        signal: CallEndSignal,
        state: &'static str,
    },
    /// Show "Meeting ended. Stopping in 15 s." with a Keep recording button.
    Armed {
        signal: CallEndSignal,
        stop_in: Duration,
    },
    /// Close the notice; keep recording.
    Cancelled {
        signal: CallEndSignal,
        reason: CancelReason,
    },
    /// Stop the meeting now.
    Stop { signal: CallEndSignal },
}

#[derive(Debug, Clone, Copy)]
struct AudioSample {
    at: Duration,
    remote: Duration,
    mic: Duration,
}

/// The call-end decision state machine. See the module docs.
#[derive(Debug, Clone)]
pub struct CallEndMachine {
    cfg: CallEndConfig,
    audio: VecDeque<AudioSample>,
    remote_voice: bool,
    mic_voice: bool,
    voice_heard: bool,
    last_voice: Duration,
    silence_restart: Duration,
    session_seen: bool,
    session_active: bool,
    session_inactive_since: Option<Duration>,
    window_seen: bool,
    window_present: bool,
    window_absent_since: Option<Duration>,
    teams_in_meeting: Option<bool>,
    teams_seen_in_meeting: bool,
    teams_ended: bool,
    suppressed: [bool; 4],
    pending: Option<(CallEndSignal, Duration)>,
    stopped: bool,
}

impl CallEndMachine {
    pub fn new(cfg: CallEndConfig) -> Self {
        Self {
            cfg,
            audio: VecDeque::new(),
            remote_voice: false,
            mic_voice: false,
            voice_heard: false,
            last_voice: Duration::ZERO,
            silence_restart: Duration::ZERO,
            session_seen: false,
            session_active: false,
            session_inactive_since: None,
            window_seen: false,
            window_present: false,
            window_absent_since: None,
            teams_in_meeting: None,
            teams_seen_in_meeting: false,
            teams_ended: false,
            suppressed: [false; 4],
            pending: None,
            stopped: false,
        }
    }

    pub fn config(&self) -> &CallEndConfig {
        &self.cfg
    }

    /// The signal of the armed stop, if any.
    pub fn pending(&self) -> Option<CallEndSignal> {
        self.pending.map(|(s, _)| s)
    }

    /// True once [`CallEndEvent::Stop`] was returned.
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// Records one observation at `now` (time since the meeting started).
    /// Returns a [`CallEndEvent::Changed`] when an input changed its state.
    pub fn observe(&mut self, now: Duration, obs: Observation) -> Option<CallEndEvent> {
        match obs {
            Observation::Audio {
                remote_active,
                mic_active,
            } => self.observe_audio(now, remote_active, mic_active),
            Observation::AppSession { capture, render } => {
                let active = capture || render;
                let changed = active != self.session_active;
                if capture {
                    self.session_seen = true;
                }
                if active {
                    self.session_inactive_since = None;
                } else if self.session_seen && self.session_inactive_since.is_none() {
                    self.session_inactive_since = Some(now);
                }
                self.session_active = active;
                (changed && self.session_seen).then_some(CallEndEvent::Changed {
                    signal: CallEndSignal::AppSession,
                    state: if active { "active" } else { "inactive" },
                })
            }
            Observation::MeetingWindow { present } => {
                let changed = present != self.window_present;
                if present {
                    self.window_seen = true;
                    self.window_absent_since = None;
                } else if self.window_seen && self.window_absent_since.is_none() {
                    self.window_absent_since = Some(now);
                }
                self.window_present = present;
                (changed && self.window_seen).then_some(CallEndEvent::Changed {
                    signal: CallEndSignal::MeetingWindow,
                    state: if present { "present" } else { "closed" },
                })
            }
            Observation::TeamsInMeeting(in_meeting) => {
                let changed = self.teams_in_meeting != Some(in_meeting);
                self.teams_in_meeting = Some(in_meeting);
                if in_meeting {
                    self.teams_seen_in_meeting = true;
                    self.teams_ended = false;
                } else if self.teams_seen_in_meeting {
                    self.teams_ended = true;
                }
                changed.then_some(CallEndEvent::Changed {
                    signal: CallEndSignal::TeamsApi,
                    state: if in_meeting {
                        "in-meeting"
                    } else {
                        "not-in-meeting"
                    },
                })
            }
        }
    }

    fn observe_audio(
        &mut self,
        now: Duration,
        remote: Duration,
        mic: Duration,
    ) -> Option<CallEndEvent> {
        self.audio.push_back(AudioSample {
            at: now,
            remote,
            mic,
        });
        let horizon = now.saturating_sub(self.cfg.sustained_window);
        while self.audio.front().is_some_and(|s| s.at <= horizon) {
            self.audio.pop_front();
        }
        let remote_sum: Duration = self.audio.iter().map(|s| s.remote).sum();
        let mic_sum: Duration = self.audio.iter().map(|s| s.mic).sum();
        let remote_voice = remote_sum >= self.cfg.sustained_min;
        let mic_voice = mic_sum >= self.cfg.sustained_min;
        if remote_voice {
            self.voice_heard = true;
        }
        if remote_voice || mic_voice {
            self.last_voice = now;
        }
        let was = self.remote_voice || self.mic_voice;
        self.remote_voice = remote_voice;
        self.mic_voice = mic_voice;
        let is = remote_voice || mic_voice;
        (was != is).then_some(CallEndEvent::Changed {
            signal: CallEndSignal::Silence,
            state: if is { "voice" } else { "quiet" },
        })
    }

    fn quiet_for(&self, now: Duration) -> Duration {
        now.saturating_sub(self.last_voice)
    }

    /// The strongest signal that holds at `now` and is not suppressed.
    fn firing(&self, now: Duration) -> Option<CallEndSignal> {
        CallEndSignal::ALL.into_iter().find(|&signal| {
            if self.suppressed[signal.index()] {
                return false;
            }
            match signal {
                CallEndSignal::TeamsApi => self.teams_ended,
                CallEndSignal::AppSession => self
                    .session_inactive_since
                    .is_some_and(|t| now.saturating_sub(t) >= self.cfg.session_debounce),
                CallEndSignal::MeetingWindow => {
                    self.window_absent_since
                        .is_some_and(|t| now.saturating_sub(t) >= self.cfg.window_debounce)
                        && self.quiet_for(now) >= self.cfg.window_quiet
                }
                CallEndSignal::Silence => {
                    self.voice_heard
                        && now.saturating_sub(self.last_voice.max(self.silence_restart))
                            >= self.cfg.silence_stop
                }
            }
        })
    }

    /// Decides at `now`. Call after the observations of a tick.
    pub fn poll(&mut self, now: Duration) -> Option<CallEndEvent> {
        if self.stopped {
            return None;
        }
        if let Some((signal, deadline)) = self.pending {
            let heuristic = matches!(
                signal,
                CallEndSignal::MeetingWindow | CallEndSignal::Silence
            );
            if heuristic && self.remote_voice {
                self.pending = None;
                return Some(CallEndEvent::Cancelled {
                    signal,
                    reason: CancelReason::VoiceResumed,
                });
            }
            if now >= deadline {
                self.pending = None;
                self.stopped = true;
                return Some(CallEndEvent::Stop { signal });
            }
            return None;
        }
        let signal = self.firing(now)?;
        self.pending = Some((signal, now + self.cfg.grace));
        Some(CallEndEvent::Armed {
            signal,
            stop_in: self.cfg.grace,
        })
    }

    /// The user selected "Keep recording". Cancels the armed stop and
    /// suppresses its signal for this meeting; the silence signal restarts its
    /// timer instead.
    pub fn keep_recording(&mut self, now: Duration) -> Option<CallEndEvent> {
        let (signal, _) = self.pending.take()?;
        if signal == CallEndSignal::Silence {
            self.silence_restart = now;
        } else {
            self.suppressed[signal.index()] = true;
        }
        Some(CallEndEvent::Cancelled {
            signal,
            reason: CancelReason::User,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICK: Duration = Duration::from_secs(4);

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    /// Feeds one 4 s tick of audio and returns the poll result.
    fn tick(
        m: &mut CallEndMachine,
        now: Duration,
        remote_ms: u64,
        mic_ms: u64,
    ) -> Option<CallEndEvent> {
        m.observe(
            now,
            Observation::Audio {
                remote_active: Duration::from_millis(remote_ms),
                mic_active: Duration::from_millis(mic_ms),
            },
        );
        m.poll(now)
    }

    /// Runs ticks from `from` (exclusive) to `to` (inclusive) and returns the first event
    /// other than `Changed` with its time.
    fn run(
        m: &mut CallEndMachine,
        from: Duration,
        to: Duration,
        mut audio: impl FnMut(Duration) -> (u64, u64),
    ) -> Option<(Duration, CallEndEvent)> {
        let mut now = from + TICK;
        while now <= to {
            let (r, mic) = audio(now);
            if let Some(ev) = tick(m, now, r, mic) {
                return Some((now, ev));
            }
            now += TICK;
        }
        None
    }

    fn machine(silence: u32) -> CallEndMachine {
        CallEndMachine::new(CallEndConfig::with_silence_secs(silence))
    }

    #[test]
    fn mid_call_ten_second_silences_do_not_stop() {
        let mut m = machine(60);
        // 30 minutes: 20 s of talk, then 10 s of silence, over and over.
        let ev = run(&mut m, Duration::ZERO, secs(1800), |now| {
            if now.as_secs() % 30 < 20 {
                (3_000, 0)
            } else {
                (0, 0)
            }
        });
        assert_eq!(ev, None);
        assert_eq!(m.pending(), None);
    }

    #[test]
    fn manual_start_without_app_stops_after_silence_plus_grace() {
        let mut m = machine(60);
        // Call audio for 2 minutes, then the call ends (loopback and mic silent).
        let talk_end = secs(120);
        let (armed_at, ev) = run(&mut m, Duration::ZERO, secs(600), |now| {
            if now <= talk_end {
                (3_000, 1_000)
            } else {
                (0, 0)
            }
        })
        .expect("armed");
        assert_eq!(
            ev,
            CallEndEvent::Armed {
                signal: CallEndSignal::Silence,
                stop_in: CALL_END_GRACE
            }
        );
        // Voice stops counting once the 10 s window holds less than 1.5 s.
        assert!(armed_at >= talk_end + secs(60), "armed at {armed_at:?}");
        assert!(
            armed_at <= talk_end + secs(60) + secs(10) + TICK,
            "armed at {armed_at:?}"
        );
        let (stop_at, ev) = run(&mut m, armed_at, secs(900), |_| (0, 0)).expect("stop");
        assert_eq!(
            ev,
            CallEndEvent::Stop {
                signal: CallEndSignal::Silence
            }
        );
        assert!(stop_at >= armed_at + CALL_END_GRACE);
        assert!(stop_at < armed_at + CALL_END_GRACE + TICK);
        assert!(m.is_stopped());
        assert_eq!(m.poll(stop_at + secs(100)), None);
    }

    #[test]
    fn silence_does_not_fire_before_any_remote_voice() {
        let mut m = machine(15);
        // Waiting for the others to join: nothing on the loopback for 5 minutes.
        assert_eq!(run(&mut m, Duration::ZERO, secs(300), |_| (0, 0)), None);
    }

    #[test]
    fn teams_api_in_meeting_false_stops_first() {
        let mut m = machine(60);
        assert!(
            m.observe(secs(1), Observation::TeamsInMeeting(true))
                .is_some()
        );
        m.observe(
            secs(1),
            Observation::AppSession {
                capture: true,
                render: true,
            },
        );
        m.observe(secs(1), Observation::MeetingWindow { present: true });
        assert_eq!(run(&mut m, Duration::ZERO, secs(60), |_| (3_000, 0)), None);
        // The call ends: every signal goes false at the same time.
        let t = secs(64);
        m.observe(t, Observation::TeamsInMeeting(false));
        m.observe(
            t,
            Observation::AppSession {
                capture: false,
                render: false,
            },
        );
        m.observe(t, Observation::MeetingWindow { present: false });
        assert_eq!(
            tick(&mut m, t, 0, 0),
            Some(CallEndEvent::Armed {
                signal: CallEndSignal::TeamsApi,
                stop_in: CALL_END_GRACE
            })
        );
        let (at, ev) = run(&mut m, t, secs(200), |_| (0, 0)).expect("stop");
        assert_eq!(
            ev,
            CallEndEvent::Stop {
                signal: CallEndSignal::TeamsApi
            }
        );
        assert_eq!(at, t + secs(16));
    }

    #[test]
    fn teams_api_false_without_prior_true_is_ignored() {
        let mut m = machine(600);
        m.observe(secs(1), Observation::TeamsInMeeting(false));
        assert_eq!(m.poll(secs(1)), None);
    }

    #[test]
    fn app_session_inactive_for_debounce_arms() {
        let mut m = machine(600);
        m.observe(
            secs(4),
            Observation::AppSession {
                capture: true,
                render: true,
            },
        );
        m.observe(
            secs(8),
            Observation::AppSession {
                capture: false,
                render: false,
            },
        );
        assert_eq!(m.poll(secs(20)), None);
        // A short drop (mute / rejoin) resets the debounce.
        m.observe(
            secs(20),
            Observation::AppSession {
                capture: true,
                render: true,
            },
        );
        m.observe(
            secs(24),
            Observation::AppSession {
                capture: false,
                render: false,
            },
        );
        assert_eq!(m.poll(secs(36)), None);
        assert_eq!(
            m.poll(secs(40)),
            Some(CallEndEvent::Armed {
                signal: CallEndSignal::AppSession,
                stop_in: CALL_END_GRACE
            })
        );
    }

    #[test]
    fn app_session_never_active_never_fires() {
        let mut m = machine(600);
        for s in (0..300).step_by(4) {
            assert_eq!(
                m.observe(
                    secs(s),
                    Observation::AppSession {
                        capture: false,
                        render: false
                    }
                ),
                None
            );
            assert_eq!(m.poll(secs(s)), None);
        }
    }

    #[test]
    fn render_only_app_session_never_fires() {
        // A call app that only played a sound (no microphone) is not a call.
        let mut m = machine(600);
        m.observe(
            secs(0),
            Observation::AppSession {
                capture: false,
                render: true,
            },
        );
        m.observe(
            secs(4),
            Observation::AppSession {
                capture: false,
                render: false,
            },
        );
        assert_eq!(m.poll(secs(100)), None);
    }

    #[test]
    fn meeting_window_needs_window_seen_closed_and_quiet() {
        let mut m = machine(600);
        // Never seen: absent windows do nothing.
        m.observe(secs(4), Observation::MeetingWindow { present: false });
        assert_eq!(tick(&mut m, secs(4), 3_000, 0), None);
        m.observe(secs(8), Observation::MeetingWindow { present: true });
        assert_eq!(tick(&mut m, secs(8), 3_000, 0), None);
        // Closed, but remote voice continues (for example tab switch in a browser).
        m.observe(secs(12), Observation::MeetingWindow { present: false });
        assert_eq!(run(&mut m, secs(12), secs(60), |_| (3_000, 0)), None);
        // The voice stops: arms once the quiet time passes.
        let (at, ev) = run(&mut m, secs(60), secs(200), |_| (0, 0)).expect("armed");
        assert_eq!(
            ev,
            CallEndEvent::Armed {
                signal: CallEndSignal::MeetingWindow,
                stop_in: CALL_END_GRACE
            }
        );
        assert!(at >= secs(90) && at <= secs(100), "armed at {at:?}");
    }

    #[test]
    fn keep_recording_cancels_and_suppresses_that_signal() {
        let mut m = machine(60);
        m.observe(secs(1), Observation::TeamsInMeeting(true));
        assert_eq!(run(&mut m, Duration::ZERO, secs(40), |_| (3_000, 0)), None);
        m.observe(secs(44), Observation::TeamsInMeeting(false));
        assert!(matches!(
            tick(&mut m, secs(44), 3_000, 0),
            Some(CallEndEvent::Armed {
                signal: CallEndSignal::TeamsApi,
                ..
            })
        ));
        assert_eq!(
            m.keep_recording(secs(50)),
            Some(CallEndEvent::Cancelled {
                signal: CallEndSignal::TeamsApi,
                reason: CancelReason::User
            })
        );
        assert_eq!(m.keep_recording(secs(51)), None, "nothing armed");
        // Teams API stays suppressed while people keep talking.
        assert_eq!(run(&mut m, secs(48), secs(300), |_| (3_000, 0)), None);
        // Other signals still work later: silence after the talk ends.
        let (_, ev) = run(&mut m, secs(300), secs(600), |_| (0, 0)).expect("silence");
        assert!(matches!(
            ev,
            CallEndEvent::Armed {
                signal: CallEndSignal::Silence,
                ..
            }
        ));
    }

    #[test]
    fn keep_recording_restarts_the_silence_timer() {
        let mut m = machine(60);
        assert_eq!(run(&mut m, Duration::ZERO, secs(20), |_| (3_000, 0)), None);
        let (armed_at, _) = run(&mut m, secs(20), secs(200), |_| (0, 0)).expect("armed");
        let keep_at = armed_at + secs(4);
        assert!(m.keep_recording(keep_at).is_some());
        let (again, ev) = run(&mut m, keep_at, secs(600), |_| (0, 0)).expect("armed again");
        assert!(matches!(
            ev,
            CallEndEvent::Armed {
                signal: CallEndSignal::Silence,
                ..
            }
        ));
        assert!(again >= keep_at + secs(60) && again < keep_at + secs(60) + TICK);
    }

    #[test]
    fn notification_beeps_after_the_call_do_not_keep_it_alive() {
        let mut m = machine(60);
        let talk_end = secs(300);
        // After the call: a 400 ms beep every 8 s (chat notifications), and
        // low comfort noise that never reaches the voice level.
        let ev = run(&mut m, Duration::ZERO, secs(900), |now| {
            if now <= talk_end {
                (3_500, 500)
            } else if now.as_secs() % 8 == 0 {
                (400, 0)
            } else {
                (0, 0)
            }
        });
        let (at, ev) = ev.expect("armed");
        assert_eq!(
            ev,
            CallEndEvent::Armed {
                signal: CallEndSignal::Silence,
                stop_in: CALL_END_GRACE
            }
        );
        assert!(at <= talk_end + secs(60) + secs(16), "armed at {at:?}");
        let (_, ev) = run(&mut m, at, secs(1000), |now| {
            if now.as_secs() % 8 == 0 {
                (400, 0)
            } else {
                (0, 0)
            }
        })
        .expect("stop");
        assert_eq!(
            ev,
            CallEndEvent::Stop {
                signal: CallEndSignal::Silence
            }
        );
    }

    #[test]
    fn voice_during_grace_cancels_heuristic_signals_only() {
        let mut m = machine(60);
        assert_eq!(run(&mut m, Duration::ZERO, secs(20), |_| (3_000, 0)), None);
        let (armed_at, _) = run(&mut m, secs(20), secs(200), |_| (0, 0)).expect("armed");
        assert_eq!(
            tick(&mut m, armed_at + TICK, 3_000, 0),
            Some(CallEndEvent::Cancelled {
                signal: CallEndSignal::Silence,
                reason: CancelReason::VoiceResumed
            })
        );

        // The app-session signal is not cancelled by loopback audio (for example a video).
        let mut m = machine(600);
        m.observe(
            secs(0),
            Observation::AppSession {
                capture: true,
                render: true,
            },
        );
        m.observe(
            secs(4),
            Observation::AppSession {
                capture: false,
                render: false,
            },
        );
        assert!(matches!(
            m.poll(secs(20)),
            Some(CallEndEvent::Armed {
                signal: CallEndSignal::AppSession,
                ..
            })
        ));
        assert_eq!(tick(&mut m, secs(24), 3_000, 0), None);
        assert_eq!(
            tick(&mut m, secs(36), 3_000, 0),
            Some(CallEndEvent::Stop {
                signal: CallEndSignal::AppSession
            })
        );
    }

    #[test]
    fn silence_setting_is_clamped() {
        assert_eq!(clamp_silence_secs(1), 15);
        assert_eq!(clamp_silence_secs(60), 60);
        assert_eq!(clamp_silence_secs(10_000), 600);
        assert_eq!(
            CallEndConfig::with_silence_secs(5).silence_stop,
            Duration::from_secs(15)
        );
    }

    #[test]
    fn frame_rms_levels() {
        assert_eq!(frame_rms(&[]), 0.0);
        let quiet = vec![0.000_5f32; 160];
        assert!(frame_rms(&quiet) < REMOTE_VOICE_RMS);
        let speech = vec![0.05f32; 160];
        assert!(frame_rms(&speech) > MIC_VOICE_RMS);
    }
}
