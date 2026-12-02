-- v2.4.2: Enrolled voice samples, self-voice marker, speaker match confidence,
-- and paste latency telemetry.

ALTER TABLE speaker_profiles ADD COLUMN is_self INTEGER NOT NULL DEFAULT 0;
ALTER TABLE meeting_speakers ADD COLUMN match_confidence TEXT NOT NULL DEFAULT 'high';
ALTER TABLE history ADD COLUMN paste_ms INTEGER NOT NULL DEFAULT 0;

CREATE TABLE speaker_samples (
    id          INTEGER PRIMARY KEY,
    profile_id  INTEGER NOT NULL REFERENCES speaker_profiles(id) ON DELETE CASCADE,
    embedding   BLOB    NOT NULL,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL
);
CREATE INDEX speaker_samples_profile_idx ON speaker_samples(profile_id);

-- Backfill existing centroids as removable voice samples.
INSERT INTO speaker_samples (profile_id, embedding, duration_ms, created_at)
SELECT id, embedding, 3000, created_at FROM speaker_profiles;
