//! Settings -> Updates & Uninstall actions: app info, open data folder,
//! clear downloaded models and launch the NSIS uninstaller.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use core_platform::{
    DiagnosticsReport, HookHealth, KeyboardHook, acknowledge_crash_banner,
    collect_diagnostics_report, export_diagnostic_bundle, redact_sensitive_text,
};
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
    /// True when Wispr Flow is detected (competing Caps Lock hook risk).
    pub wispr_flow_detected: bool,
}

fn bundled_cli_path() -> Option<PathBuf> {
    std::env::current_exe()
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
}

fn detect_wispr_flow() -> bool {
    let dir_present = directories::BaseDirs::new().is_some_and(|b| {
        let local = b.data_local_dir();
        local.join("Wispr Flow").exists() || local.join("WisprFlow").exists()
    });
    #[cfg(windows)]
    {
        if dir_present {
            return true;
        }
        core_platform::is_process_running("WisprFlow.exe")
    }
    #[cfg(not(windows))]
    {
        dir_present
    }
}

fn open_folder_in_file_manager(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(windows, target_os = "macos")))]
    let program = "xdg-open";
    let mut cmd = std::process::Command::new(program);
    cmd.arg(dir);
    core_platform::configure_no_window(&mut cmd);
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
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
    let wispr_flow_detected = tokio::task::spawn_blocking(detect_wispr_flow)
        .await
        .unwrap_or(false);
    Ok(AppInfo {
        version: app.package_info().version.to_string(),
        data_dir: runtime.data_root.display().to_string(),
        models_dir: runtime.models.root_dir().display().to_string(),
        local_ai_runtime_bundled: LocalLlmEngine::runtime_bundled(),
        local_ai_loaded: runtime.local_llm.is_loaded().await,
        uninstall_available: cfg!(windows) && uninstaller_path().is_some(),
        is_windows: cfg!(windows),
        cli_path: bundled_cli_path().map(|p| p.display().to_string()),
        hook_health: runtime
            .hook_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .health(),
        wispr_flow_detected,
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
    open_folder_in_file_manager(&runtime.data_root)
}

#[tauri::command]
#[specta::specta]
pub async fn open_logs_folder(runtime: State<'_, Arc<AppRuntime>>) -> Result<(), String> {
    let logs = runtime.data_root.join("logs");
    open_folder_in_file_manager(&logs)
}

#[tauri::command]
#[specta::specta]
pub async fn get_diagnostics_report(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
    tail_lines: Option<u32>,
) -> Result<DiagnosticsReport, String> {
    let root = runtime.data_root.clone();
    let version = app.package_info().version.to_string();
    let tail = tail_lines.unwrap_or(100) as usize;
    tokio::task::spawn_blocking(move || collect_diagnostics_report(&root, &version, tail))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn acknowledge_crash_report(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<(), String> {
    dismiss_crash_report(app, runtime).await
}

#[tauri::command]
#[specta::specta]
pub async fn dismiss_crash_report(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<(), String> {
    let root = runtime.data_root.clone();
    let version = app.package_info().version.to_string();
    tokio::task::spawn_blocking(move || {
        let report = collect_diagnostics_report(&root, &version, 20);
        acknowledge_crash_banner(&root, &report);
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn export_diagnostics_zip(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
    dest_path: String,
    include_minidumps: bool,
) -> Result<f64, String> {
    let version = app.package_info().version.to_string();
    let root = runtime.data_root.clone();
    let hook_health = runtime
        .hook_guard
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .health();
    let local_ai_loaded = runtime.local_llm.is_loaded().await;
    let status_json = serde_json::json!({
        "version": version,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "localAiBundled": LocalLlmEngine::runtime_bundled(),
        "localAiLoaded": local_ai_loaded,
        "hookHealth": hook_health,
    });
    tokio::task::spawn_blocking(move || {
        export_diagnostic_bundle(
            &root,
            Path::new(&dest_path),
            &status_json,
            include_minidumps,
        )
    })
    .await
    .map_err(|e| e.to_string())?
    .map(|bytes| bytes as f64)
    .map_err(|e| e.to_string())
}

/// The report shown in the last preview. Send uses exactly this content.
static CRASH_REPORT_PREVIEW: std::sync::Mutex<Option<core_platform::CrashReportBundle>> =
    std::sync::Mutex::new(None);

/// Builds a redacted crash report preview. Nothing leaves the PC.
/// `include_minidumps` adds Windows crash dumps (opt-in, default off).
#[tauri::command]
#[specta::specta]
pub async fn prepare_crash_report(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
    include_minidumps: bool,
) -> Result<core_platform::CrashReportPreview, String> {
    let root = runtime.data_root.clone();
    let version = app.package_info().version.to_string();
    let bundle = tokio::task::spawn_blocking(move || {
        core_platform::build_crash_report(
            &root,
            &version,
            &core_platform::RedactionContext::from_env(),
            include_minidumps,
        )
    })
    .await
    .map_err(|e| e.to_string())?;
    let preview = bundle.preview.clone();
    *CRASH_REPORT_PREVIEW
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(bundle);
    Ok(preview)
}

/// Saves the previewed report as a zip (Downloads, else logs folder) and opens the
/// prefilled GitHub issue page in the browser. Only runs when the user clicks Send.
#[tauri::command]
#[specta::specta]
pub async fn send_crash_report(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<core_platform::CrashReportSaved, String> {
    let bundle = CRASH_REPORT_PREVIEW
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or_else(|| "Open the crash report preview first.".to_owned())?;
    let root = runtime.data_root.clone();
    let mut saved = tokio::task::spawn_blocking(move || {
        let dest = core_platform::crash_report_dest_dir(&root);
        core_platform::write_crash_report_zip(&bundle, &dest)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    if let Err(err) = core_platform::open_crash_issue_in_browser(&saved.issue_url) {
        saved.browser_error = Some(err);
    }
    Ok(saved)
}

/// Shows a saved crash report zip in the file manager.
#[tauri::command]
#[specta::specta]
pub async fn show_crash_report_in_folder(zip_path: String) -> Result<(), String> {
    let path = PathBuf::from(zip_path);
    let is_report = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("moustache-crash-report-") && n.ends_with(".zip"));
    if !is_report {
        return Err("Not a crash report file.".to_owned());
    }
    core_platform::reveal_in_file_manager(&path)
}

#[tauri::command]
#[specta::specta]
pub async fn connect_claude_code() -> Result<String, String> {
    let cli = bundled_cli_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "moustache-cli.exe".into()
            } else {
                "moustache-cli".into()
            }
        });
    tokio::task::spawn_blocking(move || {
        let mut cmd = std::process::Command::new("claude");
        cmd.args(["mcp", "add", "--scope", "user", "moustache", "--", &cli, "mcp"]);
        core_platform::configure_no_window(&mut cmd);
        match cmd.output() {
            Ok(out) if out.status.success() => {
                Ok("Connected Moustache MCP server to Claude Code (user scope). Restart Claude Code to use it.".into())
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                let detail = if !err.is_empty() { err } else { stdout };
                Err(if detail.is_empty() {
                    format!("claude exited with status {}", out.status)
                } else {
                    detail
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err("Claude Code CLI (`claude`) was not found on your PATH. Install Claude Code or copy the manual command instead.".into())
            }
            Err(e) => Err(e.to_string()),
        }
    })
    .await
    .map_err(|e| e.to_string())?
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

const MAX_FRONTEND_ERR_CHARS: usize = 4_096;

fn sanitize_frontend_field(raw: &str) -> String {
    let redacted = redact_sensitive_text(raw);
    let compact = redacted.replace('\r', "").replace('\n', " | ");
    if compact.chars().count() <= MAX_FRONTEND_ERR_CHARS {
        compact
    } else {
        let cut = compact
            .char_indices()
            .nth(MAX_FRONTEND_ERR_CHARS)
            .map(|(i, _)| i)
            .unwrap_or(compact.len());
        format!("{}...(truncated)", &compact[..cut])
    }
}

pub fn format_frontend_error(
    message: &str,
    stack: Option<&str>,
    component_stack: Option<&str>,
) -> (String, String, String) {
    (
        sanitize_frontend_field(message),
        sanitize_frontend_field(stack.unwrap_or("")),
        sanitize_frontend_field(component_stack.unwrap_or("")),
    )
}

#[tauri::command]
#[specta::specta]
pub async fn log_frontend_error(
    message: String,
    stack: Option<String>,
    component_stack: Option<String>,
) -> Result<(), String> {
    let (msg, st, comp) =
        format_frontend_error(&message, stack.as_deref(), component_stack.as_deref());
    tracing::error!(
        frontend_error = %msg,
        stack = %st,
        component_stack = %comp,
        "frontend UI exception"
    );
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
    let mut cmd = std::process::Command::new(uninstaller);
    core_platform::configure_no_window(&mut cmd);
    cmd.spawn().map_err(|e| e.to_string())?;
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

    #[test]
    fn sanitizes_frontend_error_payloads() {
        let (msg, stack, comp) = format_frontend_error(
            "Error: Rendered more hooks sk-or-v1-1234567890abcdef",
            Some("at MeetingDetail\ntranscript=secret"),
            Some("in MeetingDetail\nin MeetingsPage"),
        );
        assert!(msg.contains("Rendered more hooks"));
        assert!(!msg.contains("1234567890abcdef"));
        assert!(!stack.contains("secret"));
        assert!(comp.contains("MeetingDetail"));
    }
}
