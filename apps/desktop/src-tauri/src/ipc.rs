//! Phase 1 + Phase 2 `tauri-specta` typed command and event contracts.
//!
//! Zero untyped `invoke` strings, zero unbacked Phase 3 Meetings types.

use std::sync::Arc;

use core_audio::{AudioDeviceInfo, CaptureEngine};
use core_context::{
    AppRule, DictionaryEntry, HistoryItem, LearnedCandidate, PhoneticMatcher, SnippetEntry,
};
use core_platform::{
    GestureConfig, HudPosition, HudState, NativeHud, PasteConfig, PermissionOverview,
    PermissionTracker,
};
use core_voice::{
    AnthropicProvider, CloudSttPreset, LlmConfig, LlmPreset, LlmProvider, LlmRequest, LlmTask,
    ModelId, ModelLifecycleManager, ModelStatus, OpenAiCompatProvider, RuntimeDiagnostic,
    keyring_account_name, read_api_key, save_api_key,
};
use serde::{Deserialize, Serialize};
use specta::Type;
use specta_typescript::Typescript;
use tauri::State;
use tauri_specta::{Builder, Event, collect_commands, collect_events};

use crate::AppRuntime;
use crate::orchestrator::Orchestrator;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub gestures: GestureConfig,
    pub paste: PasteConfig,
    pub llm: LlmConfig,
    pub hud: HudPosition,
    pub selected_input_device: Option<String>,
    pub language_hint: Option<String>,
    pub cloud_stt: Option<CloudSttPreset>,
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
    {
        let mut guard = runtime
            .settings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = settings.clone();
    }
    let _ = runtime.platform.set_position(settings.hud);
    orchestrator.sync_gesture_config();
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

#[tauri::command]
#[specta::specta]
pub async fn set_provider_api_key(preset: LlmPreset, secret: String) -> Result<(), String> {
    save_api_key(keyring_account_name(preset), &secret).map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn has_provider_api_key(preset: LlmPreset) -> Result<bool, String> {
    Ok(read_api_key(keyring_account_name(preset)).is_some())
}

#[tauri::command]
#[specta::specta]
pub async fn test_llm_provider(
    preset: LlmPreset,
    model: String,
    base_url: Option<String>,
) -> Result<String, String> {
    let req = LlmRequest {
        task: LlmTask::DictationCleanup,
        system_prompt: "Reply with the exact word OK.".into(),
        user_text: "health check".into(),
    };
    let provider: Box<dyn LlmProvider> = match preset {
        LlmPreset::Anthropic => {
            let key = read_api_key(keyring_account_name(LlmPreset::Anthropic))
                .ok_or_else(|| "Anthropic API key missing".to_owned())?;
            Box::new(AnthropicProvider::new(key, model))
        }
        LlmPreset::OpenRouter => {
            let key = read_api_key(keyring_account_name(LlmPreset::OpenRouter))
                .ok_or_else(|| "OpenRouter API key missing".to_owned())?;
            Box::new(OpenAiCompatProvider::openrouter(key, model))
        }
        LlmPreset::Ollama => Box::new(OpenAiCompatProvider::ollama(base_url.as_deref(), model)),
    };
    let resp = provider.complete(&req).await.map_err(|e| e.to_string())?;
    Ok(format!(
        "{} ({} ms): {}",
        resp.provider_id, resp.latency_ms, resp.text
    ))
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
            test_llm_provider,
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
        ])
        .events(collect_events![
            SettingsUpdatedEvent,
            HudStateChangedEvent,
            TranscriptCompletedEvent,
            DownloadProgressEvent,
            RuntimeDiagnosticEvent,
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
