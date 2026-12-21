//! Exit codes: 0 success, 1 error, 2 usage error (clap), 3 model or pack missing.

use std::io::Write;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;

use clap::Parser;
use core_meetings::{FileImportRequest, ImportError, ImportStage};
use moustache_cli::app::{Backend, default_data_dir};
use moustache_cli::cli::{
    Cli, Command, DocFormat, HistoryCommand, MeetingsCommand, OutputFormat, TranscribeArgs,
};
use moustache_cli::{format, mcp};

fn stage_label(stage: ImportStage) -> &'static str {
    match stage {
        ImportStage::Decoding => "Reading the recording",
        ImportStage::DetectingSpeakers => "Finding who spoke",
        ImportStage::Transcribing => "Transcribing",
        ImportStage::Summarizing => "Writing notes",
        ImportStage::Completed => "Done",
        ImportStage::Cancelled => "Cancelled",
        ImportStage::Failed => "Failed",
    }
}

/// Writes the payload to `--out` or stdout (and nothing else to stdout).
fn emit(out: Option<&std::path::Path>, text: &str) -> Result<(), String> {
    match out {
        Some(path) => {
            std::fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
        }
        None => {
            let mut stdout = std::io::stdout().lock();
            stdout
                .write_all(text.as_bytes())
                .and_then(|()| {
                    if text.ends_with('\n') {
                        Ok(())
                    } else {
                        stdout.write_all(b"\n")
                    }
                })
                .map_err(|e| e.to_string())
        }
    }
}

async fn transcribe(
    backend: &Backend,
    t: &TranscribeArgs,
    quiet: bool,
) -> Result<(), (u8, String)> {
    if !t.file.is_file() {
        return Err((1, format!("file not found: {}", t.file.display())));
    }
    let req = FileImportRequest {
        path: t.file.clone(),
        mode: t.mode.into(),
        model: t.model.into(),
        language: t.language(),
        title: t.title.clone(),
        save: t.should_save(),
        summarize: t.should_summarize(),
        num_speakers: t.speakers.filter(|n| *n > 0),
    };
    let cancel = AtomicBool::new(false);
    let mut last_line = String::new();
    let mut progress = |p: core_meetings::ImportProgress| {
        if quiet {
            return;
        }
        let eta = p
            .eta_seconds
            .filter(|e| *e > 1.0)
            .map(|e| format!(", about {}s left", e.round()))
            .unwrap_or_default();
        let line = format!("{}: {:.0}%{eta}", stage_label(p.stage), p.percent);
        if line != last_line {
            eprintln!("{line}");
            last_line = line;
        }
    };
    let result = backend
        .transcribe(&req, &cancel, &mut progress)
        .await
        .map_err(|e| match e {
            ImportError::MeetingPackMissing => (3, e.to_string()),
            other => {
                let text = other.to_string();
                let code = if [
                    "not downloaded",
                    "not installed",
                    "ModelMissing",
                    "is not bundled",
                ]
                .iter()
                .any(|k| text.contains(k))
                {
                    3
                } else {
                    1
                };
                (code, text)
            }
        })?;
    let text = match t.format {
        OutputFormat::Md => format::to_markdown(&result),
        OutputFormat::Json => format::to_json(&result),
        OutputFormat::Srt => format::to_srt(&result.lines),
        OutputFormat::Txt => format::to_txt(&result),
    };
    emit(t.out.as_deref(), &text).map_err(|e| (1, e))?;
    if !quiet {
        let tel = &result.telemetry;
        eprintln!(
            "Telemetry: decode={}ms diarize={}ms stt={}ms summarize={}ms | segments={} speakers={} engine={} threads={}",
            tel.decode_ms,
            tel.diarize_ms,
            tel.stt_ms,
            tel.summarize_ms,
            tel.segment_count,
            tel.speaker_count,
            tel.engine_used,
            tel.threads_used
        );
        if let Some(id) = result.meeting_id {
            eprintln!("Saved in Moustache as meeting {id}.");
        }
    }
    Ok(())
}

async fn run(cli: Cli) -> Result<(), (u8, String)> {
    let data_dir = cli.data_dir.clone().or_else(default_data_dir).ok_or((
        1,
        "cannot find the Moustache data folder; use --data-dir".to_owned(),
    ))?;
    let _ = core_platform::init_logging_and_crash_hooks(
        &data_dir,
        "moustache-cli",
        env!("CARGO_PKG_VERSION"),
    );
    let backend = Backend::open(data_dir).map_err(|e| (1, e))?;
    let quiet = cli.quiet;
    match &cli.command {
        Command::Inspect { file, json } => {
            let r = tokio::task::block_in_place(|| backend.inspect(file)).map_err(|e| (1, e))?;
            let text = if *json {
                format::to_json(&r)
            } else {
                format!(
                    "{}\nContainer {}, codec {}, {:.1} s, {} Hz, {} channel(s)\nLevel {:.1} dBFS, peak {:.1} dBFS, clipped {:.2}%, sound {:.0}%",
                    r.health_line(),
                    r.container,
                    r.codec,
                    r.duration_seconds,
                    r.sample_rate.map_or("?".into(), |v| v.to_string()),
                    r.channels.map_or("?".into(), |v| v.to_string()),
                    r.rms_dbfs,
                    r.peak_dbfs,
                    r.clipped_percent,
                    r.speech_percent
                )
            };
            emit(None, &text).map_err(|e| (1, e))
        }
        Command::Transcribe(t) => transcribe(&backend, t, quiet).await,
        Command::Meetings { command } => {
            let text = match command {
                MeetingsCommand::List { limit, json } => {
                    let items = backend.list_meetings(*limit).map_err(|e| (1, e))?;
                    if *json {
                        format::to_json(&items)
                    } else {
                        format::meetings_table(&items)
                    }
                }
                MeetingsCommand::Show { id, format: f } => {
                    let d = backend.meeting(*id).map_err(|e| (1, e))?;
                    match f {
                        DocFormat::Md => format::meeting_markdown(&d),
                        DocFormat::Json => format::to_json(&d),
                    }
                }
                MeetingsCommand::Search { query, limit, json } => {
                    let items = backend.search_meetings(query, *limit).map_err(|e| (1, e))?;
                    if *json {
                        format::to_json(&items)
                    } else {
                        format::meetings_table(&items)
                    }
                }
            };
            emit(None, &text).map_err(|e| (1, e))
        }
        Command::History {
            command: HistoryCommand::Search { query, limit, json },
        } => {
            let items = backend.search_history(query, *limit).map_err(|e| (1, e))?;
            let text = if *json {
                format::to_json(&items)
            } else {
                items
                    .iter()
                    .map(|h| format!("{:>6}  {}  {}", h.id, h.app_name, h.final_text))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            emit(None, &text).map_err(|e| (1, e))
        }
        Command::Status { json } => {
            let s = backend.status().await;
            let text = if *json {
                format::to_json(&s)
            } else {
                let models = s
                    .models
                    .iter()
                    .map(|m| format!("  [{}] {}", if m.installed { "x" } else { " " }, m.name))
                    .collect::<Vec<_>>()
                    .join("\n");
                format!(
                    "Moustache CLI {}\nData folder: {}\nModels:\n{models}\nDictionary terms: {}\nEnrolled speakers: {}\nMeetings: {}\nAI notes: {}",
                    s.version,
                    s.data_dir,
                    s.dictionary_terms,
                    if s.enrolled_speakers.is_empty() {
                        "none".into()
                    } else {
                        s.enrolled_speakers.join(", ")
                    },
                    s.meetings,
                    s.ai_notes
                )
            };
            emit(None, &text).map_err(|e| (1, e))
        }
        Command::Bench(args) => {
            let result =
                moustache_cli::bench::run_bench(std::sync::Arc::clone(&backend.models), args)
                    .await
                    .map_err(|e| (1, e))?;
            let text = format::to_json(&result);
            emit(args.out.as_deref(), &text).map_err(|e| (1, e))?;
            if !quiet && args.out.is_some() {
                eprintln!(
                    "{}: WER {:.3}, term errors {}, language switches {}, live STT {} ms, post-call {} ms",
                    result.setup,
                    result.wer_vs_reference,
                    result.term_errors,
                    result.language_switches.len(),
                    result.live_stt_ms,
                    result.postcall.total_ms
                );
            }
            Ok(())
        }
        Command::Diagnostics {
            bundle: true,
            include_minidumps,
            ..
        } => {
            let saved = backend.crash_report_bundle(*include_minidumps)?;
            let text = format!(
                "Crash report zip: {}\nPrefilled issue link (open it in your browser, then attach the zip):\n{}\n",
                saved.zip_path, saved.issue_url
            );
            emit(None, &text).map_err(|e| (1, e))
        }
        Command::Diagnostics { tail, json, .. } => {
            let report = backend.diagnostics(*tail);
            let text = if *json {
                format::to_json(&report)
            } else {
                let mut out = format!(
                    "Moustache CLI {}\nOS: {}\nLogs folder: {}\nCrash files: {}\n",
                    report.app_version,
                    report.os,
                    report.logs_dir,
                    if report.crash_files.is_empty() {
                        "none".into()
                    } else {
                        report.crash_files.join(", ")
                    }
                );
                if let Some(ref crash) = report.latest_crash_summary {
                    out.push_str("\n--- Latest crash summary ---\n");
                    out.push_str(crash);
                    out.push('\n');
                }
                if !report.recent_log_lines.is_empty() {
                    out.push_str("\n--- Recent logs ---\n");
                    out.push_str(&report.recent_log_lines.join("\n"));
                }
                out
            };
            emit(None, &text).map_err(|e| (1, e))
        }
        Command::Mcp => {
            let stdin = tokio::io::BufReader::new(tokio::io::stdin());
            mcp::serve(&backend, stdin, tokio::io::stdout())
                .await
                .map_err(|e| (1, e.to_string()))
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
    };
    match runtime.block_on(run(cli)) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, message)) => {
            eprintln!("error: {message}");
            ExitCode::from(code)
        }
    }
}
