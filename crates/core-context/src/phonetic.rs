//! Phonetic + fuzzy replacement pass (Double Metaphone + Jaro-Winkler)
//! with 1..3-word n-gram sliding windows and common-word frequency guards.

use rphonetic::{DoubleMetaphone, Encoder};
use strsim::jaro_winkler;

use crate::DictionaryEntry;

/// Spelling-only similarity needed when the sound codes differ.
const MIN_JARO_WINKLER: f64 = 0.85;
/// Spelling similarity needed when the sound codes agree.
const MIN_JARO_WINKLER_PHONETIC: f64 = 0.80;
/// Minimum shorter/longer length ratio for a spelling-only match.
const MIN_LEN_RATIO_SPELLING: f64 = 0.75;
/// Minimum shorter/longer length ratio for a sound-code match.
const MIN_LEN_RATIO_PHONETIC: f64 = 0.6;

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
    ) || COMMON_WORDS
        .binary_search(&word.trim().to_ascii_lowercase().as_str())
        .is_ok()
}

/// Extra common English words that a custom dictionary term must never replace.
/// Sorted for binary search.
const COMMON_WORDS: &[&str] = &[
    "about",
    "above",
    "across",
    "act",
    "add",
    "after",
    "again",
    "against",
    "age",
    "ago",
    "air",
    "all",
    "almost",
    "alone",
    "along",
    "already",
    "also",
    "always",
    "among",
    "amount",
    "answer",
    "any",
    "anyone",
    "anything",
    "area",
    "around",
    "ask",
    "away",
    "back",
    "bad",
    "bag",
    "ball",
    "bank",
    "bar",
    "bed",
    "before",
    "began",
    "begin",
    "behind",
    "being",
    "below",
    "best",
    "better",
    "between",
    "big",
    "bill",
    "bit",
    "black",
    "blue",
    "board",
    "body",
    "book",
    "both",
    "bottom",
    "box",
    "break",
    "bring",
    "brother",
    "brought",
    "build",
    "built",
    "business",
    "buy",
    "call",
    "came",
    "car",
    "card",
    "care",
    "carry",
    "case",
    "cause",
    "center",
    "change",
    "check",
    "child",
    "city",
    "class",
    "clear",
    "close",
    "cold",
    "color",
    "copy",
    "cost",
    "could",
    "country",
    "course",
    "cover",
    "cut",
    "dark",
    "data",
    "date",
    "dead",
    "deal",
    "dear",
    "decide",
    "deep",
    "desk",
    "did",
    "die",
    "different",
    "do",
    "does",
    "dog",
    "done",
    "door",
    "down",
    "draw",
    "drive",
    "drop",
    "during",
    "each",
    "early",
    "east",
    "easy",
    "eat",
    "edge",
    "else",
    "end",
    "enough",
    "even",
    "ever",
    "every",
    "eye",
    "face",
    "fact",
    "fail",
    "fall",
    "family",
    "far",
    "fast",
    "father",
    "feel",
    "feet",
    "few",
    "field",
    "file",
    "fill",
    "final",
    "find",
    "fine",
    "fire",
    "first",
    "fit",
    "five",
    "floor",
    "fly",
    "follow",
    "food",
    "foot",
    "force",
    "form",
    "four",
    "free",
    "friend",
    "front",
    "full",
    "fun",
    "game",
    "gave",
    "give",
    "glad",
    "go",
    "gone",
    "got",
    "great",
    "green",
    "ground",
    "group",
    "grow",
    "guess",
    "guy",
    "half",
    "hand",
    "hard",
    "head",
    "hear",
    "heard",
    "heart",
    "heat",
    "held",
    "help",
    "high",
    "hold",
    "home",
    "hope",
    "hot",
    "hour",
    "house",
    "idea",
    "if",
    "inside",
    "into",
    "issue",
    "it",
    "item",
    "job",
    "keep",
    "kept",
    "kind",
    "king",
    "land",
    "large",
    "last",
    "late",
    "later",
    "lead",
    "learn",
    "least",
    "leave",
    "left",
    "less",
    "letter",
    "level",
    "life",
    "light",
    "line",
    "list",
    "little",
    "live",
    "look",
    "lose",
    "lost",
    "lot",
    "love",
    "low",
    "made",
    "mail",
    "main",
    "man",
    "map",
    "mark",
    "matter",
    "may",
    "maybe",
    "mean",
    "meet",
    "mind",
    "mine",
    "miss",
    "money",
    "month",
    "more",
    "most",
    "mother",
    "move",
    "must",
    "name",
    "near",
    "need",
    "never",
    "next",
    "nice",
    "night",
    "nine",
    "no",
    "north",
    "note",
    "nothing",
    "number",
    "off",
    "often",
    "oil",
    "once",
    "only",
    "open",
    "order",
    "other",
    "own",
    "page",
    "paper",
    "part",
    "pass",
    "past",
    "pay",
    "people",
    "pick",
    "place",
    "plan",
    "play",
    "point",
    "power",
    "press",
    "price",
    "print",
    "put",
    "question",
    "quick",
    "quite",
    "race",
    "rain",
    "ran",
    "rate",
    "reach",
    "read",
    "ready",
    "real",
    "red",
    "rest",
    "ride",
    "right",
    "ring",
    "rise",
    "road",
    "rock",
    "room",
    "round",
    "row",
    "rule",
    "run",
    "safe",
    "said",
    "same",
    "save",
    "saw",
    "school",
    "sea",
    "seat",
    "second",
    "seem",
    "seen",
    "self",
    "sell",
    "send",
    "sense",
    "sent",
    "set",
    "seven",
    "shall",
    "share",
    "ship",
    "shop",
    "short",
    "should",
    "show",
    "shut",
    "sick",
    "side",
    "sign",
    "simple",
    "since",
    "sing",
    "sir",
    "sit",
    "site",
    "six",
    "size",
    "slow",
    "small",
    "so",
    "soft",
    "sold",
    "son",
    "soon",
    "sorry",
    "sort",
    "sound",
    "south",
    "speak",
    "stand",
    "start",
    "state",
    "stay",
    "step",
    "still",
    "stop",
    "story",
    "street",
    "strong",
    "study",
    "stuff",
    "sun",
    "sure",
    "table",
    "talk",
    "team",
    "tell",
    "ten",
    "test",
    "text",
    "then",
    "there",
    "these",
    "thing",
    "think",
    "third",
    "those",
    "though",
    "three",
    "through",
    "tie",
    "till",
    "today",
    "together",
    "told",
    "tonight",
    "took",
    "top",
    "total",
    "town",
    "tree",
    "tried",
    "true",
    "try",
    "turn",
    "under",
    "until",
    "up",
    "upon",
    "us",
    "very",
    "view",
    "voice",
    "walk",
    "wall",
    "watch",
    "water",
    "week",
    "west",
    "where",
    "which",
    "while",
    "white",
    "whole",
    "why",
    "wide",
    "wife",
    "win",
    "wind",
    "window",
    "wish",
    "without",
    "woman",
    "word",
    "work",
    "world",
    "would",
    "write",
    "wrong",
    "yard",
    "year",
    "yes",
    "yet",
    "young",
];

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
        // Words of very different length are never the same term ("side" vs "Snijders").
        let (a, b) = (spoken_norm.chars().count(), target_norm.chars().count());
        let len_ratio = a.min(b) as f64 / a.max(b).max(1) as f64;
        let similarity = jaro_winkler(&spoken_norm, &target_norm);
        if self.codes_overlap(&spoken_norm, &target_norm) {
            return len_ratio >= MIN_LEN_RATIO_PHONETIC && similarity >= MIN_JARO_WINKLER_PHONETIC;
        }
        len_ratio >= MIN_LEN_RATIO_SPELLING && similarity >= MIN_JARO_WINKLER
    }

    /// True when the primary or alternate Double Metaphone codes of both words agree.
    fn codes_overlap(&self, a: &str, b: &str) -> bool {
        let a_codes = [self.encoder.encode(a), self.encoder.encode_alternate(a)];
        let b_codes = [self.encoder.encode(b), self.encoder.encode_alternate(b)];
        a_codes
            .iter()
            .any(|x| !x.is_empty() && b_codes.iter().any(|y| x == y))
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

    #[test]
    fn common_words_never_become_dissimilar_dictionary_terms() {
        let matcher = PhoneticMatcher::new();
        let dict = vec![entry("Snijders", None)];
        for phrase in [
            "to the right side of the transcript",
            "on the side",
            "inside",
            "the site is down",
            "two sides of the story",
        ] {
            assert_eq!(
                apply_dictionary_and_phonetic_passes(phrase, &dict, &matcher),
                phrase,
                "{phrase:?} must not be rewritten"
            );
        }
        for word in [
            "side",
            "inside",
            "sides",
            "site",
            "right",
            "right side",
            "the side",
        ] {
            assert!(
                !matcher.matches_candidate(word, "Snijders", is_common_english_word),
                "{word:?} must not match Snijders"
            );
        }
    }

    #[test]
    fn close_spellings_still_match_names() {
        let matcher = PhoneticMatcher::new();
        assert!(matcher.matches_candidate("sniders", "Snijders", is_common_english_word));
        assert!(matcher.matches_candidate("snyders", "Snijders", is_common_english_word));
    }

    #[test]
    fn common_word_list_is_sorted() {
        assert!(COMMON_WORDS.windows(2).all(|w| w[0] < w[1]));
    }
}
