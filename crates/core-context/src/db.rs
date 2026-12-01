//! Embedded SQLite database (`rusqlite` + `rusqlite_migration`) with
//! strict WAL mode, `PRAGMA foreign_keys = ON`, and FTS5 full-text search.

use std::path::Path;
use std::sync::{LazyLock, Mutex, MutexGuard};

use core_voice::LlmPreset;
use rusqlite::{Connection, OptionalExtension, params};
use rusqlite_migration::{M, Migrations};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AppRule, DictionaryEntry, MatchKind};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    #[specta(type = f64)]
    pub id: i64,
    #[specta(type = f64)]
    pub created_at: i64,
    pub mode: String,
    pub app_name: String,
    pub final_text: String,
    pub raw_text: String,
    pub language: Option<String>,
    pub stt_provider: String,
    pub llm_provider: Option<String>,
}

#[derive(Debug, Clone)]
pub struct HistoryInsert {
    pub mode: String,
    pub app_name: String,
    pub bundle_or_exe: String,
    pub browser_domain: Option<String>,
    pub applied_rule_id: Option<String>,
    pub raw_text: String,
    pub final_text: String,
    pub language: Option<String>,
    pub stt_provider: String,
    pub llm_provider: Option<String>,
    pub audio_ms: i64,
    pub stt_ms: i64,
    pub llm_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LearnedCandidate {
    #[specta(type = f64)]
    pub id: i64,
    pub old_text: String,
    pub new_text: String,
    pub context_app: String,
    pub occurrences: u32,
    pub promoted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SnippetEntry {
    #[specta(type = f64)]
    pub id: i64,
    pub trigger: String,
    pub expansion: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ContextError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("migration error: {0}")]
    Migration(#[from] rusqlite_migration::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

static MIGRATIONS: LazyLock<Migrations<'static>> =
    LazyLock::new(|| Migrations::new(vec![M::up(include_str!("../migrations/001_init.sql"))]));

pub struct ContextDatabase {
    conn: Mutex<Connection>,
}

impl ContextDatabase {
    pub fn open(path: &Path) -> Result<Self, ContextError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let conn = Connection::open(path)?;
        Self::init_connection(conn)
    }

    pub fn open_in_memory() -> Result<Self, ContextError> {
        let conn = Connection::open_in_memory()?;
        Self::init_connection(conn)
    }

    fn init_connection(mut conn: Connection) -> Result<Self, ContextError> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        MIGRATIONS.to_latest(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn load_settings_json(&self, key: &str) -> Result<Option<String>, ContextError> {
        Ok(self
            .conn()
            .query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                [key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn save_settings_json(&self, key: &str, value_json: &str) -> Result<(), ContextError> {
        self.conn().execute(
            "INSERT INTO settings (key, value_json, updated_at)
             VALUES (?1, ?2, unixepoch())
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
            params![key, value_json],
        )?;
        Ok(())
    }

    pub fn list_app_rules(&self) -> Result<Vec<AppRule>, ContextError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, match_kind, pattern, tone, cleanup_level, custom_prompt,
                    llm_preset_override, llm_model_override, vocabulary_boost,
                    auto_enter, enabled, priority
             FROM app_rules
             ORDER BY priority ASC, pattern ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                let kind_str: String = row.get(1)?;
                let match_kind = match kind_str.as_str() {
                    "domain" => MatchKind::Domain,
                    "bundle_or_exe" => MatchKind::BundleOrExe,
                    _ => MatchKind::AppName,
                };
                let preset_str: Option<String> = row.get(6)?;
                let llm_preset_override = preset_str.and_then(|s| match s.as_str() {
                    "anthropic" => Some(LlmPreset::Anthropic),
                    "openrouter" => Some(LlmPreset::OpenRouter),
                    "ollama" => Some(LlmPreset::Ollama),
                    _ => None,
                });
                let vocab_raw: String = row.get(8)?;
                let vocabulary_boost: Vec<String> =
                    serde_json::from_str(&vocab_raw).unwrap_or_default();
                Ok(AppRule {
                    id: row.get(0)?,
                    match_kind,
                    pattern: row.get(2)?,
                    tone: row.get(3)?,
                    cleanup_level: row.get(4)?,
                    custom_prompt: row.get(5)?,
                    llm_preset_override,
                    llm_model_override: row.get(7)?,
                    vocabulary_boost,
                    auto_enter: row.get::<_, i64>(9)? != 0,
                    enabled: row.get::<_, i64>(10)? != 0,
                    priority: row.get(11)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_app_rule(&self, rule: &AppRule) -> Result<(), ContextError> {
        let kind_str = match rule.match_kind {
            MatchKind::Domain => "domain",
            MatchKind::BundleOrExe => "bundle_or_exe",
            MatchKind::AppName => "app_name",
        };
        let preset_str = rule.llm_preset_override.map(|p| match p {
            LlmPreset::Anthropic => "anthropic",
            LlmPreset::OpenRouter => "openrouter",
            LlmPreset::Ollama => "ollama",
        });
        let vocab_json = serde_json::to_string(&rule.vocabulary_boost)?;
        self.conn().execute(
            "INSERT INTO app_rules (
                id, match_kind, pattern, tone, cleanup_level, custom_prompt,
                llm_preset_override, llm_model_override, vocabulary_boost,
                auto_enter, enabled, priority, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, unixepoch(), unixepoch())
             ON CONFLICT(id) DO UPDATE SET
                match_kind = excluded.match_kind,
                pattern = excluded.pattern,
                tone = excluded.tone,
                cleanup_level = excluded.cleanup_level,
                custom_prompt = excluded.custom_prompt,
                llm_preset_override = excluded.llm_preset_override,
                llm_model_override = excluded.llm_model_override,
                vocabulary_boost = excluded.vocabulary_boost,
                auto_enter = excluded.auto_enter,
                enabled = excluded.enabled,
                priority = excluded.priority,
                updated_at = excluded.updated_at",
            params![
                rule.id,
                kind_str,
                rule.pattern.trim(),
                rule.tone,
                rule.cleanup_level,
                rule.custom_prompt,
                preset_str,
                rule.llm_model_override,
                vocab_json,
                i64::from(rule.auto_enter),
                i64::from(rule.enabled),
                rule.priority
            ],
        )?;
        Ok(())
    }

    pub fn delete_app_rule(&self, id: &str) -> Result<(), ContextError> {
        self.conn()
            .execute("DELETE FROM app_rules WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn list_dictionary(&self) -> Result<Vec<DictionaryEntry>, ContextError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, term, misspelling, phonetic_key, pinned, uses
             FROM dictionary
             ORDER BY pinned DESC, uses DESC, term COLLATE NOCASE ASC",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(DictionaryEntry {
                    id: row.get(0)?,
                    term: row.get(1)?,
                    misspelling: row.get(2)?,
                    phonetic_key: row.get(3)?,
                    pinned: row.get::<_, i64>(4)? != 0,
                    uses: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_dictionary_entry(
        &self,
        term: &str,
        misspelling: Option<&str>,
        phonetic_key: &str,
        source: &str,
        pinned: bool,
    ) -> Result<(), ContextError> {
        let term = term.trim();
        let misspelling = misspelling.map(str::trim).filter(|s| !s.is_empty());
        self.conn().execute(
            "INSERT INTO dictionary (term, misspelling, phonetic_key, source, pinned, uses, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, 0, unixepoch())
             ON CONFLICT DO UPDATE SET
                term = excluded.term,
                phonetic_key = excluded.phonetic_key,
                pinned = excluded.pinned",
            params![term, misspelling, phonetic_key, source, i64::from(pinned)],
        )?;
        Ok(())
    }

    pub fn delete_dictionary_entry(&self, id: i64, reject: bool) -> Result<(), ContextError> {
        let conn = self.conn();
        if reject
            && let Some(term) = conn
                .query_row("SELECT term FROM dictionary WHERE id = ?1", [id], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?
        {
            conn.execute(
                "INSERT OR IGNORE INTO dictionary_rejected (term, created_at) VALUES (?1, unixepoch())",
                [term],
            )?;
        }
        conn.execute("DELETE FROM dictionary WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn is_term_rejected(&self, term: &str) -> Result<bool, ContextError> {
        let found: Option<String> = self
            .conn()
            .query_row(
                "SELECT term FROM dictionary_rejected WHERE term = ?1",
                [term.trim()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    /// Records a post-paste correction `(old -> new)`. Auto-promotes into `dictionary`
    /// once `occurrences >= 2` (or immediately on strong phonetic similarity), unless
    /// previously rejected by the user.
    pub fn record_learned_candidate(
        &self,
        old_text: &str,
        new_text: &str,
        context_app: &str,
        phonetic_key: &str,
        auto_promote_immediately: bool,
    ) -> Result<bool, ContextError> {
        if self.is_term_rejected(new_text)? {
            return Ok(false);
        }
        let conn = self.conn();
        conn.execute(
            "INSERT INTO learned_candidates (old_text, new_text, context_app, occurrences, promoted, last_seen_at)
             VALUES (?1, ?2, ?3, 1, 0, unixepoch())
             ON CONFLICT(old_text, new_text) DO UPDATE SET
                occurrences = learned_candidates.occurrences + 1,
                context_app = excluded.context_app,
                last_seen_at = excluded.last_seen_at",
            params![old_text.trim(), new_text.trim(), context_app],
        )?;

        let (occ, already): (u32, i64) = conn.query_row(
            "SELECT occurrences, promoted FROM learned_candidates WHERE old_text = ?1 AND new_text = ?2",
            params![old_text.trim(), new_text.trim()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;

        if already == 0 && (occ >= 2 || auto_promote_immediately) {
            conn.execute(
                "UPDATE learned_candidates SET promoted = 1 WHERE old_text = ?1 AND new_text = ?2",
                params![old_text.trim(), new_text.trim()],
            )?;
            drop(conn);
            self.upsert_dictionary_entry(
                new_text.trim(),
                Some(old_text.trim()),
                phonetic_key,
                "auto_learn",
                false,
            )?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn list_learned_candidates(&self) -> Result<Vec<LearnedCandidate>, ContextError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, old_text, new_text, context_app, occurrences, promoted
             FROM learned_candidates
             ORDER BY promoted ASC, last_seen_at DESC
             LIMIT 100",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(LearnedCandidate {
                    id: row.get(0)?,
                    old_text: row.get(1)?,
                    new_text: row.get(2)?,
                    context_app: row.get(3)?,
                    occurrences: row.get(4)?,
                    promoted: row.get::<_, i64>(5)? != 0,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn promote_candidate(&self, id: i64, phonetic_key: &str) -> Result<(), ContextError> {
        let pair: Option<(String, String)> = self
            .conn()
            .query_row(
                "SELECT old_text, new_text FROM learned_candidates WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((old, new)) = pair {
            self.conn().execute(
                "UPDATE learned_candidates SET promoted = 1 WHERE id = ?1",
                [id],
            )?;
            self.upsert_dictionary_entry(&new, Some(&old), phonetic_key, "auto_learn", false)?;
        }
        Ok(())
    }

    pub fn reject_candidate(&self, id: i64) -> Result<(), ContextError> {
        let term: Option<String> = self
            .conn()
            .query_row(
                "SELECT new_text FROM learned_candidates WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        let conn = self.conn();
        if let Some(t) = term {
            conn.execute(
                "INSERT OR IGNORE INTO dictionary_rejected (term, created_at) VALUES (?1, unixepoch())",
                [t],
            )?;
        }
        conn.execute("DELETE FROM learned_candidates WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn list_snippets(&self) -> Result<Vec<SnippetEntry>, ContextError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, trigger, expansion FROM snippets ORDER BY trigger COLLATE NOCASE ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SnippetEntry {
                    id: r.get(0)?,
                    trigger: r.get(1)?,
                    expansion: r.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_snippet(&self, trigger: &str, expansion: &str) -> Result<(), ContextError> {
        self.conn().execute(
            "INSERT INTO snippets (trigger, expansion, created_at, updated_at)
             VALUES (?1, ?2, unixepoch(), unixepoch())
             ON CONFLICT(trigger) DO UPDATE SET
                expansion = excluded.expansion,
                updated_at = excluded.updated_at",
            params![trigger.trim(), expansion],
        )?;
        Ok(())
    }

    pub fn delete_snippet(&self, id: i64) -> Result<(), ContextError> {
        self.conn()
            .execute("DELETE FROM snippets WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn insert_history(&self, item: &HistoryInsert) -> Result<HistoryItem, ContextError> {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO history (
                created_at, mode, app_name, bundle_or_exe, browser_domain,
                applied_rule_id, raw_text, final_text, language, stt_provider,
                llm_provider, audio_ms, stt_ms, llm_ms
             ) VALUES (unixepoch(), ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                item.mode,
                item.app_name,
                item.bundle_or_exe,
                item.browser_domain,
                item.applied_rule_id,
                item.raw_text,
                item.final_text,
                item.language,
                item.stt_provider,
                item.llm_provider,
                item.audio_ms,
                item.stt_ms,
                item.llm_ms,
            ],
        )?;
        let row_id = conn.last_insert_rowid();
        let inserted = conn.query_row(
            "SELECT id, created_at, mode, app_name, final_text, raw_text, language, stt_provider, llm_provider
             FROM history WHERE id = ?1",
            [row_id],
            row_to_history,
        )?;
        Ok(inserted)
    }

    pub fn search_history(
        &self,
        query: &str,
        limit: u32,
    ) -> Result<Vec<HistoryItem>, ContextError> {
        let conn = self.conn();
        let trimmed = query.trim();
        let limit = i64::from(limit.clamp(1, 200));
        if trimmed.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT id, created_at, mode, app_name, final_text, raw_text, language, stt_provider, llm_provider
                 FROM history ORDER BY created_at DESC, id DESC LIMIT ?1",
            )?;
            let rows = stmt
                .query_map([limit], row_to_history)?
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(rows);
        }
        let mut stmt = conn.prepare(
            "SELECT h.id, h.created_at, h.mode, h.app_name, h.final_text, h.raw_text, h.language, h.stt_provider, h.llm_provider
             FROM history h
             JOIN history_fts f ON f.rowid = h.id
             WHERE history_fts MATCH ?1
             ORDER BY bm25(history_fts)
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![trimmed, limit], row_to_history)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

fn row_to_history(row: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryItem> {
    Ok(HistoryItem {
        id: row.get(0)?,
        created_at: row.get(1)?,
        mode: row.get(2)?,
        app_name: row.get(3)?,
        final_text: row.get(4)?,
        raw_text: row.get(5)?,
        language: row.get(6)?,
        stt_provider: row.get(7)?,
        llm_provider: row.get(8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_apply_and_fts5_indexes_history() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = ContextDatabase::open(&dir.path().join("moustache.sqlite")).expect("open");
        let conn = db.conn();

        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .expect("journal_mode");
        assert_eq!(mode.to_lowercase(), "wal");

        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
            .expect("foreign_keys");
        assert_eq!(fk, 1);
        drop(conn);

        db.insert_history(&HistoryInsert {
            mode: "push_to_talk".into(),
            app_name: "Slack".into(),
            bundle_or_exe: "slack.exe".into(),
            browser_domain: None,
            applied_rule_id: None,
            raw_text: "deploy cooper netties".into(),
            final_text: "Deploy Kubernetes".into(),
            language: Some("en".into()),
            stt_provider: "parakeet-tdt-v3".into(),
            llm_provider: Some("anthropic".into()),
            audio_ms: 1400,
            stt_ms: 95,
            llm_ms: 210,
        })
        .expect("insert history");

        let items = db.search_history("Kubernetes", 10).expect("search_history");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].final_text, "Deploy Kubernetes");
    }

    #[test]
    fn app_rules_dictionary_and_auto_learn_promote_on_repeat() {
        let db = ContextDatabase::open_in_memory().expect("open");
        let rule = AppRule {
            id: "slack-work".into(),
            match_kind: MatchKind::BundleOrExe,
            pattern: "slack.exe".into(),
            tone: "casual".into(),
            cleanup_level: "balanced".into(),
            custom_prompt: String::new(),
            llm_preset_override: Some(LlmPreset::Anthropic),
            llm_model_override: None,
            vocabulary_boost: vec!["Moustache".into()],
            auto_enter: false,
            enabled: true,
            priority: 10,
        };
        db.upsert_app_rule(&rule).expect("upsert rule");
        assert_eq!(db.list_app_rules().expect("list").len(), 1);

        let first = db
            .record_learned_candidate("super base", "Supabase", "Slack", "SPRB", false)
            .expect("1st learn");
        assert!(!first);
        let second = db
            .record_learned_candidate("super base", "Supabase", "Slack", "SPRB", false)
            .expect("2nd learn");
        assert!(second, "repeats promote automatically into dictionary");
        let dict = db.list_dictionary().expect("dict");
        assert_eq!(dict.len(), 1);
        assert_eq!(dict[0].term, "Supabase");
        assert_eq!(dict[0].misspelling.as_deref(), Some("super base"));
    }
}
