-- v2.2.0 Phase 3: bot-less meetings (Online Call + In-Person shared mic),
-- speaker voiceprints and FTS5 transcript search.

CREATE TABLE meetings (
    id          INTEGER PRIMARY KEY,
    created_at  INTEGER NOT NULL,
    ended_at    INTEGER,
    title       TEXT    NOT NULL,
    mode        TEXT    NOT NULL CHECK (mode IN ('online_call', 'in_person')),
    source_app  TEXT,
    user_notes  TEXT    NOT NULL DEFAULT '',
    ai_notes    TEXT,
    status      TEXT    NOT NULL DEFAULT 'recording'
                CHECK (status IN ('recording', 'refining', 'ready', 'failed'))
);
CREATE INDEX meetings_created_idx ON meetings(created_at DESC);

-- Enrolled voices. `embedding` is a little-endian f32 CAM++ voiceprint (L2-normalised mean).
CREATE TABLE speaker_profiles (
    id          INTEGER PRIMARY KEY,
    name        TEXT    NOT NULL UNIQUE COLLATE NOCASE,
    embedding   BLOB    NOT NULL,
    samples     INTEGER NOT NULL DEFAULT 1,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);

-- Speakers of one meeting ("You", "Speaker 1", or an enrolled name).
CREATE TABLE meeting_speakers (
    id          INTEGER PRIMARY KEY,
    meeting_id  INTEGER NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
    label       TEXT    NOT NULL,
    profile_id  INTEGER REFERENCES speaker_profiles(id) ON DELETE SET NULL,
    is_self     INTEGER NOT NULL DEFAULT 0,
    embedding   BLOB
);
CREATE INDEX meeting_speakers_meeting_idx ON meeting_speakers(meeting_id);

CREATE TABLE meeting_segments (
    id          INTEGER PRIMARY KEY,
    meeting_id  INTEGER NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
    speaker_id  INTEGER REFERENCES meeting_speakers(id) ON DELETE SET NULL,
    start_ms    INTEGER NOT NULL,
    end_ms      INTEGER NOT NULL,
    text        TEXT    NOT NULL
);
CREATE INDEX meeting_segments_meeting_idx ON meeting_segments(meeting_id, start_ms);

CREATE VIRTUAL TABLE meeting_segments_fts USING fts5(
    text,
    content = 'meeting_segments',
    content_rowid = 'id',
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER meeting_segments_ai AFTER INSERT ON meeting_segments BEGIN
    INSERT INTO meeting_segments_fts(rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER meeting_segments_ad AFTER DELETE ON meeting_segments BEGIN
    INSERT INTO meeting_segments_fts(meeting_segments_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;
CREATE TRIGGER meeting_segments_au AFTER UPDATE ON meeting_segments BEGIN
    INSERT INTO meeting_segments_fts(meeting_segments_fts, rowid, text) VALUES ('delete', old.id, old.text);
    INSERT INTO meeting_segments_fts(rowid, text) VALUES (new.id, new.text);
END;
