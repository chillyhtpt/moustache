//! In-app Update Manager on top of `tauri-plugin-updater` (signed GitHub
//! Release `latest.json`). Checks silently at startup and every 12 hours
//! when automatic checks are on, plus on demand from Settings.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, State};
use tauri_plugin_updater::{Update, UpdaterExt};
use tauri_specta::Event;

use crate::AppRuntime;

const FIRST_CHECK_DELAY: Duration = Duration::from_secs(20);
const CHECK_INTERVAL: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Default)]
pub struct PendingUpdate(pub Mutex<Option<Update>>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    pub notes: Option<String>,
    pub date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct UpdateAvailableEvent(pub UpdateInfo);

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgressEvent {
    #[specta(type = f64)]
    pub downloaded_bytes: u64,
    #[specta(type = Option<f64>)]
    pub total_bytes: Option<u64>,
    pub finished: bool,
}

fn info_of(update: &Update) -> UpdateInfo {
    UpdateInfo {
        version: update.version.clone(),
        current_version: update.current_version.clone(),
        notes: update.body.clone().filter(|b| !b.trim().is_empty()),
        date: update.date.map(|d| d.date().to_string()),
    }
}

async fn check_inner(app: &AppHandle) -> Result<Option<UpdateInfo>, String> {
    let updater = app
        .updater()
        .map_err(|_| "Updates are not configured in this build.".to_owned())?;
    let found = updater.check().await.map_err(|e| e.to_string())?;
    let pending = app.state::<PendingUpdate>();
    let mut slot = pending.0.lock().unwrap_or_else(|e| e.into_inner());
    *slot = found;
    Ok(slot.as_ref().map(info_of))
}

pub fn spawn_background_checks(app: AppHandle, runtime: Arc<AppRuntime>) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_CHECK_DELAY).await;
        loop {
            let enabled = runtime
                .settings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .auto_update_check;
            if enabled {
                match check_inner(&app).await {
                    Ok(Some(info)) => {
                        let _ = UpdateAvailableEvent(info).emit(&app);
                    }
                    Ok(None) => {}
                    Err(err) => tracing::info!("update check skipped: {err}"),
                }
            }
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    });
}

use tauri::Manager;

#[tauri::command]
#[specta::specta]
pub async fn check_for_update(app: AppHandle) -> Result<Option<UpdateInfo>, String> {
    let info = check_inner(&app).await?;
    if let Some(found) = info.clone() {
        let _ = UpdateAvailableEvent(found).emit(&app);
    }
    Ok(info)
}

#[tauri::command]
#[specta::specta]
pub async fn install_update(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
    pending: State<'_, PendingUpdate>,
) -> Result<(), String> {
    let update = pending
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| "No update is ready. Check for updates first.".to_owned())?;

    // Free the local AI model before the installer replaces files.
    runtime.local_llm.shutdown().await;

    let mut downloaded: u64 = 0;
    let progress_app = app.clone();
    let finish_app = app.clone();
    let bytes = update
        .download(
            move |chunk, total| {
                downloaded = downloaded.saturating_add(chunk as u64);
                let _ = UpdateProgressEvent {
                    downloaded_bytes: downloaded,
                    total_bytes: total,
                    finished: false,
                }
                .emit(&progress_app);
            },
            move || {
                let _ = UpdateProgressEvent {
                    downloaded_bytes: 0,
                    total_bytes: None,
                    finished: true,
                }
                .emit(&finish_app);
            },
        )
        .await
        .map_err(|e| e.to_string())?;

    // The Windows installer path ends the process with `std::process::exit` and
    // `restart()` does not emit `RunEvent::Exit`, so the clean-exit marker is written
    // here. Otherwise the next start reports `previous_unclean_exit=true`.
    let flushed = match app.try_state::<Arc<crate::meetings::MeetingEngine>>() {
        Some(engine) => engine.stop_and_flush_on_exit().await,
        None => true,
    };
    if flushed {
        core_platform::mark_clean_exit(&runtime.data_root);
        tracing::info!("update downloaded; clean exit marked before installer restart");
    }
    // Windows exits inside `install`; other platforms restart below.
    if let Err(err) = update.install(&bytes) {
        if flushed {
            core_platform::mark_session_running(&runtime.data_root);
        }
        return Err(err.to_string());
    }
    app.restart();
}
