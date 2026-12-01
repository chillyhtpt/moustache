//! Pure, clock-injected Universal Key (Caps Lock) gesture state machine.
//!
//! Zero arbitrary RMS silence cutoffs:
//! - Hold (>250 ms) => Push-to-Talk, finalizes on release.
//! - Quick Double-Tap (second press within 300 ms) => toggles Hands-Free Lock,
//!   ending only on explicit tap, HUD stop click, or Smart-Turn completion.
//! - Single accidental short tap (<250 ms) => silently cancels pending capture
//!   on timeout (never locks hands-free), optionally forwarding native Caps Lock.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use specta::Type;

pub const DEFAULT_HOLD_THRESHOLD_MS: u32 = 250;
pub const DEFAULT_DOUBLE_TAP_WINDOW_MS: u32 = 300;

/// Controls what happens when the user performs a single brief (<250 ms)
/// Caps Lock tap and does not follow it with a second tap within 300 ms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, Default)]
#[serde(rename_all = "camelCase")]
pub enum SingleTapPolicy {
    /// Cancel pending capture quietly and ignore the accidental tap.
    #[default]
    Ignore,
    /// Cancel pending capture quietly and forward a synthetic native Caps Lock toggle.
    ToggleNativeCapsLock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct GestureConfig {
    pub hold_threshold_ms: u32,
    pub double_tap_window_ms: u32,
    pub single_tap_policy: SingleTapPolicy,
}

impl Default for GestureConfig {
    fn default() -> Self {
        Self {
            hold_threshold_ms: DEFAULT_HOLD_THRESHOLD_MS,
            double_tap_window_ms: DEFAULT_DOUBLE_TAP_WINDOW_MS,
            single_tap_policy: SingleTapPolicy::Ignore,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapsLockInput {
    KeyDown,
    KeyUp,
    DoubleTapTimeout(u64),
    /// Click on the idle floating bar: start hands-free dictation.
    HudStartClicked,
    HudStopClicked,
    HudCancelClicked,
    SemanticTurnCompleted,
    ProcessingCompleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingKind {
    PushToTalk,
    HandsFree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapsLockCommand {
    /// Open on-demand microphone capture immediately on key-down.
    StartCapture(RecordingKind),
    /// Promote an active pending capture into Hands-Free Lock.
    EnterHandsFreeLock,
    /// Arm the 300 ms timer to detect a double-tap vs single short tap.
    ArmDoubleTapTimer { token: u64, after: Duration },
    /// Finish capture and run transcription + paste pipeline.
    FinishCapture,
    /// Abort pending/active capture silently (accidental short tap or user cancel).
    CancelCapture { pass_through_caps_lock: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapsLockPhase {
    Idle,
    Holding { pressed_at: Instant },
    AwaitingSecondTap { token: u64 },
    HandsFreeLocked,
    Processing,
}

/// Deterministic, clock-free Caps Lock gesture state machine.
#[derive(Debug)]
pub struct CapsLockStateMachine {
    phase: CapsLockPhase,
    config: GestureConfig,
    next_token: u64,
}

impl Default for CapsLockStateMachine {
    fn default() -> Self {
        Self::new(GestureConfig::default())
    }
}

impl CapsLockStateMachine {
    pub fn new(config: GestureConfig) -> Self {
        Self {
            phase: CapsLockPhase::Idle,
            config,
            next_token: 0,
        }
    }

    pub fn set_config(&mut self, config: GestureConfig) {
        self.config = config;
    }

    pub fn phase(&self) -> CapsLockPhase {
        self.phase
    }

    pub fn handle(&mut self, input: CapsLockInput, now: Instant) -> Vec<CapsLockCommand> {
        use CapsLockCommand as Cmd;
        use CapsLockInput as In;
        use CapsLockPhase as Ph;

        match (self.phase, input) {
            (Ph::Idle, In::KeyDown) => {
                self.phase = Ph::Holding { pressed_at: now };
                vec![Cmd::StartCapture(RecordingKind::PushToTalk)]
            }

            (Ph::Idle, In::HudStartClicked) => {
                self.phase = Ph::HandsFreeLocked;
                vec![Cmd::StartCapture(RecordingKind::HandsFree)]
            }

            (Ph::Holding { pressed_at }, In::KeyUp) => {
                let held = now.duration_since(pressed_at);
                if held >= Duration::from_millis(u64::from(self.config.hold_threshold_ms)) {
                    self.phase = Ph::Processing;
                    vec![Cmd::FinishCapture]
                } else {
                    self.next_token += 1;
                    let token = self.next_token;
                    self.phase = Ph::AwaitingSecondTap { token };
                    vec![Cmd::ArmDoubleTapTimer {
                        token,
                        after: Duration::from_millis(u64::from(self.config.double_tap_window_ms)),
                    }]
                }
            }

            (Ph::AwaitingSecondTap { .. }, In::KeyDown) => {
                self.phase = Ph::HandsFreeLocked;
                vec![Cmd::EnterHandsFreeLock]
            }

            (Ph::AwaitingSecondTap { token }, In::DoubleTapTimeout(fired)) if fired == token => {
                self.phase = Ph::Idle;
                let pass_through =
                    self.config.single_tap_policy == SingleTapPolicy::ToggleNativeCapsLock;
                vec![Cmd::CancelCapture {
                    pass_through_caps_lock: pass_through,
                }]
            }

            (Ph::HandsFreeLocked, In::KeyDown | In::HudStopClicked | In::SemanticTurnCompleted) => {
                self.phase = Ph::Processing;
                vec![Cmd::FinishCapture]
            }

            (
                Ph::Holding { .. } | Ph::AwaitingSecondTap { .. } | Ph::HandsFreeLocked,
                In::HudCancelClicked,
            ) => {
                self.phase = Ph::Idle;
                vec![Cmd::CancelCapture {
                    pass_through_caps_lock: false,
                }]
            }

            (Ph::Processing, In::ProcessingCompleted) => {
                self.phase = Ph::Idle;
                Vec::new()
            }

            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(policy: SingleTapPolicy) -> (CapsLockStateMachine, Instant) {
        let cfg = GestureConfig {
            single_tap_policy: policy,
            ..GestureConfig::default()
        };
        (CapsLockStateMachine::new(cfg), Instant::now())
    }

    #[test]
    fn hold_over_250ms_runs_push_to_talk_and_finishes_on_release() {
        let (mut sm, t0) = machine(SingleTapPolicy::Ignore);
        assert_eq!(
            sm.handle(CapsLockInput::KeyDown, t0),
            vec![CapsLockCommand::StartCapture(RecordingKind::PushToTalk)]
        );
        let t1 = t0 + Duration::from_millis(260);
        assert_eq!(
            sm.handle(CapsLockInput::KeyUp, t1),
            vec![CapsLockCommand::FinishCapture]
        );
        assert_eq!(sm.phase(), CapsLockPhase::Processing);
        assert!(sm.handle(CapsLockInput::ProcessingCompleted, t1).is_empty());
        assert_eq!(sm.phase(), CapsLockPhase::Idle);
    }

    #[test]
    fn accidental_single_short_tap_cancels_never_locks_hands_free() {
        let (mut sm, t0) = machine(SingleTapPolicy::Ignore);
        assert_eq!(
            sm.handle(CapsLockInput::KeyDown, t0),
            vec![CapsLockCommand::StartCapture(RecordingKind::PushToTalk)]
        );
        let cmds = sm.handle(CapsLockInput::KeyUp, t0 + Duration::from_millis(80));
        assert_eq!(cmds.len(), 1);
        let CapsLockCommand::ArmDoubleTapTimer { token, after } = cmds[0] else {
            unreachable!("expected ArmDoubleTapTimer, got {cmds:?}");
        };
        assert_eq!(after, Duration::from_millis(300));
        assert_eq!(
            sm.handle(
                CapsLockInput::DoubleTapTimeout(token),
                t0 + Duration::from_millis(385)
            ),
            vec![CapsLockCommand::CancelCapture {
                pass_through_caps_lock: false
            }]
        );
        assert_eq!(sm.phase(), CapsLockPhase::Idle);
    }

    #[test]
    fn single_short_tap_can_pass_through_native_caps_lock_when_configured() {
        let (mut sm, t0) = machine(SingleTapPolicy::ToggleNativeCapsLock);
        sm.handle(CapsLockInput::KeyDown, t0);
        let cmds = sm.handle(CapsLockInput::KeyUp, t0 + Duration::from_millis(90));
        assert_eq!(cmds.len(), 1);
        let CapsLockCommand::ArmDoubleTapTimer { token, .. } = cmds[0] else {
            unreachable!("expected ArmDoubleTapTimer, got {cmds:?}");
        };
        assert_eq!(
            sm.handle(
                CapsLockInput::DoubleTapTimeout(token),
                t0 + Duration::from_millis(400)
            ),
            vec![CapsLockCommand::CancelCapture {
                pass_through_caps_lock: true
            }]
        );
    }

    #[test]
    fn quick_double_tap_locks_hands_free_and_stops_on_tap_hud_or_smart_turn() {
        for stop_event in [
            CapsLockInput::KeyDown,
            CapsLockInput::HudStopClicked,
            CapsLockInput::SemanticTurnCompleted,
        ] {
            let (mut sm, t0) = machine(SingleTapPolicy::Ignore);
            sm.handle(CapsLockInput::KeyDown, t0);
            sm.handle(CapsLockInput::KeyUp, t0 + Duration::from_millis(70));
            assert_eq!(
                sm.handle(CapsLockInput::KeyDown, t0 + Duration::from_millis(180)),
                vec![CapsLockCommand::EnterHandsFreeLock]
            );
            assert_eq!(sm.phase(), CapsLockPhase::HandsFreeLocked);
            // Ignore KeyUp from the second tap while locked.
            assert!(
                sm.handle(CapsLockInput::KeyUp, t0 + Duration::from_millis(220))
                    .is_empty()
            );
            assert_eq!(
                sm.handle(stop_event, t0 + Duration::from_secs(4)),
                vec![CapsLockCommand::FinishCapture]
            );
            assert_eq!(sm.phase(), CapsLockPhase::Processing);
        }
    }

    #[test]
    fn idle_bar_click_starts_hands_free_and_second_click_stops() {
        let (mut sm, t0) = machine(SingleTapPolicy::Ignore);
        assert_eq!(
            sm.handle(CapsLockInput::HudStartClicked, t0),
            vec![CapsLockCommand::StartCapture(RecordingKind::HandsFree)]
        );
        assert_eq!(sm.phase(), CapsLockPhase::HandsFreeLocked);
        // A start click while busy does nothing.
        assert!(sm.handle(CapsLockInput::HudStartClicked, t0).is_empty());
        assert_eq!(
            sm.handle(CapsLockInput::HudStopClicked, t0 + Duration::from_secs(2)),
            vec![CapsLockCommand::FinishCapture]
        );
    }
}
