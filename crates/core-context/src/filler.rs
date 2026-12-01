//! Instant deterministic filler cleaner (runs in about 1 ms, no AI needed).
//!
//! Removes obvious spoken hesitation sounds ("um", "uh", "uhh", "umm", "uhm",
//! "erm", "ehm") and repairs the punctuation and spacing that stays behind.
//! Real words are never touched: "a", "er" in Dutch, "eh?" as a question, and
//! "hmm" as a reply stay as they are.

/// True for a standalone hesitation sound.
fn is_filler(core: &str) -> bool {
    let w = core.to_lowercase();
    let bytes = w.as_bytes();
    if bytes.len() < 2 || bytes.len() > 6 {
        return false;
    }
    // um, umm, ummm / uh, uhh, uhhh
    if bytes[0] == b'u'
        && (bytes[1..].iter().all(|&b| b == b'm') || bytes[1..].iter().all(|&b| b == b'h'))
    {
        return true;
    }
    matches!(w.as_str(), "uhm" | "uhmm" | "erm" | "ehm" | "ehmm")
}

fn split_core(token: &str) -> (&str, &str, &str) {
    let start = token
        .char_indices()
        .find(|(_, c)| c.is_alphanumeric())
        .map_or(token.len(), |(i, _)| i);
    let end = token
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map_or(start, |(i, c)| i + c.len_utf8());
    (&token[..start], &token[start..end], &token[end..])
}

fn ends_sentence(token: &str) -> bool {
    token.ends_with(['.', '!', '?'])
}

fn capitalize_first(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) if first.is_lowercase() => first.to_uppercase().chain(chars).collect(),
        _ => word.to_owned(),
    }
}

/// Removes filler sounds and tidies punctuation and spacing.
pub fn clean_fillers(text: &str) -> String {
    if text.trim().is_empty() {
        return text.trim().to_owned();
    }
    let mut out: Vec<String> = Vec::new();
    // True when the next kept word starts a sentence (start of text or after . ! ?).
    let mut sentence_start = true;
    // True when a filler was removed at the start of the current sentence.
    let mut capitalize_next = false;

    for token in text.split_whitespace() {
        let (lead, core, trail) = split_core(token);
        if !core.is_empty() && is_filler(core) {
            // A sentence end on the filler ("so, um.") moves to the previous word.
            let end_mark: String = trail
                .chars()
                .filter(|c| matches!(c, '.' | '!' | '?'))
                .collect();
            if !end_mark.is_empty()
                && let Some(prev) = out.last_mut()
            {
                let trimmed = prev.trim_end_matches([',', ';', ':']).to_owned();
                if !ends_sentence(&trimmed) {
                    *prev = format!("{trimmed}{}", &end_mark[..1]);
                } else {
                    *prev = trimmed;
                }
                sentence_start = true;
            }
            if sentence_start {
                capitalize_next = true;
            }
            if !lead.is_empty() && !lead.chars().all(|c| c == ',' || c == '-') {
                // Keep an opening quote or bracket for the next word.
                out.push(lead.to_owned());
            }
            continue;
        }

        let mut word = token.to_owned();
        if capitalize_next {
            word = capitalize_first(&word);
            capitalize_next = false;
        }
        // Join a kept opening quote or bracket with this word.
        if let Some(prev) = out.last()
            && !prev.chars().any(char::is_alphanumeric)
            && prev.chars().all(|c| matches!(c, '"' | '\'' | '(' | '['))
        {
            let open = out.pop().unwrap_or_default();
            word = format!("{open}{word}");
        }
        sentence_start = ends_sentence(&word);
        out.push(word);
    }

    let mut joined = out.join(" ");
    // Repair punctuation left behind: ", ," / ",." / " ," / leading commas.
    for (from, to) in [
        (" ,", ","),
        (",,", ","),
        (",.", "."),
        (",?", "?"),
        (",!", "!"),
        ("  ", " "),
    ] {
        while joined.contains(from) {
            joined = joined.replace(from, to);
        }
    }
    let trimmed = joined.trim_start_matches([',', ' ', ';']).trim().to_owned();
    // Remove a trailing comma left by a final filler ("we go, um" -> "we go").
    let trimmed = trimmed.trim_end_matches([',', ';']).to_owned();
    if text
        .trim_start()
        .chars()
        .next()
        .is_some_and(char::is_uppercase)
        || out.is_empty()
    {
        capitalize_first(&trimmed)
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_common_fillers_and_repairs_punctuation() {
        assert_eq!(
            clean_fillers("Um, so we should ship it."),
            "So we should ship it."
        );
        assert_eq!(
            clean_fillers("I think, uh, we should ship it."),
            "I think, we should ship it."
        );
        assert_eq!(
            clean_fillers("We should uhh ship it umm today."),
            "We should ship it today."
        );
        assert_eq!(clean_fillers("Send it to Anna, um."), "Send it to Anna.");
        assert_eq!(clean_fillers("Okay. Uhm, next point."), "Okay. Next point.");
        assert_eq!(clean_fillers("Uh"), "");
        assert_eq!(clean_fillers("We go, um"), "We go");
    }

    #[test]
    fn keeps_real_words() {
        for text in [
            "Is er nog koffie?",
            "Hmm, let me think.",
            "Eh? What did you say?",
            "The umbrella is in the hall.",
            "Uhura is a character.",
            "I like a hummus wrap.",
        ] {
            assert_eq!(clean_fillers(text), text, "{text:?} must stay the same");
        }
    }

    #[test]
    fn handles_empty_and_spacing() {
        assert_eq!(clean_fillers("   "), "");
        assert_eq!(clean_fillers("so   um   yes"), "so yes");
    }
}
