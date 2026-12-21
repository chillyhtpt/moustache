//! `tauri-specta` typed command and event contracts.
//!
//! Zero untyped `invoke` strings, zero unbacked Phase 3 Meetings types.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use core_audio::{
    AudioDeviceInfo, CaptureEngine, CaptureHandle, RecoveryRecording, decode_to_16k_mono,
    discard_recovery_file, export_pcm_to_wav, inspect_orphaned_dictation, read_pcm_f32_range,
};
use core_context::{
    AppRule, DictionaryEntry, HistoryItem, HistoryStats, LearnedCandidate, MeetingDetail,
    MeetingMode, MeetingSpeaker, MeetingSummary, PhoneticMatcher, SnippetEntry, SpeakerProfile,
    SpeakerSample, StyleProfile,
};
use core_platform::{
    GestureConfig, HudPosition, HudState, NativeHud, PasteConfig, PermissionOverview,
    PermissionTracker, TriggerKey,
};
use core_voice::{
    CloudSttPreset, LlmConfig, LlmPreset, LlmProvider, LlmRequest, LlmTask, LocalLlmProvider,
    ModelId, ModelLifecycleManager, ModelStatus, OpenAiCompatProvider, PolishStyle,
    RuntimeDiagnostic, build_cleanup_prompt, keyring_account_name, read_api_key,
    sanitize_polish_output, save_api_key,
};
use serde::{Deserialize, Serialize};
use specta::Type;
use specta_typescript::Typescript;
use tauri::State;
use tauri_specta::{Builder, Event, collect_commands, collect_events};

use crate::AppRuntime;
use crate::imports::{
    FileImportOptions, FileImportProgressEvent, FileImportTelemetryEvent, FileInspection,
    ImportManager,
};
use crate::meetings::{
    ActiveMeetingInfo, CallDetectedEvent, MeetingEngine, MeetingSegmentEvent, MeetingStateEvent,
    MeetingUpdatedEvent,
};
use crate::orchestrator::Orchestrator;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub gestures: GestureConfig,
    pub paste: PasteConfig,
    pub llm: LlmConfig,
    pub hud: HudPosition,
    pub selected_input_device: Option<String>,
    pub language_hint: Option<String>,
    pub cloud_stt: Option<CloudSttPreset>,
    /// Key that starts dictation. Caps Lock by default.
    pub trigger_key: TriggerKey,
    /// Default AI Polish style per app category (Style screen).
    pub styles: StyleProfile,
    /// `false` until the first-run Setup Wizard finishes.
    pub onboarding_completed: bool,
    /// Check GitHub Releases for updates at startup and every 12 hours.
    pub auto_update_check: bool,
    /// Instant filler cleaner ("um", "uh") that also runs when AI Polish is off.
    pub remove_fillers: bool,
    /// Keep a compact floating bar on screen between dictations.
    pub always_show_bar: bool,
    /// Offer to take notes when a call starts (Teams, Zoom, Meet, ...).
    pub meeting_detection: bool,
    /// Remove the call audio from your microphone during online calls (AEC3).
    pub meeting_echo_cancellation: bool,
    /// Follow the Teams mute button: while you are muted in Teams, your
    /// microphone is not transcribed. Uses the Teams third-party app API.
    pub meeting_teams_mute_sync: bool,
    /// Main meeting language (`nl`, `en`, ...). `None` detects it per meeting.
    /// A meeting can override it. Whisper gets it as a forced language; Parakeet
    /// has no language option, so it is used to find suspect segments.
    pub meeting_language: Option<String>,
    /// After a meeting, decode short foreign or low-confidence segments again
    /// with Whisper Large v3 Turbo and the language forced (only when installed).
    pub meeting_redecode_suspects: bool,
    /// Fix dictionary terms in meeting transcripts after the meeting.
    pub meeting_dictionary_pass: bool,
    /// Local AI tier for the guarded transcript correction pass; `None` = off.
    pub meeting_correction_tier: Option<core_voice::LocalLlmTier>,
    /// Stop the meeting recording when the call ends (online calls).
    pub meeting_auto_stop: bool,
    /// Fallback call end: no voice on the call audio and the microphone for
    /// this many seconds (15-600).
    pub meeting_silence_stop_secs: u32,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            gestures: GestureConfig::default(),
            paste: PasteConfig::default(),
            llm: LlmConfig::default(),
            hud: HudPosition::default(),
            selected_input_device: None,
            language_hint: None,
            cloud_stt: None,
            trigger_key: TriggerKey::CapsLock,
            styles: StyleProfile::default(),
            onboarding_completed: false,
            auto_update_check: true,
            remove_fillers: true,
            always_show_bar: true,
            meeting_detection: true,
            meeting_echo_cancellation: true,
            meeting_teams_mute_sync: true,
            meeting_language: None,
            meeting_redecode_suspects: true,
            meeting_dictionary_pass: true,
            meeting_correction_tier: None,
            meeting_auto_stop: true,
            meeting_silence_stop_secs: core_platform::call_end::DEFAULT_SILENCE_STOP_SECS,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct SettingsUpdatedEvent(pub AppSettings);

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct HudStateChangedEvent(pub HudState);

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct TranscriptCompletedEvent(pub HistoryItem);

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgressEvent {
    pub model_id: ModelId,
    pub artifact: String,
    #[specta(type = f64)]
    pub downloaded_bytes: u64,
    #[specta(type = f64)]
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct RuntimeDiagnosticEvent(pub RuntimeDiagnostic);

/// Live microphone level (0.0..=1.0) for the Microphone page and Setup Wizard.
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
pub struct MicLevelEvent(pub f32);

/// Active microphone test capture (separate from dictation capture).
#[derive(Default)]
pub struct MicTest {
    handle: std::sync::Mutex<Option<Box<dyn CaptureHandle>>>,
    generation: std::sync::atomic::AtomicU64,
}

const MIC_TEST_MAX: std::time::Duration = std::time::Duration::from_secs(45);

#[tauri::command]
#[specta::specta]
pub async fn start_mic_test(
    app: tauri::AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
    mic_test: State<'_, Arc<MicTest>>,
    device_id: Option<String>,
) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    let meter = core_platform::WaveformMeter::new();
    let handle = runtime
        .audio
        .start_capture(device_id.as_deref(), Arc::clone(&meter))
        .map_err(|e| e.to_string())?;
    let previous = mic_test
        .handle
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .replace(handle);
    if let Some(old) = previous {
        let _ = old.stop();
    }
    let generation = mic_test.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let test = Arc::clone(&mic_test);
    tauri::async_runtime::spawn(async move {
        let started = std::time::Instant::now();
        while test.generation.load(Ordering::SeqCst) == generation
            && started.elapsed() < MIC_TEST_MAX
        {
            let (level, _) = meter.snapshot();
            let _ = MicLevelEvent(level.clamp(0.0, 1.0)).emit(&app);
            tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        }
        if test.generation.load(Ordering::SeqCst) == generation
            && let Some(h) = test.handle.lock().unwrap_or_else(|e| e.into_inner()).take()
        {
            let _ = h.stop();
        }
    });
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn stop_mic_test(mic_test: State<'_, Arc<MicTest>>) -> Result<(), String> {
    mic_test
        .generation
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let handle = mic_test
        .handle
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some(h) = handle {
        let _ = h.stop();
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn get_settings(runtime: State<'_, Arc<AppRuntime>>) -> Result<AppSettings, String> {
    let guard = runtime
        .settings
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Ok(guard.clone())
}

#[tauri::command]
#[specta::specta]
pub async fn update_settings(
    app: tauri::AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
    orchestrator: State<'_, Arc<Orchestrator>>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    let json = serde_json::to_string(&settings).map_err(|e| e.to_string())?;
    runtime
        .db
        .save_settings_json("app", &json)
        .map_err(|e| e.to_string())?;
    let previous_trigger = {
        let mut guard = runtime
            .settings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let previous = guard.trigger_key;
        *guard = settings.clone();
        previous
    };
    let _ = runtime.platform.set_position(settings.hud);
    let _ = runtime
        .platform
        .set_always_visible(settings.always_show_bar);
    orchestrator.sync_gesture_config();
    if previous_trigger != settings.trigger_key {
        orchestrator.sync_trigger_key();
    }
    let _ = SettingsUpdatedEvent(settings.clone()).emit(&app);
    Ok(settings)
}

#[tauri::command]
#[specta::specta]
pub async fn get_permissions(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<PermissionOverview, String> {
    Ok(runtime.platform.inspect())
}

#[tauri::command]
#[specta::specta]
pub async fn open_permission_settings(
    runtime: State<'_, Arc<AppRuntime>>,
    area: String,
) -> Result<(), String> {
    runtime.platform.open_system_settings(&area)
}

#[tauri::command]
#[specta::specta]
pub async fn list_audio_devices(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<Vec<AudioDeviceInfo>, String> {
    Ok(runtime.audio.list_input_devices())
}

#[tauri::command]
#[specta::specta]
pub async fn list_models(runtime: State<'_, Arc<AppRuntime>>) -> Result<Vec<ModelStatus>, String> {
    Ok(runtime.models.list_all().await)
}

#[tauri::command]
#[specta::specta]
pub async fn download_model(
    app: tauri::AppHandle,
    runtime: State<'_, Arc<AppRuntime>>,
    id: ModelId,
) -> Result<ModelStatus, String> {
    let app_for_cb = app.clone();
    runtime
        .models
        .ensure_downloaded_with_progress(id, move |progress| {
            let _ = DownloadProgressEvent {
                model_id: progress.model_id,
                artifact: progress.artifact,
                downloaded_bytes: progress.downloaded_bytes,
                total_bytes: progress.total_bytes,
            }
            .emit(&app_for_cb);
        })
        .await
        .map_err(|e| e.to_string())?;
    Ok(runtime.models.status(id).await)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_download(
    runtime: State<'_, Arc<AppRuntime>>,
    id: ModelId,
) -> Result<(), String> {
    runtime.models.cancel_download(id);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_model(runtime: State<'_, Arc<AppRuntime>>, id: ModelId) -> Result<(), String> {
    if id.is_local_llm() {
        runtime.local_llm.shutdown().await;
    }
    runtime
        .models
        .delete_model(id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn get_hud_state(runtime: State<'_, Arc<AppRuntime>>) -> Result<HudState, String> {
    let guard = runtime
        .hud_state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    Ok(guard.clone())
}

fn provider_key_account(preset: LlmPreset) -> Result<&'static str, String> {
    keyring_account_name(preset).ok_or_else(|| "This option does not use an API key.".to_owned())
}

#[tauri::command]
#[specta::specta]
pub async fn set_provider_api_key(preset: LlmPreset, secret: String) -> Result<(), String> {
    save_api_key(provider_key_account(preset)?, &secret).map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn has_provider_api_key(preset: LlmPreset) -> Result<bool, String> {
    Ok(keyring_account_name(preset).is_some_and(|acc| read_api_key(acc).is_some()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PolishTestResult {
    pub output: String,
    #[specta(type = f64)]
    pub latency_ms: u64,
    pub provider: String,
}

/// Runs one real cleanup with the chosen AI Polish option (Settings "Test" button
/// and the Style screen live preview).
#[tauri::command]
#[specta::specta]
pub async fn test_ai_polish(
    runtime: State<'_, Arc<AppRuntime>>,
    llm: LlmConfig,
    style: PolishStyle,
    text: String,
) -> Result<PolishTestResult, String> {
    let provider: Box<dyn LlmProvider> = match llm.preset {
        LlmPreset::Off => {
            return Ok(PolishTestResult {
                output: text,
                latency_ms: 0,
                provider: "off".into(),
            });
        }
        LlmPreset::Local => {
            if !runtime.local_llm.is_available(llm.local_tier) {
                return Err("Download the Built-In Local AI pack first.".into());
            }
            Box::new(LocalLlmProvider::new(
                Arc::clone(&runtime.local_llm),
                llm.local_tier,
            ))
        }
        LlmPreset::OpenRouter => {
            let key = read_api_key(provider_key_account(LlmPreset::OpenRouter)?)
                .ok_or_else(|| "Add your OpenRouter key first.".to_owned())?;
            Box::new(OpenAiCompatProvider::openrouter(
                key,
                llm.openrouter_model.clone(),
            ))
        }
        LlmPreset::Ollama => Box::new(OpenAiCompatProvider::ollama(
            llm.ollama_base_url.as_deref(),
            llm.ollama_model.clone(),
        )),
    };
    let req = LlmRequest {
        task: LlmTask::DictationCleanup,
        system_prompt: build_cleanup_prompt(style, "", ""),
        user_text: text.clone(),
    };
    // First local use loads the model, so the test allows more time than dictation.
    let resp = tokio::time::timeout(std::time::Duration::from_secs(90), provider.complete(&req))
        .await
        .map_err(|_| "The AI did not answer in time.".to_owned())?
        .map_err(|e| e.to_string())?;
    let output = sanitize_polish_output(&text, &resp.text).unwrap_or(text);
    Ok(PolishTestResult {
        output,
        latency_ms: resp.latency_ms,
        provider: resp.provider_id.to_owned(),
    })
}

#[tauri::command]
#[specta::specta]
pub async fn list_ollama_models(base_url: Option<String>) -> Result<Vec<String>, String> {
    core_voice::list_ollama_models(base_url.as_deref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn list_openrouter_models() -> Result<Vec<String>, String> {
    core_voice::list_openrouter_models()
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_history_item(
    runtime: State<'_, Arc<AppRuntime>>,
    id: f64,
) -> Result<(), String> {
    runtime
        .db
        .delete_history(id as i64)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn get_home_stats(runtime: State<'_, Arc<AppRuntime>>) -> Result<HistoryStats, String> {
    let day_start = chrono::Local::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|dt| dt.and_local_timezone(chrono::Local).earliest())
        .map_or(0, |dt| dt.timestamp());
    runtime
        .db
        .history_stats(day_start)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn list_app_rules(runtime: State<'_, Arc<AppRuntime>>) -> Result<Vec<AppRule>, String> {
    runtime.db.list_app_rules().map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn upsert_app_rule(
    runtime: State<'_, Arc<AppRuntime>>,
    rule: AppRule,
) -> Result<Vec<AppRule>, String> {
    runtime
        .db
        .upsert_app_rule(&rule)
        .map_err(|e| e.to_string())?;
    runtime.db.list_app_rules().map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_app_rule(
    runtime: State<'_, Arc<AppRuntime>>,
    id: String,
) -> Result<Vec<AppRule>, String> {
    runtime.db.delete_app_rule(&id).map_err(|e| e.to_string())?;
    runtime.db.list_app_rules().map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn list_dictionary(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<Vec<DictionaryEntry>, String> {
    runtime.db.list_dictionary().map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn add_dictionary_term(
    runtime: State<'_, Arc<AppRuntime>>,
    term: String,
    misspelling: Option<String>,
    pinned: bool,
) -> Result<Vec<DictionaryEntry>, String> {
    let key = PhoneticMatcher::new().primary_code(&term);
    runtime
        .db
        .upsert_dictionary_entry(&term, misspelling.as_deref(), &key, "manual", pinned)
        .map_err(|e| e.to_string())?;
    runtime.db.list_dictionary().map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_dictionary_term(
    runtime: State<'_, Arc<AppRuntime>>,
    id: f64,
    reject: bool,
) -> Result<Vec<DictionaryEntry>, String> {
    runtime
        .db
        .delete_dictionary_entry(id as i64, reject)
        .map_err(|e| e.to_string())?;
    runtime.db.list_dictionary().map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn list_learned_candidates(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<Vec<LearnedCandidate>, String> {
    runtime
        .db
        .list_learned_candidates()
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn promote_learned_candidate(
    runtime: State<'_, Arc<AppRuntime>>,
    id: f64,
    term: String,
) -> Result<Vec<LearnedCandidate>, String> {
    let pkey = PhoneticMatcher::new().primary_code(&term);
    runtime
        .db
        .promote_candidate(id as i64, &pkey)
        .map_err(|e| e.to_string())?;
    runtime
        .db
        .list_learned_candidates()
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn reject_learned_candidate(
    runtime: State<'_, Arc<AppRuntime>>,
    id: f64,
) -> Result<Vec<LearnedCandidate>, String> {
    runtime
        .db
        .reject_candidate(id as i64)
        .map_err(|e| e.to_string())?;
    runtime
        .db
        .list_learned_candidates()
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn list_snippets(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<Vec<SnippetEntry>, String> {
    runtime.db.list_snippets().map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn upsert_snippet(
    runtime: State<'_, Arc<AppRuntime>>,
    trigger: String,
    expansion: String,
) -> Result<Vec<SnippetEntry>, String> {
    runtime
        .db
        .upsert_snippet(&trigger, &expansion)
        .map_err(|e| e.to_string())?;
    runtime.db.list_snippets().map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_snippet(
    runtime: State<'_, Arc<AppRuntime>>,
    id: f64,
) -> Result<Vec<SnippetEntry>, String> {
    runtime
        .db
        .delete_snippet(id as i64)
        .map_err(|e| e.to_string())?;
    runtime.db.list_snippets().map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn search_history(
    runtime: State<'_, Arc<AppRuntime>>,
    query: String,
    limit: u32,
) -> Result<Vec<HistoryItem>, String> {
    runtime
        .db
        .search_history(&query, limit)
        .map_err(|e| e.to_string())
}

/* Meetings (Phase 3) */

#[tauri::command]
#[specta::specta]
pub async fn start_meeting(
    engine: State<'_, Arc<MeetingEngine>>,
    mode: MeetingMode,
    source_app: Option<String>,
) -> Result<ActiveMeetingInfo, String> {
    engine.inner().start(mode, source_app).await
}

/// "Keep recording" in the call-end window: cancels the automatic stop.
#[tauri::command]
#[specta::specta]
pub async fn keep_meeting_recording(engine: State<'_, Arc<MeetingEngine>>) -> Result<(), String> {
    engine.inner().keep_recording().await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn stop_meeting(engine: State<'_, Arc<MeetingEngine>>) -> Result<Option<f64>, String> {
    Ok(engine.inner().stop().await?.map(|id| id as f64))
}

/// Mutes or unmutes your microphone in the running meeting transcript. The
/// meeting app itself is not changed. Returns `None` when no meeting records.
#[tauri::command]
#[specta::specta]
pub async fn set_meeting_mic_muted(
    engine: State<'_, Arc<MeetingEngine>>,
    muted: bool,
) -> Result<Option<ActiveMeetingInfo>, String> {
    Ok(engine.inner().set_mic_muted(muted).await)
}

#[tauri::command]
#[specta::specta]
pub async fn get_active_meeting(
    engine: State<'_, Arc<MeetingEngine>>,
) -> Result<Option<ActiveMeetingInfo>, String> {
    Ok(engine.active_info().await)
}

#[tauri::command]
#[specta::specta]
pub async fn meeting_pack_installed(engine: State<'_, Arc<MeetingEngine>>) -> Result<bool, String> {
    Ok(engine.meeting_pack_installed())
}

#[tauri::command]
#[specta::specta]
pub async fn list_meetings(
    runtime: State<'_, Arc<AppRuntime>>,
    query: String,
) -> Result<Vec<MeetingSummary>, String> {
    runtime
        .db
        .list_meetings(&query, 300)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn get_meeting(
    runtime: State<'_, Arc<AppRuntime>>,
    id: f64,
) -> Result<Option<MeetingDetail>, String> {
    runtime
        .db
        .meeting_detail(id as i64)
        .map_err(|e| e.to_string())
}

/// Undoes (`applied = false`) or re-applies one marked transcript correction.
#[tauri::command]
#[specta::specta]
pub async fn set_meeting_correction_applied(
    runtime: State<'_, Arc<AppRuntime>>,
    meeting_id: f64,
    correction_id: f64,
    applied: bool,
) -> Result<Option<MeetingDetail>, String> {
    let ok = runtime
        .db
        .set_meeting_correction_applied(correction_id as i64, applied)
        .map_err(|e| e.to_string())?;
    if !ok {
        return Err("The text changed; this correction cannot be switched back.".into());
    }
    runtime
        .db
        .meeting_detail(meeting_id as i64)
        .map_err(|e| e.to_string())
}

/// Per-meeting language override (`auto` or empty follows the setting).
/// Applies to segments transcribed after the change and to the post-call pass.
#[tauri::command]
#[specta::specta]
pub async fn set_meeting_language(
    runtime: State<'_, Arc<AppRuntime>>,
    meeting_id: f64,
    language: Option<String>,
) -> Result<(), String> {
    runtime
        .db
        .set_meeting_language(meeting_id as i64, language.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn get_meeting_language(
    runtime: State<'_, Arc<AppRuntime>>,
    meeting_id: f64,
) -> Result<Option<String>, String> {
    runtime
        .db
        .meeting_language(meeting_id as i64)
        .map_err(|e| e.to_string())
}

/// Imports dictionary terms from text or CSV (one term per line, or
/// `term,misspelling`). Returns the updated dictionary.
#[tauri::command]
#[specta::specta]
pub async fn import_dictionary(
    runtime: State<'_, Arc<AppRuntime>>,
    content: String,
) -> Result<Vec<DictionaryEntry>, String> {
    let rows = core_meetings::quality::parse_dictionary_import(&content);
    let matcher = PhoneticMatcher::new();
    for (term, miss) in &rows {
        runtime
            .db
            .upsert_dictionary_entry(
                term,
                miss.as_deref(),
                &matcher.primary_code(term),
                "import",
                true,
            )
            .map_err(|e| e.to_string())?;
    }
    tracing::info!(terms = rows.len(), "dictionary import");
    runtime.db.list_dictionary().map_err(|e| e.to_string())
}

/// Term suggestions from named speakers (enrolled voices) and the last 20 meetings.
#[tauri::command]
#[specta::specta]
pub async fn suggest_dictionary_terms(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<Vec<String>, String> {
    let existing: Vec<String> = runtime
        .db
        .list_dictionary()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|e| e.term)
        .collect();
    let names: Vec<String> = runtime
        .db
        .list_speaker_profiles()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| !p.is_self)
        .map(|p| p.name)
        .collect();
    let texts = runtime.db.recent_meeting_texts(20).unwrap_or_default();
    Ok(core_meetings::quality::suggest_terms(
        &names, &texts, &existing, 3,
    ))
}

#[tauri::command]
#[specta::specta]
pub async fn update_meeting_notes(
    runtime: State<'_, Arc<AppRuntime>>,
    id: f64,
    notes: String,
) -> Result<(), String> {
    runtime
        .db
        .update_meeting_notes(id as i64, &notes)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn rename_meeting(
    runtime: State<'_, Arc<AppRuntime>>,
    id: f64,
    title: String,
) -> Result<(), String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("The title is empty.".into());
    }
    runtime
        .db
        .rename_meeting(id as i64, title)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_meeting(
    runtime: State<'_, Arc<AppRuntime>>,
    engine: State<'_, Arc<MeetingEngine>>,
    id: f64,
) -> Result<(), String> {
    if engine
        .active_info()
        .await
        .is_some_and(|a| a.id == id as i64)
    {
        return Err("Stop the meeting before you delete it.".into());
    }
    runtime
        .db
        .delete_meeting(id as i64)
        .map_err(|e| e.to_string())
}

/// Renames a speaker; a remote voice is also enrolled for later meetings.
#[tauri::command]
#[specta::specta]
pub async fn rename_meeting_speaker(
    runtime: State<'_, Arc<AppRuntime>>,
    speaker_id: f64,
    name: String,
) -> Result<bool, String> {
    runtime
        .db
        .rename_meeting_speaker(speaker_id as i64, &name)
        .map(|p| p.is_some())
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn rename_meeting_speaker_v2(
    runtime: State<'_, Arc<AppRuntime>>,
    speaker_id: f64,
    name: String,
    remember_voice: bool,
) -> Result<bool, String> {
    runtime
        .db
        .rename_meeting_speaker_with_options(speaker_id as i64, &name, remember_voice, 3_000)
        .map(|p| p.is_some())
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn reassign_meeting_segment(
    runtime: State<'_, Arc<AppRuntime>>,
    meeting_id: f64,
    segment_id: f64,
    target_speaker_id: Option<f64>,
    new_label: Option<String>,
) -> Result<MeetingSpeaker, String> {
    runtime
        .db
        .reassign_single_segment(
            meeting_id as i64,
            segment_id as i64,
            target_speaker_id.map(|id| id as i64),
            new_label.as_deref(),
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn regenerate_meeting_notes(
    engine: State<'_, Arc<MeetingEngine>>,
    id: f64,
) -> Result<(), String> {
    engine.write_ai_notes(id as i64).await
}

#[tauri::command]
#[specta::specta]
pub async fn meeting_markdown(
    runtime: State<'_, Arc<AppRuntime>>,
    id: f64,
) -> Result<String, String> {
    let detail = runtime
        .db
        .meeting_detail(id as i64)
        .map_err(|e| e.to_string())?
        .ok_or("Meeting not found.")?;
    Ok(MeetingEngine::meeting_markdown(&detail))
}

async fn save_voiceprint_samples(
    runtime: &AppRuntime,
    meetings: &MeetingEngine,
    samples: Vec<f32>,
    name: String,
    is_self: bool,
    profile_id: Option<i64>,
) -> Result<Vec<SpeakerProfile>, String> {
    if !meetings.meeting_pack_installed() {
        return Err("Install the Meeting Notes Pack first (Settings > Voice & AI Models).".into());
    }
    let duration_ms = ((samples.len() as i64) * 1000) / 16_000;
    if duration_ms < 3_000 {
        return Err("Record or provide at least 3 seconds of speech for a voiceprint.".into());
    }
    let trimmed = if samples.len() > 16_000 * 30 {
        samples[..16_000 * 30].to_vec()
    } else {
        samples
    };
    let models = meetings.meeting_models();
    let emb = models
        .embed(trimmed)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "Not enough clear speech detected to extract a voiceprint.".to_owned())?;
    models.unload().await;
    if let Some(pid) = profile_id {
        runtime
            .db
            .add_speaker_sample(pid, &emb, duration_ms)
            .map_err(|e| e.to_string())?;
    } else {
        let label = if name.trim().is_empty() && is_self {
            "You".to_owned()
        } else {
            name
        };
        runtime
            .db
            .enroll_speaker_profile(&label, is_self, &emb, duration_ms)
            .map_err(|e| e.to_string())?;
    }
    runtime
        .db
        .list_speaker_profiles()
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn finish_voice_sample_capture(
    runtime: State<'_, Arc<AppRuntime>>,
    meetings: State<'_, Arc<MeetingEngine>>,
    mic_test: State<'_, Arc<MicTest>>,
    name: String,
    is_self: bool,
    profile_id: Option<f64>,
) -> Result<Vec<SpeakerProfile>, String> {
    mic_test
        .generation
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let handle = mic_test
        .handle
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .ok_or_else(|| "Voice recording is not active.".to_owned())?;
    let samples = tokio::task::spawn_blocking(move || handle.stop())
        .await
        .map_err(|e| e.to_string())?;
    save_voiceprint_samples(
        runtime.inner(),
        meetings.inner(),
        samples,
        name,
        is_self,
        profile_id.map(|id| id as i64),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn enroll_voice_from_file(
    runtime: State<'_, Arc<AppRuntime>>,
    meetings: State<'_, Arc<MeetingEngine>>,
    path: String,
    name: String,
    is_self: bool,
    profile_id: Option<f64>,
) -> Result<Vec<SpeakerProfile>, String> {
    let scratch = runtime.data_root.join("voice-enroll-scratch");
    let src = PathBuf::from(path);
    let samples = tokio::task::spawn_blocking(move || -> Result<Vec<f32>, String> {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut nop = |_: f32| {};
        let pcm =
            decode_to_16k_mono(&src, &scratch, &cancel, &mut nop).map_err(|e| e.to_string())?;
        let data = read_pcm_f32_range(pcm.path(), 0, 16_000 * 30).map_err(|e| e.to_string())?;
        Ok(data)
    })
    .await
    .map_err(|e| e.to_string())??;
    save_voiceprint_samples(
        runtime.inner(),
        meetings.inner(),
        samples,
        name,
        is_self,
        profile_id.map(|id| id as i64),
    )
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn list_speaker_profiles(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<Vec<SpeakerProfile>, String> {
    runtime
        .db
        .list_speaker_profiles()
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn list_speaker_samples(
    runtime: State<'_, Arc<AppRuntime>>,
    profile_id: f64,
) -> Result<Vec<SpeakerSample>, String> {
    runtime
        .db
        .list_speaker_samples(profile_id as i64)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn rename_speaker_profile(
    runtime: State<'_, Arc<AppRuntime>>,
    profile_id: f64,
    name: String,
) -> Result<Vec<SpeakerProfile>, String> {
    runtime
        .db
        .rename_speaker_profile(profile_id as i64, &name)
        .map_err(|e| e.to_string())?;
    runtime
        .db
        .list_speaker_profiles()
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_speaker_sample(
    runtime: State<'_, Arc<AppRuntime>>,
    sample_id: f64,
) -> Result<Vec<SpeakerProfile>, String> {
    runtime
        .db
        .delete_speaker_sample(sample_id as i64)
        .map_err(|e| e.to_string())?;
    runtime
        .db
        .list_speaker_profiles()
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_speaker_profile(
    runtime: State<'_, Arc<AppRuntime>>,
    id: f64,
) -> Result<Vec<SpeakerProfile>, String> {
    runtime
        .db
        .delete_speaker_profile(id as i64)
        .map_err(|e| e.to_string())?;
    runtime
        .db
        .list_speaker_profiles()
        .map_err(|e| e.to_string())
}

/// Call prompt window: the detected app name, or `None`.
#[tauri::command]
#[specta::specta]
pub async fn get_detected_call(
    engine: State<'_, Arc<MeetingEngine>>,
) -> Result<Option<String>, String> {
    Ok(engine.detected_app())
}

#[tauri::command]
#[specta::specta]
pub async fn dismiss_call_prompt(engine: State<'_, Arc<MeetingEngine>>) -> Result<(), String> {
    engine.close_call_prompt();
    Ok(())
}

/* Import recording (v2.3.0) */

#[tauri::command]
#[specta::specta]
pub async fn inspect_media_file(
    imports: State<'_, Arc<ImportManager>>,
    path: String,
) -> Result<FileInspection, String> {
    Ok(imports.inspect(path).await)
}

#[tauri::command]
#[specta::specta]
pub async fn start_file_import(
    imports: State<'_, Arc<ImportManager>>,
    options: FileImportOptions,
) -> Result<String, String> {
    imports.inner().start(options)
}

#[tauri::command]
#[specta::specta]
pub async fn cancel_file_import(
    imports: State<'_, Arc<ImportManager>>,
    job_id: String,
) -> Result<bool, String> {
    Ok(imports.cancel(&job_id))
}

#[tauri::command]
#[specta::specta]
pub async fn get_file_import(
    imports: State<'_, Arc<ImportManager>>,
) -> Result<Option<core_meetings::ImportProgress>, String> {
    Ok(imports.current())
}

/* Crash recovery (long dictations) */

fn validated_recovery_path(runtime: &AppRuntime, raw_path: &str) -> Result<PathBuf, String> {
    let recovery_dir = runtime.data_root.join("recovery");
    let target = Path::new(raw_path);
    let canon_dir = std::fs::canonicalize(&recovery_dir).unwrap_or(recovery_dir);
    let canon_target =
        std::fs::canonicalize(target).map_err(|e| format!("Could not find recovery file: {e}"))?;
    if !canon_target.starts_with(&canon_dir)
        || canon_target.extension().and_then(|e| e.to_str()) != Some("pcm")
    {
        return Err("Invalid recovery file path.".into());
    }
    Ok(canon_target)
}

#[tauri::command]
#[specta::specta]
pub async fn get_recovery_recording(
    runtime: State<'_, Arc<AppRuntime>>,
) -> Result<Option<RecoveryRecording>, String> {
    Ok(inspect_orphaned_dictation(
        &runtime.data_root.join("recovery"),
    ))
}

#[tauri::command]
#[specta::specta]
pub async fn transcribe_recovery_recording(
    runtime: State<'_, Arc<AppRuntime>>,
    orchestrator: State<'_, Arc<Orchestrator>>,
    pcm_path: String,
) -> Result<HistoryItem, String> {
    let valid = validated_recovery_path(runtime.inner(), &pcm_path)?;
    orchestrator.transcribe_recovery_file(&valid).await
}

#[tauri::command]
#[specta::specta]
pub async fn export_recovery_wav(
    runtime: State<'_, Arc<AppRuntime>>,
    pcm_path: String,
    wav_path: String,
) -> Result<f64, String> {
    let valid = validated_recovery_path(runtime.inner(), &pcm_path)?;
    let dst = PathBuf::from(wav_path);
    tokio::task::spawn_blocking(move || export_pcm_to_wav(&valid, &dst))
        .await
        .map_err(|e| e.to_string())?
        .map(|bytes| bytes as f64)
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn discard_recovery_recording(
    runtime: State<'_, Arc<AppRuntime>>,
    pcm_path: String,
) -> Result<(), String> {
    let valid = validated_recovery_path(runtime.inner(), &pcm_path)?;
    discard_recovery_file(&valid).map_err(|e| e.to_string())
}

pub fn specta_builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            get_settings,
            update_settings,
            get_permissions,
            open_permission_settings,
            list_audio_devices,
            list_models,
            download_model,
            cancel_download,
            delete_model,
            get_hud_state,
            set_provider_api_key,
            has_provider_api_key,
            test_ai_polish,
            list_ollama_models,
            list_openrouter_models,
            delete_history_item,
            get_home_stats,
            start_mic_test,
            stop_mic_test,
            crate::system::get_app_info,
            crate::system::restart_keyboard_hook,
            crate::system::open_data_folder,
            crate::system::open_logs_folder,
            crate::system::get_diagnostics_report,
            crate::system::acknowledge_crash_report,
            crate::system::dismiss_crash_report,
            crate::system::export_diagnostics_zip,
            crate::system::prepare_crash_report,
            crate::system::send_crash_report,
            crate::system::show_crash_report_in_folder,
            crate::system::log_frontend_error,
            crate::system::connect_claude_code,
            crate::system::clear_downloaded_models,
            crate::system::uninstall_moustache,
            crate::updater::check_for_update,
            crate::updater::install_update,
            list_app_rules,
            upsert_app_rule,
            delete_app_rule,
            list_dictionary,
            add_dictionary_term,
            delete_dictionary_term,
            list_learned_candidates,
            promote_learned_candidate,
            reject_learned_candidate,
            list_snippets,
            upsert_snippet,
            delete_snippet,
            search_history,
            start_meeting,
            stop_meeting,
            keep_meeting_recording,
            set_meeting_mic_muted,
            get_active_meeting,
            meeting_pack_installed,
            list_meetings,
            get_meeting,
            set_meeting_correction_applied,
            set_meeting_language,
            get_meeting_language,
            import_dictionary,
            suggest_dictionary_terms,
            update_meeting_notes,
            rename_meeting,
            delete_meeting,
            rename_meeting_speaker,
            rename_meeting_speaker_v2,
            reassign_meeting_segment,
            regenerate_meeting_notes,
            meeting_markdown,
            finish_voice_sample_capture,
            enroll_voice_from_file,
            list_speaker_profiles,
            list_speaker_samples,
            rename_speaker_profile,
            delete_speaker_sample,
            delete_speaker_profile,
            get_detected_call,
            dismiss_call_prompt,
            inspect_media_file,
            start_file_import,
            cancel_file_import,
            get_file_import,
            get_recovery_recording,
            transcribe_recovery_recording,
            export_recovery_wav,
            discard_recovery_recording,
        ])
        .events(collect_events![
            SettingsUpdatedEvent,
            HudStateChangedEvent,
            TranscriptCompletedEvent,
            DownloadProgressEvent,
            RuntimeDiagnosticEvent,
            MicLevelEvent,
            crate::updater::UpdateAvailableEvent,
            crate::updater::UpdateProgressEvent,
            MeetingSegmentEvent,
            MeetingStateEvent,
            MeetingUpdatedEvent,
            CallDetectedEvent,
            FileImportProgressEvent,
            FileImportTelemetryEvent,
        ])
}

pub fn export_bindings(builder: &Builder<tauri::Wry>) {
    let out = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../src/bindings.ts");
    builder
        .export(Typescript::default(), &out)
        .expect("failed to export tauri-specta TypeScript bindings");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_phase1_and_2_typescript_bindings() {
        let builder = specta_builder();
        export_bindings(&builder);
    }
}
