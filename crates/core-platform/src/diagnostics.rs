//! Synchronous-flush rolling logs, panic/minidump crash hooks, Windows Event Log
//! (WER 1000/1001) harvesting, privacy redaction, and diagnostic bundle export.

use std::fmt::Write as FmtWrite;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use specta::Type;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};
use zip::CompressionMethod;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

pub const MAX_LOG_FILES: usize = 7;
pub const MAX_LOG_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
const SESSION_LOCK_FILE: &str = "session.lock";
const ACK_MARKER_FILE: &str = ".acknowledged_crash";

static LOG_WRITER: OnceLock<Mutex<RollingFileWriter>> = OnceLock::new();
static CRASH_DIR: OnceLock<PathBuf> = OnceLock::new();
static APP_META: OnceLock<(String, String)> = OnceLock::new();
static STARTUP_UNCLEAN: OnceLock<bool> = OnceLock::new();
static STARTUP_EXIT_KIND: OnceLock<Option<UncleanExitKind>> = OnceLock::new();

/// Best-effort cause of a previous run that ended without a clean shutdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UncleanExitKind {
    /// A Rust panic report (`crash_*.txt`, "Rust Panic") was written during that session.
    Panic,
    /// A native crash: a minidump, a Win32 SEH report, or a WER event 1000/1001.
    NativeCrash { minidump: bool },
    /// No crash evidence: the process was killed, the PC lost power, or the OS shut down.
    Unknown,
}

impl UncleanExitKind {
    /// Short machine-readable value used in the diagnostics summary and crash reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Panic => "panic",
            Self::NativeCrash { .. } => "native_crash",
            Self::Unknown => "unknown",
        }
    }

    /// Value with a short hint, used in the startup WARN log line.
    pub fn log_label(self) -> &'static str {
        match self {
            Self::Panic => "panic",
            Self::NativeCrash { minidump: true } => "native_crash(minidump)",
            Self::NativeCrash { minidump: false } => "native_crash(no minidump)",
            Self::Unknown => "unknown(killed or power loss)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct SessionLock {
    pid: u32,
    started_at_unix: i64,
    version: String,
    clean_exit: bool,
    /// Written at startup so other processes (`moustache-cli diagnostics`) can report
    /// how the run before this session ended.
    #[serde(default)]
    previous_unclean_exit: bool,
    #[serde(default)]
    previous_exit_kind: Option<String>,
}

/// Sanitized diagnostics report shared by Settings UI, `moustache-cli diagnostics`,
/// and the `get_diagnostics` MCP tool. Zero transcripts, keys, or clipboard data.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Type)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsReport {
    pub app_version: String,
    pub os: String,
    pub logs_dir: String,
    pub previous_unclean_exit: bool,
    /// `panic`, `native_crash` or `unknown` when `previous_unclean_exit` is true.
    pub previous_exit_kind: Option<String>,
    pub has_unacknowledged_crash: bool,
    pub latest_crash_summary: Option<String>,
    pub latest_crash_file: Option<String>,
    pub crash_files: Vec<String>,
    pub recent_log_lines: Vec<String>,
}

struct RollingFileWriter {
    logs_dir: PathBuf,
    current_day: String,
    file: Option<File>,
}

impl RollingFileWriter {
    fn new(logs_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&logs_dir);
        Self {
            logs_dir,
            current_day: String::new(),
            file: None,
        }
    }

    fn write_line_flushed(&mut self, line: &str) {
        let day = Utc::now().format("%Y-%m-%d").to_string();
        if self.file.is_none() || self.current_day != day {
            self.file = None;
            let path = self.logs_dir.join(format!("moustache-{day}.log"));
            self.file = OpenOptions::new().create(true).append(true).open(path).ok();
            self.current_day = day;
            prune_old_logs(&self.logs_dir);
        }
        if let Some(ref mut f) = self.file {
            let _ = f.write_all(line.as_bytes());
            let _ = f.write_all(b"\n");
            let _ = f.flush();
        }
    }
}

fn prune_old_logs(logs_dir: &Path) {
    let Ok(entries) = fs::read_dir(logs_dir) else {
        return;
    };
    let mut logs: Vec<(i64, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !path.is_file() || !name.starts_with("moustache-") || !name.ends_with(".log") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        logs.push((mtime, meta.len(), path));
    }
    logs.sort_by_key(|item| std::cmp::Reverse(item.0));
    let mut kept_bytes = 0u64;
    for (idx, (_, size, path)) in logs.into_iter().enumerate() {
        if idx >= MAX_LOG_FILES
            || (idx > 0 && kept_bytes.saturating_add(size) > MAX_LOG_TOTAL_BYTES)
        {
            let _ = fs::remove_file(path);
        } else {
            kept_bytes = kept_bytes.saturating_add(size);
        }
    }
}

/// Strips API keys, bearer secrets, and sensitive field payloads from any text
/// destined for logs, crash dumps summaries, or diagnostic bundles.
pub fn redact_sensitive_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, line) in input.lines().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let lower = line.to_ascii_lowercase();
        let has_sensitive_field = [
            "raw_text",
            "final_text",
            "user_text",
            "transcript",
            "clipboard",
            "api_key",
            "llmapikey",
            "llama_api_key",
            "authorization:",
        ]
        .iter()
        .any(|needle| lower.contains(needle));
        if has_sensitive_field {
            out.push_str("[REDACTED_SENSITIVE_LINE]");
            continue;
        }
        out.push_str(&mask_tokens(line));
    }
    out
}

fn mask_tokens(line: &str) -> String {
    let mut tokens: Vec<String> = Vec::new();
    for word in line.split_whitespace() {
        if let Some(masked) = mask_secret_prefix(word) {
            tokens.push(masked);
        } else {
            tokens.push(word.to_owned());
        }
    }
    if line.is_empty() {
        String::new()
    } else if tokens.is_empty() {
        line.to_owned()
    } else {
        tokens.join(" ")
    }
}

fn mask_secret_prefix(word: &str) -> Option<String> {
    let trimmed = word.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '('));
    for prefix in ["sk-or-", "sk-", "or-", "dg_", "bearer "] {
        if trimmed.to_ascii_lowercase().starts_with(prefix) && trimmed.len() >= 10 {
            return Some(format!("{prefix}***REDACTED***"));
        }
    }
    if trimmed.len() == 64 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some("[REDACTED_HEX_TOKEN]".to_owned());
    }
    None
}

struct FieldVisitor {
    message: String,
    fields: Vec<String>,
}

impl Visit for FieldVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let name = field.name();
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "raw_text" | "final_text" | "text" | "transcript" | "clipboard" | "api_key" | "token"
        ) {
            self.fields.push(format!("{name}=[REDACTED]"));
            return;
        }
        let val = format!("{value:?}");
        if name == "message" {
            self.message = redact_sensitive_text(val.trim_matches('"'));
        } else {
            self.fields
                .push(format!("{name}={}", redact_sensitive_text(&val)));
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        let name = field.name();
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "raw_text" | "final_text" | "text" | "transcript" | "clipboard" | "api_key" | "token"
        ) {
            self.fields.push(format!("{name}=[REDACTED]"));
            return;
        }
        if name == "message" {
            self.message = redact_sensitive_text(value);
        } else {
            self.fields
                .push(format!("{name}=\"{}\"", redact_sensitive_text(value)));
        }
    }
}

pub fn should_log_target(target: &str, level: &tracing::Level) -> bool {
    if target.starts_with("hyper_util")
        || target.starts_with("hyper")
        || target.starts_with("reqwest")
        || target.starts_with("h2")
    {
        return *level <= tracing::Level::WARN;
    }
    *level <= tracing::Level::DEBUG
}

struct SynchronousLogSubscriber {
    next_span: AtomicU64,
}

impl Subscriber for SynchronousLogSubscriber {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        should_log_target(metadata.target(), metadata.level())
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        let id = self.next_span.fetch_add(1, Ordering::Relaxed) + 1;
        Id::from_u64(id)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let meta = event.metadata();
        let mut visitor = FieldVisitor {
            message: String::new(),
            fields: Vec::new(),
        };
        event.record(&mut visitor);

        let ts = Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ");
        let thread = std::thread::current();
        let tname = thread.name().unwrap_or("unnamed");
        let mut line = String::with_capacity(160);
        let _ = write!(
            line,
            "{ts} [{lvl}] [{tname}] {target}: {msg}",
            lvl = meta.level(),
            target = meta.target(),
            msg = visitor.message,
        );
        if !visitor.fields.is_empty() {
            line.push(' ');
            line.push_str(&visitor.fields.join(" "));
        }
        if let Some(writer) = LOG_WRITER.get()
            && let Ok(mut guard) = writer.lock()
        {
            guard.write_line_flushed(&line);
        }
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

/// Initializes synchronous rolling file logging, panic hook, Win32 SEH minidump filter,
/// session-lock crash detection, and WER Event ID 1000/1001 harvesting.
pub fn init_logging_and_crash_hooks(data_root: &Path, app_name: &str, app_version: &str) -> bool {
    let logs_dir = data_root.join("logs");
    let _ = fs::create_dir_all(&logs_dir);
    let _ = CRASH_DIR.set(logs_dir.clone());
    let _ = APP_META.set((app_name.to_owned(), app_version.to_owned()));
    let _ = LOG_WRITER.set(Mutex::new(RollingFileWriter::new(logs_dir.clone())));

    let _ = tracing::subscriber::set_global_default(SynchronousLogSubscriber {
        next_span: AtomicU64::new(0),
    });

    let track_session = app_name == "moustache-desktop";
    let prev_lock: Option<SessionLock> = if track_session {
        fs::read_to_string(logs_dir.join(SESSION_LOCK_FILE))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
    } else {
        None
    };
    let unclean = track_session && prev_lock.as_ref().is_some_and(|l| !l.clean_exit);
    let mut exit_kind = None;

    if track_session {
        let _ = STARTUP_UNCLEAN.set(unclean);
        if unclean && let Some(prev) = prev_lock.as_ref() {
            let wer_found = harvest_wer_events_for_crash(&logs_dir, prev.started_at_unix);
            exit_kind = Some(classify_unclean_exit(
                &logs_dir,
                prev.started_at_unix,
                wer_found,
            ));
        }
        let _ = STARTUP_EXIT_KIND.set(exit_kind);
        let now = Utc::now().timestamp();
        let new_lock = SessionLock {
            pid: std::process::id(),
            started_at_unix: now,
            version: app_version.to_owned(),
            clean_exit: false,
            previous_unclean_exit: unclean,
            previous_exit_kind: exit_kind.map(|k| k.as_str().to_owned()),
        };
        if let Ok(json) = serde_json::to_string_pretty(&new_lock) {
            let _ = fs::write(logs_dir.join(SESSION_LOCK_FILE), json);
        }
    }

    install_panic_hook();
    #[cfg(windows)]
    install_windows_seh_filter();

    tracing::info!(
        app = app_name,
        version = app_version,
        os = std::env::consts::OS,
        previous_unclean_exit = unclean,
        "logging initialized"
    );
    if let Some(kind) = exit_kind {
        tracing::warn!(
            "previous run ended without clean shutdown kind={}",
            kind.log_label()
        );
    }
    unclean
}

/// Classifies how the previous session ended from the crash artifacts written during
/// it (files in `logs_dir` modified at or after `session_started_unix`).
pub fn classify_unclean_exit(
    logs_dir: &Path,
    session_started_unix: i64,
    wer_event_found: bool,
) -> UncleanExitKind {
    let since = session_started_unix.saturating_sub(5);
    let mut panic_file = false;
    let mut seh_file = false;
    let mut minidump = false;
    if let Ok(entries) = fs::read_dir(logs_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !name.starts_with("crash_") || name.starts_with("crash_wer_") {
                continue;
            }
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if mtime < since {
                continue;
            }
            if name.ends_with(".dmp") {
                minidump = true;
            } else if name.ends_with(".txt") {
                let head = fs::read_to_string(&path).unwrap_or_default();
                let first = head.lines().next().unwrap_or("");
                if first.contains("Rust Panic") {
                    panic_file = true;
                } else if first.contains("Win32 SEH") {
                    seh_file = true;
                }
            }
        }
    }
    if panic_file {
        UncleanExitKind::Panic
    } else if minidump || seh_file || wer_event_found {
        UncleanExitKind::NativeCrash { minidump }
    } else {
        UncleanExitKind::Unknown
    }
}

/// Sets the session marker back to "running" when a planned exit (for example the
/// updater installer) did not happen after `mark_clean_exit`.
pub fn mark_session_running(data_root: &Path) {
    set_session_clean_exit(data_root, false);
}

/// Marks the active session as cleanly exited so the next startup does not trigger crash recovery.
pub fn mark_clean_exit(data_root: &Path) {
    set_session_clean_exit(data_root, true);
}

fn set_session_clean_exit(data_root: &Path, clean: bool) {
    let lock_path = data_root.join("logs").join(SESSION_LOCK_FILE);
    if let Ok(raw) = fs::read_to_string(&lock_path)
        && let Ok(mut lock) = serde_json::from_str::<SessionLock>(&raw)
    {
        lock.clean_exit = clean;
        if let Ok(json) = serde_json::to_string_pretty(&lock) {
            let _ = fs::write(&lock_path, json);
        }
    }
}

fn install_panic_hook() {
    static HOOK_SET: OnceLock<()> = OnceLock::new();
    HOOK_SET.get_or_init(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let (app, ver) = APP_META
                .get()
                .cloned()
                .unwrap_or_else(|| ("moustache".into(), "unknown".into()));
            let thread = std::thread::current();
            let tname = thread.name().unwrap_or("unnamed");
            let payload = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "non-string panic payload".into());
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".into());
            let bt = std::backtrace::Backtrace::force_capture();
            let report = format!(
                "Moustache Crash Report (Rust Panic)\n\
                 Timestamp: {ts}\n\
                 App: {app} v{ver}\n\
                 OS: {os} ({arch})\n\
                 Thread: {tname}\n\
                 Location: {loc}\n\
                 Message: {msg}\n\n\
                 Backtrace:\n{bt}\n{raw}",
                ts = Utc::now().to_rfc3339(),
                os = std::env::consts::OS,
                arch = std::env::consts::ARCH,
                msg = redact_sensitive_text(&payload),
                raw = raw_stack_frames_report(),
            );
            if let Some(dir) = CRASH_DIR.get() {
                let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
                let _ = fs::write(dir.join(format!("crash_{stamp}.txt")), &report);
            }
            tracing::error!(thread = tname, location = loc, "fatal panic recorded");
            prev(info);
        }));
    });
}

#[cfg(windows)]
fn install_windows_seh_filter() {
    use windows::Win32::System::Diagnostics::Debug::{
        EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
    };

    unsafe extern "system" fn seh_filter(info: *const EXCEPTION_POINTERS) -> i32 {
        if let Some(dir) = CRASH_DIR.get() {
            let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
            let (code, addr) = if !info.is_null() {
                let ep = unsafe { &*info };
                if !ep.ExceptionRecord.is_null() {
                    let rec = unsafe { &*ep.ExceptionRecord };
                    (rec.ExceptionCode.0 as u32, rec.ExceptionAddress as usize)
                } else {
                    (0, 0)
                }
            } else {
                (0, 0)
            };
            let (app, ver) = APP_META
                .get()
                .cloned()
                .unwrap_or_else(|| ("moustache".into(), "unknown".into()));
            let txt = format!(
                "Moustache Crash Report (Win32 SEH)\n\
                 Timestamp: {ts}\n\
                 App: {app} v{ver}\n\
                 ExceptionCode: 0x{code:08x}\n\
                 ExceptionAddress: 0x{addr:016x}\n\
                 ExceptionModule: {module}\n",
                ts = Utc::now().to_rfc3339(),
                module = module_offset_of(addr),
            );
            let _ = fs::write(dir.join(format!("crash_{stamp}.txt")), txt);
            let dmp_path = dir.join(format!("crash_{stamp}.dmp"));
            write_windows_minidump(&dmp_path, info);
        }
        0 // EXCEPTION_CONTINUE_SEARCH -> allow WER / OS handler to proceed
    }

    unsafe {
        let _ = SetUnhandledExceptionFilter(Some(seh_filter));
    }
}

/// Raw return addresses of the current stack as `module+0xoffset` lines, so release
/// builds without symbols can be symbolicated later with the matching `.pdb` files.
/// Windows only (`RtlCaptureStackBackTrace`); other platforms return an empty string.
fn raw_stack_frames_report() -> String {
    #[cfg(windows)]
    {
        use windows::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::core::PCWSTR;

        let mut frames = [std::ptr::null_mut::<core::ffi::c_void>(); 62];
        // SAFETY: the buffer is valid for `frames.len()` entries.
        let count = unsafe { RtlCaptureStackBackTrace(1, &mut frames, None) } as usize;
        // SAFETY: a null module name returns the handle (base address) of the main executable.
        let exe_base = unsafe { GetModuleHandleW(PCWSTR::null()) }
            .map(|h| h.0 as usize)
            .unwrap_or(0);
        let mut out = format!(
            "Raw frames (module+offset):\nExecutable: {}\n",
            module_offset_of(exe_base)
        );
        for (idx, ip) in frames.iter().take(count).enumerate() {
            let _ = writeln!(out, "  #{idx:02} {}", module_offset_of(*ip as usize));
        }
        out
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

/// Formats an address as `module.dll+0xoffset (base 0x...)`. Only the module file name is
/// used, never the full path (it can contain the Windows user name).
#[cfg(windows)]
fn module_offset_of(addr: usize) -> String {
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleFileNameW, GetModuleHandleExW,
    };
    use windows::core::PCWSTR;

    if addr == 0 {
        return "unknown".to_owned();
    }
    let mut module = HMODULE::default();
    // SAFETY: FROM_ADDRESS interprets the name pointer as an address inside a module;
    // UNCHANGED_REFCOUNT means no handle must be released.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(addr as *const u16),
            &mut module,
        )
    }
    .is_ok();
    if !found || module.0.is_null() {
        return format!("unknown+0x{addr:x}");
    }
    let base = module.0 as usize;
    let mut buf = [0u16; 520];
    // SAFETY: `buf` is a valid output buffer; the module handle came from the call above.
    let len = unsafe { GetModuleFileNameW(Some(module), &mut buf) } as usize;
    let full = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
    let name = full.rsplit(['\\', '/']).next().unwrap_or("unknown");
    format!(
        "{name}+0x{off:x} (base 0x{base:x})",
        off = addr.saturating_sub(base)
    )
}

#[cfg(windows)]
fn write_windows_minidump(
    dmp_path: &Path,
    exc: *const windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS,
) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS;
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId,
    };
    use windows::core::{PCSTR, PCWSTR};

    #[repr(C)]
    struct MinidumpExceptionInformation {
        thread_id: u32,
        exception_pointers: *const EXCEPTION_POINTERS,
        client_pointers: i32,
    }
    type FnMiniDumpWriteDump = unsafe extern "system" fn(
        hprocess: HANDLE,
        processid: u32,
        hfile: HANDLE,
        dumptype: u32,
        exceptionparam: *const MinidumpExceptionInformation,
        userstreamparam: *const core::ffi::c_void,
        callbackparam: *const core::ffi::c_void,
    ) -> i32;

    let Ok(file) = File::create(dmp_path) else {
        return;
    };
    let lib_wide: Vec<u16> = "dbghelp.dll\0".encode_utf16().collect();
    let hmod = unsafe { LoadLibraryW(PCWSTR(lib_wide.as_ptr())) };
    let Ok(hmod) = hmod else {
        return;
    };
    let Some(proc) = (unsafe { GetProcAddress(hmod, PCSTR(c"MiniDumpWriteDump".as_ptr().cast())) })
    else {
        return;
    };
    let write_dump: FnMiniDumpWriteDump = unsafe { std::mem::transmute(proc) };
    let mei = MinidumpExceptionInformation {
        thread_id: unsafe { GetCurrentThreadId() },
        exception_pointers: exc,
        client_pointers: 0,
    };
    let mei_ptr = if exc.is_null() {
        std::ptr::null()
    } else {
        &raw const mei
    };
    unsafe {
        let _ = write_dump(
            GetCurrentProcess(),
            GetCurrentProcessId(),
            HANDLE(file.as_raw_handle()),
            0, // MiniDumpNormal
            mei_ptr,
            std::ptr::null(),
            std::ptr::null(),
        );
    }
}

/// Parsed summary of Windows Application Event Log entries (`Event ID 1000 / 1001`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WerCrashEntry {
    pub event_id: u32,
    pub timestamp: String,
    pub faulting_app: Option<String>,
    pub faulting_module: Option<String>,
    pub exception_code: Option<String>,
    pub fault_offset: Option<String>,
    pub raw_redacted: String,
}

/// Parses sanitized Windows Event Log (`Event ID 1000 / 1001`) text blocks matching
/// Moustache binaries cleanly on any OS (unit tested cleanly on Linux too).
pub fn parse_wer_event_output(raw: &str) -> Vec<WerCrashEntry> {
    let mut out = Vec::new();
    let mut blocks = raw.split("---EVENT---").filter(|b| !b.trim().is_empty());
    for block in &mut blocks {
        let lower = block.to_ascii_lowercase();
        if !lower.contains("moustache-desktop.exe") && !lower.contains("moustache-cli.exe") {
            continue;
        }
        let mut event_id = 0u32;
        let mut timestamp = String::new();
        let mut faulting_app = None;
        let mut faulting_module = None;
        let mut exception_code = None;
        let mut fault_offset = None;

        for line in block.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Id:") {
                event_id = rest.trim().parse().unwrap_or(0);
            } else if let Some(rest) = trimmed.strip_prefix("TimeCreated:") {
                timestamp = rest.trim().to_owned();
            } else if trimmed.starts_with("Faulting application name:") {
                faulting_app = Some(
                    trimmed
                        .trim_start_matches("Faulting application name:")
                        .trim()
                        .to_owned(),
                );
            } else if trimmed.starts_with("Faulting module name:") {
                faulting_module = Some(
                    trimmed
                        .trim_start_matches("Faulting module name:")
                        .trim()
                        .to_owned(),
                );
            } else if trimmed.starts_with("Exception code:") {
                exception_code = Some(
                    trimmed
                        .trim_start_matches("Exception code:")
                        .trim()
                        .to_owned(),
                );
            } else if trimmed.starts_with("Fault offset:") {
                fault_offset = Some(
                    trimmed
                        .trim_start_matches("Fault offset:")
                        .trim()
                        .to_owned(),
                );
            }
        }
        if matches!(event_id, 1000 | 1001) || exception_code.is_some() {
            out.push(WerCrashEntry {
                event_id,
                timestamp,
                faulting_app,
                faulting_module,
                exception_code,
                fault_offset,
                raw_redacted: redact_sensitive_text(block.trim()),
            });
        }
    }
    out
}

/// Returns true when at least one matching WER event was found and saved.
fn harvest_wer_events_for_crash(logs_dir: &Path, since_unix: i64) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::System::EventLog::{
            EVT_HANDLE, EvtClose, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection,
            EvtRender, EvtRenderEventXml,
        };
        use windows::core::{PCWSTR, w};

        struct EvtGuard(EVT_HANDLE);
        impl Drop for EvtGuard {
            fn drop(&mut self) {
                if self.0.0 != 0 {
                    unsafe {
                        let _ = EvtClose(self.0);
                    }
                }
            }
        }

        let lookback_unix = since_unix.saturating_sub(300);
        let since_iso = chrono::DateTime::<chrono::Utc>::from_timestamp(lookback_unix, 0)
            .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            .unwrap_or_else(|| "1970-01-01T00:00:00.000Z".to_owned());
        let query = format!(
            "*[System[(EventID=1000 or EventID=1001) and TimeCreated[@SystemTime>='{since_iso}']]]"
        );
        let query_utf16: Vec<u16> = query.encode_utf16().chain(std::iter::once(0)).collect();
        let Ok(raw_handle) = (unsafe {
            EvtQuery(
                None,
                w!("Application"),
                PCWSTR(query_utf16.as_ptr()),
                EvtQueryChannelPath.0 | EvtQueryReverseDirection.0,
            )
        }) else {
            return false;
        };
        let query_handle = EvtGuard(raw_handle);

        let mut events = [0isize; 12];
        let mut returned = 0u32;
        if unsafe { EvtNext(query_handle.0, &mut events, 1000, 0, &mut returned) }.is_err()
            || returned == 0
        {
            return false;
        }

        let mut entries = Vec::new();
        for &raw_ev in events.iter().take(returned as usize) {
            let ev_guard = EvtGuard(EVT_HANDLE(raw_ev));
            let mut needed = 0u32;
            let mut prop_count = 0u32;
            let _ = unsafe {
                EvtRender(
                    None,
                    ev_guard.0,
                    EvtRenderEventXml.0,
                    0,
                    None,
                    &mut needed,
                    &mut prop_count,
                )
            };
            if needed < 2 {
                continue;
            }
            let wchar_len = (needed as usize).div_ceil(2);
            let mut buf = vec![0u16; wchar_len];
            if unsafe {
                EvtRender(
                    None,
                    ev_guard.0,
                    EvtRenderEventXml.0,
                    (buf.len() * 2) as u32,
                    Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
                    &mut needed,
                    &mut prop_count,
                )
            }
            .is_ok()
            {
                let used_wchars = ((needed as usize) / 2).min(buf.len());
                let xml = String::from_utf16_lossy(&buf[..used_wchars]);
                if let Some(entry) = parse_wer_xml_event(&xml) {
                    entries.push(entry);
                }
            }
        }

        if entries.is_empty() {
            return false;
        }
        {
            let mut report = format!(
                "Moustache Windows Event Log Crash Harvest (Event ID 1000/1001)\nHarvested: {}\n\n",
                Utc::now().to_rfc3339()
            );
            for entry in entries {
                let _ = writeln!(report, "[Event ID {}] {}", entry.event_id, entry.timestamp);
                report.push_str(&entry.raw_redacted);
                report.push_str("\n\n");
            }
            let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
            let _ = fs::write(logs_dir.join(format!("crash_wer_{stamp}.txt")), report);
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = (logs_dir, since_unix);
        false
    }
}

/// Parses one raw XML event returned by native Win32 `EvtRenderEventXml`.
pub fn parse_wer_xml_event(xml: &str) -> Option<WerCrashEntry> {
    let lower = xml.to_ascii_lowercase();
    if !lower.contains("moustache-desktop.exe") && !lower.contains("moustache-cli.exe") {
        return None;
    }
    let extract_tag = |tag: &str| -> Option<String> {
        let open = format!("<{tag}>");
        let close = format!("</{tag}>");
        let a = xml.find(&open)? + open.len();
        let b = xml[a..].find(&close)? + a;
        Some(xml[a..b].trim().to_owned())
    };
    let event_id: u32 = extract_tag("EventID")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let timestamp = xml
        .find("SystemTime='")
        .or_else(|| xml.find("SystemTime=\""))
        .and_then(|pos| {
            let quote = xml.as_bytes()[pos + "SystemTime=".len()] as char;
            let start = pos + "SystemTime=".len() + 1;
            let end = xml[start..].find(quote)? + start;
            Some(xml[start..end].to_owned())
        })
        .unwrap_or_default();
    if !matches!(event_id, 1000 | 1001) {
        return None;
    }
    Some(WerCrashEntry {
        event_id,
        timestamp,
        faulting_app: None,
        faulting_module: None,
        exception_code: None,
        fault_offset: None,
        raw_redacted: redact_sensitive_text(xml.trim()),
    })
}

/// Extracts a concise single-line reason from a multi-line crash summary for UI banners.
pub fn extract_short_crash_reason(summary: &str) -> String {
    let mut message_line: Option<String> = None;
    let mut location_line: Option<String> = None;
    let mut exception_line: Option<String> = None;

    for raw in summary.lines() {
        let line = raw.trim();
        if line.is_empty()
            || line.starts_with("Moustache ")
            || line.starts_with("Timestamp:")
            || line.starts_with("App:")
            || line.starts_with("OS:")
            || line.starts_with("Thread:")
            || line.starts_with("Backtrace:")
        {
            continue;
        }
        if let Some(rest) = line.strip_prefix("Message:") {
            message_line = Some(rest.trim().to_owned());
            break;
        }
        if let Some(rest) = line.strip_prefix("Location:") {
            location_line = Some(rest.trim().to_owned());
        } else if line.starts_with("ExceptionCode:") || line.starts_with("Exception code:") {
            exception_line = Some(line.to_owned());
        }
    }

    let chosen = message_line
        .or(exception_line)
        .or(location_line)
        .unwrap_or_else(|| {
            summary
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with("Moustache "))
                .unwrap_or("A crash log was saved for troubleshooting.")
                .to_owned()
        });
    let mut out = String::new();
    for (idx, ch) in chosen.chars().enumerate() {
        if idx >= 140 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// Collects sanitized recent logs and crash summaries. Never includes user transcripts or keys.
pub fn collect_diagnostics_report(
    data_root: &Path,
    app_version: &str,
    tail_lines: usize,
) -> DiagnosticsReport {
    let logs_dir = data_root.join("logs");
    // The desktop app knows the startup result in memory. Other processes (the CLI)
    // read what the desktop app wrote into the session marker at its startup.
    let (previous_unclean_exit, previous_exit_kind) = match STARTUP_UNCLEAN.get() {
        Some(&unclean) => (
            unclean,
            STARTUP_EXIT_KIND
                .get()
                .copied()
                .flatten()
                .map(|k| k.as_str().to_owned()),
        ),
        None => fs::read_to_string(logs_dir.join(SESSION_LOCK_FILE))
            .ok()
            .and_then(|raw| serde_json::from_str::<SessionLock>(&raw).ok())
            .map(|lock| (lock.previous_unclean_exit, lock.previous_exit_kind))
            .unwrap_or((false, None)),
    };

    let mut crash_files: Vec<(i64, String, PathBuf)> = Vec::new();
    let mut log_files: Vec<(i64, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&logs_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_owned();
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            if name.starts_with("crash_") && (name.ends_with(".txt") || name.ends_with(".dmp")) {
                crash_files.push((mtime, name, path));
            } else if name.starts_with("moustache-") && name.ends_with(".log") {
                log_files.push((mtime, path));
            }
        }
    }

    crash_files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    log_files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    let latest_txt = crash_files.iter().find(|(_, n, _)| n.ends_with(".txt"));
    let latest_crash_file = latest_txt.map(|(_, n, _)| n.clone());
    let latest_crash_summary = latest_txt
        .and_then(|(_, _, p)| fs::read_to_string(p).ok())
        .map(|s| redact_sensitive_text(&s));

    let ack_set: std::collections::HashSet<String> =
        fs::read_to_string(logs_dir.join(ACK_MARKER_FILE))
            .map(|raw| {
                raw.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
    let has_unacknowledged_crash = if !previous_unclean_exit {
        false
    } else if crash_files.iter().any(|(_, n, _)| n.ends_with(".txt")) {
        crash_files
            .iter()
            .filter(|(_, n, _)| n.ends_with(".txt"))
            .any(|(_, n, _)| !ack_set.contains(n))
    } else {
        !ack_set.contains("unclean_exit")
    };

    let mut recent_log_lines = Vec::new();
    if let Some((_, latest_log)) = log_files.first()
        && let Ok(content) = fs::read_to_string(latest_log)
    {
        let all: Vec<String> = content.lines().map(redact_sensitive_text).collect();
        let start = all.len().saturating_sub(tail_lines.max(1));
        recent_log_lines = all[start..].to_vec();
    }

    DiagnosticsReport {
        app_version: app_version.to_owned(),
        os: format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH),
        logs_dir: logs_dir.display().to_string(),
        previous_unclean_exit,
        previous_exit_kind,
        has_unacknowledged_crash,
        latest_crash_summary,
        latest_crash_file,
        crash_files: crash_files.into_iter().map(|(_, n, _)| n).collect(),
        recent_log_lines,
    }
}

/// Marks all currently present crash files + unclean exit banner as dismissed on disk
/// (leaving the crash files intact in `logs/` for diagnostic bundles).
pub fn acknowledge_crash_banner(data_root: &Path, report: &DiagnosticsReport) {
    let logs_dir = data_root.join("logs");
    let _ = fs::create_dir_all(&logs_dir);
    let mut acks: std::collections::BTreeSet<String> =
        fs::read_to_string(logs_dir.join(ACK_MARKER_FILE))
            .map(|raw| {
                raw.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
    acks.insert("unclean_exit".to_owned());
    if let Some(ref latest) = report.latest_crash_file {
        acks.insert(latest.clone());
    }
    for name in &report.crash_files {
        acks.insert(name.clone());
    }
    let content = acks.into_iter().collect::<Vec<_>>().join("\n");
    let _ = fs::write(logs_dir.join(ACK_MARKER_FILE), content);
}

/// Exports a sanitized diagnostic ZIP bundle (`logs/*.log`, crash/WER reports, `status.json`).
/// Never includes SQLite databases, transcripts, `.pcm` recordings, or API keys.
/// Minidumps (`.dmp`) can hold raw memory, so they are copied only when `include_minidumps` is true.
pub fn export_diagnostic_bundle(
    data_root: &Path,
    dest_zip: &Path,
    status_json: &serde_json::Value,
    include_minidumps: bool,
) -> Result<u64, std::io::Error> {
    let logs_dir = data_root.join("logs");
    if let Some(parent) = dest_zip.parent() {
        fs::create_dir_all(parent)?;
    }
    let ctx = crate::crash_report::RedactionContext::from_env();
    let file = File::create(dest_zip)?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);

    let status_pretty =
        serde_json::to_string_pretty(status_json).unwrap_or_else(|_| status_json.to_string());
    zip.start_file("status.json", opts)?;
    zip.write_all(redact_sensitive_text(&status_pretty).as_bytes())?;

    if let Ok(entries) = fs::read_dir(&logs_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.ends_with(".log") || (name.starts_with("crash_") && name.ends_with(".txt")) {
                if let Ok(raw) = fs::read_to_string(&path) {
                    zip.start_file(format!("logs/{name}"), opts)?;
                    zip.write_all(crate::crash_report::redact_report_text(&raw, &ctx).as_bytes())?;
                }
            } else if include_minidumps
                && name.starts_with("crash_")
                && name.ends_with(".dmp")
                && let Ok(meta) = entry.metadata()
                && meta.len() <= 16 * 1024 * 1024
                && let Ok(bytes) = fs::read(&path)
            {
                zip.start_file(format!("logs/{name}"), opts)?;
                zip.write_all(&bytes)?;
            }
        }
    }

    zip.finish()?;
    Ok(fs::metadata(dest_zip)?.len())
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use zip::ZipArchive;

    use super::*;

    #[test]
    fn redacts_transcripts_clipboard_and_api_keys() {
        let input = "\
2026-12-02 INFO [worker] stt done audio_ms=1200\n\
2026-12-02 INFO raw_text=\"secret dictated words\"\n\
2026-12-02 DEBUG clipboard='private password'\n\
2026-12-02 WARN key sk-or-v1-1234567890abcdef failed\n";
        let redacted = redact_sensitive_text(input);
        assert!(redacted.contains("audio_ms=1200"));
        assert!(!redacted.contains("secret dictated words"));
        assert!(!redacted.contains("private password"));
        assert!(!redacted.contains("1234567890abcdef"));
        assert!(redacted.contains("[REDACTED_SENSITIVE_LINE]"));
        assert!(redacted.contains("sk-or-***REDACTED***"));
    }

    #[test]
    fn parses_wer_event_id_1000_and_1001() {
        let sample = "\
---EVENT---
Id: 1000
TimeCreated: 2026-12-02T09:31:58.000Z
Faulting application name: moustache-desktop.exe, version: 2.4.0.0
Faulting module name: ntdll.dll, version: 10.0.26100.1
Exception code: 0xc0000374
Fault offset: 0x0000000000118095
---EVENT---
Id: 1000
TimeCreated: 2026-12-02T09:00:00.000Z
Faulting application name: unrelated.exe, version: 1.0.0.0
Exception code: 0xc0000005
---EVENT---
Id: 1001
TimeCreated: 2026-12-02T08:49:04.000Z
Problem signature:
P1: moustache-cli.exe
Response: Not available
";
        let entries = parse_wer_event_output(sample);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].event_id, 1000);
        assert!(
            entries[0]
                .faulting_module
                .as_deref()
                .unwrap_or("")
                .contains("ntdll.dll")
        );
        assert_eq!(entries[0].exception_code.as_deref(), Some("0xc0000374"));
        assert_eq!(entries[1].event_id, 1001);
    }

    #[test]
    fn diagnostic_bundle_zip_includes_redacted_logs_and_excludes_db_or_pcm() {
        let dir = tempfile::tempdir().expect("tempdir");
        let logs = dir.path().join("logs");
        let data = dir.path().join("data");
        let rec = dir.path().join("recovery");
        fs::create_dir_all(&logs).expect("logs");
        fs::create_dir_all(&data).expect("data");
        fs::create_dir_all(&rec).expect("rec");

        fs::write(data.join("moustache.db"), b"TOP_SECRET_SQLITE_DB").expect("db");
        fs::write(rec.join("active_dictation.pcm"), b"RAW_AUDIO_BYTES").expect("pcm");
        fs::write(
            logs.join("moustache-2026-12-02.log"),
            "INFO started\nINFO final_text=\"must never leak\"\n",
        )
        .expect("log");
        fs::write(
            logs.join("crash_20261202T093158Z.txt"),
            "ExceptionCode: 0xc0000374\napi_key=sk-1234567890abcd\n",
        )
        .expect("crash");

        let zip_path = dir.path().join("bundle.zip");
        let bytes = export_diagnostic_bundle(
            dir.path(),
            &zip_path,
            &serde_json::json!({"version": "2.4.2", "clipboard": "do not include"}),
            false,
        )
        .expect("export bundle");
        assert!(bytes > 0);

        let mut archive = ZipArchive::new(File::open(&zip_path).expect("open zip")).expect("zip");
        let names: Vec<String> = (0..archive.len())
            .map(|i| {
                archive
                    .by_index(i)
                    .expect("entry")
                    .name()
                    .expect("utf8 name")
                    .into_owned()
            })
            .collect();
        assert!(names.contains(&"status.json".to_owned()));
        assert!(names.contains(&"logs/moustache-2026-12-02.log".to_owned()));
        assert!(names.contains(&"logs/crash_20261202T093158Z.txt".to_owned()));
        assert!(
            !names
                .iter()
                .any(|n| n.ends_with(".db") || n.ends_with(".pcm"))
        );

        let mut log_content = String::new();
        archive
            .by_name("logs/moustache-2026-12-02.log")
            .expect("log entry")
            .read_to_string(&mut log_content)
            .expect("read log");
        assert!(!log_content.contains("must never leak"));
    }

    #[test]
    fn diagnostic_bundle_includes_minidump_only_when_opted_in() {
        let dir = tempfile::tempdir().expect("tempdir");
        let logs = dir.path().join("logs");
        fs::create_dir_all(&logs).expect("logs");
        fs::write(
            logs.join("crash_20261221T110000Z.txt"),
            "Moustache Crash Report (Win32 SEH)\nExceptionCode: 0xc0000005\n",
        )
        .expect("crash");
        fs::write(logs.join("crash_20261221T110000Z.dmp"), b"MDMP_RAW_MEMORY").expect("dmp");
        let status = serde_json::json!({"version": "2.4.9"});

        let names_of = |zip_path: &Path| -> Vec<String> {
            let mut archive =
                ZipArchive::new(File::open(zip_path).expect("open zip")).expect("zip");
            (0..archive.len())
                .map(|i| {
                    archive
                        .by_index(i)
                        .expect("entry")
                        .name()
                        .expect("utf8 name")
                        .into_owned()
                })
                .collect()
        };

        let without = dir.path().join("without.zip");
        export_diagnostic_bundle(dir.path(), &without, &status, false).expect("export without");
        let names = names_of(&without);
        assert!(names.contains(&"logs/crash_20261221T110000Z.txt".to_owned()));
        assert!(!names.iter().any(|n| n.ends_with(".dmp")));

        let with = dir.path().join("with.zip");
        export_diagnostic_bundle(dir.path(), &with, &status, true).expect("export with");
        let names = names_of(&with);
        assert!(names.contains(&"logs/crash_20261221T110000Z.dmp".to_owned()));
    }

    #[test]
    fn suppresses_http_client_debug_and_info_log_spam() {
        assert!(!should_log_target(
            "hyper_util::client::legacy::connect",
            &tracing::Level::DEBUG
        ));
        assert!(!should_log_target(
            "hyper::proto::h1",
            &tracing::Level::INFO
        ));
        assert!(!should_log_target(
            "reqwest::connect",
            &tracing::Level::DEBUG
        ));
        assert!(should_log_target(
            "hyper_util::client",
            &tracing::Level::WARN
        ));
        assert!(should_log_target("reqwest::retry", &tracing::Level::ERROR));
        assert!(should_log_target(
            "core_voice::local_llm",
            &tracing::Level::DEBUG
        ));
    }

    #[test]
    fn extract_short_crash_reason_keeps_single_concise_line() {
        let wall = "Moustache Crash Report (Rust Panic)\n\
                    Timestamp: 2026-12-03T10:00:00Z\n\
                    App: moustache-desktop v2.4.6\n\
                    Thread: tokio-rt-worker\n\
                    Location: dictionary.rs:234:38\n\
                    Message: end byte index 6 is not a char boundary\n\n\
                    Backtrace:\n0: std::panicking::begin_panic\n1: huge_stack\n";
        let short = extract_short_crash_reason(wall);
        assert_eq!(short, "end byte index 6 is not a char boundary");
        assert!(!short.contains("Backtrace"));
    }

    #[test]
    fn parse_wer_xml_extracts_moustache_crash_events_only() {
        let xml = "<Event><System><EventID>1000</EventID><TimeCreated SystemTime='2026-12-03T10:00:00.000Z'/></System><EventData><Data>moustache-desktop.exe</Data></EventData></Event>";
        let entry = parse_wer_xml_event(xml).expect("moustache WER XML");
        assert_eq!(entry.event_id, 1000);
        assert_eq!(entry.timestamp, "2026-12-03T10:00:00.000Z");

        let other = "<Event><System><EventID>1000</EventID><TimeCreated SystemTime='2026-12-03T10:00:00.000Z'/></System><EventData><Data>notepad.exe</Data></EventData></Event>";
        assert!(parse_wer_xml_event(other).is_none());
    }

    #[test]
    fn classifies_unclean_exit_from_session_crash_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let logs = dir.path();
        let started = Utc::now().timestamp() - 60;
        assert_eq!(
            classify_unclean_exit(logs, started, false),
            UncleanExitKind::Unknown
        );
        assert_eq!(
            classify_unclean_exit(logs, started, true),
            UncleanExitKind::NativeCrash { minidump: false }
        );
        fs::write(
            logs.join("crash_20261221T100000Z.txt"),
            "Moustache Crash Report (Win32 SEH)\nExceptionCode: 0xc0000005\n",
        )
        .expect("seh");
        fs::write(logs.join("crash_20261221T100000Z.dmp"), b"MDMP").expect("dmp");
        let kind = classify_unclean_exit(logs, started, false);
        assert_eq!(kind, UncleanExitKind::NativeCrash { minidump: true });
        assert_eq!(kind.as_str(), "native_crash");
        assert_eq!(kind.log_label(), "native_crash(minidump)");
        // Files from before the session started do not count.
        assert_eq!(
            classify_unclean_exit(logs, Utc::now().timestamp() + 600, false),
            UncleanExitKind::Unknown
        );
        fs::write(
            logs.join("crash_20261221T100001Z.txt"),
            "Moustache Crash Report (Rust Panic)\nMessage: boom\n",
        )
        .expect("panic");
        assert_eq!(
            classify_unclean_exit(logs, started, false),
            UncleanExitKind::Panic
        );
        assert_eq!(
            UncleanExitKind::Unknown.log_label(),
            "unknown(killed or power loss)"
        );
    }

    #[test]
    fn clean_exit_marker_round_trip_and_cli_reads_previous_exit_kind() {
        let dir = tempfile::tempdir().expect("tempdir");
        let logs = dir.path().join("logs");
        fs::create_dir_all(&logs).expect("logs");
        let lock = SessionLock {
            pid: 1,
            started_at_unix: 0,
            version: "2.4.9".into(),
            clean_exit: false,
            previous_unclean_exit: true,
            previous_exit_kind: Some("panic".into()),
        };
        fs::write(
            logs.join(SESSION_LOCK_FILE),
            serde_json::to_string(&lock).expect("json"),
        )
        .expect("lock");
        mark_clean_exit(dir.path());
        let read = |p: &Path| -> SessionLock {
            serde_json::from_str(&fs::read_to_string(p).expect("read")).expect("parse")
        };
        assert!(read(&logs.join(SESSION_LOCK_FILE)).clean_exit);
        mark_session_running(dir.path());
        assert!(!read(&logs.join(SESSION_LOCK_FILE)).clean_exit);

        // Old markers without the new fields still parse.
        let legacy = r#"{"pid":1,"startedAtUnix":0,"version":"2.4.7","cleanExit":false}"#;
        assert!(serde_json::from_str::<SessionLock>(legacy).is_ok());

        // Test processes never set STARTUP_UNCLEAN, so the marker file is used.
        let report = collect_diagnostics_report(dir.path(), "2.4.9", 5);
        assert!(report.previous_unclean_exit);
        assert_eq!(report.previous_exit_kind.as_deref(), Some("panic"));
    }

    #[test]
    fn acknowledge_crash_banner_persists_across_repeated_collect_reports() {
        let dir = tempfile::tempdir().expect("tempdir");
        let logs = dir.path().join("logs");
        fs::create_dir_all(&logs).expect("logs");
        fs::write(
            logs.join("crash_20261203T100000Z.txt"),
            "Message: simulated crash\n",
        )
        .expect("crash 1");
        fs::write(
            logs.join("crash_wer_20261203T100000Z.txt"),
            "[Event ID 1000]\n",
        )
        .expect("crash 2");

        let report = collect_diagnostics_report(dir.path(), "2.4.6", 20);
        assert_eq!(report.crash_files.len(), 2);
        acknowledge_crash_banner(dir.path(), &report);

        let acked = fs::read_to_string(logs.join(ACK_MARKER_FILE)).expect("ack marker");
        assert!(acked.contains("crash_20261203T100000Z.txt"));
        assert!(acked.contains("crash_wer_20261203T100000Z.txt"));
        // Original crash files remain in logs/ for diagnostic bundles.
        let report_after = collect_diagnostics_report(dir.path(), "2.4.6", 20);
        assert_eq!(report_after.crash_files.len(), 2);
        assert!(!report_after.has_unacknowledged_crash);
    }
}
