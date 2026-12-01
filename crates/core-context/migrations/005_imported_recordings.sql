-- v2.3.0: recordings imported from audio/video files ("Import recording" and moustache-cli).
-- The original file is never copied; only its name and duration are kept.
ALTER TABLE meetings ADD COLUMN source_kind TEXT NOT NULL DEFAULT 'live'
    CHECK (source_kind IN ('live', 'imported_file'));
ALTER TABLE meetings ADD COLUMN source_file TEXT;
ALTER TABLE meetings ADD COLUMN duration_ms INTEGER;
