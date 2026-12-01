//! Model Lifecycle Manager: resumable SHA-256 downloads, SQLite-syncable status,
//! and 3-tier RAM residency (`SessionHot`, `OnDemandTtl`, `MeetingOnlyTtl`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use specta::Type;
use tokio::io::AsyncWriteExt;

use crate::manifest::verified_manifest;
use crate::{ModelArtifact, ModelId, ModelSpec, ResidencyTier, VoiceError};

/// Execution Provider priority: CoreML (macOS), DirectML (Windows), CPU fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ExecutionProvider {
    CoreMl,
    DirectMl,
    Cpu,
}

impl ExecutionProvider {
    pub fn preferred_for_host() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::CoreMl
        }
        #[cfg(target_os = "windows")]
        {
            if crate::sherpa_ffi::has_bundled_directml() {
                Self::DirectMl
            } else {
                Self::Cpu
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            Self::Cpu
        }
    }

    pub fn sherpa_provider_name(self) -> &'static str {
        match self {
            Self::CoreMl => "coreml",
            Self::DirectMl => "directml",
            Self::Cpu => "cpu",
        }
    }

    pub fn candidates_for_host() -> &'static [Self] {
        #[cfg(target_os = "macos")]
        {
            &[Self::CoreMl, Self::Cpu]
        }
        #[cfg(target_os = "windows")]
        {
            if crate::sherpa_ffi::has_bundled_directml() {
                &[Self::DirectMl, Self::Cpu]
            } else {
                &[Self::Cpu]
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            &[Self::Cpu]
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct ModelStatus {
    pub id: ModelId,
    pub display_name: String,
    pub tier: ResidencyTier,
    pub installed: bool,
    pub loaded: bool,
    #[specta(type = f64)]
    pub total_bytes: u64,
    #[specta(type = f64)]
    pub downloaded_bytes: u64,
}

#[async_trait]
pub trait ModelLifecycleManager: Send + Sync {
    async fn status(&self, id: ModelId) -> ModelStatus;
    async fn list_all(&self) -> Vec<ModelStatus>;
    async fn ensure_downloaded(&self, id: ModelId) -> Result<PathBuf, VoiceError>;
    async fn delete_model(&self, id: ModelId) -> Result<(), VoiceError>;
    async fn evict_expired_ttl(&self, max_idle: Duration);
}

#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub model_id: ModelId,
    pub artifact: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

pub struct FileModelManager {
    root_dir: PathBuf,
    client: reqwest::Client,
    last_used: Arc<Mutex<HashMap<ModelId, Instant>>>,
    loaded_tiers: Arc<Mutex<HashMap<ModelId, ResidencyTier>>>,
    cancellations: Arc<Mutex<HashMap<ModelId, Arc<AtomicBool>>>>,
}

impl FileModelManager {
    pub fn new(root_dir: PathBuf) -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!("Moustache/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        Self {
            root_dir,
            client,
            last_used: Arc::new(Mutex::new(HashMap::new())),
            loaded_tiers: Arc::new(Mutex::new(HashMap::new())),
            cancellations: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn cancel_download(&self, id: ModelId) {
        let mut map = self.cancellations.lock().unwrap_or_else(|e| e.into_inner());
        let flag = map
            .entry(id)
            .or_insert_with(|| Arc::new(AtomicBool::new(false)));
        flag.store(true, Ordering::SeqCst);
    }

    fn reset_cancel_flag(&self, id: ModelId) -> Arc<AtomicBool> {
        let mut map = self.cancellations.lock().unwrap_or_else(|e| e.into_inner());
        let flag = Arc::new(AtomicBool::new(false));
        map.insert(id, Arc::clone(&flag));
        flag
    }

    pub async fn ensure_downloaded_with_progress<F>(
        &self,
        id: ModelId,
        on_progress: F,
    ) -> Result<PathBuf, VoiceError>
    where
        F: Fn(DownloadProgress) + Send + Sync,
    {
        let spec = Self::spec_for(id).ok_or_else(|| VoiceError::ModelMissing(format!("{id:?}")))?;
        let dir = self.model_dir(id);
        let cancel_flag = self.reset_cancel_flag(id);
        let total_bytes: u64 = spec.artifacts.iter().map(|a| a.size_bytes).sum();
        let mut completed_prefix_bytes = 0u64;

        for art in spec.artifacts {
            if cancel_flag.load(Ordering::SeqCst) {
                return Err(VoiceError::Cancelled(spec.display_name.to_owned()));
            }
            self.download_artifact(
                id,
                spec.display_name,
                &dir,
                art,
                completed_prefix_bytes,
                total_bytes,
                &cancel_flag,
                &on_progress,
            )
            .await?;
            completed_prefix_bytes = completed_prefix_bytes.saturating_add(art.size_bytes);
        }
        on_progress(DownloadProgress {
            model_id: id,
            artifact: spec
                .artifacts
                .last()
                .map(|a| a.filename.to_owned())
                .unwrap_or_default(),
            downloaded_bytes: total_bytes,
            total_bytes,
        });
        Ok(dir)
    }

    pub fn model_dir(&self, id: ModelId) -> PathBuf {
        let folder = match id {
            ModelId::SileroVadV6 => "silero-vad-v6",
            ModelId::SmartTurnV3_2 => "smart-turn-v3.2",
            ModelId::ParakeetTdtV3Int8 => "parakeet-tdt-v3-int8",
            ModelId::WhisperLargeV3TurboInt8 => "whisper-large-v3-turbo-int8",
            ModelId::CampPlusSpeakerId => "campplus-speaker-id",
            ModelId::PyannoteSegmentation3Int8 => "pyannote-segmentation-3-int8",
            ModelId::LocalLlmFast => "local-llm-qwen3.5-0.8b",
            ModelId::LocalLlmBalanced => "local-llm-qwen3.5-2b",
            ModelId::LocalLlmDeep => "local-llm-gemma-4-e2b",
        };
        self.root_dir.join(folder)
    }

    pub fn mark_loaded(&self, id: ModelId, tier: ResidencyTier) {
        self.loaded_tiers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tier);
        self.touch(id);
    }

    pub fn mark_unloaded(&self, id: ModelId) {
        self.loaded_tiers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
    }

    /// Root folder that holds every downloaded model (`app_local_data_dir()/models`).
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    /// Path of the first artifact of `id` when it is fully downloaded.
    pub fn installed_primary_file(&self, id: ModelId) -> Option<PathBuf> {
        let spec = Self::spec_for(id)?;
        let art = spec.artifacts.first()?;
        let path = self.model_dir(id).join(art.filename);
        let meta = std::fs::metadata(&path).ok()?;
        (meta.len() == art.size_bytes).then_some(path)
    }

    pub fn touch(&self, id: ModelId) {
        self.last_used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, Instant::now());
    }

    pub fn spec_for(id: ModelId) -> Option<&'static ModelSpec> {
        verified_manifest().iter().find(|spec| spec.id == id)
    }

    fn inspect_spec(&self, spec: &ModelSpec) -> ModelStatus {
        let dir = self.model_dir(spec.id);
        let total_bytes: u64 = spec.artifacts.iter().map(|a| a.size_bytes).sum();
        let mut downloaded_bytes = 0u64;
        let mut all_present = true;

        for art in spec.artifacts {
            let final_path = dir.join(art.filename);
            let part_path = dir.join(format!("{}.part", art.filename));
            if let Ok(meta) = std::fs::metadata(&final_path)
                && meta.len() == art.size_bytes
            {
                downloaded_bytes += meta.len();
            } else {
                all_present = false;
                if let Ok(meta) = std::fs::metadata(&part_path) {
                    downloaded_bytes += meta.len().min(art.size_bytes);
                }
            }
        }

        let loaded = self
            .loaded_tiers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&spec.id);

        ModelStatus {
            id: spec.id,
            display_name: spec.display_name.to_owned(),
            tier: spec.tier,
            installed: all_present,
            loaded,
            total_bytes,
            downloaded_bytes,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn download_artifact<F>(
        &self,
        model_id: ModelId,
        display_name: &str,
        dir: &Path,
        art: &ModelArtifact,
        completed_prefix_bytes: u64,
        total_bytes: u64,
        cancel_flag: &AtomicBool,
        on_progress: &F,
    ) -> Result<(), VoiceError>
    where
        F: Fn(DownloadProgress) + Send + Sync,
    {
        let final_path = dir.join(art.filename);
        if final_path.exists() && verify_sha256_file(&final_path, art.sha256).is_ok() {
            return Ok(());
        }

        tokio::fs::create_dir_all(dir).await?;
        let part_path = dir.join(format!("{}.part", art.filename));
        let mut downloaded_in_artifact = tokio::fs::metadata(&part_path)
            .await
            .map(|m| m.len())
            .unwrap_or(0);

        let mut req = self.client.get(art.url);
        let appending = downloaded_in_artifact > 0 && downloaded_in_artifact < art.size_bytes;
        if appending {
            req = req.header(
                reqwest::header::RANGE,
                format!("bytes={downloaded_in_artifact}-"),
            );
        } else {
            downloaded_in_artifact = 0;
        }

        let mut resp = req
            .send()
            .await
            .map_err(|e| VoiceError::Provider(format!("download {} failed: {e}", art.filename)))?;

        if !resp.status().is_success() {
            return Err(VoiceError::Provider(format!(
                "download {} returned HTTP {}",
                art.filename,
                resp.status()
            )));
        }

        let should_append = appending && resp.status() == reqwest::StatusCode::PARTIAL_CONTENT;
        if !should_append {
            downloaded_in_artifact = 0;
        }
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(should_append)
            .truncate(!should_append)
            .open(&part_path)
            .await?;

        let mut last_emit = Instant::now() - Duration::from_secs(1);
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| VoiceError::Provider(format!("stream read failed: {e}")))?
        {
            if cancel_flag.load(Ordering::SeqCst) {
                let _ = file.flush().await;
                return Err(VoiceError::Cancelled(display_name.to_owned()));
            }
            file.write_all(&chunk).await?;
            downloaded_in_artifact = downloaded_in_artifact.saturating_add(chunk.len() as u64);
            if last_emit.elapsed() >= Duration::from_millis(80) {
                last_emit = Instant::now();
                on_progress(DownloadProgress {
                    model_id,
                    artifact: art.filename.to_owned(),
                    downloaded_bytes: completed_prefix_bytes
                        .saturating_add(downloaded_in_artifact)
                        .min(total_bytes),
                    total_bytes,
                });
            }
        }
        file.flush().await?;
        drop(file);

        if cancel_flag.load(Ordering::SeqCst) {
            return Err(VoiceError::Cancelled(display_name.to_owned()));
        }

        verify_sha256_file(&part_path, art.sha256)?;
        tokio::fs::rename(&part_path, &final_path).await?;
        Ok(())
    }
}

#[async_trait]
impl ModelLifecycleManager for FileModelManager {
    async fn status(&self, id: ModelId) -> ModelStatus {
        let spec = Self::spec_for(id).expect("all ModelId variants exist in verified_manifest");
        self.inspect_spec(spec)
    }

    async fn list_all(&self) -> Vec<ModelStatus> {
        verified_manifest()
            .iter()
            .map(|spec| self.inspect_spec(spec))
            .collect()
    }

    async fn ensure_downloaded(&self, id: ModelId) -> Result<PathBuf, VoiceError> {
        self.ensure_downloaded_with_progress(id, |_| {}).await
    }

    async fn delete_model(&self, id: ModelId) -> Result<(), VoiceError> {
        self.loaded_tiers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
        self.last_used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
        let dir = self.model_dir(id);
        if dir.exists() {
            tokio::fs::remove_dir_all(&dir).await?;
        }
        Ok(())
    }

    async fn evict_expired_ttl(&self, max_idle: Duration) {
        let now = Instant::now();
        let last_used = self.last_used.lock().unwrap_or_else(|e| e.into_inner());
        let mut loaded = self.loaded_tiers.lock().unwrap_or_else(|e| e.into_inner());
        loaded.retain(|id, tier| {
            if *tier == ResidencyTier::SessionHot {
                return true;
            }
            last_used
                .get(id)
                .is_some_and(|t| now.duration_since(*t) < max_idle)
        });
    }
}

pub fn verify_sha256_file(path: &Path, expected_hex: &str) -> Result<(), VoiceError> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let actual: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    if actual.eq_ignore_ascii_case(expected_hex) {
        Ok(())
    } else {
        Err(VoiceError::ChecksumMismatch {
            artifact: path.display().to_string(),
            expected: expected_hex.to_owned(),
            actual,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn lists_all_verified_models_and_checks_sha256() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mgr = FileModelManager::new(dir.path().to_path_buf());
        let list = mgr.list_all().await;
        assert_eq!(list.len(), ModelId::ALL.len());
        assert!(
            mgr.installed_primary_file(ModelId::LocalLlmBalanced)
                .is_none()
        );
        assert!(list.iter().all(|m| !m.installed && m.total_bytes > 0));

        let sample = dir.path().join("sample.bin");
        std::fs::write(&sample, b"hello").expect("write");
        let ok_hash = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert!(verify_sha256_file(&sample, ok_hash).is_ok());
        assert!(verify_sha256_file(&sample, &"0".repeat(64)).is_err());

        mgr.mark_loaded(ModelId::WhisperLargeV3TurboInt8, ResidencyTier::OnDemandTtl);
        mgr.mark_loaded(ModelId::ParakeetTdtV3Int8, ResidencyTier::SessionHot);
        mgr.evict_expired_ttl(Duration::ZERO).await;
        assert!(!mgr.status(ModelId::WhisperLargeV3TurboInt8).await.loaded);
        assert!(mgr.status(ModelId::ParakeetTdtV3Int8).await.loaded);
    }

    #[tokio::test]
    async fn cancel_download_sets_flag_and_resets_cleanly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mgr = FileModelManager::new(dir.path().to_path_buf());
        let flag = mgr.reset_cancel_flag(ModelId::SileroVadV6);
        assert!(!flag.load(Ordering::SeqCst));
        mgr.cancel_download(ModelId::SileroVadV6);
        assert!(flag.load(Ordering::SeqCst));
        let fresh = mgr.reset_cancel_flag(ModelId::SileroVadV6);
        assert!(!fresh.load(Ordering::SeqCst));
    }
}
