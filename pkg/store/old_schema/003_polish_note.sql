-- v2.1.2: why AI Polish did not run for a dictation (timeout, model loading, error).
-- NULL means AI Polish ran, or it was off by choice.
ALTER TABLE history ADD COLUMN polish_note TEXT;
