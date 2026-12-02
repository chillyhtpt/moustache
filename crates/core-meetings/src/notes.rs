//! Granola-style hybrid meeting notes: the user's own quick notes are the
//! skeleton, the transcript fills in the details. Long transcripts are
//! summarised in chunks first, so they fit the 4096-token local model.

use std::time::Duration;

use core_voice::{LlmProvider, LlmRequest, LlmTask};

/// Characters of transcript per chunk (~1,500 tokens for English).
pub const CHUNK_CHARS: usize = 5_000;
/// One model call may take this long (local CPU models are slow on long input).
pub const NOTES_CALL_TIMEOUT: Duration = Duration::from_secs(120);

const FINAL_PROMPT: &str = "You write meeting notes.\n\
Rules:\n\
1. Use the language of the transcript.\n\
2. Start from the user's own notes: keep every point they wrote, in their order, and add the matching details from the transcript under each point.\n\
3. Then add sections \"Decisions\" and \"Action items\" (owner and task, one per line) when the transcript has them. Leave a section out when it is empty.\n\
4. Use only facts from the input. Never invent names, numbers or dates.\n\
5. Use short Markdown bullet points. No introduction, no closing sentence.";

const CHUNK_PROMPT: &str = "You condense part of a meeting transcript.\n\
Write short bullet points with every topic, fact, number, decision and action item (with the speaker name) in this part.\n\
Use the language of the transcript. Use only facts from the transcript. No introduction.";

/// Splits a "[hh:mm:ss] Speaker: text" transcript on line boundaries.
pub fn chunk_transcript(transcript: &str, max_chars: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    for line in transcript.lines() {
        if !current.is_empty() && current.len() + line.len() + 1 > max_chars {
            chunks.push(std::mem::take(&mut current));
        }
        // A single very long line is split hard.
        let mut rest = line;
        while rest.len() > max_chars {
            let mut cut = max_chars;
            while !rest.is_char_boundary(cut) {
                cut -= 1;
            }
            chunks.push(rest[..cut].to_owned());
            rest = &rest[cut..];
        }
        current.push_str(rest);
        current.push('\n');
    }
    if !current.trim().is_empty() {
        chunks.push(current);
    }
    chunks
}

fn final_input(user_notes: &str, material: &str) -> String {
    let notes = if user_notes.trim().is_empty() {
        "(none)"
    } else {
        user_notes.trim()
    };
    format!("User's notes:\n{notes}\n\nTranscript:\n{material}")
}

/// Outcome of hybrid meeting notes generation, including loop detection metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotesGenerationResult {
    pub markdown: String,
    pub loop_detected: bool,
}

fn normalize_note_line(line: &str) -> String {
    let trimmed = line.trim();
    let stripped = trimmed
        .trim_start_matches(['-', '*', '•', ' '])
        .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ')')
        .trim();
    stripped
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Deduplicates repeated action items/bullets and truncates runaway local-LLM
/// repetition loops (`>= 3` near-identical lines). Returns `(cleaned, loop_detected)`.
pub fn sanitize_and_dedupe_notes(raw: &str) -> (String, bool) {
    let mut out = Vec::new();
    let mut seen_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut loop_detected = false;
    let mut prev_norm = String::new();
    let mut consecutive_repeat = 0usize;

    for line in raw.lines() {
        let trimmed = line.trim_end();
        if trimmed.trim().is_empty() {
            if !out.last().is_some_and(|l: &String| l.is_empty()) {
                out.push(String::new());
            }
            continue;
        }
        // Headings (e.g. "### Decisions") can repeat only if not identical to previous.
        let is_heading = trimmed.trim_start().starts_with('#');
        let norm = normalize_note_line(trimmed);
        if !norm.is_empty() && !is_heading {
            if norm == prev_norm {
                consecutive_repeat += 1;
            } else {
                prev_norm = norm.clone();
                consecutive_repeat = 1;
            }
            let count = seen_counts.entry(norm).or_insert(0);
            *count += 1;
            if *count >= 3 || consecutive_repeat >= 3 {
                loop_detected = true;
            }
            if *count > 1 {
                // Keep first occurrence only; drop repeated bullets/action items.
                continue;
            }
        }
        out.push(trimmed.to_owned());
    }

    (out.join("\n").trim().to_owned(), loop_detected)
}

/// Generates hybrid notes with repetition-loop metadata.
pub async fn generate_notes_with_metadata(
    provider: &dyn LlmProvider,
    user_notes: &str,
    transcript: &str,
) -> Result<NotesGenerationResult, String> {
    if transcript.trim().is_empty() {
        return Err("The meeting has no transcript yet.".into());
    }
    let chunks = chunk_transcript(transcript, CHUNK_CHARS);
    let material = if chunks.len() <= 1 {
        transcript.to_owned()
    } else {
        let mut parts = Vec::with_capacity(chunks.len());
        for (i, chunk) in chunks.iter().enumerate() {
            let req = LlmRequest {
                task: LlmTask::MeetingNotesSummary,
                system_prompt: CHUNK_PROMPT.into(),
                user_text: chunk.clone(),
            };
            let resp = tokio::time::timeout(NOTES_CALL_TIMEOUT, provider.complete(&req))
                .await
                .map_err(|_| format!("AI notes timed out on part {} of {}", i + 1, chunks.len()))?
                .map_err(|e| e.to_string())?;
            parts.push(resp.text);
        }
        let joined = parts.join("\n");
        // Keep the final call inside the local model context as well.
        chunk_transcript(&joined, CHUNK_CHARS * 2)
            .into_iter()
            .next()
            .unwrap_or_default()
    };
    let req = LlmRequest {
        task: LlmTask::MeetingNotesSummary,
        system_prompt: FINAL_PROMPT.into(),
        user_text: final_input(user_notes, &material),
    };
    let resp = tokio::time::timeout(NOTES_CALL_TIMEOUT, provider.complete(&req))
        .await
        .map_err(|_| "AI notes timed out".to_owned())?
        .map_err(|e| e.to_string())?;
    let raw_text = strip_think(&resp.text);
    let (cleaned, loop_detected) = sanitize_and_dedupe_notes(&raw_text);
    if cleaned.trim().is_empty() {
        return Err("The AI returned empty notes.".into());
    }
    Ok(NotesGenerationResult {
        markdown: cleaned,
        loop_detected,
    })
}

/// Generates hybrid notes. Returns the cleaned Markdown text.
pub async fn generate_notes(
    provider: &dyn LlmProvider,
    user_notes: &str,
    transcript: &str,
) -> Result<String, String> {
    Ok(
        generate_notes_with_metadata(provider, user_notes, transcript)
            .await?
            .markdown,
    )
}

fn strip_think(text: &str) -> String {
    let mut out = text.to_owned();
    while let (Some(a), Some(b)) = (out.find("<think>"), out.find("</think>")) {
        if b < a {
            break;
        }
        out.replace_range(a..b + "</think>".len(), "");
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_on_line_boundaries_and_splits_long_lines() {
        let t = "a\n".repeat(10) + &"x".repeat(25) + "\nlast\n";
        let chunks = chunk_transcript(&t, 10);
        assert!(chunks.iter().all(|c| c.len() <= 11));
        assert_eq!(chunks.concat().replace('\n', ""), t.replace('\n', ""));
        assert_eq!(chunk_transcript("short\n", 100).len(), 1);
        assert!(chunk_transcript("", 100).is_empty());
    }

    #[test]
    fn final_input_keeps_user_notes_first() {
        let s = final_input("- budget", "[00:00:01] You: hi");
        assert!(s.starts_with("User's notes:\n- budget"));
        assert!(final_input("  ", "x").contains("(none)"));
        assert_eq!(strip_think("<think>x</think> Notes"), "Notes");
    }

    #[test]
    fn collapses_49x_repeated_action_item_loop() {
        let mut raw = String::from("### Summary\n- Discussed button UX.\n\n### Action items\n");
        for _ in 0..49 {
            raw.push_str("- Remove the Attention button\n");
        }
        raw.push_str("- Schedule follow-up next week\n");

        let (cleaned, loop_detected) = sanitize_and_dedupe_notes(&raw);
        assert!(loop_detected);
        assert_eq!(cleaned.matches("Remove the Attention button").count(), 1);
        assert!(cleaned.contains("Schedule follow-up next week"));
    }
}
