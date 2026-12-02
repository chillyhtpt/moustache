//! Speech-aware chunking for long dictations and safe chunked AI Polish.
//!
//! `Parakeet TDT v3` full self-attention and `Whisper` decoders must never receive
//! multi-minute continuous audio in a single `decode_16khz` call. Any dictation
//! above [`CHUNK_THRESHOLD_SAMPLES`] (25 s) is split into <= 25 s speech-aligned
//! chunks in bounded memory via Silero VAD (with energy VAD fallback).

use std::collections::VecDeque;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::{
    LlmProvider, LlmRequest, LlmTask, PolishStyle, SileroVadSession, SttProvider, SttRequest,
    TranscriptResult, VadDetector, VoiceError, build_cleanup_prompt, sanitize_polish_output,
};

pub const DICTATION_SAMPLE_RATE: usize = 16_000;
pub const VAD_FRAME_SAMPLES: usize = 512;
/// Recordings longer than 25 s use sequential VAD chunking (~20–25 s per chunk).
pub const CHUNK_THRESHOLD_SAMPLES: usize = DICTATION_SAMPLE_RATE * 25;
/// Hard ceiling guaranteed below 30 s (`<= 28 s`) for any single `decode_16khz` call.
pub const MAX_DECODE_CHUNK_SAMPLES: usize = DICTATION_SAMPLE_RATE * 28;
/// Word count above which single-pass local LLM cleanup splits or falls back cleanly.
pub const SAFE_POLISH_MAX_WORDS: usize = 400;
/// Maximum word budget per LLM cleanup chunk (~320 words).
const POLISH_CHUNK_TARGET_WORDS: usize = 320;
/// Above this many chunks (~1,280 words), skip multi-pass local LLM to avoid CPU stalls.
const MAX_LOCAL_POLISH_CHUNKS: usize = 4;

const PRE_ROLL_FRAMES: usize = 6; // ~192 ms
const HANGOVER_FRAMES: usize = 22; // ~704 ms
const SHORT_DIP_FRAMES: usize = 4; // ~128 ms pause after 20 s
const MIN_SPEECH_FRAMES: usize = 10; // ~320 ms
const SOFT_CUT_FRAMES: usize = 625; // 20 s
const HARD_CUT_FRAMES: usize = 781; // ~25 s (<= MAX_DECODE_CHUNK_SAMPLES = 28 s)
const MIN_ENERGY_CUT_TAIL_FRAMES: usize = 64; // last ~2 s search window on forced cut

/// Progress reported while transcribing a multi-chunk dictation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkTranscodeProgress {
    pub chunk_index: usize,
    pub processed_samples: u64,
    pub total_samples: Option<u64>,
}

/// RMS energy speech check used when Silero VAD is not installed.
pub fn energy_is_speech(frame: &[f32]) -> bool {
    frame_rms(frame) > 0.012
}

fn frame_rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt()
}

/// Stateful 512-sample speech segmenter that emits decode-ready chunks strictly
/// bounded below [`MAX_DECODE_CHUNK_SAMPLES`], preferring silence boundaries and
/// never dropping speech on forced 25 s splits.
#[derive(Debug, Default)]
pub struct DictationChunker {
    pre_roll: VecDeque<[f32; VAD_FRAME_SAMPLES]>,
    frames: Vec<([f32; VAD_FRAME_SAMPLES], f32)>,
    speech_frames: usize,
    silence_run: usize,
    in_segment: bool,
}

impl DictationChunker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one frame of up to [`VAD_FRAME_SAMPLES`] samples (zero-padded internally if shorter).
    /// Returns a finished chunk when a pause or max-length cut triggers.
    pub fn push_frame(&mut self, frame: &[f32], is_speech: bool) -> Option<Vec<f32>> {
        if frame.is_empty() {
            return None;
        }
        let mut buf = [0.0f32; VAD_FRAME_SAMPLES];
        let copy_len = frame.len().min(VAD_FRAME_SAMPLES);
        buf[..copy_len].copy_from_slice(&frame[..copy_len]);
        let rms = frame_rms(&buf);

        if !self.in_segment {
            if is_speech {
                self.in_segment = true;
                for prev in self.pre_roll.drain(..) {
                    let prev_rms = frame_rms(&prev);
                    self.frames.push((prev, prev_rms));
                }
                self.frames.push((buf, rms));
                self.speech_frames = 1;
                self.silence_run = 0;
            } else {
                if self.pre_roll.len() == PRE_ROLL_FRAMES {
                    self.pre_roll.pop_front();
                }
                self.pre_roll.push_back(buf);
            }
            return None;
        }

        self.frames.push((buf, rms));
        if is_speech {
            self.speech_frames += 1;
            self.silence_run = 0;
        } else {
            self.silence_run += 1;
        }

        if self.silence_run >= HANGOVER_FRAMES {
            return self.finish_clean();
        }

        if self.frames.len() >= SOFT_CUT_FRAMES && self.silence_run >= SHORT_DIP_FRAMES {
            return self.finish_clean();
        }

        if self.frames.len() >= HARD_CUT_FRAMES {
            return Some(self.finish_at_energy_minimum());
        }

        None
    }

    /// Flushes any remaining active speech segment at end-of-stream.
    pub fn flush(&mut self) -> Option<Vec<f32>> {
        if !self.in_segment {
            return None;
        }
        self.finish_clean()
    }

    fn finish_clean(&mut self) -> Option<Vec<f32>> {
        let enough = self.speech_frames >= MIN_SPEECH_FRAMES;
        let trim_frames = self.silence_run.saturating_sub(PRE_ROLL_FRAMES);
        let all_frames = std::mem::take(&mut self.frames);
        self.in_segment = false;
        self.speech_frames = 0;
        self.silence_run = 0;
        if !enough {
            return None;
        }
        let keep = all_frames.len().saturating_sub(trim_frames).max(1);
        let mut out = Vec::with_capacity(keep * VAD_FRAME_SAMPLES);
        for (f, _) in all_frames.into_iter().take(keep) {
            out.extend_from_slice(&f);
        }
        Some(out)
    }

    fn finish_at_energy_minimum(&mut self) -> Vec<f32> {
        let len = self.frames.len();
        let search_start = len.saturating_sub(MIN_ENERGY_CUT_TAIL_FRAMES);
        let mut best_idx = len;
        let mut best_rms = f32::MAX;
        for (idx, (_, rms)) in self.frames.iter().enumerate().skip(search_start) {
            if *rms < best_rms {
                best_rms = *rms;
                best_idx = idx + 1;
            }
        }
        let split_at = best_idx.clamp(1, len);
        let mut tail = self.frames.split_off(split_at);
        let head = std::mem::take(&mut self.frames);

        let mut out = Vec::with_capacity(head.len() * VAD_FRAME_SAMPLES);
        for (f, _) in head {
            out.extend_from_slice(&f);
        }

        self.speech_frames = tail.len();
        self.silence_run = 0;
        self.in_segment = !tail.is_empty();
        self.frames.append(&mut tail);
        out
    }
}

/// Optional Silero VAD + energy fallback classifier for sequential 512-sample frames.
pub struct FrameVad {
    silero: Option<SileroVadSession>,
}

impl FrameVad {
    pub fn new(silero_onnx_path: Option<&Path>) -> Self {
        let silero = silero_onnx_path
            .filter(|p| p.exists())
            .and_then(|p| SileroVadSession::load(p, 0.4).ok());
        Self { silero }
    }

    pub fn is_speech(&mut self, frame_512: &[f32]) -> bool {
        if let Some(ref mut vad) = self.silero
            && frame_512.len() == VAD_FRAME_SAMPLES
            && let Ok(decision) = vad.process_512_samples(frame_512)
        {
            return decision.is_speech;
        }
        energy_is_speech(frame_512)
    }
}

/// Splits an in-memory 16 kHz mono buffer into decode chunks (`<= 25 s`).
/// Returns a single chunk if `samples_16k.len() <= CHUNK_THRESHOLD_SAMPLES`.
pub fn split_16khz_into_chunks(
    samples_16k: &[f32],
    silero_onnx_path: Option<&Path>,
) -> Vec<Vec<f32>> {
    if samples_16k.is_empty() {
        return Vec::new();
    }
    if samples_16k.len() <= CHUNK_THRESHOLD_SAMPLES {
        return vec![samples_16k.to_vec()];
    }

    let mut vad = FrameVad::new(silero_onnx_path);
    let mut chunker = DictationChunker::new();
    let mut chunks = Vec::new();

    for frame in samples_16k.chunks(VAD_FRAME_SAMPLES) {
        let is_speech = if frame.len() == VAD_FRAME_SAMPLES {
            vad.is_speech(frame)
        } else {
            energy_is_speech(frame)
        };
        if let Some(seg) = chunker.push_frame(frame, is_speech) {
            chunks.push(seg);
        }
    }
    if let Some(last) = chunker.flush() {
        chunks.push(last);
    }

    // If VAD found zero speech in a >25 s recording, return bounded fixed slices only if
    // non-silent? No—returning empty lets caller surface "No speech heard" cleanly.
    chunks
}

/// Transcribes an in-memory 16 kHz slice through `provider`, automatically
/// splitting any recording > 25 s into `<= 25 s` speech-aligned chunks.
pub async fn transcribe_16khz_chunked<P: SttProvider + ?Sized>(
    provider: &P,
    samples_16k: &[f32],
    language_hint: Option<String>,
    hotwords: Vec<String>,
    silero_onnx_path: Option<&Path>,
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

    let chunks = split_16khz_into_chunks(samples_16k, silero_onnx_path);
    if chunks.is_empty() {
        return Ok(TranscriptResult {
            text: String::new(),
            detected_language: language_hint,
            provider_id: provider.id().to_owned(),
            latency_ms: 0,
        });
    }

    let total_samples = Some(samples_16k.len() as u64);
    let started = Instant::now();
    let mut parts: Vec<String> = Vec::with_capacity(chunks.len());
    let mut detected_language = None;
    let mut provider_id = provider.id().to_owned();
    let mut processed: u64 = 0;

    for (idx, chunk) in chunks.into_iter().enumerate() {
        processed = processed.saturating_add(chunk.len() as u64);
        on_progress(ChunkTranscodeProgress {
            chunk_index: idx + 1,
            processed_samples: processed,
            total_samples,
        });
        let req = SttRequest {
            language_hint: language_hint.clone(),
            hotwords: hotwords.clone(),
        };
        let res = provider.transcribe_16khz(&chunk, &req).await?;
        provider_id = res.provider_id;
        if detected_language.is_none() {
            detected_language = res.detected_language;
        }
        let trimmed = res.text.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_owned());
        }
    }

    Ok(TranscriptResult {
        text: parts.join(" "),
        detected_language: detected_language.or(language_hint),
        provider_id,
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

/// Streams a 16 kHz mono 16-bit LE PCM reader in bounded RAM through VAD chunking
/// and transcribes each `<= 25 s` speech chunk sequentially via `provider`.
pub async fn transcribe_pcm16_reader_chunked<P: SttProvider + ?Sized, R: Read>(
    provider: &P,
    mut reader: R,
    total_samples: Option<u64>,
    language_hint: Option<String>,
    hotwords: Vec<String>,
    silero_onnx_path: Option<&Path>,
    mut on_progress: impl FnMut(ChunkTranscodeProgress),
) -> Result<TranscriptResult, VoiceError> {
    let started = Instant::now();
    let mut vad = FrameVad::new(silero_onnx_path);
    let mut chunker = DictationChunker::new();
    let mut parts: Vec<String> = Vec::new();
    let mut detected_language = None;
    let mut provider_id = provider.id().to_owned();

    // Read ~4 seconds at a time (125 frames = 64,000 samples = 128 KB).
    let mut byte_buf = vec![0u8; VAD_FRAME_SAMPLES * 2 * 125];
    let mut leftover_byte: Option<u8> = None;
    let mut frame_f32 = Vec::with_capacity(VAD_FRAME_SAMPLES);
    let mut processed_samples: u64 = 0;
    let mut chunk_index: usize = 0;

    loop {
        let n = reader.read(&mut byte_buf)?;
        if n == 0 {
            break;
        }

        let mut pos = 0;
        if let Some(prev) = leftover_byte.take() {
            let sample = f32::from(i16::from_le_bytes([prev, byte_buf[0]])) / 32768.0;
            frame_f32.push(sample);
            pos = 1;
            if frame_f32.len() == VAD_FRAME_SAMPLES {
                processed_samples += frame_f32.len() as u64;
                let speech = vad.is_speech(&frame_f32);
                if let Some(seg) = chunker.push_frame(&frame_f32, speech) {
                    chunk_index += 1;
                    on_progress(ChunkTranscodeProgress {
                        chunk_index,
                        processed_samples,
                        total_samples,
                    });
                    decode_and_push_chunk(
                        provider,
                        seg,
                        &language_hint,
                        &hotwords,
                        &mut parts,
                        &mut detected_language,
                        &mut provider_id,
                    )
                    .await?;
                }
                frame_f32.clear();
            }
        }

        while pos + 1 < n {
            let sample =
                f32::from(i16::from_le_bytes([byte_buf[pos], byte_buf[pos + 1]])) / 32768.0;
            frame_f32.push(sample);
            pos += 2;
            if frame_f32.len() == VAD_FRAME_SAMPLES {
                processed_samples += frame_f32.len() as u64;
                let speech = vad.is_speech(&frame_f32);
                if let Some(seg) = chunker.push_frame(&frame_f32, speech) {
                    chunk_index += 1;
                    on_progress(ChunkTranscodeProgress {
                        chunk_index,
                        processed_samples,
                        total_samples,
                    });
                    decode_and_push_chunk(
                        provider,
                        seg,
                        &language_hint,
                        &hotwords,
                        &mut parts,
                        &mut detected_language,
                        &mut provider_id,
                    )
                    .await?;
                }
                frame_f32.clear();
            }
        }
        if pos < n {
            leftover_byte = Some(byte_buf[pos]);
        }
    }

    if !frame_f32.is_empty() {
        processed_samples += frame_f32.len() as u64;
        let speech = energy_is_speech(&frame_f32);
        if let Some(seg) = chunker.push_frame(&frame_f32, speech) {
            chunk_index += 1;
            on_progress(ChunkTranscodeProgress {
                chunk_index,
                processed_samples,
                total_samples,
            });
            decode_and_push_chunk(
                provider,
                seg,
                &language_hint,
                &hotwords,
                &mut parts,
                &mut detected_language,
                &mut provider_id,
            )
            .await?;
        }
    }
    if let Some(last) = chunker.flush() {
        chunk_index += 1;
        on_progress(ChunkTranscodeProgress {
            chunk_index,
            processed_samples,
            total_samples,
        });
        decode_and_push_chunk(
            provider,
            last,
            &language_hint,
            &hotwords,
            &mut parts,
            &mut detected_language,
            &mut provider_id,
        )
        .await?;
    }

    Ok(TranscriptResult {
        text: parts.join(" "),
        detected_language: detected_language.or(language_hint),
        provider_id,
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

async fn decode_and_push_chunk<P: SttProvider + ?Sized>(
    provider: &P,
    chunk: Vec<f32>,
    language_hint: &Option<String>,
    hotwords: &[String],
    parts: &mut Vec<String>,
    detected_language: &mut Option<String>,
    provider_id: &mut String,
) -> Result<(), VoiceError> {
    let req = SttRequest {
        language_hint: language_hint.clone(),
        hotwords: hotwords.to_vec(),
    };
    let res = provider.transcribe_16khz(&chunk, &req).await?;
    *provider_id = res.provider_id;
    if detected_language.is_none() {
        *detected_language = res.detected_language;
    }
    let trimmed = res.text.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_owned());
    }
    Ok(())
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
        // Single long paragraph: split cleanly by whitespace words.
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
}
