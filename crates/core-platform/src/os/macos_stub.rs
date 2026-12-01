//! Phase 4 macOS Tier-1 target stub — Phase 1–3 focus strictly on Windows 10/11.

use std::sync::Arc;

use crate::{
    ActiveWindow, FocusTracker, HookEvent, HookOptions, HostOs, HudClickAction, HudError,
    HudPosition, HudState, KeyboardHook, NativeHud, PasteConfig, PasteEngine, PasteError,
    PasteOutcome, PermissionGrant, PermissionOverview, PermissionTracker, PlatformError,
    WaveformMeter,
};

#[derive(Default)]
pub struct MacOsStubBackend;

impl KeyboardHook for MacOsStubBackend {
    fn start(
        &mut self,
        _options: HookOptions,
        _on_event: Box<dyn Fn(HookEvent) + Send + Sync>,
    ) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "macOS backend locked until Phase 4",
        ))
    }

    fn send_native_caps_lock_toggle(&self) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported(
            "macOS backend locked until Phase 4",
        ))
    }

    fn stop(&mut self) {}
}

impl FocusTracker for MacOsStubBackend {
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

impl PasteEngine for MacOsStubBackend {
    fn insert_text(&self, _text: &str, _config: PasteConfig) -> Result<PasteOutcome, PasteError> {
        Err(PasteError::Input(
            "macOS backend locked until Phase 4".into(),
        ))
    }

    fn copy_only(&self, _text: &str) -> Result<(), PasteError> {
        Err(PasteError::Clipboard(
            "macOS backend locked until Phase 4".into(),
        ))
    }

    fn send_enter(&self) -> Result<(), PasteError> {
        Err(PasteError::Input(
            "macOS backend locked until Phase 4".into(),
        ))
    }
}

impl NativeHud for MacOsStubBackend {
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

impl PermissionTracker for MacOsStubBackend {
    fn inspect(&self) -> PermissionOverview {
        PermissionOverview {
            host_os: HostOs::MacOs,
            microphone: PermissionGrant::Denied,
            accessibility: PermissionGrant::Denied,
            input_monitoring: PermissionGrant::Denied,
        }
    }

    fn open_system_settings(&self, _area: &str) -> Result<(), String> {
        Ok(())
    }
}
