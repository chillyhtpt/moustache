//! Moustache v2 Tauri host: Rust owns all canonical settings, SQLite state,
//! native HUD pill lifecycle, end-to-end dictation orchestrator, the Built-In
//! Local AI runtime, the update manager and typed IPC.
//!
//! Storage layout (never inside the install folder, so NSIS upgrades and
//! updater installs leave it untouched):
//! - `app_local_data_dir()/models/` downloaded voice + local AI models
//! - `app_local_data_dir()/data/moustache.db` SQLite database

pub mod imports;
pub mod ipc;
pub mod meetings;
pub mod orchestrator;
pub mod system;
pub mod teams_mute;
pub mod updater;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use core_audio::OnDemandAudioEngine;
use core_context::ContextDatabase;
use core_platform::os::{HostBackend, create_host_backend};
use core_platform::{HudState, NativeHud, WaveformMeter};
use core_voice::{
    FileModelManager, LocalLlmEngine, LocalParakeetStt, LocalWhisperTurboStt,
    migrate_legacy_llm_json, purge_legacy_anthropic_key,
};
use tauri::Manager;

pub type HookSink = Arc<Mutex<Option<Box<dyn Fn(core_platform::HookEvent) + Send + Sync>>>>;

pub struct AppRuntime {
    pub db: ContextDatabase,
    pub audio: OnDemandAudioEngine,
    pub models: Arc<FileModelManager>,
    pub parakeet: LocalParakeetStt,
    pub whisper_turbo: LocalWhisperTurboStt,
    pub local_llm: Arc<LocalLlmEngine>,
    pub platform: HostBackend,
    pub hook_guard: Mutex<HostBackend>,
    pub hook_sink: HookSink,
    pub meter: Arc<WaveformMeter>,
    pub settings: Mutex<ipc::AppSettings>,
    pub hud_state: Mutex<HudState>,
    pub data_root: PathBuf,
}

/// Paths derived from `app_local_data_dir()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageLayout {
    pub root: PathBuf,
    pub models: PathBuf,
    pub db: PathBuf,
}

impl StorageLayout {
    pub fn new(root: PathBuf) -> Self {
        Self {
            models: root.join("models"),
            db: root.join("data").join("moustache.db"),
            root,
        }
    }
}

/// Moves models and the database from the v2.0 alpha location
/// (`%LOCALAPPDATA%\moustache\Moustache\data`) into the new layout once, so
/// existing users never download models again.
pub fn migrate_legacy_storage(legacy_dir: &Path, layout: &StorageLayout) {
    if !legacy_dir.is_dir() || legacy_dir == layout.root {
        return;
    }
    let legacy_models = legacy_dir.join("models");
    if legacy_models.is_dir() && !layout.models.exists() {
        if let Some(parent) = layout.models.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(err) = std::fs::rename(&legacy_models, &layout.models) {
            tracing::warn!("could not move legacy models folder: {err}");
        }
    }
    let legacy_db = legacy_dir.join("moustache.sqlite");
    if legacy_db.is_file() && !layout.db.exists() {
        if let Some(parent) = layout.db.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::rename(&legacy_db, &layout.db).is_ok() {
            for suffix in ["-wal", "-shm"] {
                let from = legacy_dir.join(format!("moustache.sqlite{suffix}"));
                let to = PathBuf::from(format!("{}{suffix}", layout.db.display()));
                if from.is_file() {
                    let _ = std::fs::rename(from, to);
                }
            }
        }
    }
}

fn legacy_data_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("com", "moustache", "Moustache")
        .map(|dirs| dirs.data_local_dir().to_path_buf())
}

/// Parses stored settings JSON, upgrading legacy shapes first.
pub fn parse_settings_json(json: &str) -> Option<ipc::AppSettings> {
    let mut value: serde_json::Value = serde_json::from_str(json).ok()?;
    if let Some(llm) = value.get_mut("llm") {
        migrate_legacy_llm_json(llm);
    }
    serde_json::from_value(value).ok()
}

fn default_app_data_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.data_local_dir().join("com.moustache.desktop"))
}

/// Synchronously reads only the persisted trigger key from SQLite at process
/// startup so the OS keyboard hook can be installed before audio, models, or WebView.
pub fn read_startup_trigger_key(db_path: &Path) -> core_platform::TriggerKey {
    ContextDatabase::read_settings_json_readonly(db_path, "app")
        .and_then(|json| parse_settings_json(&json))
        .map(|s| s.trigger_key)
        .unwrap_or_default()
}

impl AppRuntime {
    pub fn open(layout: &StorageLayout) -> Result<Self, String> {
        Self::open_with_hook(layout, create_host_backend(), Arc::new(Mutex::new(None)))
    }

    pub fn open_with_hook(
        layout: &StorageLayout,
        early_hook: HostBackend,
        hook_sink: HookSink,
    ) -> Result<Self, String> {
        let db = ContextDatabase::open(&layout.db).map_err(|e| e.to_string())?;
        let mut settings = db
            .load_settings_json("app")
            .ok()
            .flatten()
            .and_then(|json| parse_settings_json(&json))
            .unwrap_or_default();
        // One-time upgrade of the v2.4.4 300 ms double-tap default to 420 ms for reliable Hands-Free lock.
        if db
            .load_settings_json("double_tap_v245")
            .ok()
            .flatten()
            .is_none()
        {
            if settings.gestures.double_tap_window_ms == 300 {
                settings.gestures.double_tap_window_ms =
                    core_platform::gestures::DEFAULT_DOUBLE_TAP_WINDOW_MS;
            }
            let _ = db.save_settings_json("double_tap_v245", "1");
        }
        // One-time v2.4.6 migration: turn off the implicit 0.8B Fast local polish default
        // (keeps Opt-in Balanced/Deep/OpenRouter/Ollama untouched, cuts 600-800 MB RAM + delay).
        if db
            .load_settings_json("polish_default_v246")
            .ok()
            .flatten()
            .is_none()
        {
            if settings.llm.preset == core_voice::LlmPreset::Local
                && settings.llm.local_tier == core_voice::LocalLlmTier::Fast
            {
                settings.llm.preset = core_voice::LlmPreset::Off;
            }
            let _ = db.save_settings_json("polish_default_v246", "1");
        }
        // Persist the upgraded shape right away and drop the old Anthropic key slot.
        if let Ok(json) = serde_json::to_string(&settings) {
            let _ = db.save_settings_json("app", &json);
        }
        purge_legacy_anthropic_key();

        let models = Arc::new(FileModelManager::new(layout.models.clone()));
        let parakeet = LocalParakeetStt::new(Arc::clone(&models));
        let whisper_turbo = LocalWhisperTurboStt::new(Arc::clone(&models));
        let local_llm = Arc::new(LocalLlmEngine::new(Arc::clone(&models)));

        let platform = create_host_backend();
        let _ = platform.set_position(settings.hud);
        let _ = platform.set_always_visible(settings.always_show_bar);

        Ok(Self {
            db,
            audio: OnDemandAudioEngine::new(),
            models,
            parakeet,
            whisper_turbo,
            local_llm,
            platform,
            hook_guard: Mutex::new(early_hook),
            hook_sink,
            meter: WaveformMeter::new(),
            settings: Mutex::new(settings),
            hud_state: Mutex::new(HudState::Idle),
            data_root: layout.root.clone(),
        })
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Install the global keyboard hook synchronously at process start before
    // audio devices, models, or WebView2 windows are initialized so Caps Lock
    // never leaks to Windows during startup.
    let mut early_hook = create_host_backend();
    let hook_sink: HookSink = Arc::new(Mutex::new(None));
    let early_trigger = default_app_data_dir()
        .map(|root| {
            let layout = StorageLayout::new(root);
            if let Some(legacy) = legacy_data_dir() {
                migrate_legacy_storage(&legacy, &layout);
            }
            core_platform::init_logging_and_crash_hooks(
                &layout.root,
                "moustache-desktop",
                env!("CARGO_PKG_VERSION"),
            );
            read_startup_trigger_key(&layout.db)
        })
        .unwrap_or_default();
    {
        let sink = Arc::clone(&hook_sink);
        let res = core_platform::KeyboardHook::start(
            &mut early_hook,
            core_platform::HookOptions {
                trigger: early_trigger,
                ..core_platform::HookOptions::default()
            },
            Box::new(move |ev| {
                if let Some(cb) = sink.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                    cb(ev);
                }
            }),
        );
        if let Err(err) = res {
            tracing::warn!("early keyboard hook inactive: {err}");
        }
    }
    let early_hook_cell = Mutex::new(Some((early_hook, hook_sink)));

    let builder = ipc::specta_builder();

    #[cfg(debug_assertions)]
    ipc::export_bindings(&builder);

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(updater::PendingUpdate::default())
        .manage(Arc::new(ipc::MicTest::default()))
        .invoke_handler(builder.invoke_handler())
        .on_window_event(|window, event| {
            // Closing the window keeps Moustache running in the tray so the
            // dictation key keeps working. "Quit Moustache" in the tray exits.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && window.label() == "main"
            {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .setup(move |app| {
            let root = app.path().app_local_data_dir()?;
            let layout = StorageLayout::new(root);
            if let Some(legacy) = legacy_data_dir() {
                migrate_legacy_storage(&legacy, &layout);
            }
            let runtime = if let Some((early_hook, hook_sink)) = early_hook_cell
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                Arc::new(AppRuntime::open_with_hook(&layout, early_hook, hook_sink)?)
            } else {
                Arc::new(AppRuntime::open(&layout)?)
            };
            let orchestrator = orchestrator::Orchestrator::new(Arc::clone(&runtime));
            app.manage(Arc::clone(&runtime));
            app.manage(Arc::clone(&orchestrator));
            let meetings = meetings::MeetingEngine::new(Arc::clone(&runtime));
            app.manage(Arc::clone(&meetings));
            let imports = imports::ImportManager::new(Arc::clone(&runtime), Arc::clone(&meetings));
            app.manage(Arc::clone(&imports));

            if has_configured_updater_pubkey(app.config()) {
                app.handle()
                    .plugin(tauri_plugin_updater::Builder::new().build())?;
                updater::spawn_background_checks(app.handle().clone(), Arc::clone(&runtime));
            }
            builder.mount_events(app);
            orchestrator.bind_app(app.handle().clone());
            meetings.bind_app(app.handle().clone());
            imports.bind_app(app.handle().clone());
            build_tray(app)?;
            apply_native_window_icons(app);

            // Unload idle local AI and Whisper Turbo models on TTL so baseline RAM stays < 500 MB.
            let reaper_runtime = Arc::clone(&runtime);
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    reaper_runtime.local_llm.evict_if_idle().await;
                    reaper_runtime
                        .whisper_turbo
                        .evict_if_idle(Duration::from_secs(120))
                        .await;
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error building Moustache");

    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event
            && let Some(runtime) = handle.try_state::<Arc<AppRuntime>>()
        {
            let flushed = handle
                .try_state::<Arc<meetings::MeetingEngine>>()
                .is_none_or(|engine| {
                    tauri::async_runtime::block_on(engine.stop_and_flush_on_exit())
                });
            runtime.local_llm.shutdown_blocking();
            if flushed {
                core_platform::mark_clean_exit(&runtime.data_root);
            } else {
                tracing::warn!(
                    "active meeting could not flush before exit; preserving unclean session marker"
                );
            }
        }
    });
}

/// Sets the multi-resolution Moustache icon as both `ICON_BIG` (taskbar) and
/// `ICON_SMALL` (title bar) so Windows never shows a blank or blurry icon.
fn apply_native_window_icons(app: &tauri::App) {
    #[cfg(windows)]
    if let Some(window) = app.get_webview_window("main")
        && let Ok(hwnd) = window.hwnd()
    {
        core_platform::os::win32::set_window_icons(
            hwnd.0 as isize,
            include_bytes!("../icons/icon.ico"),
        );
    }
    #[cfg(not(windows))]
    let _ = app;
}

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let open = MenuItem::with_id(app, "open", "Open Moustache", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Moustache", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &separator, &quit])?;
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?;
    TrayIconBuilder::with_id("moustache-tray")
        .icon(icon)
        .tooltip("Moustache")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn has_configured_updater_pubkey(config: &tauri::Config) -> bool {
    let Some(pubkey) = config
        .plugins
        .0
        .get("updater")
        .and_then(|v| v.get("pubkey"))
        .and_then(|v| v.as_str())
    else {
        return false;
    };
    let trimmed = pubkey.trim();
    !trimmed.is_empty()
        && trimmed.len() >= 16
        && !trimmed.contains("PLACEHOLDER")
        && !trimmed.contains("YOUR_")
        && !trimmed.starts_with("REPLACE")
        && !trimmed.chars().any(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_lives_under_app_local_data_dir() {
        let layout = StorageLayout::new(PathBuf::from("/x/com.moustache.desktop"));
        assert_eq!(
            layout.models,
            PathBuf::from("/x/com.moustache.desktop/models")
        );
        assert_eq!(
            layout.db,
            PathBuf::from("/x/com.moustache.desktop/data/moustache.db")
        );
    }

    #[test]
    fn legacy_models_and_db_move_once_without_overwriting() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let legacy = tmp.path().join("legacy");
        std::fs::create_dir_all(legacy.join("models").join("silero-vad-v6")).expect("mkdir");
        std::fs::write(legacy.join("models/silero-vad-v6/silero_vad.onnx"), b"m").expect("w");
        std::fs::write(legacy.join("moustache.sqlite"), b"db").expect("w");
        std::fs::write(legacy.join("moustache.sqlite-wal"), b"wal").expect("w");

        let layout = StorageLayout::new(tmp.path().join("com.moustache.desktop"));
        migrate_legacy_storage(&legacy, &layout);
        assert!(
            layout
                .models
                .join("silero-vad-v6/silero_vad.onnx")
                .is_file()
        );
        assert_eq!(std::fs::read(&layout.db).expect("db"), b"db");
        assert!(layout.root.join("data/moustache.db-wal").is_file());

        // A second run with new legacy files never overwrites the migrated data.
        std::fs::write(legacy.join("moustache.sqlite"), b"other").expect("w");
        migrate_legacy_storage(&legacy, &layout);
        assert_eq!(std::fs::read(&layout.db).expect("db"), b"db");
    }

    #[test]
    fn legacy_anthropic_settings_still_load() {
        let json = r#"{"gestures":{"holdThresholdMs":250,"doubleTapWindowMs":300,"singleTapPolicy":"ignore"},
            "llm":{"useAnthropicForAll":true,"preset":"anthropic","model":"claude-sonnet-4-5","baseUrl":null},
            "selectedInputDevice":"Mic 1"}"#;
        let settings = parse_settings_json(json).expect("legacy settings parse");
        assert_eq!(settings.selected_input_device.as_deref(), Some("Mic 1"));
        assert_eq!(settings.llm.preset, core_voice::LlmPreset::Off);
        assert!(!settings.onboarding_completed);
        assert!(settings.auto_update_check);
    }
}
