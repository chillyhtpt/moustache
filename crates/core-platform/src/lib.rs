//! OS abstractions for global keyboard hooks, Caps Lock gesture state machine,
//! focus & browser-domain inspection, clipboard-safe pasting, OS permissions,
//! and the native Direct2D / AppKit Flow Bar HUD pill.

pub mod call_end;
pub mod crash_report;
pub mod diagnostics;
pub mod focus;
pub mod gestures;
pub mod hooks;
pub mod hud;
pub mod meetings;
pub mod os;
pub mod paste;
pub mod permissions;

pub use call_end::{
    CallEndConfig, CallEndEvent, CallEndMachine, CallEndSignal, CancelReason, Observation,
};
pub use crash_report::{
    CRASH_REPORT_REPO, CrashReportBundle, CrashReportFile, CrashReportPreview, CrashReportSaved,
    RedactionContext, build_crash_report, crash_report_dest_dir, open_crash_issue_in_browser,
    redact_report_text, reveal_in_file_manager, write_crash_report_zip,
};
pub use diagnostics::{
    DiagnosticsReport, UncleanExitKind, WerCrashEntry, acknowledge_crash_banner,
    classify_unclean_exit, collect_diagnostics_report, export_diagnostic_bundle,
    extract_short_crash_reason, init_logging_and_crash_hooks, mark_clean_exit,
    mark_session_running, parse_wer_event_output, redact_sensitive_text,
};
pub use focus::{ActiveWindow, FocusTracker, PasteTarget};
pub use gestures::{
    CapsLockCommand, CapsLockInput, CapsLockPhase, CapsLockStateMachine, GestureConfig,
    RecordingKind, SingleTapPolicy,
};
pub use hooks::{
    HookEvent, HookHealth, HookOptions, KeyDecision, KeyboardFilter, KeyboardHook, MOUSTACHE_TAG,
    RawHookMsg, RawKeyInput, TriggerKey,
};
pub use hud::{
    FINISHED_AUTO_DISMISS_MS, FinishedLayout, FinishedToastTimer, HudClickAction, HudError,
    HudPosition, HudState, NativeHud, RecordingHit, RecordingLayout, RectF, WaveformMeter,
    compute_finished_layout, compute_recording_layout, hud_is_click_transparent,
    hud_logical_dimensions, recording_hit_test,
};
pub use meetings::{
    AudioSessionInfo, CALL_END_DEBOUNCE, CallAppProbe, DetectedCall, MicUser, call_app_exes,
    classify_call, evaluate_call_app, is_meeting_window_title, is_web_only_app, probe_active_call,
    probe_call_app, resolve_call_app_exe,
};
pub use paste::{PasteConfig, PasteEngine, PasteError, PasteOutcome};
pub use permissions::{HostOs, PermissionGrant, PermissionOverview, PermissionTracker};

pub const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Configures a `std::process::Command` so Windows never opens or flashes a console
/// window (`CREATE_NO_WINDOW`). No-op on non-Windows hosts.
pub fn configure_no_window(cmd: &mut std::process::Command) {
    configure_no_window_flags(cmd, 0);
}

/// Configures `CREATE_NO_WINDOW` combined with optional extra Windows process creation flags.
pub fn configure_no_window_flags(cmd: &mut std::process::Command, extra_flags: u32) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(WINDOWS_CREATE_NO_WINDOW | extra_flags);
    }
    #[cfg(not(windows))]
    let _ = (cmd, extra_flags);
}

/// Returns true when a process with this executable name (for example `WisprFlow.exe`) is running.
///
/// Windows uses the Toolhelp process snapshot API directly, so no child process (and no
/// console window) is started at launch. Other platforms return `false`.
pub fn is_process_running(exe_name: &str) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        };

        // SAFETY: the snapshot handle is used only inside this function and closed before return.
        let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
            return false;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        // SAFETY: `entry` is initialised with the correct `dwSize` and lives for each call.
        let mut has_entry = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
        while has_entry {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if name.eq_ignore_ascii_case(exe_name) {
                found = true;
                break;
            }
            // SAFETY: same snapshot and entry buffer as the call above.
            has_entry = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
        }
        // SAFETY: the snapshot handle was returned by CreateToolhelp32Snapshot above.
        let _ = unsafe { CloseHandle(snapshot) };
        found
    }
    #[cfg(not(windows))]
    {
        let _ = exe_name;
        false
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("permission missing: {0}")]
    PermissionMissing(String),
    #[error("OS hook error: {0}")]
    Hook(String),
    #[error("HUD error: {0}")]
    Hud(#[from] HudError),
    #[error("paste error: {0}")]
    Paste(#[from] PasteError),
    #[error("unsupported on this platform: {0}")]
    Unsupported(&'static str),
}

#[cfg(test)]
mod process_spawn_guard_tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().and_then(|n| n.to_str()) != Some("target") {
                    collect_rs_files(&path, out);
                }
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    /// Scans every workspace source file. Patterns are assembled with `concat!` so this
    /// test file does not match its own search strings.
    #[test]
    fn no_shell_startup_and_every_windows_child_process_uses_no_window_helper() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let mut files = Vec::new();
        collect_rs_files(&root.join("crates"), &mut files);
        collect_rs_files(&root.join("apps/desktop/src-tauri/src"), &mut files);
        assert!(!files.is_empty(), "source scan found no files");

        let spawn = concat!("Command", "::new(");
        let shells = ["powershell", "pwsh", "cmd"];
        let helper = "configure_no_window";
        let mut violations = Vec::new();
        for file in &files {
            let Ok(src) = fs::read_to_string(file) else {
                continue;
            };
            let lines: Vec<&str> = src.lines().collect();
            let is_macos_only = file.to_string_lossy().contains("macos");
            for (idx, line) in lines.iter().enumerate() {
                let Some(pos) = line.find(spawn) else {
                    continue;
                };
                let after = &line[pos + spawn.len()..];
                if shells
                    .iter()
                    .any(|shell| after.starts_with(&format!("\"{shell}")))
                {
                    violations.push(format!("{}:{}: shell startup", file.display(), idx + 1));
                }
                let window_end = (idx + 12).min(lines.len());
                let window = lines[idx..window_end].join("\n");
                if !is_macos_only && !window.contains(helper) {
                    violations.push(format!(
                        "{}:{}: child process without CREATE_NO_WINDOW helper",
                        file.display(),
                        idx + 1
                    ));
                }
            }
        }
        assert!(
            violations.is_empty(),
            "process spawn violations:\n{}",
            violations.join("\n")
        );
    }
}
