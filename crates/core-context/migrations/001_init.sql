-- Moustache v2 — Initial SQLite Schema (WAL + Foreign Keys + FTS5)
-- Phase 3 meeting tables (`meetings`, `meeting_segments`, `speaker_profiles`,
-- `meetings_fts`) live in `002_meetings.sql` during Phase 3.

CREATE TABLE settings (
    key        TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE models (
    id              TEXT PRIMARY KEY,
    tier            TEXT NOT NULL CHECK (tier IN ('session_hot', 'on_demand_ttl', 'meeting_only_ttl')),
    version_tag     TEXT NOT NULL,
    install_dir     TEXT NOT NULL,
    verified_sha256 INTEGER NOT NULL DEFAULT 0,
    size_bytes      INTEGER NOT NULL DEFAULT 0,
    last_used_at    INTEGER
);

CREATE TABLE app_rules (
    id                  TEXT PRIMARY KEY,
    match_kind          TEXT NOT NULL CHECK (match_kind IN ('domain', 'bundle_or_exe', 'app_name')),
    pattern             TEXT NOT NULL COLLATE NOCASE,
    tone                TEXT NOT NULL DEFAULT 'natural',
    cleanup_level       TEXT NOT NULL DEFAULT 'balanced',
    custom_prompt       TEXT NOT NULL DEFAULT '',
    llm_preset_override TEXT CHECK (llm_preset_override IN ('anthropic', 'openrouter', 'ollama')),
    llm_model_override  TEXT,
    vocabulary_boost    TEXT NOT NULL DEFAULT '[]',
    auto_enter          INTEGER NOT NULL DEFAULT 0,
    enabled             INTEGER NOT NULL DEFAULT 1,
    priority            INTEGER NOT NULL DEFAULT 100,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    UNIQUE (match_kind, pattern)
);

CREATE INDEX idx_app_rules_lookup ON app_rules(enabled, match_kind, priority);

CREATE TABLE dictionary (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    term         TEXT NOT NULL,
    misspelling  TEXT,
    phonetic_key TEXT NOT NULL DEFAULT '',
    source       TEXT NOT NULL CHECK (source IN ('manual', 'auto_learn', 'app_rule')),
    pinned       INTEGER NOT NULL DEFAULT 0,
    uses         INTEGER NOT NULL DEFAULT 0,
    created_at   INTEGER NOT NULL
);

CREATE UNIQUE INDEX idx_dictionary_unique
    ON dictionary(misspelling IS NOT NULL, IFNULL(misspelling, term) COLLATE NOCASE);

CREATE TABLE dictionary_rejected (
    term       TEXT PRIMARY KEY COLLATE NOCASE,
    created_at INTEGER NOT NULL
);

CREATE TABLE learned_candidates (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    old_text    TEXT NOT NULL COLLATE NOCASE,
    new_text    TEXT NOT NULL,
    context_app TEXT NOT NULL DEFAULT '',
    occurrences INTEGER NOT NULL DEFAULT 1,
    promoted    INTEGER NOT NULL DEFAULT 0,
    last_seen_at INTEGER NOT NULL,
    UNIQUE (old_text, new_text)
);

CREATE TABLE snippets (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    trigger    TEXT NOT NULL UNIQUE COLLATE NOCASE,
    expansion  TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE history (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at   INTEGER NOT NULL,
    mode         TEXT NOT NULL CHECK (mode IN ('push_to_talk', 'hands_free')),
    app_name     TEXT NOT NULL DEFAULT '',
    bundle_or_exe TEXT NOT NULL DEFAULT '',
    browser_domain TEXT,
    applied_rule_id TEXT REFERENCES app_rules(id) ON DELETE SET NULL,
    raw_text     TEXT NOT NULL,
    final_text   TEXT NOT NULL,
    language     TEXT,
    stt_provider TEXT NOT NULL,
    llm_provider TEXT,
    audio_ms     INTEGER NOT NULL DEFAULT 0,
    stt_ms       INTEGER NOT NULL DEFAULT 0,
    llm_ms       INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX idx_history_created ON history(created_at DESC);

CREATE VIRTUAL TABLE history_fts USING fts5(
    raw_text,
    final_text,
    app_name,
    content='history',
    content_rowid='id',
    tokenize='unicode61'
);

CREATE TRIGGER history_ai AFTER INSERT ON history BEGIN
    INSERT INTO history_fts(rowid, raw_text, final_text, app_name)
    VALUES (new.id, new.raw_text, new.final_text, new.app_name);
END;

CREATE TRIGGER history_ad AFTER DELETE ON history BEGIN
    INSERT INTO history_fts(history_fts, rowid, raw_text, final_text, app_name)
    VALUES ('delete', old.id, old.raw_text, old.final_text, old.app_name);
END;

CREATE TRIGGER history_au AFTER UPDATE ON history BEGIN
    INSERT INTO history_fts(history_fts, rowid, raw_text, final_text, app_name)
    VALUES ('delete', old.id, old.raw_text, old.final_text, old.app_name);
    INSERT INTO history_fts(rowid, raw_text, final_text, app_name)
    VALUES (new.id, new.raw_text, new.final_text, new.app_name);
END;
