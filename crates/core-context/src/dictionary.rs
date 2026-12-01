//! Custom dictionary entries and 1,000-term hotword ranking (removing the legacy 600-char cap).

use serde::{Deserialize, Serialize};
use specta::Type;

pub const MAX_PREBIAS_HOTWORDS: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryEntry {
    #[specta(type = f64)]
    pub id: i64,
    pub term: String,
    pub misspelling: Option<String>,
    pub phonetic_key: String,
    pub pinned: bool,
    #[specta(type = f64)]
    pub uses: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BiasTerm {
    pub term: String,
    pub weight: f32,
}

/// Ranks active app-rule boosts, pinned dictionary terms, and high-frequency entries
/// cleanly up to `MAX_PREBIAS_HOTWORDS` without mid-word truncation.
pub fn rank_hotwords(entries: &[DictionaryEntry], app_boost: &[String]) -> Vec<String> {
    let mut ranked: Vec<(i64, String)> = Vec::new();
    for term in app_boost {
        let trimmed = term.trim();
        if !trimmed.is_empty() {
            ranked.push((10_000, trimmed.to_owned()));
        }
    }
    for entry in entries {
        let score = if entry.pinned { 5_000 } else { 0 } + entry.uses;
        ranked.push((score, entry.term.clone()));
    }
    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut out: Vec<String> = Vec::with_capacity(MAX_PREBIAS_HOTWORDS.min(ranked.len()));
    for (_, term) in ranked {
        if out.len() >= MAX_PREBIAS_HOTWORDS {
            break;
        }
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(&term))
        {
            out.push(term);
        }
    }
    out
}
