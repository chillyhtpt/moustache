//! Phase 3 meeting storage: meetings, per-meeting speakers, timestamped
//! transcript segments (FTS5 `meeting_segments_fts`) and enrolled voiceprints
//! (`speaker_profiles`).

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{ContextDatabase, ContextError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MeetingMode {
    /// Microphone ("You") plus system audio of the call.
    OnlineCall,
    /// One shared microphone; speakers are separated by voice.
    InPerson,
}

impl MeetingMode {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::OnlineCall => "online_call",
            Self::InPerson => "in_person",
        }
    }

    pub fn from_db_str(value: &str) -> Self {
        if value == "in_person" {
            Self::InPerson
        } else {
            Self::OnlineCall
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MeetingStatus {
    Recording,
    Refining,
    Ready,
    Failed,
}

impl MeetingStatus {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Recording => "recording",
            Self::Refining => "refining",
            Self::Ready => "ready",
            Self::Failed => "failed",
        }
    }

    pub fn from_db_str(value: &str) -> Self {
        match value {
            "recording" => Self::Recording,
            "refining" => Self::Refining,
            "failed" => Self::Failed,
            _ => Self::Ready,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MeetingSummary {
    #[specta(type = f64)]
    pub id: i64,
    #[specta(type = f64)]
    pub created_at: i64,
    #[specta(type = Option<f64>)]
    pub ended_at: Option<i64>,
    pub title: String,
    pub mode: MeetingMode,
    pub source_app: Option<String>,
    pub status: MeetingStatus,
    /// Matching transcript text when the list comes from a search.
    pub snippet: Option<String>,
    /// "live" (recorded by Moustache) or "imported_file".
    pub source_kind: String,
    /// Original file name of an imported recording (never the file itself).
    pub source_file: Option<String>,
    /// Recording length of an imported file.
    #[specta(type = Option<f64>)]
    pub duration_ms: Option<i64>,
}

/// A finished transcript of an imported file, saved in one transaction.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedMeeting {
    pub title: String,
    pub mode: MeetingMode,
    pub source_file: String,
    pub duration_ms: i64,
    /// (label, enrolled profile id, voiceprint)
    pub speakers: Vec<(String, Option<i64>, Option<Vec<f32>>)>,
    /// (index into `speakers`, start ms, end ms, text)
    pub segments: Vec<(usize, i64, i64, String)>,
    pub ai_notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MeetingSpeaker {
    #[specta(type = f64)]
    pub id: i64,
    pub label: String,
    #[specta(type = Option<f64>)]
    pub profile_id: Option<i64>,
    pub is_self: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MeetingSegment {
    #[specta(type = f64)]
    pub id: i64,
    #[specta(type = Option<f64>)]
    pub speaker_id: Option<i64>,
    #[specta(type = f64)]
    pub start_ms: i64,
    #[specta(type = f64)]
    pub end_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct MeetingDetail {
    pub meeting: MeetingSummary,
    pub user_notes: String,
    pub ai_notes: Option<String>,
    pub speakers: Vec<MeetingSpeaker>,
    pub segments: Vec<MeetingSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SpeakerProfile {
    #[specta(type = f64)]
    pub id: i64,
    pub name: String,
    pub samples: u32,
}

/// Little-endian f32 voiceprint blob.
pub fn embedding_to_blob(embedding: &[f32]) -> Vec<u8> {
    embedding.iter().flat_map(|v| v.to_le_bytes()).collect()
}

pub fn blob_to_embedding(blob: &[u8]) -> Vec<f32> {
    blob.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

fn l2_normalize(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > f32::EPSILON {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

const SUMMARY_COLUMNS: &str = "m.id, m.created_at, m.ended_at, m.title, m.mode, m.source_app, m.status, m.source_kind, m.source_file, m.duration_ms";
/// Number of columns in `SUMMARY_COLUMNS`.
const SUMMARY_LEN: usize = 10;

fn row_to_summary(
    row: &rusqlite::Row<'_>,
    snippet: Option<String>,
) -> rusqlite::Result<MeetingSummary> {
    Ok(MeetingSummary {
        id: row.get(0)?,
        created_at: row.get(1)?,
        ended_at: row.get(2)?,
        title: row.get(3)?,
        mode: MeetingMode::from_db_str(&row.get::<_, String>(4)?),
        source_app: row.get(5)?,
        status: MeetingStatus::from_db_str(&row.get::<_, String>(6)?),
        snippet,
        source_kind: row.get(7)?,
        source_file: row.get(8)?,
        duration_ms: row.get(9)?,
    })
}

/// FTS5 prefix query from free text (`"word"* AND "other"*`).
fn fts_query(input: &str) -> String {
    input
        .split_whitespace()
        .map(|w| w.replace('"', ""))
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{w}\"*"))
        .collect::<Vec<_>>()
        .join(" AND ")
}

impl ContextDatabase {
    pub fn create_meeting(
        &self,
        title: &str,
        mode: MeetingMode,
        source_app: Option<&str>,
    ) -> Result<i64, ContextError> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO meetings (created_at, title, mode, source_app, status)
             VALUES (unixepoch(), ?1, ?2, ?3, 'recording')",
            params![title, mode.as_db_str(), source_app],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Saves an imported recording with its speakers and transcript in one transaction.
    pub fn save_imported_meeting(&self, m: &ImportedMeeting) -> Result<i64, ContextError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO meetings (created_at, ended_at, title, mode, user_notes, ai_notes, status,
                                   source_kind, source_file, duration_ms)
             VALUES (unixepoch(), unixepoch(), ?1, ?2, '', ?3, 'ready', 'imported_file', ?4, ?5)",
            params![
                m.title,
                m.mode.as_db_str(),
                m.ai_notes,
                m.source_file,
                m.duration_ms
            ],
        )?;
        let meeting_id = tx.last_insert_rowid();
        let mut ids = Vec::with_capacity(m.speakers.len());
        for (label, profile, embedding) in &m.speakers {
            tx.execute(
                "INSERT INTO meeting_speakers (meeting_id, label, profile_id, is_self, embedding)
                 VALUES (?1, ?2, ?3, 0, ?4)",
                params![
                    meeting_id,
                    label,
                    profile,
                    embedding.as_deref().map(embedding_to_blob)
                ],
            )?;
            ids.push(tx.last_insert_rowid());
        }
        {
            let mut stmt = tx.prepare(
                "INSERT INTO meeting_segments (meeting_id, speaker_id, start_ms, end_ms, text)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for (speaker, start, end, text) in &m.segments {
                stmt.execute(params![meeting_id, ids.get(*speaker), start, end, text])?;
            }
        }
        tx.commit()?;
        Ok(meeting_id)
    }

    pub fn set_meeting_status(&self, id: i64, status: MeetingStatus) -> Result<(), ContextError> {
        self.conn().execute(
            "UPDATE meetings SET status = ?2,
                 ended_at = CASE WHEN ?2 != 'recording' AND ended_at IS NULL THEN unixepoch() ELSE ended_at END
             WHERE id = ?1",
            params![id, status.as_db_str()],
        )?;
        Ok(())
    }

    /// Meetings left in `recording` or `refining` after a crash become `ready`.
    pub fn recover_interrupted_meetings(&self) -> Result<usize, ContextError> {
        Ok(self.conn().execute(
            "UPDATE meetings SET status = 'ready', ended_at = COALESCE(ended_at, unixepoch())
             WHERE status IN ('recording', 'refining')",
            [],
        )?)
    }

    pub fn update_meeting_notes(&self, id: i64, user_notes: &str) -> Result<(), ContextError> {
        self.conn().execute(
            "UPDATE meetings SET user_notes = ?2 WHERE id = ?1",
            params![id, user_notes],
        )?;
        Ok(())
    }

    pub fn set_meeting_ai_notes(
        &self,
        id: i64,
        ai_notes: Option<&str>,
    ) -> Result<(), ContextError> {
        self.conn().execute(
            "UPDATE meetings SET ai_notes = ?2 WHERE id = ?1",
            params![id, ai_notes],
        )?;
        Ok(())
    }

    pub fn rename_meeting(&self, id: i64, title: &str) -> Result<(), ContextError> {
        self.conn().execute(
            "UPDATE meetings SET title = ?2 WHERE id = ?1",
            params![id, title],
        )?;
        Ok(())
    }

    pub fn delete_meeting(&self, id: i64) -> Result<(), ContextError> {
        self.conn()
            .execute("DELETE FROM meetings WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn add_meeting_speaker(
        &self,
        meeting_id: i64,
        label: &str,
        is_self: bool,
        profile_id: Option<i64>,
        embedding: Option<&[f32]>,
    ) -> Result<i64, ContextError> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO meeting_speakers (meeting_id, label, profile_id, is_self, embedding)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                meeting_id,
                label,
                profile_id,
                is_self,
                embedding.map(embedding_to_blob)
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn set_meeting_speaker_embedding(
        &self,
        speaker_id: i64,
        embedding: &[f32],
    ) -> Result<(), ContextError> {
        self.conn().execute(
            "UPDATE meeting_speakers SET embedding = ?2 WHERE id = ?1",
            params![speaker_id, embedding_to_blob(embedding)],
        )?;
        Ok(())
    }

    pub fn insert_meeting_segment(
        &self,
        meeting_id: i64,
        speaker_id: Option<i64>,
        start_ms: i64,
        end_ms: i64,
        text: &str,
    ) -> Result<MeetingSegment, ContextError> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO meeting_segments (meeting_id, speaker_id, start_ms, end_ms, text)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![meeting_id, speaker_id, start_ms, end_ms, text],
        )?;
        Ok(MeetingSegment {
            id: conn.last_insert_rowid(),
            speaker_id,
            start_ms,
            end_ms,
            text: text.to_owned(),
        })
    }

    /// Applies post-call speaker refinement in one transaction.
    pub fn reassign_segment_speakers(&self, changes: &[(i64, i64)]) -> Result<(), ContextError> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        {
            let mut stmt =
                tx.prepare("UPDATE meeting_segments SET speaker_id = ?2 WHERE id = ?1")?;
            for (segment_id, speaker_id) in changes {
                stmt.execute(params![segment_id, speaker_id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Removes speakers of a meeting that no segment uses any more.
    pub fn prune_unused_meeting_speakers(&self, meeting_id: i64) -> Result<(), ContextError> {
        self.conn().execute(
            "DELETE FROM meeting_speakers
             WHERE meeting_id = ?1 AND is_self = 0
               AND id NOT IN (SELECT speaker_id FROM meeting_segments
                              WHERE meeting_id = ?1 AND speaker_id IS NOT NULL)",
            [meeting_id],
        )?;
        Ok(())
    }

    /// Recent meetings, or meetings whose title, notes or transcript match `query`.
    pub fn list_meetings(
        &self,
        query: &str,
        limit: u32,
    ) -> Result<Vec<MeetingSummary>, ContextError> {
        let conn = self.conn();
        let limit = i64::from(limit.clamp(1, 500));
        let trimmed = query.trim();
        if trimmed.is_empty() {
            let mut stmt = conn.prepare(&format!(
                "SELECT {SUMMARY_COLUMNS} FROM meetings m ORDER BY m.created_at DESC, m.id DESC LIMIT ?1"
            ))?;
            let rows = stmt
                .query_map([limit], |r| row_to_summary(r, None))?
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(rows);
        }
        let like = format!("%{}%", trimmed.replace(['%', '_'], ""));
        let mut stmt = conn.prepare(&format!(
            "SELECT {SUMMARY_COLUMNS},
                    (SELECT snippet(meeting_segments_fts, 0, '', '', '...', 12)
                     FROM meeting_segments_fts JOIN meeting_segments s ON s.id = meeting_segments_fts.rowid
                     WHERE meeting_segments_fts MATCH ?1 AND s.meeting_id = m.id LIMIT 1) AS hit
             FROM meetings m
             WHERE m.id IN (SELECT s.meeting_id FROM meeting_segments_fts
                            JOIN meeting_segments s ON s.id = meeting_segments_fts.rowid
                            WHERE meeting_segments_fts MATCH ?1)
                OR m.title LIKE ?2 OR m.user_notes LIKE ?2 OR m.ai_notes LIKE ?2
             ORDER BY m.created_at DESC, m.id DESC LIMIT ?3"
        ))?;
        let rows = stmt
            .query_map(params![fts_query(trimmed), like, limit], |r| {
                let snippet: Option<String> = r.get(SUMMARY_LEN)?;
                row_to_summary(r, snippet)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn meeting_detail(&self, id: i64) -> Result<Option<MeetingDetail>, ContextError> {
        let conn = self.conn();
        let head = conn
            .query_row(
                &format!(
                    "SELECT {SUMMARY_COLUMNS}, m.user_notes, m.ai_notes FROM meetings m WHERE m.id = ?1"
                ),
                [id],
                |r| {
                    Ok((
                        row_to_summary(r, None)?,
                        r.get::<_, String>(SUMMARY_LEN)?,
                        r.get::<_, Option<String>>(SUMMARY_LEN + 1)?,
                    ))
                },
            )
            .optional()?;
        let Some((meeting, user_notes, ai_notes)) = head else {
            return Ok(None);
        };
        let mut stmt = conn.prepare(
            "SELECT id, label, profile_id, is_self FROM meeting_speakers WHERE meeting_id = ?1 ORDER BY is_self DESC, id",
        )?;
        let speakers = stmt
            .query_map([id], |r| {
                Ok(MeetingSpeaker {
                    id: r.get(0)?,
                    label: r.get(1)?,
                    profile_id: r.get(2)?,
                    is_self: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut stmt = conn.prepare(
            "SELECT id, speaker_id, start_ms, end_ms, text FROM meeting_segments
             WHERE meeting_id = ?1 ORDER BY start_ms, id",
        )?;
        let segments = stmt
            .query_map([id], |r| {
                Ok(MeetingSegment {
                    id: r.get(0)?,
                    speaker_id: r.get(1)?,
                    start_ms: r.get(2)?,
                    end_ms: r.get(3)?,
                    text: r.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(MeetingDetail {
            meeting,
            user_notes,
            ai_notes,
            speakers,
            segments,
        }))
    }

    /// Enrolled voiceprints: `(profile id, name, embedding)`.
    pub fn speaker_voiceprints(&self) -> Result<Vec<(i64, String, Vec<f32>)>, ContextError> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT id, name, embedding FROM speaker_profiles ORDER BY id")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    blob_to_embedding(&r.get::<_, Vec<u8>>(2)?),
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn list_speaker_profiles(&self) -> Result<Vec<SpeakerProfile>, ContextError> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT id, name, samples FROM speaker_profiles ORDER BY name")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SpeakerProfile {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    samples: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn delete_speaker_profile(&self, id: i64) -> Result<(), ContextError> {
        self.conn()
            .execute("DELETE FROM speaker_profiles WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Renames a meeting speaker. With a voiceprint, the name is also enrolled:
    /// the profile is created (or its voiceprint averaged with this one) so the
    /// voice is recognised in later meetings. Returns the profile id, if any.
    pub fn rename_meeting_speaker(
        &self,
        speaker_id: i64,
        name: &str,
    ) -> Result<Option<i64>, ContextError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(ContextError::Invalid("name is empty".into()));
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let (is_self, embedding): (bool, Option<Vec<u8>>) = tx.query_row(
            "SELECT is_self, embedding FROM meeting_speakers WHERE id = ?1",
            [speaker_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut profile_id = None;
        if !is_self && let Some(blob) = embedding.filter(|b| b.len() >= 4) {
            let new = blob_to_embedding(&blob);
            let existing: Option<(i64, Vec<u8>, u32)> = tx
                .query_row(
                    "SELECT id, embedding, samples FROM speaker_profiles WHERE name = ?1",
                    [name],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let id = match existing {
                Some((id, old_blob, samples)) => {
                    let old = blob_to_embedding(&old_blob);
                    let mut merged: Vec<f32> = if old.len() == new.len() {
                        let w = samples.max(1) as f32;
                        old.iter()
                            .zip(&new)
                            .map(|(o, n)| (o * w + n) / (w + 1.0))
                            .collect()
                    } else {
                        new.clone()
                    };
                    l2_normalize(&mut merged);
                    tx.execute(
                        "UPDATE speaker_profiles SET embedding = ?2, samples = samples + 1, updated_at = unixepoch()
                         WHERE id = ?1",
                        params![id, embedding_to_blob(&merged)],
                    )?;
                    id
                }
                None => {
                    let mut v = new;
                    l2_normalize(&mut v);
                    tx.execute(
                        "INSERT INTO speaker_profiles (name, embedding, samples, created_at, updated_at)
                         VALUES (?1, ?2, 1, unixepoch(), unixepoch())",
                        params![name, embedding_to_blob(&v)],
                    )?;
                    tx.last_insert_rowid()
                }
            };
            profile_id = Some(id);
        }
        tx.execute(
            "UPDATE meeting_speakers SET label = ?2, profile_id = COALESCE(?3, profile_id) WHERE id = ?1",
            params![speaker_id, name, profile_id],
        )?;
        tx.commit()?;
        Ok(profile_id)
    }

    /// Plain-text transcript ("[00:01:05] Anna: text") for notes and export.
    pub fn meeting_transcript_text(&self, id: i64) -> Result<String, ContextError> {
        let Some(detail) = self.meeting_detail(id)? else {
            return Ok(String::new());
        };
        Ok(format_transcript(&detail))
    }
}

/// Formats a transcript as "[hh:mm:ss] Speaker: text" lines.
pub fn format_transcript(detail: &MeetingDetail) -> String {
    let mut out = String::new();
    for seg in &detail.segments {
        let label = seg
            .speaker_id
            .and_then(|sid| detail.speakers.iter().find(|s| s.id == sid))
            .map_or("Unknown", |s| s.label.as_str());
        let secs = seg.start_ms.max(0) / 1000;
        out.push_str(&format!(
            "[{:02}:{:02}:{:02}] {label}: {}\n",
            secs / 3600,
            (secs / 60) % 60,
            secs % 60,
            seg.text.trim()
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meetings_round_trip_search_and_enrollment() {
        let db = ContextDatabase::open_in_memory().expect("db");
        let id = db
            .create_meeting("Weekly sync", MeetingMode::OnlineCall, Some("Teams"))
            .expect("create");
        let you = db
            .add_meeting_speaker(id, "You", true, None, None)
            .expect("you");
        let s1 = db
            .add_meeting_speaker(id, "Speaker 1", false, None, Some(&[0.6, 0.8, 0.0]))
            .expect("s1");
        db.insert_meeting_segment(
            id,
            Some(you),
            0,
            2_000,
            "Let us review the conveyor layout.",
        )
        .expect("seg");
        db.insert_meeting_segment(
            id,
            Some(s1),
            2_100,
            5_000,
            "The sorter at Schiphol is ready.",
        )
        .expect("seg");
        db.update_meeting_notes(id, "ask about sorter")
            .expect("notes");
        db.set_meeting_status(id, MeetingStatus::Ready)
            .expect("status");

        let hits = db.list_meetings("schiph", 10).expect("search");
        assert_eq!(hits.len(), 1);
        assert!(
            hits[0]
                .snippet
                .as_deref()
                .unwrap_or_default()
                .contains("Schiphol")
        );
        assert_eq!(
            db.list_meetings("sorter", 10).expect("notes search").len(),
            1
        );
        assert!(
            db.list_meetings("nothing-here", 10)
                .expect("miss")
                .is_empty()
        );
        assert!(db.list_meetings("a\"b (c", 10).is_ok());

        let profile = db.rename_meeting_speaker(s1, "Anna").expect("enroll");
        assert!(profile.is_some());
        let prints = db.speaker_voiceprints().expect("prints");
        assert_eq!(prints.len(), 1);
        assert_eq!(prints[0].1, "Anna");
        // Renaming "You" never enrolls a voiceprint.
        assert!(
            db.rename_meeting_speaker(you, "Me")
                .expect("self")
                .is_none()
        );

        let detail = db.meeting_detail(id).expect("detail").expect("some");
        assert_eq!(detail.meeting.status, MeetingStatus::Ready);
        assert!(detail.meeting.ended_at.is_some());
        let text = format_transcript(&detail);
        assert!(text.contains("[00:00:02] Anna: The sorter at Schiphol is ready."));

        db.delete_meeting(id).expect("delete");
        assert!(db.list_meetings("", 10).expect("list").is_empty());
        assert!(
            db.list_meetings("schiphol", 10)
                .expect("fts cleaned")
                .is_empty()
        );
    }

    #[test]
    fn embedding_blob_round_trip() {
        let v = vec![0.25f32, -1.5, 3.0];
        assert_eq!(blob_to_embedding(&embedding_to_blob(&v)), v);
    }

    #[test]
    fn imported_recording_is_saved_and_searchable() {
        let db = ContextDatabase::open_in_memory().expect("db");
        let id = db
            .save_imported_meeting(&ImportedMeeting {
                title: "Design review".into(),
                mode: MeetingMode::InPerson,
                source_file: "review.m4a".into(),
                duration_ms: 125_000,
                speakers: vec![
                    ("Anna".into(), None, Some(vec![1.0, 0.0])),
                    ("Speaker 2".into(), None, None),
                ],
                segments: vec![
                    (0, 0, 4_000, "The baggage sorter needs a new merge.".into()),
                    (1, 4_000, 9_000, "Agreed, plan it for March.".into()),
                ],
                ai_notes: Some("- Sorter merge in March".into()),
            })
            .expect("save");
        let hits = db.list_meetings("sorter", 10).expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source_kind, "imported_file");
        assert_eq!(hits[0].source_file.as_deref(), Some("review.m4a"));
        assert_eq!(hits[0].duration_ms, Some(125_000));
        let d = db.meeting_detail(id).expect("detail").expect("some");
        assert_eq!(d.meeting.status, MeetingStatus::Ready);
        assert_eq!(d.speakers.len(), 2);
        assert_eq!(d.ai_notes.as_deref(), Some("- Sorter merge in March"));
        assert!(format_transcript(&d).contains("Anna: The baggage sorter"));
    }
}
