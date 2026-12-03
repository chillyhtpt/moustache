//! Lossless pause-aligned windowing for long dictations, safe pre-STT gain
//! normalization, clean window transcript joining, and bounded AI Polish.
//!
//! Short/medium dictations (`<= 28 s`) are sent in a single `decode_16khz` call
//! with zero VAD speech deletion. Longer dictations (`> 28 s`) are split into
//! lossless, overlapping `<= 28 s` windows aligned to the lowest-energy pause in
//! `[16 s .. 26 s]` from each window start, covering 100% of the timeline.

use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::{
    LlmProvider, LlmRequest, LlmTask, PolishStyle, SileroVadSession, SttProvider, SttRequest,
    TranscriptResult, VadDetector, VoiceError, build_cleanup_prompt, sanitize_polish_output,
};

pub const DICTATION_SAMPLE_RATE: usize = 16_000;
pub const VAD_FRAME_SAMPLES: usize = 512;
/// Recordings `<= 25 s` are sent as a single chunk with zero splitting.
pub const CHUNK_THRESHOLD_SAMPLES: usize = DICTATION_SAMPLE_RATE * 25;
/// Hard ceiling (24 s) for any single `decode_16khz` call, below the 30 s model limit.
pub const MAX_DECODE_CHUNK_SAMPLES: usize = DICTATION_SAMPLE_RATE * 24;
/// Word count above which single-pass local LLM cleanup splits or falls back cleanly.
pub const SAFE_POLISH_MAX_WORDS: usize = 400;
/// Maximum word budget per LLM cleanup chunk (~320 words).
const POLISH_CHUNK_TARGET_WORDS: usize = 320;
/// Above this many chunks (~1,280 words), skip multi-pass local LLM to avoid CPU stalls.
const MAX_LOCAL_POLISH_CHUNKS: usize = 4;

// Lossless pause-aligned windowing parameters (all in 512-sample = 32 ms frames).
const MIN_SPLIT_FRAMES: usize = (14 * DICTATION_SAMPLE_RATE) / VAD_FRAME_SAMPLES; // 437 frames = 13.98 s
const MAX_SPLIT_FRAMES: usize = (22 * DICTATION_SAMPLE_RATE) / VAD_FRAME_SAMPLES; // 687 frames = 21.98 s (~22 s target window)
const HARD_WINDOW_FRAMES: usize = MAX_DECODE_CHUNK_SAMPLES / VAD_FRAME_SAMPLES; // 750 frames = 24.0 s
/// 3 frames (~96 ms) on each side of the split point -> 192 ms overlap margin.
const BOUNDARY_MARGIN_FRAMES: usize = 3;
const SMOOTH_RADIUS_FRAMES: usize = 4; // +/- 128 ms smoothing window
const PAUSE_CHECK_RADIUS_FRAMES: usize = 8; // +/- 256 ms window to check if split is mid-thought
const MIN_PAUSE_RUN_FRAMES: usize = 11; // ~352 ms clear pause

// Conservative pre-STT gain normalization constants.
const TARGET_RMS_DBFS: f32 = -18.0;
const KNEE_START_DBFS: f32 = -3.0; // linear ~0.7079
const PEAK_CEILING_DBFS: f32 = -1.5; // linear ~0.8414 <= 0.85
const MAX_GAIN_CAP_DB: f32 = 14.0;
const SILENCE_GATE_FRAME_RMS: f32 = 0.003; // ~-50.5 dBFS
const SILENCE_GATE_PEAK: f32 = 0.005; // ~-46.0 dBFS

// Whisper Turbo >4 s dead-silence cap constants.
const WHISPER_SILENCE_MIN_FRAMES: usize = (4 * DICTATION_SAMPLE_RATE) / VAD_FRAME_SAMPLES; // 125 frames = 4.0 s
const WHISPER_SILENCE_KEEP_HEAD_FRAMES: usize = 12; // 384 ms
const WHISPER_SILENCE_KEEP_TAIL_FRAMES: usize = 13; // 416 ms (total 800 ms)
const WHISPER_DEAD_SILENCE_RMS: f32 = 0.002;
const WHISPER_DEAD_SILENCE_PEAK: f32 = 0.005;

/// Progress reported while transcribing a multi-chunk dictation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkTranscodeProgress {
    pub chunk_index: usize,
    pub processed_samples: u64,
    pub total_samples: Option<u64>,
}

/// Signal-level summary computed by [`normalize_dictation_gain`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioGainStats {
    pub peak_dbfs: f32,
    pub rms_dbfs: f32,
    pub gain_applied_db: f32,
}

/// Lossless decode window emitted by [`DictationChunker`].
#[derive(Debug, Clone, PartialEq)]
pub struct AudioWindow {
    pub samples: Vec<f32>,
    /// True if the split at the end of this window landed mid-thought
    /// (no clear pause >= ~350 ms around the split point).
    pub split_mid_thought: bool,
}

/// Options controlling chunked dictation transcription.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChunkedTranscribeOptions {
    /// When true (Whisper Turbo), interior dead-silence runs exceeding 4 s are
    /// capped to ~0.8 s to reduce Whisper hallucinations without touching quiet speech.
    pub is_whisper: bool,
}

/// RMS energy speech hint used only for split-point scoring when Silero VAD is absent.
pub fn energy_is_speech(frame: &[f32]) -> bool {
    frame_rms(frame) > 0.012
}

fn frame_rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = frame.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    (sum_sq / frame.len() as f64).sqrt() as f32
}

fn frame_peak(frame: &[f32]) -> f32 {
    frame.iter().fold(0.0f32, |acc, &s| acc.max(s.abs()))
}

fn linear_to_dbfs(val: f32) -> f32 {
    if val <= 1e-6 {
        -120.0
    } else {
        20.0 * val.log10()
    }
}

/// Applies a conservative, clip-safe gain lift + soft-knee tanh limiter to quiet dictation audio before STT.
///
/// - Boosts quiet speech toward `-18 dBFS` RMS (capped at `+14 dB`).
/// - Above `-3.0 dBFS` (`0.7079`), smoothly soft-limits transients via a C1-continuous `tanh` knee
///   bounded strictly below `-1.5 dBFS` (`0.8414 <= 0.85`) so plosives never hard-clip above `0 dBFS`.
/// - Leaves pure near-zero silence/noise floor (`peak < 0.005` or no 32 ms frame `>= 0.003` RMS)
///   untouched (`0.0 dB` gain) so background hiss is never amplified.
/// - Leaves already-loud speech untouched (`0.0 dB` gain).
pub fn normalize_dictation_gain(samples: &mut [f32]) -> AudioGainStats {
    if samples.is_empty() {
        return AudioGainStats {
            peak_dbfs: -120.0,
            rms_dbfs: -120.0,
            gain_applied_db: 0.0,
        };
    }

    let mut peak = 0.0f32;
    let mut total_sq = 0.0f64;
    for &s in samples.iter() {
        peak = peak.max(s.abs());
        let d = f64::from(s);
        total_sq += d * d;
    }
    let overall_rms = (total_sq / samples.len() as f64).sqrt() as f32;
    let peak_dbfs = linear_to_dbfs(peak);
    let rms_dbfs = linear_to_dbfs(overall_rms);

    let peak_ceiling = 10f32.powf(PEAK_CEILING_DBFS / 20.0);
    let knee_start = 10f32.powf(KNEE_START_DBFS / 20.0);
    let headroom = (peak_ceiling - knee_start).max(1e-4);

    if peak < SILENCE_GATE_PEAK {
        return AudioGainStats {
            peak_dbfs,
            rms_dbfs,
            gain_applied_db: 0.0,
        };
    }

    // Measure RMS across active frames above the silence floor so leading/trailing
    // pauses don't cause excessive boost on short utterances.
    let mut active_sq = 0.0f64;
    let mut active_count = 0usize;
    if samples.len() >= VAD_FRAME_SAMPLES {
        for frame in samples.chunks(VAD_FRAME_SAMPLES) {
            let rms = frame_rms(frame);
            if rms >= SILENCE_GATE_FRAME_RMS {
                active_sq += frame
                    .iter()
                    .map(|&s| f64::from(s) * f64::from(s))
                    .sum::<f64>();
                active_count += frame.len();
            }
        }
    } else if overall_rms >= SILENCE_GATE_FRAME_RMS {
        active_sq = total_sq;
        active_count = samples.len();
    }

    if active_count == 0 {
        return AudioGainStats {
            peak_dbfs,
            rms_dbfs,
            gain_applied_db: 0.0,
        };
    }

    let active_rms = (active_sq / active_count as f64).sqrt() as f32;
    let target_rms = 10f32.powf(TARGET_RMS_DBFS / 20.0);
    let p995_abs = percentile_995_abs(samples);

    // If audio is already loud enough AND within peak ceiling, leave it untouched.
    if active_rms >= target_rms && peak <= peak_ceiling {
        return AudioGainStats {
            peak_dbfs,
            rms_dbfs,
            gain_applied_db: 0.0,
        };
    }

    // Use 99.5th-percentile headroom instead of raw `peak < peak_ceiling` so a single
    // -0.0 dBFS keyboard click never forces gain_applied_db=0.0 on -27 dBFS speech.
    let max_gain = 10f32.powf(MAX_GAIN_CAP_DB / 20.0);
    let gain = if active_rms < target_rms {
        let rms_gain = (target_rms / active_rms).clamp(1.0, max_gain);
        if p995_abs > knee_start {
            rms_gain.min((peak_ceiling / p995_abs).max(1.0))
        } else {
            rms_gain
        }
    } else {
        1.0
    };

    if gain <= 1.02 && peak <= peak_ceiling {
        return AudioGainStats {
            peak_dbfs,
            rms_dbfs,
            gain_applied_db: 0.0,
        };
    }

    for s in samples.iter_mut() {
        let boosted = *s * gain;
        let abs_v = boosted.abs();
        if abs_v > knee_start {
            let excess = (abs_v - knee_start) / headroom;
            let limited = knee_start + headroom * excess.tanh();
            *s = boosted.signum() * limited.min(peak_ceiling);
        } else {
            *s = boosted;
        }
    }

    AudioGainStats {
        peak_dbfs,
        rms_dbfs,
        gain_applied_db: 20.0 * gain.log10(),
    }
}

/// O(N) stack-allocated 1024-bin histogram to estimate 99.5th percentile sample amplitude.
fn percentile_995_abs(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut bins = [0usize; 1024];
    for &s in samples {
        let idx = ((s.abs().clamp(0.0, 1.0)) * 1023.0) as usize;
        bins[idx.min(1023)] += 1;
    }
    let target_rank = (samples.len() * 995).div_ceil(1000);
    let mut acc = 0usize;
    for (idx, count) in bins.iter().enumerate() {
        acc += count;
        if acc >= target_rank {
            return (idx as f32) / 1023.0;
        }
    }
    1.0
}

/// Logs the pre-STT audio metrics required for dictation diagnostics.
pub fn log_dictation_audio_stats(
    audio_duration_ms: u64,
    stats: AudioGainStats,
    chunk_count: usize,
) {
    tracing::info!(
        audio_duration_ms,
        peak_dbfs = format_args!("{:.1}", stats.peak_dbfs),
        rms_dbfs = format_args!("{:.1}", stats.rms_dbfs),
        gain_applied_db = format_args!("{:.1}", stats.gain_applied_db),
        chunk_count,
        "dictation STT pipeline audio stats"
    );
}

/// For Whisper Turbo only: caps interior dead-silence runs exceeding 4 s down to ~0.8 s.
/// Never drops low-volume speech (dead silence requires RMS < 0.002 and peak < 0.005).
pub fn compress_long_dead_silence_for_whisper(samples_16k: &[f32]) -> Vec<f32> {
    if samples_16k.len() <= WHISPER_SILENCE_MIN_FRAMES * VAD_FRAME_SAMPLES {
        return samples_16k.to_vec();
    }

    let frames: Vec<&[f32]> = samples_16k.chunks(VAD_FRAME_SAMPLES).collect();
    let is_dead: Vec<bool> = frames
        .iter()
        .map(|f| {
            frame_rms(f) < WHISPER_DEAD_SILENCE_RMS && frame_peak(f) < WHISPER_DEAD_SILENCE_PEAK
        })
        .collect();

    let mut out = Vec::with_capacity(samples_16k.len());
    let mut i = 0usize;
    while i < frames.len() {
        if !is_dead[i] {
            out.extend_from_slice(frames[i]);
            i += 1;
            continue;
        }
        let start = i;
        while i < frames.len() && is_dead[i] {
            i += 1;
        }
        let run_len = i - start;
        // Only compress interior dead-silence runs > 4 s (or any > 4 s dead span).
        if run_len > WHISPER_SILENCE_MIN_FRAMES {
            for f in &frames[start..start + WHISPER_SILENCE_KEEP_HEAD_FRAMES] {
                out.extend_from_slice(f);
            }
            for f in &frames[i - WHISPER_SILENCE_KEEP_TAIL_FRAMES..i] {
                out.extend_from_slice(f);
            }
        } else {
            for f in &frames[start..i] {
                out.extend_from_slice(f);
            }
        }
    }
    out
}

#[derive(Debug, Clone)]
struct BufferedFrame {
    samples: [f32; VAD_FRAME_SAMPLES],
    len: usize,
    rms: f32,
    is_speech: bool,
}

/// Stateful 512-sample lossless windower that covers 100% of the recording timeline,
/// never drops soft speech, emits 1 window for `<= 28 s`, and splits `> 28 s` recordings
/// at the lowest-energy pause in `[16 s .. 26 s]` with a ~192 ms boundary margin.
#[derive(Debug, Default)]
pub struct DictationChunker {
    frames: Vec<BufferedFrame>,
    buffered_start_samples: u64,
}

impl DictationChunker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one frame of up to [`VAD_FRAME_SAMPLES`] samples.
    /// `is_speech` is used strictly as a split-point hint and never discards audio.
    pub fn push_frame(&mut self, frame: &[f32], is_speech: bool) -> Option<Vec<f32>> {
        self.push_frame_window(frame, is_speech).map(|w| w.samples)
    }

    /// Feeds one frame and returns an [`AudioWindow`] when the buffer exceeds 28 s.
    pub fn push_frame_window(&mut self, frame: &[f32], is_speech: bool) -> Option<AudioWindow> {
        self.push_frame_timed_window(frame, is_speech)
            .map(|(w, _, _)| w)
    }

    /// Feeds one frame and returns `(window, start_sample, next_advance_sample)` when full.
    ///
    /// `start_sample..start_sample + window.samples.len()` covers the emitted window (including
    /// boundary margin), while `start_sample..next_advance_sample` partitions the timeline cleanly.
    pub fn push_frame_timed_window(
        &mut self,
        frame: &[f32],
        is_speech: bool,
    ) -> Option<(AudioWindow, u64, u64)> {
        if frame.is_empty() {
            return None;
        }
        let mut buf = [0.0f32; VAD_FRAME_SAMPLES];
        let copy_len = frame.len().min(VAD_FRAME_SAMPLES);
        buf[..copy_len].copy_from_slice(&frame[..copy_len]);
        let rms = frame_rms(&buf[..copy_len]);

        self.frames.push(BufferedFrame {
            samples: buf,
            len: copy_len,
            rms,
            is_speech,
        });

        if self.frames.len() > HARD_WINDOW_FRAMES {
            return Some(self.split_pause_aligned_timed_window());
        }
        None
    }

    /// Flushes all remaining buffered audio at end-of-stream.
    pub fn flush(&mut self) -> Option<Vec<f32>> {
        self.flush_window().map(|w| w.samples)
    }

    /// Flushes all remaining buffered audio as the final [`AudioWindow`].
    pub fn flush_window(&mut self) -> Option<AudioWindow> {
        self.flush_timed_window().map(|(w, _, _)| w)
    }

    /// Flushes all remaining buffered audio as `(window, start_sample, end_sample)`.
    pub fn flush_timed_window(&mut self) -> Option<(AudioWindow, u64, u64)> {
        if self.frames.is_empty() {
            return None;
        }
        let start_sample = self.buffered_start_samples;
        let remaining = std::mem::take(&mut self.frames);
        let total_samples: usize = remaining.iter().map(|f| f.len).sum();
        let mut samples = Vec::with_capacity(total_samples);
        for f in remaining {
            samples.extend_from_slice(&f.samples[..f.len]);
        }
        let end_sample = start_sample + total_samples as u64;
        self.buffered_start_samples = end_sample;
        Some((
            AudioWindow {
                samples,
                split_mid_thought: false,
            },
            start_sample,
            end_sample,
        ))
    }

    fn split_pause_aligned_timed_window(&mut self) -> (AudioWindow, u64, u64) {
        let len = self.frames.len();
        let search_start = MIN_SPLIT_FRAMES.min(len.saturating_sub(1));
        let search_end = MAX_SPLIT_FRAMES.min(len.saturating_sub(1));
        let (split_frame, split_mid_thought) = self.find_best_split_frame(search_start, search_end);

        let emit_end = (split_frame + BOUNDARY_MARGIN_FRAMES).min(len);
        let next_start = split_frame.saturating_sub(BOUNDARY_MARGIN_FRAMES).max(1);

        let start_sample = self.buffered_start_samples;
        let sample_cap: usize = self.frames[..emit_end].iter().map(|f| f.len).sum();
        let mut samples = Vec::with_capacity(sample_cap);
        for f in &self.frames[..emit_end] {
            samples.extend_from_slice(&f.samples[..f.len]);
        }

        let drained_samples: u64 = self.frames[..next_start].iter().map(|f| f.len as u64).sum();
        self.frames.drain(..next_start);
        let next_advance_sample = start_sample + drained_samples;
        self.buffered_start_samples = next_advance_sample;

        (
            AudioWindow {
                samples,
                split_mid_thought,
            },
            start_sample,
            next_advance_sample,
        )
    }

    fn find_best_split_frame(&self, search_start: usize, search_end: usize) -> (usize, bool) {
        if search_end <= search_start {
            return (search_start, true);
        }

        let count = search_end - search_start + 1;
        let mut smoothed_rms = Vec::with_capacity(count);
        let mut has_vad_speech = Vec::with_capacity(count);
        let mut min_rms = f32::MAX;

        for idx in search_start..=search_end {
            let lo = idx.saturating_sub(SMOOTH_RADIUS_FRAMES);
            let hi = (idx + SMOOTH_RADIUS_FRAMES).min(self.frames.len() - 1);
            let avg_rms =
                self.frames[lo..=hi].iter().map(|f| f.rms).sum::<f32>() / (hi - lo + 1) as f32;
            min_rms = min_rms.min(avg_rms);
            smoothed_rms.push(avg_rms);

            let v_lo = idx.saturating_sub(2);
            let v_hi = (idx + 2).min(self.frames.len() - 1);
            let speech_near = self.frames[v_lo..=v_hi].iter().any(|f| f.is_speech);
            has_vad_speech.push(speech_near);
        }

        let quiet_thresh = (min_rms * 2.0).max(0.005);
        let prefer_non_speech =
            (0..count).any(|i| !has_vad_speech[i] && smoothed_rms[i] <= quiet_thresh);

        // Find the longest contiguous pause run in [search_start..=search_end].
        let mut best_run: Option<(usize, usize, f32)> = None; // (start_rel, end_rel, min_run_rms)
        let mut i = 0usize;
        while i < count {
            let qualifies =
                smoothed_rms[i] <= quiet_thresh && (!prefer_non_speech || !has_vad_speech[i]);
            if !qualifies {
                i += 1;
                continue;
            }
            let r_start = i;
            let mut r_min = smoothed_rms[i];
            while i < count {
                let ok =
                    smoothed_rms[i] <= quiet_thresh && (!prefer_non_speech || !has_vad_speech[i]);
                if !ok {
                    break;
                }
                r_min = r_min.min(smoothed_rms[i]);
                i += 1;
            }
            let r_end = i - 1;
            let r_len = r_end - r_start + 1;
            let replace = match best_run {
                None => true,
                Some((bs, be, bmin)) => {
                    let b_len = be - bs + 1;
                    r_len > b_len || (r_len == b_len && r_min < bmin)
                }
            };
            if replace {
                best_run = Some((r_start, r_end, r_min));
            }
        }

        let split_frame = match best_run {
            Some((rs, re, _)) => search_start + (rs + re) / 2,
            None => (search_start + search_end) / 2,
        };

        // Determine if the chosen split landed inside a real pause (>= ~352 ms) or mid-thought.
        let p_lo = split_frame.saturating_sub(PAUSE_CHECK_RADIUS_FRAMES);
        let p_hi = (split_frame + PAUSE_CHECK_RADIUS_FRAMES).min(self.frames.len() - 1);
        let frame_quiet_limit = (min_rms * 2.0).max(0.015);
        let mut max_quiet_run = 0usize;
        let mut cur_run = 0usize;
        for f in &self.frames[p_lo..=p_hi] {
            if f.rms <= frame_quiet_limit && (!prefer_non_speech || !f.is_speech) {
                cur_run += 1;
                max_quiet_run = max_quiet_run.max(cur_run);
            } else {
                cur_run = 0;
            }
        }
        let split_mid_thought = max_quiet_run < MIN_PAUSE_RUN_FRAMES || min_rms > 0.025;

        (split_frame, split_mid_thought)
    }
}

/// Optional Silero VAD + energy fallback classifier used ONLY as a split-point scorer
/// for long dictations (`> 28 s`), never to discard audio.
pub struct FrameVad {
    silero: Option<SileroVadSession>,
}

impl FrameVad {
    pub fn new(silero_onnx_path: Option<&Path>) -> Self {
        let silero = silero_onnx_path
            .filter(|p| p.exists())
            .and_then(|p| SileroVadSession::load(p, 0.35).ok());
        Self { silero }
    }

    pub fn is_speech(&mut self, frame_512: &[f32]) -> bool {
        if let Some(ref mut vad) = self.silero
            && frame_512.len() == VAD_FRAME_SAMPLES
            && let Ok(decision) = vad.process_512_samples(frame_512)
        {
            vad.discard_pending_segments();
            return decision.is_speech;
        }
        energy_is_speech(frame_512)
    }
}

/// Splits an in-memory 16 kHz mono buffer into lossless decode windows (`<= 28 s`).
/// Returns a single window covering the entire buffer when `samples_16k.len() <= CHUNK_THRESHOLD_SAMPLES`.
pub fn split_16khz_into_windows(
    samples_16k: &[f32],
    silero_onnx_path: Option<&Path>,
) -> Vec<AudioWindow> {
    if samples_16k.is_empty() {
        return Vec::new();
    }
    if samples_16k.len() <= CHUNK_THRESHOLD_SAMPLES {
        return vec![AudioWindow {
            samples: samples_16k.to_vec(),
            split_mid_thought: false,
        }];
    }

    let mut vad = FrameVad::new(silero_onnx_path);
    let mut chunker = DictationChunker::new();
    let mut windows = Vec::new();

    for frame in samples_16k.chunks(VAD_FRAME_SAMPLES) {
        let is_speech = if frame.len() == VAD_FRAME_SAMPLES {
            vad.is_speech(frame)
        } else {
            energy_is_speech(frame)
        };
        if let Some(win) = chunker.push_frame_window(frame, is_speech) {
            windows.push(win);
        }
    }
    if let Some(last) = chunker.flush_window() {
        windows.push(last);
    }

    windows
}

/// Splits an in-memory 16 kHz mono buffer into decode chunks (`<= 28 s`), covering 100% of samples.
pub fn split_16khz_into_chunks(
    samples_16k: &[f32],
    silero_onnx_path: Option<&Path>,
) -> Vec<Vec<f32>> {
    split_16khz_into_windows(samples_16k, silero_onnx_path)
        .into_iter()
        .map(|w| w.samples)
        .collect()
}

fn normalize_word_for_overlap(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase()
}

fn is_continuation_word(word: &str) -> bool {
    let norm = normalize_word_for_overlap(word);
    matches!(
        norm.as_str(),
        "a" | "an"
            | "and"
            | "are"
            | "as"
            | "at"
            | "be"
            | "because"
            | "been"
            | "being"
            | "but"
            | "by"
            | "can"
            | "could"
            | "describe"
            | "do"
            | "does"
            | "doing"
            | "done"
            | "for"
            | "from"
            | "get"
            | "getting"
            | "give"
            | "giving"
            | "go"
            | "going"
            | "had"
            | "has"
            | "have"
            | "having"
            | "he"
            | "her"
            | "here"
            | "his"
            | "how"
            | "if"
            | "in"
            | "into"
            | "is"
            | "it"
            | "its"
            | "just"
            | "keep"
            | "let"
            | "like"
            | "make"
            | "may"
            | "might"
            | "more"
            | "must"
            | "my"
            | "no"
            | "not"
            | "now"
            | "of"
            | "on"
            | "or"
            | "our"
            | "out"
            | "over"
            | "she"
            | "should"
            | "so"
            | "some"
            | "still"
            | "take"
            | "than"
            | "that"
            | "the"
            | "their"
            | "them"
            | "then"
            | "there"
            | "these"
            | "they"
            | "this"
            | "those"
            | "to"
            | "too"
            | "under"
            | "unless"
            | "until"
            | "up"
            | "us"
            | "very"
            | "was"
            | "we"
            | "were"
            | "what"
            | "when"
            | "where"
            | "which"
            | "while"
            | "who"
            | "will"
            | "with"
            | "would"
            | "you"
            | "your"
    )
}

fn ends_with_auxiliary_or_connector(text: &str) -> bool {
    let Some(last) = text.split_whitespace().last() else {
        return false;
    };
    let norm = normalize_word_for_overlap(last);
    matches!(
        norm.as_str(),
        "a" | "an"
            | "and"
            | "are"
            | "as"
            | "at"
            | "be"
            | "because"
            | "but"
            | "by"
            | "can"
            | "could"
            | "do"
            | "does"
            | "for"
            | "from"
            | "has"
            | "have"
            | "in"
            | "into"
            | "is"
            | "must"
            | "not"
            | "of"
            | "on"
            | "or"
            | "should"
            | "so"
            | "that"
            | "the"
            | "to"
            | "was"
            | "were"
            | "which"
            | "while"
            | "will"
            | "with"
            | "would"
    )
}

fn strip_artificial_trailing_period(s: &mut String) -> bool {
    if !s.ends_with('.') || s.ends_with("..") {
        return false;
    }
    let before = s[..s.len() - 1].chars().next_back();
    if before.is_some_and(|c| c.is_ascii_lowercase()) {
        s.pop();
        return true;
    }
    false
}

fn lowercase_leading_regular_word(s: &str) -> String {
    let mut words = s.split_whitespace();
    let Some(first) = words.next() else {
        return String::new();
    };
    let mut chars = first.chars();
    let Some(c0) = chars.next() else {
        return s.to_owned();
    };
    if !c0.is_uppercase() {
        return s.to_owned();
    }
    // Never lowercase "I", "I'm", "I've", or acronyms/mixed-case like "SSL", "API", "iOS".
    let rest: String = chars.collect();
    if rest.is_empty() || rest.starts_with('\'') || rest.chars().any(|c| c.is_uppercase()) {
        return s.to_owned();
    }
    let lowered_first: String = c0.to_lowercase().chain(rest.chars()).collect();
    let remainder = s[first.len()..].trim_start();
    if remainder.is_empty() {
        lowered_first
    } else {
        format!("{lowered_first} {remainder}")
    }
}

/// Deduplicates 1–3 word overlap caused by the ~192 ms window margin and smooths
/// artificial chunk-boundary punctuation/capitalization against `prev`.
///
/// Mutates `prev` in place when an artificial trailing period should be stripped.
/// Returns `Some(cleaned_next)` if non-empty text remains to append after `prev`,
/// or `None` if `next_raw` was empty or completely consumed by boundary deduplication.
pub fn deduplicate_and_smooth_seam(
    prev: &mut String,
    next_raw: &str,
    prev_mid_thought: bool,
) -> Option<String> {
    let mut next = next_raw.trim().to_owned();
    if next.is_empty() {
        return None;
    }
    if prev.is_empty() {
        return Some(next);
    }

    // 1. Deduplicate up to 3 overlapping boundary words from the 192 ms margin.
    let prev_words: Vec<&str> = prev.split_whitespace().collect();
    let next_words: Vec<&str> = next.split_whitespace().collect();
    let max_k = 3.min(prev_words.len()).min(next_words.len());
    let mut overlap_k = 0usize;
    for k in (1..=max_k).rev() {
        let prev_tail = &prev_words[prev_words.len() - k..];
        let next_head = &next_words[..k];
        if k == 1 && !prev_mid_thought {
            let w = normalize_word_for_overlap(prev_tail[0]);
            if w.len() < 4 {
                continue;
            }
        }
        let all_match = prev_tail.iter().zip(next_head.iter()).all(|(a, b)| {
            let na = normalize_word_for_overlap(a);
            let nb = normalize_word_for_overlap(b);
            !na.is_empty() && na == nb
        });
        if all_match {
            overlap_k = k;
            break;
        }
    }
    if overlap_k > 0 {
        let next_overlap_had_period = next_words[overlap_k - 1].ends_with('.');
        let prev_had_period = prev.ends_with('.');
        if prev_had_period && (!next_overlap_had_period || prev_mid_thought) {
            strip_artificial_trailing_period(prev);
        }
        next = next_words[overlap_k..].join(" ");
        if next.is_empty() {
            return None;
        }
    }

    // 2. Smooth mid-thought chunk-boundary punctuation & capitalization.
    let mut stripped_period = false;
    if prev_mid_thought && prev.ends_with('.') {
        let first_next = next.split_whitespace().next().unwrap_or("");
        if is_continuation_word(first_next) || ends_with_auxiliary_or_connector(prev) {
            stripped_period = strip_artificial_trailing_period(prev);
        }
    }

    let ends_sentence = prev.ends_with(['.', '!', '?', ':', '\n']);
    let first_next = next.split_whitespace().next().unwrap_or("");
    if !ends_sentence
        && (is_continuation_word(first_next)
            || (stripped_period && ends_with_auxiliary_or_connector(prev)))
    {
        next = lowercase_leading_regular_word(&next);
    }

    Some(next)
}

/// Joins consecutive window transcripts cleanly:
/// - Deduplicates 1–3 word overlap caused by the ~192 ms boundary margin
///   (only deduplicating a 1-word match across a real pause when the word is >= 4 chars).
/// - Strips artificial chunk-end periods and avoids forced mid-sentence capitalization
///   when a split happened mid-thought or ended with a comma/connector.
pub fn join_window_transcripts(windows: &[(String, bool)]) -> String {
    let mut out = String::new();
    let mut prev_mid_thought = false;

    for (raw_text, next_mid_thought) in windows {
        let Some(next) = deduplicate_and_smooth_seam(&mut out, raw_text, prev_mid_thought) else {
            if !out.is_empty() && !raw_text.trim().is_empty() {
                prev_mid_thought = *next_mid_thought;
            }
            continue;
        };
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&next);
        prev_mid_thought = *next_mid_thought;
    }

    out
}

/// Transcribes an in-memory 16 kHz slice through `provider`, sending `<= 28 s` as a single
/// call and splitting `> 28 s` into lossless pause-aligned windows with safe gain lift.
pub async fn transcribe_16khz_chunked<P: SttProvider + ?Sized>(
    provider: &P,
    samples_16k: &[f32],
    language_hint: Option<String>,
    hotwords: Vec<String>,
    silero_onnx_path: Option<&Path>,
    on_progress: impl FnMut(ChunkTranscodeProgress),
) -> Result<TranscriptResult, VoiceError> {
    transcribe_16khz_chunked_with_options(
        provider,
        samples_16k,
        language_hint,
        hotwords,
        silero_onnx_path,
        ChunkedTranscribeOptions::default(),
        on_progress,
    )
    .await
}

/// Same as [`transcribe_16khz_chunked`] with explicit [`ChunkedTranscribeOptions`].
pub async fn transcribe_16khz_chunked_with_options<P: SttProvider + ?Sized>(
    provider: &P,
    samples_16k: &[f32],
    language_hint: Option<String>,
    hotwords: Vec<String>,
    silero_onnx_path: Option<&Path>,
    options: ChunkedTranscribeOptions,
    mut on_progress: impl FnMut(ChunkTranscodeProgress),
) -> Result<TranscriptResult, VoiceError> {
    if samples_16k.is_empty() {
        return Ok(TranscriptResult {
            text: String::new(),
            detected_language: language_hint,
            provider_id: provider.id().to_owned(),
            latency_ms: 0,
        });
    }

    let windows = split_16khz_into_windows(samples_16k, silero_onnx_path);
    if windows.is_empty() {
        return Ok(TranscriptResult {
            text: String::new(),
            detected_language: language_hint,
            provider_id: provider.id().to_owned(),
            latency_ms: 0,
        });
    }

    let (overall_peak_dbfs, overall_rms_dbfs) = {
        let mut pk = 0.0f32;
        let mut sq = 0.0f64;
        for &s in samples_16k {
            pk = pk.max(s.abs());
            let d = f64::from(s);
            sq += d * d;
        }
        let rms = (sq / samples_16k.len() as f64).sqrt() as f32;
        (linear_to_dbfs(pk), linear_to_dbfs(rms))
    };

    let total_samples = Some(samples_16k.len() as u64);
    let audio_duration_ms = ((samples_16k.len() as u64) * 1000) / DICTATION_SAMPLE_RATE as u64;
    let started = Instant::now();
    let mut chunk_index = 0usize;
    let mut parts: Vec<(String, bool)> = Vec::with_capacity(windows.len());
    let mut detected_language = None;
    let mut provider_id = provider.id().to_owned();
    let mut processed: u64 = 0;
    let mut max_gain_db = 0.0f32;

    for win in windows {
        processed = processed
            .saturating_add(win.samples.len() as u64)
            .min(samples_16k.len() as u64);
        let stats = report_and_decode_window(
            provider,
            win,
            options,
            &language_hint,
            &hotwords,
            processed,
            total_samples,
            &mut chunk_index,
            &mut on_progress,
            &mut parts,
            &mut detected_language,
            &mut provider_id,
        )
        .await?;
        max_gain_db = max_gain_db.max(stats.gain_applied_db);
    }

    log_dictation_audio_stats(
        audio_duration_ms,
        AudioGainStats {
            peak_dbfs: overall_peak_dbfs,
            rms_dbfs: overall_rms_dbfs,
            gain_applied_db: max_gain_db,
        },
        chunk_index,
    );

    Ok(TranscriptResult {
        text: join_window_transcripts(&parts),
        detected_language: detected_language.or(language_hint),
        provider_id,
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

/// Streams a 16 kHz mono 16-bit LE PCM reader in bounded RAM through lossless pause-aligned
/// windowing and transcribes each `<= 28 s` window sequentially via `provider`.
pub async fn transcribe_pcm16_reader_chunked<P: SttProvider + ?Sized, R: Read>(
    provider: &P,
    reader: R,
    total_samples: Option<u64>,
    language_hint: Option<String>,
    hotwords: Vec<String>,
    silero_onnx_path: Option<&Path>,
    on_progress: impl FnMut(ChunkTranscodeProgress),
) -> Result<TranscriptResult, VoiceError> {
    transcribe_pcm16_reader_chunked_with_options(
        provider,
        reader,
        total_samples,
        language_hint,
        hotwords,
        silero_onnx_path,
        ChunkedTranscribeOptions::default(),
        on_progress,
    )
    .await
}

/// Same as [`transcribe_pcm16_reader_chunked`] with explicit [`ChunkedTranscribeOptions`].
#[allow(clippy::too_many_arguments)]
pub async fn transcribe_pcm16_reader_chunked_with_options<P: SttProvider + ?Sized, R: Read>(
    provider: &P,
    mut reader: R,
    total_samples: Option<u64>,
    language_hint: Option<String>,
    hotwords: Vec<String>,
    silero_onnx_path: Option<&Path>,
    options: ChunkedTranscribeOptions,
    mut on_progress: impl FnMut(ChunkTranscodeProgress),
) -> Result<TranscriptResult, VoiceError> {
    let started = Instant::now();
    let mut vad = FrameVad::new(silero_onnx_path);
    let mut chunker = DictationChunker::new();
    let mut parts: Vec<(String, bool)> = Vec::new();
    let mut detected_language = None;
    let mut provider_id = provider.id().to_owned();

    // Read ~4 seconds at a time (125 frames = 64,000 samples = 128 KB).
    let mut byte_buf = vec![0u8; VAD_FRAME_SAMPLES * 2 * 125];
    let mut leftover_byte: Option<u8> = None;
    let mut frame_f32 = Vec::with_capacity(VAD_FRAME_SAMPLES);
    let mut processed_samples: u64 = 0;
    let mut chunk_index: usize = 0;
    let mut stream_peak = 0.0f32;
    let mut stream_sq = 0.0f64;
    let mut max_gain_db = 0.0f32;

    loop {
        let n = reader.read(&mut byte_buf)?;
        if n == 0 {
            break;
        }

        let mut pos = 0;
        if let Some(prev) = leftover_byte.take() {
            let sample = f32::from(i16::from_le_bytes([prev, byte_buf[0]])) / 32768.0;
            stream_peak = stream_peak.max(sample.abs());
            stream_sq += f64::from(sample) * f64::from(sample);
            pos = 1;
            if let Some(stats) = push_sample_and_maybe_decode(
                sample,
                &mut frame_f32,
                &mut processed_samples,
                &mut vad,
                &mut chunker,
                provider,
                options,
                &language_hint,
                &hotwords,
                total_samples,
                &mut chunk_index,
                &mut on_progress,
                &mut parts,
                &mut detected_language,
                &mut provider_id,
            )
            .await?
            {
                max_gain_db = max_gain_db.max(stats.gain_applied_db);
            }
        }

        while pos + 1 < n {
            let sample =
                f32::from(i16::from_le_bytes([byte_buf[pos], byte_buf[pos + 1]])) / 32768.0;
            stream_peak = stream_peak.max(sample.abs());
            stream_sq += f64::from(sample) * f64::from(sample);
            pos += 2;
            if let Some(stats) = push_sample_and_maybe_decode(
                sample,
                &mut frame_f32,
                &mut processed_samples,
                &mut vad,
                &mut chunker,
                provider,
                options,
                &language_hint,
                &hotwords,
                total_samples,
                &mut chunk_index,
                &mut on_progress,
                &mut parts,
                &mut detected_language,
                &mut provider_id,
            )
            .await?
            {
                max_gain_db = max_gain_db.max(stats.gain_applied_db);
            }
        }
        if pos < n {
            leftover_byte = Some(byte_buf[pos]);
        }
    }

    if !frame_f32.is_empty() {
        processed_samples += frame_f32.len() as u64;
        let speech = energy_is_speech(&frame_f32);
        if let Some(win) = chunker.push_frame_window(&frame_f32, speech) {
            let stats = report_and_decode_window(
                provider,
                win,
                options,
                &language_hint,
                &hotwords,
                processed_samples,
                total_samples,
                &mut chunk_index,
                &mut on_progress,
                &mut parts,
                &mut detected_language,
                &mut provider_id,
            )
            .await?;
            max_gain_db = max_gain_db.max(stats.gain_applied_db);
        }
    }
    if let Some(last) = chunker.flush_window() {
        let stats = report_and_decode_window(
            provider,
            last,
            options,
            &language_hint,
            &hotwords,
            processed_samples,
            total_samples,
            &mut chunk_index,
            &mut on_progress,
            &mut parts,
            &mut detected_language,
            &mut provider_id,
        )
        .await?;
        max_gain_db = max_gain_db.max(stats.gain_applied_db);
    }

    let (overall_peak_dbfs, overall_rms_dbfs) = if processed_samples > 0 {
        let rms = (stream_sq / processed_samples as f64).sqrt() as f32;
        (linear_to_dbfs(stream_peak), linear_to_dbfs(rms))
    } else {
        (-120.0, -120.0)
    };
    let audio_duration_ms =
        (total_samples.unwrap_or(processed_samples) * 1000) / DICTATION_SAMPLE_RATE as u64;
    log_dictation_audio_stats(
        audio_duration_ms,
        AudioGainStats {
            peak_dbfs: overall_peak_dbfs,
            rms_dbfs: overall_rms_dbfs,
            gain_applied_db: max_gain_db,
        },
        chunk_index,
    );

    Ok(TranscriptResult {
        text: join_window_transcripts(&parts),
        detected_language: detected_language.or(language_hint),
        provider_id,
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

#[allow(clippy::too_many_arguments)]
async fn push_sample_and_maybe_decode<P: SttProvider + ?Sized>(
    sample: f32,
    frame_f32: &mut Vec<f32>,
    processed_samples: &mut u64,
    vad: &mut FrameVad,
    chunker: &mut DictationChunker,
    provider: &P,
    options: ChunkedTranscribeOptions,
    language_hint: &Option<String>,
    hotwords: &[String],
    total_samples: Option<u64>,
    chunk_index: &mut usize,
    on_progress: &mut impl FnMut(ChunkTranscodeProgress),
    parts: &mut Vec<(String, bool)>,
    detected_language: &mut Option<String>,
    provider_id: &mut String,
) -> Result<Option<AudioGainStats>, VoiceError> {
    frame_f32.push(sample);
    if frame_f32.len() < VAD_FRAME_SAMPLES {
        return Ok(None);
    }
    *processed_samples += frame_f32.len() as u64;
    let speech = vad.is_speech(frame_f32);
    let stats = if let Some(win) = chunker.push_frame_window(frame_f32, speech) {
        Some(
            report_and_decode_window(
                provider,
                win,
                options,
                language_hint,
                hotwords,
                *processed_samples,
                total_samples,
                chunk_index,
                on_progress,
                parts,
                detected_language,
                provider_id,
            )
            .await?,
        )
    } else {
        None
    };
    frame_f32.clear();
    Ok(stats)
}

#[allow(clippy::too_many_arguments)]
async fn report_and_decode_window<P: SttProvider + ?Sized>(
    provider: &P,
    win: AudioWindow,
    options: ChunkedTranscribeOptions,
    language_hint: &Option<String>,
    hotwords: &[String],
    processed_samples: u64,
    total_samples: Option<u64>,
    chunk_index: &mut usize,
    on_progress: &mut impl FnMut(ChunkTranscodeProgress),
    parts: &mut Vec<(String, bool)>,
    detected_language: &mut Option<String>,
    provider_id: &mut String,
) -> Result<AudioGainStats, VoiceError> {
    *chunk_index += 1;
    on_progress(ChunkTranscodeProgress {
        chunk_index: *chunk_index,
        processed_samples,
        total_samples,
    });
    let mut buf = if options.is_whisper {
        compress_long_dead_silence_for_whisper(&win.samples)
    } else {
        win.samples
    };
    let stats = normalize_dictation_gain(&mut buf);
    let req = SttRequest {
        language_hint: language_hint.clone(),
        hotwords: hotwords.to_vec(),
    };
    let res = provider.transcribe_16khz(&buf, &req).await?;
    *provider_id = res.provider_id;
    if detected_language.is_none() {
        *detected_language = res.detected_language;
    }
    let trimmed = res.text.trim();
    if !trimmed.is_empty() {
        parts.push((trimmed.to_owned(), win.split_mid_thought));
    }
    Ok(stats)
}

/// Outcome of [`polish_text_safely`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafePolishOutcome {
    pub text: String,
    pub provider_id: Option<String>,
    pub latency_ms: i64,
    pub polish_note: Option<String>,
}

/// Splits long text at paragraph boundaries first, then sentence/word boundaries,
/// never exceeding `max_words_per_chunk` (unless a single unspaced token exceeds it).
pub fn split_text_for_polish(text: &str, max_words_per_chunk: usize) -> Vec<String> {
    let max_words = max_words_per_chunk.max(1);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let total_words = trimmed.split_whitespace().count();
    if total_words <= max_words {
        return vec![trimmed.to_owned()];
    }

    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_words = 0usize;

    for para in trimmed.split("\n\n") {
        let p = para.trim();
        if p.is_empty() {
            continue;
        }
        let p_words = p.split_whitespace().count();
        if p_words <= max_words {
            if current_words + p_words > max_words && !current.is_empty() {
                chunks.push(std::mem::take(&mut current));
                current_words = 0;
            }
            if !current.is_empty() {
                current.push_str("\n\n");
            }
            current.push_str(p);
            current_words += p_words;
            continue;
        }

        if !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
            current_words = 0;
        }
        let mut words = p.split_whitespace();
        loop {
            let mut piece = String::new();
            let mut count = 0;
            for w in words.by_ref() {
                if !piece.is_empty() {
                    piece.push(' ');
                }
                piece.push_str(w);
                count += 1;
                if count >= max_words {
                    break;
                }
            }
            if piece.is_empty() {
                break;
            }
            chunks.push(piece);
        }
    }

    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Runs AI Polish with strict non-truncating long-dictation guards and timeout/error
/// handling. Never drops, truncates, or panics on long transcripts.
pub async fn polish_text_safely(
    provider: &dyn LlmProvider,
    style: PolishStyle,
    app_name: &str,
    custom_prompt: &str,
    raw_text: &str,
    per_call_timeout: Duration,
    is_local: bool,
) -> SafePolishOutcome {
    let words = raw_text.split_whitespace().count();
    if words == 0 {
        return SafePolishOutcome {
            text: raw_text.to_owned(),
            provider_id: None,
            latency_ms: 0,
            polish_note: None,
        };
    }

    let chunks = if words > SAFE_POLISH_MAX_WORDS {
        split_text_for_polish(raw_text, POLISH_CHUNK_TARGET_WORDS)
    } else {
        vec![raw_text.to_owned()]
    };

    if is_local && chunks.len() > MAX_LOCAL_POLISH_CHUNKS {
        return SafePolishOutcome {
            text: raw_text.to_owned(),
            provider_id: None,
            latency_ms: 0,
            polish_note: Some(
                "Long dictation kept with filler cleanup (local AI skipped to prevent timeout)"
                    .into(),
            ),
        };
    }

    let system_prompt = build_cleanup_prompt(style, app_name, custom_prompt);
    let started = Instant::now();
    let mut polished_parts = Vec::with_capacity(chunks.len());
    let mut provider_id: Option<String> = None;
    let mut any_failed = false;

    for chunk in &chunks {
        let req = LlmRequest {
            task: LlmTask::DictationCleanup,
            system_prompt: system_prompt.clone(),
            user_text: chunk.clone(),
        };
        match tokio::time::timeout(per_call_timeout, provider.complete(&req)).await {
            Ok(Ok(resp)) => {
                if let Some(clean) = sanitize_polish_output(chunk, &resp.text) {
                    provider_id = Some(resp.provider_id.to_owned());
                    polished_parts.push(clean);
                } else {
                    any_failed = true;
                    polished_parts.push(chunk.clone());
                }
            }
            Ok(Err(_)) | Err(_) => {
                any_failed = true;
                polished_parts.push(chunk.clone());
            }
        }
    }

    let note = if provider_id.is_none() {
        Some("AI polish did not complete; kept raw transcript".into())
    } else if any_failed {
        Some("AI polish partially completed; kept raw text for skipped segments".into())
    } else {
        None
    };

    SafePolishOutcome {
        text: polished_parts.join("\n\n"),
        provider_id,
        latency_ms: started.elapsed().as_millis() as i64,
        polish_note: note,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;

    use super::*;
    use crate::{LlmPreset, LlmResponse};

    struct RecordingStt {
        chunk_lengths: Arc<Mutex<Vec<usize>>>,
    }

    #[async_trait]
    impl SttProvider for RecordingStt {
        fn id(&self) -> &'static str {
            "mock-stt"
        }

        async fn transcribe_16khz(
            &self,
            samples_16k: &[f32],
            _request: &SttRequest,
        ) -> Result<TranscriptResult, VoiceError> {
            let mut guard = self.chunk_lengths.lock().expect("lock");
            guard.push(samples_16k.len());
            let idx = guard.len();
            Ok(TranscriptResult {
                text: format!("segment{idx}"),
                detected_language: Some("en".into()),
                provider_id: "mock-stt".into(),
                latency_ms: 5,
            })
        }
    }

    #[tokio::test]
    async fn long_dictation_over_90s_splits_into_under_30s_chunks() {
        // 100 seconds of alternating 3 s speech (RMS ~0.1) and 1 s silence at 16 kHz.
        let mut audio = Vec::with_capacity(DICTATION_SAMPLE_RATE * 100);
        for _ in 0..25 {
            audio.extend(std::iter::repeat_n(0.12f32, DICTATION_SAMPLE_RATE * 3));
            audio.extend(std::iter::repeat_n(0.0f32, DICTATION_SAMPLE_RATE));
        }
        assert!(audio.len() > DICTATION_SAMPLE_RATE * 90);

        let lengths = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingStt {
            chunk_lengths: Arc::clone(&lengths),
        };
        let mut progress_updates = 0usize;
        let res = transcribe_16khz_chunked(
            &provider,
            &audio,
            Some("en".into()),
            Vec::new(),
            None,
            |_| progress_updates += 1,
        )
        .await
        .expect("chunked stt");

        let recorded = lengths.lock().expect("lock");
        assert!(
            recorded.len() >= 4,
            "expected >= 4 chunks for 100s audio, got {}",
            recorded.len()
        );
        assert!(
            recorded.iter().all(|&len| len <= MAX_DECODE_CHUNK_SAMPLES),
            "chunk exceeded max 28s limit: {recorded:?}"
        );
        assert_eq!(progress_updates, recorded.len());
        assert!(res.text.contains("segment1") && res.text.contains("segment4"));
    }

    #[tokio::test]
    async fn continuous_monologue_without_pauses_splits_below_30s() {
        // 96 seconds of unbroken continuous speech (zero silence).
        let audio = vec![0.15f32; DICTATION_SAMPLE_RATE * 96];
        let lengths = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingStt {
            chunk_lengths: Arc::clone(&lengths),
        };
        let _ = transcribe_16khz_chunked(&provider, &audio, None, Vec::new(), None, |_| {})
            .await
            .expect("chunked monologue");
        let recorded = lengths.lock().expect("lock");
        assert!(recorded.len() >= 4);
        assert!(recorded.iter().all(|&len| len <= MAX_DECODE_CHUNK_SAMPLES));
    }

    #[tokio::test]
    async fn pcm16_reader_chunked_streams_in_bounded_memory() {
        let mut pcm_bytes = Vec::with_capacity(DICTATION_SAMPLE_RATE * 95 * 2);
        for s in 0..(DICTATION_SAMPLE_RATE * 95) {
            let val: i16 = if (s / DICTATION_SAMPLE_RATE) % 4 == 3 {
                0
            } else {
                3200
            };
            pcm_bytes.extend_from_slice(&val.to_le_bytes());
        }
        let lengths = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingStt {
            chunk_lengths: Arc::clone(&lengths),
        };
        let res = transcribe_pcm16_reader_chunked(
            &provider,
            std::io::Cursor::new(pcm_bytes),
            Some((DICTATION_SAMPLE_RATE * 95) as u64),
            Some("en".into()),
            Vec::new(),
            None,
            |_| {},
        )
        .await
        .expect("streamed stt");
        let recorded = lengths.lock().expect("lock");
        assert!(recorded.len() >= 4);
        assert!(recorded.iter().all(|&len| len <= MAX_DECODE_CHUNK_SAMPLES));
        assert!(!res.text.is_empty());
    }

    struct FailingLlm;
    #[async_trait]
    impl LlmProvider for FailingLlm {
        fn preset(&self) -> LlmPreset {
            LlmPreset::Local
        }

        async fn complete(&self, _req: &LlmRequest) -> Result<LlmResponse, VoiceError> {
            Err(VoiceError::Provider("simulated LLM failure".into()))
        }
    }

    #[tokio::test]
    async fn long_polish_never_truncates_or_drops_when_llm_fails_or_exceeds_limit() {
        // 500 words (> 400 words local limit): failing LLM must preserve full raw text.
        let long_text = (1..=500)
            .map(|i| format!("word{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let outcome = polish_text_safely(
            &FailingLlm,
            PolishStyle::Natural,
            "Notes",
            "",
            &long_text,
            Duration::from_secs(1),
            true,
        )
        .await;
        assert!(outcome.text.contains("word1"));
        assert!(outcome.text.contains("word500"));
        assert_eq!(outcome.provider_id, None);
        assert!(outcome.polish_note.is_some());

        // > 1500 words: local AI is skipped immediately without calling provider or truncating.
        let huge_text = (1..=1600)
            .map(|i| format!("token{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let huge_outcome = polish_text_safely(
            &FailingLlm,
            PolishStyle::Natural,
            "Notes",
            "",
            &huge_text,
            Duration::from_secs(1),
            true,
        )
        .await;
        assert_eq!(huge_outcome.text, huge_text);
        assert!(huge_outcome.polish_note.is_some());
    }

    fn synth_sine(len: usize, freq_hz: f32, peak_amp: f32) -> Vec<f32> {
        (0..len)
            .map(|i| {
                let t = i as f32 / DICTATION_SAMPLE_RATE as f32;
                peak_amp * (2.0 * std::f32::consts::PI * freq_hz * t).sin()
            })
            .collect()
    }

    #[tokio::test]
    async fn eighty_six_second_mixed_volume_clip_produces_3_to_5_lossless_windows() {
        // Reproduces the real 86-second dictation profile:
        // - 0..10 s: quiet speech (~-26 dBFS RMS -> peak ~0.0707)
        // - 10..30 s: quiet speech (~-26 dBFS) with 1.5 s pauses
        // - 30..86 s: louder speech (~-14 dBFS) with natural 1 s pauses
        let quiet_peak = 0.05 * std::f32::consts::SQRT_2; // -26 dBFS RMS
        let loud_peak = 0.20 * std::f32::consts::SQRT_2; // -14 dBFS RMS

        let mut audio = Vec::with_capacity(DICTATION_SAMPLE_RATE * 86);
        // First 10 s quiet speech (split with tiny 150 ms micro-breaths, no long pauses).
        for _ in 0..5 {
            audio.extend(synth_sine(
                (DICTATION_SAMPLE_RATE * 185) / 100,
                220.0,
                quiet_peak,
            ));
            audio.extend(std::iter::repeat_n(
                0.0f32,
                (DICTATION_SAMPLE_RATE * 15) / 100,
            ));
        }
        // Next 20 s quiet speech with 1.5 s pauses: 4 x (3.5 s speech + 1.5 s pause) = 20 s.
        for _ in 0..4 {
            audio.extend(synth_sine(
                (DICTATION_SAMPLE_RATE * 35) / 10,
                240.0,
                quiet_peak,
            ));
            audio.extend(std::iter::repeat_n(
                0.0f32,
                (DICTATION_SAMPLE_RATE * 15) / 10,
            ));
        }
        // Final 56 s louder speech: 8 x (6 s speech + 1 s pause) = 56 s.
        for _ in 0..8 {
            audio.extend(synth_sine(DICTATION_SAMPLE_RATE * 6, 260.0, loud_peak));
            audio.extend(std::iter::repeat_n(0.0f32, DICTATION_SAMPLE_RATE));
        }
        assert_eq!(audio.len(), DICTATION_SAMPLE_RATE * 86);

        // Verify direct windowing produces 3..=5 windows covering 100% of samples 0..total_samples.
        let windows = split_16khz_into_windows(&audio, None);
        assert!(
            (3..=5).contains(&windows.len()),
            "expected 3..=5 lossless windows for 86s audio, got {}",
            windows.len()
        );
        assert!(
            windows
                .iter()
                .all(|w| w.samples.len() <= MAX_DECODE_CHUNK_SAMPLES),
            "every window must stay <= 28s"
        );

        // Verify exact timeline coverage [0 .. audio.len()) with zero dropped spans.
        let mut chunker = DictationChunker::new();
        let mut chunker_lens: Vec<usize> = Vec::new();
        for frame in audio.chunks(VAD_FRAME_SAMPLES) {
            if let Some(w) = chunker.push_frame_window(frame, energy_is_speech(frame)) {
                chunker_lens.push(w.samples.len());
            }
        }
        if let Some(last) = chunker.flush_window() {
            chunker_lens.push(last.samples.len());
        }
        assert_eq!(chunker_lens.len(), windows.len());

        // Check actual sample-by-sample overlap continuity against original `audio`.
        // Note: first window starts at offset 0 and covers at least the entire first 16 s (including opening 10 s).
        assert!(windows[0].samples.len() >= DICTATION_SAMPLE_RATE * 16);
        assert_eq!(
            &windows[0].samples[..DICTATION_SAMPLE_RATE * 10],
            &audio[..DICTATION_SAMPLE_RATE * 10]
        );

        let overlap_samples = BOUNDARY_MARGIN_FRAMES * 2 * VAD_FRAME_SAMPLES;
        let mut covered_end = windows[0].samples.len();
        for w in &windows[1..] {
            let win_start = covered_end.saturating_sub(overlap_samples);
            assert_eq!(
                &w.samples[..overlap_samples],
                &audio[win_start..covered_end],
                "window boundary must overlap losslessly without gaps"
            );
            covered_end = win_start + w.samples.len();
        }
        assert_eq!(
            covered_end,
            audio.len(),
            "windows must cover 100% of 0..total_samples"
        );

        // Also verify chunked STT pipeline runs 3..=5 chunks (NOT 20+ fragments).
        let lengths = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingStt {
            chunk_lengths: Arc::clone(&lengths),
        };
        let _ = transcribe_16khz_chunked(
            &provider,
            &audio,
            Some("en".into()),
            Vec::new(),
            None,
            |_| {},
        )
        .await
        .expect("86s chunked stt");
        let recorded = lengths.lock().expect("lock");
        assert!((3..=5).contains(&recorded.len()));
    }

    #[tokio::test]
    async fn twenty_two_second_clip_with_pauses_produces_single_chunk() {
        // 22-second clip containing multiple 2-second pauses:
        // 4 x (3.5 s speech + 2.0 s pause) = 22.0 s.
        let mut audio = Vec::with_capacity(DICTATION_SAMPLE_RATE * 22);
        for _ in 0..4 {
            audio.extend(synth_sine((DICTATION_SAMPLE_RATE * 35) / 10, 220.0, 0.15));
            audio.extend(std::iter::repeat_n(0.0f32, DICTATION_SAMPLE_RATE * 2));
        }
        assert_eq!(audio.len(), DICTATION_SAMPLE_RATE * 22);

        let chunks = split_16khz_into_chunks(&audio, None);
        assert_eq!(chunks.len(), 1, "expected single chunk for 22s <= 28s");
        assert_eq!(chunks[0].len(), audio.len());

        // Also verify streaming PCM16 reader emits exactly 1 chunk for 22 s.
        let mut pcm_bytes = Vec::with_capacity(audio.len() * 2);
        for &s in &audio {
            let sample = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            pcm_bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let lengths = Arc::new(Mutex::new(Vec::new()));
        let provider = RecordingStt {
            chunk_lengths: Arc::clone(&lengths),
        };
        let _ = transcribe_pcm16_reader_chunked(
            &provider,
            std::io::Cursor::new(pcm_bytes),
            Some(audio.len() as u64),
            Some("en".into()),
            Vec::new(),
            None,
            |_| {},
        )
        .await
        .expect("22s pcm16");
        let recorded = lengths.lock().expect("lock");
        assert_eq!(
            recorded.len(),
            1,
            "streaming <= 28s must produce exactly 1 chunk"
        );
        assert_eq!(recorded[0], audio.len());
    }

    #[test]
    fn safe_gain_normalizer_lifts_quiet_speech_without_clipping_or_boosting_silence() {
        // 1. Quiet speech (-26 dBFS RMS -> peak ~0.0707): lifted smoothly without clipping.
        let mut quiet = synth_sine(
            DICTATION_SAMPLE_RATE * 2,
            220.0,
            0.05 * std::f32::consts::SQRT_2,
        );
        let before_rms = frame_rms(&quiet);
        let stats = normalize_dictation_gain(&mut quiet);
        let after_rms = frame_rms(&quiet);
        let after_peak = frame_peak(&quiet);
        assert!(stats.gain_applied_db > 4.0 && stats.gain_applied_db <= 14.0);
        assert!(after_rms > before_rms * 1.8);
        assert!(
            after_peak <= 0.85,
            "peak must remain <= 0.85, got {after_peak}"
        );

        // 2. Quiet speech with a high transient spike (0.50): peak cap prevents clipping.
        let mut spiky = synth_sine(DICTATION_SAMPLE_RATE * 2, 220.0, 0.07);
        spiky[1000] = 0.50;
        let spiky_stats = normalize_dictation_gain(&mut spiky);
        assert!(spiky_stats.gain_applied_db > 0.0);
        assert!(frame_peak(&spiky) <= 0.85);

        // 3. Pure near-zero silence / noise floor (-66 dBFS): NOT boosted.
        let mut silence = synth_sine(DICTATION_SAMPLE_RATE * 2, 60.0, 0.0005);
        let sil_stats = normalize_dictation_gain(&mut silence);
        assert_eq!(sil_stats.gain_applied_db, 0.0);
        assert!(frame_peak(&silence) < 0.001);

        // 4. Digital zero silence: NOT boosted.
        let mut zeros = vec![0.0f32; DICTATION_SAMPLE_RATE];
        let zero_stats = normalize_dictation_gain(&mut zeros);
        assert_eq!(zero_stats.gain_applied_db, 0.0);
        assert_eq!(frame_peak(&zeros), 0.0);

        // 5. Already loud speech (-14 dBFS): untouched.
        let mut loud = synth_sine(DICTATION_SAMPLE_RATE * 2, 220.0, 0.30);
        let loud_stats = normalize_dictation_gain(&mut loud);
        assert_eq!(loud_stats.gain_applied_db, 0.0);
    }

    #[test]
    fn whisper_silence_cap_trims_long_dead_silence_but_preserves_quiet_speech() {
        let quiet_speech = synth_sine(DICTATION_SAMPLE_RATE * 2, 220.0, 0.05);
        let dead_silence = vec![0.0f32; DICTATION_SAMPLE_RATE * 6];
        let mut audio = Vec::new();
        audio.extend_from_slice(&quiet_speech);
        audio.extend_from_slice(&dead_silence);
        audio.extend_from_slice(&quiet_speech);

        let out = compress_long_dead_silence_for_whisper(&audio);
        // 2 s speech + ~0.8 s capped silence + 2 s speech = ~4.8 s (vs 10 s input).
        assert!(out.len() > DICTATION_SAMPLE_RATE * 4);
        assert!(out.len() < DICTATION_SAMPLE_RATE * 5 + 2048);
    }

    #[test]
    fn join_window_transcripts_smooths_mid_thought_splits_and_dedups_overlap() {
        let joined = join_window_transcripts(&[
            ("In fact, it should.".into(), true),
            ("Describe a feature.".into(), true),
            ("And not.".into(), true),
            ("Be an action for the customer at all.".into(), false),
        ]);
        assert_eq!(
            joined,
            "In fact, it should describe a feature and not be an action for the customer at all."
        );

        let deduped = join_window_transcripts(&[
            ("give every passenger a clear, private divest.".into(), true),
            ("Divest spot in the queue.".into(), false),
        ]);
        assert_eq!(
            deduped,
            "give every passenger a clear, private divest spot in the queue."
        );

        // Preserves proper nouns and "I" across splits.
        let proper = join_window_transcripts(&[
            ("Take a look at".into(), true),
            ("Daifuku SSL fact sheet.".into(), false),
            ("I think so.".into(), false),
        ]);
        assert_eq!(proper, "Take a look at Daifuku SSL fact sheet. I think so.");
    }

    #[test]
    fn gain_normalizer_soft_limits_transient_without_hard_clipping() {
        // Simulates a quiet dictation (-27.5 dBFS active RMS) with a high transient (-2.8 dBFS).
        // Quiet body (~0.06 peak) + single transient at 0.7244 (-2.8 dBFS).
        let mut audio = synth_sine(DICTATION_SAMPLE_RATE * 2, 220.0, 0.059);
        let transient_idx = 4000;
        audio[transient_idx] = 0.7244;
        // Also add a rising ramp around the transient to confirm monotonic soft-limiting.
        audio[transient_idx - 2] = 0.15;
        audio[transient_idx - 1] = 0.35;

        let stats = normalize_dictation_gain(&mut audio);
        assert!(
            stats.gain_applied_db > 6.0,
            "quiet speech body must be lifted, got {} dB",
            stats.gain_applied_db
        );
        let after_peak = frame_peak(&audio);
        assert!(
            after_peak <= 0.85,
            "soft-knee limiter must prevent hard clipping > -1.5 dBFS (0.85), got {after_peak}"
        );
        // Strictly monotonic preservation around transient (no hard flat-top clipping).
        assert!(audio[transient_idx - 2] < audio[transient_idx - 1]);
        assert!(audio[transient_idx - 1] < audio[transient_idx]);
    }

    #[test]
    fn gain_normalizer_boosts_quiet_speech_despite_single_full_scale_keyboard_click() {
        // Quiet -27.5 dBFS speech body + a few samples of a full-scale 0 dBFS keyboard click.
        let mut audio = synth_sine(DICTATION_SAMPLE_RATE * 2, 220.0, 0.059);
        for s in &mut audio[4000..4008] {
            *s = 1.0;
        }
        let stats = normalize_dictation_gain(&mut audio);
        assert!(
            stats.gain_applied_db >= 7.0,
            "single 0 dBFS click must not block gain lift on -27.5 dBFS speech, got {} dB",
            stats.gain_applied_db
        );
        assert!(
            frame_peak(&audio) <= 0.85,
            "soft limiter must keep full-scale click <= -1.5 dBFS (0.85)"
        );
    }

    #[test]
    fn join_window_transcripts_preserves_unique_clauses_across_seams() {
        let joined = join_window_transcripts(&[
            ("Overall the new layout works well".into(), false),
            (
                "from a UI perspective. I think it's much better.".into(),
                false,
            ),
        ]);
        assert_eq!(
            joined,
            "Overall the new layout works well from a UI perspective. I think it's much better."
        );

        // Short 1-word coincidence ("in" or "it" or "we") across a real pause is NEVER stripped.
        let short_pause = join_window_transcripts(&[
            ("We will test it.".into(), false),
            ("It should pass cleanly.".into(), false),
        ]);
        assert_eq!(short_pause, "We will test it. It should pass cleanly.");
    }
}
