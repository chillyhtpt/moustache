//! Moustache v2 Tauri host — Rust owns all canonical settings, SQLite state,
//! native HUD pill lifecycle, end-to-end dictation orchestrator, and typed IPC.

pub mod ipc;
pub mod orchestrator;

use std::sync::{Arc, Mutex};

use core_audio::OnDemandAudioEngine;
use core_context::ContextDatabase;
use core_platform::os::{HostBackend, create_host_backend};
use core_platform::{HudState, NativeHud, WaveformMeter};
use core_voice::{FileModelManager, LocalParakeetStt, LocalWhisperTurboStt};
use tauri::Manager;

pub struct AppRuntime {
    pub db: ContextDatabase,
    pub audio: OnDemandAudioEngine,
    pub models: Arc<FileModelManager>,
    pub parakeet: LocalParakeetStt,
    pub whisper_turbo: LocalWhisperTurboStt,
    pub platform: HostBackend,
    pub hook_guard: Mutex<HostBackend>,
    pub meter: Arc<WaveformMeter>,
    pub settings: Mutex<ipc::AppSettings>,
    pub hud_state: Mutex<HudState>,
}

impl AppRuntime {
    pub fn open_default() -> Result<Self, String> {
        let base_dir = directories::ProjectDirs::from("com", "moustache", "Moustache")
            .map(|dirs| dirs.data_local_dir().to_path_buf())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let db =
            ContextDatabase::open(&base_dir.join("moustache.sqlite")).map_err(|e| e.to_string())?;
        let settings = db
            .load_settings_json("app")
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str::<ipc::AppSettings>(&json).ok())
            .unwrap_or_default();

        let models = Arc::new(FileModelManager::new(base_dir.join("models")));
        let parakeet = LocalParakeetStt::new(Arc::clone(&models));
        let whisper_turbo = LocalWhisperTurboStt::new(Arc::clone(&models));

        let platform = create_host_backend();
        let _ = platform.set_position(settings.hud);

        Ok(Self {
            db,
            audio: OnDemandAudioEngine::new(),
            models,
            parakeet,
            whisper_turbo,
            platform,
            hook_guard: Mutex::new(create_host_backend()),
            meter: WaveformMeter::new(),
            settings: Mutex::new(settings),
            hud_state: Mutex::new(HudState::Idle),
        })
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = ipc::specta_builder();

    #[cfg(debug_assertions)]
    ipc::export_bindings(&builder);

    let runtime =
        Arc::new(AppRuntime::open_default().expect("failed to initialize Moustache runtime"));
    let orchestrator = orchestrator::Orchestrator::new(Arc::clone(&runtime));

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .manage(runtime)
        .manage(Arc::clone(&orchestrator))
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            if has_configured_updater_pubkey(app.config()) {
                app.handle()
                    .plugin(tauri_plugin_updater::Builder::new().build())?;
            }
            builder.mount_events(app);
            orchestrator.bind_app(app.handle().clone());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error running Moustache");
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
