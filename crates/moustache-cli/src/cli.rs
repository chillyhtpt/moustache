//! Command-line interface (clap). Results go to stdout (or `--out`); progress
//! and errors go to stderr only.

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use core_meetings::{ImportMode, SttModelChoice};

#[derive(Debug, Parser)]
#[command(
    name = "moustache-cli",
    version,
    about = "Moustache for the terminal and coding agents: inspect, transcribe and search recordings offline.",
    long_about = None
)]
pub struct Cli {
    /// Use this data folder instead of the Moustache app's folder.
    #[arg(long, global = true, env = "MOUSTACHE_DATA_DIR")]
    pub data_dir: Option<PathBuf>,
    /// No progress lines on stderr.
    #[arg(long, short, global = true)]
    pub quiet: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Audio quality of a file: level, peak, clipping, silence.
    Inspect {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Transcribe an audio or video file.
    Transcribe(TranscribeArgs),
    /// Saved meetings and imported recordings.
    Meetings {
        #[command(subcommand)]
        command: MeetingsCommand,
    },
    /// Dictation history.
    History {
        #[command(subcommand)]
        command: HistoryCommand,
    },
    /// Installed models, data folder, dictionary size and enrolled speakers.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Recent sanitized logs, latest crash/WER summary, and diagnostics path.
    Diagnostics {
        #[arg(long, default_value_t = 200)]
        tail: usize,
        #[arg(long)]
        json: bool,
        /// Write a redacted crash report zip (Downloads folder, else the logs folder) and
        /// print its path and a prefilled GitHub issue link. Nothing is uploaded.
        #[arg(long)]
        bundle: bool,
        /// With --bundle: also include Windows minidumps (.dmp). They can contain
        /// fragments of dictated or meeting text. Off by default.
        #[arg(long, requires = "bundle")]
        include_minidumps: bool,
    },
    /// Run a Model Context Protocol server on stdin/stdout.
    Mcp,
    /// Measure one STT + post-call set-up on a recorded meeting folder against a
    /// reference transcript (WER, term errors, language switches, timings). Offline.
    Bench(crate::bench::BenchArgs),
}

#[derive(Debug, Clone, clap::Args)]
pub struct TranscribeArgs {
    pub file: PathBuf,
    /// `meeting`: detect speakers and write notes. `memo`: one speaker, faster.
    #[arg(long, value_enum, default_value_t = ModeArg::Meeting)]
    pub mode: ModeArg,
    #[arg(long, value_enum, default_value_t = ModelArg::Auto)]
    pub model: ModelArg,
    /// `auto` or a language code (en, nl, pt, de, zh, ...).
    #[arg(long, default_value = "auto")]
    pub lang: String,
    /// Expected number of speakers in `meeting` mode (optional clustering hint).
    #[arg(long)]
    pub speakers: Option<i32>,
    #[arg(long, value_enum, default_value_t = OutputFormat::Md)]
    pub format: OutputFormat,
    /// Write the result to this file instead of stdout.
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Title of the saved meeting (default: file name).
    #[arg(long)]
    pub title: Option<String>,
    /// Save the result in Moustache (default).
    #[arg(long, overrides_with = "no_save")]
    pub save: bool,
    /// Do not save the result in Moustache.
    #[arg(long)]
    pub no_save: bool,
    /// Write AI meeting notes (default in meeting mode when AI Polish is set up).
    #[arg(long, overrides_with = "no_summarize")]
    pub summarize: bool,
    #[arg(long)]
    pub no_summarize: bool,
}

impl TranscribeArgs {
    pub fn should_save(&self) -> bool {
        !self.no_save
    }

    pub fn should_summarize(&self) -> bool {
        if self.no_summarize {
            false
        } else {
            self.summarize || self.mode == ModeArg::Meeting
        }
    }

    pub fn language(&self) -> Option<String> {
        let l = self.lang.trim().to_lowercase();
        (!l.is_empty() && l != "auto").then_some(l)
    }
}

#[derive(Debug, Subcommand)]
pub enum MeetingsCommand {
    List {
        #[arg(long, default_value_t = 20)]
        limit: u32,
        #[arg(long)]
        json: bool,
    },
    Show {
        id: i64,
        #[arg(long, value_enum, default_value_t = DocFormat::Md)]
        format: DocFormat,
    },
    Search {
        query: String,
        #[arg(long, default_value_t = 20)]
        limit: u32,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum HistoryCommand {
    Search {
        query: String,
        #[arg(long, default_value_t = 20)]
        limit: u32,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ModeArg {
    Meeting,
    Memo,
}

impl From<ModeArg> for ImportMode {
    fn from(m: ModeArg) -> Self {
        match m {
            ModeArg::Meeting => ImportMode::Meeting,
            ModeArg::Memo => ImportMode::Memo,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ModelArg {
    Auto,
    Parakeet,
    Whisper,
}

impl From<ModelArg> for SttModelChoice {
    fn from(m: ModelArg) -> Self {
        match m {
            ModelArg::Auto => SttModelChoice::Auto,
            ModelArg::Parakeet => SttModelChoice::Parakeet,
            ModelArg::Whisper => SttModelChoice::Whisper,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    Md,
    Json,
    Srt,
    Txt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DocFormat {
    Md,
    Json,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Cli {
        Cli::try_parse_from(std::iter::once("moustache-cli").chain(args.iter().copied()))
            .expect("parse")
    }

    #[test]
    fn transcribe_defaults_and_flags() {
        let Command::Transcribe(t) = parse(&["transcribe", "call.m4a"]).command else {
            unreachable!("transcribe expected")
        };
        assert_eq!(t.mode, ModeArg::Meeting);
        assert_eq!(t.model, ModelArg::Auto);
        assert_eq!(t.format, OutputFormat::Md);
        assert!(t.should_save());
        assert!(t.should_summarize());
        assert_eq!(t.language(), None);

        let Command::Transcribe(t) = parse(&[
            "transcribe",
            "memo.mp3",
            "--mode",
            "memo",
            "--model",
            "whisper",
            "--lang",
            "ZH",
            "--format",
            "srt",
            "--out",
            "x.srt",
            "--no-save",
        ])
        .command
        else {
            unreachable!("transcribe expected")
        };
        assert_eq!(t.mode, ModeArg::Memo);
        assert_eq!(SttModelChoice::from(t.model), SttModelChoice::Whisper);
        assert_eq!(t.language().as_deref(), Some("zh"));
        assert_eq!(t.format, OutputFormat::Srt);
        assert!(!t.should_save());
        assert!(
            !t.should_summarize(),
            "memo mode writes no notes by default"
        );
        assert_eq!(t.out.as_deref(), Some(std::path::Path::new("x.srt")));

        let Command::Transcribe(t) =
            parse(&["transcribe", "a.wav", "--no-summarize", "--summarize"]).command
        else {
            unreachable!("transcribe expected")
        };
        assert!(t.should_summarize(), "the last flag wins");
    }

    #[test]
    fn subcommands_parse() {
        assert!(matches!(
            parse(&["meetings", "list", "--limit", "5", "--json"]).command,
            Command::Meetings {
                command: MeetingsCommand::List {
                    limit: 5,
                    json: true
                }
            }
        ));
        assert!(matches!(
            parse(&["meetings", "show", "12", "--format", "json"]).command,
            Command::Meetings {
                command: MeetingsCommand::Show {
                    id: 12,
                    format: DocFormat::Json
                }
            }
        ));
        assert!(matches!(
            parse(&["history", "search", "invoice"]).command,
            Command::History { .. }
        ));
        assert!(matches!(
            parse(&["status", "--json"]).command,
            Command::Status { json: true }
        ));
        assert!(matches!(parse(&["mcp"]).command, Command::Mcp));
        assert!(matches!(
            parse(&["inspect", "a.wav", "--json"]).command,
            Command::Inspect { json: true, .. }
        ));
        assert!(
            Cli::try_parse_from(["moustache-cli", "transcribe", "a.wav", "--mode", "nope"])
                .is_err()
        );
        assert!(
            Cli::try_parse_from(["moustache-cli", "transcribe", "a.wav", "--format", "docx"])
                .is_err()
        );
    }
}
