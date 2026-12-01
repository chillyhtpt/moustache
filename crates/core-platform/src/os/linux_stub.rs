//! Tier-2 Linux compile-safe stub backend (Wayland/X11 + PipeWire deferred post Phase 1–3).

use std::sync::Arc;

use crate::{
    ActiveWindow, FocusTracker, HookEvent, HookOptions, HostOs, HudClickAction, HudError,
    HudPosition, HudState, KeyboardHook, NativeHud, PasteConfig, PasteEngine, PasteError,
    PasteOutcome, PermissionGrant, PermissionOverview, PermissionTracker, PlatformError,
    WaveformMeter,
};

#[derive(Default)]
pub struct LinuxStubBackend;

impl KeyboardHook for LinuxStubBackend {
    fn start(
        &mut self,
        _options: HookOptions,
        _on_event: Box<dyn Fn(HookEvent) + Send + Sync>,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "Linux Tier-2 global hook not yet active",
        ))
    }

    fn send_native_caps_lock_toggle(&self) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "Linux Tier-2 caps toggle not yet active",
        ))
    }

    fn stop(&mut self) {}
}

impl FocusTracker for LinuxStubBackend {
    fn frontmost(&self) -> Option<ActiveWindow> {
        None
    }

    fn read_focused_text(&self, _max_chars: usize) -> Option<String> {
        None
    }

    fn watch_post_paste_edits(
        &self,
        _expected_pid: u32,
        _window_ms: u64,
        _on_text: Box<dyn Fn(String) + Send + Sync>,
    ) {
    }
}

impl PasteEngine for LinuxStubBackend {
    fn insert_text(&self, _text: &str, _config: PasteConfig) -> Result<PasteOutcome, PasteError> {
        Err(PasteError::Input(
            "Linux Tier-2 paste not yet active".into(),
        ))
    }

    fn copy_only(&self, _text: &str) -> Result<(), PasteError> {
        Err(PasteError::Clipboard(
            "Linux Tier-2 clipboard not yet active".into(),
        ))
    }

    fn send_enter(&self) -> Result<(), PasteError> {
        Err(PasteError::Input(
            "Linux Tier-2 enter not yet active".into(),
        ))
    }
}

impl NativeHud for LinuxStubBackend {
    fn show(&self) -> Result<(), HudError> {
        Ok(())
    }

    fn hide(&self) -> Result<(), HudError> {
        Ok(())
    }

    fn set_state(&self, _state: HudState) -> Result<(), HudError> {
        Ok(())
    }

    fn set_position(&self, _pos: HudPosition) -> Result<(), HudError> {
        Ok(())
    }

    fn attach_meter(&self, _meter: Arc<WaveformMeter>) {}

    fn on_click(&self, _callback: Arc<dyn Fn(HudClickAction) + Send + Sync>) {}
}

impl PermissionTracker for LinuxStubBackend {
    fn inspect(&self) -> PermissionOverview {
        PermissionOverview {
            host_os: HostOs::Linux,
            microphone: PermissionGrant::NotRequired,
            accessibility: PermissionGrant::NotRequired,
            input_monitoring: PermissionGrant::NotRequired,
            system_audio_capture: PermissionGrant::NotRequired,
        }
    }

    fn open_system_settings(&self, _area: &str) -> Result<(), String> {
        Ok(())
    }
}
