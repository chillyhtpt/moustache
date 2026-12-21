//! Windows 10/11 platform backend (`WH_KEYBOARD_LL`, UIA focus/integrity,
//! sequence-checked clipboard paste, and Direct2D layered HUD pill).

mod call_probe;
mod focus_paste;
mod hooks;
mod hud;
mod window_icon;

pub use call_probe::{call_app_state, mic_users};
pub use window_icon::set_window_icons;

use std::sync::Arc;

use crate::{
    ActiveWindow, FocusTracker, HookEvent, HookHealth, HookOptions, HostOs, HudClickAction,
    HudError, HudPosition, HudState, KeyboardHook, NativeHud, PasteConfig, PasteEngine, PasteError,
    PasteOutcome, PasteTarget, PermissionGrant, PermissionOverview, PermissionTracker,
    PlatformError, WaveformMeter,
};

pub struct Win32Backend {
    hook: hooks::Win32Hook,
    hud: hud::Win32Hud,
}

impl Default for Win32Backend {
    fn default() -> Self {
        Self {
            hook: hooks::Win32Hook::default(),
            hud: hud::Win32Hud::new(),
        }
    }
}

impl KeyboardHook for Win32Backend {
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

impl FocusTracker for Win32Backend {
    fn frontmost(&self) -> Option<ActiveWindow> {
        focus_paste::frontmost_window()
    }

    fn frontmost_target(&self) -> Option<PasteTarget> {
        focus_paste::frontmost_target()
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

impl PasteEngine for Win32Backend {
    fn insert_text(&self, text: &str, config: PasteConfig) -> Result<PasteOutcome, PasteError> {
        focus_paste::insert_text(text, None, config)
    }

    fn insert_text_with_target(
        &self,
        text: &str,
        target: Option<&PasteTarget>,
        config: PasteConfig,
    ) -> Result<PasteOutcome, PasteError> {
        focus_paste::insert_text(text, target, config)
    }

    fn copy_only(&self, text: &str) -> Result<(), PasteError> {
        focus_paste::copy_text(text)
    }

    fn send_enter(&self) -> Result<(), PasteError> {
        focus_paste::send_enter()
    }
}

impl NativeHud for Win32Backend {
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

impl PermissionTracker for Win32Backend {
    fn inspect(&self) -> PermissionOverview {
        PermissionOverview {
            host_os: HostOs::Windows,
            microphone: PermissionGrant::Granted,
            accessibility: PermissionGrant::NotRequired,
            input_monitoring: PermissionGrant::NotRequired,
            system_audio_capture: PermissionGrant::NotRequired,
        }
    }

    fn open_system_settings(&self, area: &str) -> Result<(), String> {
        if area == "microphone" {
            use windows::Win32::UI::Shell::ShellExecuteW;
            use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
            use windows::core::{PCWSTR, w};
            unsafe {
                let _ = ShellExecuteW(
                    None,
                    w!("open"),
                    w!("ms-settings:privacy-microphone"),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                );
            }
        }
        Ok(())
    }
}
