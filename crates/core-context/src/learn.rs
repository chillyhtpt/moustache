//! Post-paste self-learning diff & noise guards (`learned_candidates`).

const MAX_LEARNED_CHARS: usize = 48;
const CODE_OR_URL_SYMBOLS: &[char] = &[
    '@', '*', '_', '`', '#', '[', ']', '(', ')', '<', '>', '/', '\\', '=', '+', '~', '|', '{', '}',
    '$', '%', '^', '&', ':',
];

/// Extracts candidate `(old, new)` correction pairs comparing pasted baseline text
/// against user-edited text captured during the 15s accessibility window.
pub fn extract_respellings(before: &str, after: &str) -> Vec<(String, String)> {
    let prefix = before
        .char_indices()
        .zip(after.chars())
        .find(|((_, a), b)| a != b)
        .map_or(before.len().min(after.len()), |((idx, _), _)| idx);

    let suffix = before[prefix..]
        .chars()
        .rev()
        .zip(after[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();

    let is_word = |c: char| c.is_alphanumeric() || c == '\'' || c == '’' || c == '-';
    // Shrink suffix back to the nearest word boundary if it ended mid-word inside a replacement.
    let mut b_tail = before.len().saturating_sub(suffix);
    let mut a_tail = after.len().saturating_sub(suffix);
    while b_tail < before.len() && is_word(before[b_tail..].chars().next().unwrap_or(' ')) {
        let len = before[b_tail..].chars().next().map_or(0, char::len_utf8);
        b_tail += len;
        a_tail += len;
    }

    let start = before[..prefix]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(prefix, |(idx, _)| idx);

    let old_end = b_tail;
    let new_end = a_tail;
    if old_end <= start || new_end <= start {
        return Vec::new();
    }

    let replacement = &after[start..new_end];
    if replacement.contains(CODE_OR_URL_SYMBOLS) {
        return Vec::new();
    }

    let split_words = |s: &str| -> Vec<String> {
        s.split(|c: char| !is_word(c))
            .map(|w| w.trim_matches(['\'', '’', '-']).to_owned())
            .filter(|w| !w.is_empty())
            .collect()
    };

    let old_words = split_words(&before[start..old_end]);
    let new_words = split_words(replacement);

    match (old_words.len(), new_words.len()) {
        (1..=3, 1) => {
            let old = old_words.join(" ");
            let new = new_words[0].clone();
            if old != new {
                vec![(old, new)]
            } else {
                Vec::new()
            }
        }
        (a, b) if a == b && a <= 4 => old_words
            .into_iter()
            .zip(new_words)
            .filter(|(o, n)| o != n)
            .collect(),
        _ => Vec::new(),
    }
}

pub fn is_learnable(old: &str, new: &str) -> bool {
    let chars = new.chars().count();
    if !(2..=MAX_LEARNED_CHARS).contains(&chars) {
        return false;
    }
    if new.contains(CODE_OR_URL_SYMBOLS) || old.contains(CODE_OR_URL_SYMBOLS) {
        return false;
    }
    if !new
        .chars()
        .all(|c| c.is_alphabetic() || c == '\'' || c == '’' || c == '-')
    {
        return false;
    }
    // Reject hex IDs or generated alphanumeric-like uppercase runs.
    let letters: Vec<char> = new.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() >= 8 && letters.iter().all(char::is_ascii_hexdigit) {
        return false;
    }
    if old.eq_ignore_ascii_case(new) {
        return new.chars().any(char::is_uppercase) && !crate::is_common_english_word(new);
    }
    !crate::is_common_english_word(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_and_validates_multiword_respellings() {
        let pairs = extract_respellings("Deploy on super base today.", "Deploy on Supabase today.");
        assert_eq!(pairs, vec![("super base".into(), "Supabase".into())]);
        assert!(is_learnable("super base", "Supabase"));
        assert!(!is_learnable("foo", "https://example.com"));
        assert!(!is_learnable("cat", "the"));
    }
}
