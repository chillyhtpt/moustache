//! User-initiated crash reports for the private crash issue tracker.
//!
//! Nothing here uploads data. The user sees a preview, then the app opens a prefilled
//! GitHub "new issue" page in the browser and saves a redacted `.zip` that the user can
//! attach by hand. The app holds no tokens. Audio, meeting text, transcripts, the SQLite
//! database and settings are never read.

use std::fmt::Write as FmtWrite;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use specta::Type;
use zip::CompressionMethod;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::diagnostics::{
    collect_diagnostics_report, extract_short_crash_reason, redact_sensitive_text,
};

/// Private GitHub repository that receives crash reports. The main repository is public.
pub const CRASH_REPORT_REPO: &str = "chillyhtpt/moustache-crashes";
/// Browsers and GitHub accept longer links, but stay well under the common 8 KB limits.
pub const MAX_ISSUE_URL_CHARS: usize = 7_500;
/// Number of recent (redacted) log lines in the zip file.
pub const CRASH_REPORT_LOG_LINES: usize = 300;
const MAX_CRASH_TEXT_FILES: usize = 5;
const MAX_MINIDUMPS: usize = 2;
const MAX_MINIDUMP_BYTES: u64 = 16 * 1024 * 1024;
const TRUNCATION_NOTE: &str =
    "\n_Shortened to fit in the link. The zip file has the full content._\n";

/// Personal values to remove from report text. Use [`RedactionContext::from_env`] in the app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedactionContext {
    pub user_names: Vec<String>,
    pub computer_name: Option<String>,
}

impl RedactionContext {
    /// Reads `%USERNAME%`, `$USER`, `$USERNAME` and `%COMPUTERNAME%`.
    pub fn from_env() -> Self {
        let mut user_names: Vec<String> = Vec::new();
        for var in ["USERNAME", "USER"] {
            if let Ok(value) = std::env::var(var) {
                let value = value.trim().to_owned();
                if !value.is_empty() && !user_names.iter().any(|u| u.eq_ignore_ascii_case(&value)) {
                    user_names.push(value);
                }
            }
        }
        let computer_name = std::env::var("COMPUTERNAME")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        Self {
            user_names,
            computer_name,
        }
    }
}

/// Applies [`redact_sensitive_text`] and then removes user names (in paths and as words),
/// e-mail addresses, audio device names in `*device*=` log fields and the machine name.
pub fn redact_report_text(input: &str, ctx: &RedactionContext) -> String {
    let base = redact_sensitive_text(input);
    let mut out = String::with_capacity(base.len());
    for (idx, line) in base.lines().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let mut l = redact_user_paths(line);
        l = redact_device_fields(&l);
        l = redact_emails(&l);
        for name in &ctx.user_names {
            l = replace_word(&l, name, "<user>");
        }
        if let Some(ref computer) = ctx.computer_name {
            l = replace_word(&l, computer, "<computer>");
        }
        out.push_str(&l);
    }
    out
}

fn is_path_name_end(b: u8) -> bool {
    matches!(
        b,
        b'\\' | b'/' | b'"' | b'\'' | b'`' | b'\t' | b'(' | b')' | b'<' | b'>' | b',' | b';' | b':'
    )
}

/// True when `rest` starts with optional spaces followed by `identifier=` (a new log field).
fn starts_field(rest: &[u8]) -> bool {
    let mut i = 0;
    while i < rest.len() && rest[i] == b' ' {
        i += 1;
    }
    let start = i;
    while i < rest.len() && (rest[i].is_ascii_alphanumeric() || rest[i] == b'_' || rest[i] == b'.')
    {
        i += 1;
    }
    i > start && rest[start].is_ascii_alphabetic() && i < rest.len() && rest[i] == b'='
}

/// `C:\Users\<name>\`, `/home/<name>/` and `/Users/<name>/` -> `<user>`.
fn redact_user_paths(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' || b == b'/' {
            let rest = &lower[i + 1..];
            let marker = if rest.starts_with("users") {
                5
            } else if rest.starts_with("home") {
                4
            } else {
                0
            };
            if marker > 0 {
                let mut j = i + 1 + marker;
                let sep_start = j;
                // Windows and macOS profile names can contain spaces; Linux ones do not.
                let spaces_allowed = marker == 5;
                while j < bytes.len() && (bytes[j] == b'\\' || bytes[j] == b'/') {
                    j += 1;
                }
                let name_start = j;
                while j < bytes.len() {
                    let c = bytes[j];
                    if is_path_name_end(c) {
                        break;
                    }
                    // Stop before a new log field.
                    if c == b' ' && (!spaces_allowed || starts_field(&bytes[j..])) {
                        break;
                    }
                    j += 1;
                }
                // Do not swallow trailing spaces.
                let mut name_end = j;
                while name_end > name_start && bytes[name_end - 1] == b' ' {
                    name_end -= 1;
                }
                if j > sep_start
                    && name_end > name_start
                    && name_start > sep_start
                    && &line[name_start..name_end] != "<user>"
                {
                    out.push_str(&line[last..name_start]);
                    out.push_str("<user>");
                    last = name_end;
                    i = name_end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out.push_str(&line[last..]);
    out
}

/// `device=Speakers (Realtek Audio) rms=-20` -> `device=<device> rms=-20`. Applies to every
/// field whose key contains `device`, quoted or not.
fn redact_device_fields(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        let at_word_start = i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t';
        if !at_word_start || !bytes[i].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let key_start = i;
        let mut j = i;
        while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
            j += 1;
        }
        if j >= bytes.len() || bytes[j] != b'=' {
            i = j.max(i + 1);
            continue;
        }
        let key = line[key_start..j].to_ascii_lowercase();
        let value_start = j + 1;
        if !key.contains("device") {
            i = value_start;
            continue;
        }
        let mut k = value_start;
        if k < bytes.len() && bytes[k] == b'"' {
            k += 1;
            while k < bytes.len() {
                if bytes[k] == b'\\' {
                    k += 2;
                    continue;
                }
                if bytes[k] == b'"' {
                    k += 1;
                    break;
                }
                k += 1;
            }
            k = k.min(bytes.len());
        } else {
            while k < bytes.len() {
                if bytes[k] == b' ' && starts_field(&bytes[k..]) {
                    break;
                }
                k += 1;
            }
        }
        out.push_str(&line[last..value_start]);
        out.push_str("<device>");
        last = k;
        i = k;
    }
    out.push_str(&line[last..]);
    out
}

fn is_email_local(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-')
}

fn is_email_domain(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')
}

fn redact_emails(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'@' {
            i += 1;
            continue;
        }
        let mut start = i;
        while start > last && is_email_local(bytes[start - 1]) {
            start -= 1;
        }
        let mut end = i + 1;
        while end < bytes.len() && is_email_domain(bytes[end]) {
            end += 1;
        }
        while end > i + 1 && matches!(bytes[end - 1], b'.' | b'-') {
            end -= 1;
        }
        let domain = &line[i + 1..end];
        let tld_ok = domain.rsplit_once('.').is_some_and(|(host, tld)| {
            !host.is_empty() && tld.len() >= 2 && tld.bytes().all(|c| c.is_ascii_alphabetic())
        });
        if start < i && tld_ok {
            out.push_str(&line[last..start]);
            out.push_str("<email>");
            last = end;
            i = end;
        } else {
            i += 1;
        }
    }
    out.push_str(&line[last..]);
    out
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// Replaces whole-word, ASCII case-insensitive occurrences of `word`.
fn replace_word(line: &str, word: &str, replacement: &str) -> String {
    if word.chars().count() < 2 {
        return line.to_owned();
    }
    let hay = line.to_ascii_lowercase();
    let needle = word.to_ascii_lowercase();
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut last = 0;
    let mut from = 0;
    while let Some(pos) = hay[from..].find(&needle) {
        let start = from + pos;
        let end = start + needle.len();
        let before_ok = start == 0 || !is_word_byte(bytes[start - 1]);
        let after_ok = end >= bytes.len() || !is_word_byte(bytes[end]);
        let is_placeholder =
            start > 0 && bytes[start - 1] == b'<' && end < bytes.len() && bytes[end] == b'>';
        if before_ok && after_ok && !is_placeholder {
            out.push_str(&line[last..start]);
            out.push_str(replacement);
            last = end;
        }
        from = end;
    }
    out.push_str(&line[last..]);
    out
}

fn is_unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~')
}

/// RFC 3986 percent-encoding of a query parameter value.
pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for b in input.bytes() {
        if is_unreserved(b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn encoded_len(input: &str) -> usize {
    input
        .bytes()
        .map(|b| if is_unreserved(b) { 1 } else { 3 })
        .sum()
}

/// Longest prefix of `input` whose encoded length is at most `max`.
fn truncate_to_encoded_len(input: &str, max: usize) -> (String, bool) {
    let mut used = 0;
    for (idx, ch) in input.char_indices() {
        let mut buf = [0u8; 4];
        let len = encoded_len(ch.encode_utf8(&mut buf));
        if used + len > max {
            return (input[..idx].to_owned(), true);
        }
        used += len;
    }
    (input.to_owned(), false)
}

/// Builds the GitHub "new issue" link for [`CRASH_REPORT_REPO`].
pub fn issue_url(repo: &str, title: &str, body: &str) -> String {
    format!(
        "https://github.com/{repo}/issues/new?title={}&body={}",
        percent_encode(title),
        percent_encode(body)
    )
}

fn issue_url_prefix_len(repo: &str, title: &str) -> usize {
    format!("https://github.com/{repo}/issues/new?title=&body=").len() + encoded_len(title)
}

/// Shortens the issue body so the full link stays within `max_url` characters. The
/// recent log lines are kept newest-first; anything cut is noted in the body.
pub fn fit_issue_body(
    repo: &str,
    title: &str,
    header: &str,
    crash_summary: Option<&str>,
    log_lines: &[String],
    max_url: usize,
) -> (String, bool) {
    let budget = max_url.saturating_sub(issue_url_prefix_len(repo, title));
    let mut truncated = false;
    let mut body = header.to_owned();

    if let Some(summary) = crash_summary {
        let open = "\n### Latest crash report\n```text\n";
        let close = "\n```\n";
        let room = (budget * 3 / 5)
            .saturating_sub(encoded_len(&body) + encoded_len(open) + encoded_len(close));
        let (text, cut) = truncate_to_encoded_len(&fence_safe(summary), room);
        truncated |= cut;
        body.push_str(open);
        body.push_str(&text);
        if cut {
            body.push_str("\n[...]");
        }
        body.push_str(close);
    }

    if !log_lines.is_empty() {
        let open = "\n### Recent log lines (newest last)\n```text\n";
        let close = "```\n";
        let reserve = encoded_len(open) + encoded_len(close) + encoded_len(TRUNCATION_NOTE);
        let mut room = budget.saturating_sub(encoded_len(&body) + reserve);
        let mut picked: Vec<String> = Vec::new();
        for line in log_lines.iter().rev() {
            let line = fence_safe(line);
            let cost = encoded_len(&line) + 3;
            if cost > room {
                break;
            }
            room -= cost;
            picked.push(line);
        }
        if picked.len() < log_lines.len() {
            truncated = true;
        }
        if !picked.is_empty() {
            body.push_str(open);
            for line in picked.iter().rev() {
                body.push_str(line);
                body.push('\n');
            }
            body.push_str(close);
        }
    }

    if truncated {
        body.push_str(TRUNCATION_NOTE);
    }
    if encoded_len(&body) > budget {
        // Last resort: the header alone is too long.
        let room = budget.saturating_sub(encoded_len(TRUNCATION_NOTE) + encoded_len("\n```\n"));
        let (mut cut, _) = truncate_to_encoded_len(&body, room);
        if cut.matches("```").count() % 2 == 1 {
            cut.push_str("\n```\n");
        }
        cut.push_str(TRUNCATION_NOTE);
        body = cut;
        truncated = true;
    }
    (body, truncated)
}

/// Prevents log text from closing the Markdown code block.
fn fence_safe(text: &str) -> String {
    text.replace("```", "'''")
}

/// One file in the crash report zip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CrashReportFile {
    pub name: String,
    pub bytes: f64,
}

/// What the user sees before anything leaves the PC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CrashReportPreview {
    pub repo: String,
    pub title: String,
    /// Exact issue text that goes into the browser link.
    pub issue_body: String,
    pub issue_url: String,
    pub body_truncated: bool,
    pub exit_kind: Option<String>,
    /// File name of the zip file that is saved on Send.
    pub zip_file_name: String,
    pub files: Vec<CrashReportFile>,
    /// Human-readable preview of the issue text and of every file in the zip.
    pub preview_text: String,
    /// True when the zip holds Windows minidumps (`.dmp`). Opt-in, default off.
    pub include_minidumps: bool,
}

/// Result of Send: where the zip is and which link was built.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct CrashReportSaved {
    pub zip_path: String,
    pub issue_url: String,
    pub zip_bytes: f64,
    pub file_count: u32,
    /// Set when the zip was saved but the browser could not be opened.
    pub browser_error: Option<String>,
}

/// A prepared report: the preview plus the exact zip entries it describes.
#[derive(Debug, Clone)]
pub struct CrashReportBundle {
    pub preview: CrashReportPreview,
    entries: Vec<(String, Vec<u8>)>,
}

impl CrashReportBundle {
    pub fn entry_names(&self) -> Vec<&str> {
        self.entries.iter().map(|(n, _)| n.as_str()).collect()
    }
}

/// Sentence shown in the preview when minidumps are included.
pub const MINIDUMP_PRIVACY_SENTENCE: &str = "Crash dumps contain memory from the moment of the crash. They can contain fragments of text you dictated or of a meeting.";

/// Collects a redacted crash report from `data_root/logs` only.
/// Minidumps (`.dmp`) are read only when `include_minidumps` is true.
pub fn build_crash_report(
    data_root: &Path,
    app_version: &str,
    ctx: &RedactionContext,
    include_minidumps: bool,
) -> CrashReportBundle {
    let report = collect_diagnostics_report(data_root, app_version, CRASH_REPORT_LOG_LINES);
    let red = |s: &str| redact_report_text(s, ctx);
    let logs_dir = data_root.join("logs");

    let log_lines: Vec<String> = report.recent_log_lines.iter().map(|l| red(l)).collect();
    let crash_summary = report.latest_crash_summary.as_deref().map(red);
    let short_reason = crash_summary
        .as_deref()
        .map(extract_short_crash_reason)
        .unwrap_or_else(|| "Problem report".to_owned());
    let mut title = format!("[{app_version}] {short_reason}");
    if title.chars().count() > 120 {
        title = title.chars().take(117).collect::<String>() + "...";
    }

    let stamp = Utc::now().format("%Y%m%dT%H%M%SZ");
    let zip_file_name = format!("moustache-crash-report-{stamp}.zip");
    let exit_kind = report.previous_exit_kind.clone();

    let summary_json = serde_json::json!({
        "appVersion": report.app_version,
        "os": report.os,
        "logsDir": red(&report.logs_dir),
        "previousUncleanExit": report.previous_unclean_exit,
        "previousExitKind": report.previous_exit_kind,
        "hasUnacknowledgedCrash": report.has_unacknowledged_crash,
        "latestCrashFile": report.latest_crash_file,
        "crashFiles": report.crash_files,
    });

    let mut header = String::new();
    let _ = writeln!(
        header,
        "<!-- Drag the file {zip_file_name} from your Downloads folder into this box to attach it. -->"
    );
    let _ = writeln!(
        header,
        "**What happened before the problem?**\n\n(optional)\n"
    );
    let _ = writeln!(header, "### Diagnostics summary");
    let _ = writeln!(header, "- App version: {}", report.app_version);
    let _ = writeln!(header, "- OS: {}", report.os);
    let _ = writeln!(
        header,
        "- Previous run ended without clean shutdown: {}",
        report.previous_unclean_exit
    );
    let _ = writeln!(
        header,
        "- Previous exit kind: {}",
        report.previous_exit_kind.as_deref().unwrap_or("n/a")
    );
    let _ = writeln!(
        header,
        "- Unacknowledged crash: {}",
        report.has_unacknowledged_crash
    );
    let _ = writeln!(
        header,
        "- Latest crash file: {}",
        report.latest_crash_file.as_deref().unwrap_or("none")
    );
    let _ = writeln!(header, "- Saved crash files: {}", report.crash_files.len());
    let _ = writeln!(header, "- Zip file: {zip_file_name}");

    let (issue_body, body_truncated) = fit_issue_body(
        CRASH_REPORT_REPO,
        &title,
        &header,
        crash_summary.as_deref(),
        &log_lines,
        MAX_ISSUE_URL_CHARS,
    );
    let url = issue_url(CRASH_REPORT_REPO, &title, &issue_body);

    // Full (not shortened) report for the zip.
    let mut full_report = header.clone();
    if let Some(ref summary) = crash_summary {
        let _ = write!(
            full_report,
            "\n### Latest crash report\n```text\n{}\n```\n",
            fence_safe(summary)
        );
    }

    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("report.md".to_owned(), full_report.into_bytes()),
        (
            "summary.json".to_owned(),
            serde_json::to_string_pretty(&summary_json)
                .unwrap_or_default()
                .into_bytes(),
        ),
        (
            "logs/recent.log".to_owned(),
            (log_lines.join("\n") + "\n").into_bytes(),
        ),
    ];

    let mut texts: Vec<(i64, String, PathBuf)> = Vec::new();
    let mut dumps: Vec<(i64, String, PathBuf, u64)> = Vec::new();
    if let Ok(dir) = fs::read_dir(&logs_dir) {
        for entry in dir.flatten() {
            let path = entry.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_owned();
            if !path.is_file() || !name.starts_with("crash_") {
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
            if name.ends_with(".txt") {
                texts.push((mtime, name, path));
            } else if include_minidumps
                && name.ends_with(".dmp")
                && meta.len() <= MAX_MINIDUMP_BYTES
            {
                dumps.push((mtime, name, path, meta.len()));
            }
        }
    }
    texts.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    dumps.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    for (_, name, path) in texts.into_iter().take(MAX_CRASH_TEXT_FILES) {
        if let Ok(raw) = fs::read_to_string(&path) {
            entries.push((format!("crash/{name}"), red(&raw).into_bytes()));
        }
    }
    for (_, name, path, _) in dumps.into_iter().take(MAX_MINIDUMPS) {
        if let Ok(bytes) = fs::read(&path) {
            entries.push((format!("crash/{name}"), bytes));
        }
    }

    let files: Vec<CrashReportFile> = entries
        .iter()
        .map(|(name, bytes)| CrashReportFile {
            name: name.clone(),
            bytes: bytes.len() as f64,
        })
        .collect();

    let mut preview_text = String::new();
    let _ = writeln!(
        preview_text,
        "=== 1. Text for the GitHub issue (opens in your browser; you can edit it before you submit) ==="
    );
    let _ = writeln!(preview_text, "Repository: {CRASH_REPORT_REPO} (private)");
    let _ = writeln!(preview_text, "Title: {title}\n");
    preview_text.push_str(&issue_body);
    let _ = writeln!(
        preview_text,
        "\n=== 2. Zip file saved on this PC: {zip_file_name} (attach it to the issue only if you want) ==="
    );
    for f in &files {
        let _ = writeln!(preview_text, "- {} ({} bytes)", f.name, f.bytes);
    }
    if include_minidumps {
        let _ = writeln!(preview_text, "\n{MINIDUMP_PRIVACY_SENTENCE}");
    }
    for (name, bytes) in &entries {
        if name.ends_with(".dmp") {
            let _ = writeln!(
                preview_text,
                "\n--- {name} ---\nBinary minidump ({} bytes). It contains the thread stacks of the crashed process, not the full memory. It is not shown here.",
                bytes.len()
            );
        } else {
            let _ = writeln!(
                preview_text,
                "\n--- {name} ---\n{}",
                String::from_utf8_lossy(bytes)
            );
        }
    }

    CrashReportBundle {
        preview: CrashReportPreview {
            repo: CRASH_REPORT_REPO.to_owned(),
            title,
            issue_body,
            issue_url: url,
            body_truncated,
            exit_kind,
            zip_file_name,
            files,
            preview_text,
            include_minidumps,
        },
        entries,
    }
}

/// Writes the prepared zip into `dest_dir` and returns its location.
pub fn write_crash_report_zip(
    bundle: &CrashReportBundle,
    dest_dir: &Path,
) -> Result<CrashReportSaved, std::io::Error> {
    fs::create_dir_all(dest_dir)?;
    let zip_path = dest_dir.join(&bundle.preview.zip_file_name);
    let file = File::create(&zip_path)?;
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, bytes) in &bundle.entries {
        zip.start_file(name.as_str(), opts)?;
        zip.write_all(bytes)?;
    }
    zip.finish()?;
    let zip_bytes = fs::metadata(&zip_path)?.len();
    tracing::info!(
        file = %bundle.preview.zip_file_name,
        bytes = zip_bytes,
        files = bundle.entries.len(),
        "crash report bundle created"
    );
    Ok(CrashReportSaved {
        zip_path: zip_path.display().to_string(),
        issue_url: bundle.preview.issue_url.clone(),
        zip_bytes: zip_bytes as f64,
        file_count: bundle.entries.len() as u32,
        browser_error: None,
    })
}

/// The user's Downloads folder when it exists, else `data_root/logs`.
pub fn crash_report_dest_dir(data_root: &Path) -> PathBuf {
    downloads_dir()
        .filter(|d| d.is_dir())
        .unwrap_or_else(|| data_root.join("logs"))
}

fn downloads_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{
            FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
        };

        // SAFETY: the returned buffer is freed with CoTaskMemFree as the API requires.
        if let Ok(pwstr) =
            unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }
        {
            // SAFETY: `pwstr` is a valid NUL-terminated string from the shell.
            let path = unsafe { pwstr.to_string() }.ok();
            // SAFETY: allocated by SHGetKnownFolderPath.
            unsafe { CoTaskMemFree(Some(pwstr.0 as *const core::ffi::c_void)) };
            if let Some(path) = path {
                return Some(PathBuf::from(path));
            }
        }
        std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Downloads"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(|p| PathBuf::from(p).join("Downloads"))
    }
}

/// Opens a prefilled crash issue link in the default browser. Only links to the
/// crash repository's "new issue" page are accepted.
pub fn open_crash_issue_in_browser(url: &str) -> Result<(), String> {
    let allowed = format!("https://github.com/{CRASH_REPORT_REPO}/issues/new?");
    if !url.starts_with(&allowed) {
        return Err("Refusing to open a link outside the crash report repository.".to_owned());
    }
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::{PCWSTR, w};

        let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is NUL-terminated and outlives the call.
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize <= 32 {
            return Err("Could not open the browser.".to_owned());
        }
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        let program = "open";
        #[cfg(not(target_os = "macos"))]
        let program = "xdg-open";
        let mut cmd = std::process::Command::new(program);
        cmd.arg(url);
        crate::configure_no_window(&mut cmd);
        cmd.spawn().map_err(|e| e.to_string())?;
    }
    tracing::info!(url_chars = url.len(), "crash report issue page opened");
    Ok(())
}

/// Opens the file manager with `path` selected (Windows, macOS) or its folder (Linux).
pub fn reveal_in_file_manager(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err("The file does not exist anymore.".to_owned());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new("explorer");
        cmd.raw_arg(format!("/select,\"{}\"", path.display()));
        crate::configure_no_window(&mut cmd);
        cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        cmd.arg("-R").arg(path);
        crate::configure_no_window(&mut cmd);
        cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let dir = path.parent().unwrap_or(path);
        let mut cmd = std::process::Command::new("xdg-open");
        cmd.arg(dir);
        crate::configure_no_window(&mut cmd);
        cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use zip::ZipArchive;

    use super::*;

    fn ctx() -> RedactionContext {
        RedactionContext {
            user_names: vec!["jdoe".to_owned()],
            computer_name: Some("DESKTOP-7Q2X9".to_owned()),
        }
    }

    #[test]
    fn redacts_windows_unix_and_mac_user_paths() {
        let c = RedactionContext::default();
        assert_eq!(
            redact_report_text(r"open C:\Users\alice\AppData\Roaming\x.log failed", &c),
            r"open C:\Users\<user>\AppData\Roaming\x.log failed"
        );
        assert_eq!(
            redact_report_text(r#"path="C:\\Users\\alice\\AppData""#, &c),
            r#"path="C:\\Users\\<user>\\AppData""#
        );
        assert_eq!(
            redact_report_text(r"at c:/users/Bob Smith/.cargo/x.rs:1", &c),
            r"at c:/users/<user>/.cargo/x.rs:1"
        );
        assert_eq!(
            redact_report_text(r"dir=C:\Users\Bob Smith\Downloads kind=x", &c),
            r"dir=C:\Users\<user>\Downloads kind=x"
        );
        assert_eq!(
            redact_report_text("/home/carol/.local/share and /Users/dave/Library", &c),
            "/home/<user>/.local/share and /Users/<user>/Library"
        );
        // Not a user folder.
        assert_eq!(redact_report_text("/usersettings/a", &c), "/usersettings/a");
    }

    #[test]
    fn redacts_env_user_name_computer_name_and_emails() {
        let out = redact_report_text(
            "login JDoe on DESKTOP-7Q2X9 mail john.doe+x@example.co.uk jdoeville ok",
            &ctx(),
        );
        assert_eq!(out, "login <user> on <computer> mail <email> jdoeville ok");
        // Version strings with @ are not e-mail addresses.
        let c = RedactionContext::default();
        assert_eq!(redact_report_text("pkg@2.4.8", &c), "pkg@2.4.8");
        // A user name equal to a placeholder word does not nest placeholders.
        let user = RedactionContext {
            user_names: vec!["user".to_owned()],
            computer_name: None,
        };
        assert_eq!(
            redact_report_text(r"C:\Users\user\x user", &user),
            r"C:\Users\<user>\x <user>"
        );
    }

    #[test]
    fn redacts_audio_device_fields() {
        let c = RedactionContext::default();
        assert_eq!(
            redact_report_text(
                "INFO loopback capture started role=console device=Speakers (Realtek(R) Audio) peak_dbfs=-3.0",
                &c
            ),
            "INFO loopback capture started role=console device=<device> peak_dbfs=-3.0"
        );
        assert_eq!(
            redact_report_text(
                r#"INFO hot-swap device="Headset (Jabra Evolve2 65)" ok=true"#,
                &c
            ),
            r#"INFO hot-swap device=<device> ok=true"#
        );
        assert_eq!(
            redact_report_text("input_device=USB Mic", &c),
            "input_device=<device>"
        );
        // Message text before the fields is kept.
        assert_eq!(
            redact_report_text("audio device hot-swap: reopened", &c),
            "audio device hot-swap: reopened"
        );
    }

    #[test]
    fn keeps_panic_messages_and_still_masks_secrets() {
        let c = ctx();
        let out = redact_report_text(
            "Message: byte index 3 is not a char boundary; it is inside 'é' (bytes 2..4) of `héllo`",
            &c,
        );
        assert!(out.contains("inside 'é'"));
        let out = redact_report_text("key sk-or-v1-1234567890abcdef", &c);
        assert!(!out.contains("1234567890abcdef"));
        assert_eq!(
            redact_report_text("raw_text=\"secret words\"", &c),
            "[REDACTED_SENSITIVE_LINE]"
        );
    }

    #[test]
    fn percent_encoding_is_rfc3986() {
        assert_eq!(percent_encode("a b&c=d/é~"), "a%20b%26c%3Dd%2F%C3%A9~");
        assert_eq!(encoded_len("a b&é"), percent_encode("a b&é").len());
    }

    #[test]
    fn issue_url_stays_under_limit_and_keeps_newest_log_lines() {
        let lines: Vec<String> = (0..300)
            .map(|i| {
                format!("2026-12-21T10:00:00Z [INFO] [main] app: line number {i} with some text")
            })
            .collect();
        let summary = "Moustache Crash Report (Rust Panic)\nMessage: boom\n".repeat(200);
        let (body, truncated) = fit_issue_body(
            CRASH_REPORT_REPO,
            "[2.4.9] boom",
            "header\n",
            Some(&summary),
            &lines,
            MAX_ISSUE_URL_CHARS,
        );
        let url = issue_url(CRASH_REPORT_REPO, "[2.4.9] boom", &body);
        assert!(truncated);
        assert!(url.len() <= MAX_ISSUE_URL_CHARS, "url len {}", url.len());
        assert!(body.contains("line number 299 "));
        assert!(!body.contains("line number 0 "));
        assert!(body.contains("Shortened to fit"));
        assert_eq!(body.matches("```").count() % 2, 0);

        let (small, cut) = fit_issue_body(
            CRASH_REPORT_REPO,
            "t",
            "header\n",
            None,
            &lines[..3],
            MAX_ISSUE_URL_CHARS,
        );
        assert!(!cut);
        assert!(small.contains("line number 0 "));
    }

    #[test]
    fn crash_report_bundle_is_redacted_and_excludes_private_data() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let logs = root.join("logs");
        fs::create_dir_all(&logs).expect("logs");
        fs::create_dir_all(root.join("meetings/2026")).expect("meetings");
        fs::create_dir_all(root.join("recovery")).expect("recovery");
        fs::write(root.join("moustache.db"), b"SQLITE_SECRET").expect("db");
        fs::write(root.join("settings.json"), b"{\"llmApiKey\":\"sk-SECRET\"}").expect("s");
        fs::write(root.join("meetings/2026/m.wav"), b"WAV_SECRET").expect("wav");
        fs::write(root.join("recovery/a.pcm"), b"PCM_SECRET").expect("pcm");
        fs::write(logs.join("stray.pcm"), b"PCM_SECRET").expect("pcm2");
        fs::write(
            logs.join("moustache-2026-12-21.log"),
            "INFO started path=C:\\Users\\jdoe\\AppData\nINFO device=Mic (USB) ok=1\nINFO final_text=\"meeting words\"\n",
        )
        .expect("log");
        fs::write(
            logs.join("crash_20261221T100000Z.txt"),
            "Moustache Crash Report (Rust Panic)\nLocation: C:\\Users\\jdoe\\src\\a.rs:1:1\nMessage: boom on DESKTOP-7Q2X9\n",
        )
        .expect("crash");
        fs::write(logs.join("crash_20261221T100000Z.dmp"), b"MDMP-binary").expect("dmp");

        let bundle = build_crash_report(root, "2.4.9", &ctx(), true);
        let names = bundle.entry_names();
        assert!(names.contains(&"report.md"));
        assert!(names.contains(&"summary.json"));
        assert!(names.contains(&"logs/recent.log"));
        assert!(names.contains(&"crash/crash_20261221T100000Z.txt"));
        assert!(names.contains(&"crash/crash_20261221T100000Z.dmp"));
        assert!(bundle.preview.include_minidumps);
        assert!(
            bundle
                .preview
                .preview_text
                .contains(MINIDUMP_PRIVACY_SENTENCE)
        );
        assert!(!names.iter().any(|n| n.ends_with(".db")
            || n.ends_with(".pcm")
            || n.ends_with(".wav")
            || n.contains("meetings")
            || n.contains("settings")));

        let p = &bundle.preview;
        assert_eq!(p.repo, CRASH_REPORT_REPO);
        assert_eq!(p.title, "[2.4.9] boom on <computer>");
        assert!(p.issue_url.len() <= MAX_ISSUE_URL_CHARS);
        assert!(
            p.issue_url
                .starts_with("https://github.com/chillyhtpt/moustache-crashes/issues/new?title=")
        );
        // Minidumps go only into the zip, never into the link.
        assert!(!p.issue_body.contains("MDMP"));
        for text in [&p.issue_body, &p.preview_text, &p.issue_url] {
            for secret in [
                "jdoe",
                "DESKTOP-7Q2X9",
                "meeting words",
                "Mic (USB)",
                "SQLITE",
                "SECRET",
            ] {
                assert!(!text.contains(secret), "{secret} leaked");
            }
        }

        let out = root.join("out");
        let saved = write_crash_report_zip(&bundle, &out).expect("zip");
        assert_eq!(saved.file_count as usize, names.len());
        let mut archive =
            ZipArchive::new(File::open(&saved.zip_path).expect("open")).expect("archive");
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).expect("entry");
            let mut raw = Vec::new();
            entry.read_to_end(&mut raw).expect("read");
            let text = String::from_utf8_lossy(&raw);
            for secret in ["jdoe", "DESKTOP-7Q2X9", "meeting words", "Mic (USB)"] {
                assert!(!text.contains(secret), "{secret} leaked in zip");
            }
        }
    }

    fn zip_entry_names(archive: &mut ZipArchive<File>) -> Vec<String> {
        (0..archive.len())
            .filter_map(|i| archive.name_for_index(i)?.ok().map(|n| n.into_owned()))
            .collect()
    }

    #[test]
    fn minidumps_are_excluded_by_default_and_included_on_opt_in() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let logs = root.join("logs");
        fs::create_dir_all(&logs).expect("logs");
        fs::write(
            logs.join("crash_20261221T100000Z.txt"),
            "Moustache Crash Report (Rust Panic)\nMessage: boom\n",
        )
        .expect("crash");
        fs::write(logs.join("crash_20261221T100000Z.dmp"), b"MDMP-binary").expect("dmp");

        let off = build_crash_report(root, "2.4.9", &ctx(), false);
        assert!(!off.entry_names().iter().any(|n| n.ends_with(".dmp")));
        assert!(!off.preview.files.iter().any(|f| f.name.ends_with(".dmp")));
        assert!(!off.preview.preview_text.contains("MDMP"));
        assert!(!off.preview.preview_text.contains(MINIDUMP_PRIVACY_SENTENCE));
        assert!(!off.preview.include_minidumps);
        let out = root.join("out-off");
        let saved = write_crash_report_zip(&off, &out).expect("zip");
        let mut archive =
            ZipArchive::new(File::open(&saved.zip_path).expect("open")).expect("archive");
        let names_off = zip_entry_names(&mut archive);
        assert!(
            !names_off.iter().any(|n| n.ends_with(".dmp")),
            "{names_off:?}"
        );

        let on = build_crash_report(root, "2.4.9", &ctx(), true);
        assert!(
            on.entry_names()
                .contains(&"crash/crash_20261221T100000Z.dmp")
        );
        assert!(on.preview.files.iter().any(|f| f.name.ends_with(".dmp")));
        assert!(on.preview.preview_text.contains(MINIDUMP_PRIVACY_SENTENCE));
        let out = root.join("out-on");
        let saved = write_crash_report_zip(&on, &out).expect("zip");
        let mut archive =
            ZipArchive::new(File::open(&saved.zip_path).expect("open")).expect("archive");
        assert!(
            zip_entry_names(&mut archive)
                .iter()
                .any(|n| n.ends_with(".dmp"))
        );
    }

    #[test]
    fn refuses_to_open_other_links() {
        assert!(open_crash_issue_in_browser("https://example.com/").is_err());
        assert!(
            open_crash_issue_in_browser("https://github.com/chillyhtpt/moustache/issues/new?x")
                .is_err()
        );
    }
}
