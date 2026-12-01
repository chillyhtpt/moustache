//! End-to-end Phase 1 + Phase 2 dictation orchestrator:
//! Universal Key (`CapsLockStateMachine`) -> On-Demand `cpal` Capture ->
//! `WaveformMeter` -> Native HUD -> `Silero VAD` / `Smart-Turn` -> `SttProvider` ->
//! `Dictionary/Phonetic` -> AI Polish (Built-In Local AI / OpenRouter / Ollama,
//! Style category or custom `AppRule`, strict 4 s local timeout) ->
//! `PasteEngine` (+ delayed restore & elevated hint) -> 15s scoped auto-learn -> FTS5 History.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_audio::{CaptureEngine, CaptureHandle};
use core_context::{
    AppRule, ContextDatabase, HistoryInsert, HistoryItem, PhoneticMatcher, SnippetVars,
    apply_dictionary_and_phonetic_passes, classify_window, clean_fillers, expand_snippet,
    extract_respellings, is_learnable, rank_hotwords, resolve_rule,
};
use core_platform::{
    ActiveWindow, CapsLockCommand, CapsLockInput, CapsLockPhase, CapsLockStateMachine,
    FocusTracker, HookEvent, HookOptions, HudClickAction, HudState, KeyboardHook, NativeHud,
    PasteEngine, PasteOutcome, RecordingKind, WaveformMeter,
};
use core_voice::{
    CloudStt, LOCAL_MODEL_LOAD_TIMEOUT, LOCAL_POLISH_TIMEOUT, LlmConfig, LlmPreset, LlmProvider,
    LlmRequest, LlmTask, LocalLlmProvider, OpenAiCompatProvider, PolishStyle,
    REMOTE_POLISH_TIMEOUT, RuntimeDiagnostic, SileroVadSession, SmartTurnSession, SttProvider,
    SttRequest, TurnDetector, VadDetector, build_cleanup_prompt, keyring_account_name,
    read_api_key, resolve_llm_target, resolve_shared_onnxruntime_path, sanitize_polish_output,
    supports_parakeet_language,
};
use tauri::AppHandle;
use tauri_specta::Event;

use crate::AppRuntime;
use crate::ipc::{
    AppSettings, HudStateChangedEvent, RuntimeDiagnosticEvent, TranscriptCompletedEvent,
};

pub struct Orchestrator {
    runtime: Arc<AppRuntime>,
    app: Mutex<Option<AppHandle>>,
    machine: Mutex<CapsLockStateMachine>,
    active_capture: Mutex<Option<Box<dyn CaptureHandle>>>,
    captured_window: Mutex<Option<ActiveWindow>>,
    capture_started: Mutex<Option<Instant>>,
    last_kind: Mutex<RecordingKind>,
    smart_turn_cancel: Mutex<Option<Arc<AtomicBool>>>,
    phonetic: PhoneticMatcher,
}

impl Orchestrator {
    pub fn new(runtime: Arc<AppRuntime>) -> Arc<Self> {
        let initial_gestures = runtime
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .gestures;
        let orch = Arc::new(Self {
            runtime,
            app: Mutex::new(None),
            machine: Mutex::new(CapsLockStateMachine::new(initial_gestures)),
            active_capture: Mutex::new(None),
            captured_window: Mutex::new(None),
            capture_started: Mutex::new(None),
            last_kind: Mutex::new(RecordingKind::PushToTalk),
            smart_turn_cancel: Mutex::new(None),
            phonetic: PhoneticMatcher::new(),
        });

        // Wire Native HUD Stop/Cancel button clicks back into the Caps Lock state machine.
        let weak_hud = Arc::downgrade(&orch);
        orch.runtime.platform.on_click(Arc::new(move |action| {
            if let Some(this) = weak_hud.upgrade() {
                let input = match action {
                    HudClickAction::Start => CapsLockInput::HudStartClicked,
                    HudClickAction::Stop => CapsLockInput::HudStopClicked,
                    HudClickAction::Cancel => CapsLockInput::HudCancelClicked,
                };
                this.dispatch_input(input);
            }
        }));

        orch
    }

    pub fn bind_app(self: &Arc<Self>, app: AppHandle) {
        *self.app.lock().unwrap_or_else(|e| e.into_inner()) = Some(app);
        self.start_hooks_if_permitted();
    }

    pub fn sync_gesture_config(&self) {
        let cfg = self
            .runtime
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .gestures;
        self.machine
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set_config(cfg);
    }

    /// Re-installs the keyboard hook (used by the Settings diagnostic retry button).
    pub fn restart_hooks(self: &Arc<Self>) -> core_platform::HookHealth {
        self.runtime
            .hook_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stop();
        self.start_hooks_if_permitted();
        self.runtime
            .hook_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .health()
    }

    /// Updates the trigger key atomically if the hook is already running, or starts it.
    pub fn sync_trigger_key(self: &Arc<Self>) {
        self.start_hooks_if_permitted();
    }

    pub fn start_hooks_if_permitted(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        *self
            .runtime
            .hook_sink
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(Box::new(move |ev| {
            if let Some(this) = weak.upgrade() {
                match ev {
                    HookEvent::CapsLockDown => this.dispatch_input(CapsLockInput::KeyDown),
                    HookEvent::CapsLockUp => this.dispatch_input(CapsLockInput::KeyUp),
                    HookEvent::EscapePressed => {
                        this.dispatch_input(CapsLockInput::HudCancelClicked)
                    }
                    HookEvent::SessionResumed => {}
                }
            }
        }));

        let trigger = self
            .runtime
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .trigger_key;
        let opts = HookOptions {
            trigger,
            ..HookOptions::default()
        };
        let mut hook = self
            .runtime
            .hook_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if hook.health().active {
            if let Err(err) = hook.update_options(opts) {
                tracing::warn!("updating keyboard hook options failed: {err}");
            }
            return;
        }
        let sink = Arc::clone(&self.runtime.hook_sink);
        let res = hook.start(
            opts,
            Box::new(move |ev| {
                if let Some(cb) = sink.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                    cb(ev);
                }
            }),
        );
        if let Err(err) = res {
            tracing::warn!("global keyboard hook inactive: {err}");
        }
    }

    pub fn dispatch_input(self: &Arc<Self>, input: CapsLockInput) {
        let commands = {
            let mut sm = self.machine.lock().unwrap_or_else(|e| e.into_inner());
            sm.handle(input, Instant::now())
        };
        for cmd in commands {
            self.execute_command(cmd);
        }
    }

    fn execute_command(self: &Arc<Self>, cmd: CapsLockCommand) {
        match cmd {
            CapsLockCommand::StartCapture(kind) => {
                *self.last_kind.lock().unwrap_or_else(|e| e.into_inner()) = kind;
                *self
                    .captured_window
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = self.runtime.platform.frontmost();
                *self
                    .capture_started
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());

                let (device_id, llm_cfg) = {
                    let settings = self
                        .runtime
                        .settings
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    (settings.selected_input_device.clone(), settings.llm.clone())
                };
                // Load the local AI model while the user is still speaking.
                if llm_cfg.preset == LlmPreset::Local {
                    let engine = Arc::clone(&self.runtime.local_llm);
                    tauri::async_runtime::spawn(async move {
                        engine.prewarm(llm_cfg.local_tier).await;
                    });
                }
                let meter: Arc<WaveformMeter> = Arc::clone(&self.runtime.meter);
                self.runtime.platform.attach_meter(Arc::clone(&meter));
                self.set_hud(HudState::Recording {
                    hands_free: kind == RecordingKind::HandsFree,
                });

                match self
                    .runtime
                    .audio
                    .start_capture(device_id.as_deref(), meter)
                {
                    Ok(handle) => {
                        *self
                            .active_capture
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = Some(handle);
                        if kind == RecordingKind::HandsFree {
                            self.start_smart_turn_monitor();
                        }
                    }
                    Err(err) => {
                        tracing::error!("microphone activation failed: {err}");
                        self.set_hud(HudState::Notice {
                            message: format!("Microphone error: {err}"),
                            is_error: true,
                        });
                        let mut sm = self.machine.lock().unwrap_or_else(|e| e.into_inner());
                        let _ = sm.handle(CapsLockInput::HudCancelClicked, Instant::now());
                    }
                }
            }

            CapsLockCommand::EnterHandsFreeLock => {
                *self.last_kind.lock().unwrap_or_else(|e| e.into_inner()) =
                    RecordingKind::HandsFree;
                self.set_hud(HudState::Recording { hands_free: true });
                self.start_smart_turn_monitor();
            }

            CapsLockCommand::ArmDoubleTapTimer { token, after } => {
                let this = Arc::clone(self);
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(after).await;
                    let phase = this
                        .machine
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .phase();
                    if matches!(phase, CapsLockPhase::AwaitingSecondTap { token: t } if t == token)
                    {
                        this.dispatch_input(CapsLockInput::DoubleTapTimeout(token));
                    }
                });
            }

            CapsLockCommand::CancelCapture {
                pass_through_caps_lock,
            } => {
                self.cancel_smart_turn_monitor();
                if let Some(handle) = self
                    .active_capture
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    let _ = handle.stop();
                }
                self.set_hud(HudState::Idle);
                let _ = self.runtime.platform.hide();
                if pass_through_caps_lock
                    && let Err(err) = self
                        .runtime
                        .hook_guard
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .send_native_caps_lock_toggle()
                {
                    tracing::warn!("native Caps Lock passthrough failed: {err}");
                }
            }

            CapsLockCommand::FinishCapture => {
                self.cancel_smart_turn_monitor();
                let handle = self
                    .active_capture
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                let window = self
                    .captured_window
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                    .unwrap_or_default();
                let audio_ms = self
                    .capture_started
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                    .map_or(0, |s| s.elapsed().as_millis() as i64);
                let kind = *self.last_kind.lock().unwrap_or_else(|e| e.into_inner());

                let this = Arc::clone(self);
                tauri::async_runtime::spawn(async move {
                    this.finish_pipeline(handle, window, kind, audio_ms).await;
                });
            }
        }
    }

    async fn finish_pipeline(
        self: &Arc<Self>,
        handle: Option<Box<dyn CaptureHandle>>,
        window: ActiveWindow,
        kind: RecordingKind,
        audio_ms: i64,
    ) {
        self.set_hud(HudState::Processing);

        let raw_samples = match handle {
            Some(h) => tokio::task::spawn_blocking(move || h.stop())
                .await
                .unwrap_or_default(),
            None => Vec::new(),
        };

        let settings = self
            .runtime
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        // Trim leading/trailing silence through Silero VAD v6.3 if installed cleanly.
        let vad_trimmed = self.apply_silero_trim(&raw_samples).await;
        if vad_trimmed.len() < 1_600 {
            self.finish_cleanup(HudState::Idle);
            return;
        }

        let rules = self.runtime.db.list_app_rules().unwrap_or_default();
        let active_rule: Option<AppRule> = resolve_rule(&rules, &window).cloned();
        let dict_entries = self.runtime.db.list_dictionary().unwrap_or_default();
        let snippets = self.runtime.db.list_snippets().unwrap_or_default();
        let rule_boost = active_rule
            .as_ref()
            .map(|r| r.vocabulary_boost.as_slice())
            .unwrap_or(&[]);
        let hotwords = rank_hotwords(&dict_entries, rule_boost);

        let stt_req = SttRequest {
            language_hint: settings.language_hint.clone(),
            hotwords,
        };

        let stt_result = self.run_stt(&settings, &vad_trimmed, &stt_req).await;
        let transcript = match stt_result {
            Ok(t) => t,
            Err(err) => {
                tracing::warn!("STT failed: {err}");
                self.finish_cleanup(HudState::Notice {
                    message: err.to_string(),
                    is_error: true,
                });
                return;
            }
        };

        if transcript.text.trim().is_empty() {
            self.finish_cleanup(HudState::Idle);
            return;
        }

        // Stage 2: Exact misspelling + Double Metaphone/Jaro-Winkler pass.
        let stage2_text =
            apply_dictionary_and_phonetic_passes(&transcript.text, &dict_entries, &self.phonetic);
        // Instant filler cleaner (~1 ms): clean text even when AI Polish is off or slow.
        let stage2_text = if settings.remove_fillers {
            clean_fillers(&stage2_text)
        } else {
            stage2_text
        };
        if stage2_text.trim().is_empty() {
            self.finish_cleanup(HudState::Idle);
            return;
        }

        // Snippet shortcut check (with dynamic {{date}}, {{time}}, {{clipboard}}).
        let (final_text, llm_provider_id, llm_ms, polish_note) = if let Some(expanded) =
            expand_snippet(&stage2_text, &snippets, &SnippetVars::default())
        {
            (expanded, None, 0i64, None)
        } else {
            self.run_llm_cleanup(&settings, active_rule.as_ref(), &window, &stage2_text)
                .await
        };

        let paste_res = {
            let platform = &self.runtime.platform;
            let text_clone = final_text.clone();
            let paste_cfg = settings.paste;
            platform.insert_text(&text_clone, paste_cfg)
        };

        match paste_res {
            Ok(PasteOutcome::CopiedElevatedTarget) => {
                self.set_hud(HudState::Notice {
                    message: "Elevated window: text copied (Ctrl+V manually)".into(),
                    is_error: false,
                });
            }
            Ok(_) => {
                if active_rule.as_ref().is_some_and(|r| r.auto_enter) {
                    let _ = self.runtime.platform.send_enter();
                }
                self.set_hud(HudState::Idle);
                let _ = self.runtime.platform.hide();
            }
            Err(err) => {
                self.set_hud(HudState::Notice {
                    message: format!("Paste error: {err}"),
                    is_error: true,
                });
            }
        }

        // Stage 3: Scoped 15s post-paste accessibility listener for self-learning dictionary.
        if window.pid != 0 {
            let db_ref = Arc::clone(&self.runtime);
            let pasted_baseline = final_text.clone();
            let app_label = window.app_name.clone();
            self.runtime.platform.watch_post_paste_edits(
                window.pid,
                15_000,
                Box::new(move |edited_field| {
                    record_post_paste_corrections(
                        &db_ref.db,
                        &pasted_baseline,
                        &edited_field,
                        &app_label,
                    );
                }),
            );
        }

        if let Ok(saved) = self.runtime.db.insert_history(&HistoryInsert {
            mode: match kind {
                RecordingKind::PushToTalk => "push_to_talk".into(),
                RecordingKind::HandsFree => "hands_free".into(),
            },
            app_name: window.app_name,
            bundle_or_exe: window.bundle_or_exe,
            browser_domain: window.browser_domain,
            applied_rule_id: active_rule.map(|r| r.id),
            raw_text: transcript.text,
            final_text,
            language: transcript.detected_language,
            stt_provider: transcript.provider_id,
            llm_provider: llm_provider_id,
            polish_note,
            audio_ms,
            stt_ms: transcript.latency_ms as i64,
            llm_ms,
        }) {
            self.emit_history_item(saved);
        }

        self.dispatch_input(CapsLockInput::ProcessingCompleted);
    }

    async fn apply_silero_trim(&self, samples: &[f32]) -> Vec<f32> {
        let vad_dir = self
            .runtime
            .models
            .model_dir(core_voice::ModelId::SileroVadV6);
        let vad_file = vad_dir.join("silero_vad.onnx");
        if !vad_file.exists() {
            return samples.to_vec();
        }
        let cloned = samples.to_vec();
        tokio::task::spawn_blocking(move || {
            let Ok(mut vad) = SileroVadSession::load(&vad_file, 0.35) else {
                return cloned;
            };
            for chunk in cloned.as_chunks::<512>().0 {
                let _ = vad.process_512_samples(chunk);
            }
            let kept = vad.drain_speech();
            if kept.is_empty() { cloned } else { kept }
        })
        .await
        .unwrap_or_else(|_| samples.to_vec())
    }

    async fn run_stt(
        &self,
        settings: &AppSettings,
        samples_16k: &[f32],
        req: &SttRequest,
    ) -> Result<core_voice::TranscriptResult, core_voice::VoiceError> {
        if let Some(cloud_preset) = settings.cloud_stt {
            let key_name = match cloud_preset {
                core_voice::CloudSttPreset::OpenAiTranscribe => "api_key_openai_stt",
                core_voice::CloudSttPreset::DeepgramFlux => "api_key_deepgram_stt",
                core_voice::CloudSttPreset::ElevenLabsScribe => "api_key_elevenlabs_stt",
            };
            let key = read_api_key(key_name).unwrap_or_default();
            return CloudStt::new(cloud_preset, key)
                .transcribe_16khz(samples_16k, req)
                .await;
        }
        if supports_parakeet_language(req.language_hint.as_deref()) {
            let (res, diag) = self
                .runtime
                .parakeet
                .transcribe_16khz_with_diagnostics(samples_16k, req)
                .await?;
            if let Some(d) = diag {
                self.emit_diagnostic(d);
            }
            Ok(res)
        } else {
            let (res, diag) = self
                .runtime
                .whisper_turbo
                .transcribe_16khz_with_diagnostics(samples_16k, req)
                .await?;
            if let Some(d) = diag {
                self.emit_diagnostic(d);
            }
            Ok(res)
        }
    }

    async fn run_llm_cleanup(
        &self,
        settings: &AppSettings,
        rule: Option<&AppRule>,
        window: &ActiveWindow,
        raw_text: &str,
    ) -> (String, Option<String>, i64, Option<String>) {
        let cleanup_enabled = rule.is_none_or(|r| r.cleanup_level != "none");
        let raw = |note: Option<&str>| (raw_text.to_owned(), None, 0, note.map(str::to_owned));
        if !cleanup_enabled {
            return raw(None);
        }

        let llm_cfg: &LlmConfig = &settings.llm;
        let preset = resolve_llm_target(llm_cfg, rule.and_then(|r| r.llm_preset_override));
        let remote_model = rule
            .and_then(|r| r.llm_model_override.clone())
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| llm_cfg.remote_model(preset).to_owned());

        let (provider, timeout): (Box<dyn LlmProvider>, Duration) = match preset {
            LlmPreset::Off => return raw(None),
            LlmPreset::Local => {
                if !self.runtime.local_llm.is_available(llm_cfg.local_tier) {
                    return raw(Some("Local AI model is not downloaded"));
                }
                // Cold start: wait up to 10 s for the model to load. The load runs in a
                // detached task, so this timeout never cancels a load in progress; the
                // 4 s generation timeout below starts only after the model is ready.
                let engine = Arc::clone(&self.runtime.local_llm);
                let tier = llm_cfg.local_tier;
                let load =
                    tauri::async_runtime::spawn(async move { engine.ensure_loaded(tier).await });
                match tokio::time::timeout(LOCAL_MODEL_LOAD_TIMEOUT, load).await {
                    Ok(Ok(Ok(()))) => {}
                    Ok(Ok(Err(err))) => {
                        tracing::warn!("local AI could not start: {err}");
                        return raw(Some("Local AI could not start"));
                    }
                    Ok(Err(err)) => {
                        tracing::warn!("local AI load task failed: {err}");
                        return raw(Some("Local AI could not start"));
                    }
                    Err(_) => {
                        tracing::warn!(
                            "local AI still loading after {LOCAL_MODEL_LOAD_TIMEOUT:?}; using raw text"
                        );
                        return raw(Some("Local AI was still loading"));
                    }
                }
                (
                    Box::new(LocalLlmProvider::new(
                        Arc::clone(&self.runtime.local_llm),
                        llm_cfg.local_tier,
                    )),
                    LOCAL_POLISH_TIMEOUT,
                )
            }
            LlmPreset::OpenRouter => {
                let Some(key) = keyring_account_name(LlmPreset::OpenRouter).and_then(read_api_key)
                else {
                    return raw(Some("OpenRouter key is missing"));
                };
                (
                    Box::new(OpenAiCompatProvider::openrouter(key, remote_model)),
                    REMOTE_POLISH_TIMEOUT,
                )
            }
            LlmPreset::Ollama => (
                Box::new(OpenAiCompatProvider::ollama(
                    llm_cfg.ollama_base_url.as_deref(),
                    remote_model,
                )),
                REMOTE_POLISH_TIMEOUT,
            ),
        };

        let style = match rule {
            Some(r) => PolishStyle::from_tone(&r.tone),
            None => settings.styles.style_for(classify_window(window)),
        };
        let custom = rule.map_or("", |r| r.custom_prompt.as_str());
        let app_label = match window.browser_domain.as_deref() {
            Some(domain) => format!("{} ({domain})", window.app_name),
            None => window.app_name.clone(),
        };
        let request = LlmRequest {
            task: if rule.is_some() {
                LlmTask::AppRuleFormatting
            } else {
                LlmTask::DictationCleanup
            },
            system_prompt: build_cleanup_prompt(style, &app_label, custom),
            user_text: raw_text.to_owned(),
        };

        match tokio::time::timeout(timeout, provider.complete(&request)).await {
            Ok(Ok(resp)) => match sanitize_polish_output(raw_text, &resp.text) {
                Some(text) => (
                    text,
                    Some(resp.provider_id.to_owned()),
                    resp.latency_ms as i64,
                    None,
                ),
                None => {
                    tracing::warn!("AI Polish output rejected by guardrails; using raw text");
                    raw(Some("AI Polish answer was rejected by the safety check"))
                }
            },
            Ok(Err(err)) => {
                tracing::warn!("AI Polish skipped ({err})");
                raw(Some("AI Polish failed"))
            }
            Err(_) => {
                tracing::warn!("AI Polish timed out after {timeout:?}; using raw text");
                raw(Some(if timeout == LOCAL_POLISH_TIMEOUT {
                    "AI Polish took longer than 4 s"
                } else {
                    "AI Polish took longer than 8 s"
                }))
            }
        }
    }

    fn start_smart_turn_monitor(self: &Arc<Self>) {
        self.cancel_smart_turn_monitor();
        let vad_file = self
            .runtime
            .models
            .model_dir(core_voice::ModelId::SileroVadV6)
            .join("silero_vad.onnx");
        let turn_file = self
            .runtime
            .models
            .model_dir(core_voice::ModelId::SmartTurnV3_2)
            .join("smart-turn-v3.2-cpu.onnx");
        if !vad_file.exists() || !turn_file.exists() {
            return;
        }

        let cancel = Arc::new(AtomicBool::new(false));
        *self
            .smart_turn_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&cancel));
        let this = Arc::clone(self);

        tauri::async_runtime::spawn(async move {
            let ort_path = resolve_shared_onnxruntime_path();
            let loaded = tokio::task::spawn_blocking(move || {
                let vad = SileroVadSession::load(&vad_file, 0.35)?;
                let (turn, diag) =
                    SmartTurnSession::load_with_diagnostics(&turn_file, ort_path.as_deref())?;
                Ok::<_, core_voice::VoiceError>((vad, turn, diag))
            })
            .await;

            let (mut vad, mut turn, diag) = match loaded {
                Ok(Ok(pair)) => pair,
                Ok(Err(err)) => {
                    tracing::warn!("Smart-Turn monitor disabled: {err}");
                    return;
                }
                Err(_) => return,
            };
            if let Some(d) = diag {
                this.emit_diagnostic(d);
            }

            let mut consumed_total = 0usize;
            let mut heard_speech = false;
            let mut silence_chunks = 0usize;

            while !cancel.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                let snapshot = {
                    let guard = this
                        .active_capture
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    guard.as_ref().map(|h| h.recent_16khz_snapshot(128_000))
                };
                let Some((total, trailing)) = snapshot else {
                    break;
                };
                let new_samples = total.saturating_sub(consumed_total);
                if new_samples < 512 {
                    continue;
                }
                let available = trailing.len().min(new_samples);
                let slice_start = trailing.len() - available;
                let unaligned = &trailing[slice_start..];
                let full_chunks = unaligned.len() / 512;
                for c in 0..full_chunks {
                    let frame = &unaligned[c * 512..(c + 1) * 512];
                    if let Ok(dec) = vad.process_512_samples(frame) {
                        if dec.is_speech {
                            heard_speech = true;
                            silence_chunks = 0;
                        } else if heard_speech {
                            silence_chunks += 1;
                        }
                    }
                }
                consumed_total = total - (unaligned.len() - full_chunks * 512);

                if heard_speech && silence_chunks >= 10 {
                    let eval = tokio::task::spawn_blocking(move || {
                        let res = turn.is_turn_complete(&trailing);
                        (turn, res)
                    })
                    .await;
                    let Ok((returned_turn, res)) = eval else {
                        break;
                    };
                    turn = returned_turn;
                    match res {
                        Ok(decision) if decision.turn_complete => {
                            this.dispatch_input(CapsLockInput::SemanticTurnCompleted);
                            break;
                        }
                        Ok(_) => {
                            silence_chunks = 0;
                        }
                        Err(err) => {
                            tracing::warn!("Smart-Turn evaluation error: {err}");
                            break;
                        }
                    }
                }
            }
        });
    }

    fn cancel_smart_turn_monitor(&self) {
        if let Some(flag) = self
            .smart_turn_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            flag.store(true, Ordering::Release);
        }
    }

    fn finish_cleanup(&self, state: HudState) {
        self.set_hud(state.clone());
        if matches!(state, HudState::Idle) {
            let _ = self.runtime.platform.hide();
        }
        self.dispatch_state_reset();
    }

    fn dispatch_state_reset(&self) {
        let mut sm = self.machine.lock().unwrap_or_else(|e| e.into_inner());
        let _ = sm.handle(CapsLockInput::ProcessingCompleted, Instant::now());
    }

    fn set_hud(&self, state: HudState) {
        *self
            .runtime
            .hud_state
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = state.clone();
        if matches!(state, HudState::Idle) {
            let _ = self.runtime.platform.set_state(HudState::Idle);
        } else {
            let _ = self.runtime.platform.show();
            let _ = self.runtime.platform.set_state(state.clone());
        }
        if let Some(app) = self.app.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = HudStateChangedEvent(state).emit(app);
        }
    }

    fn emit_history_item(&self, item: HistoryItem) {
        if let Some(app) = self.app.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = TranscriptCompletedEvent(item).emit(app);
        }
    }

    fn emit_diagnostic(&self, diag: RuntimeDiagnostic) {
        if let Some(app) = self.app.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = RuntimeDiagnosticEvent(diag).emit(app);
        }
    }
}

fn record_post_paste_corrections(
    db: &ContextDatabase,
    baseline: &str,
    edited: &str,
    app_name: &str,
) {
    let matcher = PhoneticMatcher::new();
    for (old, new) in extract_respellings(baseline, edited) {
        if !is_learnable(&old, &new) {
            continue;
        }
        let pkey = matcher.primary_code(&new);
        let _ = db.record_learned_candidate(&old, &new, app_name, &pkey, false);
    }
    let _ = Duration::from_secs(1);
}
