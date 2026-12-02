//! End-to-end Phase 1 + Phase 2 dictation orchestrator:
//! Universal Key (`CapsLockStateMachine`) -> On-Demand `cpal` Capture ->
//! `WaveformMeter` -> Native HUD -> `Silero VAD` / `Smart-Turn` -> `SttProvider` ->
//! `Dictionary/Phonetic` -> AI Polish (Built-In Local AI / OpenRouter / Ollama,
//! Style category or custom `AppRule`, strict 4 s local timeout) ->
//! `PasteEngine` (+ delayed restore & elevated hint) -> 15s scoped auto-learn -> FTS5 History.

use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_audio::{
    CaptureEngine, CaptureHandle, CaptureStopOutput, SpillConfig, archive_to_recent_ring,
    discard_recovery_file, meta_path_for, pcm_sample_count,
};
use core_context::{
    AppRule, ContextDatabase, HistoryInsert, HistoryItem, PhoneticMatcher, SnippetVars,
    apply_dictionary_and_phonetic_passes, classify_window, clean_fillers, expand_snippet,
    extract_respellings, is_learnable, rank_hotwords, resolve_rule,
};
use core_platform::{
    ActiveWindow, CapsLockCommand, CapsLockInput, CapsLockPhase, CapsLockStateMachine,
    FocusTracker, HookEvent, HookOptions, HudClickAction, HudState, KeyboardHook, NativeHud,
    PasteEngine, PasteOutcome, PasteTarget, RecordingKind, WaveformMeter,
};
use core_voice::{
    CHUNK_THRESHOLD_SAMPLES, ChunkTranscodeProgress, CloudStt, LOCAL_MODEL_LOAD_TIMEOUT,
    LOCAL_POLISH_TIMEOUT, LlmConfig, LlmPreset, LlmProvider, LocalLlmProvider,
    OpenAiCompatProvider, PolishStyle, REMOTE_POLISH_TIMEOUT, RuntimeDiagnostic, SafePolishOutcome,
    SileroVadSession, SmartTurnSession, SttProvider, SttRequest, TranscriptResult, TurnDetector,
    VadDetector, VoiceError, keyring_account_name, polish_text_safely, read_api_key,
    resolve_llm_target, resolve_shared_onnxruntime_path, supports_parakeet_language,
    transcribe_16khz_chunked, transcribe_pcm16_reader_chunked,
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
    captured_target: Mutex<Option<PasteTarget>>,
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
            captured_target: Mutex::new(None),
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
                    .captured_target
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = self.runtime.platform.frontmost_target();
                *self
                    .capture_started
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());

                let (device_id, llm_cfg, language_hint) = {
                    let settings = self
                        .runtime
                        .settings
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    (
                        settings.selected_input_device.clone(),
                        settings.llm.clone(),
                        settings.language_hint.clone(),
                    )
                };
                let window_snapshot = self
                    .captured_window
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
                    .unwrap_or_default();
                let spill = SpillConfig {
                    recovery_dir: self.runtime.data_root.join("recovery"),
                    language: language_hint.unwrap_or_else(|| "auto".into()),
                    app_name: window_snapshot.app_name,
                    bundle_or_exe: window_snapshot.bundle_or_exe,
                    mode: match kind {
                        RecordingKind::PushToTalk => "push_to_talk".into(),
                        RecordingKind::HandsFree => "hands_free".into(),
                    },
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

                match self.runtime.audio.start_capture_with_spill(
                    device_id.as_deref(),
                    meter,
                    Some(spill),
                ) {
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
                *self
                    .captured_window
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                *self
                    .captured_target
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                if let Some(handle) = self
                    .active_capture
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    let out = handle.stop_with_recovery();
                    if let Some(ref path) = out.pcm_path {
                        let _ = discard_recovery_file(path);
                    }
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
                let captured_target = self
                    .captured_target
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                let audio_ms = self
                    .capture_started
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                    .map_or(0, |s| s.elapsed().as_millis() as i64);
                let kind = *self.last_kind.lock().unwrap_or_else(|e| e.into_inner());

                let this = Arc::clone(self);
                tauri::async_runtime::spawn(async move {
                    this.finish_pipeline(handle, window, captured_target, kind, audio_ms)
                        .await;
                });
            }
        }
    }

    async fn finish_pipeline(
        self: &Arc<Self>,
        handle: Option<Box<dyn CaptureHandle>>,
        window: ActiveWindow,
        captured_target: Option<PasteTarget>,
        kind: RecordingKind,
        audio_ms: i64,
    ) {
        self.set_hud(HudState::Processing);

        let stop_out = match handle {
            Some(h) => tokio::task::spawn_blocking(move || h.stop_with_recovery())
                .await
                .unwrap_or(CaptureStopOutput {
                    tail_samples: Vec::new(),
                    total_samples: 0,
                    pcm_path: None,
                }),
            None => CaptureStopOutput {
                tail_samples: Vec::new(),
                total_samples: 0,
                pcm_path: None,
            },
        };

        let pcm_path = stop_out.pcm_path.clone();
        if stop_out.total_samples < 1_600 {
            if let Some(ref p) = pcm_path {
                let _ = discard_recovery_file(p);
            }
            self.finish_cleanup(HudState::Idle);
            return;
        }

        let settings = self
            .runtime
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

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

        let stt_result = if stop_out.total_samples <= CHUNK_THRESHOLD_SAMPLES as u64
            && stop_out.total_samples as usize <= stop_out.tail_samples.len()
        {
            // Short recording (< 25 s): trim silence cleanly via Silero VAD then single-shot decode.
            let vad_trimmed = self.apply_silero_trim(&stop_out.tail_samples).await;
            if vad_trimmed.len() < 1_600 {
                if let Some(ref p) = pcm_path {
                    let _ = discard_recovery_file(p);
                }
                self.finish_cleanup(HudState::Idle);
                return;
            }
            self.run_stt(&settings, &vad_trimmed, &stt_req).await
        } else {
            // Long recording (>= 25 s or spilled beyond RAM tail): stream chunks from disk <= 25 s each.
            self.run_chunked_stt_from_output(&settings, &stop_out, &stt_req, true)
                .await
        };

        let transcript = match stt_result {
            Ok(t) => t,
            Err(err) => {
                // Keep any active_dictation.pcm intact so the user can export WAV or retry on restart!
                tracing::warn!("STT failed: {err}");
                self.finish_cleanup(HudState::Notice {
                    message: err.to_string(),
                    is_error: true,
                });
                return;
            }
        };

        if transcript.text.trim().is_empty() {
            if let Some(ref p) = pcm_path {
                let _ = discard_recovery_file(p);
            }
            self.finish_cleanup(HudState::Idle);
            return;
        }

        // Stage 2: Exact misspelling + Double Metaphone/Jaro-Winkler pass + deterministic fillers.
        let stage2_text =
            apply_dictionary_and_phonetic_passes(&transcript.text, &dict_entries, &self.phonetic);
        let stage2_text = if settings.remove_fillers {
            clean_fillers(&stage2_text)
        } else {
            stage2_text
        };
        if stage2_text.trim().is_empty() {
            if let Some(ref p) = pcm_path {
                let _ = discard_recovery_file(p);
            }
            self.finish_cleanup(HudState::Idle);
            return;
        }

        let snippet_expanded = expand_snippet(&stage2_text, &snippets, &SnippetVars::default());
        let mode_str = match kind {
            RecordingKind::PushToTalk => "push_to_talk",
            RecordingKind::HandsFree => "hands_free",
        };
        let raw_insert = HistoryInsert {
            mode: mode_str.to_owned(),
            app_name: window.app_name.clone(),
            bundle_or_exe: window.bundle_or_exe.clone(),
            browser_domain: window.browser_domain.clone(),
            applied_rule_id: active_rule.as_ref().map(|r| r.id.clone()),
            raw_text: transcript.text.clone(),
            final_text: stage2_text.clone(),
            language: transcript.detected_language.clone(),
            stt_provider: transcript.provider_id.clone(),
            llm_provider: None,
            polish_note: None,
            audio_ms,
            stt_ms: transcript.latency_ms as i64,
            llm_ms: 0,
            paste_ms: 0,
        };

        let cleanup_target = if snippet_expanded.is_none() {
            Some(
                self.resolve_llm_cleanup_target(&settings, active_rule.as_ref(), &window)
                    .await,
            )
        } else {
            None
        };

        // Commit raw STT transcript to SQLite BEFORE AI polish or clipboard paste.
        let (saved_item, final_text) = persist_raw_then_polish(
            &self.runtime.db,
            &raw_insert,
            cleanup_target,
            snippet_expanded,
            &stage2_text,
        )
        .await;

        // Only archive the spill file into `recovery/recent/` after SQLite commit succeeded.
        if saved_item.is_some()
            && let Some(ref p) = pcm_path
        {
            let _ = archive_to_recent_ring(&self.runtime.data_root.join("recovery"), p);
        }

        let paste_started = Instant::now();
        let paste_res = {
            let platform = &self.runtime.platform;
            let text_clone = final_text.clone();
            let paste_cfg = settings.paste;
            platform.insert_text_with_target(&text_clone, captured_target.as_ref(), paste_cfg)
        };
        let paste_ms = paste_started.elapsed().as_millis() as i64;

        if let Some(mut saved) = saved_item {
            let _ = self.runtime.db.update_history_paste_ms(saved.id, paste_ms);
            saved.paste_ms = paste_ms;
            self.emit_history_item(saved);
        }

        match paste_res {
            Ok(PasteOutcome::CopiedElevatedTarget) => {
                self.set_hud(HudState::Notice {
                    message: "Elevated window: text copied (Ctrl+V manually)".into(),
                    is_error: false,
                });
            }
            Ok(PasteOutcome::CopiedNoTarget) => {
                self.set_hud(HudState::Notice {
                    message: "Copied — press Ctrl+V".into(),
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
            let pasted_baseline = final_text;
            let app_label = window.app_name;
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

        self.dispatch_input(CapsLockInput::ProcessingCompleted);
    }

    /// Transcribes an unfinalized `.pcm` recovery recording in bounded chunks and saves
    /// it to History without touching the user's clipboard/active window.
    pub async fn transcribe_recovery_file(&self, pcm_path: &Path) -> Result<HistoryItem, String> {
        let samples_count = pcm_sample_count(pcm_path).map_err(|e| e.to_string())?;
        if samples_count < 1_600 {
            let _ = discard_recovery_file(pcm_path);
            return Err("Recovery recording has no audible audio.".into());
        }

        let sidecar: Option<core_audio::DictationMeta> =
            std::fs::read_to_string(meta_path_for(pcm_path))
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok());
        let audio_ms = ((samples_count * 1000) / 16_000) as i64;
        let mode_str = match sidecar.as_ref().map(|m| m.mode.as_str()) {
            Some("hands_free") => "hands_free",
            _ => "push_to_talk",
        };
        let app_name = sidecar
            .as_ref()
            .map(|m| m.app_name.clone())
            .unwrap_or_default();
        let bundle_or_exe = sidecar
            .as_ref()
            .map(|m| m.bundle_or_exe.clone())
            .unwrap_or_default();

        let settings = self
            .runtime
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let language_hint = sidecar
            .as_ref()
            .map(|m| m.language.clone())
            .filter(|l| !l.is_empty() && l != "auto")
            .or_else(|| settings.language_hint.clone());
        let dict_entries = self.runtime.db.list_dictionary().unwrap_or_default();
        let hotwords = rank_hotwords(&dict_entries, &[]);
        let stt_req = SttRequest {
            language_hint,
            hotwords,
        };
        let stop_out = CaptureStopOutput {
            tail_samples: Vec::new(),
            total_samples: samples_count,
            pcm_path: Some(pcm_path.to_path_buf()),
        };

        let transcript = self
            .run_chunked_stt_from_output(&settings, &stop_out, &stt_req, false)
            .await
            .map_err(|e| e.to_string())?;

        if transcript.text.trim().is_empty() {
            return Err("No speech was detected in the recovered recording.".into());
        }

        let stage2_text =
            apply_dictionary_and_phonetic_passes(&transcript.text, &dict_entries, &self.phonetic);
        let stage2_text = if settings.remove_fillers {
            clean_fillers(&stage2_text)
        } else {
            stage2_text
        };

        let raw_insert = HistoryInsert {
            mode: mode_str.to_owned(),
            app_name: app_name.clone(),
            bundle_or_exe,
            browser_domain: None,
            applied_rule_id: None,
            raw_text: transcript.text.clone(),
            final_text: stage2_text.clone(),
            language: transcript.detected_language.clone(),
            stt_provider: transcript.provider_id.clone(),
            llm_provider: None,
            polish_note: None,
            audio_ms,
            stt_ms: transcript.latency_ms as i64,
            llm_ms: 0,
            paste_ms: 0,
        };
        let win = ActiveWindow {
            app_name,
            ..Default::default()
        };
        let cleanup_target = Some(self.resolve_llm_cleanup_target(&settings, None, &win).await);
        let (saved_item, _) = persist_raw_then_polish(
            &self.runtime.db,
            &raw_insert,
            cleanup_target,
            None,
            &stage2_text,
        )
        .await;

        let saved = saved_item.ok_or_else(|| "Failed to save transcript to history.".to_owned())?;
        let _ = archive_to_recent_ring(&self.runtime.data_root.join("recovery"), pcm_path);
        self.emit_history_item(saved.clone());
        Ok(saved)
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
    ) -> Result<TranscriptResult, VoiceError> {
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

    async fn run_chunked_stt_from_output(
        &self,
        settings: &AppSettings,
        stop_out: &CaptureStopOutput,
        req: &SttRequest,
        update_hud: bool,
    ) -> Result<TranscriptResult, VoiceError> {
        let silero = self
            .runtime
            .models
            .installed_primary_file(core_voice::ModelId::SileroVadV6);
        let cloud_provider = settings.cloud_stt.map(|preset| {
            let key_name = match preset {
                core_voice::CloudSttPreset::OpenAiTranscribe => "api_key_openai_stt",
                core_voice::CloudSttPreset::DeepgramFlux => "api_key_deepgram_stt",
                core_voice::CloudSttPreset::ElevenLabsScribe => "api_key_elevenlabs_stt",
            };
            let key = read_api_key(key_name).unwrap_or_default();
            CloudStt::new(preset, key)
        });
        let provider: &dyn SttProvider = if let Some(ref c) = cloud_provider {
            c
        } else if supports_parakeet_language(req.language_hint.as_deref()) {
            &self.runtime.parakeet
        } else {
            &self.runtime.whisper_turbo
        };

        let on_progress = |p: ChunkTranscodeProgress| {
            if !update_hud {
                return;
            }
            let pct = p
                .total_samples
                .filter(|&t| t > 0)
                .map(|t| ((p.processed_samples * 100) / t).min(99));
            let msg = match pct {
                Some(pct) => format!("Transcribing part {} ({pct}%)", p.chunk_index),
                None => format!("Transcribing part {}", p.chunk_index),
            };
            self.set_hud(HudState::Notice {
                message: msg,
                is_error: false,
            });
        };

        if let Some(ref pcm_path) = stop_out.pcm_path
            && let Ok(file) = File::open(pcm_path)
        {
            return transcribe_pcm16_reader_chunked(
                provider,
                file,
                Some(stop_out.total_samples),
                req.language_hint.clone(),
                req.hotwords.clone(),
                silero.as_deref(),
                on_progress,
            )
            .await;
        }

        transcribe_16khz_chunked(
            provider,
            &stop_out.tail_samples,
            req.language_hint.clone(),
            req.hotwords.clone(),
            silero.as_deref(),
            on_progress,
        )
        .await
    }

    async fn resolve_llm_cleanup_target(
        &self,
        settings: &AppSettings,
        rule: Option<&AppRule>,
        window: &ActiveWindow,
    ) -> LlmCleanupTarget {
        if rule.is_some_and(|r| r.cleanup_level == "none") {
            return LlmCleanupTarget::Skip { note: None };
        }

        let llm_cfg: &LlmConfig = &settings.llm;
        let preset = resolve_llm_target(llm_cfg, rule.and_then(|r| r.llm_preset_override));
        let remote_model = rule
            .and_then(|r| r.llm_model_override.clone())
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| llm_cfg.remote_model(preset).to_owned());

        let (provider, timeout, is_local): (Arc<dyn LlmProvider>, Duration, bool) = match preset {
            LlmPreset::Off => return LlmCleanupTarget::Skip { note: None },
            LlmPreset::Local => {
                if !self.runtime.local_llm.is_available(llm_cfg.local_tier) {
                    return LlmCleanupTarget::Skip {
                        note: Some("Local AI model is not downloaded".into()),
                    };
                }
                let engine = Arc::clone(&self.runtime.local_llm);
                let tier = llm_cfg.local_tier;
                let load =
                    tauri::async_runtime::spawn(async move { engine.ensure_loaded(tier).await });
                match tokio::time::timeout(LOCAL_MODEL_LOAD_TIMEOUT, load).await {
                    Ok(Ok(Ok(()))) => {}
                    Ok(Ok(Err(err))) => {
                        tracing::warn!("local AI could not start: {err}");
                        return LlmCleanupTarget::Skip {
                            note: Some("Local AI could not start".into()),
                        };
                    }
                    Ok(Err(err)) => {
                        tracing::warn!("local AI load task failed: {err}");
                        return LlmCleanupTarget::Skip {
                            note: Some("Local AI could not start".into()),
                        };
                    }
                    Err(_) => {
                        tracing::warn!(
                            "local AI still loading after {LOCAL_MODEL_LOAD_TIMEOUT:?}; using raw text"
                        );
                        return LlmCleanupTarget::Skip {
                            note: Some("Local AI was still loading".into()),
                        };
                    }
                }
                (
                    Arc::new(LocalLlmProvider::new(
                        Arc::clone(&self.runtime.local_llm),
                        llm_cfg.local_tier,
                    )),
                    LOCAL_POLISH_TIMEOUT,
                    true,
                )
            }
            LlmPreset::OpenRouter => {
                let Some(key) = keyring_account_name(LlmPreset::OpenRouter).and_then(read_api_key)
                else {
                    return LlmCleanupTarget::Skip {
                        note: Some("OpenRouter key is missing".into()),
                    };
                };
                (
                    Arc::new(OpenAiCompatProvider::openrouter(key, remote_model)),
                    REMOTE_POLISH_TIMEOUT,
                    false,
                )
            }
            LlmPreset::Ollama => (
                Arc::new(OpenAiCompatProvider::ollama(
                    llm_cfg.ollama_base_url.as_deref(),
                    remote_model,
                )),
                REMOTE_POLISH_TIMEOUT,
                false,
            ),
        };

        let style = match rule {
            Some(r) => PolishStyle::from_tone(&r.tone),
            None => settings.styles.style_for(classify_window(window)),
        };
        let custom_prompt = rule.map_or("", |r| r.custom_prompt.as_str()).to_owned();
        let app_label = match window.browser_domain.as_deref() {
            Some(domain) => format!("{} ({domain})", window.app_name),
            None => window.app_name.clone(),
        };

        LlmCleanupTarget::Active {
            provider,
            style,
            app_label,
            custom_prompt,
            timeout,
            is_local,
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

pub enum LlmCleanupTarget {
    Skip {
        note: Option<String>,
    },
    Active {
        provider: Arc<dyn LlmProvider>,
        style: PolishStyle,
        app_label: String,
        custom_prompt: String,
        timeout: Duration,
        is_local: bool,
    },
}

/// Persists raw transcript into SQLite FIRST before attempting AI polish or paste,
/// catching LLM errors, timeouts, AND panics cleanly without ever dropping the transcript.
pub async fn persist_raw_then_polish(
    db: &ContextDatabase,
    raw_insert: &HistoryInsert,
    cleanup_target: Option<LlmCleanupTarget>,
    snippet_expansion: Option<String>,
    stage2_text: &str,
) -> (Option<HistoryItem>, String) {
    let mut saved = match db.insert_history(raw_insert) {
        Ok(item) => Some(item),
        Err(err) => {
            tracing::warn!("failed to persist initial raw history: {err}");
            None
        }
    };

    if let Some(expanded) = snippet_expansion {
        if let Some(ref item) = saved
            && let Ok(updated) = db.update_history_polish(item.id, &expanded, None, 0, None)
        {
            saved = Some(updated);
        }
        return (saved, expanded);
    }

    let outcome = match cleanup_target {
        Some(LlmCleanupTarget::Active {
            provider,
            style,
            app_label,
            custom_prompt,
            timeout,
            is_local,
        }) => {
            let text_owned = stage2_text.to_owned();
            match tokio::spawn(async move {
                polish_text_safely(
                    provider.as_ref(),
                    style,
                    &app_label,
                    &custom_prompt,
                    &text_owned,
                    timeout,
                    is_local,
                )
                .await
            })
            .await
            {
                Ok(out) => out,
                Err(join_err) => {
                    tracing::warn!("AI Polish task panicked or failed ({join_err}); kept raw text");
                    SafePolishOutcome {
                        text: stage2_text.to_owned(),
                        provider_id: None,
                        latency_ms: 0,
                        polish_note: Some(
                            "AI Polish crashed unexpectedly; kept raw transcript".into(),
                        ),
                    }
                }
            }
        }
        Some(LlmCleanupTarget::Skip { note }) => SafePolishOutcome {
            text: stage2_text.to_owned(),
            provider_id: None,
            latency_ms: 0,
            polish_note: note,
        },
        None => SafePolishOutcome {
            text: stage2_text.to_owned(),
            provider_id: None,
            latency_ms: 0,
            polish_note: None,
        },
    };

    if let Some(ref item) = saved
        && (outcome.text != item.final_text
            || outcome.provider_id.is_some()
            || outcome.polish_note.is_some())
        && let Ok(updated) = db.update_history_polish(
            item.id,
            &outcome.text,
            outcome.provider_id.as_deref(),
            outcome.latency_ms,
            outcome.polish_note.as_deref(),
        )
    {
        saved = Some(updated);
    }

    (saved, outcome.text)
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;

    use core_voice::{LlmRequest, LlmResponse};

    use super::*;

    struct FailingMockLlm;
    impl LlmProvider for FailingMockLlm {
        fn preset(&self) -> LlmPreset {
            LlmPreset::Local
        }

        fn complete<'life0, 'life1, 'async_trait>(
            &'life0 self,
            _request: &'life1 LlmRequest,
        ) -> Pin<Box<dyn Future<Output = Result<LlmResponse, VoiceError>> + Send + 'async_trait>>
        where
            'life0: 'async_trait,
            'life1: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move { Err(VoiceError::Provider("simulated outage".into())) })
        }
    }

    struct PanickingMockLlm;
    impl LlmProvider for PanickingMockLlm {
        fn preset(&self) -> LlmPreset {
            LlmPreset::Local
        }

        #[allow(clippy::panic)]
        fn complete<'life0, 'life1, 'async_trait>(
            &'life0 self,
            _request: &'life1 LlmRequest,
        ) -> Pin<Box<dyn Future<Output = Result<LlmResponse, VoiceError>> + Send + 'async_trait>>
        where
            'life0: 'async_trait,
            'life1: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                panic!("simulated runtime panic inside mock LLM");
            })
        }
    }

    fn sample_insert(raw: &str) -> HistoryInsert {
        HistoryInsert {
            mode: "hands_free".into(),
            app_name: "Notes".into(),
            bundle_or_exe: "notes.exe".into(),
            browser_domain: None,
            applied_rule_id: None,
            raw_text: raw.into(),
            final_text: raw.into(),
            language: Some("en".into()),
            stt_provider: "parakeet-tdt-v3".into(),
            llm_provider: None,
            polish_note: None,
            audio_ms: 10_000,
            stt_ms: 400,
            llm_ms: 0,
            paste_ms: 0,
        }
    }

    #[tokio::test]
    async fn raw_history_is_persisted_even_when_mock_llm_fails_or_panics() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = ContextDatabase::open(&dir.path().join("ctx.sqlite")).expect("open db");

        let raw1 = "important note one from ten minute dictation";
        let (saved_fail, final_fail) = persist_raw_then_polish(
            &db,
            &sample_insert(raw1),
            Some(LlmCleanupTarget::Active {
                provider: Arc::new(FailingMockLlm),
                style: PolishStyle::Natural,
                app_label: "Notes".into(),
                custom_prompt: String::new(),
                timeout: Duration::from_secs(1),
                is_local: true,
            }),
            None,
            raw1,
        )
        .await;
        assert_eq!(final_fail, raw1);
        let item1 = saved_fail.expect("failing LLM must still persist history");
        assert_eq!(item1.raw_text, raw1);
        assert_eq!(item1.final_text, raw1);
        assert!(item1.polish_note.is_some());

        let raw2 = "important note two surviving panic";
        let (saved_panic, final_panic) = persist_raw_then_polish(
            &db,
            &sample_insert(raw2),
            Some(LlmCleanupTarget::Active {
                provider: Arc::new(PanickingMockLlm),
                style: PolishStyle::Natural,
                app_label: "Notes".into(),
                custom_prompt: String::new(),
                timeout: Duration::from_secs(1),
                is_local: true,
            }),
            None,
            raw2,
        )
        .await;
        assert_eq!(final_panic, raw2);
        let item2 = saved_panic.expect("panicking LLM must still persist history");
        assert_eq!(item2.raw_text, raw2);
        assert_eq!(item2.final_text, raw2);
        assert!(item2.polish_note.is_some());

        let rows = db.search_history("", 10).expect("search history");
        assert_eq!(rows.len(), 2);
    }
}
