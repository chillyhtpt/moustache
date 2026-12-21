//! `moustache-cli bench`: runs one STT + post-call set-up on a recorded meeting
//! folder (`mic.pcm`, `remote.pcm`: s16le, 16 kHz, mono) and measures it against
//! a reference transcript. Everything runs on this PC; nothing is uploaded.
//!
//! The live path is replayed exactly like the app: Silero VAD segmenter per
//! channel (mic 0.4, remote 0.3), one STT call per segment, mic = "You",
//! remote = "Remote". Then the post-call pass from `core_meetings::postcall`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use core_context::{ContextDatabase, DictionaryEntry, MeetingMode, format_transcript};
use core_meetings::postcall::{
    ChannelAudio, Corrector, LocalCorrector, PostCallInput, PostCallReport, Redecoder,
    WhisperRedecoder, improve_transcript,
};
use core_meetings::quality::{
    language_switches, main_language, parse_dictionary_import, term_counts, word_error_rate,
    words_from_tokens,
};
use core_meetings::segmenter::{FRAME, Segmenter, SpeechSegment, energy_is_speech};
use core_voice::{
    DiarizeOptions, FileModelManager, LocalLlmEngine, LocalLlmTier, LocalParakeetStt,
    LocalWhisperTurboStt, MeetingModels, ModelId, ParakeetDecodingPlan, SileroVadSession,
    SttRequest, VadDetector,
};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BenchStt {
    /// Parakeet TDT v3, greedy (the app default).
    Parakeet,
    /// Parakeet TDT v3, modified beam search with the dictionary as hotwords.
    ParakeetHotwords,
    /// Whisper Large v3 Turbo with the language forced, for every segment.
    Whisper,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BenchLlm {
    Off,
    Fast,
    Balanced,
    Deep,
}

#[derive(Debug, Clone, clap::Args)]
pub struct BenchArgs {
    /// Meeting folder with mic.pcm and remote.pcm.
    #[arg(long)]
    pub dir: PathBuf,
    /// Reference transcript (plain text; timestamps and "Name:" prefixes are ignored).
    #[arg(long)]
    pub reference: PathBuf,
    /// Dictionary file (one term per line, or CSV `term,misspelling`).
    #[arg(long)]
    pub dict: Option<PathBuf>,
    /// Terms to count (comma separated). Default: the dictionary terms.
    #[arg(long)]
    pub terms: Option<String>,
    /// Attendee names for the LLM pass (comma separated).
    #[arg(long, default_value = "")]
    pub attendees: String,
    #[arg(long, default_value = "nl")]
    pub lang: String,
    #[arg(long, value_enum, default_value_t = BenchStt::Parakeet)]
    pub stt: BenchStt,
    /// Re-decode suspect segments with Whisper (language forced) after the meeting.
    #[arg(long)]
    pub redecode: bool,
    /// Run the dictionary pass after the meeting.
    #[arg(long)]
    pub dictionary_pass: bool,
    #[arg(long, value_enum, default_value_t = BenchLlm::Off)]
    pub llm: BenchLlm,
    /// Also time speaker diarization of remote.pcm (the largest part of stop-to-transcript).
    #[arg(long)]
    pub diarize: bool,
    /// Title given to the LLM.
    #[arg(long, default_value = "Teams meeting")]
    pub title: String,
    /// Write the transcript (Markdown) here.
    #[arg(long)]
    pub transcript_out: Option<PathBuf>,
    /// Write the JSON result here (default: stdout).
    #[arg(long)]
    pub out: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub bytes_on_disk: u64,
}

#[derive(Debug, Serialize)]
pub struct BenchResult {
    pub setup: String,
    pub stt: BenchStt,
    pub redecode: bool,
    pub dictionary_pass: bool,
    pub llm: BenchLlm,
    pub models: Vec<ModelInfo>,
    pub audio_seconds: f64,
    pub mic_seconds: f64,
    pub remote_seconds: f64,
    pub segments: usize,
    /// STT of all segments, sequential (in the app this runs live during the meeting).
    pub live_stt_ms: u64,
    /// Words with timings / with log-probabilities (Parakeet only).
    pub words_with_timing: usize,
    pub words_with_logprob: usize,
    pub diarize_ms: Option<u64>,
    pub postcall: PostCallReport,
    /// diarize_ms + postcall total: the stop-to-transcript part this set-up adds.
    pub stop_to_transcript_ms: Option<u64>,
    pub wer_vs_reference: f64,
    /// (term, reference count, transcript count)
    pub terms: Vec<(String, usize, usize)>,
    pub term_errors: usize,
    pub language_switches: Vec<String>,
    pub corrections: Vec<(i64, String, String, String)>,
}

fn read_pcm(path: &Path) -> Result<Vec<f32>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0)
        .collect())
}

fn segment_channel(samples: &[f32], vad: Option<&Path>, threshold: f32) -> Vec<SpeechSegment> {
    let mut vad = vad.and_then(|p| SileroVadSession::load(p, threshold).ok());
    let mut seg = Segmenter::new();
    let mut out = Vec::new();
    for frame in samples.as_chunks::<FRAME>().0 {
        let speech = match vad.as_mut() {
            Some(v) => {
                let s = v
                    .process_512_samples(frame)
                    .map(|d| d.is_speech)
                    .unwrap_or_else(|_| energy_is_speech(frame));
                v.discard_pending_segments();
                s
            }
            None => energy_is_speech(frame),
        };
        if let Some(s) = seg.push(frame, speech) {
            out.push(s);
        }
    }
    out.extend(seg.flush());
    out
}

/// Reference text without timestamps and leading "Name:" labels.
fn clean_reference(text: &str) -> String {
    text.lines()
        .map(|l| {
            let mut l = l.trim();
            while l.starts_with('[') {
                l = l.find(']').map_or(l, |i| l[i + 1..].trim_start());
                if !l.starts_with('[') {
                    break;
                }
            }
            if let Some(i) = l.find(':') {
                let head = &l[..i];
                if head.split_whitespace().count() <= 3 && !head.chars().any(|c| c.is_ascii_digit())
                {
                    return l[i + 1..].trim().to_owned();
                }
            }
            l.to_owned()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn dir_size(path: &Path) -> u64 {
    std::fs::read_dir(path)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter_map(|e| e.metadata().ok())
                .filter(std::fs::Metadata::is_file)
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

const STT_EDGE_PADDING: usize = 4_000;

pub async fn run_bench(
    models: Arc<FileModelManager>,
    args: &BenchArgs,
) -> Result<BenchResult, String> {
    let mic = read_pcm(&args.dir.join("mic.pcm"))?;
    let remote = read_pcm(&args.dir.join("remote.pcm"))?;
    let reference = clean_reference(
        &std::fs::read_to_string(&args.reference).map_err(|e| format!("reference: {e}"))?,
    );
    let dict_rows = match &args.dict {
        Some(p) => parse_dictionary_import(
            &std::fs::read_to_string(p).map_err(|e| format!("dictionary: {e}"))?,
        ),
        None => Vec::new(),
    };
    let dictionary: Vec<DictionaryEntry> = dict_rows
        .iter()
        .enumerate()
        .map(|(i, (term, miss))| DictionaryEntry {
            id: i as i64 + 1,
            term: term.clone(),
            misspelling: miss.clone(),
            phonetic_key: String::new(),
            pinned: true,
            uses: 0,
        })
        .collect();
    let terms: Vec<String> = match &args.terms {
        Some(t) => t
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
        None => dictionary.iter().map(|d| d.term.clone()).collect(),
    };
    let attendees: Vec<String> = args
        .attendees
        .split(',')
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let lang = args.lang.trim().to_lowercase();
    let lang_opt = (lang != "auto" && !lang.is_empty()).then_some(lang.clone());

    let vad = models.installed_primary_file(ModelId::SileroVadV6);
    let plan = if args.stt == BenchStt::ParakeetHotwords {
        ParakeetDecodingPlan::beam_with_hotwords()
    } else {
        ParakeetDecodingPlan::default_cpu()
    };
    let parakeet = LocalParakeetStt::with_plan(Arc::clone(&models), plan);
    let whisper = LocalWhisperTurboStt::new(Arc::clone(&models));
    if (args.stt == BenchStt::Whisper || args.redecode) && !whisper.is_installed() {
        return Err(
            "Whisper Large v3 Turbo is not installed (Settings > Voice & AI Models)".into(),
        );
    }

    let db = ContextDatabase::open_in_memory().map_err(|e| e.to_string())?;
    let meeting = db
        .create_meeting(&args.title, MeetingMode::OnlineCall, Some("bench"))
        .map_err(|e| e.to_string())?;
    let you = db
        .add_meeting_speaker(meeting, "You", true, None, None)
        .map_err(|e| e.to_string())?;
    let other = db
        .add_meeting_speaker(meeting, "Remote", false, None, None)
        .map_err(|e| e.to_string())?;

    let req = SttRequest {
        language_hint: lang_opt.clone(),
        hotwords: if args.stt == BenchStt::ParakeetHotwords {
            dictionary.iter().map(|d| d.term.clone()).collect()
        } else {
            Vec::new()
        },
    };
    let mut segments = 0;
    let (mut with_timing, mut with_lp) = (0, 0);
    let stt_started = Instant::now();
    for (channel, samples, threshold, speaker) in
        [("mic", &mic, 0.4, you), ("remote", &remote, 0.3, other)]
    {
        for seg in segment_channel(samples, vad.as_deref(), threshold) {
            let mut audio = vec![0.0; STT_EDGE_PADDING];
            audio.extend_from_slice(&seg.samples);
            audio.extend(std::iter::repeat_n(0.0, STT_EDGE_PADDING));
            let (text, detail) = match args.stt {
                BenchStt::Whisper => whisper
                    .transcribe_16khz_with_diagnostics(&audio, &req)
                    .await
                    .map(|(r, _)| (r.text, None)),
                _ => parakeet
                    .transcribe_segment(&audio, &req)
                    .await
                    .map(|(r, d)| (r.text, d)),
            }
            .map_err(|e| format!("STT: {e}"))?;
            let text = core_context::clean_fillers(&text);
            if text.trim().is_empty() {
                continue;
            }
            let words = detail
                .map(|d| {
                    words_from_tokens(
                        &d.tokens,
                        &d.timestamps,
                        d.log_probs.as_deref(),
                        seg.start_ms - (STT_EDGE_PADDING / 16) as i64,
                        seg.end_ms,
                    )
                })
                .unwrap_or_default();
            with_timing += words.len();
            with_lp += words.iter().filter(|w| w.logprob.is_some()).count();
            let words_json = (!words.is_empty())
                .then(|| serde_json::to_string(&words).ok())
                .flatten();
            db.insert_meeting_segment_detailed(
                meeting,
                Some(speaker),
                seg.start_ms,
                seg.end_ms,
                &text,
                Some(channel),
                words_json.as_deref(),
            )
            .map_err(|e| e.to_string())?;
            segments += 1;
        }
    }
    let live_stt_ms = stt_started.elapsed().as_millis() as u64;
    parakeet.unload().await;

    let diarize_ms = if args.diarize {
        let mm = MeetingModels::new(Arc::clone(&models));
        if mm.is_installed() {
            let t = Instant::now();
            let _ = mm
                .diarize_consolidated(remote.clone(), DiarizeOptions::default())
                .await
                .map_err(|e| format!("diarize: {e}"))?;
            mm.unload().await;
            Some(t.elapsed().as_millis() as u64)
        } else {
            None
        }
    } else {
        None
    };

    let engine = Arc::new(LocalLlmEngine::new(Arc::clone(&models)));
    let tier = match args.llm {
        BenchLlm::Off => None,
        BenchLlm::Fast => Some(LocalLlmTier::Fast),
        BenchLlm::Balanced => Some(LocalLlmTier::Balanced),
        BenchLlm::Deep => Some(LocalLlmTier::Deep),
    };
    let corrector = match tier {
        Some(t) if engine.is_available(t) => Some(LocalCorrector {
            engine: Arc::clone(&engine),
            tier: t,
        }),
        Some(t) => return Err(format!("local AI tier {t:?} is not installed")),
        None => None,
    };
    let redecoder = args.redecode.then_some(WhisperRedecoder(&whisper));
    let audio = ChannelAudio {
        mic: mic.clone(),
        remote: remote.clone(),
    };
    let input = PostCallInput {
        meeting_id: meeting,
        language: lang_opt.as_deref(),
        dictionary: &dictionary,
        attendees: &attendees,
        dictionary_pass: args.dictionary_pass,
        llm_chunk_chars: 1_500,
    };
    let postcall = improve_transcript(
        &db,
        &input,
        Some(&audio),
        redecoder.as_ref().map(|r| r as &dyn Redecoder),
        corrector.as_ref().map(|c| c as &dyn Corrector),
    )
    .await;
    engine.shutdown().await;
    whisper.unload().await;

    let detail = db
        .meeting_detail(meeting)
        .map_err(|e| e.to_string())?
        .ok_or("meeting vanished")?;
    let transcript = format_transcript(&detail);
    if let Some(p) = &args.transcript_out {
        std::fs::write(p, &transcript).map_err(|e| e.to_string())?;
    }
    let hyp: String = detail
        .segments
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let texts: Vec<String> = detail.segments.iter().map(|s| s.text.clone()).collect();
    let main = main_language(lang_opt.as_deref(), texts.iter().map(String::as_str));
    let counted = term_counts(&reference, &hyp, &terms);
    let term_errors = counted.iter().map(|(_, r, h)| r.saturating_sub(*h)).sum();

    let mut model_list = vec![match args.stt {
        BenchStt::Whisper => ModelId::WhisperLargeV3TurboInt8,
        _ => ModelId::ParakeetTdtV3Int8,
    }];
    if args.redecode {
        model_list.push(ModelId::WhisperLargeV3TurboInt8);
    }
    if let Some(t) = tier {
        model_list.push(t.model_id());
    }
    let models_info = model_list
        .iter()
        .map(|m| ModelInfo {
            id: format!("{m:?}"),
            bytes_on_disk: dir_size(&models.model_dir(*m)),
        })
        .collect();
    let stop_to_transcript_ms = diarize_ms.map(|d| d + postcall.total_ms);
    Ok(BenchResult {
        setup: format!(
            "{:?}{}{}{}",
            args.stt,
            if args.redecode {
                "+whisper-redecode"
            } else {
                ""
            },
            if args.dictionary_pass {
                "+dictionary"
            } else {
                ""
            },
            match args.llm {
                BenchLlm::Off => String::new(),
                l => format!("+llm-{l:?}").to_lowercase(),
            }
        ),
        stt: args.stt,
        redecode: args.redecode,
        dictionary_pass: args.dictionary_pass,
        llm: args.llm,
        models: models_info,
        audio_seconds: mic.len().max(remote.len()) as f64 / 16_000.0,
        mic_seconds: mic.len() as f64 / 16_000.0,
        remote_seconds: remote.len() as f64 / 16_000.0,
        segments,
        live_stt_ms,
        words_with_timing: with_timing,
        words_with_logprob: with_lp,
        diarize_ms,
        postcall,
        stop_to_transcript_ms,
        wer_vs_reference: word_error_rate(&reference, &hyp),
        terms: counted,
        term_errors,
        language_switches: language_switches(&texts, &main),
        corrections: detail
            .corrections
            .iter()
            .map(|c| {
                (
                    c.segment_id,
                    c.source.clone(),
                    c.old_text.clone(),
                    c.new_text.clone(),
                )
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_cleanup_drops_labels_and_times() {
        let r = clean_reference(
            "[00:00:01] Jari: Hoi Emiel\nEmiel van Dam: ja, de lane\nGewoon tekst: met dubbelepunt 12:00",
        );
        assert_eq!(r, "Hoi Emiel ja, de lane met dubbelepunt 12:00");
    }
}
