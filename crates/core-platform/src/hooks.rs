//! Global low-level keyboard hook contract (Caps Lock universal key +
//! session lock/sleep recovery + OS uppercase suppression).

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::PlatformError;

/// Key that drives dictation (hold = push-to-talk, double-tap = hands-free).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKey {
    #[default]
    CapsLock,
    RightCtrl,
    ScrollLock,
    Insert,
}

impl TriggerKey {
    /// Windows virtual-key code.
    pub fn virtual_key(self) -> u16 {
        match self {
            Self::CapsLock => 0x14,
            Self::RightCtrl => 0xA3,
            Self::ScrollLock => 0x91,
            Self::Insert => 0x2D,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookEvent {
    CapsLockDown,
    CapsLockUp,
    EscapePressed,
    /// Reported when Windows hooks detect re-connect / resume so state resets cleanly.
    SessionResumed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookOptions {
    /// Key that acts as the Universal Key. Caps Lock by default.
    pub trigger: TriggerKey,
    /// Swallow the trigger key so the OS never sees it (no uppercase toggle for Caps Lock).
    pub suppress_caps_lock_toggle: bool,
    /// Allow `Shift + CapsLock` through to toggle OS uppercase normally.
    pub allow_shift_caps_lock_passthrough: bool,
}

impl Default for HookOptions {
    fn default() -> Self {
        Self {
            trigger: TriggerKey::CapsLock,
            suppress_caps_lock_toggle: true,
            allow_shift_caps_lock_passthrough: true,
        }
    }
}

pub trait KeyboardHook: Send + Sync {
    fn start(
        &mut self,
        options: HookOptions,
        on_event: Box<dyn Fn(HookEvent) + Send + Sync>,
    ) -> Result<(), PlatformError>;

    /// Emit a synthetic native Caps Lock tap when `SingleTapPolicy::ToggleNativeCapsLock`
    /// allows a single quick tap through.
    fn send_native_caps_lock_toggle(&self) -> Result<(), PlatformError>;

    fn stop(&mut self);
}
