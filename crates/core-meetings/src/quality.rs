//! Post-call transcript quality passes. Pure logic, no I/O, so every rule is unit-tested:
//!
//! - Word timings from the recognizer ([`words_from_tokens`]).
//! - Text language check and suspect segments for a re-decode ([`detect_language`],
//!   [`suspect_reason`]), early low-confidence drop ([`hide_early_noise`]).
//! - Segment order: split a long segment where another speaker cuts in
//!   ([`split_at_interjections`]) and display blocks that merge one speaker's
//!   segments only when nobody else talks in between ([`transcript_blocks`]).
//! - Speaker clean-up: tiny diarization clusters join the nearest large cluster
//!   ([`absorb_small_clusters`]), mic channel label rule ([`mic_is_you`]).
//! - Guarded LLM corrections: the model may only return a list of
//!   `(segment id, old text, new text)` replacements. Every replacement is
//!   checked in code ([`validate_replacement`]); a chunk with looping output is
//!   rejected whole ([`looks_like_loop`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};

pub use core_context::{TranscriptBlock, apply_replacement, find_phrase, transcript_blocks};
use serde::{Deserialize, Serialize};
use strsim::levenshtein;

/// One recognized word with absolute meeting times.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    pub start_ms: i64,
    pub end_ms: i64,
    /// Mean token log-probability of the word, when the recognizer reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logprob: Option<f32>,
}

/// Groups recognizer tokens into words. `starts_s` are token start times in
/// seconds relative to the decoded audio, `offset_ms` maps them to meeting time.
/// A token that starts with a space or `▁` starts a new word.
pub fn words_from_tokens(
    tokens: &[String],
    starts_s: &[f32],
    log_probs: Option<&[f32]>,
    offset_ms: i64,
    audio_end_ms: i64,
) -> Vec<Word> {
    let mut words: Vec<(String, i64, Vec<f32>)> = Vec::new();
    for (i, tok) in tokens.iter().enumerate() {
        let Some(t) = starts_s.get(i) else { break };
        let at = offset_ms + (f64::from(*t) * 1000.0).round() as i64;
        let lp = log_probs.and_then(|p| p.get(i)).copied();
        let new_word = tok.starts_with(' ') || tok.starts_with('▁') || words.is_empty();
        let clean = tok.trim_start_matches([' ', '▁']);
        if new_word {
            if clean.is_empty() && !words.is_empty() {
                continue;
            }
            words.push((clean.to_owned(), at, lp.into_iter().collect()));
        } else if let Some(last) = words.last_mut() {
            last.0.push_str(clean);
            last.2.extend(lp);
        }
    }
    let n = words.len();
    let starts: Vec<i64> = words.iter().map(|w| w.1).collect();
    words
        .into_iter()
        .enumerate()
        .filter(|(_, w)| !w.0.is_empty())
        .map(|(i, (text, start_ms, lps))| Word {
            text,
            start_ms,
            end_ms: if i + 1 < n {
                starts[i + 1]
            } else {
                audio_end_ms.max(start_ms)
            },
            logprob: (!lps.is_empty()).then(|| lps.iter().sum::<f32>() / lps.len() as f32),
        })
        .collect()
}

/// Mean log-probability over the words that report one.
pub fn mean_logprob(words: &[Word]) -> Option<f32> {
    let v: Vec<f32> = words.iter().filter_map(|w| w.logprob).collect();
    (!v.is_empty()).then(|| v.iter().sum::<f32>() / v.len() as f32)
}

/* Language check */

/// Function words that occur in one language only (words shared between the
/// languages, such as "in", "is", "we", "de", "en", "no", are left out).
const NL_WORDS: &[&str] = &[
    "het",
    "een",
    "dat",
    "die",
    "niet",
    "ik",
    "je",
    "jij",
    "ze",
    "zijn",
    "van",
    "op",
    "met",
    "voor",
    "naar",
    "maar",
    "ook",
    "nog",
    "wel",
    "dan",
    "als",
    "er",
    "om",
    "te",
    "wat",
    "hoe",
    "waar",
    "kan",
    "moet",
    "gaat",
    "heb",
    "hebt",
    "heeft",
    "ja",
    "nee",
    "dus",
    "toch",
    "even",
    "gewoon",
    "eigenlijk",
    "zit",
    "deze",
    "dit",
    "daar",
    "hier",
    "zo",
    "nu",
    "al",
    "kunnen",
    "wordt",
    "worden",
    "mij",
    "mijn",
    "jouw",
    "hij",
    "zij",
    "ons",
    "onze",
    "hun",
    "bij",
    "uit",
    "tot",
    "over",
    "door",
    "geen",
    "iets",
    "alles",
    "oké",
    "goed",
    "zeg",
    "zeggen",
    "weet",
    "denk",
    "kijk",
    "klopt",
    "inderdaad",
    "precies",
    "heel",
    "veel",
    "wij",
    "jullie",
    "of",
    "nou",
    "hè",
    "toen",
    "zou",
    "zal",
    "wil",
    "mee",
    "aan",
    "na",
    "geval",
    "ben",
    "bent",
    "was",
    "waren",
    "komt",
    "komen",
    "doen",
    "doet",
    "ga",
    "zien",
    "zie",
];
const EN_WORDS: &[&str] = &[
    "the",
    "a",
    "and",
    "are",
    "that",
    "this",
    "it",
    "i",
    "you",
    "they",
    "not",
    "with",
    "for",
    "but",
    "also",
    "well",
    "then",
    "what",
    "how",
    "where",
    "can",
    "must",
    "going",
    "have",
    "has",
    "yes",
    "so",
    "just",
    "actually",
    "there",
    "now",
    "don't",
    "do",
    "does",
    "be",
    "were",
    "my",
    "your",
    "he",
    "she",
    "our",
    "their",
    "at",
    "from",
    "by",
    "about",
    "all",
    "some",
    "interesting",
    "think",
    "know",
    "right",
    "okay",
    "yeah",
    "really",
    "would",
    "could",
    "should",
    "very",
    "because",
    "it's",
    "i'm",
    "that's",
    "there's",
    "of",
    "to",
];
const ES_WORDS: &[&str] = &[
    "que", "quiero", "el", "la", "los", "las", "y", "es", "un", "una", "por", "para", "con", "sí",
    "pero", "yo", "tu", "muy", "hola", "bueno", "pues", "esto", "eso",
];
const DE_WORDS: &[&str] = &[
    "ich", "nicht", "und", "ist", "das", "der", "die", "sie", "wir", "auch", "noch", "aber", "mit",
    "für", "auf", "doch", "sehr", "jetzt",
];

/// Language hits per language code for a text.
pub fn language_hits(text: &str) -> BTreeMap<&'static str, usize> {
    let mut hits = BTreeMap::new();
    for raw in text.split_whitespace() {
        let w = raw
            .trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’')
            .replace('’', "'")
            .to_lowercase();
        if w.is_empty() {
            continue;
        }
        for (code, list) in [
            ("nl", NL_WORDS),
            ("en", EN_WORDS),
            ("es", ES_WORDS),
            ("de", DE_WORDS),
        ] {
            if list.contains(&w.as_str()) {
                *hits.entry(code).or_insert(0) += 1;
            }
        }
    }
    // Words in two lists ("die" nl/de, "was" nl/en) count for neither alone when
    // both lists hit only through them; keep the simple sum, the decision below
    // needs a clear majority anyway.
    hits
}

/// The language a text is most likely in, or `None` when no clear evidence.
pub fn detect_language(text: &str) -> Option<&'static str> {
    let hits = language_hits(text);
    let mut v: Vec<(&'static str, usize)> = hits.into_iter().collect();
    v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    match v.as_slice() {
        [] => None,
        [(code, _)] => Some(*code),
        [(code, a), (_, b), ..] if a > b => Some(*code),
        _ => None,
    }
}

/// Main language of a meeting: the fixed setting, or the language with most hits.
pub fn main_language<'a>(fixed: Option<&str>, texts: impl Iterator<Item = &'a str>) -> String {
    if let Some(code) = fixed.filter(|c| !c.is_empty() && *c != "auto") {
        return code.split(['-', '_']).next().unwrap_or(code).to_lowercase();
    }
    let mut total: BTreeMap<&'static str, usize> = BTreeMap::new();
    for t in texts {
        for (k, n) in language_hits(t) {
            *total.entry(k).or_insert(0) += n;
        }
    }
    total
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map_or_else(|| "nl".to_owned(), |(k, _)| k.to_owned())
}

/// Below this mean token log-probability a segment counts as low confidence.
pub const LOW_CONFIDENCE_LOGPROB: f32 = -1.0;
/// Below this a segment at the start of the meeting is hidden.
pub const VERY_LOW_CONFIDENCE_LOGPROB: f32 = -1.6;
/// Segments that start before this are checked by [`hide_early_noise`].
pub const EARLY_WINDOW_MS: i64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuspectReason {
    /// Fewer than 5 words in another language than the meeting.
    ShortForeign,
    /// Main-language words mixed with a strong share of another language.
    MixedLanguage,
    /// The recognizer reports low confidence.
    LowConfidence,
}

/// Why a segment should be decoded again with the language forced, if at all.
/// A long segment fully in another language is NOT suspect: the speaker most
/// likely really spoke that language, and a forced re-decode would translate it.
pub fn suspect_reason(text: &str, logprob: Option<f32>, main: &str) -> Option<SuspectReason> {
    let words = text.split_whitespace().count();
    if words == 0 {
        return None;
    }
    let hits = language_hits(text);
    let main_hits = hits.get(main).copied().unwrap_or(0);
    let foreign_hits: usize = hits
        .iter()
        .filter(|(k, _)| **k != main)
        .map(|(_, n)| *n)
        .sum();
    let lang = detect_language(text);
    if words < 5 && lang.is_some_and(|l| l != main) {
        return Some(SuspectReason::ShortForeign);
    }
    if main_hits > 0 && foreign_hits * 5 >= (main_hits + foreign_hits) * 2 {
        return Some(SuspectReason::MixedLanguage);
    }
    if logprob.is_some_and(|lp| lp < LOW_CONFIDENCE_LOGPROB) {
        return Some(SuspectReason::LowConfidence);
    }
    None
}

/// A re-decoded text replaces the live text only when it has fewer
/// foreign-language hits than before and is not empty.
pub fn accept_redecode(old: &str, new: &str, main: &str) -> bool {
    if new.trim().is_empty() || new.trim() == old.trim() {
        return false;
    }
    let foreign = |t: &str| -> usize {
        language_hits(t)
            .iter()
            .filter(|(k, _)| **k != main)
            .map(|(_, n)| *n)
            .sum()
    };
    foreign(new) < foreign(old) || (foreign(new) == foreign(old) && foreign(old) == 0)
}

/// Segment view used by the ordering and noise passes.
#[derive(Debug, Clone, PartialEq)]
pub struct QSegment {
    pub id: i64,
    pub speaker_id: Option<i64>,
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    pub words: Vec<Word>,
}

/// Ids of segments to hide: in the first seconds, short, and either very low
/// confidence or not in the meeting language (join tones, line noise).
pub fn hide_early_noise(segments: &[QSegment], main: &str) -> Vec<i64> {
    segments
        .iter()
        .filter(|s| s.start_ms < EARLY_WINDOW_MS)
        .filter(|s| s.text.split_whitespace().count() < 5)
        .filter(|s| {
            let lp = mean_logprob(&s.words);
            lp.is_some_and(|v| v < VERY_LOW_CONFIDENCE_LOGPROB)
                || detect_language(&s.text).is_some_and(|l| l != main)
        })
        .map(|s| s.id)
        .collect()
}

/* Ordering */

/// A piece of a split segment.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
    pub words: Vec<Word>,
}

/// Another speaker must start at least this far inside a segment to split it.
const MIN_SPLIT_MARGIN_MS: i64 = 300;

/// Splits segments that another speaker cuts into, at the word nearest to the
/// moment the other speaker starts. Returns `(segment id, pieces)` for every
/// segment that splits. Segments without word timings stay whole.
pub fn split_at_interjections(segments: &[QSegment]) -> Vec<(i64, Vec<Piece>)> {
    let mut out = Vec::new();
    for seg in segments.iter().filter(|s| s.words.len() >= 2) {
        let mut cuts: BTreeSet<i64> = BTreeSet::new();
        for other in segments {
            if other.id == seg.id || other.speaker_id == seg.speaker_id {
                continue;
            }
            if other.start_ms > seg.start_ms + MIN_SPLIT_MARGIN_MS
                && other.start_ms < seg.end_ms - MIN_SPLIT_MARGIN_MS
            {
                cuts.insert(other.start_ms);
            }
        }
        if cuts.is_empty() {
            continue;
        }
        // Word index where each piece starts.
        let mut starts: BTreeSet<usize> = BTreeSet::new();
        for cut in &cuts {
            if let Some(idx) = seg.words.iter().position(|w| w.start_ms >= *cut)
                && idx > 0
            {
                starts.insert(idx);
            }
        }
        if starts.is_empty() {
            continue;
        }
        let mut bounds: Vec<usize> = vec![0];
        bounds.extend(starts);
        bounds.push(seg.words.len());
        let pieces: Vec<Piece> = bounds
            .windows(2)
            .filter(|w| w[0] < w[1])
            .map(|w| {
                let words = seg.words[w[0]..w[1]].to_vec();
                Piece {
                    start_ms: if w[0] == 0 {
                        seg.start_ms
                    } else {
                        words[0].start_ms
                    },
                    end_ms: if w[1] == seg.words.len() {
                        seg.end_ms
                    } else {
                        seg.words[w[1]].start_ms
                    },
                    text: words
                        .iter()
                        .map(|w| w.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" "),
                    words,
                }
            })
            .collect();
        if pieces.len() > 1 {
            out.push((seg.id, pieces));
        }
    }
    out
}

/* Speakers */

/// A diarization cluster with less speech than this joins a larger cluster.
pub const MIN_CLUSTER_SPEECH_S: f32 = 3.0;

/// Maps every small cluster (< `min_speech_s` of speech) to the nearest large
/// cluster: the most similar voiceprint when `similarity` gives one, else the
/// large cluster with the closest turn in time. Returns small -> large.
pub fn absorb_small_clusters(
    turns: &[(f32, f32, i32)],
    min_speech_s: f32,
    similarity: impl Fn(i32, i32) -> Option<f32>,
) -> HashMap<i32, i32> {
    let mut speech: BTreeMap<i32, f32> = BTreeMap::new();
    for (a, b, c) in turns {
        *speech.entry(*c).or_insert(0.0) += (b - a).max(0.0);
    }
    let large: Vec<i32> = speech
        .iter()
        .filter(|(_, s)| **s >= min_speech_s)
        .map(|(c, _)| *c)
        .collect();
    let mut map = HashMap::new();
    if large.is_empty() {
        return map;
    }
    for (small, _) in speech.iter().filter(|(_, s)| **s < min_speech_s) {
        let by_voice = large
            .iter()
            .filter_map(|l| similarity(*small, *l).map(|s| (*l, s)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(l, _)| l);
        let target = by_voice.or_else(|| {
            let mine: Vec<(f32, f32)> = turns
                .iter()
                .filter(|t| t.2 == *small)
                .map(|t| (t.0, t.1))
                .collect();
            large
                .iter()
                .map(|l| {
                    let d = turns
                        .iter()
                        .filter(|t| t.2 == *l)
                        .flat_map(|t| {
                            mine.iter()
                                .map(move |m| (t.0 - m.1).max(m.0 - t.1).max(0.0))
                        })
                        .fold(f32::INFINITY, f32::min);
                    (*l, d)
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(l, _)| l)
        });
        if let Some(t) = target {
            map.insert(*small, t);
        }
    }
    map
}

/// Mic speech is "You" unless the voiceprint clearly belongs to someone else:
/// far from your enrolled voice AND a confident match with another enrolled voice.
pub const MIC_NOT_YOU_MAX_SELF_SIM: f32 = 0.25;
pub const MIC_OTHER_MIN_SIM: f32 = 0.6;

pub fn mic_is_you(self_sim: Option<f32>, best_other_sim: Option<f32>) -> bool {
    match (self_sim, best_other_sim) {
        (Some(s), Some(o)) => !(s < MIC_NOT_YOU_MAX_SELF_SIM && o >= MIC_OTHER_MIN_SIM),
        _ => true,
    }
}

/* Guarded LLM corrections */

/// One replacement the model proposes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replacement {
    pub id: i64,
    pub old: String,
    pub new: String,
}

#[derive(Debug, Deserialize)]
struct ReplacementList {
    replacements: Vec<Replacement>,
}

/// Why a chunk or a replacement was rejected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rejection {
    NotJson,
    Loop,
    UnknownSegment,
    OldTextNotFound,
    NoChange,
    TooManyWords,
    NotADictionaryTermOrSpellingFix,
    Duplicate,
}

/// Most words `old` or `new` may have.
pub const MAX_REPLACEMENT_WORDS: usize = 3;
/// Highest share of characters a spelling fix may change.
const MAX_SPELLING_EDIT_RATIO: f64 = 0.5;
/// Most replacements accepted per chunk.
pub const MAX_REPLACEMENTS_PER_CHUNK: usize = 20;

/// JSON schema the local runtime uses to constrain the model output.
pub fn replacement_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "replacements": {
                "type": "array",
                "maxItems": MAX_REPLACEMENTS_PER_CHUNK,
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {"type": "integer"},
                        "old": {"type": "string", "maxLength": 60},
                        "new": {"type": "string", "maxLength": 60}
                    },
                    "required": ["id", "old", "new"]
                }
            }
        },
        "required": ["replacements"]
    })
}

/// True when the raw model output repeats itself (a decoding loop).
pub fn looks_like_loop(raw: &str) -> bool {
    let toks: Vec<&str> = raw.split_whitespace().collect();
    // The same 3..=8 token sequence four times in a row.
    for n in 3..=8 {
        if toks.len() < n * 4 {
            continue;
        }
        for start in 0..=toks.len() - n * 4 {
            let a = &toks[start..start + n];
            if (1..4).all(|k| &toks[start + k * n..start + (k + 1) * n] == a) {
                return true;
            }
        }
    }
    // One long line repeated.
    let mut lines: HashMap<&str, usize> = HashMap::new();
    for l in raw.lines().map(str::trim).filter(|l| l.len() > 12) {
        let n = lines.entry(l).or_insert(0);
        *n += 1;
        if *n >= 4 {
            return true;
        }
    }
    false
}

/// Parses the model output into replacements. Free text is rejected.
pub fn parse_replacements(raw: &str) -> Result<Vec<Replacement>, Rejection> {
    if looks_like_loop(raw) {
        return Err(Rejection::Loop);
    }
    let trimmed = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let list: ReplacementList = serde_json::from_str(trimmed).map_err(|_| Rejection::NotJson)?;
    let mut seen = BTreeSet::new();
    let mut dups = 0;
    for r in &list.replacements {
        if !seen.insert((r.id, r.old.clone(), r.new.clone())) {
            dups += 1;
        }
    }
    if dups >= 3 {
        return Err(Rejection::Loop);
    }
    Ok(list.replacements)
}

fn word_count(s: &str) -> usize {
    s.split_whitespace().count()
}

fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect()
}

/// Checks one replacement against the segment text and the allowed terms
/// (dictionary terms and attendee names).
pub fn validate_replacement(
    r: &Replacement,
    segment_text: Option<&str>,
    terms: &[String],
) -> Result<(), Rejection> {
    let Some(text) = segment_text else {
        return Err(Rejection::UnknownSegment);
    };
    let old = r.old.trim();
    let new = r.new.trim();
    if old.is_empty() || find_phrase(text, old).is_none() {
        return Err(Rejection::OldTextNotFound);
    }
    if old == new || new.is_empty() {
        return Err(Rejection::NoChange);
    }
    if word_count(old) > MAX_REPLACEMENT_WORDS || word_count(new) > MAX_REPLACEMENT_WORDS {
        return Err(Rejection::TooManyWords);
    }
    let is_term = terms.iter().any(|t| {
        let t = t.trim();
        !t.is_empty() && find_phrase(&new.to_lowercase(), &t.to_lowercase()).is_some()
    });
    if is_term {
        // The term must replace something that sounds or looks related, not a random word.
        let a = fold(old);
        let b = fold(new);
        let dist = levenshtein(&a, &b) as f64;
        let len = a.chars().count().max(b.chars().count()).max(1) as f64;
        return if dist / len <= 0.75 {
            Ok(())
        } else {
            Err(Rejection::NotADictionaryTermOrSpellingFix)
        };
    }
    // Spelling fix: similar letters, about the same number of words.
    let a = fold(old);
    let b = fold(new);
    let dist = levenshtein(&a, &b) as f64;
    let len = a.chars().count().max(b.chars().count()).max(1) as f64;
    if dist / len <= MAX_SPELLING_EDIT_RATIO && word_count(old).abs_diff(word_count(new)) <= 1 {
        Ok(())
    } else {
        Err(Rejection::NotADictionaryTermOrSpellingFix)
    }
}

/// Outcome of checking the model output of one chunk.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChunkVerdict {
    pub accepted: Vec<Replacement>,
    pub rejected: Vec<(Replacement, Rejection)>,
    /// Set when the whole chunk was rejected.
    pub chunk_rejected: Option<Rejection>,
}

/// Parses and validates the raw model output of one chunk.
pub fn check_chunk(raw: &str, segments: &BTreeMap<i64, String>, terms: &[String]) -> ChunkVerdict {
    let list = match parse_replacements(raw) {
        Ok(l) => l,
        Err(e) => {
            return ChunkVerdict {
                chunk_rejected: Some(e),
                ..ChunkVerdict::default()
            };
        }
    };
    let mut v = ChunkVerdict::default();
    let mut used: BTreeSet<(i64, String)> = BTreeSet::new();
    for r in list.into_iter().take(MAX_REPLACEMENTS_PER_CHUNK) {
        if !used.insert((r.id, r.old.trim().to_owned())) {
            v.rejected.push((r, Rejection::Duplicate));
            continue;
        }
        match validate_replacement(&r, segments.get(&r.id).map(String::as_str), terms) {
            Ok(()) => v.accepted.push(Replacement {
                id: r.id,
                old: r.old.trim().to_owned(),
                new: r.new.trim().to_owned(),
            }),
            Err(e) => v.rejected.push((r, e)),
        }
    }
    v
}

/// System prompt of the correction pass.
pub const CORRECTION_SYSTEM_PROMPT: &str = "You correct speech-recognition errors in a meeting transcript. \
You get the meeting title, the attendee names, a dictionary of correct terms, and numbered transcript segments. \
Return only JSON: {\"replacements\":[{\"id\":<segment id>,\"old\":\"<exact text from that segment>\",\"new\":\"<corrected text>\"}]}. \
Rules: \
1. Only replace a word or a short phrase (at most 3 words). \
2. Only replace it with a dictionary term or attendee name that it was clearly mis-heard as, or with a clear spelling fix in the language of the segment. \
3. Never rewrite, shorten, summarize, translate or add text. If the speaker said English words, keep them. \
4. \"old\" must be copied exactly from the segment. \
5. If nothing needs a fix, return {\"replacements\":[]}.";

/// User message of one correction chunk.
pub fn correction_user_message(
    title: &str,
    attendees: &[String],
    terms: &[String],
    segments: &[(i64, String)],
) -> String {
    let segs: Vec<serde_json::Value> = segments
        .iter()
        .map(|(id, t)| serde_json::json!({"id": id, "text": t}))
        .collect();
    serde_json::json!({
        "title": title,
        "attendees": attendees,
        "dictionary": terms,
        "segments": segs,
    })
    .to_string()
}

/// Splits segments into chunks of at most `max_chars` of text.
pub fn chunk_segments(segments: &[(i64, String)], max_chars: usize) -> Vec<Vec<(i64, String)>> {
    let mut out: Vec<Vec<(i64, String)>> = Vec::new();
    let mut size = 0;
    for s in segments {
        if out.is_empty()
            || (size + s.1.len() > max_chars && !out.last().is_some_and(Vec::is_empty))
        {
            out.push(Vec::new());
            size = 0;
        }
        size += s.1.len();
        out.last_mut().expect("pushed").push(s.clone());
    }
    out
}

/* Dictionary import and suggestions */

/// Parses a dictionary file: one term per line, or CSV `term,misspelling`.
/// Lines starting with `#` and a `term` header are skipped. Duplicates are dropped.
pub fn parse_dictionary_import(content: &str) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    let mut seen = BTreeSet::new();
    for line in content.lines() {
        let line = line.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut cols = line
            .split([',', ';', '\t'])
            .map(|c| c.trim().trim_matches('"').trim());
        let term = cols.next().unwrap_or("").to_owned();
        let miss = cols.next().filter(|m| !m.is_empty()).map(str::to_owned);
        if term.is_empty() || term.eq_ignore_ascii_case("term") || term.chars().count() > 60 {
            continue;
        }
        if seen.insert(term.to_lowercase()) {
            out.push((term, miss));
        }
    }
    out
}

/// Term suggestions: attendee first names and surnames, plus capitalized words
/// or acronyms that occur at least `min_count` times in earlier transcripts
/// (not at the start of a sentence) and are not in the dictionary yet.
pub fn suggest_terms(
    attendees: &[String],
    transcripts: &[String],
    existing: &[String],
    min_count: usize,
) -> Vec<String> {
    let have: BTreeSet<String> = existing.iter().map(|e| e.to_lowercase()).collect();
    let mut out: Vec<String> = Vec::new();
    let push = |t: String, out: &mut Vec<String>| {
        if !have.contains(&t.to_lowercase()) && !out.iter().any(|o| o.eq_ignore_ascii_case(&t)) {
            out.push(t);
        }
    };
    for a in attendees {
        let name = a.split(['<', '(', '@']).next().unwrap_or(a).trim();
        let name = name.split(',').rev().collect::<Vec<_>>().join(" ");
        for part in name.split_whitespace() {
            let lower = part.to_lowercase();
            if part.chars().count() >= 2
                && part.chars().next().is_some_and(char::is_uppercase)
                && !["van", "de", "der", "den", "het", "ter", "ten"].contains(&lower.as_str())
            {
                push(
                    part.trim_matches(|c: char| !c.is_alphanumeric()).to_owned(),
                    &mut out,
                );
            }
        }
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for t in transcripts {
        let mut sentence_start = true;
        for raw in t.split_whitespace() {
            let w = raw.trim_matches(|c: char| !c.is_alphanumeric());
            let is_acronym = w.len() >= 2
                && w.len() <= 6
                && w.chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
                && w.chars().any(|c| c.is_ascii_uppercase());
            let is_cap = w.chars().next().is_some_and(char::is_uppercase) && w.chars().count() >= 3;
            if (is_acronym || (is_cap && !sentence_start)) && language_hits(w).is_empty() {
                *counts.entry(w.to_owned()).or_insert(0) += 1;
            }
            sentence_start = raw.ends_with(['.', '?', '!']);
        }
    }
    let mut ranked: Vec<(String, usize)> = counts
        .into_iter()
        .filter(|(_, n)| *n >= min_count)
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    for (w, _) in ranked.into_iter().take(50) {
        push(w, &mut out);
    }
    out
}

/* Benchmark metrics */

fn norm_words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// Word error rate of `hyp` against `reference` (both normalized: lower case, no punctuation).
pub fn word_error_rate(reference: &str, hyp: &str) -> f64 {
    let r = norm_words(reference);
    let h = norm_words(hyp);
    if r.is_empty() {
        return if h.is_empty() { 0.0 } else { 1.0 };
    }
    let mut prev: Vec<usize> = (0..=h.len()).collect();
    let mut cur = vec![0; h.len() + 1];
    for i in 1..=r.len() {
        cur[0] = i;
        for j in 1..=h.len() {
            let sub = prev[j - 1] + usize::from(r[i - 1] != h[j - 1]);
            cur[j] = sub.min(prev[j] + 1).min(cur[j - 1] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[h.len()] as f64 / r.len() as f64
}

/// Term errors: for each term, how many fewer whole-word occurrences the
/// hypothesis has than the reference (case-insensitive; a term glued into a
/// compound such as "Splunkdata" counts). Returns (term, reference count, hypothesis count).
pub fn term_counts(reference: &str, hyp: &str, terms: &[String]) -> Vec<(String, usize, usize)> {
    let count = |text: &str, term: &str| -> usize {
        let t = term.to_lowercase();
        text.split_whitespace()
            .map(|w| {
                w.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .filter(|w| {
                if t.contains(' ') {
                    false
                } else {
                    w == &t || (t.len() >= 4 && w.starts_with(&t))
                }
            })
            .count()
            + if t.contains(' ') {
                text.to_lowercase().matches(&t).count()
            } else {
                0
            }
    };
    terms
        .iter()
        .map(|t| (t.clone(), count(reference, t), count(hyp, t)))
        .collect()
}

/// Segments in English (or another language) inside a meeting in `main`:
/// short foreign segments and mixed segments, as the suspect rules see them.
pub fn language_switches(texts: &[String], main: &str) -> Vec<String> {
    texts
        .iter()
        .filter(|t| {
            matches!(
                suspect_reason(t, None, main),
                Some(SuspectReason::ShortForeign | SuspectReason::MixedLanguage)
            )
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(id: i64, sp: i64, a: i64, b: i64, words: &[(&str, i64)]) -> QSegment {
        let ws: Vec<Word> = words
            .iter()
            .enumerate()
            .map(|(i, (t, s))| Word {
                text: (*t).into(),
                start_ms: *s,
                end_ms: words.get(i + 1).map_or(b, |n| n.1),
                logprob: None,
            })
            .collect();
        QSegment {
            id,
            speaker_id: Some(sp),
            start_ms: a,
            end_ms: b,
            text: words.iter().map(|w| w.0).collect::<Vec<_>>().join(" "),
            words: ws,
        }
    }

    #[test]
    fn tokens_group_into_words_with_meeting_times() {
        let toks: Vec<String> = ["▁Sp", "lunk", "▁data", " is", "▁er"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let w = words_from_tokens(
            &toks,
            &[0.25, 0.4, 0.8, 1.2, 1.5],
            Some(&[-0.1, -0.3, -0.2, -2.0, -0.1]),
            10_000,
            12_000,
        );
        let texts: Vec<&str> = w.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["Splunk", "data", "is", "er"]);
        assert_eq!(w[0].start_ms, 10_250);
        assert_eq!(w[0].end_ms, 10_800);
        assert_eq!(w[3].end_ms, 12_000);
        assert!((w[0].logprob.expect("logprob") + 0.2).abs() < 1e-6);
    }

    #[test]
    fn language_check_flags_the_brief_examples() {
        assert_eq!(
            suspect_reason("quiero hary human", None, "nl"),
            Some(SuspectReason::ShortForeign)
        );
        assert_eq!(
            suspect_reason("I don't", None, "nl"),
            Some(SuspectReason::ShortForeign)
        );
        assert_eq!(
            suspect_reason("Yo, well there", None, "nl"),
            Some(SuspectReason::ShortForeign)
        );
        assert_eq!(
            suspect_reason(
                "Is interesting... ATRlogging zit in the splunkdata",
                None,
                "nl"
            ),
            Some(SuspectReason::MixedLanguage)
        );
        assert_eq!(
            suspect_reason("Ja, dat klopt, ik kijk even in Splunk.", None, "nl"),
            None
        );
        // Long English with no Dutch is left alone: the speaker really said it.
        assert_eq!(
            suspect_reason(
                "I think that the lane should be empty before we start the test",
                None,
                "nl"
            ),
            None
        );
        assert_eq!(
            suspect_reason("Snapchat", Some(-2.0), "nl"),
            Some(SuspectReason::LowConfidence)
        );
    }

    #[test]
    fn redecode_accepted_only_when_less_foreign() {
        assert!(accept_redecode("I don't", "ik niet", "nl"));
        assert!(!accept_redecode("ik kijk even", "I look", "nl"));
        assert!(!accept_redecode("toch", "", "nl"));
    }

    #[test]
    fn early_noise_is_hidden_but_real_speech_kept() {
        let segs = vec![
            q(
                1,
                1,
                0,
                1_800,
                &[("quiero", 100), ("hary", 600), ("human", 1_000)],
            ),
            q(2, 2, 2_500, 4_000, &[("Hoi", 2_600), ("Emiel", 3_000)]),
            q(3, 1, 9_000, 10_000, &[("I", 9_100), ("don't", 9_400)]),
        ];
        assert_eq!(hide_early_noise(&segs, "nl"), vec![1]);
    }

    #[test]
    fn interjection_splits_the_long_segment() {
        // Remote speaks 120-140 s; "Toch?" from the mic at 135 s; the answer follows.
        let remote = q(
            10,
            2,
            120_000,
            140_000,
            &[
                ("dus", 120_100),
                ("dat", 121_000),
                ("werkt", 125_000),
                ("ja", 135_600),
                ("precies", 136_000),
            ],
        );
        let mic = q(11, 1, 134_800, 135_400, &[("Toch?", 134_900)]);
        let splits = split_at_interjections(&[remote, mic]);
        assert_eq!(splits.len(), 1);
        let (id, pieces) = &splits[0];
        assert_eq!(*id, 10);
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[0].text, "dus dat werkt");
        assert_eq!(pieces[1].text, "ja precies");
        assert_eq!(pieces[1].start_ms, 135_600);
        // After the split, ordering by start puts "Toch?" before the answer.
        let mut rows = [
            (10, Some(2), pieces[0].start_ms, pieces[0].end_ms),
            (12, Some(2), pieces[1].start_ms, pieces[1].end_ms),
            (11, Some(1), 134_800, 135_400),
        ];
        rows.sort_by_key(|r| r.2);
        assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), [10, 11, 12]);
    }

    #[test]
    fn small_clusters_join_nearest_large_cluster() {
        // Cluster 0: 60 s. Cluster 5: 1.5 s at the end. Cluster 7: 2 s.
        let turns = vec![
            (0.0, 60.0, 0),
            (280.0, 281.5, 5),
            (100.0, 102.0, 7),
            (110.0, 150.0, 3),
        ];
        let m = absorb_small_clusters(&turns, MIN_CLUSTER_SPEECH_S, |_, _| None);
        assert_eq!(m.get(&5), Some(&3));
        assert_eq!(m.get(&7), Some(&3));
        assert!(!m.contains_key(&0));
        let m = absorb_small_clusters(&turns, MIN_CLUSTER_SPEECH_S, |s, l| {
            Some(if s == 5 && l == 0 { 0.9 } else { 0.1 })
        });
        assert_eq!(m.get(&5), Some(&0));
    }

    #[test]
    fn mic_stays_you_unless_clearly_someone_else() {
        assert!(mic_is_you(None, None));
        assert!(mic_is_you(Some(0.5), Some(0.9)));
        assert!(mic_is_you(Some(0.1), Some(0.4)));
        assert!(!mic_is_you(Some(0.1), Some(0.7)));
    }

    #[test]
    fn guards_accept_terms_and_spelling_only() {
        let terms: Vec<String> = ["Splunk", "lane", "ATR", "Emiel", "Nick"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        let segs: BTreeMap<i64, String> = [
            (1, "dat zit in de plunkdata van de ITR".to_owned()),
            (2, "Hoi Nik, en éu ook".to_owned()),
            (3, "Snapchat het niet helemaal".to_owned()),
        ]
        .into_iter()
        .collect();
        let raw = r#"{"replacements":[
            {"id":1,"old":"plunkdata","new":"Splunkdata"},
            {"id":1,"old":"ITR","new":"ATR"},
            {"id":2,"old":"Nik","new":"Nick"},
            {"id":2,"old":"Hoi Nik, en éu ook","new":"Hallo Nick en Emiel, goedemorgen allemaal"},
            {"id":3,"old":"Snapchat","new":"Snap ik"},
            {"id":3,"old":"helemaal","new":"compleet"},
            {"id":9,"old":"x","new":"y"},
            {"id":1,"old":"lane","new":"lane"}
        ]}"#;
        let v = check_chunk(raw, &segs, &terms);
        let ok: Vec<(&str, &str)> = v
            .accepted
            .iter()
            .map(|r| (r.old.as_str(), r.new.as_str()))
            .collect();
        assert_eq!(
            ok,
            [
                ("plunkdata", "Splunkdata"),
                ("ITR", "ATR"),
                ("Nik", "Nick"),
                ("Snapchat", "Snap ik")
            ]
        );
        let why: Vec<&Rejection> = v.rejected.iter().map(|(_, e)| e).collect();
        assert_eq!(
            why,
            [
                &Rejection::TooManyWords,
                &Rejection::NotADictionaryTermOrSpellingFix,
                &Rejection::UnknownSegment,
                &Rejection::OldTextNotFound
            ]
        );
    }

    #[test]
    fn guards_reject_translation_and_free_text() {
        let segs: BTreeMap<i64, String> = [(1, "I don't".to_owned())].into_iter().collect();
        let v = check_chunk(
            r#"{"replacements":[{"id":1,"old":"I don't","new":"ik niet"}]}"#,
            &segs,
            &[],
        );
        assert!(v.accepted.is_empty());
        let v = check_chunk("Here is the corrected transcript: ...", &segs, &[]);
        assert_eq!(v.chunk_rejected, Some(Rejection::NotJson));
    }

    #[test]
    fn loops_reject_the_chunk() {
        let looped = "de lane de lane de lane de lane de lane de lane de lane de lane";
        assert!(looks_like_loop(looped));
        let segs: BTreeMap<i64, String> = BTreeMap::new();
        assert_eq!(
            check_chunk(looped, &segs, &[]).chunk_rejected,
            Some(Rejection::Loop)
        );
        let dup = r#"{"replacements":[{"id":1,"old":"a","new":"b"},{"id":1,"old":"a","new":"b"},{"id":1,"old":"a","new":"b"},{"id":1,"old":"a","new":"b"}]}"#;
        assert_eq!(parse_replacements(dup), Err(Rejection::Loop));
        assert!(!looks_like_loop(r#"{"replacements":[]}"#));
    }

    #[test]
    fn dictionary_import_reads_text_and_csv() {
        let t = "\u{feff}term,misspelling\nSplunk\nlane;leen\n# comment\n\"Empty Tray Detection\",ETD\nsplunk\n\n";
        assert_eq!(
            parse_dictionary_import(t),
            vec![
                ("Splunk".to_owned(), None),
                ("lane".to_owned(), Some("leen".to_owned())),
                ("Empty Tray Detection".to_owned(), Some("ETD".to_owned())),
            ]
        );
    }

    #[test]
    fn suggestions_from_attendees_and_transcripts() {
        let s = suggest_terms(
            &[
                "Salm, Jari van der".into(),
                "Emiel Jansen <e.jansen@example.com>".into(),
            ],
            &["We kijken in Splunk. De ATR logt naar Splunk en de ATR ook.".into()],
            &["Jansen".into()],
            2,
        );
        assert_eq!(s, ["Jari", "Salm", "Emiel", "ATR", "Splunk"]);
    }

    #[test]
    fn metrics() {
        assert!((word_error_rate("de lane is leeg", "de leen is leeg") - 0.25).abs() < 1e-9);
        let c = term_counts(
            "Splunk data in Splunk, lane",
            "plunkdata in Splunkdata, leen",
            &["Splunk".into(), "lane".into()],
        );
        assert_eq!(c, vec![("Splunk".into(), 2, 1), ("lane".into(), 1, 0)]);
        assert_eq!(
            language_switches(&["I don't".into(), "ja dat klopt".into()], "nl"),
            vec!["I don't".to_owned()]
        );
    }

    #[test]
    fn chunks_respect_size() {
        let segs: Vec<(i64, String)> = (0..5).map(|i| (i, "x".repeat(40))).collect();
        let c = chunk_segments(&segs, 100);
        assert_eq!(c.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2, 1]);
    }
}
