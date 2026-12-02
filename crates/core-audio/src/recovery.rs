//! Continuous disk spill and crash recovery for Caps Lock dictation.
//!
//! While recording in dictation mode, resampled 16 kHz mono audio is streamed
//! incrementally as 16-bit PCM to `recovery/active_dictation.pcm` alongside
//! `recovery/active_dictation.json`. An ONNX Runtime crash, OOM, or power loss
//! never destroys the recorded audio.

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AudioError, TARGET_SAMPLE_RATE};

pub const ACTIVE_PCM_FILENAME: &str = "active_dictation.pcm";
pub const ACTIVE_META_FILENAME: &str = "active_dictation.json";
pub const RECENT_DIR_NAME: &str = "recent";
pub const MAX_RECENT_ITEMS: usize = 5;
pub const MAX_RECENT_AGE_SECS: i64 = 7 * 24 * 3600;
/// Flush buffered 16 kHz PCM samples every ~1 second so at most ~1 s can be lost.
pub const SPILL_FLUSH_SAMPLES: usize = TARGET_SAMPLE_RATE as usize;
/// Keep at most the trailing 12 s of 16 kHz audio in RAM when spilling to disk
/// (covers Smart-Turn's 8 s context window while keeping RAM bounded for long clips).
pub const SPILL_RAM_TAIL_SAMPLES: usize = (TARGET_SAMPLE_RATE as usize) * 12;
/// Minimum unfinalized audio worth surfacing on startup (~300 ms).
const MIN_RECOVERY_BYTES: u64 = (TARGET_SAMPLE_RATE as u64 * 2 * 3) / 10;

/// Metadata written alongside `active_dictation.pcm` during capture.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Type)]
#[serde(rename_all = "camelCase")]
pub struct DictationMeta {
    #[specta(type = f64)]
    pub started_at_unix: i64,
    #[specta(type = f64)]
    pub updated_at_unix: i64,
    #[specta(type = f64)]
    pub duration_ms: i64,
    #[specta(type = f64)]
    pub sample_count: u64,
    pub sample_rate: u32,
    pub language: String,
    pub app_name: String,
    pub bundle_or_exe: String,
    pub mode: String,
}

/// Summary of an unfinalized dictation recording discovered on disk after a crash.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Type)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryRecording {
    pub pcm_path: String,
    #[specta(type = f64)]
    pub started_at_unix: i64,
    #[specta(type = f64)]
    pub duration_ms: i64,
    #[specta(type = f64)]
    pub sample_count: u64,
    pub language: String,
    pub app_name: String,
    pub mode: String,
    #[specta(type = f64)]
    pub size_bytes: u64,
}

/// Configuration for streaming a dictation capture to the recovery directory.
#[derive(Debug, Clone)]
pub struct SpillConfig {
    pub recovery_dir: PathBuf,
    pub language: String,
    pub app_name: String,
    pub bundle_or_exe: String,
    pub mode: String,
}

/// Result returned when stopping a dictation capture handle.
#[derive(Debug, Clone)]
pub struct CaptureStopOutput {
    /// Full 16 kHz samples when not spilled (or when `total_samples <= tail_samples.len()`),
    /// otherwise the trailing ~12 s window captured in RAM.
    pub tail_samples: Vec<f32>,
    pub total_samples: u64,
    pub pcm_path: Option<PathBuf>,
}

impl CaptureStopOutput {
    /// Loads the complete 16 kHz audio stream into memory (reading from the spill
    /// file when the recording exceeded the bounded RAM tail). Prefer chunked
    /// readers like [`for_each_pcm_chunk`] for multi-minute recordings.
    pub fn load_all_f32(&self) -> Result<Vec<f32>, AudioError> {
        if self.total_samples as usize <= self.tail_samples.len() {
            return Ok(self.tail_samples.clone());
        }
        if let Some(ref path) = self.pcm_path {
            return read_all_pcm_f32(path);
        }
        Ok(self.tail_samples.clone())
    }
}

/// Incremental 16 kHz mono PCM16 spill writer used on the audio worker thread.
pub struct PcmSpillWriter {
    pcm_path: PathBuf,
    meta_path: PathBuf,
    writer: BufWriter<File>,
    pending_pcm: Vec<u8>,
    meta: DictationMeta,
}

impl PcmSpillWriter {
    /// Creates a new active dictation spill file, preserving any pre-existing
    /// non-trivial `active_dictation.pcm` by renaming it to `orphaned_<ts>.pcm`.
    pub fn create(cfg: SpillConfig) -> Result<Self, AudioError> {
        fs::create_dir_all(&cfg.recovery_dir)
            .map_err(|e| AudioError::Decode(format!("create recovery dir: {e}")))?;
        preserve_existing_active(&cfg.recovery_dir);

        let pcm_path = cfg.recovery_dir.join(ACTIVE_PCM_FILENAME);
        let meta_path = cfg.recovery_dir.join(ACTIVE_META_FILENAME);
        let file = File::create(&pcm_path)
            .map_err(|e| AudioError::Decode(format!("create active spill pcm: {e}")))?;

        let now = Utc::now().timestamp();
        let meta = DictationMeta {
            started_at_unix: now,
            updated_at_unix: now,
            duration_ms: 0,
            sample_count: 0,
            sample_rate: TARGET_SAMPLE_RATE,
            language: cfg.language,
            app_name: cfg.app_name,
            bundle_or_exe: cfg.bundle_or_exe,
            mode: cfg.mode,
        };
        write_meta_file(&meta_path, &meta);

        Ok(Self {
            pcm_path,
            meta_path,
            writer: BufWriter::with_capacity(SPILL_FLUSH_SAMPLES * 2, file),
            pending_pcm: Vec::with_capacity(SPILL_FLUSH_SAMPLES * 2),
            meta,
        })
    }

    pub fn pcm_path(&self) -> &Path {
        &self.pcm_path
    }

    pub fn total_samples(&self) -> u64 {
        self.meta.sample_count + (self.pending_pcm.len() / 2) as u64
    }

    /// Appends 16 kHz mono `f32` samples and flushes to disk once per second.
    pub fn push_samples(&mut self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        self.pending_pcm.reserve(samples.len() * 2);
        for &s in samples {
            let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            self.pending_pcm.extend_from_slice(&v.to_le_bytes());
        }
        if self.pending_pcm.len() >= SPILL_FLUSH_SAMPLES * 2 {
            let _ = self.flush_chunk();
        }
    }

    /// Flushes all pending PCM bytes to the OS file handle and syncs metadata.
    pub fn flush_chunk(&mut self) -> Result<(), AudioError> {
        if !self.pending_pcm.is_empty() {
            let count = (self.pending_pcm.len() / 2) as u64;
            self.writer
                .write_all(&self.pending_pcm)
                .map_err(|e| AudioError::Decode(format!("write active spill pcm: {e}")))?;
            self.pending_pcm.clear();
            self.meta.sample_count += count;
            self.meta.updated_at_unix = Utc::now().timestamp();
            self.meta.duration_ms =
                ((self.meta.sample_count * 1000) / u64::from(TARGET_SAMPLE_RATE)) as i64;
        }
        self.writer
            .flush()
            .map_err(|e| AudioError::Decode(format!("flush active spill pcm: {e}")))?;
        write_meta_file(&self.meta_path, &self.meta);
        Ok(())
    }

    /// Finalizes the spill file when recording stops cleanly.
    pub fn finish(mut self) -> Result<PathBuf, AudioError> {
        self.flush_chunk()?;
        let file = self
            .writer
            .into_inner()
            .map_err(|e| AudioError::Decode(format!("finish spill writer: {}", e.error())))?;
        let _ = file.sync_all();
        Ok(self.pcm_path)
    }
}

fn preserve_existing_active(recovery_dir: &Path) {
    let pcm = recovery_dir.join(ACTIVE_PCM_FILENAME);
    let meta = recovery_dir.join(ACTIVE_META_FILENAME);
    let size = fs::metadata(&pcm).map(|m| m.len()).unwrap_or(0);
    if size >= MIN_RECOVERY_BYTES {
        let ts = Utc::now().timestamp_millis();
        let orphan_pcm = recovery_dir.join(format!("orphaned_{ts}.pcm"));
        let orphan_meta = recovery_dir.join(format!("orphaned_{ts}.json"));
        let _ = fs::rename(&pcm, &orphan_pcm);
        if meta.exists() {
            let _ = fs::rename(&meta, &orphan_meta);
        }
    } else {
        let _ = fs::remove_file(&pcm);
        let _ = fs::remove_file(&meta);
    }
}

fn write_meta_file(path: &Path, meta: &DictationMeta) {
    if let Ok(json) = serde_json::to_string_pretty(meta) {
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, &json).is_ok() {
            if fs::rename(&tmp, path).is_err() {
                let _ = fs::write(path, &json);
                let _ = fs::remove_file(&tmp);
            }
        } else {
            let _ = fs::write(path, &json);
        }
    }
}

/// Returns matching sidecar `.json` path for a `.pcm` recovery file.
pub fn meta_path_for(pcm_path: &Path) -> PathBuf {
    pcm_path.with_extension("json")
}

/// Inspects `recovery_dir` for the newest unfinalized dictation recording.
pub fn inspect_orphaned_dictation(recovery_dir: &Path) -> Option<RecoveryRecording> {
    if !recovery_dir.exists() {
        return None;
    }
    let mut candidates: Vec<(i64, PathBuf, u64)> = Vec::new();
    let entries = fs::read_dir(recovery_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !path.is_file() || !name.ends_with(".pcm") {
            continue;
        }
        if name != ACTIVE_PCM_FILENAME && !name.starts_with("orphaned_") {
            continue;
        }
        let Ok(file_meta) = entry.metadata() else {
            continue;
        };
        let len = file_meta.len();
        if len < MIN_RECOVERY_BYTES {
            continue;
        }
        let mtime = file_meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        candidates.push((mtime, path, len));
    }

    candidates.sort_by_key(|a| std::cmp::Reverse(a.0));
    let (mtime, pcm_path, size_bytes) = candidates.into_iter().next()?;
    let sample_count = size_bytes / 2;
    let computed_ms = ((sample_count * 1000) / u64::from(TARGET_SAMPLE_RATE)) as i64;
    let sidecar: Option<DictationMeta> = fs::read_to_string(meta_path_for(&pcm_path))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());

    Some(RecoveryRecording {
        pcm_path: pcm_path.to_string_lossy().into_owned(),
        started_at_unix: sidecar.as_ref().map(|m| m.started_at_unix).unwrap_or(mtime),
        duration_ms: computed_ms.max(sidecar.as_ref().map(|m| m.duration_ms).unwrap_or(0)),
        sample_count,
        language: sidecar
            .as_ref()
            .map(|m| m.language.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "auto".to_owned()),
        app_name: sidecar
            .as_ref()
            .map(|m| m.app_name.clone())
            .unwrap_or_default(),
        mode: sidecar
            .as_ref()
            .map(|m| m.mode.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "push_to_talk".to_owned()),
        size_bytes,
    })
}

/// Discards a recovered `.pcm` recording and its companion `.json` metadata.
pub fn discard_recovery_file(pcm_path: &Path) -> Result<(), AudioError> {
    if pcm_path.exists() {
        fs::remove_file(pcm_path)
            .map_err(|e| AudioError::Decode(format!("remove recovery pcm: {e}")))?;
    }
    let meta = meta_path_for(pcm_path);
    if meta.exists() {
        let _ = fs::remove_file(meta);
    }
    Ok(())
}

/// Moves a finalized `.pcm` dictation recording into the rolling 5-item `recovery/recent/`
/// ring buffer after the transcript has been safely committed to SQLite, pruning by count
/// and age.
pub fn archive_to_recent_ring(
    recovery_dir: &Path,
    pcm_path: &Path,
) -> Result<Option<PathBuf>, AudioError> {
    if !pcm_path.exists() {
        return Ok(None);
    }
    let recent_dir = recovery_dir.join(RECENT_DIR_NAME);
    fs::create_dir_all(&recent_dir)
        .map_err(|e| AudioError::Decode(format!("create recent recovery dir: {e}")))?;

    let stamp = Utc::now().timestamp_millis();
    let dst_pcm = recent_dir.join(format!("dictation_{stamp}.pcm"));
    let src_meta = meta_path_for(pcm_path);
    let dst_meta = meta_path_for(&dst_pcm);

    if fs::rename(pcm_path, &dst_pcm).is_err() {
        fs::copy(pcm_path, &dst_pcm)
            .map_err(|e| AudioError::Decode(format!("copy recovery pcm to recent: {e}")))?;
        let _ = fs::remove_file(pcm_path);
    }
    if src_meta.exists() {
        let _ = fs::rename(&src_meta, &dst_meta);
    }

    prune_recent_dir(&recent_dir);
    Ok(Some(dst_pcm))
}

fn prune_recent_dir(recent_dir: &Path) {
    let Ok(entries) = fs::read_dir(recent_dir) else {
        return;
    };
    let now = Utc::now().timestamp();
    let mut items: Vec<(i64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("pcm") {
            continue;
        }
        let mtime = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if now.saturating_sub(mtime) > MAX_RECENT_AGE_SECS {
            let _ = fs::remove_file(&path);
            let _ = fs::remove_file(meta_path_for(&path));
        } else {
            items.push((mtime, path));
        }
    }
    items.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, path) in items.into_iter().skip(MAX_RECENT_ITEMS) {
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(meta_path_for(&path));
    }
}

/// Returns total number of 16-bit samples stored in a PCM spill file.
pub fn pcm_sample_count(pcm_path: &Path) -> Result<u64, AudioError> {
    let len = fs::metadata(pcm_path)
        .map_err(|e| AudioError::Decode(format!("stat pcm {}: {e}", pcm_path.display())))?
        .len();
    Ok(len / 2)
}

/// Reads `[start_sample, start_sample + count)` 16-bit LE samples as `f32`.
pub fn read_pcm_f32_range(
    pcm_path: &Path,
    start_sample: u64,
    count: usize,
) -> Result<Vec<f32>, AudioError> {
    let mut file = File::open(pcm_path)
        .map_err(|e| AudioError::Decode(format!("open pcm {}: {e}", pcm_path.display())))?;
    let total = file
        .metadata()
        .map_err(|e| AudioError::Decode(format!("stat pcm: {e}")))?
        .len()
        / 2;
    if start_sample >= total || count == 0 {
        return Ok(Vec::new());
    }
    let to_read = (total - start_sample).min(count as u64) as usize;
    file.seek(SeekFrom::Start(start_sample * 2))
        .map_err(|e| AudioError::Decode(format!("seek pcm: {e}")))?;
    let mut raw = vec![0u8; to_read * 2];
    file.read_exact(&mut raw)
        .map_err(|e| AudioError::Decode(format!("read pcm: {e}")))?;
    Ok(raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect())
}

/// Reads all 16-bit LE samples from a PCM spill file as normalized `f32`.
pub fn read_all_pcm_f32(pcm_path: &Path) -> Result<Vec<f32>, AudioError> {
    let total = pcm_sample_count(pcm_path)?;
    read_pcm_f32_range(pcm_path, 0, total as usize)
}

/// Streams a PCM16 spill file in fixed-size `f32` chunks without loading the whole file.
pub fn for_each_pcm_chunk(
    pcm_path: &Path,
    chunk_samples: usize,
    mut f: impl FnMut(u64, &[f32]) -> bool,
) -> Result<(), AudioError> {
    let chunk_samples = chunk_samples.max(1);
    let mut reader = BufReader::new(
        File::open(pcm_path)
            .map_err(|e| AudioError::Decode(format!("open pcm {}: {e}", pcm_path.display())))?,
    );
    let mut raw = vec![0u8; chunk_samples * 2];
    let mut samples = Vec::with_capacity(chunk_samples);
    let mut offset: u64 = 0;

    loop {
        let mut filled = 0;
        while filled < raw.len() {
            let n = reader
                .read(&mut raw[filled..])
                .map_err(|e| AudioError::Decode(format!("read pcm chunk: {e}")))?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        let usable = filled - (filled % 2);
        if usable == 0 {
            break;
        }
        samples.clear();
        for b in raw[..usable].as_chunks::<2>().0 {
            samples.push(f32::from(i16::from_le_bytes(*b)) / 32768.0);
        }
        let keep_going = f(offset, &samples);
        offset += samples.len() as u64;
        if !keep_going || filled < raw.len() {
            break;
        }
    }
    Ok(())
}

/// Builds a standard 44-byte RIFF/WAVE header for 16 kHz mono 16-bit PCM.
pub fn encode_wav_header_16k(data_len_bytes: u32) -> [u8; 44] {
    let mut hdr = [0u8; 44];
    hdr[0..4].copy_from_slice(b"RIFF");
    hdr[4..8].copy_from_slice(&36u32.saturating_add(data_len_bytes).to_le_bytes());
    hdr[8..16].copy_from_slice(b"WAVEfmt ");
    hdr[16..20].copy_from_slice(&16u32.to_le_bytes());
    hdr[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    hdr[22..24].copy_from_slice(&1u16.to_le_bytes()); // mono
    hdr[24..28].copy_from_slice(&TARGET_SAMPLE_RATE.to_le_bytes());
    hdr[28..32].copy_from_slice(&(TARGET_SAMPLE_RATE * 2).to_le_bytes());
    hdr[32..34].copy_from_slice(&2u16.to_le_bytes());
    hdr[34..36].copy_from_slice(&16u16.to_le_bytes());
    hdr[36..40].copy_from_slice(b"data");
    hdr[40..44].copy_from_slice(&data_len_bytes.to_le_bytes());
    hdr
}

/// Exports a 16 kHz mono 16-bit `.pcm` recovery file to a playable `.wav` file
/// in bounded memory.
pub fn export_pcm_to_wav(pcm_path: &Path, wav_path: &Path) -> Result<u64, AudioError> {
    let meta = fs::metadata(pcm_path)
        .map_err(|e| AudioError::Decode(format!("stat pcm {}: {e}", pcm_path.display())))?;
    let aligned_len = meta.len() - (meta.len() % 2);
    let data_len_u32 = u32::try_from(aligned_len)
        .map_err(|_| AudioError::Decode("recording exceeds 4 GB WAV limit".to_owned()))?;
    if let Some(parent) = wav_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| AudioError::Decode(format!("create wav parent dir: {e}")))?;
    }

    let mut reader = BufReader::new(
        File::open(pcm_path)
            .map_err(|e| AudioError::Decode(format!("open pcm {}: {e}", pcm_path.display())))?,
    );
    let mut writer = BufWriter::new(
        File::create(wav_path)
            .map_err(|e| AudioError::Decode(format!("create wav {}: {e}", wav_path.display())))?,
    );
    writer
        .write_all(&encode_wav_header_16k(data_len_u32))
        .map_err(|e| AudioError::Decode(format!("write wav header: {e}")))?;

    let mut buf = [0u8; 64 * 1024];
    let mut remaining = aligned_len;
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = reader
            .read(&mut buf[..to_read])
            .map_err(|e| AudioError::Decode(format!("read pcm for wav: {e}")))?;
        if n == 0 {
            break;
        }
        writer
            .write_all(&buf[..n])
            .map_err(|e| AudioError::Decode(format!("write wav payload: {e}")))?;
        remaining -= n as u64;
    }
    writer
        .flush()
        .map_err(|e| AudioError::Decode(format!("flush wav: {e}")))?;
    Ok(aligned_len + 44)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_decode::probe_media;

    #[test]
    fn incremental_spill_survives_interruption_without_flush_drop() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg = SpillConfig {
            recovery_dir: dir.path().to_path_buf(),
            language: "en".into(),
            app_name: "Slack".into(),
            bundle_or_exe: "slack.exe".into(),
            mode: "hands_free".into(),
        };

        let mut writer = PcmSpillWriter::create(cfg).expect("create writer");
        // Write 3 seconds in 500 ms batches -> triggers 3 automatic flushes,
        // then drop WITHOUT calling finish() to simulate sudden crash / SIGKILL.
        let half_sec = vec![0.25f32; TARGET_SAMPLE_RATE as usize / 2];
        for _ in 0..6 {
            writer.push_samples(&half_sec);
        }
        let pcm_path = writer.pcm_path().to_path_buf();
        drop(writer);

        let found = inspect_orphaned_dictation(dir.path()).expect("should detect orphaned pcm");
        assert_eq!(PathBuf::from(&found.pcm_path), pcm_path);
        assert_eq!(found.language, "en");
        assert_eq!(found.app_name, "Slack");
        assert_eq!(found.mode, "hands_free");
        assert_eq!(found.sample_count, u64::from(TARGET_SAMPLE_RATE) * 3);
        assert_eq!(found.duration_ms, 3000);

        let read_back = read_all_pcm_f32(&pcm_path).expect("read_all");
        assert_eq!(read_back.len(), TARGET_SAMPLE_RATE as usize * 3);
        assert!((read_back[0] - 0.25).abs() < 0.001);

        let wav_path = dir.path().join("recovered.wav");
        let wav_bytes = export_pcm_to_wav(&pcm_path, &wav_path).expect("export wav");
        assert_eq!(wav_bytes, 44 + u64::from(TARGET_SAMPLE_RATE) * 3 * 2);

        // Verify symphonia probes the exported WAV as valid 16 kHz mono audio.
        let probed = probe_media(&wav_path).expect("symphonia should probe valid wav");
        assert_eq!(probed.sample_rate, Some(16_000));
        assert_eq!(probed.channels, Some(1));
        assert!(probed.duration_seconds.unwrap_or(0.0) >= 2.9);
    }

    #[test]
    fn recent_ring_buffer_prunes_to_five_items_and_new_capture_preserves_orphan() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Orphaned active file should NOT be destroyed when a new capture starts.
        let mut first = PcmSpillWriter::create(SpillConfig {
            recovery_dir: dir.path().to_path_buf(),
            language: "auto".into(),
            app_name: "Notes".into(),
            bundle_or_exe: "notes".into(),
            mode: "push_to_talk".into(),
        })
        .expect("first");
        first.push_samples(&vec![0.1f32; TARGET_SAMPLE_RATE as usize]);
        first.flush_chunk().expect("flush");
        drop(first);

        let mut second = PcmSpillWriter::create(SpillConfig {
            recovery_dir: dir.path().to_path_buf(),
            language: "nl".into(),
            app_name: "Mail".into(),
            bundle_or_exe: "mail".into(),
            mode: "push_to_talk".into(),
        })
        .expect("second");
        second.push_samples(&vec![0.2f32; TARGET_SAMPLE_RATE as usize]);
        let second_pcm = second.finish().expect("finish");

        // Second finished cleanly -> moved to recent; orphaned first must still be discoverable!
        archive_to_recent_ring(dir.path(), &second_pcm).expect("archive");
        let orphan = inspect_orphaned_dictation(dir.path()).expect("preserved orphan");
        assert_eq!(orphan.app_name, "Notes");

        // Archive 6 more into recent -> ring stays bounded to MAX_RECENT_ITEMS (5).
        for i in 0..6 {
            let p = dir.path().join(format!("temp_{i}.pcm"));
            fs::write(&p, vec![0u8; 32000]).expect("write");
            archive_to_recent_ring(dir.path(), &p).expect("archive");
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        let count = fs::read_dir(dir.path().join(RECENT_DIR_NAME))
            .expect("read recent")
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("pcm"))
            .count();
        assert_eq!(count, MAX_RECENT_ITEMS);
    }

    #[test]
    fn truncated_odd_byte_pcm_safely_trims_and_exports_valid_wav() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pcm = dir.path().join("active_dictation.pcm");
        // Write 16,000 samples (32,000 bytes) + 1 trailing truncated odd byte = 32,001 bytes.
        let mut raw = vec![0u8; (TARGET_SAMPLE_RATE as usize) * 2 + 1];
        for (i, b) in raw.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let s = ((i % 100) as i16) * 100;
            b.copy_from_slice(&s.to_le_bytes());
        }
        fs::write(&pcm, &raw).expect("write odd pcm");

        let mut seen = 0u64;
        for_each_pcm_chunk(&pcm, 4096, |_, samples| {
            seen += samples.len() as u64;
            true
        })
        .expect("for_each_pcm_chunk handles odd byte");
        assert_eq!(seen, u64::from(TARGET_SAMPLE_RATE));

        let wav = dir.path().join("trimmed.wav");
        let written = export_pcm_to_wav(&pcm, &wav).expect("export_pcm_to_wav trims odd byte");
        assert_eq!(written, 44 + u64::from(TARGET_SAMPLE_RATE) * 2);
        let found = inspect_orphaned_dictation(dir.path()).expect("inspects active_dictation.pcm");
        assert_eq!(found.sample_count, u64::from(TARGET_SAMPLE_RATE));
    }
}
