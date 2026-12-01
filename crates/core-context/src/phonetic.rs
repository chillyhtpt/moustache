//! Phonetic + fuzzy replacement pass (Double Metaphone + Jaro-Winkler)
//! with 1..3-word n-gram sliding windows and common-word frequency guards.

use rphonetic::{DoubleMetaphone, Encoder};
use strsim::jaro_winkler;

use crate::DictionaryEntry;

const MIN_JARO_WINKLER: f64 = 0.85;

pub fn is_common_english_word(word: &str) -> bool {
    matches!(
        word.trim().to_ascii_lowercase().as_str(),
        "the"
            | "and"
            | "for"
            | "are"
            | "but"
            | "not"
            | "you"
            | "all"
            | "can"
            | "had"
            | "her"
            | "was"
            | "one"
            | "our"
            | "out"
            | "day"
            | "get"
            | "has"
            | "him"
            | "his"
            | "how"
            | "man"
            | "new"
            | "now"
            | "old"
            | "see"
            | "two"
            | "way"
            | "who"
            | "boy"
            | "did"
            | "its"
            | "let"
            | "put"
            | "say"
            | "she"
            | "too"
            | "use"
            | "that"
            | "with"
            | "have"
            | "this"
            | "will"
            | "your"
            | "from"
            | "they"
            | "know"
            | "want"
            | "been"
            | "good"
            | "much"
            | "some"
            | "time"
            | "very"
            | "when"
            | "come"
            | "here"
            | "just"
            | "like"
            | "long"
            | "make"
            | "many"
            | "over"
            | "such"
            | "take"
            | "than"
            | "them"
            | "well"
            | "were"
            | "what"
            | "base"
            | "super"
            | "berry"
            | "cloud"
            | "code"
            | "flow"
            | "note"
            | "sync"
            | "on"
            | "in"
            | "at"
            | "to"
            | "of"
    )
}

pub struct PhoneticMatcher {
    encoder: DoubleMetaphone,
}

impl Default for PhoneticMatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl PhoneticMatcher {
    pub fn new() -> Self {
        Self {
            encoder: DoubleMetaphone::default(),
        }
    }

    pub fn primary_code(&self, word: &str) -> String {
        let norm = word.replace([' ', '-'], "");
        self.encoder.encode(&norm)
    }

    pub fn matches_candidate(
        &self,
        spoken_phrase: &str,
        target_term: &str,
        is_common_word: impl Fn(&str) -> bool,
    ) -> bool {
        let spoken = spoken_phrase.trim();
        if spoken.is_empty() {
            return false;
        }
        // Protect single common English prose words unless the phrase contains multiple words.
        if !spoken.contains(' ') && is_common_word(spoken) {
            return false;
        }
        let spoken_norm = spoken.replace([' ', '-'], "").to_lowercase();
        let target_norm = target_term.replace([' ', '-'], "").to_lowercase();
        if spoken_norm == target_norm {
            return spoken != target_term;
        }
        if self.encoder.encode(&spoken_norm) == self.encoder.encode(&target_norm) {
            return jaro_winkler(&spoken_norm, &target_norm) >= 0.72;
        }
        jaro_winkler(&spoken_norm, &target_norm) >= MIN_JARO_WINKLER
    }
}

/// Applies Stage 2 accuracy passes:
/// 1) Exact case-insensitive misspelling / casing replacement
/// 2) 1..3-word n-gram phonetic/fuzzy replacement against dictionary entries
pub fn apply_dictionary_and_phonetic_passes(
    text: &str,
    entries: &[DictionaryEntry],
    matcher: &PhoneticMatcher,
) -> String {
    if text.trim().is_empty() || entries.is_empty() {
        return text.to_owned();
    }

    let mut current = text.to_owned();
    // Pass 1: exact misspelling overrides (longest first so multi-word triggers win).
    let mut exact: Vec<&DictionaryEntry> = entries
        .iter()
        .filter(|e| e.misspelling.as_deref().is_some_and(|m| !m.is_empty()))
        .collect();
    exact.sort_by_key(|e| std::cmp::Reverse(e.misspelling.as_deref().map_or(0, str::len)));
    for entry in exact {
        if let Some(miss) = entry.misspelling.as_deref() {
            current = replace_case_insensitive_whole_phrase(&current, miss, &entry.term);
        }
    }

    // Pass 2: 3..=1 word n-gram phonetic matching across whitespace tokens.
    let tokens: Vec<&str> = current.split_whitespace().collect();
    if tokens.is_empty() {
        return current;
    }
    let mut out_tokens: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let mut matched_span: Option<(usize, String)> = None;
        for width in (1..=3).rev() {
            if i + width > tokens.len() {
                continue;
            }
            if width > 1 {
                let first_core = strip_punct(tokens[i]).1;
                let last_core = strip_punct(tokens[i + width - 1]).1;
                if is_stopword(first_core) || is_stopword(last_core) {
                    continue;
                }
            }
            let raw_window = tokens[i..i + width].join(" ");
            let (lead, core, trail) = strip_punct(&raw_window);
            if core.is_empty() {
                continue;
            }
            if let Some(entry) = entries
                .iter()
                .find(|entry| matcher.matches_candidate(core, &entry.term, is_common_english_word))
            {
                matched_span = Some((width, format!("{lead}{}{trail}", entry.term)));
                break;
            }
        }
        if let Some((used, rep)) = matched_span {
            out_tokens.push(rep);
            i += used;
        } else {
            out_tokens.push(tokens[i].to_owned());
            i += 1;
        }
    }
    out_tokens.join(" ")
}

fn is_stopword(word: &str) -> bool {
    matches!(
        word.trim().to_ascii_lowercase().as_str(),
        "a" | "an"
            | "the"
            | "in"
            | "on"
            | "at"
            | "to"
            | "of"
            | "for"
            | "and"
            | "or"
            | "with"
            | "by"
    )
}

fn strip_punct(s: &str) -> (&str, &str, &str) {
    let start = s
        .char_indices()
        .find(|(_, c)| c.is_alphanumeric())
        .map_or(s.len(), |(idx, _)| idx);
    let end = s
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map_or(start, |(idx, c)| idx + c.len_utf8());
    (&s[..start], &s[start..end], &s[end..])
}

fn replace_case_insensitive_whole_phrase(
    haystack: &str,
    needle: &str,
    replacement: &str,
) -> String {
    let lower_hay = haystack.to_lowercase();
    let lower_ndl = needle.to_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut pos = 0;
    while let Some(rel) = lower_hay[pos..].find(&lower_ndl) {
        let start = pos + rel;
        let end = start + lower_ndl.len();
        let before_ok = start == 0
            || !haystack[..start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let after_ok = end == haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
        if before_ok && after_ok {
            out.push_str(&haystack[pos..start]);
            out.push_str(replacement);
            pos = end;
        } else {
            out.push_str(&haystack[pos..end]);
            pos = end;
        }
    }
    out.push_str(&haystack[pos..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(term: &str, misspelling: Option<&str>) -> DictionaryEntry {
        DictionaryEntry {
            id: 1,
            term: term.into(),
            misspelling: misspelling.map(str::to_owned),
            phonetic_key: String::new(),
            pinned: true,
            uses: 1,
        }
    }

    #[test]
    fn matches_phonetic_product_name_while_protecting_common_words() {
        let matcher = PhoneticMatcher::new();
        assert!(matcher.matches_candidate("super base", "Supabase", is_common_english_word));
        assert!(!matcher.matches_candidate("berry", "Barry", is_common_english_word));

        let dict = vec![
            entry("Supabase", None),
            entry("Kubernetes", Some("cooper netties")),
            entry("Barry", None),
        ];
        let fixed = apply_dictionary_and_phonetic_passes(
            "We host berry jam and super base on cooper netties.",
            &dict,
            &matcher,
        );
        assert_eq!(fixed, "We host berry jam and Supabase on Kubernetes.");
    }
}
