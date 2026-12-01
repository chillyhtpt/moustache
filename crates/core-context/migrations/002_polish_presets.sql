-- Moustache v2.1: AI Polish presets are now 'off' | 'local' | 'openrouter' | 'ollama'.
-- The direct 'anthropic' preset is removed. Rules that used it fall back to the
-- global AI Polish choice (NULL override). SQLite cannot alter a CHECK
-- constraint, so the table is rebuilt. Foreign keys are disabled by the
-- connection while migrations run, so history.applied_rule_id stays intact.

CREATE TABLE app_rules_v2 (
    id                  TEXT PRIMARY KEY,
    match_kind          TEXT NOT NULL CHECK (match_kind IN ('domain', 'bundle_or_exe', 'app_name')),
    pattern             TEXT NOT NULL COLLATE NOCASE,
    tone                TEXT NOT NULL DEFAULT 'natural',
    cleanup_level       TEXT NOT NULL DEFAULT 'balanced',
    custom_prompt       TEXT NOT NULL DEFAULT '',
    llm_preset_override TEXT CHECK (llm_preset_override IN ('off', 'local', 'openrouter', 'ollama')),
    llm_model_override  TEXT,
    vocabulary_boost    TEXT NOT NULL DEFAULT '[]',
    auto_enter          INTEGER NOT NULL DEFAULT 0,
    enabled             INTEGER NOT NULL DEFAULT 1,
    priority            INTEGER NOT NULL DEFAULT 100,
    created_at          INTEGER NOT NULL,
    updated_at          INTEGER NOT NULL,
    UNIQUE (match_kind, pattern)
);

INSERT INTO app_rules_v2 (
    id, match_kind, pattern, tone, cleanup_level, custom_prompt,
    llm_preset_override, llm_model_override, vocabulary_boost,
    auto_enter, enabled, priority, created_at, updated_at
)
SELECT
    id, match_kind, pattern, tone, cleanup_level, custom_prompt,
    CASE WHEN llm_preset_override IN ('openrouter', 'ollama') THEN llm_preset_override ELSE NULL END,
    CASE WHEN llm_preset_override = 'anthropic' THEN NULL ELSE llm_model_override END,
    vocabulary_boost, auto_enter, enabled, priority, created_at, updated_at
FROM app_rules;

DROP TABLE app_rules;
ALTER TABLE app_rules_v2 RENAME TO app_rules;
CREATE INDEX idx_app_rules_lookup ON app_rules(enabled, match_kind, priority);
