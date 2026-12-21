//! Built-In Local AI: a managed, localhost-only `llama-server` child process
//! (official `ggml-org/llama.cpp` Windows x64 CPU build, bundled in
//! `resources/bin/`), lazily started on first use and stopped after an idle TTL.
//!
//! Isolation and hygiene guarantees:
//! - Binds `127.0.0.1` only, on a free ephemeral port picked per start.
//! - Every request needs a random 256-bit per-session bearer token, passed to
//!   the child through the `LLAMA_API_KEY` environment variable (never argv).
//! - On Windows the child is placed in a Job Object with
//!   `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, so it dies with Moustache even on a
//!   crash or a forced kill. It is also killed explicitly on drop / shutdown.
//! - Thinking is disabled three ways: `--reasoning off`, `--reasoning-budget 0`
//!   and `chat_template_kwargs.enable_thinking = false` on every request. Any
//!   leaked `<think>` block is stripped by [`crate::llm::sanitize_polish_output`].

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::json;
use tokio::sync::Mutex;

use crate::lifecycle::FileModelManager;
use crate::llm::{
    LlmPreset, LlmProvider, LlmRequest, LlmResponse, LlmTask, LocalLlmTier, POLISH_TEMPERATURE,
    build_messages, max_tokens_for,
};
use crate::{ModelId, ResidencyTier, VoiceError};

/// Default idle time before the local model is unloaded from RAM.
pub const DEFAULT_LOCAL_LLM_IDLE_TTL: Duration = Duration::from_secs(7 * 60);
/// Windows priority class for the bundled llama-server child process.
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
/// Maximum time allowed for a model to load before the start is abandoned.
const LOAD_TIMEOUT: Duration = Duration::from_secs(120);
/// Time one dictation waits for a cold model load before it uses the raw text.
/// The load itself continues in the background, so the next dictation is fast.
pub const LOCAL_MODEL_LOAD_TIMEOUT: Duration = Duration::from_secs(10);
const CONTEXT_TOKENS: &str = "4096";
const STDERR_RING_LINES: usize = 30;

#[cfg(windows)]
pub const LLAMA_SERVER_FILENAME: &str = "llama-server.exe";
#[cfg(not(windows))]
pub const LLAMA_SERVER_FILENAME: &str = "llama-server";

/// Resolves the bundled `llama-server` next to the executable. A binary on
/// `PATH` is never used, so Moustache only ever runs the pinned build.
pub fn resolve_llama_server() -> Option<PathBuf> {
    if let Some(dev) = std::env::var_os("MOUSTACHE_LLAMA_SERVER") {
        let path = PathBuf::from(dev);
        if path.is_file() {
            return Some(path);
        }
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))?;
    resolve_llama_server_in(&exe_dir)
}

pub fn resolve_llama_server_in(exe_dir: &Path) -> Option<PathBuf> {
    let mut candidates = vec![
        exe_dir
            .join("resources")
            .join("bin")
            .join(LLAMA_SERVER_FILENAME),
        exe_dir.join(LLAMA_SERVER_FILENAME),
    ];
    if let Some(contents_dir) = exe_dir.parent() {
        candidates.push(
            contents_dir
                .join("Resources")
                .join("resources")
                .join("bin")
                .join(LLAMA_SERVER_FILENAME),
        );
        candidates.push(
            contents_dir
                .join("Resources")
                .join("bin")
                .join(LLAMA_SERVER_FILENAME),
        );
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn random_token() -> Result<String, VoiceError> {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf)
        .map_err(|e| VoiceError::Inference(format!("secure random unavailable: {e}")))?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

fn free_loopback_port() -> Result<u16, VoiceError> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

/// Builds the exact argument list for `llama-server` (without the API key).
/// `gpu = true` offloads all layers to the Vulkan device when one exists (llama.cpp
/// uses the CPU backend by itself when no device is present). `gpu = false` forces CPU.
pub fn server_args(model_path: &Path, port: u16, gpu: bool) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "--model".into(),
        model_path.display().to_string(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string(),
        "--ctx-size".into(),
        CONTEXT_TOKENS.into(),
        "--parallel".into(),
        "1".into(),
        "--cache-ram".into(),
        "0".into(),
        "--reasoning".into(),
        "off".into(),
        "--reasoning-budget".into(),
        "0".into(),
        "--chat-template-kwargs".into(),
        r#"{"enable_thinking":false}"#.into(),
        "--no-webui".into(),
        "--no-mmproj".into(),
        "--no-slots".into(),
        "--offline".into(),
    ];
    if gpu {
        args.extend(["--n-gpu-layers".into(), "99".into()]);
    } else {
        args.extend([
            "--device".into(),
            "none".into(),
            "--n-gpu-layers".into(),
            "0".into(),
        ]);
    }
    args
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    /// Owned Job Object handle. Closing it kills every process in the job.
    pub struct KillOnCloseJob(HANDLE);

    // SAFETY: a kernel handle value may be used and closed from any thread.
    unsafe impl Send for KillOnCloseJob {}
    unsafe impl Sync for KillOnCloseJob {}

    impl KillOnCloseJob {
        pub fn assign(child: &std::process::Child) -> Result<Self, String> {
            // SAFETY: plain Win32 calls with valid pointers; the handle is checked before use.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return Err("CreateJobObjectW failed".into());
                }
                let guard = Self(job);
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&info).cast(),
                    u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                        .unwrap_or(u32::MAX),
                );
                if ok == 0 {
                    return Err("SetInformationJobObject failed".into());
                }
                if AssignProcessToJobObject(job, child.as_raw_handle()) == 0 {
                    return Err("AssignProcessToJobObject failed".into());
                }
                Ok(guard)
            }
        }
    }

    impl Drop for KillOnCloseJob {
        fn drop(&mut self) {
            // SAFETY: the handle was returned by CreateJobObjectW and is closed exactly once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn sanitize_stderr_line(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    if [
        "raw_text",
        "final_text",
        "user_text",
        "transcript",
        "clipboard",
        "api_key",
        "llmapikey",
        "llama_api_key",
        "authorization:",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return "[REDACTED_SENSITIVE_LINE]".to_owned();
    }
    line.split_whitespace()
        .map(|w| {
            let trimmed = w.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';'));
            if trimmed.len() == 64 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
                "[REDACTED_HEX_TOKEN]"
            } else {
                w
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Default)]
struct StderrRing {
    lines: Arc<StdMutex<VecDeque<String>>>,
}

impl StderrRing {
    fn push_line(&self, raw: &str) {
        let clean = sanitize_stderr_line(raw.trim_end());
        if clean.is_empty() {
            return;
        }
        let mut guard = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= STDERR_RING_LINES {
            guard.pop_front();
        }
        guard.push_back(clean);
    }

    fn snapshot(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    fn joined(&self) -> String {
        let lines = self.snapshot();
        if lines.is_empty() {
            "(no stderr captured)".to_owned()
        } else {
            lines.join(" | ")
        }
    }
}

struct RunningServer {
    child: Child,
    model: ModelId,
    port: u16,
    token: String,
    gpu: bool,
    stderr_tail: StderrRing,
    #[cfg(windows)]
    _job: job::KillOnCloseJob,
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // `_job` drops after this and closes the kill-on-close job handle.
    }
}

/// JSON schema of the transcript-correction output: a list of replacements.
/// llama-server turns it into a grammar, so the model cannot write free text.
pub fn transcript_correction_schema() -> serde_json::Value {
    json!({
        "type": "object",
        "properties": {
            "replacements": {
                "type": "array",
                "maxItems": 20,
                "items": {
                    "type": "object",
                    "properties": {
                        "id": {"type": "integer"},
                        "old": {"type": "string", "maxLength": 60},
                        "new": {"type": "string", "maxLength": 60}
                    },
                    "required": ["id", "old", "new"],
                    "additionalProperties": false
                }
            }
        },
        "required": ["replacements"],
        "additionalProperties": false
    })
}

pub fn completion_request_body(request: &LlmRequest) -> serde_json::Value {
    if request.task == LlmTask::TranscriptCorrection {
        return json!({
            "model": "moustache-local",
            "messages": build_messages(request),
            "temperature": 0.0,
            "top_p": 1.0,
            "repeat_penalty": 1.1,
            "repeat_last_n": 128,
            "max_tokens": 700,
            "stream": false,
            "chat_template_kwargs": {"enable_thinking": false},
            "response_format": {
                "type": "json_schema",
                "json_schema": {"name": "replacements", "schema": transcript_correction_schema()}
            },
        });
    }
    if request.task == LlmTask::MeetingNotesSummary {
        json!({
            "model": "moustache-local",
            "messages": build_messages(request),
            "temperature": 0.2,
            "top_p": 0.9,
            "repeat_penalty": 1.12,
            "repeat_last_n": 128,
            "max_tokens": 1024,
            "stream": false,
            "chat_template_kwargs": {"enable_thinking": false},
        })
    } else {
        json!({
            "model": "moustache-local",
            "messages": build_messages(request),
            "temperature": POLISH_TEMPERATURE,
            "top_p": 0.9,
            "max_tokens": max_tokens_for(&request.user_text),
            "stream": false,
            "chat_template_kwargs": {"enable_thinking": false},
        })
    }
}

/// Lazily started, TTL-evicted local LLM runtime.
pub struct LocalLlmEngine {
    models: Arc<FileModelManager>,
    server: Mutex<Option<RunningServer>>,
    last_used: StdMutex<Instant>,
    idle_ttl: StdMutex<Duration>,
    client: reqwest::Client,
}

impl LocalLlmEngine {
    pub fn new(models: Arc<FileModelManager>) -> Self {
        Self {
            models,
            server: Mutex::new(None),
            last_used: StdMutex::new(Instant::now()),
            idle_ttl: StdMutex::new(DEFAULT_LOCAL_LLM_IDLE_TTL),
            client: reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap_or_default(),
        }
    }

    pub fn set_idle_ttl(&self, ttl: Duration) {
        *self.idle_ttl.lock().unwrap_or_else(|e| e.into_inner()) = ttl;
    }

    /// True when the runtime binary is bundled and the model pack is downloaded.
    pub fn is_available(&self, tier: LocalLlmTier) -> bool {
        resolve_llama_server().is_some()
            && self
                .models
                .installed_primary_file(tier.model_id())
                .is_some()
    }

    pub fn runtime_bundled() -> bool {
        resolve_llama_server().is_some()
    }

    /// Loads `tier` if needed and waits until the server is ready.
    /// Callers wrap this in [`LOCAL_MODEL_LOAD_TIMEOUT`]; run it in a detached task
    /// so a timeout never cancels a load that is still in progress.
    pub async fn ensure_loaded(&self, tier: LocalLlmTier) -> Result<(), VoiceError> {
        self.ensure_ready(tier, false).await.map(|_| ())
    }

    pub async fn is_loaded(&self) -> bool {
        self.server.lock().await.is_some()
    }

    fn touch(&self) {
        *self.last_used.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    /// Loads `tier` ahead of use (the caller spawns this when the user starts speaking).
    pub async fn prewarm(&self, tier: LocalLlmTier) {
        if !self.is_available(tier) {
            return;
        }
        if let Ok(guard) = self.server.try_lock()
            && guard
                .as_ref()
                .is_some_and(|running| running.model == tier.model_id())
        {
            return;
        }
        if let Err(err) = self.ensure_ready(tier, false).await {
            tracing::warn!("local AI prewarm failed: {err}");
        }
    }

    /// Ensures a ready server for `tier`; returns `(port, token, gpu)`.
    async fn ensure_ready(
        &self,
        tier: LocalLlmTier,
        force_cpu: bool,
    ) -> Result<(u16, String, bool), VoiceError> {
        let model_id = tier.model_id();
        let mut guard = self.server.lock().await;
        self.touch();
        if let Some(running) = guard.as_mut() {
            match running.child.try_wait() {
                Ok(None) if running.model == model_id && (!force_cpu || !running.gpu) => {
                    return Ok((running.port, running.token.clone(), running.gpu));
                }
                Ok(Some(status)) => {
                    tracing::error!(
                        exit_status = %status,
                        gpu = running.gpu,
                        stderr_tail = %running.stderr_tail.joined(),
                        "llama-server exited unexpectedly"
                    );
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        stderr_tail = %running.stderr_tail.joined(),
                        "failed to poll llama-server child status"
                    );
                }
                _ => {}
            }
            let old = running.model;
            *guard = None;
            self.models.mark_unloaded(old);
        }

        let exe = resolve_llama_server().ok_or_else(|| {
            VoiceError::ModelMissing("built-in AI runtime (llama-server) is not bundled".into())
        })?;
        let model_path = self
            .models
            .installed_primary_file(model_id)
            .ok_or_else(|| VoiceError::ModelMissing(format!("{model_id:?}")))?;

        let mut last_err = VoiceError::Inference("local AI did not start".into());
        // Attempt 1 uses the GPU when available (unless `force_cpu`); attempt 2 forces the CPU backend.
        let candidates: &[bool] = if force_cpu { &[false] } else { &[true, false] };
        for &gpu in candidates {
            match self.spawn_and_wait(&exe, &model_path, model_id, gpu).await {
                Ok(running) => {
                    let out = (running.port, running.token.clone(), running.gpu);
                    *guard = Some(running);
                    self.models
                        .mark_loaded(model_id, ResidencyTier::OnDemandTtl);
                    self.touch();
                    return Ok(out);
                }
                Err(err) => {
                    tracing::warn!("local AI start failed (gpu={gpu}): {err}");
                    last_err = err;
                }
            }
        }
        Err(last_err)
    }

    async fn spawn_and_wait(
        &self,
        exe: &Path,
        model_path: &Path,
        model_id: ModelId,
        gpu: bool,
    ) -> Result<RunningServer, VoiceError> {
        let port = free_loopback_port()?;
        let token = random_token()?;
        let mut cmd = Command::new(exe);
        cmd.args(server_args(model_path, port, gpu))
            .env("LLAMA_API_KEY", &token)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(dir) = exe.parent() {
            cmd.current_dir(dir);
        }
        // Shared helper applies CREATE_NO_WINDOW (0x08000000) on Windows so llama-server
        // never opens a console window, plus BELOW_NORMAL priority so it yields to the UI.
        core_platform::configure_no_window_flags(&mut cmd, BELOW_NORMAL_PRIORITY_CLASS);
        let mut child = cmd.spawn()?;

        let stderr_tail = StderrRing::default();
        if let Some(stderr) = child.stderr.take() {
            let ring = stderr_tail.clone();
            let _ = std::thread::Builder::new()
                .name("llama-stderr".into())
                .spawn(move || {
                    let reader = BufReader::new(stderr);
                    for line in reader.lines().map_while(Result::ok) {
                        ring.push_line(&line);
                    }
                });
        }

        #[cfg(windows)]
        let job = match job::KillOnCloseJob::assign(&child) {
            Ok(job) => job,
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(VoiceError::Inference(err));
            }
        };

        let mut running = RunningServer {
            child,
            model: model_id,
            port,
            token,
            gpu,
            stderr_tail,
            #[cfg(windows)]
            _job: job,
        };

        let health = format!("http://127.0.0.1:{port}/health");
        let started = Instant::now();
        loop {
            if let Ok(Some(status)) = running.child.try_wait() {
                tracing::error!(
                    exit_status = %status,
                    gpu,
                    stderr_tail = %running.stderr_tail.joined(),
                    "llama-server exited during load"
                );
                return Err(VoiceError::Inference(format!(
                    "local AI exited during load ({status})"
                )));
            }
            if started.elapsed() > LOAD_TIMEOUT {
                tracing::error!(
                    gpu,
                    stderr_tail = %running.stderr_tail.joined(),
                    "llama-server load timed out"
                );
                return Err(VoiceError::Inference("local AI load timed out".into()));
            }
            if let Ok(resp) = self
                .client
                .get(&health)
                .timeout(Duration::from_secs(2))
                .send()
                .await
                && resp.status().is_success()
            {
                return Ok(running);
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    async fn send_completion(
        &self,
        port: u16,
        token: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, VoiceError> {
        self.client
            .post(format!("http://127.0.0.1:{port}/v1/chat/completions"))
            .bearer_auth(token)
            .json(body)
            .send()
            .await
            .map_err(|e| VoiceError::Provider(e.to_string()))?
            .error_for_status()
            .map_err(|e| VoiceError::Provider(e.to_string()))?
            .json()
            .await
            .map_err(|e| VoiceError::Provider(e.to_string()))
    }

    /// Runs one cleanup completion on the local model.
    pub async fn complete(
        &self,
        tier: LocalLlmTier,
        request: &LlmRequest,
    ) -> Result<LlmResponse, VoiceError> {
        let started = Instant::now();
        let body = completion_request_body(request);
        let (mut port, mut token, mut on_gpu) = self.ensure_ready(tier, false).await?;

        let resp = match self.send_completion(port, &token, &body).await {
            Ok(v) => v,
            Err(err) => {
                let (exited, stderr_joined) = {
                    let mut guard = self.server.lock().await;
                    if let Some(running) = guard.as_mut() {
                        let status = running.child.try_wait().ok().flatten();
                        let tail = running.stderr_tail.joined();
                        if status.is_some() || on_gpu {
                            let old = running.model;
                            *guard = None;
                            self.models.mark_unloaded(old);
                        }
                        (status, tail)
                    } else {
                        (None, "(no active server)".to_owned())
                    }
                };
                tracing::error!(
                    error = %err,
                    gpu = on_gpu,
                    exit_status = ?exited,
                    stderr_tail = %stderr_joined,
                    "llama-server /v1/chat/completions failed"
                );
                if on_gpu {
                    tracing::warn!("retrying llama-server request on CPU after GPU request drop");
                    (port, token, on_gpu) = self.ensure_ready(tier, true).await?;
                    self.send_completion(port, &token, &body).await?
                } else {
                    return Err(err);
                }
            }
        };
        let _ = on_gpu;
        self.touch();

        let message = &resp["choices"][0]["message"];
        if message["reasoning_content"]
            .as_str()
            .is_some_and(|r| !r.trim().is_empty())
        {
            tracing::warn!("local AI emitted reasoning despite thinking being disabled");
        }
        let text = message["content"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();
        Ok(LlmResponse {
            text,
            provider_id: "local",
            latency_ms: started.elapsed().as_millis() as u64,
        })
    }

    /// Unloads the model when it was idle for longer than the TTL.
    pub async fn evict_if_idle(&self) -> bool {
        let idle = self
            .last_used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .elapsed();
        let ttl = *self.idle_ttl.lock().unwrap_or_else(|e| e.into_inner());
        if idle < ttl {
            return false;
        }
        let Ok(mut guard) = self.server.try_lock() else {
            return false;
        };
        if let Some(running) = guard.take() {
            self.models.mark_unloaded(running.model);
            drop(running);
            tracing::info!("local AI unloaded after {}s idle", idle.as_secs());
            return true;
        }
        false
    }

    /// Stops the server now (app exit, model removal, uninstall).
    pub async fn shutdown(&self) {
        if let Some(running) = self.server.lock().await.take() {
            self.models.mark_unloaded(running.model);
        }
    }

    /// Best-effort synchronous stop for exit paths that cannot await.
    pub fn shutdown_blocking(&self) {
        if let Ok(mut guard) = self.server.try_lock()
            && let Some(running) = guard.take()
        {
            self.models.mark_unloaded(running.model);
        }
    }
}

/// [`LlmProvider`] adapter for the Built-In Local AI.
pub struct LocalLlmProvider {
    engine: Arc<LocalLlmEngine>,
    tier: LocalLlmTier,
}

impl LocalLlmProvider {
    pub fn new(engine: Arc<LocalLlmEngine>, tier: LocalLlmTier) -> Self {
        Self { engine, tier }
    }
}

#[async_trait]
impl LlmProvider for LocalLlmProvider {
    fn preset(&self) -> LlmPreset {
        LlmPreset::Local
    }

    async fn complete(&self, request: &LlmRequest) -> Result<LlmResponse, VoiceError> {
        self.engine.complete(self.tier, request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_bind_loopback_and_disable_thinking_without_leaking_token() {
        let args = server_args(Path::new("m.gguf"), 41234, true);
        let joined = args.join(" ");
        assert!(joined.contains("--n-gpu-layers 99"));
        let cpu = server_args(Path::new("m.gguf"), 41234, false).join(" ");
        assert!(cpu.contains("--device none"));
        assert!(cpu.contains("--n-gpu-layers 0"));
        assert!(joined.contains("--host 127.0.0.1"));
        assert!(joined.contains("--port 41234"));
        assert!(joined.contains("--reasoning off"));
        assert!(joined.contains("--reasoning-budget 0"));
        assert!(joined.contains(r#"{"enable_thinking":false}"#));
        assert!(joined.contains("--no-webui"));
        assert!(joined.contains("--offline"));
        assert!(!joined.contains("--api-key"));
    }

    #[test]
    fn token_is_random_256_bit_hex() {
        let a = random_token().expect("token");
        let b = random_token().expect("token");
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
        assert!(free_loopback_port().expect("port") > 0);
    }

    #[test]
    fn resolver_only_accepts_bundled_binary() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(resolve_llama_server_in(dir.path()).is_none());
        let bin = dir.path().join("resources").join("bin");
        std::fs::create_dir_all(&bin).expect("mkdir");
        std::fs::write(bin.join(LLAMA_SERVER_FILENAME), b"stub").expect("write");
        assert_eq!(
            resolve_llama_server_in(dir.path()),
            Some(bin.join(LLAMA_SERVER_FILENAME))
        );
    }

    #[tokio::test]
    async fn engine_is_lazy_and_unavailable_without_model() {
        let dir = tempfile::tempdir().expect("tempdir");
        let models = Arc::new(FileModelManager::new(dir.path().to_path_buf()));
        let engine = LocalLlmEngine::new(Arc::clone(&models));
        assert!(!engine.is_loaded().await);
        assert!(!engine.is_available(LocalLlmTier::Balanced));
        engine.set_idle_ttl(Duration::ZERO);
        assert!(!engine.evict_if_idle().await);
        let req = LlmRequest {
            task: crate::LlmTask::DictationCleanup,
            system_prompt: String::new(),
            user_text: "hi".into(),
        };
        assert!(engine.complete(LocalLlmTier::Fast, &req).await.is_err());
        assert!(!engine.is_loaded().await);
    }

    #[test]
    fn stderr_ring_caps_at_30_lines_and_redacts_secrets() {
        let ring = StderrRing::default();
        for i in 0..40 {
            ring.push_line(&format!("line {i}"));
        }
        ring.push_line(
            "LLAMA_API_KEY=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        );
        let snap = ring.snapshot();
        assert_eq!(snap.len(), STDERR_RING_LINES);
        assert!(snap.last().expect("last").contains("REDACTED"));
        assert!(!ring.joined().contains("0123456789abcdef"));
    }

    #[test]
    fn completion_request_body_avoids_stacked_penalties() {
        let req = LlmRequest {
            task: LlmTask::MeetingNotesSummary,
            system_prompt: "sys".into(),
            user_text: "transcript".into(),
        };
        let body = completion_request_body(&req);
        assert_eq!(body["repeat_penalty"], 1.12);
        assert_eq!(body["repeat_last_n"], 128);
        assert!(body.get("frequency_penalty").is_none());
        assert!(body.get("presence_penalty").is_none());
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
    }
}
