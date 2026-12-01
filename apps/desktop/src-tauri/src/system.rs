//! Settings -> Updates & Uninstall actions: app info, open data folder,
//! clear downloaded models and launch the NSIS uninstaller.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use core_platform::{HookHealth, KeyboardHook};
use core_voice::{LocalLlmEngine, ModelId, ModelLifecycleManager};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, State};

use crate::AppRuntime;
use crate::orchestrator::Orchestrator;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub data_dir: String,
    pub models_dir: String,
    pub local_ai_runtime_bundled: bool,
    pub local_ai_loaded: bool,
    pub uninstall_available: bool,
    pub is_windows: bool,
    /// Full path of `moustache-cli.exe` when it is installed next to the app.
    pub cli_path: Option<String>,
    /// Global keyboard hook diagnostic status.
    pub hook_health: HookHealth,
}

/// NSIS writes `uninstall.exe` next to the main executable.
pub fn uninstaller_path() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))?;
    uninstaller_in(&exe_dir)
}

pub fn uninstaller_in(exe_dir: &Path) -> Option<PathBuf> {
    let path = exe_dir.join("uninstall.exe");
    path.is_file().then_some(path)
}

#[tauri::command]
#[specta::specta]
pub async fn get_app_info(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<AppInfo, String> {
    Ok(AppInfo {
        version: app.package_info().version.to_string(),
        data_dir: runtime.data_root.display().to_string(),
        models_dir: runtime.models.root_dir().display().to_string(),
        local_ai_runtime_bundled: LocalLlmEngine::runtime_bundled(),
        local_ai_loaded: runtime.local_llm.is_loaded().await,
        uninstall_available: cfg!(windows) && uninstaller_path().is_some(),
        is_windows: cfg!(windows),
        cli_path: std::env::current_exe()
            .ok()
            .and_then(|p| {
                p.parent().map(|d| {
                    d.join(if cfg!(windows) {
                        "moustache-cli.exe"
                    } else {
                        "moustache-cli"
                    })
                })
            })
            .filter(|p| p.is_file())
            .map(|p| p.display().to_string()),
        hook_health: runtime
            .hook_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .health(),
    })
}

#[tauri::command]
#[specta::specta]
pub async fn restart_keyboard_hook(
    orchestrator: State<'_, Arc<Orchestrator>>,
) -> Result<HookHealth, String> {
    Ok(orchestrator.inner().restart_hooks())
}

#[tauri::command]
#[specta::specta]
pub async fn open_data_folder(runtime: State<'_, Arc<AppRuntime>>) -> Result<(), String> {
    let dir = runtime.data_root.clone();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(windows, target_os = "macos")))]
    let program = "xdg-open";
    std::process::Command::new(program)
        .arg(&dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn clear_downloaded_models(runtime: State<'_, Arc<AppRuntime>>) -> Result<(), String> {
    runtime.local_llm.shutdown().await;
    for id in ModelId::ALL {
        runtime
            .models
            .delete_model(id)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn uninstall_moustache(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("Uninstall from inside the app is available on Windows only.".into());
    }
    let uninstaller = uninstaller_path().ok_or_else(|| {
        "Uninstaller not found. Use Windows Settings > Apps > Installed apps.".to_owned()
    })?;
    runtime.local_llm.shutdown().await;
    std::process::Command::new(uninstaller)
        .spawn()
        .map_err(|e| e.to_string())?;
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_uninstaller_beside_executable() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(uninstaller_in(dir.path()).is_none());
        std::fs::write(dir.path().join("uninstall.exe"), b"stub").expect("write");
        assert!(uninstaller_in(dir.path()).is_some());
    }
}
