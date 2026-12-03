//! Global low-level keyboard hook contract (Caps Lock universal key +
//! session lock/sleep recovery + OS uppercase suppression) and lock-free
//! atomic key filter shared with the Win32 `WH_KEYBOARD_LL` callback.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::PlatformError;

/// Tag placed on synthetic keystrokes emitted by Moustache (`dwExtraInfo`).
pub const MOUSTACHE_TAG: usize = 0x4D4F_5553; // "MOUS"

const VK_SHIFT_U16: u16 = 0x10;
const VK_CAPITAL_U16: u16 = 0x14;
const VK_ESCAPE_U16: u16 = 0x1B;
const VK_LSHIFT_U16: u16 = 0xA0;
const VK_RSHIFT_U16: u16 = 0xA1;
const VK_LCONTROL_U16: u16 = 0xA2;
const VK_LMENU_U16: u16 = 0xA4;
const VK_RMENU_U16: u16 = 0xA5;
const VK_LWIN_U16: u16 = 0x5B;
const VK_RWIN_U16: u16 = 0x5C;

/// `LLKHF_INJECTED` bit in `KBDLLHOOKSTRUCT::flags`.
pub const LLKHF_INJECTED_BIT: u32 = 0x0000_0010;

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
    CapsLockDown(Instant),
    CapsLockUp(Instant),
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

/// Diagnostic status of the global keyboard hook, surfaced in Settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HookHealth {
    pub active: bool,
    pub error: Option<String>,
    pub reinstall_count: u32,
}

/// Raw message pushed over the bounded lock-free queue from the hook callback
/// to the worker thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawHookMsg {
    TriggerDown { send_menu_mask: bool },
    TriggerUp,
    EscapePressed,
    SessionResumed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawKeyInput {
    pub vk: u16,
    pub scan_code: u32,
    pub flags: u32,
    pub extra_info: usize,
    pub is_down: bool,
    pub is_up: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyDecision {
    pub swallow: bool,
    pub message: Option<RawHookMsg>,
}

/// Strictly lock-free, allocation-free keyboard hook filter backed solely by
/// atomics so the OS hook callback never takes a mutex or allocates.
pub struct KeyboardFilter {
    trigger_vk: AtomicU32,
    suppress_toggle: AtomicBool,
    allow_shift_passthrough: AtomicBool,
    swallowing_down: AtomicBool,
    passthrough_down: AtomicBool,
    lshift_held: AtomicBool,
    rshift_held: AtomicBool,
    alt_or_win_held: AtomicBool,
    mask_sent: AtomicBool,
}

impl Default for KeyboardFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyboardFilter {
    pub const fn new() -> Self {
        Self {
            trigger_vk: AtomicU32::new(VK_CAPITAL_U16 as u32),
            suppress_toggle: AtomicBool::new(true),
            allow_shift_passthrough: AtomicBool::new(true),
            swallowing_down: AtomicBool::new(false),
            passthrough_down: AtomicBool::new(false),
            lshift_held: AtomicBool::new(false),
            rshift_held: AtomicBool::new(false),
            alt_or_win_held: AtomicBool::new(false),
            mask_sent: AtomicBool::new(false),
        }
    }

    pub fn configure(&self, options: HookOptions) {
        self.trigger_vk
            .store(u32::from(options.trigger.virtual_key()), Ordering::Release);
        self.suppress_toggle
            .store(options.suppress_caps_lock_toggle, Ordering::Release);
        self.allow_shift_passthrough
            .store(options.allow_shift_caps_lock_passthrough, Ordering::Release);
        self.swallowing_down.store(false, Ordering::Release);
        self.passthrough_down.store(false, Ordering::Release);
        self.mask_sent.store(false, Ordering::Release);
    }

    pub fn sync_modifiers(&self, lshift: bool, rshift: bool, alt_or_win: bool) {
        self.lshift_held.store(lshift, Ordering::Relaxed);
        self.rshift_held.store(rshift, Ordering::Relaxed);
        self.alt_or_win_held.store(alt_or_win, Ordering::Relaxed);
        self.mask_sent.store(false, Ordering::Relaxed);
    }

    pub fn reset_key_states(&self) {
        self.swallowing_down.store(false, Ordering::Relaxed);
        self.passthrough_down.store(false, Ordering::Relaxed);
        self.lshift_held.store(false, Ordering::Relaxed);
        self.rshift_held.store(false, Ordering::Relaxed);
        self.alt_or_win_held.store(false, Ordering::Relaxed);
        self.mask_sent.store(false, Ordering::Relaxed);
    }

    /// Evaluates a raw keyboard event using only atomic operations.
    /// `verify_shift_os` is only called when an atomic indicates Shift is held,
    /// preventing stale Shift state from an elevated UAC window.
    #[inline]
    pub fn process(
        &self,
        input: RawKeyInput,
        verify_shift_os: impl FnOnce() -> bool,
    ) -> KeyDecision {
        // Never intercept synthetic keystrokes (SendInput sets LLKHF_INJECTED).
        if (input.flags & LLKHF_INJECTED_BIT) != 0 || input.extra_info == MOUSTACHE_TAG {
            return KeyDecision {
                swallow: false,
                message: None,
            };
        }
        // European AltGr emits a phantom LCtrl with scanCode 0x21D right before RMENU.
        if input.vk == VK_LCONTROL_U16 && input.scan_code == 0x21D {
            return KeyDecision {
                swallow: false,
                message: None,
            };
        }

        let trigger_vk = self.trigger_vk.load(Ordering::Acquire) as u16;
        let suppress = self.suppress_toggle.load(Ordering::Acquire);
        let is_trigger = input.vk == trigger_vk && suppress;

        if !is_trigger {
            if input.is_down || input.is_up {
                match input.vk {
                    VK_LMENU_U16 | VK_RMENU_U16 | VK_LWIN_U16 | VK_RWIN_U16 => {
                        self.alt_or_win_held.store(input.is_down, Ordering::Relaxed);
                        if !input.is_down {
                            self.mask_sent.store(false, Ordering::Relaxed);
                        }
                    }
                    VK_LSHIFT_U16 | VK_SHIFT_U16 => {
                        self.lshift_held.store(input.is_down, Ordering::Relaxed);
                    }
                    VK_RSHIFT_U16 => {
                        self.rshift_held.store(input.is_down, Ordering::Relaxed);
                    }
                    _ => {}
                }
            }
            if input.vk == VK_ESCAPE_U16 && input.is_down {
                return KeyDecision {
                    swallow: false,
                    message: Some(RawHookMsg::EscapePressed),
                };
            }
            return KeyDecision {
                swallow: false,
                message: None,
            };
        }

        if input.is_down {
            if trigger_vk == VK_CAPITAL_U16
                && self.allow_shift_passthrough.load(Ordering::Acquire)
                && !self.swallowing_down.load(Ordering::Relaxed)
                && (self.lshift_held.load(Ordering::Relaxed)
                    || self.rshift_held.load(Ordering::Relaxed))
            {
                if verify_shift_os() {
                    self.passthrough_down.store(true, Ordering::Relaxed);
                    return KeyDecision {
                        swallow: false,
                        message: None,
                    };
                }
                self.lshift_held.store(false, Ordering::Relaxed);
                self.rshift_held.store(false, Ordering::Relaxed);
            }

            if self.swallowing_down.swap(true, Ordering::Relaxed) {
                // Suppress OS key-repeat immediately while the trigger is held.
                return KeyDecision {
                    swallow: true,
                    message: None,
                };
            }

            let send_menu_mask = self.alt_or_win_held.load(Ordering::Relaxed)
                && !self.mask_sent.swap(true, Ordering::Relaxed);
            return KeyDecision {
                swallow: true,
                message: Some(RawHookMsg::TriggerDown { send_menu_mask }),
            };
        }

        if input.is_up {
            if self.passthrough_down.swap(false, Ordering::Relaxed) {
                return KeyDecision {
                    swallow: false,
                    message: None,
                };
            }
            if self.swallowing_down.swap(false, Ordering::Relaxed) {
                return KeyDecision {
                    swallow: true,
                    message: Some(RawHookMsg::TriggerUp),
                };
            }
            // Unconditionally swallow orphan Caps Lock KEYUP when not passing through Shift+CapsLock.
            if trigger_vk == VK_CAPITAL_U16 {
                return KeyDecision {
                    swallow: true,
                    message: None,
                };
            }
        }

        KeyDecision {
            swallow: false,
            message: None,
        }
    }
}

pub trait KeyboardHook: Send + Sync {
    fn start(
        &mut self,
        options: HookOptions,
        on_event: Box<dyn Fn(HookEvent) + Send + Sync>,
    ) -> Result<(), PlatformError>;

    /// Updates trigger key / options live without dropping the hook thread.
    fn update_options(&self, _options: HookOptions) -> Result<(), PlatformError> {
        Ok(())
    }

    /// Current hook health diagnostic for Settings.
    fn health(&self) -> HookHealth {
        HookHealth::default()
    }

    /// Emit a synthetic native Caps Lock tap when `SingleTapPolicy::ToggleNativeCapsLock`
    /// allows a single quick tap through.
    fn send_native_caps_lock_toggle(&self) -> Result<(), PlatformError>;

    fn stop(&mut self);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_ev(vk: u16, is_down: bool) -> RawKeyInput {
        RawKeyInput {
            vk,
            scan_code: 0x3A,
            flags: 0,
            extra_info: 0,
            is_down,
            is_up: !is_down,
        }
    }

    #[test]
    fn swallows_caps_lock_down_repeat_and_up() {
        let filter = KeyboardFilter::new();
        filter.configure(HookOptions::default());

        let d1 = filter.process(key_ev(VK_CAPITAL_U16, true), || false);
        assert!(d1.swallow);
        assert_eq!(
            d1.message,
            Some(RawHookMsg::TriggerDown {
                send_menu_mask: false
            })
        );

        let repeat = filter.process(key_ev(VK_CAPITAL_U16, true), || false);
        assert!(repeat.swallow);
        assert_eq!(repeat.message, None);

        let up = filter.process(key_ev(VK_CAPITAL_U16, false), || false);
        assert!(up.swallow);
        assert_eq!(up.message, Some(RawHookMsg::TriggerUp));
    }

    #[test]
    fn swallows_orphan_caps_lock_keyup() {
        let filter = KeyboardFilter::new();
        filter.configure(HookOptions::default());
        let up = filter.process(key_ev(VK_CAPITAL_U16, false), || false);
        assert!(up.swallow);
        assert_eq!(up.message, None);
    }

    #[test]
    fn ignores_injected_and_tagged_events_so_synthetic_caps_passes_through() {
        let filter = KeyboardFilter::new();
        filter.configure(HookOptions::default());

        let injected = RawKeyInput {
            flags: LLKHF_INJECTED_BIT,
            ..key_ev(VK_CAPITAL_U16, true)
        };
        assert_eq!(
            filter.process(injected, || false),
            KeyDecision {
                swallow: false,
                message: None
            }
        );

        let tagged = RawKeyInput {
            extra_info: MOUSTACHE_TAG,
            ..key_ev(VK_CAPITAL_U16, false)
        };
        assert_eq!(
            filter.process(tagged, || false),
            KeyDecision {
                swallow: false,
                message: None
            }
        );
    }

    #[test]
    fn shift_plus_caps_lock_passes_through_down_and_up_even_if_shift_released_first() {
        let filter = KeyboardFilter::new();
        filter.configure(HookOptions::default());

        assert!(!filter.process(key_ev(VK_LSHIFT_U16, true), || true).swallow);
        let down = filter.process(key_ev(VK_CAPITAL_U16, true), || true);
        assert!(!down.swallow);
        assert_eq!(down.message, None);

        // User releases Shift before releasing Caps Lock: Caps Lock UP must still pass through.
        assert!(
            !filter
                .process(key_ev(VK_LSHIFT_U16, false), || false)
                .swallow
        );
        let up = filter.process(key_ev(VK_CAPITAL_U16, false), || false);
        assert!(!up.swallow);
        assert_eq!(up.message, None);

        // Next plain Caps Lock press is swallowed normally.
        let plain = filter.process(key_ev(VK_CAPITAL_U16, true), || false);
        assert!(plain.swallow);
        assert_eq!(
            plain.message,
            Some(RawHookMsg::TriggerDown {
                send_menu_mask: false
            })
        );
    }

    #[test]
    fn stale_shift_atomic_self_heals_and_swallows_caps_lock() {
        let filter = KeyboardFilter::new();
        filter.configure(HookOptions::default());
        // Simulate Shift pressed before an elevated window swallowed the keyup.
        filter.process(key_ev(VK_LSHIFT_U16, true), || false);
        // OS reports Shift is NOT actually held -> Caps Lock must be swallowed.
        let down = filter.process(key_ev(VK_CAPITAL_U16, true), || false);
        assert!(down.swallow);
        assert_eq!(
            down.message,
            Some(RawHookMsg::TriggerDown {
                send_menu_mask: false
            })
        );
    }

    #[test]
    fn alt_or_win_requests_inert_menu_mask_on_worker() {
        let filter = KeyboardFilter::new();
        filter.configure(HookOptions::default());
        filter.process(key_ev(VK_LMENU_U16, true), || false);
        let d = filter.process(key_ev(VK_CAPITAL_U16, true), || false);
        assert!(d.swallow);
        assert_eq!(
            d.message,
            Some(RawHookMsg::TriggerDown {
                send_menu_mask: true
            })
        );
    }

    #[test]
    fn key_repeat_flood_emits_exactly_one_down_and_one_up_and_swallows_all_caps() {
        let filter = KeyboardFilter::new();
        filter.configure(HookOptions::default());

        let first = filter.process(key_ev(VK_CAPITAL_U16, true), || false);
        assert!(first.swallow);
        assert_eq!(
            first.message,
            Some(RawHookMsg::TriggerDown {
                send_menu_mask: false
            })
        );

        for _ in 0..30 {
            let rep = filter.process(key_ev(VK_CAPITAL_U16, true), || false);
            assert!(rep.swallow);
            assert_eq!(rep.message, None);
        }

        let up = filter.process(key_ev(VK_CAPITAL_U16, false), || false);
        assert!(up.swallow);
        assert_eq!(up.message, Some(RawHookMsg::TriggerUp));
    }
}
