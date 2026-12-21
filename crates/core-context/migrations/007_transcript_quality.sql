-- v2.4.9: transcript quality. The recognizer text is kept unchanged in
-- `raw_text`; `text` shows it with the applied corrections. Every correction is
-- a marked, undoable change. Word timings allow splitting a segment where
-- another speaker cuts in. Hidden segments (start-of-meeting noise) are kept
-- but not shown.

ALTER TABLE meeting_segments ADD COLUMN raw_text TEXT;
ALTER TABLE meeting_segments ADD COLUMN words_json TEXT;
ALTER TABLE meeting_segments ADD COLUMN channel TEXT;
ALTER TABLE meeting_segments ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
UPDATE meeting_segments SET raw_text = text WHERE raw_text IS NULL;

-- Per-meeting language override ('nl', 'en', ...). NULL follows the setting.
ALTER TABLE meetings ADD COLUMN language TEXT;

CREATE TABLE meeting_corrections (
    id          INTEGER PRIMARY KEY,
    meeting_id  INTEGER NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
    segment_id  INTEGER NOT NULL REFERENCES meeting_segments(id) ON DELETE CASCADE,
    old_text    TEXT    NOT NULL,
    new_text    TEXT    NOT NULL,
    -- 'dictionary', 'llm' or 'redecode'
    source      TEXT    NOT NULL,
    applied     INTEGER NOT NULL DEFAULT 1,
    created_at  INTEGER NOT NULL
);
CREATE INDEX meeting_corrections_meeting_idx ON meeting_corrections(meeting_id, segment_id);
