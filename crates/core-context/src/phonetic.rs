//! UTF-8-safe phonetic + fuzzy replacement pass (char-safe ASCII folding +
//! normalized consonant key + Jaro-Winkler + bounded Levenshtein distance)
//! with 1..3-word n-gram sliding windows and common-word frequency guards.

use strsim::{jaro_winkler, levenshtein};

use crate::DictionaryEntry;

/// Spelling-only similarity needed when sound keys differ.
const MIN_JARO_WINKLER: f64 = 0.85;
/// Spelling similarity needed when normalized phonetic keys agree.
const MIN_JARO_WINKLER_PHONETIC: f64 = 0.80;
/// Minimum shorter/longer char-length ratio for a spelling-only match.
const MIN_LEN_RATIO_SPELLING: f64 = 0.75;
/// Minimum shorter/longer char-length ratio when sound keys agree.
const MIN_LEN_RATIO_PHONETIC: f64 = 0.65;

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

pub struct PhoneticMatcher;

impl Default for PhoneticMatcher {
    fn default() -> Self {
        Self::new()
    }
}

/// Folds common European Latin diacritics/ligatures strictly per `char` into lowercase ASCII.
fn fold_unicode_to_ascii_lower(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch == ' ' || ch == '-' || ch == '_' || ch == '\'' || ch == '\u{2019}' {
            continue;
        }
        match ch {
            'À'..='Å' | 'à'..='å' | 'Ā' | 'ā' | 'Ă' | 'ă' | 'Ą' | 'ą' => out.push('a'),
            'Æ' | 'æ' => out.push_str("ae"),
            'Ç' | 'ç' | 'Ć' | 'ć' | 'Č' | 'č' => out.push('c'),
            'Ď' | 'ď' | 'Đ' | 'đ' => out.push('d'),
            'È'..='Ë' | 'è'..='ë' | 'Ē' | 'ē' | 'Ĕ' | 'ĕ' | 'Ė' | 'ė' | 'Ę' | 'ę' | 'Ě' | 'ě' =>
            {
                out.push('e');
            }
            'Ğ' | 'ğ' | 'Ģ' | 'ģ' => out.push('g'),
            'Ì'..='Ï' | 'ì'..='ï' | 'İ' | 'ı' | 'Ī' | 'ī' | 'Į' | 'į' => out.push('i'),
            'Ĳ' | 'ĳ' => out.push_str("ij"),
            'Ł' | 'ł' => out.push('l'),
            'Ñ' | 'ñ' | 'Ń' | 'ń' | 'Ň' | 'ň' => out.push('n'),
            'Ò'..='Ö' | 'Ø' | 'ò'..='ö' | 'ø' | 'Ō' | 'ō' | 'Ő' | 'ő' => out.push('o'),
            'Œ' | 'œ' => out.push_str("oe"),
            'Ř' | 'ř' => out.push('r'),
            'Ś' | 'ś' | 'Š' | 'š' | 'Ş' | 'ş' => out.push('s'),
            'ß' | 'ẞ' => out.push_str("ss"),
            'Ť' | 'ť' | 'Ţ' | 'ţ' => out.push('t'),
            'Ù'..='Ü' | 'ù'..='ü' | 'Ū' | 'ū' | 'Ů' | 'ů' | 'Ű' | 'ű' => out.push('u'),
            'Ý' | 'ý' | 'Ÿ' | 'ÿ' => out.push('y'),
            'Ź' | 'ź' | 'Ż' | 'ż' | 'Ž' | 'ž' => out.push('z'),
            _ => {
                for lc in ch.to_lowercase() {
                    if lc.is_alphanumeric() {
                        out.push(lc);
                    }
                }
            }
        }
    }
    out
}

/// Pure char-based sound-alike key (`ph->f`, `ck->k`, `qu->kw`, `x->ks`, `ij/y->i`,
/// collapsed repeats, strip non-initial vowels). Never indexes raw UTF-8 bytes.
fn ascii_phonetic_key(folded: &str) -> String {
    let chars: Vec<char> = folded.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let mut normalized = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match (c, next) {
            ('p', Some('h')) => {
                normalized.push('f');
                i += 2;
            }
            ('c', Some('k')) => {
                normalized.push('k');
                i += 2;
            }
            ('q', Some('u')) => {
                normalized.push('k');
                normalized.push('w');
                i += 2;
            }
            ('i', Some('j')) => {
                normalized.push('i');
                i += 2;
            }
            ('x', _) => {
                normalized.push('k');
                normalized.push('s');
                i += 1;
            }
            ('y', _) => {
                normalized.push('i');
                i += 1;
            }
            ('q', _) => {
                normalized.push('k');
                i += 1;
            }
            ('z', _) => {
                normalized.push('s');
                i += 1;
            }
            ('v', _) => {
                normalized.push('f');
                i += 1;
            }
            _ => {
                normalized.push(c);
                i += 1;
            }
        }
    }

    let mut out = String::with_capacity(normalized.len());
    for (idx, c) in normalized.iter().copied().enumerate() {
        let is_vowel = matches!(c, 'a' | 'e' | 'i' | 'o' | 'u');
        if idx > 0 && is_vowel {
            continue;
        }
        if !out.ends_with(c) {
            out.push(c);
        }
    }
    out
}

impl PhoneticMatcher {
    pub fn new() -> Self {
        Self
    }

    pub fn primary_code(&self, word: &str) -> String {
        let folded = fold_unicode_to_ascii_lower(word);
        ascii_phonetic_key(&folded)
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
        let spoken_folded = fold_unicode_to_ascii_lower(spoken);
        let target_folded = fold_unicode_to_ascii_lower(target_term);
        if spoken_folded.is_empty() || target_folded.is_empty() {
            return false;
        }
        if spoken_folded == target_folded {
            return spoken != target_term;
        }
        let a = spoken_folded.chars().count();
        let b = target_folded.chars().count();
        let max_len = a.max(b).max(1);
        let len_ratio = a.min(b) as f64 / max_len as f64;
        let max_edits = (max_len / 3).clamp(1, 3);
        let edit_dist = levenshtein(&spoken_folded, &target_folded);
        if edit_dist > max_edits {
            return false;
        }
        let similarity = jaro_winkler(&spoken_folded, &target_folded);
        let key_a = ascii_phonetic_key(&spoken_folded);
        let key_b = ascii_phonetic_key(&target_folded);
        if !key_a.is_empty() && key_a == key_b {
            return len_ratio >= MIN_LEN_RATIO_PHONETIC && similarity >= MIN_JARO_WINKLER_PHONETIC;
        }
        len_ratio >= MIN_LEN_RATIO_SPELLING && similarity >= MIN_JARO_WINKLER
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

/// The dictionary pass as a list of `(old phrase, new phrase)` replacements on
/// whole words, so every change can be stored as a marked, undoable correction.
/// Besides exact misspellings and 1..3-word phonetic matches it also fixes a
/// term (5+ letters) glued in front of a compound, for example
/// "plunkdata" -> "Splunkdata". `is_common` protects ordinary words of the
/// meeting language from being replaced.
pub fn dictionary_replacements(
    text: &str,
    entries: &[DictionaryEntry],
    matcher: &PhoneticMatcher,
    is_common: &dyn Fn(&str) -> bool,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    if text.trim().is_empty() || entries.is_empty() {
        return out;
    }
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut i = 0;
    while i < tokens.len() {
        let mut matched: Option<(usize, String, String)> = None;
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
                // A phrase never swallows a common word or a term that is already right.
                let window_has = |t: &&str| {
                    let c = strip_punct(t).1;
                    is_common(c) || entries.iter().any(|e| e.term == c)
                };
                if tokens[i..i + width].iter().any(window_has) {
                    continue;
                }
            }
            let raw_window = tokens[i..i + width].join(" ");
            let (_, core, _) = strip_punct(&raw_window);
            if core.is_empty() {
                continue;
            }
            let exact = entries.iter().find(|e| {
                e.misspelling
                    .as_deref()
                    .is_some_and(|m| !m.is_empty() && m.eq_ignore_ascii_case(core))
            });
            let found = exact.or_else(|| {
                entries
                    .iter()
                    .find(|e| matcher.matches_candidate(core, &e.term, |w| is_common(w)))
            });
            if let Some(e) = found
                && core != e.term
            {
                matched = Some((width, core.to_owned(), e.term.clone()));
                break;
            }
        }
        if matched.is_none() {
            let (_, core, _) = strip_punct(tokens[i]);
            matched = glued_term(core, entries, matcher).map(|new| (1, core.to_owned(), new));
        }
        if let Some((used, old, new)) = matched {
            if !out.iter().any(|(o, _)| *o == old) {
                out.push((old, new));
            }
            i += used;
        } else {
            i += 1;
        }
    }
    out
}

/// "plunkdata" -> "Splunkdata" when the start of a long word sounds like a
/// dictionary term of 5+ letters and at least 3 letters follow it.
fn glued_term(
    word: &str,
    entries: &[DictionaryEntry],
    matcher: &PhoneticMatcher,
) -> Option<String> {
    let chars: Vec<char> = word.chars().collect();
    for e in entries {
        let n = e.term.chars().count();
        if n < 5 || e.term.contains(' ') || chars.len() < n + 2 {
            continue;
        }
        // The cut whose head is most similar to the term wins.
        let mut best: Option<(f64, String)> = None;
        let target = fold_unicode_to_ascii_lower(&e.term);
        for cut in [n, n - 1, n + 1] {
            if cut + 3 > chars.len() {
                continue;
            }
            let head: String = chars[..cut].iter().collect();
            let rest: String = chars[cut..].iter().collect();
            if head == e.term {
                return None;
            }
            if head.eq_ignore_ascii_case(&e.term)
                || matcher.matches_candidate(&head, &e.term, |_| false)
            {
                let sim = jaro_winkler(&fold_unicode_to_ascii_lower(&head), &target);
                if best.as_ref().is_none_or(|(b, _)| sim > *b) {
                    best = Some((sim, format!("{}{}", e.term, rest)));
                }
            }
        }
        if let Some((_, fixed)) = best {
            return Some(fixed);
        }
    }
    None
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
    let needle_chars: Vec<char> = needle.chars().flat_map(|c| c.to_lowercase()).collect();
    if needle_chars.is_empty() {
        return haystack.to_owned();
    }

    // Track original UTF-8 byte spans alongside each lowercased `char` so casing
    // expansions (e.g. 'İ' -> "i\u{307}") never produce mid-char slice panics.
    let mut hay_lower: Vec<char> = Vec::with_capacity(haystack.len());
    let mut char_byte_starts: Vec<usize> = Vec::with_capacity(haystack.len());
    let mut char_byte_ends: Vec<usize> = Vec::with_capacity(haystack.len());
    for (byte_start, ch) in haystack.char_indices() {
        let byte_end = byte_start + ch.len_utf8();
        for lc in ch.to_lowercase() {
            hay_lower.push(lc);
            char_byte_starts.push(byte_start);
            char_byte_ends.push(byte_end);
        }
    }

    let n_len = needle_chars.len();
    if hay_lower.len() < n_len {
        return haystack.to_owned();
    }

    let mut out = String::with_capacity(haystack.len());
    let mut last_copied_byte = 0usize;
    let mut idx = 0usize;
    while idx + n_len <= hay_lower.len() {
        if hay_lower[idx..idx + n_len] == needle_chars[..] {
            let start = char_byte_starts[idx];
            let end = char_byte_ends[idx + n_len - 1];
            // Ensure match didn't cut half of a multi-char lowercase expansion (`İ`).
            let starts_cleanly = idx == 0 || char_byte_starts[idx - 1] != start;
            let ends_cleanly = idx + n_len == hay_lower.len() || char_byte_ends[idx + n_len] != end;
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
            if starts_cleanly && ends_cleanly && before_ok && after_ok {
                out.push_str(&haystack[last_copied_byte..start]);
                out.push_str(replacement);
                last_copied_byte = end;
                idx += n_len;
                continue;
            }
        }
        idx += 1;
    }
    out.push_str(&haystack[last_copied_byte..]);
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

    #[test]
    fn unicode_dutch_and_european_words_never_panic() {
        let matcher = PhoneticMatcher::new();
        let dict = vec![
            entry("België", None),
            entry("patiënt", None),
            entry("cliënten", None),
            entry("ideeën", None),
            entry("überhaupt", None),
            entry("café", None),
            entry("straße", None),
            entry("Abresch", None),
            entry("Avancon", None),
            entry("Snijders", Some("snijders")),
            entry("İbrahim", Some("ibrahim")),
        ];
        let sample = "In België en Ëlke straat überhaupt hebben cliënten en patiënt ideeën \
                      voor café op de straße bij Abresch, Avancon, Snijders en İbrahim.";
        let out = apply_dictionary_and_phonetic_passes(sample, &dict, &matcher);
        assert!(out.contains("België"));
        assert!(out.contains("überhaupt"));
        assert!(out.contains("Snijders"));
        assert!(out.contains("İbrahim"));
        assert_eq!(matcher.primary_code("cliënten"), "clntn");
        assert!(matcher.matches_candidate("belgie", "België", is_common_english_word));
        assert!(matcher.matches_candidate("abresh", "Abresch", is_common_english_word));
        assert!(matcher.matches_candidate("avancon", "Avancon", is_common_english_word));
    }

    #[test]
    fn dictionary_replacements_fix_the_brief_terms_without_touching_dutch() {
        let entries = vec![
            entry("Splunk", None),
            entry("lane", None),
            entry("ATR", None),
            entry("Emiel", None),
            entry("Empty Tray Detection", None),
        ];
        let m = PhoneticMatcher::new();
        let dutch = |w: &str| {
            matches!(
                w.to_lowercase().as_str(),
                "lenen" | "land" | "lijn" | "het" | "een" | "en" | "de" | "in"
            )
        };
        let r = dictionary_replacements(
            "dat zit in de plunkdata en spunk data",
            &entries,
            &m,
            &dutch,
        );
        assert!(
            r.contains(&("plunkdata".into(), "Splunkdata".into())),
            "{r:?}"
        );
        assert!(r.contains(&("spunk".into(), "Splunk".into())), "{r:?}");
        let r = dictionary_replacements("sprunkdata", &entries, &m, &dutch);
        assert_eq!(r, vec![("sprunkdata".to_owned(), "Splunkdata".to_owned())]);
        // Ordinary Dutch words stay.
        assert!(
            dictionary_replacements("ik wil het land een lijn lenen", &entries, &m, &dutch)
                .is_empty()
        );
        // Already correct terms are not reported.
        let r = dictionary_replacements("Splunk en Splunkdata", &entries, &m, &dutch);
        assert!(r.is_empty(), "{r:?}");
    }
}
