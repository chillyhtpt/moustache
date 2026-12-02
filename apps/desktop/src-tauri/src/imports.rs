//! "Import recording": runs one `core_meetings` file transcription job at a time
//! in the background and reports progress with `FileImportProgressEvent`.
//! Dictation keeps working while a job runs: decoding, diarization and speech
//! recognition all run on blocking worker threads.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use core_audio::{AudioReport, SUPPORTED_EXTENSIONS, inspect_audio_limited, probe_media};
use core_meetings::{
    FileImportRequest, ImportContext, ImportMode, ImportProgress, LocalTranscriber, SttModelChoice,
    default_title, run_file_import,
};
use core_voice::{ModelId, should_auto_summarize};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::AppHandle;
use tauri_specta::Event;

use crate::AppRuntime;
use crate::meetings::{MeetingEngine, MeetingUpdatedEvent};

/// The quality check reads at most this much audio.
const INSPECT_SECONDS: f64 = 600.0;

#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct FileImportProgressEvent(pub ImportProgress);

#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct FileImportTelemetryEvent {
    pub job_id: String,
    pub telemetry: core_meetings::ImportTelemetry,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FileInspection {
    pub path: String,
    pub file_name: String,
    pub default_title: String,
    pub supported: bool,
    pub duration_seconds: Option<f64>,
    /// `None` when the audio could not be read.
    pub report: Option<AudioReport>,
    /// Plain-language error when the file cannot be imported.
    pub error: Option<String>,
    pub meeting_pack_installed: bool,
    pub extra_languages_installed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FileImportOptions {
    pub path: String,
    pub mode: ImportMode,
    pub model: SttModelChoice,
    /// `None` = auto-detect.
    pub language: Option<String>,
    pub title: Option<String>,
    /// Optional known speaker count (`> 0`) for diarization clustering.
    #[serde(default)]
    pub num_speakers: Option<i32>,
}

struct RunningJob {
    id: String,
    cancel: Arc<AtomicBool>,
    last: Option<ImportProgress>,
}

pub struct ImportManager {
    runtime: Arc<AppRuntime>,
    meetings: Arc<MeetingEngine>,
    app: Mutex<Option<AppHandle>>,
    running: Arc<Mutex<Option<RunningJob>>>,
    counter: AtomicU64,
}

impl ImportManager {
    pub fn new(runtime: Arc<AppRuntime>, meetings: Arc<MeetingEngine>) -> Arc<Self> {
        Arc::new(Self {
            runtime,
            meetings,
            app: Mutex::new(None),
            running: Arc::new(Mutex::new(None)),
            counter: AtomicU64::new(1),
        })
    }

    pub fn bind_app(&self, app: AppHandle) {
        *self.app.lock().unwrap_or_else(|e| e.into_inner()) = Some(app);
    }

    pub async fn inspect(&self, path: String) -> FileInspection {
        let p = PathBuf::from(&path);
        let file_name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&path)
            .to_owned();
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_lowercase();
        let supported = SUPPORTED_EXTENSIONS.contains(&ext.as_str());
        let probe_path = p.clone();
        let (probe, report) = tokio::task::spawn_blocking(move || {
            (
                probe_media(&probe_path),
                inspect_audio_limited(&probe_path, Some(INSPECT_SECONDS)),
            )
        })
        .await
        .unwrap_or_else(|e| {
            (
                Err(core_audio::AudioError::Decode(e.to_string())),
                Err(core_audio::AudioError::Decode(e.to_string())),
            )
        });
        let error = match (&probe, &report) {
            (Err(e), Err(_)) => Some(if supported {
                format!("Moustache cannot read this file ({e}).")
            } else {
                "This file type is not supported. Use an audio or video file such as MP3, M4A, WAV or MP4.".to_owned()
            }),
            _ => None,
        };
        let models = &self.runtime.models;
        FileInspection {
            default_title: default_title(&p),
            path,
            file_name,
            supported,
            duration_seconds: report
                .as_ref()
                .ok()
                .map(|r| r.duration_seconds)
                .or_else(|| probe.ok().and_then(|i| i.duration_seconds)),
            report: report.ok(),
            error,
            meeting_pack_installed: self.meetings.meeting_pack_installed(),
            extra_languages_installed: models
                .installed_primary_file(ModelId::WhisperLargeV3TurboInt8)
                .is_some(),
        }
    }

    pub fn current(&self) -> Option<ImportProgress> {
        self.running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|j| j.last.clone())
    }

    pub fn cancel(&self, job_id: &str) -> bool {
        let guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
        match guard.as_ref() {
            Some(j) if j.id == job_id || job_id.is_empty() => {
                j.cancel.store(true, Ordering::SeqCst);
                true
            }
            _ => false,
        }
    }

    pub fn start(self: &Arc<Self>, opts: FileImportOptions) -> Result<String, String> {
        let job_id = format!(
            "import-{}-{}",
            chrono::Utc::now().timestamp(),
            self.counter.fetch_add(1, Ordering::Relaxed)
        );
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut guard = self.running.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_some() {
                return Err(
                    "Another recording is being imported. Wait for it, or cancel it first.".into(),
                );
            }
            *guard = Some(RunningJob {
                id: job_id.clone(),
                cancel: Arc::clone(&cancel),
                last: None,
            });
        }
        let this = Arc::clone(self);
        let id = job_id.clone();
        tauri::async_runtime::spawn(async move {
            this.run(id, opts, cancel).await;
        });
        Ok(job_id)
    }

    async fn run(
        self: Arc<Self>,
        job_id: String,
        opts: FileImportOptions,
        cancel: Arc<AtomicBool>,
    ) {
        let runtime = Arc::clone(&self.runtime);
        let speakers = self.meetings.meeting_models();
        let auto_summarize_allowed = {
            let llm = &runtime
                .settings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .llm;
            should_auto_summarize(llm)
        };
        let notes = if auto_summarize_allowed {
            match self.meetings.notes_provider().await {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!("meeting notes off for this import: {e}");
                    None
                }
            }
        } else {
            tracing::info!("skipping automatic meeting summary on 0.8B Fast local tier");
            None
        };
        let summarize =
            opts.mode == ImportMode::Meeting && auto_summarize_allowed && notes.is_some();
        let transcriber = LocalTranscriber {
            parakeet: &runtime.parakeet,
            whisper: &runtime.whisper_turbo,
        };
        let vad = runtime
            .models
            .model_dir(ModelId::SileroVadV6)
            .join("silero_vad.onnx");
        let ctx = ImportContext {
            db: &runtime.db,
            transcriber: &transcriber,
            speakers: &speakers,
            notes: notes.as_deref(),
            vad_model: vad.exists().then_some(vad),
            scratch_dir: runtime.data_root.join("imports"),
        };
        let req = FileImportRequest {
            path: PathBuf::from(&opts.path),
            mode: opts.mode,
            model: opts.model,
            language: opts.language.clone(),
            title: opts.title.clone(),
            save: true,
            summarize,
            num_speakers: opts.num_speakers.filter(|n| *n > 0),
        };
        let app = self.app.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let running = Arc::clone(&self.running);
        let mut on_progress = move |p: ImportProgress| {
            if let Some(j) = running.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                j.last = Some(p.clone());
            }
            if let Some(app) = app.as_ref() {
                let _ = FileImportProgressEvent(p).emit(app);
            }
        };
        let result = run_file_import(&job_id, &req, &ctx, &cancel, &mut on_progress).await;
        if speakers.is_loaded().await {
            speakers.unload().await;
        }
        let _ = std::fs::remove_dir_all(runtime.data_root.join("imports"));
        *self.running.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let (Ok(r), Some(app)) = (
            &result,
            self.app.lock().unwrap_or_else(|e| e.into_inner()).as_ref(),
        ) {
            let _ = FileImportTelemetryEvent {
                job_id,
                telemetry: r.telemetry.clone(),
            }
            .emit(app);
            if let Some(id) = r.meeting_id {
                let _ = MeetingUpdatedEvent(id).emit(app);
            }
        }
    }
}
