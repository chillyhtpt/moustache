//! End-to-end Phase 1 + Phase 2 dictation orchestrator:
//! Universal Key (`CapsLockStateMachine`) -> On-Demand `cpal` Capture ->
//! `WaveformMeter` -> Native HUD -> Lossless Windowing -> `SttProvider` ->
//! `Dictionary/Phonetic` -> AI Polish (Built-In Local AI / OpenRouter / Ollama,
//! Style category or custom `AppRule`, strict 4 s local timeout) ->
//! `PasteEngine` (+ delayed restore & elevated hint) -> 15s scoped auto-learn -> FTS5 History.

use std::fs::File;
use std::path::Path;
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
    CHUNK_THRESHOLD_SAMPLES, ChunkTranscodeProgress, ChunkedTranscribeOptions, CloudStt,
    DICTATION_SAMPLE_RATE, LOCAL_MODEL_LOAD_TIMEOUT, LOCAL_POLISH_TIMEOUT, LlmConfig, LlmPreset,
    LlmProvider, LocalLlmProvider, OpenAiCompatProvider, PolishStyle, REMOTE_POLISH_TIMEOUT,
    RuntimeDiagnostic, SafePolishOutcome, SttProvider, SttRequest, TranscriptResult, VoiceError,
    keyring_account_name, log_dictation_audio_stats, normalize_dictation_gain, polish_text_safely,
    read_api_key, resolve_llm_target, supports_parakeet_language,
    transcribe_16khz_chunked_with_options, transcribe_pcm16_reader_chunked_with_options,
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
    last_transcript: Mutex<Option<String>>,
    cmd_tx: Mutex<Option<tokio::sync::mpsc::UnboundedSender<CapsLockCommand>>>,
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
            last_transcript: Mutex::new(None),
            cmd_tx: Mutex::new(None),
            phonetic: PhoneticMatcher::new(),
        });

        // Wire Native HUD Stop/Cancel/Copy button clicks back into the orchestrator.
        let weak_hud = Arc::downgrade(&orch);
        orch.runtime.platform.on_click(Arc::new(move |action| {
            if let Some(this) = weak_hud.upgrade() {
                match action {
                    HudClickAction::Start => this.dispatch_input(CapsLockInput::HudStartClicked),
                    HudClickAction::Stop => this.dispatch_input(CapsLockInput::HudStopClicked),
                    HudClickAction::Cancel => this.dispatch_input(CapsLockInput::HudCancelClicked),
                    HudClickAction::CopyLast => this.copy_last_transcript(),
                }
            }
        }));

        orch
    }

    pub fn bind_app(self: &Arc<Self>, app: AppHandle) {
        *self.app.lock().unwrap_or_else(|e| e.into_inner()) = Some(app);
        self.ensure_command_actor();
        self.start_hooks_if_permitted();
    }

    fn ensure_command_actor(
        self: &Arc<Self>,
    ) -> Option<tokio::sync::mpsc::UnboundedSender<CapsLockCommand>> {
        let mut guard = self.cmd_tx.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref tx) = *guard
            && !tx.is_closed()
        {
            return Some(tx.clone());
        }
        let handle = tokio::runtime::Handle::try_current().ok()?;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<CapsLockCommand>();
        let this = Arc::clone(self);
        handle.spawn(async move {
            while let Some(cmd) = rx.recv().await {
                this.execute_command_async(cmd).await;
            }
        });
        *guard = Some(tx.clone());
        Some(tx)
    }

    fn copy_last_transcript(&self) {
        let text = self
            .last_transcript
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(t) = text
            && let Err(err) = self.runtime.platform.copy_only(&t)
        {
            tracing::warn!("copy_last_transcript failed: {err}");
        }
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
                    HookEvent::CapsLockDown(at) => {
                        this.dispatch_input_at(CapsLockInput::KeyDown, at)
                    }
                    HookEvent::CapsLockUp(at) => this.dispatch_input_at(CapsLockInput::KeyUp, at),
                    HookEvent::EscapePressed => {
                        this.dispatch_input(CapsLockInput::HudCancelClicked)
                    }
                    HookEvent::SessionResumed => this.dispatch_input(CapsLockInput::SessionResumed),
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
        self.dispatch_input_at(input, Instant::now());
    }

    pub fn dispatch_input_at(self: &Arc<Self>, input: CapsLockInput, at: Instant) {
        let commands = {
            let mut sm = self.machine.lock().unwrap_or_else(|e| e.into_inner());
            sm.handle(input, at)
        };
        if commands.is_empty() {
            return;
        }
        if let Some(tx) = self.ensure_command_actor() {
            for cmd in commands {
                if let Err(err) = tx.send(cmd) {
                    self.execute_command(err.0);
                }
            }
        } else {
            for cmd in commands {
                self.execute_command(cmd);
            }
        }
    }

    async fn execute_command_async(self: &Arc<Self>, cmd: CapsLockCommand) {
        match cmd {
            CapsLockCommand::StartCapture(kind) => {
                let runtime = Arc::clone(&self.runtime);
                let (window, target) = tokio::task::spawn_blocking(move || {
                    (
                        runtime.platform.frontmost(),
                        runtime.platform.frontmost_target(),
                    )
                })
                .await
                .unwrap_or_default();
                let (device_id, spill) = self.prepare_start_capture(kind, window, target);
                let meter = Arc::clone(&self.runtime.meter);
                let audio_runtime = Arc::clone(&self.runtime);
                let capture_res = tokio::task::spawn_blocking(move || {
                    audio_runtime.audio.start_capture_with_spill(
                        device_id.as_deref(),
                        meter,
                        Some(spill),
                    )
                })
                .await
                .map_err(|e| core_audio::AudioError::StreamOpen(e.to_string()))
                .and_then(|r| r);
                self.finish_start_capture(capture_res);
            }
            other => self.execute_command(other),
        }
    }

    fn prepare_start_capture(
        &self,
        kind: RecordingKind,
        window: Option<ActiveWindow>,
        target: Option<PasteTarget>,
    ) -> (Option<String>, SpillConfig) {
        *self.last_kind.lock().unwrap_or_else(|e| e.into_inner()) = kind;
        *self
            .captured_window
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = window.clone();
        *self
            .captured_target
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = target;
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
        let window_snapshot = window.unwrap_or_default();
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
        if llm_cfg.preset == LlmPreset::Local {
            let engine = Arc::clone(&self.runtime.local_llm);
            let fut = async move {
                engine.prewarm(llm_cfg.local_tier).await;
            };
            if let Ok(h) = tokio::runtime::Handle::try_current() {
                h.spawn(fut);
            } else {
                tauri::async_runtime::spawn(fut);
            }
        }
        let meter: Arc<WaveformMeter> = Arc::clone(&self.runtime.meter);
        self.runtime.platform.attach_meter(meter);
        self.set_hud(HudState::Recording {
            hands_free: kind == RecordingKind::HandsFree,
        });
        (device_id, spill)
    }

    fn finish_start_capture(&self, res: Result<Box<dyn CaptureHandle>, core_audio::AudioError>) {
        match res {
            Ok(handle) => {
                *self
                    .active_capture
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(handle);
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

    fn execute_command(self: &Arc<Self>, cmd: CapsLockCommand) {
        match cmd {
            CapsLockCommand::StartCapture(kind) => {
                let window = self.runtime.platform.frontmost();
                let target = self.runtime.platform.frontmost_target();
                let (device_id, spill) = self.prepare_start_capture(kind, window, target);
                let meter = Arc::clone(&self.runtime.meter);
                let res = self.runtime.audio.start_capture_with_spill(
                    device_id.as_deref(),
                    meter,
                    Some(spill),
                );
                self.finish_start_capture(res);
            }

            CapsLockCommand::EnterHandsFreeLock => {
                *self.last_kind.lock().unwrap_or_else(|e| e.into_inner()) =
                    RecordingKind::HandsFree;
                self.set_hud(HudState::Recording { hands_free: true });
            }

            CapsLockCommand::ArmDoubleTapTimer { token, after } => {
                let this = Arc::clone(self);
                let fut = async move {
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
                };
                if let Ok(h) = tokio::runtime::Handle::try_current() {
                    h.spawn(fut);
                } else {
                    tauri::async_runtime::spawn(fut);
                }
            }

            CapsLockCommand::CancelCapture {
                pass_through_caps_lock,
            } => {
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

        // Drain the trailing ~220 ms of OS/hardware buffered mic audio before closing capture
        // so the speaker's final words right at key-release or stop-tap are never clipped.
        if handle.is_some() {
            tokio::time::sleep(Duration::from_millis(220)).await;
        }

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

        let stt_result = if stop_out.total_samples <= CHUNK_THRESHOLD_SAMPLES as u64 {
            // Short/medium recording (<= 28 s): send entire buffer directly in a single
            // decode call with safe gain lift and zero VAD speech deletion.
            let loaded = tokio::task::spawn_blocking(move || stop_out.load_all_f32())
                .await
                .map_err(|e| VoiceError::Io(std::io::Error::other(e.to_string())))
                .and_then(|res| {
                    res.map_err(|e| VoiceError::Io(std::io::Error::other(e.to_string())))
                });
            match loaded {
                Ok(mut samples) => {
                    if samples.len() < 1_600 {
                        if let Some(ref p) = pcm_path {
                            let _ = discard_recovery_file(p);
                        }
                        self.finish_cleanup(HudState::Idle);
                        return;
                    }
                    let stats = normalize_dictation_gain(&mut samples);
                    let duration_ms =
                        ((samples.len() as u64) * 1000) / DICTATION_SAMPLE_RATE as u64;
                    log_dictation_audio_stats(duration_ms, stats, 1);
                    self.run_stt(&settings, &samples, &stt_req).await
                }
                Err(err) => Err(err),
            }
        } else {
            // Long recording (> 28 s): stream lossless pause-aligned <= 28 s windows from disk.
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

        *self
            .last_transcript
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(final_text.clone());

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
            Ok(PasteOutcome::CopiedElevatedTarget) | Ok(PasteOutcome::CopiedNoTarget) => {
                self.set_hud(HudState::Finished {
                    label: "Finished".into(),
                });
            }
            Ok(_) => {
                if active_rule.as_ref().is_some_and(|r| r.auto_enter) {
                    let _ = self.runtime.platform.send_enter();
                }
                self.set_hud(HudState::Finished {
                    label: "Pasted".into(),
                });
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
        let is_whisper = settings.cloud_stt.is_none()
            && !supports_parakeet_language(req.language_hint.as_deref());
        let options = ChunkedTranscribeOptions { is_whisper };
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
            return transcribe_pcm16_reader_chunked_with_options(
                provider,
                file,
                Some(stop_out.total_samples),
                req.language_hint.clone(),
                req.hotwords.clone(),
                silero.as_deref(),
                options,
                on_progress,
            )
            .await;
        }

        transcribe_16khz_chunked_with_options(
            provider,
            &stop_out.tail_samples,
            req.language_hint.clone(),
            req.hotwords.clone(),
            silero.as_deref(),
            options,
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

    #[tokio::test]
    async fn dictation_orchestrator_has_zero_ort_build_env_warnings() {
        use std::sync::Mutex as StdMutex;
        use tracing::field::{Field, Visit};
        use tracing::{Event, Subscriber};

        struct WarnCollector {
            warnings: Arc<StdMutex<Vec<String>>>,
        }

        struct MsgVisitor(String);
        impl Visit for MsgVisitor {
            fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0.push_str(&format!("{value:?}"));
                }
            }
            fn record_str(&mut self, field: &Field, value: &str) {
                if field.name() == "message" {
                    self.0.push_str(value);
                }
            }
        }

        impl Subscriber for WarnCollector {
            fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
                *metadata.level() <= tracing::Level::WARN
            }
            fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
                tracing::span::Id::from_u64(1)
            }
            fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}
            fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {
            }
            fn event(&self, event: &Event<'_>) {
                let mut v = MsgVisitor(String::new());
                event.record(&mut v);
                if let Ok(mut guard) = self.warnings.lock() {
                    guard.push(v.0);
                }
            }
            fn enter(&self, _span: &tracing::span::Id) {}
            fn exit(&self, _span: &tracing::span::Id) {}
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let layout = crate::StorageLayout::new(dir.path().to_path_buf());
        let runtime = Arc::new(crate::AppRuntime::open(&layout).expect("open runtime"));
        let orch = Orchestrator::new(runtime);

        let warnings = Arc::new(StdMutex::new(Vec::new()));
        let subscriber = WarnCollector {
            warnings: Arc::clone(&warnings),
        };
        let _guard = tracing::subscriber::set_default(subscriber);

        // Trigger HandsFree lock and cancel through the orchestrator state machine.
        orch.execute_command(CapsLockCommand::EnterHandsFreeLock);
        orch.execute_command(CapsLockCommand::CancelCapture {
            pass_through_caps_lock: false,
        });
        tokio::task::yield_now().await;

        let captured = warnings.lock().expect("lock").clone();
        assert!(
            !captured
                .iter()
                .any(|w| w.contains("ort build env") || w.contains("Smart-Turn")),
            "unexpected ort/Smart-Turn warnings: {captured:?}"
        );
    }
}
