//! Output formats for transcripts and meetings (Markdown, JSON, SRT, text).

use core_context::{MeetingDetail, MeetingSummary, format_transcript};
use core_meetings::{ImportResult, TranscriptLine, format_lines};

fn clock(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

fn srt_time(ms: i64) -> String {
    let ms = ms.max(0);
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        (ms / 60_000) % 60,
        (ms / 1000) % 60,
        ms % 1000
    )
}

pub fn to_markdown(r: &ImportResult) -> String {
    let mut out = format!("# {}\n\n", r.title);
    out.push_str(&format!(
        "Source: {} ({}, {} model)\n\n",
        r.source_file,
        clock((r.duration_seconds * 1000.0) as i64),
        r.model
    ));
    if let Some(id) = r.meeting_id {
        out.push_str(&format!("Saved in Moustache as meeting {id}.\n\n"));
    }
    if let Some(notes) = &r.notes {
        out.push_str("## Notes\n\n");
        out.push_str(notes.trim());
        out.push_str("\n\n");
    }
    out.push_str("## Transcript\n\n");
    for l in &r.lines {
        out.push_str(&format!(
            "**{}** [{}]: {}\n\n",
            l.speaker,
            clock(l.start_ms),
            l.text
        ));
    }
    out
}

pub fn to_txt(r: &ImportResult) -> String {
    format_lines(&r.lines)
}

pub fn to_srt(lines: &[TranscriptLine]) -> String {
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        let end = if l.end_ms > l.start_ms {
            l.end_ms
        } else {
            l.start_ms + 1000
        };
        out.push_str(&format!(
            "{}\n{} --> {}\n{}: {}\n\n",
            i + 1,
            srt_time(l.start_ms),
            srt_time(end),
            l.speaker,
            l.text
        ));
    }
    out
}

pub fn to_json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

pub fn meeting_markdown(d: &MeetingDetail) -> String {
    let m = &d.meeting;
    let mut out = format!("# {}\n\n", m.title);
    out.push_str(&format!("Meeting {} - {}", m.id, m.source_kind));
    if let Some(f) = &m.source_file {
        out.push_str(&format!(" - {f}"));
    }
    out.push_str("\n\n");
    if !d.user_notes.trim().is_empty() {
        out.push_str("## My notes\n\n");
        out.push_str(d.user_notes.trim());
        out.push_str("\n\n");
    }
    if let Some(ai) = &d.ai_notes {
        out.push_str("## Notes\n\n");
        out.push_str(ai.trim());
        out.push_str("\n\n");
    }
    out.push_str("## Transcript\n\n");
    out.push_str(&format_transcript(d));
    out
}

pub fn meetings_table(items: &[MeetingSummary]) -> String {
    let mut out = String::new();
    for m in items {
        let minutes = m
            .duration_ms
            .or_else(|| m.ended_at.map(|e| (e - m.created_at) * 1000))
            .map(|ms| format!("{} min", (ms / 60_000).max(1)))
            .unwrap_or_default();
        out.push_str(&format!("{:>5}  {}  {}", m.id, m.title, minutes));
        if let Some(s) = &m.snippet {
            out.push_str(&format!("\n       ...{s}..."));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_meetings::ImportMode;

    fn result() -> ImportResult {
        ImportResult {
            meeting_id: Some(7),
            title: "Design review".into(),
            source_file: "review.m4a".into(),
            duration_seconds: 3725.5,
            mode: ImportMode::Meeting,
            model: "parakeet".into(),
            speakers: vec!["Anna".into(), "Speaker 2".into()],
            lines: vec![
                TranscriptLine {
                    start_ms: 0,
                    end_ms: 4_250,
                    speaker: "Anna".into(),
                    text: "The sorter needs a new merge.".into(),
                },
                TranscriptLine {
                    start_ms: 3_661_005,
                    end_ms: 3_661_005,
                    speaker: "Speaker 2".into(),
                    text: "Agreed.".into(),
                },
            ],
            notes: Some("- Merge in March".into()),
            telemetry: core_meetings::ImportTelemetry::default(),
        }
    }

    #[test]
    fn srt_has_numbered_cues_and_millisecond_times() {
        let srt = to_srt(&result().lines);
        assert!(srt.starts_with(
            "1\n00:00:00,000 --> 00:00:04,250\nAnna: The sorter needs a new merge.\n\n2\n"
        ));
        // Zero-length cue gets one second.
        assert!(srt.contains("01:01:01,005 --> 01:01:02,005\nSpeaker 2: Agreed."));
    }

    #[test]
    fn markdown_and_text() {
        let md = to_markdown(&result());
        assert!(md.starts_with("# Design review\n"));
        assert!(md.contains("Source: review.m4a (01:02:05, parakeet model)"));
        assert!(md.contains("Saved in Moustache as meeting 7."));
        assert!(md.contains("## Notes\n\n- Merge in March"));
        assert!(md.contains("**Anna** [00:00:00]: The sorter"));
        let txt = to_txt(&result());
        assert!(txt.contains("[01:01:01] Speaker 2: Agreed."));
    }

    #[test]
    fn json_round_trips() {
        let json = to_json(&result());
        let v: serde_json::Value = serde_json::from_str(&json).expect("json");
        assert_eq!(v["meetingId"], 7);
        assert_eq!(v["lines"][0]["speaker"], "Anna");
        assert_eq!(v["lines"][1]["startMs"], 3_661_005);
        assert_eq!(v["mode"], "meeting");
    }
}
