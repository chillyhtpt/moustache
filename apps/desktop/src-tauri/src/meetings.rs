//! Phase 3 bot-less meetings: capture -> live transcript with speakers ->
//! post-call diarization refinement (Pyannote + CAM++ native sherpa-onnx clustering) -> hybrid notes.
//!
//! Audio flow while a meeting runs:
//! `core_audio::start_meeting_capture` (mic + process loopback + AEC3, 10 ms frames)
//! -> bounded channel -> worker thread (raw PCM files, VAD segmenters per stream)
//! -> async job queue (Parakeet STT, CAM++ voiceprint, speaker match, SQLite, UI event).
//!
//! Nothing records while no meeting is active. Temporary audio lives in
//! `<data>/meetings/<id>/` and is deleted after refinement.

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use core_audio::{
    MeetingActivity, MeetingCaptureConfig, MeetingCaptureHandle, MeetingCaptureMode, MeetingFrame,
    start_meeting_capture,
};
use core_context::{
    MeetingDetail, MeetingMode, MeetingSegment, MeetingSpeaker, MeetingStatus, clean_fillers,
    format_transcript, rank_hotwords,
};
use core_platform::{
    CallAppProbe, CallEndConfig, CallEndEvent, CallEndMachine, CallEndSignal, DetectedCall,
    HudState, NativeHud, Observation, probe_active_call, probe_call_app,
};
use core_voice::{
    DiarizationTurn, DiarizeOptions, LlmPreset, LlmProvider, LocalLlmProvider, MeetingModels,
    ModelId, OpenAiCompatProvider, SileroVadSession, SpeakerMatcher, SttRequest, VadDetector,
    cosine_similarity, keyring_account_name, postprocess_diarization_turns, read_api_key,
    should_auto_summarize, supports_parakeet_language,
};
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::AppRuntime;
use crate::ipc::HudStateChangedEvent;
use crate::teams_mute::{MicMute, TeamsMuteSync, run_teams_sync};
use core_meetings::import::{is_non_silent_track, vad_fallback_turns};
use core_meetings::notes::generate_notes_with_metadata;
use core_meetings::segmenter::{FRAME, Segmenter, SpeechSegment, energy_is_speech};

/// Same speaker within one meeting when the voiceprints are this similar.
const SESSION_MATCH: f32 = 0.6;
/// A live segment starts a new speaker only when its voiceprint is below this
/// similarity to every speaker of the meeting. Between this and
/// [`SESSION_MATCH`] the segment goes to the most similar speaker.
const NEW_SPEAKER_MAX_SIM: f32 = 0.45;
/// A live segment needs this much audio (2 s) to start a new speaker. Shorter
/// voiceprints vary too much and split one person into many speakers.
const MIN_NEW_SPEAKER_SAMPLES: usize = 32_000;
/// Silence added before and after each segment for the recognizer (250 ms),
/// so the first and last word are decoded completely.
const STT_EDGE_PADDING: usize = 4_000;
/// A segment that overlaps no diarization turn joins the nearest turn within this gap.
const NEAREST_TURN_MAX_GAP_MS: i64 = 3_000;
/// Post-call refinement is skipped for very long recordings (RAM bound).
const MAX_REFINE_SECONDS: usize = 3 * 3600;
/// Frames buffered between the audio thread and the worker (30 s).
const FRAME_QUEUE: usize = 3_000;
/// Minimum post-call refinement + notes safety timeout so meetings never stay stuck in `refining`.
const FINISH_MEETING_TIMEOUT: Duration = Duration::from_secs(300);
/// Upper bound of the post-call safety timeout.
const FINISH_MEETING_TIMEOUT_MAX: Duration = Duration::from_secs(2 * 3600);

/// Post-call safety timeout for a recording of `recorded_s` seconds. Diarization
/// of a long meeting takes minutes, so a fixed 5 minutes left long meetings
/// without refined speakers.
fn finish_timeout(recorded_s: u64) -> Duration {
    Duration::from_secs(120 + recorded_s / 2)
        .clamp(FINISH_MEETING_TIMEOUT, FINISH_MEETING_TIMEOUT_MAX)
}

/// Adds [`STT_EDGE_PADDING`] of silence on both sides of a segment.
fn pad_for_stt(samples: &[f32]) -> Vec<f32> {
    let mut out = Vec::with_capacity(samples.len() + 2 * STT_EDGE_PADDING);
    out.resize(STT_EDGE_PADDING, 0.0);
    out.extend_from_slice(samples);
    out.resize(out.len() + STT_EDGE_PADDING, 0.0);
    out
}
/// Clean exit flush timeout when quitting Moustache during an active meeting.
const EXIT_FLUSH_TIMEOUT: Duration = Duration::from_secs(5);
const DETECT_INTERVAL: Duration = Duration::from_secs(4);
/// Detector tick while a call-end stop is armed (the 15 s grace needs a finer clock).
const ARMED_TICK: Duration = Duration::from_secs(1);
/// A manual meeting adopts a detected call app only this soon after its start.
const ADOPT_APP_WINDOW: Duration = Duration::from_secs(120);
/// Settings key of the one-time "turn on the Teams API" hint.
const TEAMS_API_HINT_KEY: &str = "teams_api_hint_shown";
pub const CALL_PROMPT_LABEL: &str = "call-prompt";
/// Small window with "Meeting ended. Stopping in 15 s." and Keep recording.
pub const CALL_END_LABEL: &str = "call-end";
/// Toggles the meeting mic mute while a meeting records.
pub const MIC_MUTE_SHORTCUT: &str = "CommandOrControl+Alt+M";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ActiveMeetingInfo {
    #[specta(type = f64)]
    pub id: i64,
    pub mode: MeetingMode,
    #[specta(type = f64)]
    pub started_at: i64,
    pub source_app: Option<String>,
    pub title: String,
    /// Your microphone is not transcribed (Moustache mute or Teams mute).
    pub mic_muted: bool,
    /// The mute comes from the Teams mute button.
    pub muted_by_teams: bool,
    pub teams_sync: TeamsMuteSync,
    /// Show the one-time hint to turn on the Teams third-party app API.
    pub teams_api_hint: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct MeetingSegmentEvent {
    #[specta(type = f64)]
    pub meeting_id: i64,
    pub segment: MeetingSegment,
    pub speaker: MeetingSpeaker,
}

/// The active meeting changed (`None` = no meeting is recording).
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct MeetingStateEvent(pub Option<ActiveMeetingInfo>);

/// A stored meeting changed (status, speakers, notes).
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct MeetingUpdatedEvent(#[specta(type = f64)] pub i64);

#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct CallDetectedEvent(pub DetectedCall);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stream {
    Mic,
    Remote,
}

enum Job {
    Segment(Stream, SpeechSegment),
    End(tokio::sync::oneshot::Sender<()>),
}

/// Aborts the Teams mute sync task when the meeting ends.
struct SyncTask(tauri::async_runtime::JoinHandle<()>);

impl Drop for SyncTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct ActiveMeeting {
    _teams_sync: Option<SyncTask>,
    info: ActiveMeetingInfo,
    capture: MeetingCaptureHandle,
    worker: std::thread::JoinHandle<()>,
    jobs: tokio::sync::mpsc::UnboundedSender<Job>,
    /// `None` when auto-stop is off or the meeting is in person.
    call_end: Option<CallEndTracker>,
}

/// Auto-stop state of the running meeting (decision logic: [`CallEndMachine`]).
struct CallEndTracker {
    machine: CallEndMachine,
    started: Instant,
    /// Call app whose sessions and windows are probed (`None`: audio signal only).
    tracked_app: Option<String>,
    last_activity: MeetingActivity,
    hint_checked: bool,
}

impl CallEndTracker {
    fn uses_teams_api(&self) -> bool {
        self.tracked_app
            .as_deref()
            .is_none_or(|a| a == "Microsoft Teams")
    }
}

#[derive(Default)]
struct DetectorState {
    prompted_for: Option<String>,
    misses: u32,
}

pub struct MeetingEngine {
    runtime: Arc<AppRuntime>,
    models: Arc<MeetingModels>,
    app: Mutex<Option<AppHandle>>,
    active: tokio::sync::Mutex<Option<ActiveMeeting>>,
    detector: Mutex<DetectorState>,
    mute: Arc<MicMute>,
}

fn temp_dir(runtime: &AppRuntime, id: i64) -> PathBuf {
    runtime.data_root.join("meetings").join(id.to_string())
}

fn write_pcm(out: &mut BufWriter<File>, samples: &[f32]) {
    let bytes: Vec<u8> = samples
        .iter()
        .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes())
        .collect();
    let _ = out.write_all(&bytes);
}

fn read_pcm(path: &Path) -> Vec<f32> {
    let mut bytes = Vec::new();
    if File::open(path)
        .and_then(|mut f| f.read_to_end(&mut bytes))
        .is_err()
    {
        return Vec::new();
    }
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0)
        .collect()
}

/// One stream: 10 ms frames in, VAD decisions per 512 samples, segments out.
struct StreamSplitter {
    stream: Stream,
    pending: Vec<f32>,
    vad: Option<SileroVadSession>,
    segmenter: Segmenter,
    pcm: Option<BufWriter<File>>,
}

impl StreamSplitter {
    fn new(stream: Stream, vad_model: Option<&Path>, pcm_path: &Path) -> Self {
        let vad_threshold = match stream {
            Stream::Mic => 0.4,
            // Slightly more sensitive for compressed VoIP / quiet remote audio.
            Stream::Remote => 0.3,
        };
        Self {
            stream,
            pending: Vec::with_capacity(FRAME * 2),
            vad: vad_model.and_then(|p| SileroVadSession::load(p, vad_threshold).ok()),
            segmenter: Segmenter::new(),
            pcm: File::create(pcm_path).ok().map(BufWriter::new),
        }
    }

    fn push(&mut self, samples: &[f32], jobs: &tokio::sync::mpsc::UnboundedSender<Job>) {
        if let Some(out) = self.pcm.as_mut() {
            write_pcm(out, samples);
        }
        self.pending.extend_from_slice(samples);
        while self.pending.len() >= FRAME {
            let frame: Vec<f32> = self.pending.drain(..FRAME).collect();
            let speech = match self.vad.as_mut() {
                Some(vad) => {
                    let s = vad
                        .process_512_samples(&frame)
                        .map(|d| d.is_speech)
                        .unwrap_or_else(|_| energy_is_speech(&frame));
                    // The segmenter keeps its own audio; discard sherpa's buffered copy cleanly.
                    vad.discard_pending_segments();
                    s
                }
                None => energy_is_speech(&frame),
            };
            if let Some(seg) = self.segmenter.push(&frame, speech) {
                let _ = jobs.send(Job::Segment(self.stream, seg));
            }
        }
    }

    fn finish(&mut self, jobs: &tokio::sync::mpsc::UnboundedSender<Job>) {
        if let Some(seg) = self.segmenter.flush() {
            let _ = jobs.send(Job::Segment(self.stream, seg));
        }
        if let Some(mut out) = self.pcm.take() {
            let _ = out.flush();
        }
    }
}

/// Speakers of the running meeting with their voiceprint centroids.
struct SessionSpeakers {
    you: Option<MeetingSpeaker>,
    others: Vec<(MeetingSpeaker, Vec<f32>, u32)>,
    fallback: Option<MeetingSpeaker>,
    last_remote: Option<usize>,
    next_number: u32,
}

impl SessionSpeakers {
    fn speaker_by_profile(&self, profile_id: i64) -> Option<usize> {
        self.others
            .iter()
            .position(|(s, _, _)| s.profile_id == Some(profile_id))
    }
}

fn normalize(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > f32::EPSILON {
        v.iter_mut().for_each(|x| *x /= n);
    }
}

impl MeetingEngine {
    pub fn new(runtime: Arc<AppRuntime>) -> Arc<Self> {
        let models = Arc::new(MeetingModels::new(Arc::clone(&runtime.models)));
        if let Ok(n) = runtime.db.recover_interrupted_meetings()
            && n > 0
        {
            tracing::info!("marked {n} interrupted meeting(s) as ready");
        }
        let _ = std::fs::remove_dir_all(runtime.data_root.join("meetings"));
        Arc::new(Self {
            runtime,
            models,
            app: Mutex::new(None),
            active: tokio::sync::Mutex::new(None),
            detector: Mutex::new(DetectorState::default()),
            mute: MicMute::new(),
        })
    }

    pub fn bind_app(self: &Arc<Self>, app: AppHandle) {
        *self.app.lock().unwrap_or_else(|e| e.into_inner()) = Some(app);
        let this = Arc::clone(self);
        tauri::async_runtime::spawn(async move { this.detector_loop().await });
    }

    fn app(&self) -> Option<AppHandle> {
        self.app.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Shared CAM++ / Pyannote models (also used by file imports).
    pub fn meeting_models(&self) -> Arc<MeetingModels> {
        Arc::clone(&self.models)
    }

    pub fn meeting_pack_installed(&self) -> bool {
        self.models.is_installed()
    }

    pub async fn active_info(&self) -> Option<ActiveMeetingInfo> {
        self.active
            .lock()
            .await
            .as_ref()
            .map(|a| self.with_mute(a.info.clone()))
    }

    fn with_mute(&self, mut info: ActiveMeetingInfo) -> ActiveMeetingInfo {
        info.mic_muted = self.mute.is_muted();
        info.muted_by_teams = self.mute.teams_muted();
        info.teams_sync = self.mute.sync();
        info
    }

    /// Mutes or unmutes your microphone in the running meeting (Moustache only;
    /// the meeting app is not changed). Returns the new state.
    pub async fn set_mic_muted(&self, muted: bool) -> Option<ActiveMeetingInfo> {
        let info = self.active_info().await?;
        if self.mute.set_manual(muted) {
            tracing::info!(muted, "meeting mic mute changed in Moustache");
            let info = self.with_mute(info);
            self.emit_state(Some(info.clone()));
            return Some(info);
        }
        Some(info)
    }

    /// Hotkey: flips the Moustache mic mute.
    pub async fn toggle_mic_muted(&self) {
        let muted = !self.mute.manual();
        let _ = self.set_mic_muted(muted).await;
    }

    /// Sends the current meeting state again (after a Teams mute change).
    async fn emit_current_state(&self) {
        let info = self.active_info().await;
        if info.is_some() {
            self.emit_state(info);
        }
    }

    fn register_mute_shortcut(self: &Arc<Self>) {
        use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
        let Some(app) = self.app() else { return };
        let this = Arc::clone(self);
        let res =
            app.global_shortcut()
                .on_shortcut(MIC_MUTE_SHORTCUT, move |_app, _shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        let this = Arc::clone(&this);
                        tauri::async_runtime::spawn(async move { this.toggle_mic_muted().await });
                    }
                });
        if let Err(err) = res {
            tracing::warn!("meeting mute hotkey not available: {err}");
        }
    }

    fn unregister_mute_shortcut(&self) {
        use tauri_plugin_global_shortcut::GlobalShortcutExt;
        if let Some(app) = self.app() {
            let _ = app.global_shortcut().unregister(MIC_MUTE_SHORTCUT);
        }
    }

    fn emit_state(&self, info: Option<ActiveMeetingInfo>) {
        if let Some(app) = self.app() {
            let _ = MeetingStateEvent(info).emit(&app);
        }
    }

    fn emit_updated(&self, id: i64) {
        if let Some(app) = self.app() {
            let _ = MeetingUpdatedEvent(id).emit(&app);
        }
    }

    pub async fn start(
        self: &Arc<Self>,
        mode: MeetingMode,
        source_app: Option<String>,
    ) -> Result<ActiveMeetingInfo, String> {
        let mut guard = self.active.lock().await;
        if let Some(active) = guard.as_ref() {
            return Ok(active.info.clone());
        }
        if self
            .runtime
            .models
            .installed_primary_file(ModelId::ParakeetTdtV3Int8)
            .is_none()
        {
            return Err("Install the Core Voice Pack first (Settings > Voice & AI Models).".into());
        }
        if mode == MeetingMode::InPerson && !self.models.is_installed() {
            return Err(
                "In-person meetings need the Meeting Notes Pack to tell voices apart. Download it in Settings > Voice & AI Models."
                    .into(),
            );
        }
        let settings = self
            .runtime
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let title = match (&source_app, mode) {
            (Some(app), _) => format!("{app} call"),
            (None, MeetingMode::OnlineCall) => "Online call".to_owned(),
            (None, MeetingMode::InPerson) => "In-person meeting".to_owned(),
        };
        let db = &self.runtime.db;
        let id = db
            .create_meeting(&title, mode, source_app.as_deref())
            .map_err(|e| e.to_string())?;
        let you = if mode == MeetingMode::OnlineCall {
            let sid = db
                .add_meeting_speaker(id, "You", true, None, None)
                .map_err(|e| e.to_string())?;
            Some(MeetingSpeaker {
                id: sid,
                label: "You".into(),
                profile_id: None,
                is_self: true,
                match_confidence: "high".into(),
            })
        } else {
            None
        };

        let dir = temp_dir(&self.runtime, id);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let vad_model = self
            .runtime
            .models
            .model_dir(ModelId::SileroVadV6)
            .join("silero_vad.onnx");
        let vad_model = vad_model.exists().then_some(vad_model);

        let teams_sync = settings.meeting_teams_mute_sync && mode == MeetingMode::OnlineCall;
        let auto_stop = settings.meeting_auto_stop && mode == MeetingMode::OnlineCall;
        self.mute.reset(teams_sync);
        let mute = Arc::clone(&self.mute);
        let (jobs_tx, jobs_rx) = tokio::sync::mpsc::unbounded_channel::<Job>();
        let (frames_tx, frames_rx) = std::sync::mpsc::sync_channel::<MeetingFrame>(FRAME_QUEUE);
        let worker = {
            let jobs = jobs_tx.clone();
            let dir = dir.clone();
            std::thread::Builder::new()
                .name("moustache-meeting-split".into())
                .spawn(move || {
                    split_worker(mode, frames_rx, &jobs, vad_model.as_deref(), &dir, &mute)
                })
                .map_err(|e| e.to_string())?
        };

        let dropped = Arc::new(AtomicU64::new(0));
        let on_frame = {
            let dropped = Arc::clone(&dropped);
            let tx: SyncSender<MeetingFrame> = frames_tx;
            Box::new(move |frame: MeetingFrame| {
                if let Err(TrySendError::Full(_)) = tx.try_send(frame) {
                    let n = dropped.fetch_add(1, Ordering::Relaxed);
                    if n.is_multiple_of(500) {
                        tracing::warn!("meeting worker is behind; dropped {} frames", n + 1);
                    }
                }
            })
        };
        let capture = start_meeting_capture(
            MeetingCaptureConfig {
                mode: match mode {
                    MeetingMode::OnlineCall => MeetingCaptureMode::OnlineCall,
                    MeetingMode::InPerson => MeetingCaptureMode::InPerson,
                },
                mic_device_id: settings.selected_input_device.clone(),
                echo_cancellation: settings.meeting_echo_cancellation,
            },
            Arc::clone(&self.runtime.meter),
            on_frame,
        );
        let capture = match capture {
            Ok(c) => c,
            Err(err) => {
                drop(jobs_tx);
                let _ = worker.join();
                let _ = db.delete_meeting(id);
                let _ = std::fs::remove_dir_all(&dir);
                return Err(format!("Could not start recording: {err}"));
            }
        };

        let info = ActiveMeetingInfo {
            id,
            mode,
            started_at: chrono::Utc::now().timestamp(),
            source_app: source_app.clone(),
            title,
            mic_muted: false,
            muted_by_teams: false,
            teams_sync: TeamsMuteSync::Off,
            teams_api_hint: false,
        };
        let info = self.with_mute(info);
        // The Teams API connection also feeds the call-end detector (isInMeeting).
        let use_teams_api = teams_sync
            || (auto_stop && source_app.as_deref().is_none_or(|a| a == "Microsoft Teams"));
        let teams_task = use_teams_api.then(|| {
            let this = Arc::clone(self);
            let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                let this = Arc::clone(&this);
                tauri::async_runtime::spawn(async move { this.emit_current_state().await });
            });
            SyncTask(tauri::async_runtime::spawn(run_teams_sync(
                Arc::clone(&self.mute),
                on_change,
            )))
        });
        let remote_counter = capture.remote_segments_counter();
        let this = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            this.job_loop(id, mode, you, jobs_rx, remote_counter).await;
        });
        let call_end = auto_stop.then(|| {
            let cfg = CallEndConfig::with_silence_secs(settings.meeting_silence_stop_secs);
            tracing::info!(
                meeting_id = id,
                app = source_app.as_deref().unwrap_or("none"),
                silence_stop_s = cfg.silence_stop.as_secs(),
                "call-end: auto-stop tracking started"
            );
            CallEndTracker {
                machine: CallEndMachine::new(cfg),
                started: Instant::now(),
                tracked_app: source_app.clone(),
                last_activity: capture.activity(),
                hint_checked: false,
            }
        });
        *guard = Some(ActiveMeeting {
            _teams_sync: teams_task,
            info: info.clone(),
            capture,
            worker,
            jobs: jobs_tx,
            call_end,
        });
        drop(guard);
        self.register_mute_shortcut();
        self.close_call_prompt();
        self.emit_state(Some(info.clone()));
        Ok(info)
    }

    pub async fn stop(self: &Arc<Self>) -> Result<Option<i64>, String> {
        let Some(active) = self.active.lock().await.take() else {
            return Ok(None);
        };
        self.close_call_end_prompt();
        let id = active.info.id;
        self.unregister_mute_shortcut();
        self.emit_state(None);
        let ActiveMeeting {
            capture,
            worker,
            jobs,
            ..
        } = active;
        // Stopping the capture drops the frame sender; the worker then flushes.
        let _ = tokio::task::spawn_blocking(move || {
            capture.stop();
            let _ = worker.join();
        })
        .await;
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let _ = jobs.send(Job::End(done_tx));
        drop(jobs);
        let _ = tokio::time::timeout(Duration::from_secs(600), done_rx).await;

        let _ = self
            .runtime
            .db
            .set_meeting_status(id, MeetingStatus::Refining);
        self.emit_updated(id);
        let this = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            this.finish_meeting(id).await;
        });
        Ok(Some(id))
    }

    /// Stops and flushes any active meeting synchronously on app exit.
    /// Returns `true` when there was no active meeting or it finalized cleanly.
    pub async fn stop_and_flush_on_exit(&self) -> bool {
        let Some(active) = self.active.lock().await.take() else {
            return true;
        };
        let id = active.info.id;
        self.unregister_mute_shortcut();
        self.emit_state(None);
        let ActiveMeeting {
            capture,
            worker,
            jobs,
            ..
        } = active;
        let stopped = tokio::task::spawn_blocking(move || {
            capture.stop();
            let _ = worker.join();
        });
        if tokio::time::timeout(EXIT_FLUSH_TIMEOUT, stopped)
            .await
            .is_err()
        {
            tracing::warn!("timed out stopping active meeting capture during exit");
            return false;
        }
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        let _ = jobs.send(Job::End(done_tx));
        drop(jobs);
        if tokio::time::timeout(EXIT_FLUSH_TIMEOUT, done_rx)
            .await
            .is_err()
        {
            tracing::warn!("timed out flushing active meeting segments during exit");
            return false;
        }
        let _ = std::fs::remove_dir_all(temp_dir(&self.runtime, id));
        if let Err(err) = self.runtime.db.set_meeting_status(id, MeetingStatus::Ready) {
            tracing::warn!("failed to mark active meeting ready on exit: {err}");
            return false;
        }
        self.emit_updated(id);
        true
    }

    async fn job_loop(
        self: Arc<Self>,
        id: i64,
        mode: MeetingMode,
        you: Option<MeetingSpeaker>,
        mut jobs: tokio::sync::mpsc::UnboundedReceiver<Job>,
        remote_segments: Arc<AtomicU64>,
    ) {
        let mut speakers = SessionSpeakers {
            you,
            others: Vec::new(),
            fallback: None,
            last_remote: None,
            next_number: 1,
        };
        let enrolled = self
            .runtime
            .db
            .speaker_voiceprint_samples()
            .unwrap_or_default();
        while let Some(job) = jobs.recv().await {
            match job {
                Job::Segment(stream, seg) => {
                    if stream == Stream::Remote {
                        remote_segments.fetch_add(1, Ordering::Relaxed);
                    }
                    self.handle_segment(id, mode, stream, seg, &mut speakers, &enrolled)
                        .await;
                }
                Job::End(done) => {
                    for (speaker, centroid, _) in &speakers.others {
                        let _ = self
                            .runtime
                            .db
                            .set_meeting_speaker_embedding(speaker.id, centroid);
                    }
                    let _ = done.send(());
                    break;
                }
            }
        }
    }

    async fn handle_segment(
        &self,
        id: i64,
        mode: MeetingMode,
        stream: Stream,
        seg: SpeechSegment,
        speakers: &mut SessionSpeakers,
        enrolled: &[(i64, String, bool, Vec<f32>)],
    ) {
        let settings = self
            .runtime
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let dict = self.runtime.db.list_dictionary().unwrap_or_default();
        let language = self
            .runtime
            .db
            .meeting_language(id)
            .ok()
            .flatten()
            .or_else(|| settings.meeting_language.clone())
            .or_else(|| settings.language_hint.clone());
        let req = SttRequest {
            language_hint: language,
            hotwords: rank_hotwords(&dict, &[]),
        };
        let audio = pad_for_stt(&seg.samples);
        let stt = if supports_parakeet_language(req.language_hint.as_deref()) {
            self.runtime.parakeet.transcribe_segment(&audio, &req).await
        } else {
            self.runtime
                .whisper_turbo
                .transcribe_16khz_with_diagnostics(&audio, &req)
                .await
                .map(|(r, _)| (r, None))
        };
        let (text, detail) = match stt {
            Ok((t, d)) => (clean_fillers(&t.text), d),
            Err(err) => {
                tracing::warn!("meeting STT failed: {err}");
                return;
            }
        };
        if text.trim().is_empty() {
            return;
        }
        // Word timings in meeting time: the decoded audio starts STT_EDGE_PADDING
        // samples before the segment.
        let words_json = detail.and_then(|d| {
            let pad_ms = (STT_EDGE_PADDING / 16) as i64;
            let words = core_meetings::quality::words_from_tokens(
                &d.tokens,
                &d.timestamps,
                d.log_probs.as_deref(),
                seg.start_ms - pad_ms,
                seg.end_ms,
            );
            (!words.is_empty())
                .then(|| serde_json::to_string(&words).ok())
                .flatten()
        });

        let speaker = if mode == MeetingMode::OnlineCall && stream == Stream::Mic {
            self.mic_speaker(id, &seg.samples, speakers, enrolled).await
        } else {
            self.resolve_remote_speaker(id, mode, &seg.samples, speakers, enrolled)
                .await
        };
        let Some(speaker) = speaker else { return };
        let channel = match (mode, stream) {
            (MeetingMode::OnlineCall, Stream::Mic) => "mic",
            (MeetingMode::OnlineCall, Stream::Remote) => "remote",
            (MeetingMode::InPerson, _) => "mic",
        };
        match self.runtime.db.insert_meeting_segment_detailed(
            id,
            Some(speaker.id),
            seg.start_ms,
            seg.end_ms,
            &text,
            Some(channel),
            words_json.as_deref(),
        ) {
            Ok(segment) => {
                if let Some(app) = self.app() {
                    let _ = MeetingSegmentEvent {
                        meeting_id: id,
                        segment,
                        speaker,
                    }
                    .emit(&app);
                }
            }
            Err(err) => tracing::warn!("could not store meeting segment: {err}"),
        }
    }

    fn new_speaker(
        &self,
        id: i64,
        label: String,
        is_self: bool,
        profile_id: Option<i64>,
        embedding: Option<&[f32]>,
        match_confidence: &str,
    ) -> Option<MeetingSpeaker> {
        let sid = self
            .runtime
            .db
            .add_meeting_speaker_with_confidence(
                id,
                &label,
                is_self,
                profile_id,
                embedding,
                match_confidence,
            )
            .ok()?;
        Some(MeetingSpeaker {
            id: sid,
            label,
            profile_id,
            is_self,
            match_confidence: match_confidence.to_owned(),
        })
    }

    /// Mic speech in an online call is "You", unless your enrolled voiceprint
    /// clearly does not match and another enrolled voice does (for example a
    /// colleague who talks into your laptop). Needs an enrolled self voice.
    async fn mic_speaker(
        &self,
        id: i64,
        samples: &[f32],
        speakers: &mut SessionSpeakers,
        enrolled: &[(i64, String, bool, Vec<f32>)],
    ) -> Option<MeetingSpeaker> {
        let you = speakers.you.clone();
        let has_self = enrolled.iter().any(|(_, _, is_self, _)| *is_self);
        let has_other = enrolled.iter().any(|(_, _, is_self, _)| !*is_self);
        if !has_self
            || !has_other
            || samples.len() < MIN_NEW_SPEAKER_SAMPLES
            || !self.models.is_installed()
        {
            return you;
        }
        let Ok(Some(emb)) = self.models.embed(samples.to_vec()).await else {
            return you;
        };
        let best = |want_self: bool| {
            enrolled
                .iter()
                .filter(|(_, _, s, _)| *s == want_self)
                .map(|(p, n, _, e)| (*p, n.clone(), cosine_similarity(e, &emb)))
                .max_by(|a, b| a.2.total_cmp(&b.2))
        };
        let self_sim = best(true).map(|b| b.2);
        let other = best(false);
        if core_meetings::quality::mic_is_you(self_sim, other.as_ref().map(|o| o.2)) {
            return you;
        }
        let (profile, name, sim) = other?;
        tracing::info!(meeting_id = id, self_sim = ?self_sim, other_sim = sim, "mic segment matches another enrolled voice, not You");
        if let Some(i) = speakers.speaker_by_profile(profile) {
            return Some(speakers.others[i].0.clone());
        }
        let speaker = self.new_speaker(id, name, false, Some(profile), Some(&emb), "high")?;
        speakers.others.push((speaker.clone(), emb, 1));
        Some(speaker)
    }

    async fn resolve_remote_speaker(
        &self,
        id: i64,
        mode: MeetingMode,
        samples: &[f32],
        speakers: &mut SessionSpeakers,
        enrolled: &[(i64, String, bool, Vec<f32>)],
    ) -> Option<MeetingSpeaker> {
        // Remote-channel speech is never "You": drop the self voice from matching.
        let filtered: Vec<(i64, String, bool, Vec<f32>)>;
        let enrolled = if mode == MeetingMode::OnlineCall {
            filtered = enrolled
                .iter()
                .filter(|(_, _, is_self, _)| !*is_self)
                .cloned()
                .collect();
            filtered.as_slice()
        } else {
            enrolled
        };
        let embedding = if self.models.is_installed() {
            self.models.embed(samples.to_vec()).await.ok().flatten()
        } else {
            None
        };
        let Some(emb) = embedding else {
            // Too short for a voiceprint, or no Meeting Notes Pack: keep the last speaker.
            if let Some(i) = speakers.last_remote {
                return Some(speakers.others[i].0.clone());
            }
            if speakers.fallback.is_none() {
                let label = if speakers.you.is_some() {
                    "Others"
                } else {
                    "Speaker 1"
                };
                speakers.fallback = self.new_speaker(id, label.into(), false, None, None, "high");
            }
            return speakers.fallback.clone();
        };

        // 1) A speaker already heard in this meeting.
        let best = speakers
            .others
            .iter()
            .enumerate()
            .map(|(i, (_, c, _))| (i, cosine_similarity(c, &emb)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, sim)) = best
            && sim >= SESSION_MATCH
        {
            let (_, centroid, n) = &mut speakers.others[i];
            let w = *n as f32;
            for (c, e) in centroid.iter_mut().zip(&emb) {
                *c = (*c * w + e) / (w + 1.0);
            }
            normalize(centroid);
            *n += 1;
            speakers.last_remote = Some(i);
            return Some(speakers.others[i].0.clone());
        }

        // 2) An enrolled voice from an earlier meeting or voice enrollment.
        let short = samples.len() < MIN_NEW_SPEAKER_SAMPLES;
        let prints: Vec<(i64, Vec<f32>)> = enrolled
            .iter()
            .map(|(p, _, _, e)| (*p, e.clone()))
            .collect();
        let matched = SpeakerMatcher::default().best_match(&prints, &emb);
        let (label, is_self, profile_id, confidence) = match matched {
            Some(m) => match speakers.speaker_by_profile(m.profile_id) {
                Some(i) => {
                    speakers.last_remote = Some(i);
                    return Some(speakers.others[i].0.clone());
                }
                None => {
                    let meta = enrolled.iter().find(|(p, _, _, _)| *p == m.profile_id);
                    let name = meta.map(|(_, n, _, _)| n.clone()).unwrap_or_default();
                    let self_flag = meta.is_some_and(|(_, _, is_self, _)| *is_self);
                    (name, self_flag, Some(m.profile_id), "high")
                }
            },
            None => {
                // 3) Not clearly a new voice (short segment or close to a known
                // speaker): keep the most similar speaker. The post-call pass
                // corrects these segments with the full recording.
                if let Some((i, sim)) = best
                    && (short || sim >= NEW_SPEAKER_MAX_SIM)
                {
                    speakers.last_remote = Some(i);
                    return Some(speakers.others[i].0.clone());
                }
                let n = speakers.next_number;
                speakers.next_number += 1;
                let conf = if prints.is_empty() { "high" } else { "low" };
                (format!("Speaker {n}"), false, None, conf)
            }
        };
        let speaker = self.new_speaker(id, label, is_self, profile_id, Some(&emb), confidence)?;
        speakers.others.push((speaker.clone(), emb, 1));
        speakers.last_remote = Some(speakers.others.len() - 1);
        Some(speaker)
    }

    async fn finish_meeting(self: Arc<Self>, id: i64) {
        let dir = temp_dir(&self.runtime, id);
        let work = async {
            if let Err(err) = self.recover_missing_remote_segments(id, &dir).await {
                tracing::warn!("remote recovery check skipped: {err}");
            }
            if self.models.is_installed()
                && let Err(err) = self.refine_speakers(id, &dir).await
            {
                tracing::warn!("speaker refinement skipped: {err}");
            }
            self.models.unload().await;
            // Speakers are final: show them now, then improve the text.
            self.emit_updated(id);
            self.improve_transcript(id, &dir).await;
            let _ = std::fs::remove_dir_all(&dir);
            self.emit_updated(id);

            let auto_summarize = {
                let llm = &self
                    .runtime
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .llm;
                should_auto_summarize(llm)
            };
            if auto_summarize {
                if let Err(err) = self.write_ai_notes(id).await {
                    tracing::warn!("AI meeting notes skipped: {err}");
                }
            } else {
                tracing::info!(
                    meeting_id = id,
                    "skipping automatic meeting summary on 0.8B Fast local tier"
                );
            }
        };
        let recorded_s = ["remote.pcm", "mic.pcm"]
            .iter()
            .filter_map(|f| std::fs::metadata(dir.join(f)).ok())
            .map(|m| m.len() / 32_000)
            .max()
            .unwrap_or(0);
        let timeout = finish_timeout(recorded_s);
        if tokio::time::timeout(timeout, work).await.is_err() {
            tracing::warn!(
                meeting_id = id,
                timeout_s = timeout.as_secs(),
                "finish_meeting hit safety timeout; forcing status to ready"
            );
            self.models.unload().await;
            let _ = std::fs::remove_dir_all(&dir);
        }
        let _ = self.runtime.db.set_meeting_status(id, MeetingStatus::Ready);
        self.emit_updated(id);
    }

    /// If an OnlineCall meeting had 0 live remote segments despite non-silent `remote.pcm`,
    /// recover remote turns via diarization (or VAD fallback labeled `Speaker 1`) + STT.
    async fn recover_missing_remote_segments(&self, id: i64, dir: &Path) -> Result<(), String> {
        let Some(detail) = self
            .runtime
            .db
            .meeting_detail(id)
            .map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        if detail.meeting.mode != MeetingMode::OnlineCall {
            return Ok(());
        }
        let self_ids: std::collections::BTreeSet<i64> = detail
            .speakers
            .iter()
            .filter(|s| s.is_self)
            .map(|s| s.id)
            .collect();
        let has_remote_segments = detail
            .segments
            .iter()
            .any(|seg| !seg.speaker_id.is_some_and(|sid| self_ids.contains(&sid)));
        if has_remote_segments {
            return Ok(());
        }
        let samples = read_pcm(&dir.join("remote.pcm"));
        if !is_non_silent_track(&samples) {
            return Ok(());
        }
        tracing::warn!(
            meeting_id = id,
            samples = samples.len(),
            "live remote track produced 0 segments on non-silent remote.pcm; running post-call recovery"
        );
        let vad_model = self
            .runtime
            .models
            .model_dir(ModelId::SileroVadV6)
            .join("silero_vad.onnx");
        let vad_model = vad_model.exists().then_some(vad_model);
        let mut turns = if self.models.is_installed() && samples.len() >= 16_000 * 3 {
            self.models
                .diarize_consolidated(samples.clone(), DiarizeOptions::default())
                .await
                .map(|t| postprocess_diarization_turns(&t))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        if turns.is_empty() {
            turns = vad_fallback_turns(&samples, vad_model.as_deref());
        }
        if turns.is_empty() {
            return Ok(());
        }
        let settings = self
            .runtime
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let dict = self.runtime.db.list_dictionary().unwrap_or_default();
        let req = SttRequest {
            language_hint: settings.language_hint.clone(),
            hotwords: rank_hotwords(&dict, &[]),
        };
        let mut cluster_speakers: std::collections::HashMap<i32, i64> =
            std::collections::HashMap::new();
        let mut next_num = 1u32;
        for turn in &turns {
            let a = ((turn.start_s.max(0.0) * 16_000.0) as usize).min(samples.len());
            let b = ((turn.end_s.max(0.0) * 16_000.0) as usize).min(samples.len());
            if b <= a {
                continue;
            }
            let chunk = &pad_for_stt(&samples[a..b]);
            let stt = if supports_parakeet_language(req.language_hint.as_deref()) {
                self.runtime
                    .parakeet
                    .transcribe_16khz_with_diagnostics(chunk, &req)
                    .await
            } else {
                self.runtime
                    .whisper_turbo
                    .transcribe_16khz_with_diagnostics(chunk, &req)
                    .await
            };
            let Ok((res, _)) = stt else { continue };
            let text = clean_fillers(&res.text);
            if text.trim().is_empty() {
                continue;
            }
            let sid = match cluster_speakers.get(&turn.speaker).copied() {
                Some(id) => id,
                None => {
                    let label = format!("Speaker {next_num}");
                    next_num += 1;
                    let created = self
                        .runtime
                        .db
                        .add_meeting_speaker(id, &label, false, None, None)
                        .map_err(|e| e.to_string())?;
                    cluster_speakers.insert(turn.speaker, created);
                    created
                }
            };
            let _ = self.runtime.db.insert_meeting_segment(
                id,
                Some(sid),
                (turn.start_s * 1000.0) as i64,
                (turn.end_s * 1000.0) as i64,
                &text,
            );
        }
        Ok(())
    }

    /// Post-call: diarize the whole remote (or shared-mic) recording with
    /// Pyannote + CAM++ (sherpa-onnx native clustering) and move segments to the refined speakers.
    async fn refine_speakers(&self, id: i64, dir: &Path) -> Result<(), String> {
        let Some(detail) = self
            .runtime
            .db
            .meeting_detail(id)
            .map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        let file = match detail.meeting.mode {
            MeetingMode::OnlineCall => dir.join("remote.pcm"),
            MeetingMode::InPerson => dir.join("mic.pcm"),
        };
        let samples = read_pcm(&file);
        if samples.len() < 16_000 * 5 {
            return Ok(());
        }
        if samples.len() > 16_000 * MAX_REFINE_SECONDS {
            return Err("recording is longer than 3 hours".into());
        }
        let raw_turns = self
            .models
            .diarize_consolidated(samples.clone(), DiarizeOptions::default())
            .await
            .map_err(|e| e.to_string())?;
        let turns = postprocess_diarization_turns(&raw_turns);
        let turns = self.absorb_small_clusters(id, &samples, turns).await;
        let plan = plan_reassignment(&detail, &turns);
        if plan.segment_cluster.is_empty() {
            return Ok(());
        }

        // Clusters with no live speaker get a new one; its voiceprint comes
        // from up to 30 s of that cluster's audio.
        let mut cluster_speaker: std::collections::HashMap<i32, i64> = plan
            .cluster_to_speaker
            .iter()
            .map(|(c, s)| (*c, *s))
            .collect();
        let online = detail.meeting.mode == MeetingMode::OnlineCall;
        let enrolled: Vec<(i64, String, bool, Vec<f32>)> = self
            .runtime
            .db
            .speaker_voiceprint_samples()
            .unwrap_or_default()
            .into_iter()
            // The remote channel is never "You".
            .filter(|(_, _, is_self, _)| !(online && *is_self))
            .collect();
        let prints: Vec<(i64, Vec<f32>)> = enrolled
            .iter()
            .map(|(p, _, _, e)| (*p, e.clone()))
            .collect();
        let matcher = SpeakerMatcher::default();
        let first = detail
            .speakers
            .iter()
            .filter(|s| s.label.starts_with("Speaker "))
            .count()
            + 1;
        let mut unknown_num = first;
        for cluster in &plan.unmapped_clusters {
            let audio = cluster_audio(&samples, &turns, *cluster, 30);
            let emb = if audio.len() >= 16_000 * 3 {
                self.models.embed(audio).await.ok().flatten()
            } else {
                None
            };
            let matched = emb.as_ref().and_then(|e| matcher.best_match(&prints, e));
            let (label, is_self, profile_id, confidence) = match matched {
                Some(m) => {
                    let meta = enrolled.iter().find(|(p, _, _, _)| *p == m.profile_id);
                    let name = meta
                        .map(|(_, n, _, _)| n.clone())
                        .unwrap_or_else(|| format!("Speaker {unknown_num}"));
                    let self_flag = meta.is_some_and(|(_, _, is_self, _)| *is_self);
                    (name, self_flag, Some(m.profile_id), "high")
                }
                None => {
                    let lbl = format!("Speaker {unknown_num}");
                    unknown_num += 1;
                    let conf = if prints.is_empty() { "high" } else { "low" };
                    (lbl, false, None, conf)
                }
            };
            let sid = self
                .runtime
                .db
                .add_meeting_speaker_with_confidence(
                    id,
                    &label,
                    is_self,
                    profile_id,
                    emb.as_deref(),
                    confidence,
                )
                .map_err(|e| e.to_string())?;
            cluster_speaker.insert(*cluster, sid);
        }
        let changes: Vec<(i64, i64)> = plan
            .segment_cluster
            .iter()
            .filter_map(|(seg, cluster)| cluster_speaker.get(cluster).map(|s| (*seg, *s)))
            .collect();
        self.runtime
            .db
            .reassign_segment_speakers(&changes)
            .map_err(|e| e.to_string())?;
        // Refresh voiceprints of mapped speakers from the refined clusters.
        for (cluster, sid) in &plan.cluster_to_speaker {
            let audio = cluster_audio(&samples, &turns, *cluster, 30);
            if let Ok(Some(emb)) = self.models.embed(audio).await {
                let _ = self.runtime.db.set_meeting_speaker_embedding(*sid, &emb);
            }
        }
        self.runtime
            .db
            .prune_unused_meeting_speakers(id)
            .map_err(|e| e.to_string())?;
        // Number the unnamed speakers that are left 1, 2, 3 in order of first speech.
        if let Ok(Some(detail)) = self.runtime.db.meeting_detail(id) {
            for (sid, label) in renumber_unnamed_speakers(&detail) {
                let _ = self.runtime.db.set_meeting_speaker_label(sid, &label);
            }
        }
        Ok(())
    }

    /// Diarization clusters with less than about 3 s of speech join the nearest
    /// large cluster (most similar voiceprint, else closest in time), so a few
    /// short lines never create a new speaker.
    async fn absorb_small_clusters(
        &self,
        id: i64,
        samples: &[f32],
        turns: Vec<DiarizationTurn>,
    ) -> Vec<DiarizationTurn> {
        let tuples: Vec<(f32, f32, i32)> = turns
            .iter()
            .map(|t| (t.start_s, t.end_s, t.speaker))
            .collect();
        let clusters: std::collections::BTreeSet<i32> = turns.iter().map(|t| t.speaker).collect();
        if clusters.len() < 2 {
            return turns;
        }
        let mut centroids: std::collections::HashMap<i32, Vec<f32>> =
            std::collections::HashMap::new();
        for c in &clusters {
            let audio = cluster_audio(samples, &turns, *c, 30);
            // 1.5 s is the shortest audio that gives a usable voiceprint.
            if audio.len() >= 24_000
                && let Ok(Some(e)) = self.models.embed(audio).await
            {
                centroids.insert(*c, e);
            }
        }
        let map = core_meetings::quality::absorb_small_clusters(
            &tuples,
            core_meetings::quality::MIN_CLUSTER_SPEECH_S,
            |a, b| Some(cosine_similarity(centroids.get(&a)?, centroids.get(&b)?)),
        );
        if !map.is_empty() {
            tracing::info!(meeting_id = id, absorbed = ?map, "small diarization clusters joined the nearest large cluster");
        }
        turns
            .into_iter()
            .map(|mut t| {
                if let Some(target) = map.get(&t.speaker) {
                    t.speaker = *target;
                }
                t
            })
            .collect()
    }

    /// Post-call transcript improvement (see `core_meetings::postcall`).
    async fn improve_transcript(&self, id: i64, dir: &Path) {
        let settings = self
            .runtime
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let language = self
            .runtime
            .db
            .meeting_language(id)
            .ok()
            .flatten()
            .or(settings.meeting_language.clone());
        let dictionary = self.runtime.db.list_dictionary().unwrap_or_default();
        // No calendar access: attendee names come from named speakers of this meeting.
        let attendees: Vec<String> = self
            .runtime
            .db
            .meeting_detail(id)
            .ok()
            .flatten()
            .map(|d| {
                d.speakers
                    .iter()
                    .filter(|s| s.profile_id.is_some() && !s.is_self)
                    .map(|s| s.label.clone())
                    .collect()
            })
            .unwrap_or_default();
        let whisper = (settings.meeting_redecode_suspects
            && self.runtime.whisper_turbo.is_installed())
        .then(|| core_meetings::postcall::WhisperRedecoder(&self.runtime.whisper_turbo));
        let audio = whisper
            .as_ref()
            .map(|_| core_meetings::postcall::ChannelAudio {
                mic: read_pcm(&dir.join("mic.pcm")),
                remote: read_pcm(&dir.join("remote.pcm")),
            });
        let corrector = settings.meeting_correction_tier.and_then(|tier| {
            self.runtime.local_llm.is_available(tier).then(|| {
                core_meetings::postcall::LocalCorrector {
                    engine: Arc::clone(&self.runtime.local_llm),
                    tier,
                }
            })
        });
        let input = core_meetings::postcall::PostCallInput {
            meeting_id: id,
            language: language.as_deref(),
            dictionary: &dictionary,
            attendees: &attendees,
            dictionary_pass: settings.meeting_dictionary_pass,
            llm_chunk_chars: 1_500,
        };
        let report = core_meetings::postcall::improve_transcript(
            &self.runtime.db,
            &input,
            audio.as_ref(),
            whisper
                .as_ref()
                .map(|w| w as &dyn core_meetings::postcall::Redecoder),
            corrector
                .as_ref()
                .map(|c| c as &dyn core_meetings::postcall::Corrector),
        )
        .await;
        if !report.errors.is_empty() {
            tracing::warn!(meeting_id = id, errors = ?report.errors, "post-call transcript pass had errors");
        }
        if whisper.is_some() {
            self.runtime.whisper_turbo.unload().await;
        }
    }

    pub async fn write_ai_notes(&self, id: i64) -> Result<(), String> {
        let Some(detail) = self
            .runtime
            .db
            .meeting_detail(id)
            .map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        let transcript = format_transcript(&detail);
        if transcript.trim().is_empty() {
            return Ok(());
        }
        let Some(provider) = self.notes_provider().await? else {
            return Ok(());
        };
        let result =
            generate_notes_with_metadata(provider.as_ref(), &detail.user_notes, &transcript)
                .await?;
        if result.loop_detected {
            tracing::warn!("meeting {id}: AI notes repetition loop collapsed cleanly");
        }
        self.runtime
            .db
            .set_meeting_ai_notes(id, Some(&result.markdown))
            .map_err(|e| e.to_string())?;
        self.emit_updated(id);
        Ok(())
    }

    /// The active AI provider for notes, or `None` when AI Polish is off.
    pub async fn notes_provider(&self) -> Result<Option<Box<dyn LlmProvider>>, String> {
        let llm = self
            .runtime
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .llm
            .clone();
        Ok(match llm.preset {
            LlmPreset::Off => None,
            LlmPreset::Local => {
                if !self.runtime.local_llm.is_available(llm.local_tier) {
                    return Err("the Built-In Local AI model is not downloaded".into());
                }
                Some(Box::new(LocalLlmProvider::new(
                    Arc::clone(&self.runtime.local_llm),
                    llm.local_tier,
                )))
            }
            LlmPreset::OpenRouter => {
                let key = keyring_account_name(LlmPreset::OpenRouter)
                    .and_then(read_api_key)
                    .ok_or("the OpenRouter key is missing")?;
                Some(Box::new(OpenAiCompatProvider::openrouter(
                    key,
                    llm.remote_model(LlmPreset::OpenRouter).to_owned(),
                )))
            }
            LlmPreset::Ollama => Some(Box::new(OpenAiCompatProvider::ollama(
                llm.ollama_base_url.as_deref(),
                llm.remote_model(LlmPreset::Ollama).to_owned(),
            ))),
        })
    }

    pub fn meeting_markdown(detail: &MeetingDetail) -> String {
        let mut out = format!("# {}\n\n", detail.meeting.title);
        if let Some(app) = &detail.meeting.source_app {
            out.push_str(&format!("Source: {app}\n\n"));
        }
        if !detail.user_notes.trim().is_empty() {
            out.push_str("## My notes\n\n");
            out.push_str(detail.user_notes.trim());
            out.push_str("\n\n");
        }
        if let Some(ai) = &detail.ai_notes {
            out.push_str("## Notes\n\n");
            out.push_str(ai.trim());
            out.push_str("\n\n");
        }
        out.push_str("## Transcript\n\n");
        out.push_str(&format_transcript(detail));
        out
    }

    /* Call detection */

    async fn detector_loop(self: Arc<Self>) {
        let mut last_probe: Option<Instant> = None;
        loop {
            let armed = self.call_end_armed().await;
            tokio::time::sleep(if armed { ARMED_TICK } else { DETECT_INTERVAL }).await;
            let (enabled, onboarded) = {
                let s = self
                    .runtime
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                (s.meeting_detection, s.onboarding_completed)
            };
            let tracking = self.tracked_call_app().await;
            let prompts = enabled && onboarded;
            if !prompts && tracking.is_none() {
                last_probe = None;
                continue;
            }
            // While armed the loop runs every second; the OS probe keeps its 4 s rhythm.
            let probe_due = last_probe.is_none_or(|t| t.elapsed() + ARMED_TICK > DETECT_INTERVAL);
            if !probe_due {
                if tracking.is_some() {
                    self.check_call_end(None, None).await;
                }
                continue;
            }
            last_probe = Some(Instant::now());
            let tracked_app = tracking.clone().flatten();
            let (found, app_probe) = tokio::task::spawn_blocking(move || {
                let found = probe_active_call();
                let app_probe = tracked_app.map(|app| {
                    let probe = probe_call_app(&app);
                    (app, probe)
                });
                (found, app_probe)
            })
            .await
            .unwrap_or((None, None));
            if tracking.is_some() {
                self.check_call_end(found.as_ref(), app_probe).await;
            }
            self.on_probe(found, prompts).await;
        }
    }

    /// `Some(app)` while the running meeting has auto-stop on (`app` may be `None`).
    async fn tracked_call_app(&self) -> Option<Option<String>> {
        self.active
            .lock()
            .await
            .as_ref()
            .and_then(|a| a.call_end.as_ref())
            .map(|t| t.tracked_app.clone())
    }

    async fn call_end_armed(&self) -> bool {
        self.active
            .lock()
            .await
            .as_ref()
            .and_then(|a| a.call_end.as_ref())
            .is_some_and(|t| t.machine.pending().is_some())
    }

    /// Feeds the call-end machine one tick of observations and acts on its decision.
    /// `found` / `app_probe` are `None` on ticks without an OS probe.
    async fn check_call_end(
        self: &Arc<Self>,
        found: Option<&DetectedCall>,
        app_probe: Option<(String, CallAppProbe)>,
    ) {
        let mut show_hint = false;
        let mut action = None;
        let app_label;
        {
            let mut guard = self.active.lock().await;
            let Some(active) = guard.as_mut() else { return };
            let activity = active.capture.activity();
            let Some(t) = active.call_end.as_mut() else {
                return;
            };
            let now = t.started.elapsed();
            if t.tracked_app.is_none()
                && let Some(call) = found
                && now <= ADOPT_APP_WINDOW
            {
                tracing::info!(
                    app = %call.app,
                    "call-end: manual meeting now tracks the detected call app"
                );
                t.tracked_app = Some(call.app.clone());
            }
            app_label = t.tracked_app.clone().unwrap_or_else(|| "none".into());
            let mut events = Vec::new();

            let frames = activity.frames.saturating_sub(t.last_activity.frames);
            let remote_ms = (activity
                .remote_voice_frames
                .saturating_sub(t.last_activity.remote_voice_frames))
                * 10;
            let mic_ms = (activity
                .mic_voice_frames
                .saturating_sub(t.last_activity.mic_voice_frames))
                * 10;
            t.last_activity = activity;
            if let Some(ev) = t.machine.observe(
                now,
                Observation::Audio {
                    remote_active: Duration::from_millis(remote_ms),
                    mic_active: Duration::from_millis(mic_ms),
                },
            ) {
                events.push((
                    ev,
                    format!(
                        "period_ms={} remote_voice_ms={remote_ms} mic_voice_ms={mic_ms}",
                        frames * 10
                    ),
                ));
            }

            if let Some((app, probe)) = app_probe.as_ref()
                && t.tracked_app.as_deref() == Some(app.as_str())
            {
                if probe.sessions_known
                    && let Some(ev) = t.machine.observe(
                        now,
                        Observation::AppSession {
                            capture: probe.capture_active,
                            render: probe.render_active,
                        },
                    )
                {
                    let detail = if probe.detail.is_empty() {
                        "no active session".to_owned()
                    } else {
                        probe.detail.clone()
                    };
                    events.push((ev, detail));
                }
                if let Some(present) = probe.meeting_window
                    && let Some(ev) = t
                        .machine
                        .observe(now, Observation::MeetingWindow { present })
                {
                    events.push((ev, String::new()));
                }
            }

            if t.uses_teams_api() {
                if let Some(in_meeting) = self.mute.in_meeting()
                    && let Some(ev) = t
                        .machine
                        .observe(now, Observation::TeamsInMeeting(in_meeting))
                {
                    events.push((ev, String::new()));
                }
                if !t.hint_checked
                    && t.tracked_app.as_deref() == Some("Microsoft Teams")
                    && self.mute.api_available() == Some(false)
                {
                    t.hint_checked = true;
                    show_hint = true;
                }
            }

            if let Some(ev) = t.machine.poll(now) {
                events.push((ev, String::new()));
            }
            for (ev, detail) in events {
                match ev {
                    CallEndEvent::Changed { signal, state } => tracing::info!(
                        signal = %signal,
                        state,
                        app = %app_label,
                        detail = %detail,
                        at_s = now.as_secs(),
                        "call-end: signal changed"
                    ),
                    other => action = Some(other),
                }
            }
        }

        if show_hint && self.claim_teams_api_hint() {
            tracing::info!("call-end: Teams local API not available; showing the one-time hint");
            let info = {
                let mut guard = self.active.lock().await;
                guard.as_mut().map(|a| {
                    a.info.teams_api_hint = true;
                    a.info.clone()
                })
            };
            if let Some(info) = info {
                self.emit_state(Some(self.with_mute(info)));
            }
        }

        match action {
            Some(CallEndEvent::Armed { signal, stop_in }) => {
                tracing::info!(
                    signal = %signal,
                    app = %app_label,
                    stop_in_s = stop_in.as_secs(),
                    "call-end: auto-stop armed"
                );
                self.show_call_end_prompt();
            }
            Some(CallEndEvent::Cancelled { signal, reason }) => {
                tracing::info!(
                    signal = %signal,
                    app = %app_label,
                    reason = ?reason,
                    "call-end: auto-stop cancelled"
                );
                self.close_call_end_prompt();
            }
            Some(CallEndEvent::Stop { signal }) => {
                tracing::info!(
                    signal = %signal,
                    app = %app_label,
                    "call-end: auto-stop; stopping the meeting"
                );
                self.close_call_prompt();
                self.close_call_end_prompt();
                self.show_call_ended_notice();
                if let Err(err) = self.stop().await {
                    tracing::warn!("call-end: stop failed: {err}");
                }
            }
            _ => {}
        }
    }

    /// "Keep recording" in the call-end window. Returns the cancelled signal.
    pub async fn keep_recording(&self) -> Option<CallEndSignal> {
        let cancelled = {
            let mut guard = self.active.lock().await;
            let t = guard.as_mut()?.call_end.as_mut()?;
            let now = t.started.elapsed();
            match t.machine.keep_recording(now) {
                Some(CallEndEvent::Cancelled { signal, .. }) => {
                    tracing::info!(
                        signal = %signal,
                        app = t.tracked_app.as_deref().unwrap_or("none"),
                        "call-end: auto-stop cancelled by user (Keep recording); signal suppressed for this meeting"
                    );
                    Some(signal)
                }
                _ => None,
            }
        };
        self.close_call_end_prompt();
        cancelled
    }

    /// Marks the one-time Teams API hint as shown. Returns false when it was shown before.
    fn claim_teams_api_hint(&self) -> bool {
        let db = &self.runtime.db;
        if db
            .load_settings_json(TEAMS_API_HINT_KEY)
            .ok()
            .flatten()
            .is_some()
        {
            return false;
        }
        let _ = db.save_settings_json(TEAMS_API_HINT_KEY, "1");
        true
    }

    fn show_call_end_prompt(&self) {
        let Some(app) = self.app() else { return };
        if let Some(w) = app.get_webview_window(CALL_END_LABEL) {
            let _ = w.close();
        }
        let (width, height) = (396.0, 122.0);
        let mut builder = tauri::WebviewWindowBuilder::new(
            &app,
            CALL_END_LABEL,
            tauri::WebviewUrl::App("index.html#call-end".into()),
        )
        .title("Moustache")
        .inner_size(width, height)
        .resizable(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false);
        if let Ok(Some(monitor)) = app.primary_monitor() {
            let scale = monitor.scale_factor();
            let area = monitor.work_area();
            let pos = area.position.to_logical::<f64>(scale);
            let size = area.size.to_logical::<f64>(scale);
            builder = builder.position(
                (pos.x + size.width - width - 20.0).max(pos.x),
                (pos.y + size.height - height - 20.0).max(pos.y),
            );
        }
        if let Err(err) = builder.build() {
            tracing::warn!("call-end window failed: {err}");
        }
    }

    pub fn close_call_end_prompt(&self) {
        if let Some(w) = self
            .app()
            .and_then(|app| app.get_webview_window(CALL_END_LABEL))
        {
            let _ = w.close();
        }
    }

    fn show_call_ended_notice(&self) {
        let notice = HudState::Notice {
            message: "Call ended — saving notes".into(),
            is_error: false,
        };
        *self
            .runtime
            .hud_state
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = notice.clone();
        let _ = self.runtime.platform.show();
        let _ = self.runtime.platform.set_state(notice.clone());
        if let Some(app) = self.app() {
            let _ = HudStateChangedEvent(notice).emit(&app);
        }
        let runtime = Arc::clone(&self.runtime);
        let app = self.app();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let reset_to_idle = {
                let mut hud = runtime.hud_state.lock().unwrap_or_else(|e| e.into_inner());
                if matches!(
                    &*hud,
                    HudState::Notice { message, .. } if message == "Call ended — saving notes"
                ) {
                    *hud = HudState::Idle;
                    true
                } else {
                    false
                }
            };
            if reset_to_idle {
                let _ = runtime.platform.set_state(HudState::Idle);
                if let Some(app) = app {
                    let _ = HudStateChangedEvent(HudState::Idle).emit(&app);
                }
            }
        });
    }

    async fn on_probe(self: &Arc<Self>, found: Option<DetectedCall>, allow_prompt: bool) {
        let active = self.active.lock().await.is_some();
        if !allow_prompt {
            return;
        }
        match found {
            Some(call) => {
                let prompt = {
                    let mut st = self.detector.lock().unwrap_or_else(|e| e.into_inner());
                    st.misses = 0;
                    let fresh = st.prompted_for.as_deref() != Some(call.app.as_str());
                    if fresh {
                        st.prompted_for = Some(call.app.clone());
                    }
                    fresh && !active
                };
                if prompt {
                    if let Some(app) = self.app() {
                        let _ = CallDetectedEvent(call.clone()).emit(&app);
                    }
                    self.show_call_prompt();
                }
            }
            None => {
                let ended = {
                    let mut st = self.detector.lock().unwrap_or_else(|e| e.into_inner());
                    st.misses += 1;
                    if st.misses >= 3 && st.prompted_for.is_some() {
                        st.prompted_for = None;
                        true
                    } else {
                        false
                    }
                };
                if ended {
                    self.close_call_prompt();
                }
            }
        }
    }

    /// Last detected call app, for the prompt window.
    pub fn detected_app(&self) -> Option<String> {
        self.detector
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .prompted_for
            .clone()
    }

    fn show_call_prompt(&self) {
        let Some(app) = self.app() else { return };
        if let Some(w) = app.get_webview_window(CALL_PROMPT_LABEL) {
            let _ = w.show();
            return;
        }
        let (width, height) = (396.0, 122.0);
        let mut builder = tauri::WebviewWindowBuilder::new(
            &app,
            CALL_PROMPT_LABEL,
            tauri::WebviewUrl::App("index.html#call-prompt".into()),
        )
        .title("Moustache")
        .inner_size(width, height)
        .resizable(false)
        .decorations(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false);
        if let Ok(Some(monitor)) = app.primary_monitor() {
            let scale = monitor.scale_factor();
            let area = monitor.work_area();
            let pos = area.position.to_logical::<f64>(scale);
            let size = area.size.to_logical::<f64>(scale);
            builder = builder.position(
                (pos.x + size.width - width - 20.0).max(pos.x),
                (pos.y + size.height - height - 20.0).max(pos.y),
            );
        }
        if let Err(err) = builder.build() {
            tracing::warn!("call prompt window failed: {err}");
        }
    }

    pub fn close_call_prompt(&self) {
        if let Some(w) = self
            .app()
            .and_then(|app| app.get_webview_window(CALL_PROMPT_LABEL))
        {
            let _ = w.close();
        }
    }
}

fn split_worker(
    mode: MeetingMode,
    frames: Receiver<MeetingFrame>,
    jobs: &tokio::sync::mpsc::UnboundedSender<Job>,
    vad_model: Option<&Path>,
    dir: &Path,
    mute: &MicMute,
) {
    let mut mic = StreamSplitter::new(Stream::Mic, vad_model, &dir.join("mic.pcm"));
    let mut was_muted = false;
    let mut remote = (mode == MeetingMode::OnlineCall)
        .then(|| StreamSplitter::new(Stream::Remote, vad_model, &dir.join("remote.pcm")));
    while let Ok(frame) = frames.recv() {
        let muted = mute.is_muted();
        if muted != was_muted {
            tracing::info!(
                muted,
                "meeting mic transcription {}",
                if muted { "paused" } else { "resumed" }
            );
            was_muted = muted;
        }
        if muted {
            // Silence keeps the mic timeline aligned; nothing said while muted is kept.
            mic.push(&vec![0.0; frame.mic.len()], jobs);
        } else {
            mic.push(&frame.mic, jobs);
        }
        if let Some(r) = remote.as_mut() {
            r.push(&frame.loopback, jobs);
        }
    }
    mic.finish(jobs);
    if let Some(r) = remote.as_mut() {
        r.finish(jobs);
    }
}

/// New labels for unnamed "Speaker N" speakers: 1, 2, 3 in order of first speech.
/// Only speakers whose label changes are returned.
fn renumber_unnamed_speakers(detail: &MeetingDetail) -> Vec<(i64, String)> {
    let unnamed: std::collections::BTreeSet<i64> = detail
        .speakers
        .iter()
        .filter(|s| !s.is_self && s.profile_id.is_none() && s.label.starts_with("Speaker "))
        .map(|s| s.id)
        .collect();
    let mut order: Vec<i64> = Vec::new();
    let mut segs: Vec<&MeetingSegment> = detail.segments.iter().collect();
    segs.sort_by_key(|s| s.start_ms);
    for seg in segs {
        if let Some(sid) = seg.speaker_id
            && unnamed.contains(&sid)
            && !order.contains(&sid)
        {
            order.push(sid);
        }
    }
    order
        .into_iter()
        .enumerate()
        .filter_map(|(i, sid)| {
            let label = format!("Speaker {}", i + 1);
            let current = detail.speakers.iter().find(|s| s.id == sid)?;
            (current.label != label).then_some((sid, label))
        })
        .collect()
}

/// Up to `max_s` seconds of audio from one diarization cluster.
fn cluster_audio(
    samples: &[f32],
    turns: &[DiarizationTurn],
    cluster: i32,
    max_s: usize,
) -> Vec<f32> {
    let mut out = Vec::new();
    for t in turns.iter().filter(|t| t.speaker == cluster) {
        let a = ((t.start_s.max(0.0) * 16_000.0) as usize).min(samples.len());
        let b = ((t.end_s.max(0.0) * 16_000.0) as usize).min(samples.len());
        out.extend_from_slice(&samples[a..b]);
        if out.len() >= max_s * 16_000 {
            out.truncate(max_s * 16_000);
            break;
        }
    }
    out
}

#[derive(Debug, Default, PartialEq)]
struct ReassignPlan {
    /// (segment id, cluster) for every non-self segment that overlaps a turn.
    segment_cluster: Vec<(i64, i32)>,
    /// Cluster -> existing meeting speaker (majority of its live segments).
    cluster_to_speaker: Vec<(i32, i64)>,
    /// Clusters that no existing speaker matches.
    unmapped_clusters: Vec<i32>,
}

fn plan_reassignment(detail: &MeetingDetail, turns: &[DiarizationTurn]) -> ReassignPlan {
    use std::collections::{BTreeMap, BTreeSet};
    let self_ids: BTreeSet<i64> = detail
        .speakers
        .iter()
        .filter(|s| s.is_self)
        .map(|s| s.id)
        .collect();
    let mut plan = ReassignPlan::default();
    // votes[cluster][speaker] = overlapping milliseconds
    let mut votes: BTreeMap<i32, BTreeMap<i64, i64>> = BTreeMap::new();
    for seg in &detail.segments {
        if seg.speaker_id.is_some_and(|s| self_ids.contains(&s)) {
            continue;
        }
        let mut best: Option<(i32, i64)> = None;
        let mut nearest: Option<(i32, i64)> = None;
        for t in turns {
            let a = (t.start_s * 1000.0) as i64;
            let b = (t.end_s * 1000.0) as i64;
            let overlap = seg.end_ms.min(b) - seg.start_ms.max(a);
            if overlap > 0 && best.is_none_or(|(_, o)| overlap > o) {
                best = Some((t.speaker, overlap));
            }
            let gap = -overlap;
            if (0..=NEAREST_TURN_MAX_GAP_MS).contains(&gap) && nearest.is_none_or(|(_, g)| gap < g)
            {
                nearest = Some((t.speaker, gap));
            }
        }
        // No overlap (the live VAD and the diarizer disagree on the edges): use the
        // nearest turn, without a vote, so a stray live speaker does not survive.
        if best.is_none()
            && let Some((cluster, _)) = nearest
        {
            plan.segment_cluster.push((seg.id, cluster));
            continue;
        }
        if let Some((cluster, overlap)) = best {
            plan.segment_cluster.push((seg.id, cluster));
            if let Some(sid) = seg.speaker_id {
                *votes.entry(cluster).or_default().entry(sid).or_default() += overlap;
            }
        }
    }
    let clusters: BTreeSet<i32> = plan.segment_cluster.iter().map(|(_, c)| *c).collect();
    // Greedy unique mapping, strongest votes first.
    let mut pairs: Vec<(i64, i32, i64)> = votes
        .iter()
        .flat_map(|(c, m)| m.iter().map(move |(s, v)| (*v, *c, *s)))
        .collect();
    pairs.sort_by_key(|p| std::cmp::Reverse(p.0));
    let mut used_c = BTreeSet::new();
    let mut used_s = BTreeSet::new();
    for (_, c, s) in pairs {
        if used_c.contains(&c) || used_s.contains(&s) {
            continue;
        }
        used_c.insert(c);
        used_s.insert(s);
        plan.cluster_to_speaker.push((c, s));
    }
    plan.unmapped_clusters = clusters
        .into_iter()
        .filter(|c| !used_c.contains(c))
        .collect();
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_context::{MeetingStatus, MeetingSummary};

    fn seg(id: i64, speaker: i64, a: i64, b: i64) -> MeetingSegment {
        MeetingSegment {
            id,
            speaker_id: Some(speaker),
            start_ms: a,
            end_ms: b,
            text: String::new(),
        }
    }

    fn detail_with(speakers: Vec<MeetingSpeaker>, segments: Vec<MeetingSegment>) -> MeetingDetail {
        MeetingDetail {
            meeting: MeetingSummary {
                id: 1,
                created_at: 0,
                ended_at: None,
                title: String::new(),
                mode: MeetingMode::OnlineCall,
                source_app: None,
                status: MeetingStatus::Refining,
                snippet: None,
                source_kind: "live".into(),
                source_file: None,
                duration_ms: None,
            },
            user_notes: String::new(),
            ai_notes: None,
            speakers,
            segments,
            corrections: Vec::new(),
            blocks: Vec::new(),
        }
    }

    fn speaker(id: i64, label: &str, is_self: bool, profile_id: Option<i64>) -> MeetingSpeaker {
        MeetingSpeaker {
            id,
            label: label.into(),
            profile_id,
            is_self,
            match_confidence: "low".into(),
        }
    }

    #[test]
    fn segments_without_overlap_join_the_nearest_turn() {
        let detail = detail_with(
            vec![
                speaker(2, "Speaker 1", false, None),
                speaker(3, "Speaker 2", false, None),
            ],
            vec![
                seg(11, 2, 1_000, 3_000),
                seg(12, 3, 3_500, 4_000),
                seg(13, 3, 20_000, 21_000),
            ],
        );
        let turns = vec![DiarizationTurn {
            start_s: 1.0,
            end_s: 3.2,
            speaker: 0,
        }];
        let plan = plan_reassignment(&detail, &turns);
        assert!(
            plan.segment_cluster.contains(&(12, 0)),
            "300 ms gap joins cluster 0"
        );
        assert!(
            !plan.segment_cluster.iter().any(|(s, _)| *s == 13),
            "too far away"
        );
        // The nearby segment does not vote, so speaker 3 cannot claim cluster 0.
        assert_eq!(plan.cluster_to_speaker, vec![(0, 2)]);
    }

    #[test]
    fn unnamed_speakers_are_renumbered_by_first_speech() {
        let detail = detail_with(
            vec![
                speaker(1, "You", true, None),
                speaker(5, "Speaker 7", false, None),
                speaker(6, "Speaker 3", false, None),
                speaker(7, "Anna", false, Some(9)),
            ],
            vec![
                seg(1, 1, 0, 500),
                seg(2, 6, 500, 900),
                seg(3, 7, 900, 1_000),
                seg(4, 5, 1_000, 2_000),
            ],
        );
        assert_eq!(
            renumber_unnamed_speakers(&detail),
            vec![(6, "Speaker 1".to_owned()), (5, "Speaker 2".to_owned())]
        );
    }

    #[test]
    fn finish_timeout_grows_with_the_recording() {
        assert_eq!(finish_timeout(0), FINISH_MEETING_TIMEOUT);
        assert_eq!(finish_timeout(3_600), Duration::from_secs(120 + 1_800));
        assert_eq!(finish_timeout(100_000), FINISH_MEETING_TIMEOUT_MAX);
    }

    #[test]
    fn stt_padding_surrounds_the_segment_with_silence() {
        let padded = pad_for_stt(&[0.5; 10]);
        assert_eq!(padded.len(), 10 + 2 * STT_EDGE_PADDING);
        assert_eq!(padded[STT_EDGE_PADDING], 0.5);
        assert_eq!(padded[0], 0.0);
        assert_eq!(padded.last().copied(), Some(0.0));
    }

    #[test]
    fn plan_maps_clusters_to_live_speakers_and_keeps_you() {
        let sp = |id, is_self| MeetingSpeaker {
            id,
            label: String::new(),
            profile_id: None,
            is_self,
            match_confidence: "high".into(),
        };
        let detail = MeetingDetail {
            meeting: MeetingSummary {
                id: 1,
                created_at: 0,
                ended_at: None,
                title: String::new(),
                mode: MeetingMode::OnlineCall,
                source_app: None,
                status: MeetingStatus::Refining,
                snippet: None,
                source_kind: "live".into(),
                source_file: None,
                duration_ms: None,
            },
            user_notes: String::new(),
            ai_notes: None,
            speakers: vec![sp(1, true), sp(2, false), sp(3, false)],
            segments: vec![
                seg(10, 1, 0, 1_000),     // You: never touched
                seg(11, 2, 1_000, 3_000), // live speaker 2, cluster 0
                seg(12, 2, 3_000, 5_000), // live speaker 2 but really cluster 1
                seg(13, 3, 5_000, 7_000), // live speaker 3, cluster 1
                seg(14, 3, 7_000, 9_000), // cluster 2: new speaker
            ],
            corrections: Vec::new(),
            blocks: Vec::new(),
        };
        let turns = vec![
            DiarizationTurn {
                start_s: 1.0,
                end_s: 3.0,
                speaker: 0,
            },
            DiarizationTurn {
                start_s: 3.0,
                end_s: 7.0,
                speaker: 1,
            },
            DiarizationTurn {
                start_s: 7.0,
                end_s: 9.0,
                speaker: 2,
            },
        ];
        let plan = plan_reassignment(&detail, &turns);
        assert!(!plan.segment_cluster.iter().any(|(s, _)| *s == 10));
        assert_eq!(plan.segment_cluster.len(), 4);
        assert!(plan.cluster_to_speaker.contains(&(0, 2)));
        assert!(plan.cluster_to_speaker.contains(&(1, 3)));
        assert_eq!(plan.unmapped_clusters, vec![2]);
    }

    #[test]
    fn pcm_round_trip_and_cluster_audio() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("a.pcm");
        let mut w = BufWriter::new(File::create(&path).expect("create"));
        write_pcm(&mut w, &[0.0, 0.5, -0.5, 1.0]);
        drop(w);
        let back = read_pcm(&path);
        assert_eq!(back.len(), 4);
        assert!((back[1] - 0.5).abs() < 1e-3);
        let samples = vec![0.1; 16_000 * 4];
        let turns = vec![
            DiarizationTurn {
                start_s: 0.0,
                end_s: 1.0,
                speaker: 0,
            },
            DiarizationTurn {
                start_s: 2.0,
                end_s: 3.5,
                speaker: 0,
            },
        ];
        assert_eq!(cluster_audio(&samples, &turns, 0, 30).len(), 16_000 * 5 / 2);
        assert_eq!(cluster_audio(&samples, &turns, 0, 1).len(), 16_000);
        assert!(cluster_audio(&samples, &turns, 7, 30).is_empty());
    }
}
