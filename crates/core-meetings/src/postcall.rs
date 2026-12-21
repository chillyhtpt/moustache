//! Post-call transcript improvement, shared by the desktop app and
//! `moustache-cli bench`. Runs after speaker refinement, fully offline:
//!
//! 1. Hide start-of-meeting noise (short, very low confidence or foreign).
//! 2. Split segments where another speaker cuts in (word timings).
//! 3. Re-decode suspect segments with the meeting language forced (Whisper).
//! 4. Dictionary pass (exact misspellings, phonetic matches, glued compounds).
//! 5. Guarded local-LLM pass: replacements only, checked in code.
//!
//! The recognizer text stays in `raw_text`; every change in steps 3-5 is a
//! marked correction the user can undo.

use std::collections::BTreeMap;
use std::time::Instant;

use async_trait::async_trait;
use core_context::{
    ContextDatabase, DictionaryEntry, MeetingDetail, PhoneticMatcher, dictionary_replacements,
    is_common_english_word,
};
use serde::Serialize;

use crate::quality::{
    self, QSegment, Rejection, SuspectReason, Word, accept_redecode, check_chunk, chunk_segments,
    correction_user_message, hide_early_noise, main_language, mean_logprob, split_at_interjections,
    suspect_reason,
};

/// Decodes audio again with the language forced (Whisper).
#[async_trait]
pub trait Redecoder: Send + Sync {
    fn name(&self) -> String;
    async fn redecode(&self, samples_16k: &[f32], language: &str) -> Result<String, String>;
}

/// A local LLM that returns JSON constrained to the replacement schema.
#[async_trait]
pub trait Corrector: Send + Sync {
    fn name(&self) -> String;
    async fn correct(&self, system: &str, user: &str) -> Result<String, String>;
}

/// Audio of both channels (16 kHz mono), for re-decoding.
#[derive(Default)]
pub struct ChannelAudio {
    pub mic: Vec<f32>,
    pub remote: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct PostCallInput<'a> {
    pub meeting_id: i64,
    /// Fixed language (`nl`, ...) or `None`/`auto` to detect it.
    pub language: Option<&'a str>,
    pub dictionary: &'a [DictionaryEntry],
    pub attendees: &'a [String],
    /// Run the deterministic dictionary pass.
    pub dictionary_pass: bool,
    /// Largest LLM chunk in characters of transcript text.
    pub llm_chunk_chars: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PostCallReport {
    pub main_language: String,
    pub hidden_segments: Vec<i64>,
    pub split_segments: usize,
    pub suspects: usize,
    pub redecoded: usize,
    pub redecode_ms: u64,
    pub redecoder: Option<String>,
    pub dictionary_fixes: usize,
    pub llm: Option<String>,
    pub llm_chunks: usize,
    pub llm_chunks_rejected: usize,
    pub llm_loops: usize,
    pub llm_accepted: usize,
    pub llm_rejected: BTreeMap<String, usize>,
    pub llm_ms: u64,
    pub errors: Vec<String>,
    pub total_ms: u64,
}

/// Edge padding for re-decoding a segment (250 ms each side).
const REDECODE_PAD: usize = 4_000;

fn common_word(w: &str) -> bool {
    let lower = w.to_lowercase();
    is_common_english_word(&lower)
        || !quality::language_hits(&lower).is_empty()
        || matches!(
            lower.as_str(),
            "de" | "en" | "in" | "is" | "we" | "op" | "of" | "een" | "het"
        )
}

fn qsegments(db: &ContextDatabase, detail: &MeetingDetail) -> Vec<(QSegment, Option<String>)> {
    let extras: BTreeMap<i64, (Option<String>, Option<String>)> = db
        .meeting_segment_extras(detail.meeting.id)
        .unwrap_or_default()
        .into_iter()
        .map(|(id, ch, w)| (id, (ch, w)))
        .collect();
    detail
        .segments
        .iter()
        .map(|s| {
            let (channel, words_json) = extras.get(&s.id).cloned().unwrap_or_default();
            let words: Vec<Word> = words_json
                .as_deref()
                .and_then(|j| serde_json::from_str(j).ok())
                .unwrap_or_default();
            (
                QSegment {
                    id: s.id,
                    speaker_id: s.speaker_id,
                    start_ms: s.start_ms,
                    end_ms: s.end_ms,
                    text: s.text.clone(),
                    words,
                },
                channel,
            )
        })
        .collect()
}

fn channel_of(detail: &MeetingDetail, seg: &QSegment, channel: Option<&str>) -> &'static str {
    match channel {
        Some("mic") => "mic",
        Some("remote") => "remote",
        _ => {
            let is_self = seg
                .speaker_id
                .and_then(|sid| detail.speakers.iter().find(|s| s.id == sid))
                .is_some_and(|s| s.is_self);
            if is_self { "mic" } else { "remote" }
        }
    }
}

pub async fn improve_transcript(
    db: &ContextDatabase,
    input: &PostCallInput<'_>,
    audio: Option<&ChannelAudio>,
    redecoder: Option<&dyn Redecoder>,
    corrector: Option<&dyn Corrector>,
) -> PostCallReport {
    let started = Instant::now();
    let mut report = PostCallReport::default();
    let id = input.meeting_id;
    let Ok(Some(detail)) = db.meeting_detail(id) else {
        report.errors.push("meeting not found".into());
        return report;
    };
    let main = main_language(
        input.language,
        detail.segments.iter().map(|s| s.text.as_str()),
    );
    report.main_language.clone_from(&main);

    // 1) Start-of-meeting noise.
    let segs = qsegments(db, &detail);
    let plain: Vec<QSegment> = segs.iter().map(|(s, _)| s.clone()).collect();
    report.hidden_segments = hide_early_noise(&plain, &main);
    if !report.hidden_segments.is_empty() {
        if let Err(e) = db.hide_meeting_segments(&report.hidden_segments) {
            report.errors.push(format!("hide: {e}"));
        }
        tracing::info!(meeting_id = id, hidden = ?report.hidden_segments, "postcall: hid start-of-meeting noise");
    }

    // 2) Split at interjections.
    let visible: Vec<QSegment> = plain
        .into_iter()
        .filter(|s| !report.hidden_segments.contains(&s.id))
        .collect();
    for (seg_id, pieces) in split_at_interjections(&visible) {
        let rows: Vec<core_context::SegmentPiece> = pieces
            .iter()
            .map(|p| {
                (
                    p.start_ms,
                    p.end_ms,
                    p.text.clone(),
                    serde_json::to_string(&p.words).ok(),
                )
            })
            .collect();
        match db.split_meeting_segment(seg_id, &rows) {
            Ok(_) => report.split_segments += 1,
            Err(e) => report.errors.push(format!("split {seg_id}: {e}")),
        }
    }

    // 3) Re-decode suspect segments.
    let Ok(Some(detail)) = db.meeting_detail(id) else {
        return report;
    };
    let segs = qsegments(db, &detail);
    let mut suspects: Vec<(QSegment, &'static str)> = Vec::new();
    for (s, ch) in &segs {
        if let Some(reason) = suspect_reason(&s.text, mean_logprob(&s.words), &main) {
            tracing::info!(
                meeting_id = id,
                segment_id = s.id,
                ?reason,
                "postcall: suspect segment"
            );
            if reason != SuspectReason::LowConfidence || s.words.len() < 5 {
                suspects.push((s.clone(), channel_of(&detail, s, ch.as_deref())));
            }
        }
    }
    report.suspects = suspects.len();
    if let (Some(rd), Some(audio)) = (redecoder, audio) {
        report.redecoder = Some(rd.name());
        let t = Instant::now();
        for (s, ch) in &suspects {
            let src = if *ch == "mic" {
                &audio.mic
            } else {
                &audio.remote
            };
            let a = ((s.start_ms.max(0) as usize) * 16).saturating_sub(REDECODE_PAD);
            let b = ((s.end_ms.max(0) as usize) * 16 + REDECODE_PAD).min(src.len());
            if a >= b {
                continue;
            }
            match rd.redecode(&src[a..b], &main).await {
                Ok(text) => {
                    let text = core_context::clean_fillers(text.trim());
                    if accept_redecode(&s.text, &text, &main) {
                        match db.apply_meeting_correction(id, s.id, &s.text, &text, "redecode") {
                            Ok(Some(_)) => report.redecoded += 1,
                            Ok(None) => {}
                            Err(e) => report.errors.push(format!("redecode store: {e}")),
                        }
                    }
                    tracing::info!(
                        meeting_id = id,
                        segment_id = s.id,
                        accepted = accept_redecode(&s.text, &text, &main),
                        "postcall: re-decoded suspect segment"
                    );
                }
                Err(e) => report.errors.push(format!("redecode {}: {e}", s.id)),
            }
        }
        report.redecode_ms = t.elapsed().as_millis() as u64;
    }

    // 4) Dictionary pass.
    if input.dictionary_pass && !input.dictionary.is_empty() {
        let Ok(Some(detail)) = db.meeting_detail(id) else {
            return report;
        };
        let matcher = PhoneticMatcher::new();
        for s in &detail.segments {
            for (old, new) in
                dictionary_replacements(&s.text, input.dictionary, &matcher, &common_word)
            {
                if let Ok(Some(_)) = db.apply_meeting_correction(id, s.id, &old, &new, "dictionary")
                {
                    report.dictionary_fixes += 1;
                }
            }
        }
    }

    // 5) Guarded LLM pass.
    if let Some(llm) = corrector {
        report.llm = Some(llm.name());
        let t = Instant::now();
        let Ok(Some(detail)) = db.meeting_detail(id) else {
            return report;
        };
        let mut terms: Vec<String> = input.dictionary.iter().map(|e| e.term.clone()).collect();
        terms.extend(input.attendees.iter().cloned());
        let rows: Vec<(i64, String)> = detail
            .segments
            .iter()
            .map(|s| (s.id, s.text.clone()))
            .collect();
        for chunk in chunk_segments(&rows, input.llm_chunk_chars.max(400)) {
            report.llm_chunks += 1;
            let user =
                correction_user_message(&detail.meeting.title, input.attendees, &terms, &chunk);
            let raw = match llm.correct(quality::CORRECTION_SYSTEM_PROMPT, &user).await {
                Ok(r) => r,
                Err(e) => {
                    report.llm_chunks_rejected += 1;
                    report.errors.push(format!("llm: {e}"));
                    continue;
                }
            };
            let texts: BTreeMap<i64, String> = chunk.iter().cloned().collect();
            let verdict = check_chunk(&raw, &texts, &terms);
            if let Some(why) = &verdict.chunk_rejected {
                report.llm_chunks_rejected += 1;
                if *why == Rejection::Loop {
                    report.llm_loops += 1;
                }
                tracing::info!(meeting_id = id, reason = ?why, "postcall: LLM chunk rejected");
                continue;
            }
            for (_, why) in &verdict.rejected {
                *report.llm_rejected.entry(format!("{why:?}")).or_insert(0) += 1;
            }
            for r in &verdict.accepted {
                if let Ok(Some(_)) = db.apply_meeting_correction(id, r.id, &r.old, &r.new, "llm") {
                    report.llm_accepted += 1;
                }
            }
        }
        report.llm_ms = t.elapsed().as_millis() as u64;
    }
    report.total_ms = started.elapsed().as_millis() as u64;
    tracing::info!(
        meeting_id = id,
        main_language = %report.main_language,
        hidden = report.hidden_segments.len(),
        splits = report.split_segments,
        suspects = report.suspects,
        redecoded = report.redecoded,
        dictionary_fixes = report.dictionary_fixes,
        llm_accepted = report.llm_accepted,
        llm_chunks_rejected = report.llm_chunks_rejected,
        llm_loops = report.llm_loops,
        total_ms = report.total_ms,
        "postcall: transcript improved"
    );
    report
}

/// Whisper Large v3 Turbo with the language forced. Never downloads.
pub struct WhisperRedecoder<'a>(pub &'a core_voice::LocalWhisperTurboStt);

#[async_trait]
impl Redecoder for WhisperRedecoder<'_> {
    fn name(&self) -> String {
        "whisper-large-v3-turbo-int8".into()
    }
    async fn redecode(&self, samples_16k: &[f32], language: &str) -> Result<String, String> {
        if !self.0.is_installed() {
            return Err("Whisper Large v3 Turbo is not installed".into());
        }
        let req = core_voice::SttRequest {
            language_hint: Some(language.to_owned()),
            hotwords: Vec::new(),
        };
        self.0
            .transcribe_16khz_with_diagnostics(samples_16k, &req)
            .await
            .map(|(r, _)| r.text)
            .map_err(|e| e.to_string())
    }
}

/// The bundled local LLM (llama.cpp). Only the local runtime is allowed here:
/// transcript text never goes to a cloud provider.
pub struct LocalCorrector {
    pub engine: std::sync::Arc<core_voice::LocalLlmEngine>,
    pub tier: core_voice::LocalLlmTier,
}

#[async_trait]
impl Corrector for LocalCorrector {
    fn name(&self) -> String {
        format!("{:?}", self.tier)
    }
    async fn correct(&self, system: &str, user: &str) -> Result<String, String> {
        let req = core_voice::LlmRequest {
            task: core_voice::LlmTask::TranscriptCorrection,
            system_prompt: system.to_owned(),
            user_text: user.to_owned(),
        };
        self.engine
            .complete(self.tier, &req)
            .await
            .map(|r| r.text)
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_context::MeetingMode;

    struct FakeWhisper;
    #[async_trait]
    impl Redecoder for FakeWhisper {
        fn name(&self) -> String {
            "fake".into()
        }
        async fn redecode(&self, _s: &[f32], lang: &str) -> Result<String, String> {
            assert_eq!(lang, "nl");
            Ok("ik weet het niet".into())
        }
    }

    struct FakeLlm(&'static str);
    #[async_trait]
    impl Corrector for FakeLlm {
        fn name(&self) -> String {
            "fake-llm".into()
        }
        async fn correct(&self, _s: &str, _u: &str) -> Result<String, String> {
            Ok(self.0.into())
        }
    }

    fn entry(term: &str) -> DictionaryEntry {
        DictionaryEntry {
            id: 0,
            term: term.into(),
            misspelling: None,
            phonetic_key: String::new(),
            pinned: false,
            uses: 0,
        }
    }

    #[tokio::test]
    async fn full_pass_on_a_small_meeting() {
        let db = ContextDatabase::open_in_memory().expect("db");
        let m = db
            .create_meeting("Splunk ATR", MeetingMode::OnlineCall, Some("Teams"))
            .expect("m");
        let you = db
            .add_meeting_speaker(m, "You", true, None, None)
            .expect("you");
        let s1 = db
            .add_meeting_speaker(m, "Speaker 1", false, None, None)
            .expect("s1");
        let ins = |sp, a, b, t: &str, ch| {
            db.insert_meeting_segment_detailed(m, Some(sp), a, b, t, Some(ch), None)
                .expect("seg")
                .id
        };
        let noise = ins(s1, 0, 1_800, "quiero hary human", "remote");
        ins(
            s1,
            6_000,
            9_000,
            "dat zit in de plunkdata van de ITR",
            "remote",
        );
        let english = ins(you, 10_000, 11_000, "I don't", "mic");
        ins(
            you,
            12_000,
            14_000,
            "ja dat klopt, kijk even in Splunk",
            "mic",
        );
        let audio = ChannelAudio {
            mic: vec![0.0; 16_000 * 20],
            remote: vec![0.0; 16_000 * 20],
        };
        let dict = vec![entry("Splunk"), entry("ATR")];
        let input = PostCallInput {
            meeting_id: m,
            language: None,
            dictionary: &dict,
            attendees: &["Emiel".into()],
            dictionary_pass: true,
            llm_chunk_chars: 1_500,
        };
        let llm = FakeLlm(r#"{"replacements":[{"id":2,"old":"ITR","new":"ATR"}]}"#);
        let r = improve_transcript(&db, &input, Some(&audio), Some(&FakeWhisper), Some(&llm)).await;
        assert_eq!(r.main_language, "nl");
        assert_eq!(r.hidden_segments, vec![noise]);
        assert_eq!(r.redecoded, 1);
        assert_eq!(r.dictionary_fixes, 1);
        assert_eq!(r.llm_accepted, 1);
        let d = db.meeting_detail(m).expect("d").expect("some");
        let texts: Vec<&str> = d.segments.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "dat zit in de Splunkdata van de ATR",
                "ik weet het niet",
                "ja dat klopt, kijk even in Splunk"
            ]
        );
        assert!(
            d.corrections
                .iter()
                .any(|c| c.segment_id == english && c.source == "redecode")
        );
        assert_eq!(d.corrections.len(), 3);
    }

    #[tokio::test]
    async fn looping_llm_changes_nothing() {
        let db = ContextDatabase::open_in_memory().expect("db");
        let m = db
            .create_meeting("t", MeetingMode::OnlineCall, None)
            .expect("m");
        let you = db
            .add_meeting_speaker(m, "You", true, None, None)
            .expect("you");
        db.insert_meeting_segment_detailed(
            m,
            Some(you),
            9_000,
            10_000,
            "de leen is leeg",
            Some("mic"),
            None,
        )
        .expect("seg");
        let input = PostCallInput {
            meeting_id: m,
            language: Some("nl"),
            dictionary: &[],
            attendees: &[],
            dictionary_pass: true,
            llm_chunk_chars: 1_500,
        };
        let llm =
            FakeLlm("de lane de lane de lane de lane de lane de lane de lane de lane de lane");
        let r = improve_transcript(&db, &input, None, None, Some(&llm)).await;
        assert_eq!(r.llm_loops, 1);
        assert_eq!(r.llm_accepted, 0);
        let d = db.meeting_detail(m).expect("d").expect("some");
        assert_eq!(d.segments[0].text, "de leen is leeg");
    }
}
