//! `FileTranscriptionJob`: transcribe an audio or video file.
//!
//! Stages: Decoding -> DetectingSpeakers (meeting mode only) -> Transcribing ->
//! Summarizing (optional) -> Completed. The job checks a cancel flag between
//! chunks; a cancelled or failed job removes its scratch audio and saves nothing.
//!
//! Two modes:
//! - `Meeting`: Pyannote Segmentation 3.0 + CAM++ diarization, voices matched
//!   against enrolled `speaker_profiles`, one transcript line per speaker turn.
//! - `Memo`: one speaker, Silero VAD (or an energy check) splits the audio.
//!
//! Engines are traits so the app, the CLI and tests can plug in their own.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use async_trait::async_trait;
use core_audio::{ScratchPcm, decode_to_16k_mono, for_each_chunk};
use core_context::{
    ContextDatabase, DictionaryEntry, ImportedMeeting, MeetingMode, PhoneticMatcher,
    apply_dictionary_and_phonetic_passes, clean_fillers, rank_hotwords,
};
use core_voice::{
    DiarizationTurn, DiarizeOptions, DictationChunker, FrameVad, LlmProvider, LocalParakeetStt,
    LocalWhisperTurboStt, MeetingModels, SpeakerMatcher, SttRequest,
    compress_long_dead_silence_for_whisper, deduplicate_and_smooth_seam, normalize_dictation_gain,
    postprocess_diarization_turns, recommended_cpu_threads, supports_parakeet_language,
};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::notes::generate_notes_with_metadata;
use crate::segmenter::{FRAME, energy_is_speech};

/// Diarization holds the whole recording in RAM (4 bytes per sample).
pub const MAX_DIARIZE_SECONDS: f64 = 3.0 * 3600.0;
/// Longest audio piece sent to speech recognition at once (~25 s).
const MAX_STT_SECONDS: f32 = 25.0;
/// Same-speaker turns closer than this are joined into one line so 1–2 s pauses stay intact.
const JOIN_GAP_SECONDS: f32 = 2.5;
/// Voiceprint sample length per speaker.
const VOICEPRINT_SECONDS: usize = 30;
/// Minimum clean segment duration before enrolling a voiceprint.
const MIN_VOICEPRINT_TURN_SECONDS: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    /// Several speakers: diarization, speaker names, meeting notes.
    #[default]
    Meeting,
    /// One speaker (voice memo, lecture): faster, no diarization.
    Memo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum SttModelChoice {
    /// Parakeet TDT v3 for its 25 European languages (and auto-detect);
    /// Whisper Large v3 Turbo for other languages.
    #[default]
    Auto,
    Parakeet,
    Whisper,
}

impl SttModelChoice {
    /// The model that `Auto` picks for `language` (`None` = auto-detect).
    pub fn resolve(self, language: Option<&str>) -> SttModelChoice {
        match self {
            Self::Auto if supports_parakeet_language(language) => Self::Parakeet,
            Self::Auto => Self::Whisper,
            other => other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ImportStage {
    Decoding,
    DetectingSpeakers,
    Transcribing,
    Summarizing,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ImportProgress {
    pub job_id: String,
    pub file_name: String,
    pub stage: ImportStage,
    /// Whole-job progress, 0-100.
    pub percent: f32,
    pub eta_seconds: Option<f64>,
    /// Set on `Completed` when the result was saved.
    #[specta(type = Option<f64>)]
    pub meeting_id: Option<i64>,
    /// Error text on `Failed`.
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileImportRequest {
    pub path: PathBuf,
    pub mode: ImportMode,
    pub model: SttModelChoice,
    /// `None` = auto-detect.
    pub language: Option<String>,
    /// `None` = the file name without extension.
    pub title: Option<String>,
    pub save: bool,
    pub summarize: bool,
    /// Optional known speaker count (`> 0`) for clustering.
    pub num_speakers: Option<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ImportTelemetry {
    #[specta(type = f64)]
    pub decode_ms: i64,
    #[specta(type = f64)]
    pub diarize_ms: i64,
    #[specta(type = f64)]
    pub stt_ms: i64,
    #[specta(type = f64)]
    pub summarize_ms: i64,
    pub segment_count: u32,
    pub speaker_count: u32,
    pub engine_used: String,
    pub threads_used: i32,
    pub notes_loop_detected: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptLine {
    #[specta(type = f64)]
    pub start_ms: i64,
    #[specta(type = f64)]
    pub end_ms: i64,
    pub speaker: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    #[specta(type = Option<f64>)]
    pub meeting_id: Option<i64>,
    pub title: String,
    pub source_file: String,
    pub duration_seconds: f64,
    pub mode: ImportMode,
    /// "parakeet" or "whisper".
    pub model: String,
    pub speakers: Vec<String>,
    pub lines: Vec<TranscriptLine>,
    pub notes: Option<String>,
    pub telemetry: ImportTelemetry,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("cancelled")]
    Cancelled,
    #[error(
        "Recorded meetings need the Meeting Notes Pack to tell voices apart. Download it, or import as a single-speaker recording."
    )]
    MeetingPackMissing,
    #[error("{0}")]
    Failed(String),
}

/// Speech recognition for one piece of 16 kHz mono audio.
#[async_trait]
pub trait Transcriber: Send + Sync {
    async fn transcribe(
        &self,
        samples_16k: &[f32],
        model: SttModelChoice,
        request: &SttRequest,
    ) -> Result<String, String>;
}

/// Diarization and voiceprints.
#[async_trait]
pub trait SpeakerEngine: Send + Sync {
    fn installed(&self) -> bool;
    async fn diarize(&self, samples_16k: Vec<f32>) -> Result<Vec<DiarizationTurn>, String>;
    async fn diarize_with_count(
        &self,
        samples_16k: Vec<f32>,
        _num_speakers: Option<i32>,
    ) -> Result<Vec<DiarizationTurn>, String> {
        self.diarize(samples_16k).await
    }
    async fn voiceprint(&self, samples_16k: Vec<f32>) -> Result<Option<Vec<f32>>, String>;
}

/// Parakeet + Whisper Turbo from `core-voice`.
pub struct LocalTranscriber<'a> {
    pub parakeet: &'a LocalParakeetStt,
    pub whisper: &'a LocalWhisperTurboStt,
}

#[async_trait]
impl Transcriber for LocalTranscriber<'_> {
    async fn transcribe(
        &self,
        samples_16k: &[f32],
        model: SttModelChoice,
        request: &SttRequest,
    ) -> Result<String, String> {
        let res = match model {
            SttModelChoice::Whisper => {
                self.whisper
                    .transcribe_16khz_with_diagnostics(samples_16k, request)
                    .await
            }
            _ => {
                self.parakeet
                    .transcribe_16khz_with_diagnostics(samples_16k, request)
                    .await
            }
        };
        res.map(|(t, _)| t.text).map_err(|e| e.to_string())
    }
}

#[async_trait]
impl SpeakerEngine for Arc<MeetingModels> {
    fn installed(&self) -> bool {
        self.is_installed()
    }

    async fn diarize(&self, samples_16k: Vec<f32>) -> Result<Vec<DiarizationTurn>, String> {
        MeetingModels::diarize(self, samples_16k, DiarizeOptions::default())
            .await
            .map_err(|e| e.to_string())
    }

    async fn diarize_with_count(
        &self,
        samples_16k: Vec<f32>,
        num_speakers: Option<i32>,
    ) -> Result<Vec<DiarizationTurn>, String> {
        let opts = DiarizeOptions {
            num_speakers: num_speakers.filter(|n| *n > 0),
            ..Default::default()
        };
        MeetingModels::diarize(self, samples_16k, opts)
            .await
            .map_err(|e| e.to_string())
    }

    async fn voiceprint(&self, samples_16k: Vec<f32>) -> Result<Option<Vec<f32>>, String> {
        self.embed(samples_16k).await.map_err(|e| e.to_string())
    }
}

/// Everything a job needs besides the request.
pub struct ImportContext<'a> {
    pub db: &'a ContextDatabase,
    pub transcriber: &'a dyn Transcriber,
    pub speakers: &'a dyn SpeakerEngine,
    /// `None` skips the summary.
    pub notes: Option<&'a dyn LlmProvider>,
    /// Silero VAD model for memo mode; `None` uses an energy check.
    pub vad_model: Option<PathBuf>,
    /// Scratch folder for the decoded audio (deleted after the job).
    pub scratch_dir: PathBuf,
}

/// Stage weights of the whole-job percentage.
fn stage_span(stage: ImportStage, mode: ImportMode, summarize: bool) -> (f32, f32) {
    let summary = if summarize { 8.0 } else { 0.0 };
    match (stage, mode) {
        (ImportStage::Decoding, _) => (0.0, 15.0),
        (ImportStage::DetectingSpeakers, ImportMode::Meeting) => (15.0, 40.0),
        (ImportStage::Transcribing, ImportMode::Meeting) => (40.0, 100.0 - summary),
        (ImportStage::Transcribing, ImportMode::Memo) => (15.0, 100.0 - summary),
        (ImportStage::Summarizing, _) => (100.0 - summary, 100.0),
        _ => (100.0, 100.0),
    }
}

struct Reporter<'a> {
    job_id: String,
    file_name: String,
    mode: ImportMode,
    summarize: bool,
    started: Instant,
    on_progress: &'a mut (dyn FnMut(ImportProgress) + Send),
}

impl Reporter<'_> {
    fn report(&mut self, stage: ImportStage, fraction: f32) {
        let (a, b) = stage_span(stage, self.mode, self.summarize);
        let percent = (a + (b - a) * fraction.clamp(0.0, 1.0)).clamp(0.0, 100.0);
        let elapsed = self.started.elapsed().as_secs_f64();
        let eta = (percent > 2.0 && percent < 100.0)
            .then(|| elapsed * f64::from(100.0 - percent) / f64::from(percent));
        (self.on_progress)(ImportProgress {
            job_id: self.job_id.clone(),
            file_name: self.file_name.clone(),
            stage,
            percent,
            eta_seconds: eta,
            meeting_id: None,
            message: None,
        });
    }

    fn finish(&mut self, stage: ImportStage, meeting_id: Option<i64>, message: Option<String>) {
        (self.on_progress)(ImportProgress {
            job_id: self.job_id.clone(),
            file_name: self.file_name.clone(),
            stage,
            percent: if stage == ImportStage::Completed {
                100.0
            } else {
                0.0
            },
            eta_seconds: None,
            meeting_id,
            message,
        });
    }
}

/// A piece of audio to transcribe, with its speaker cluster (or 0 in memo mode).
#[derive(Debug, Clone, PartialEq)]
struct Piece {
    start_s: f32,
    end_s: f32,
    cluster: i32,
}

/// Joins close same-speaker turns and splits long ones.
fn plan_pieces(turns: &[DiarizationTurn]) -> Vec<Piece> {
    let mut sorted = turns.to_vec();
    sorted.sort_by(|a, b| a.start_s.total_cmp(&b.start_s));
    let mut joined: Vec<Piece> = Vec::new();
    for t in sorted.iter().filter(|t| t.end_s > t.start_s) {
        match joined.last_mut() {
            Some(last)
                if last.cluster == t.speaker
                    && t.start_s - last.end_s <= JOIN_GAP_SECONDS
                    && t.end_s - last.start_s <= MAX_STT_SECONDS =>
            {
                last.end_s = last.end_s.max(t.end_s);
            }
            _ => joined.push(Piece {
                start_s: t.start_s,
                end_s: t.end_s,
                cluster: t.speaker,
            }),
        }
    }
    let mut out = Vec::with_capacity(joined.len());
    for p in joined {
        let mut s = p.start_s;
        while p.end_s - s > MAX_STT_SECONDS {
            out.push(Piece {
                start_s: s,
                end_s: s + MAX_STT_SECONDS,
                cluster: p.cluster,
            });
            s += MAX_STT_SECONDS;
        }
        if p.end_s - s > 0.05 {
            out.push(Piece {
                start_s: s,
                end_s: p.end_s,
                cluster: p.cluster,
            });
        }
    }
    out
}

fn slice_seconds(samples: &[f32], start_s: f32, end_s: f32) -> &[f32] {
    let a = ((start_s.max(0.0) * 16_000.0) as usize).min(samples.len());
    let b = ((end_s.max(0.0) * 16_000.0) as usize).min(samples.len());
    &samples[a..b.max(a)]
}

/// Returns true when 16 kHz audio contains non-silent signal above ~-54 dBFS.
pub fn is_non_silent_track(samples_16k: &[f32]) -> bool {
    if samples_16k.is_empty() {
        return false;
    }
    let mut peak = 0.0f32;
    let mut sum_sq = 0.0f64;
    for &s in samples_16k {
        let a = s.abs();
        if a > peak {
            peak = a;
        }
        let d = f64::from(s);
        sum_sq += d * d;
    }
    let rms = (sum_sq / samples_16k.len() as f64).sqrt() as f32;
    peak > 0.002 || rms > 0.0005
}

/// Fallback lossless windowing when diarization returns 0 turns on a non-silent track.
/// Covers 100% of the recording timeline in pause-aligned windows; never drops quiet speech.
/// All returned turns use `speaker: 0` (rendered as `Speaker 1`).
pub fn vad_fallback_turns(samples_16k: &[f32], vad_model: Option<&Path>) -> Vec<DiarizationTurn> {
    if !is_non_silent_track(samples_16k) {
        return Vec::new();
    }
    let mut vad = FrameVad::new(vad_model);
    let mut chunker = DictationChunker::new();
    let mut turns = Vec::new();
    for frame in samples_16k.chunks(FRAME) {
        let speech = if frame.len() == FRAME {
            vad.is_speech(frame)
        } else {
            energy_is_speech(frame)
        };
        if let Some((_win, start_sample, next_advance_sample)) =
            chunker.push_frame_timed_window(frame, speech)
        {
            turns.push(DiarizationTurn {
                start_s: start_sample as f32 / 16_000.0,
                end_s: next_advance_sample as f32 / 16_000.0,
                speaker: 0,
            });
        }
    }
    if let Some((_win, start_sample, end_sample)) = chunker.flush_timed_window() {
        turns.push(DiarizationTurn {
            start_s: start_sample as f32 / 16_000.0,
            end_s: end_sample as f32 / 16_000.0,
            speaker: 0,
        });
    }
    turns
}

fn clean_text(text: &str, dict: &[DictionaryEntry], matcher: &PhoneticMatcher) -> String {
    clean_fillers(&apply_dictionary_and_phonetic_passes(text, dict, matcher))
}

/// Default title: the file name without extension.
pub fn default_title(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Imported recording")
        .to_owned()
}

/// Runs one file transcription job. `on_progress` gets every stage change.
pub async fn run_file_import(
    job_id: &str,
    req: &FileImportRequest,
    ctx: &ImportContext<'_>,
    cancel: &AtomicBool,
    on_progress: &mut (dyn FnMut(ImportProgress) + Send),
) -> Result<ImportResult, ImportError> {
    let file_name = req
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("recording")
        .to_owned();
    let mut rep = Reporter {
        job_id: job_id.to_owned(),
        file_name: file_name.clone(),
        mode: req.mode,
        summarize: req.summarize && ctx.notes.is_some(),
        started: Instant::now(),
        on_progress,
    };
    let result = run_inner(req, ctx, cancel, &mut rep, &file_name).await;
    match &result {
        Ok(r) => rep.finish(ImportStage::Completed, r.meeting_id, None),
        Err(ImportError::Cancelled) => rep.finish(ImportStage::Cancelled, None, None),
        Err(e) => rep.finish(ImportStage::Failed, None, Some(e.to_string())),
    }
    result
}

fn check(cancel: &AtomicBool) -> Result<(), ImportError> {
    if cancel.load(Ordering::Relaxed) {
        Err(ImportError::Cancelled)
    } else {
        Ok(())
    }
}

async fn run_inner(
    req: &FileImportRequest,
    ctx: &ImportContext<'_>,
    cancel: &AtomicBool,
    rep: &mut Reporter<'_>,
    file_name: &str,
) -> Result<ImportResult, ImportError> {
    if req.mode == ImportMode::Meeting && !ctx.speakers.installed() {
        return Err(ImportError::MeetingPackMissing);
    }
    let language = req
        .language
        .as_deref()
        .filter(|l| !l.is_empty() && *l != "auto")
        .map(str::to_owned);
    let model = req.model.resolve(language.as_deref());
    let dict = ctx.db.list_dictionary().unwrap_or_default();
    let stt_req = SttRequest {
        language_hint: language.clone(),
        hotwords: rank_hotwords(&dict, &[]),
    };
    let matcher = PhoneticMatcher::new();

    // 1. Decode to a scratch file (removed when `pcm` drops, on every path).
    let decode_started = Instant::now();
    rep.report(ImportStage::Decoding, 0.0);
    let pcm: ScratchPcm = {
        let path = req.path.clone();
        let dir = ctx.scratch_dir.clone();
        // Decoding is CPU-bound: run it on a blocking thread.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<f32>();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel_flag);
        let task = tokio::task::spawn_blocking(move || {
            decode_to_16k_mono(&path, &dir, &worker_cancel, &mut |p| {
                let _ = tx.send(p);
            })
        });
        tokio::pin!(task);
        loop {
            tokio::select! {
                res = &mut task => {
                    break res.map_err(|e| ImportError::Failed(e.to_string()))?
                        .map_err(|e| match e {
                            core_audio::AudioError::Cancelled => ImportError::Cancelled,
                            other => ImportError::Failed(other.to_string()),
                        })?;
                }
                Some(p) = rx.recv() => {
                    if cancel.load(Ordering::Relaxed) {
                        cancel_flag.store(true, Ordering::Relaxed);
                    }
                    rep.report(ImportStage::Decoding, p);
                }
                () = tokio::time::sleep(std::time::Duration::from_millis(200)) => {
                    if cancel.load(Ordering::Relaxed) {
                        cancel_flag.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
    };
    check(cancel)?;
    let decode_ms = decode_started.elapsed().as_millis() as i64;
    let duration = pcm.duration_seconds();

    let mut speakers: Vec<(String, Option<i64>, Option<Vec<f32>>)> = Vec::new();
    let mut speaker_confidences: Vec<String> = Vec::new();
    let mut segments: Vec<(usize, i64, i64, String)> = Vec::new();
    let mut diarize_ms: i64 = 0;

    let stt_ms: i64 = match req.mode {
        ImportMode::Meeting => {
            if duration > MAX_DIARIZE_SECONDS {
                return Err(ImportError::Failed(
                    "Recordings over 3 hours can only be imported as a single-speaker recording."
                        .into(),
                ));
            }
            let diarize_started = Instant::now();
            rep.report(ImportStage::DetectingSpeakers, 0.05);
            let samples = pcm
                .read_all()
                .map_err(|e| ImportError::Failed(e.to_string()))?;
            let raw_turns = ctx
                .speakers
                .diarize_with_count(samples.clone(), req.num_speakers)
                .await
                .map_err(ImportError::Failed)?;
            let mut turns = postprocess_diarization_turns(&raw_turns);
            if turns.is_empty() && is_non_silent_track(&samples) {
                tracing::warn!(
                    "diarizer returned 0 turns for non-silent track; falling back to VAD segmentation labeled Speaker 1"
                );
                turns = vad_fallback_turns(&samples, ctx.vad_model.as_deref());
            }
            check(cancel)?;
            rep.report(ImportStage::DetectingSpeakers, 0.7);

            // Voiceprints per cluster, matched against enrolled voices using >= 0.65 similarity & >= 0.08 margin.
            let enrolled: Vec<(i64, String, bool, Vec<f32>)> =
                ctx.db.speaker_voiceprint_samples().unwrap_or_default();
            let prints: Vec<(i64, Vec<f32>)> = enrolled
                .iter()
                .map(|(id, _, _, e)| (*id, e.clone()))
                .collect();
            let mut clusters: Vec<i32> = turns.iter().map(|t| t.speaker).collect();
            clusters.sort_unstable();
            clusters.dedup();
            // Clusters ordered by first appearance get "Speaker 1", "Speaker 2", ...
            clusters.sort_by(|a, b| {
                let first = |c: &i32| {
                    turns
                        .iter()
                        .filter(|t| t.speaker == *c)
                        .map(|t| t.start_s)
                        .fold(f32::MAX, f32::min)
                };
                first(a).total_cmp(&first(b))
            });
            let mut index_of = std::collections::HashMap::new();
            let mut used_profiles = std::collections::HashSet::new();
            let mut number = 1;
            for c in &clusters {
                check(cancel)?;
                let has_clean_long_turn = turns.iter().any(|t| {
                    t.speaker == *c && (t.end_s - t.start_s) >= MIN_VOICEPRINT_TURN_SECONDS
                });
                let mut audio = Vec::new();
                for t in turns.iter().filter(|t| t.speaker == *c) {
                    if has_clean_long_turn && (t.end_s - t.start_s) < MIN_VOICEPRINT_TURN_SECONDS {
                        continue;
                    }
                    audio.extend_from_slice(slice_seconds(&samples, t.start_s, t.end_s));
                    if audio.len() >= VOICEPRINT_SECONDS * 16_000 {
                        audio.truncate(VOICEPRINT_SECONDS * 16_000);
                        break;
                    }
                }
                let print = ctx.speakers.voiceprint(audio).await.ok().flatten();
                let matched = print
                    .as_ref()
                    .and_then(|p| SpeakerMatcher::default().best_match(&prints, p))
                    .filter(|m| used_profiles.insert(m.profile_id));
                let (label, profile, confidence) = match matched {
                    Some(m) => (
                        enrolled
                            .iter()
                            .find(|(id, _, _, _)| *id == m.profile_id)
                            .map(|(_, n, _, _)| n.clone())
                            .unwrap_or_default(),
                        Some(m.profile_id),
                        "high".to_owned(),
                    ),
                    None => {
                        let l = format!("Speaker {number}");
                        number += 1;
                        let conf = if prints.is_empty() { "high" } else { "low" };
                        (l, None, conf.to_owned())
                    }
                };
                index_of.insert(*c, speakers.len());
                speakers.push((label, profile, print));
                speaker_confidences.push(confidence);
            }
            diarize_ms = diarize_started.elapsed().as_millis() as i64;
            rep.report(ImportStage::DetectingSpeakers, 1.0);

            let stt_started = Instant::now();
            let pieces = plan_pieces(&turns);
            let total = pieces.len().max(1);
            for (i, p) in pieces.iter().enumerate() {
                check(cancel)?;
                let raw = slice_seconds(&samples, p.start_s, p.end_s);
                let mut audio = if model == SttModelChoice::Whisper {
                    compress_long_dead_silence_for_whisper(raw)
                } else {
                    raw.to_vec()
                };
                normalize_dictation_gain(&mut audio);
                let text = ctx
                    .transcriber
                    .transcribe(&audio, model, &stt_req)
                    .await
                    .map_err(ImportError::Failed)?;
                let text = clean_text(&text, &dict, &matcher);
                if !text.trim().is_empty() {
                    segments.push((
                        index_of.get(&p.cluster).copied().unwrap_or(0),
                        (p.start_s * 1000.0) as i64,
                        (p.end_s * 1000.0) as i64,
                        text,
                    ));
                }
                rep.report(ImportStage::Transcribing, (i + 1) as f32 / total as f32);
            }
            stt_started.elapsed().as_millis() as i64
        }
        ImportMode::Memo => {
            speakers.push(("Speaker".into(), None, None));
            speaker_confidences.push("high".into());
            let mut vad = FrameVad::new(ctx.vad_model.as_deref());
            let mut chunker = DictationChunker::new();
            let mut pending: Vec<f32> = Vec::new();
            struct TimedWindow {
                samples: Vec<f32>,
                start_ms: i64,
                end_ms: i64,
                split_mid_thought: bool,
            }
            let mut pieces: Vec<TimedWindow> = Vec::new();
            let mut stop = false;
            for_each_chunk(&pcm, 16_000 * 30, |_, chunk| {
                if cancel.load(Ordering::Relaxed) {
                    stop = true;
                    return false;
                }
                pending.extend_from_slice(chunk);
                let mut used = 0;
                while pending.len() - used >= FRAME {
                    let frame = &pending[used..used + FRAME];
                    used += FRAME;
                    let speech = vad.is_speech(frame);
                    if let Some((win, start_sample, _)) =
                        chunker.push_frame_timed_window(frame, speech)
                    {
                        let end_sample = start_sample + win.samples.len() as u64;
                        pieces.push(TimedWindow {
                            samples: win.samples,
                            start_ms: (start_sample * 1000 / 16_000) as i64,
                            end_ms: (end_sample * 1000 / 16_000) as i64,
                            split_mid_thought: win.split_mid_thought,
                        });
                    }
                }
                pending.drain(..used);
                true
            })
            .map_err(|e| ImportError::Failed(e.to_string()))?;
            if stop {
                return Err(ImportError::Cancelled);
            }
            if !pending.is_empty() {
                let speech = energy_is_speech(&pending);
                if let Some((win, start_sample, _)) =
                    chunker.push_frame_timed_window(&pending, speech)
                {
                    let end_sample = start_sample + win.samples.len() as u64;
                    pieces.push(TimedWindow {
                        samples: win.samples,
                        start_ms: (start_sample * 1000 / 16_000) as i64,
                        end_ms: (end_sample * 1000 / 16_000) as i64,
                        split_mid_thought: win.split_mid_thought,
                    });
                }
            }
            if let Some((win, start_sample, end_sample)) = chunker.flush_timed_window() {
                pieces.push(TimedWindow {
                    samples: win.samples,
                    start_ms: (start_sample * 1000 / 16_000) as i64,
                    end_ms: (end_sample * 1000 / 16_000) as i64,
                    split_mid_thought: win.split_mid_thought,
                });
            }

            let stt_started = Instant::now();
            let total = pieces.len().max(1);
            let mut prev_mid_thought = false;
            for (i, p) in pieces.into_iter().enumerate() {
                check(cancel)?;
                let mut audio = if model == SttModelChoice::Whisper {
                    compress_long_dead_silence_for_whisper(&p.samples)
                } else {
                    p.samples
                };
                normalize_dictation_gain(&mut audio);
                let text = ctx
                    .transcriber
                    .transcribe(&audio, model, &stt_req)
                    .await
                    .map_err(ImportError::Failed)?;
                let text = clean_text(&text, &dict, &matcher);
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    if let Some(prev) = segments.last_mut() {
                        match deduplicate_and_smooth_seam(&mut prev.3, trimmed, prev_mid_thought) {
                            Some(cleaned) => {
                                segments.push((0, p.start_ms, p.end_ms, cleaned));
                            }
                            None => {
                                prev.2 = p.end_ms;
                            }
                        }
                    } else {
                        segments.push((0, p.start_ms, p.end_ms, trimmed.to_owned()));
                    }
                    prev_mid_thought = p.split_mid_thought;
                }
                rep.report(ImportStage::Transcribing, (i + 1) as f32 / total as f32);
            }
            stt_started.elapsed().as_millis() as i64
        }
    };
    drop(pcm);
    check(cancel)?;

    let title = req
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| default_title(&req.path));
    let lines: Vec<TranscriptLine> = segments
        .iter()
        .map(|(s, a, b, t)| TranscriptLine {
            start_ms: *a,
            end_ms: *b,
            speaker: speakers.get(*s).map(|x| x.0.clone()).unwrap_or_default(),
            text: t.clone(),
        })
        .collect();

    let mut notes = None;
    let mut summarize_ms: i64 = 0;
    let mut notes_loop_detected = false;
    if req.summarize
        && let Some(provider) = ctx.notes
        && !lines.is_empty()
    {
        let sum_started = Instant::now();
        rep.report(ImportStage::Summarizing, 0.1);
        let transcript = format_lines(&lines);
        match generate_notes_with_metadata(provider, "", &transcript).await {
            Ok(n) => {
                notes_loop_detected = n.loop_detected;
                notes = Some(n.markdown);
            }
            Err(e) => tracing::warn!("summary skipped: {e}"),
        }
        check(cancel)?;
        summarize_ms = sum_started.elapsed().as_millis() as i64;
        rep.report(ImportStage::Summarizing, 1.0);
    }

    let engine_used = match model {
        SttModelChoice::Whisper => "whisper".to_owned(),
        _ => "parakeet".to_owned(),
    };
    let telemetry = ImportTelemetry {
        decode_ms,
        diarize_ms,
        stt_ms,
        summarize_ms,
        segment_count: lines.len() as u32,
        speaker_count: speakers.len() as u32,
        engine_used: engine_used.clone(),
        threads_used: recommended_cpu_threads(),
        notes_loop_detected,
    };
    tracing::info!(
        decode_ms = telemetry.decode_ms,
        diarize_ms = telemetry.diarize_ms,
        stt_ms = telemetry.stt_ms,
        summarize_ms = telemetry.summarize_ms,
        segment_count = telemetry.segment_count,
        speaker_count = telemetry.speaker_count,
        engine = %telemetry.engine_used,
        threads = telemetry.threads_used,
        loop_detected = telemetry.notes_loop_detected,
        "file transcription finished"
    );

    let meeting_id = if req.save {
        Some(
            ctx.db
                .save_imported_meeting(&ImportedMeeting {
                    title: title.clone(),
                    mode: match req.mode {
                        ImportMode::Meeting => MeetingMode::InPerson,
                        ImportMode::Memo => MeetingMode::InPerson,
                    },
                    source_file: file_name.to_owned(),
                    duration_ms: (duration * 1000.0) as i64,
                    speakers: speakers.clone(),
                    speaker_confidences,
                    segments,
                    ai_notes: notes.clone(),
                })
                .map_err(|e| ImportError::Failed(e.to_string()))?,
        )
    } else {
        None
    };

    Ok(ImportResult {
        meeting_id,
        title,
        source_file: file_name.to_owned(),
        duration_seconds: duration,
        mode: req.mode,
        model: engine_used,
        speakers: speakers.into_iter().map(|s| s.0).collect(),
        lines,
        notes,
        telemetry,
    })
}

/// "[hh:mm:ss] Speaker: text" lines.
pub fn format_lines(lines: &[TranscriptLine]) -> String {
    let mut out = String::new();
    for l in lines {
        let s = l.start_ms.max(0) / 1000;
        out.push_str(&format!(
            "[{:02}:{:02}:{:02}] {}: {}\n",
            s / 3600,
            (s / 60) % 60,
            s % 60,
            l.speaker,
            l.text
        ));
    }
    out
}

#[cfg(test)]
mod tests;
