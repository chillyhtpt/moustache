//! OS abstractions for global keyboard hooks, Caps Lock gesture state machine,
//! focus & browser-domain inspection, clipboard-safe pasting, OS permissions,
//! and the native Direct2D / AppKit Flow Bar HUD pill.

pub mod focus;
pub mod gestures;
pub mod hooks;
pub mod hud;
pub mod meetings;
pub mod os;
pub mod paste;
pub mod permissions;

pub use focus::{ActiveWindow, FocusTracker};
pub use gestures::{
    CapsLockCommand, CapsLockInput, CapsLockPhase, CapsLockStateMachine, GestureConfig,
    RecordingKind, SingleTapPolicy,
};
pub use hooks::{
    HookEvent, HookHealth, HookOptions, KeyDecision, KeyboardFilter, KeyboardHook, MOUSTACHE_TAG,
    RawHookMsg, RawKeyInput, TriggerKey,
};
pub use hud::{HudClickAction, HudError, HudPosition, HudState, NativeHud, WaveformMeter};
pub use meetings::{DetectedCall, MicUser, classify_call, probe_active_call};
pub use paste::{PasteConfig, PasteEngine, PasteError, PasteOutcome};
pub use permissions::{HostOs, PermissionGrant, PermissionOverview, PermissionTracker};

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("permission missing: {0}")]
    PermissionMissing(String),
    #[error("OS hook error: {0}")]
    Hook(String),
    #[error("HUD error: {0}")]
    Hud(#[from] HudError),
    #[error("paste error: {0}")]
    Paste(#[from] PasteError),
    #[error("unsupported on this platform: {0}")]
    Unsupported(&'static str),
}
