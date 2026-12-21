//! Transcript quality storage: raw recognizer text, word timings, source channel,
//! hidden noise segments, marked corrections the user can undo, the per-meeting
//! language, and display blocks.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{ContextDatabase, ContextError};

/// One marked change to a segment. `applied = false` means the user undid it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MeetingCorrection {
    #[specta(type = f64)]
    pub id: i64,
    #[specta(type = f64)]
    pub segment_id: i64,
    pub old_text: String,
    pub new_text: String,
    /// `dictionary`, `llm` or `redecode`.
    pub source: String,
    pub applied: bool,
}

/// Consecutive segments of one speaker shown as one block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptBlock {
    #[specta(type = Option<f64>)]
    pub speaker_id: Option<i64>,
    #[specta(type = f64)]
    pub start_ms: i64,
    #[specta(type = f64)]
    pub end_ms: i64,
    #[specta(type = Vec<f64>)]
    pub segment_ids: Vec<i64>,
}

/// Longest gap between two segments of one block.
const MAX_BLOCK_GAP_MS: i64 = 4_000;

/// Orders segments `(id, speaker, start, end)` by start time (ties: earlier end,
/// then id) and merges a speaker's consecutive segments only when no other
/// speaker talks between them.
pub fn transcript_blocks(segments: &[(i64, Option<i64>, i64, i64)]) -> Vec<TranscriptBlock> {
    let mut segs: Vec<(i64, Option<i64>, i64, i64)> = segments.to_vec();
    segs.sort_by_key(|(id, _, a, b)| (*a, *b, *id));
    let mut blocks: Vec<TranscriptBlock> = Vec::new();
    for (i, (id, speaker, a, b)) in segs.iter().enumerate() {
        let joins = blocks.last().is_some_and(|blk| {
            blk.speaker_id.is_some()
                && blk.speaker_id == *speaker
                && *a - blk.end_ms <= MAX_BLOCK_GAP_MS
                && !segs[..i].iter().any(|(_, s2, a2, b2)| {
                    s2 != speaker && *b2 > blk.end_ms.min(*a) && *a2 < (*a).max(blk.end_ms)
                })
        });
        if joins && let Some(blk) = blocks.last_mut() {
            blk.end_ms = blk.end_ms.max(*b);
            blk.segment_ids.push(*id);
        } else {
            blocks.push(TranscriptBlock {
                speaker_id: *speaker,
                start_ms: *a,
                end_ms: *b,
                segment_ids: vec![*id],
            });
        }
    }
    blocks
}

/// Byte offset of `needle` in `hay` as a whole word or phrase, if present.
pub fn find_phrase(hay: &str, needle: &str) -> Option<usize> {
    if needle.trim().is_empty() {
        return None;
    }
    let mut from = 0;
    while from < hay.len() {
        let Some(pos) = hay[from..].find(needle) else {
            break;
        };
        let at = from + pos;
        let before_ok = hay[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        let after_ok = hay[at + needle.len()..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
        if before_ok && after_ok {
            return Some(at);
        }
        // Step one char, not one byte, so a multi-byte char is never split.
        from = at + hay[at..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// Applies one replacement to the first whole-phrase match. `None` when absent.
pub fn apply_replacement(text: &str, old: &str, new: &str) -> Option<String> {
    let at = find_phrase(text, old)?;
    Some(format!("{}{}{}", &text[..at], new, &text[at + old.len()..]))
}

/// `(segment id, channel, words json)`.
pub type SegmentExtra = (i64, Option<String>, Option<String>);

/// A piece of a segment after a split: (start ms, end ms, text, words json).
pub type SegmentPiece = (i64, i64, String, Option<String>);

impl ContextDatabase {
    #[allow(clippy::too_many_arguments)]
    /// Inserts a live segment with its source channel (`mic`/`remote`) and word timings.
    pub fn insert_meeting_segment_detailed(
        &self,
        meeting_id: i64,
        speaker_id: Option<i64>,
        start_ms: i64,
        end_ms: i64,
        text: &str,
        channel: Option<&str>,
        words_json: Option<&str>,
    ) -> Result<crate::MeetingSegment, ContextError> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO meeting_segments
                 (meeting_id, speaker_id, start_ms, end_ms, text, raw_text, channel, words_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7)",
            params![
                meeting_id, speaker_id, start_ms, end_ms, text, channel, words_json
            ],
        )?;
        Ok(crate::MeetingSegment {
            id: conn.last_insert_rowid(),
            speaker_id,
            start_ms,
            end_ms,
            text: text.to_owned(),
        })
    }

    /// `(segment id, channel, words json)` of the visible segments of a meeting.
    pub fn meeting_segment_extras(
        &self,
        meeting_id: i64,
    ) -> Result<Vec<SegmentExtra>, ContextError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, channel, words_json FROM meeting_segments
             WHERE meeting_id = ?1 AND hidden = 0 ORDER BY start_ms, id",
        )?;
        let rows = stmt
            .query_map([meeting_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Hides segments (kept in the database, not shown, not in notes or exports).
    pub fn hide_meeting_segments(&self, ids: &[i64]) -> Result<(), ContextError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare("UPDATE meeting_segments SET hidden = 1 WHERE id = ?1")?;
            for id in ids {
                stmt.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Splits one segment into pieces: the first piece keeps the id, the
    /// others become new segments with the same speaker and channel.
    /// Call this before any correction is stored for the segment.
    pub fn split_meeting_segment(
        &self,
        segment_id: i64,
        pieces: &[SegmentPiece],
    ) -> Result<Vec<i64>, ContextError> {
        let Some((first, rest)) = pieces.split_first() else {
            return Ok(Vec::new());
        };
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let (meeting_id, speaker_id, channel): (i64, Option<i64>, Option<String>) = tx.query_row(
            "SELECT meeting_id, speaker_id, channel FROM meeting_segments WHERE id = ?1",
            [segment_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        tx.execute(
            "UPDATE meeting_segments
             SET start_ms = ?2, end_ms = ?3, text = ?4, raw_text = ?4, words_json = ?5
             WHERE id = ?1",
            params![segment_id, first.0, first.1, first.2, first.3],
        )?;
        let mut ids = vec![segment_id];
        for p in rest {
            tx.execute(
                "INSERT INTO meeting_segments
                     (meeting_id, speaker_id, start_ms, end_ms, text, raw_text, channel, words_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7)",
                params![meeting_id, speaker_id, p.0, p.1, p.2, channel, p.3],
            )?;
            ids.push(tx.last_insert_rowid());
        }
        tx.commit()?;
        Ok(ids)
    }

    /// Applies a correction to the segment text and records it as a marked
    /// change. Returns `None` (and stores nothing) when `old` is not in the text.
    pub fn apply_meeting_correction(
        &self,
        meeting_id: i64,
        segment_id: i64,
        old: &str,
        new: &str,
        source: &str,
    ) -> Result<Option<i64>, ContextError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let text: Option<String> = tx
            .query_row(
                "SELECT text FROM meeting_segments WHERE id = ?1 AND meeting_id = ?2",
                params![segment_id, meeting_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(updated) = text.and_then(|t| apply_replacement(&t, old, new)) else {
            return Ok(None);
        };
        tx.execute(
            "UPDATE meeting_segments SET text = ?2 WHERE id = ?1",
            params![segment_id, updated],
        )?;
        tx.execute(
            "INSERT INTO meeting_corrections
                 (meeting_id, segment_id, old_text, new_text, source, applied, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 1, unixepoch())",
            params![meeting_id, segment_id, old, new, source],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Some(id))
    }

    /// Undoes (`applied = false`) or re-applies a correction. Returns false
    /// when the text no longer contains the phrase to swap back.
    pub fn set_meeting_correction_applied(
        &self,
        correction_id: i64,
        applied: bool,
    ) -> Result<bool, ContextError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let row: Option<(i64, String, String, bool, String)> = tx
            .query_row(
                "SELECT c.segment_id, c.old_text, c.new_text, c.applied, s.text
                 FROM meeting_corrections c JOIN meeting_segments s ON s.id = c.segment_id
                 WHERE c.id = ?1",
                [correction_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let Some((segment_id, old, new, current, text)) = row else {
            return Ok(false);
        };
        if current == applied {
            return Ok(true);
        }
        let swapped = if applied {
            apply_replacement(&text, &old, &new)
        } else {
            apply_replacement(&text, &new, &old)
        };
        let Some(swapped) = swapped else {
            return Ok(false);
        };
        tx.execute(
            "UPDATE meeting_segments SET text = ?2 WHERE id = ?1",
            params![segment_id, swapped],
        )?;
        tx.execute(
            "UPDATE meeting_corrections SET applied = ?2 WHERE id = ?1",
            params![correction_id, applied],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Corrections of a meeting, oldest first.
    pub fn meeting_corrections(
        &self,
        meeting_id: i64,
    ) -> Result<Vec<MeetingCorrection>, ContextError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, segment_id, old_text, new_text, source, applied
             FROM meeting_corrections WHERE meeting_id = ?1 ORDER BY id",
        )?;
        let rows = stmt
            .query_map([meeting_id], |r| {
                Ok(MeetingCorrection {
                    id: r.get(0)?,
                    segment_id: r.get(1)?,
                    old_text: r.get(2)?,
                    new_text: r.get(3)?,
                    source: r.get(4)?,
                    applied: r.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Per-meeting language override (`None` follows the app setting).
    pub fn meeting_language(&self, meeting_id: i64) -> Result<Option<String>, ContextError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT language FROM meetings WHERE id = ?1",
                [meeting_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    pub fn set_meeting_language(
        &self,
        meeting_id: i64,
        language: Option<&str>,
    ) -> Result<(), ContextError> {
        let language = language.filter(|l| !l.is_empty() && *l != "auto");
        self.conn().execute(
            "UPDATE meetings SET language = ?2 WHERE id = ?1",
            params![meeting_id, language],
        )?;
        Ok(())
    }

    /// Texts of the most recent meetings (for dictionary suggestions).
    pub fn recent_meeting_texts(&self, meetings: u32) -> Result<Vec<String>, ContextError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT group_concat(s.text, ' ') FROM meeting_segments s
             WHERE s.hidden = 0 AND s.meeting_id IN
                 (SELECT id FROM meetings ORDER BY created_at DESC LIMIT ?1)
             GROUP BY s.meeting_id",
        )?;
        let rows = stmt
            .query_map([meetings], |r| r.get::<_, Option<String>>(0))?
            .filter_map(Result::ok)
            .flatten()
            .collect();
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MeetingMode;

    #[test]
    fn corrections_are_marked_and_undoable_and_raw_text_is_kept() {
        let db = ContextDatabase::open_in_memory().expect("db");
        let m = db
            .create_meeting("Splunk sync", MeetingMode::OnlineCall, Some("Teams"))
            .expect("meeting");
        let you = db
            .add_meeting_speaker(m, "You", true, None, None)
            .expect("you");
        let seg = db
            .insert_meeting_segment_detailed(
                m,
                Some(you),
                0,
                2_000,
                "dat zit in de plunkdata",
                Some("mic"),
                None,
            )
            .expect("seg");
        let c = db
            .apply_meeting_correction(m, seg.id, "plunkdata", "Splunkdata", "llm")
            .expect("apply")
            .expect("applied");
        assert!(
            db.apply_meeting_correction(m, seg.id, "absent", "x", "llm")
                .expect("ok")
                .is_none()
        );
        let d = db.meeting_detail(m).expect("detail").expect("some");
        assert_eq!(d.segments[0].text, "dat zit in de Splunkdata");
        assert_eq!(d.corrections.len(), 1);
        assert!(d.corrections[0].applied);
        // Search finds the corrected text.
        assert_eq!(db.list_meetings("splunkdata", 10).expect("search").len(), 1);

        assert!(db.set_meeting_correction_applied(c, false).expect("undo"));
        let d = db.meeting_detail(m).expect("detail").expect("some");
        assert_eq!(d.segments[0].text, "dat zit in de plunkdata");
        assert!(!d.corrections[0].applied);
        assert!(db.set_meeting_correction_applied(c, true).expect("redo"));
        let raw: String = db
            .conn()
            .query_row(
                "SELECT raw_text FROM meeting_segments WHERE id = ?1",
                [seg.id],
                |r| r.get(0),
            )
            .expect("raw");
        assert_eq!(raw, "dat zit in de plunkdata");
    }

    #[test]
    fn split_hide_and_language() {
        let db = ContextDatabase::open_in_memory().expect("db");
        let m = db
            .create_meeting("t", MeetingMode::OnlineCall, None)
            .expect("meeting");
        let s1 = db
            .add_meeting_speaker(m, "Speaker 1", false, None, None)
            .expect("s1");
        let you = db
            .add_meeting_speaker(m, "You", true, None, None)
            .expect("you");
        let noise = db
            .insert_meeting_segment_detailed(
                m,
                Some(s1),
                0,
                1_500,
                "quiero hary human",
                Some("remote"),
                None,
            )
            .expect("noise");
        let long = db
            .insert_meeting_segment_detailed(
                m,
                Some(s1),
                120_000,
                140_000,
                "dus dat werkt ja precies",
                Some("remote"),
                Some("[]"),
            )
            .expect("long");
        db.insert_meeting_segment_detailed(
            m,
            Some(you),
            134_800,
            135_400,
            "Toch?",
            Some("mic"),
            None,
        )
        .expect("toch");
        let ids = db
            .split_meeting_segment(
                long.id,
                &[
                    (120_000, 135_600, "dus dat werkt".into(), None),
                    (135_600, 140_000, "ja precies".into(), None),
                ],
            )
            .expect("split");
        assert_eq!(ids.len(), 2);
        db.hide_meeting_segments(&[noise.id]).expect("hide");
        let d = db.meeting_detail(m).expect("detail").expect("some");
        let texts: Vec<&str> = d.segments.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, ["dus dat werkt", "Toch?", "ja precies"]);
        assert_eq!(d.blocks.len(), 3);
        assert_eq!(
            db.meeting_segment_extras(m).expect("extras")[1]
                .1
                .as_deref(),
            Some("mic")
        );

        assert_eq!(db.meeting_language(m).expect("lang"), None);
        db.set_meeting_language(m, Some("nl")).expect("set");
        assert_eq!(db.meeting_language(m).expect("lang").as_deref(), Some("nl"));
        db.set_meeting_language(m, Some("auto")).expect("set");
        assert_eq!(db.meeting_language(m).expect("lang"), None);
    }

    #[test]
    fn phrase_search_is_whole_word_and_utf8_safe() {
        assert_eq!(
            apply_replacement("de leen en de leening", "leen", "lane").as_deref(),
            Some("de lane en de leening")
        );
        assert_eq!(apply_replacement("kleen", "leen", "lane"), None);
        assert_eq!(
            apply_replacement("Ëmiël zegt Emiël", "Emiël", "Emiel").as_deref(),
            Some("Ëmiël zegt Emiel")
        );
        assert_eq!(find_phrase("ééé", "é"), None);
    }

    #[test]
    fn blocks_merge_only_without_other_speaker_between() {
        let segs = vec![
            (1, Some(1), 0, 2_000),
            (2, Some(1), 2_500, 4_000),
            (3, Some(2), 4_200, 5_000),
            (4, Some(1), 5_100, 6_000),
            (5, Some(2), 7_000, 8_000),
            (7, Some(1), 8_100, 8_500),
            (6, Some(2), 9_000, 9_500),
        ];
        let ids: Vec<Vec<i64>> = transcript_blocks(&segs)
            .iter()
            .map(|x| x.segment_ids.clone())
            .collect();
        assert_eq!(
            ids,
            vec![vec![1, 2], vec![3], vec![4], vec![5], vec![7], vec![6]]
        );
    }
}
