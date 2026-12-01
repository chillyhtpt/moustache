//! macOS 14.2+ platform backend (`CGEventTap` + `IOHIDSetModifierLockState`,
//! `NSWorkspace` + `AXUIElement` focus/auto-learn, `NSPasteboard` `Cmd+V`,
//! CoreAudio mic-session probe, TCC permission inspection, and non-activating
//! `NSPanel` + CoreAnimation Flow Bar HUD).

mod call_probe;
mod focus_paste;
mod hooks;
mod hud;
mod permissions;

pub use call_probe::mic_users;

use std::sync::Arc;

use crate::{
    ActiveWindow, FocusTracker, HookEvent, HookHealth, HookOptions, HudClickAction, HudError,
    HudPosition, HudState, KeyboardHook, NativeHud, PasteConfig, PasteEngine, PasteError,
    PasteOutcome, PermissionOverview, PermissionTracker, PlatformError, WaveformMeter,
};

pub struct MacOsBackend {
    hook: hooks::MacOsHook,
    hud: hud::MacOsHud,
}

impl Default for MacOsBackend {
    fn default() -> Self {
        Self {
            hook: hooks::MacOsHook::default(),
            hud: hud::MacOsHud::new(),
        }
    }
}

impl KeyboardHook for MacOsBackend {
    fn start(
        &mut self,
        options: HookOptions,
        on_event: Box<dyn Fn(HookEvent) + Send + Sync>,
    ) -> Result<(), PlatformError> {
        self.hook.start(options, on_event)
    }

    fn update_options(&self, options: HookOptions) -> Result<(), PlatformError> {
        self.hook.update_options(options)
    }

    fn health(&self) -> HookHealth {
        self.hook.health()
    }

    fn send_native_caps_lock_toggle(&self) -> Result<(), PlatformError> {
        hooks::send_native_caps_lock_toggle()
    }

    fn stop(&mut self) {
        self.hook.stop();
    }
}

impl FocusTracker for MacOsBackend {
    fn frontmost(&self) -> Option<ActiveWindow> {
        focus_paste::frontmost_window()
    }

    fn read_focused_text(&self, max_chars: usize) -> Option<String> {
        focus_paste::read_focused_text(max_chars)
    }

    fn watch_post_paste_edits(
        &self,
        expected_pid: u32,
        window_ms: u64,
        on_text: Box<dyn Fn(String) + Send + Sync>,
    ) {
        focus_paste::watch_post_paste_edits(expected_pid, window_ms, on_text);
    }
}

impl PasteEngine for MacOsBackend {
    fn insert_text(&self, text: &str, config: PasteConfig) -> Result<PasteOutcome, PasteError> {
        focus_paste::insert_text(text, config)
    }

    fn copy_only(&self, text: &str) -> Result<(), PasteError> {
        focus_paste::copy_text(text)
    }

    fn send_enter(&self) -> Result<(), PasteError> {
        focus_paste::send_enter()
    }
}

impl NativeHud for MacOsBackend {
    fn show(&self) -> Result<(), HudError> {
        self.hud.show()
    }

    fn hide(&self) -> Result<(), HudError> {
        self.hud.hide()
    }

    fn set_state(&self, state: HudState) -> Result<(), HudError> {
        self.hud.set_state(state)
    }

    fn set_position(&self, pos: HudPosition) -> Result<(), HudError> {
        self.hud.set_position(pos)
    }

    fn attach_meter(&self, meter: Arc<WaveformMeter>) {
        self.hud.attach_meter(meter);
    }

    fn on_click(&self, callback: Arc<dyn Fn(HudClickAction) + Send + Sync>) {
        self.hud.on_click(callback);
    }

    fn set_always_visible(&self, on: bool) -> Result<(), HudError> {
        self.hud.set_always_visible(on)
    }
}

impl PermissionTracker for MacOsBackend {
    fn inspect(&self) -> PermissionOverview {
        permissions::inspect_permissions()
    }

    fn open_system_settings(&self, area: &str) -> Result<(), String> {
        permissions::open_system_settings(area)
    }
}
