//! Global low-level keyboard hook contract (Caps Lock universal key +
//! session lock/sleep recovery + OS uppercase suppression).

use crate::PlatformError;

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
    /// Suppress OS uppercase toggling when Caps Lock is used as Universal Key.
    pub suppress_caps_lock_toggle: bool,
    /// Allow `Shift + CapsLock` through to toggle OS uppercase normally.
    pub allow_shift_caps_lock_passthrough: bool,
}

impl Default for HookOptions {
    fn default() -> Self {
        Self {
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
