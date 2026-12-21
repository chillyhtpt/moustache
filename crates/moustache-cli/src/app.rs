//! The shared backend of the CLI commands and the MCP tools: the same models,
//! database and settings as the Moustache app, without Tauri.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use core_audio::{AudioReport, inspect_audio};
use core_context::{ContextDatabase, HistoryItem, MeetingDetail, MeetingSummary};
use core_meetings::{
    FileImportRequest, ImportContext, ImportError, ImportProgress, ImportResult, LocalTranscriber,
    run_file_import,
};
use core_platform::{DiagnosticsReport, collect_diagnostics_report};
use core_voice::{
    FileModelManager, LlmConfig, LlmPreset, LlmProvider, LocalLlmEngine, LocalLlmProvider,
    LocalParakeetStt, LocalWhisperTurboStt, MeetingModels, ModelId, ModelLifecycleManager,
    OpenAiCompatProvider, keyring_account_name, migrate_legacy_llm_json, read_api_key,
};
use serde::Serialize;

/// Folder of the Moustache app data (`%LOCALAPPDATA%\com.moustache.desktop`).
pub const APP_IDENTIFIER: &str = "com.moustache.desktop";

pub fn default_data_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.data_local_dir().join(APP_IDENTIFIER))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelLine {
    pub id: String,
    pub name: String,
    pub installed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub version: String,
    pub data_dir: String,
    pub database: String,
    pub models: Vec<ModelLine>,
    pub dictionary_terms: usize,
    pub enrolled_speakers: Vec<String>,
    pub meetings: usize,
    pub ai_notes: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResults {
    pub meetings: Vec<MeetingSummary>,
    pub dictations: Vec<HistoryItem>,
}

pub struct Backend {
    pub data_dir: PathBuf,
    pub db: ContextDatabase,
    pub models: Arc<FileModelManager>,
    parakeet: LocalParakeetStt,
    whisper: LocalWhisperTurboStt,
    speakers: Arc<MeetingModels>,
    local_llm: Arc<LocalLlmEngine>,
}

impl Backend {
    pub fn open(data_dir: PathBuf) -> Result<Self, String> {
        let db_path = data_dir.join("data").join("moustache.db");
        let db = ContextDatabase::open(&db_path)
            .map_err(|e| format!("cannot open {}: {e}", db_path.display()))?;
        let models = Arc::new(FileModelManager::new(data_dir.join("models")));
        Ok(Self {
            parakeet: LocalParakeetStt::new(Arc::clone(&models)),
            whisper: LocalWhisperTurboStt::new(Arc::clone(&models)),
            speakers: Arc::new(MeetingModels::new(Arc::clone(&models))),
            local_llm: Arc::new(LocalLlmEngine::new(Arc::clone(&models))),
            data_dir,
            db,
            models,
        })
    }

    fn llm_config(&self) -> LlmConfig {
        self.db
            .load_settings_json("app")
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
            .and_then(|mut v| {
                let llm = v.get_mut("llm")?;
                migrate_legacy_llm_json(llm);
                serde_json::from_value::<LlmConfig>(llm.clone()).ok()
            })
            .unwrap_or_default()
    }

    /// The AI provider set in the app, when it is usable from here.
    pub fn notes_provider(&self) -> Option<Box<dyn LlmProvider>> {
        let llm = self.llm_config();
        match llm.preset {
            LlmPreset::Off => None,
            LlmPreset::Local => self.local_llm.is_available(llm.local_tier).then(|| {
                Box::new(LocalLlmProvider::new(
                    Arc::clone(&self.local_llm),
                    llm.local_tier,
                )) as Box<dyn LlmProvider>
            }),
            LlmPreset::OpenRouter => keyring_account_name(LlmPreset::OpenRouter)
                .and_then(read_api_key)
                .map(|key| {
                    Box::new(OpenAiCompatProvider::openrouter(
                        key,
                        llm.remote_model(LlmPreset::OpenRouter).to_owned(),
                    )) as Box<dyn LlmProvider>
                }),
            LlmPreset::Ollama => Some(Box::new(OpenAiCompatProvider::ollama(
                llm.ollama_base_url.as_deref(),
                llm.remote_model(LlmPreset::Ollama).to_owned(),
            ))),
        }
    }

    pub async fn status(&self) -> Status {
        let models = self
            .models
            .list_all()
            .await
            .into_iter()
            .map(|m| ModelLine {
                id: serde_json::to_value(m.id)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                name: m.display_name,
                installed: m.installed,
            })
            .collect();
        let llm = self.llm_config();
        Status {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            data_dir: self.data_dir.display().to_string(),
            database: self
                .data_dir
                .join("data")
                .join("moustache.db")
                .display()
                .to_string(),
            models,
            dictionary_terms: self.db.list_dictionary().map(|d| d.len()).unwrap_or(0),
            enrolled_speakers: self
                .db
                .list_speaker_profiles()
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.name)
                .collect(),
            meetings: self.db.list_meetings("", 500).map(|m| m.len()).unwrap_or(0),
            ai_notes: match (llm.preset, self.notes_provider().is_some()) {
                (LlmPreset::Off, _) => "off".into(),
                (_, false) => format!("{:?} (not ready)", llm.preset).to_lowercase(),
                (p, true) => format!("{p:?}").to_lowercase(),
            },
        }
    }

    pub fn inspect(&self, path: &Path) -> Result<AudioReport, String> {
        inspect_audio(path).map_err(|e| e.to_string())
    }

    pub async fn transcribe(
        &self,
        req: &FileImportRequest,
        cancel: &AtomicBool,
        on_progress: &mut (dyn FnMut(ImportProgress) + Send),
    ) -> Result<ImportResult, ImportError> {
        let notes = if req.summarize {
            self.notes_provider()
        } else {
            None
        };
        let transcriber = LocalTranscriber {
            parakeet: &self.parakeet,
            whisper: &self.whisper,
        };
        let vad = self
            .models
            .model_dir(ModelId::SileroVadV6)
            .join("silero_vad.onnx");
        // Scratch space of its own, so it never clashes with the running app.
        let scratch = self
            .data_dir
            .join("cli-scratch")
            .join(std::process::id().to_string());
        let ctx = ImportContext {
            db: &self.db,
            transcriber: &transcriber,
            speakers: &self.speakers,
            notes: notes.as_deref(),
            vad_model: vad.exists().then_some(vad),
            scratch_dir: scratch.clone(),
        };
        let job = format!("cli-{}", std::process::id());
        let res = run_file_import(&job, req, &ctx, cancel, on_progress).await;
        let _ = std::fs::remove_dir_all(&scratch);
        self.speakers.unload().await;
        self.local_llm.shutdown().await;
        res
    }

    pub fn list_meetings(&self, limit: u32) -> Result<Vec<MeetingSummary>, String> {
        self.db.list_meetings("", limit).map_err(|e| e.to_string())
    }

    pub fn search_meetings(&self, query: &str, limit: u32) -> Result<Vec<MeetingSummary>, String> {
        self.db
            .list_meetings(query, limit)
            .map_err(|e| e.to_string())
    }

    pub fn meeting(&self, id: i64) -> Result<MeetingDetail, String> {
        self.db
            .meeting_detail(id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("meeting {id} not found"))
    }

    pub fn search_history(&self, query: &str, limit: u32) -> Result<Vec<HistoryItem>, String> {
        self.db
            .search_history(query, limit)
            .map_err(|e| e.to_string())
    }

    pub fn search_all(&self, query: &str, limit: u32) -> Result<SearchResults, String> {
        Ok(SearchResults {
            meetings: self.search_meetings(query, limit)?,
            dictations: if query.trim().is_empty() {
                Vec::new()
            } else {
                self.search_history(query, limit)?
            },
        })
    }

    pub fn diagnostics(&self, tail: usize) -> DiagnosticsReport {
        collect_diagnostics_report(&self.data_dir, env!("CARGO_PKG_VERSION"), tail)
    }

    /// Writes the same redacted crash report zip as the desktop app. Opens no browser.
    pub fn crash_report_bundle(
        &self,
        include_minidumps: bool,
    ) -> Result<core_platform::CrashReportSaved, (u8, String)> {
        let bundle = core_platform::build_crash_report(
            &self.data_dir,
            env!("CARGO_PKG_VERSION"),
            &core_platform::RedactionContext::from_env(),
            include_minidumps,
        );
        let dest = core_platform::crash_report_dest_dir(&self.data_dir);
        core_platform::write_crash_report_zip(&bundle, &dest).map_err(|e| (1, e.to_string()))
    }
}
