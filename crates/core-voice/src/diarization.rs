//! Meeting diarization and voiceprints through the `sherpa-onnx` v2.0.3 C-API:
//!
//! - [`SpeakerEmbeddingExtractor`]: 3D-Speaker CAM++ voiceprint embeddings.
//! - [`OfflineDiarizer`]: Pyannote Segmentation 3.0 + CAM++ + sherpa-onnx fast
//!   clustering.
//! - [`MeetingModels`]: lazy loading of both models with the `MeetingOnlyTtl`
//!   residency tier, plus an optional VBx refinement pass ([`crate::vbx`]).
//!
//! The `#[repr(C)]` structs mirror `sherpa-onnx/c-api/c-api.h` at tag `v2.0.3`
//! (commit `38016c6e0622e90bf417c35e8b47e0eb805af417`) field by field. The
//! unit tests check sizes and offsets on 64-bit targets against values that a
//! C compiler produced from that header.

#![allow(non_camel_case_types, non_snake_case)]

use std::ffi::{CString, c_char, c_float};
use std::path::Path;
use std::sync::{Arc, Mutex};

use libloading::{Library, Symbol};
use serde::{Deserialize, Serialize};

use crate::lifecycle::FileModelManager;
use crate::sherpa_ffi::{
    cstr, default_library_name, open_library_isolated, recommended_cpu_threads,
    resolve_runtime_library, validate_model_file,
};
use crate::vbx::{VbxParams, vbx_refine};
use crate::{ModelId, ResidencyTier, VoiceError};

const SAMPLE_RATE: i32 = 16_000;
const PROVIDER: &str = "cpu";
/// Merge same-speaker gaps shorter than 1.5 s so fragmented turns consolidate.
pub const DIARIZATION_MERGE_GAP_S: f32 = 1.5;
/// Absorb single-occurrence phantom speaker bursts shorter than 1.5 s.
pub const PHANTOM_SPEAKER_MAX_S: f32 = 1.5;

// ---------------------------------------------------------------------------
// C ABI (sherpa-onnx v2.0.3 c-api.h)
// ---------------------------------------------------------------------------

/// Opaque `SherpaOnnxOnlineStream` (also used by the embedding extractor).
#[repr(C)]
pub struct SherpaOnnxOnlineStream {
    _unused: [u8; 0],
}

#[repr(C)]
pub struct SherpaOnnxSpeakerEmbeddingExtractor {
    _unused: [u8; 0],
}

#[repr(C)]
pub struct SherpaOnnxOfflineSpeakerDiarization {
    _unused: [u8; 0],
}

#[repr(C)]
pub struct SherpaOnnxOfflineSpeakerDiarizationResult {
    _unused: [u8; 0],
}

#[repr(C)]
pub struct SherpaOnnxSpeakerEmbeddingExtractorConfig {
    pub model: *const c_char,
    pub num_threads: i32,
    pub debug: i32,
    pub provider: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineSpeakerSegmentationPyannoteModelConfig {
    pub model: *const c_char,
    /// `(0, 1]`; `0` selects the default `0.1`.
    pub window_shift_ratio: f32,
}

#[repr(C)]
pub struct SherpaOnnxOfflineSpeakerSegmentationModelConfig {
    pub pyannote: SherpaOnnxOfflineSpeakerSegmentationPyannoteModelConfig,
    pub num_threads: i32,
    pub debug: i32,
    pub provider: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxFastClusteringConfig {
    /// `> 0`: known number of speakers (threshold ignored).
    pub num_clusters: i32,
    pub threshold: f32,
    pub compute_confidence: i32,
}

#[repr(C)]
pub struct SherpaOnnxOfflineSpeakerDiarizationConfig {
    pub segmentation: SherpaOnnxOfflineSpeakerSegmentationModelConfig,
    pub embedding: SherpaOnnxSpeakerEmbeddingExtractorConfig,
    pub clustering: SherpaOnnxFastClusteringConfig,
    pub min_duration_on: f32,
    pub min_duration_off: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct SherpaOnnxOfflineSpeakerDiarizationSegment {
    pub start: f32,
    pub end: f32,
    pub speaker: i32,
    pub confidence: f32,
}

type FnCreateExtractor = unsafe extern "C" fn(
    *const SherpaOnnxSpeakerEmbeddingExtractorConfig,
) -> *const SherpaOnnxSpeakerEmbeddingExtractor;
type FnDestroyExtractor = unsafe extern "C" fn(*const SherpaOnnxSpeakerEmbeddingExtractor);
type FnExtractorDim = unsafe extern "C" fn(*const SherpaOnnxSpeakerEmbeddingExtractor) -> i32;
type FnExtractorCreateStream = unsafe extern "C" fn(
    *const SherpaOnnxSpeakerEmbeddingExtractor,
) -> *const SherpaOnnxOnlineStream;
type FnExtractorIsReady = unsafe extern "C" fn(
    *const SherpaOnnxSpeakerEmbeddingExtractor,
    *const SherpaOnnxOnlineStream,
) -> i32;
type FnExtractorCompute = unsafe extern "C" fn(
    *const SherpaOnnxSpeakerEmbeddingExtractor,
    *const SherpaOnnxOnlineStream,
) -> *const c_float;
type FnExtractorDestroyEmbedding = unsafe extern "C" fn(*const c_float);
type FnOnlineStreamAcceptWaveform =
    unsafe extern "C" fn(*const SherpaOnnxOnlineStream, i32, *const c_float, i32);
type FnOnlineStreamInputFinished = unsafe extern "C" fn(*const SherpaOnnxOnlineStream);
type FnDestroyOnlineStream = unsafe extern "C" fn(*const SherpaOnnxOnlineStream);

type FnCreateDiarization = unsafe extern "C" fn(
    *const SherpaOnnxOfflineSpeakerDiarizationConfig,
) -> *const SherpaOnnxOfflineSpeakerDiarization;
type FnDestroyDiarization = unsafe extern "C" fn(*const SherpaOnnxOfflineSpeakerDiarization);
type FnDiarizationGetSampleRate =
    unsafe extern "C" fn(*const SherpaOnnxOfflineSpeakerDiarization) -> i32;
type FnDiarizationSetConfig = unsafe extern "C" fn(
    *const SherpaOnnxOfflineSpeakerDiarization,
    *const SherpaOnnxOfflineSpeakerDiarizationConfig,
);
type FnDiarizationProcess =
    unsafe extern "C" fn(
        *const SherpaOnnxOfflineSpeakerDiarization,
        *const c_float,
        i32,
    ) -> *const SherpaOnnxOfflineSpeakerDiarizationResult;
type FnResultGetNumSegments =
    unsafe extern "C" fn(*const SherpaOnnxOfflineSpeakerDiarizationResult) -> i32;
type FnResultSortByStartTime =
    unsafe extern "C" fn(
        *const SherpaOnnxOfflineSpeakerDiarizationResult,
    ) -> *const SherpaOnnxOfflineSpeakerDiarizationSegment;
type FnDestroySegment = unsafe extern "C" fn(*const SherpaOnnxOfflineSpeakerDiarizationSegment);
type FnDestroyResult = unsafe extern "C" fn(*const SherpaOnnxOfflineSpeakerDiarizationResult);

fn sym<T: Copy>(lib: &Library, name: &[u8]) -> Result<T, VoiceError> {
    // Safety: the caller pairs `T` with the C prototype of `name` from the
    // v2.0.3 header; the symbol stays valid while `lib` is alive and every
    // wrapper keeps `lib` alive for as long as it holds the function pointer.
    unsafe {
        let s: Symbol<T> = lib
            .get(name)
            .map_err(|e| VoiceError::Inference(e.to_string()))?;
        Ok(*s)
    }
}

fn provider_cstring() -> CString {
    CString::new(PROVIDER).unwrap_or_default()
}

struct OnlineStreamGuard {
    ptr: *const SherpaOnnxOnlineStream,
    destroy: FnDestroyOnlineStream,
}

impl Drop for OnlineStreamGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.destroy)(self.ptr) };
        }
    }
}

struct EmbeddingGuard {
    ptr: *const c_float,
    destroy: FnExtractorDestroyEmbedding,
}

impl Drop for EmbeddingGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.destroy)(self.ptr) };
        }
    }
}

struct DiarizationSegmentGuard {
    ptr: *const SherpaOnnxOfflineSpeakerDiarizationSegment,
    destroy: FnDestroySegment,
}

impl Drop for DiarizationSegmentGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.destroy)(self.ptr) };
        }
    }
}

struct DiarizationResultGuard {
    ptr: *const SherpaOnnxOfflineSpeakerDiarizationResult,
    destroy: FnDestroyResult,
}

impl Drop for DiarizationResultGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.destroy)(self.ptr) };
        }
    }
}

// ---------------------------------------------------------------------------
// Speaker embedding extractor (CAM++)
// ---------------------------------------------------------------------------

/// CAM++ speaker embedding extractor (`SherpaOnnxCreateSpeakerEmbeddingExtractor`).
pub struct SpeakerEmbeddingExtractor {
    handle: *const SherpaOnnxSpeakerEmbeddingExtractor,
    dim: usize,
    destroy: FnDestroyExtractor,
    create_stream: FnExtractorCreateStream,
    is_ready: FnExtractorIsReady,
    compute: FnExtractorCompute,
    destroy_embedding: FnExtractorDestroyEmbedding,
    accept_waveform: FnOnlineStreamAcceptWaveform,
    input_finished: FnOnlineStreamInputFinished,
    destroy_stream: FnDestroyOnlineStream,
    /// Serialises calls into the C handle.
    call_lock: Mutex<()>,
    // Declared last so it is dropped after `handle` is destroyed in `Drop`.
    _lib: Library,
}

// Safety: the handle is only used through `&self` methods that hold
// `call_lock`, and the function pointers point into `_lib`, which lives as long
// as `self`.
unsafe impl Send for SpeakerEmbeddingExtractor {}
unsafe impl Sync for SpeakerEmbeddingExtractor {}

impl Drop for SpeakerEmbeddingExtractor {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.destroy)(self.handle) };
        }
    }
}

impl SpeakerEmbeddingExtractor {
    /// Opens the CAM++ model with the bundled sherpa-onnx C-API library.
    pub fn open(model_path: &Path) -> Result<Self, VoiceError> {
        let lib_path = resolve_runtime_library(default_library_name());
        Self::open_from(&lib_path, model_path)
    }

    pub fn open_from(lib_path: &Path, model_path: &Path) -> Result<Self, VoiceError> {
        validate_model_file(model_path, "3D-Speaker CAM++")?;
        let lib = open_library_isolated(lib_path)?;
        let create: FnCreateExtractor = sym(&lib, b"SherpaOnnxCreateSpeakerEmbeddingExtractor\0")?;
        let destroy: FnDestroyExtractor =
            sym(&lib, b"SherpaOnnxDestroySpeakerEmbeddingExtractor\0")?;
        let dim_fn: FnExtractorDim = sym(&lib, b"SherpaOnnxSpeakerEmbeddingExtractorDim\0")?;
        let create_stream: FnExtractorCreateStream =
            sym(&lib, b"SherpaOnnxSpeakerEmbeddingExtractorCreateStream\0")?;
        let is_ready: FnExtractorIsReady =
            sym(&lib, b"SherpaOnnxSpeakerEmbeddingExtractorIsReady\0")?;
        let compute: FnExtractorCompute = sym(
            &lib,
            b"SherpaOnnxSpeakerEmbeddingExtractorComputeEmbedding\0",
        )?;
        let destroy_embedding: FnExtractorDestroyEmbedding = sym(
            &lib,
            b"SherpaOnnxSpeakerEmbeddingExtractorDestroyEmbedding\0",
        )?;
        let accept_waveform: FnOnlineStreamAcceptWaveform =
            sym(&lib, b"SherpaOnnxOnlineStreamAcceptWaveform\0")?;
        let input_finished: FnOnlineStreamInputFinished =
            sym(&lib, b"SherpaOnnxOnlineStreamInputFinished\0")?;
        let destroy_stream: FnDestroyOnlineStream = sym(&lib, b"SherpaOnnxDestroyOnlineStream\0")?;

        let model_c = cstr(model_path)?;
        let prov_c = provider_cstring();
        let threads = recommended_cpu_threads().min(2);
        let cfg = SherpaOnnxSpeakerEmbeddingExtractorConfig {
            model: model_c.as_ptr(),
            num_threads: threads,
            debug: 0,
            provider: prov_c.as_ptr(),
        };
        tracing::info!(
            threads,
            model = %model_path.display(),
            "sherpa-onnx: creating CAM++ speaker embedding extractor"
        );
        let handle = unsafe { create(&cfg) };
        if handle.is_null() {
            return Err(VoiceError::Inference(format!(
                "SherpaOnnxCreateSpeakerEmbeddingExtractor returned NULL for {}",
                model_path.display()
            )));
        }
        let raw_dim = unsafe { dim_fn(handle) };
        if raw_dim <= 0 {
            unsafe { destroy(handle) };
            return Err(VoiceError::Inference(format!(
                "speaker embedding extractor reported invalid dim {raw_dim}"
            )));
        }
        Ok(Self {
            handle,
            dim: raw_dim as usize,
            destroy,
            create_stream,
            is_ready,
            compute,
            destroy_embedding,
            accept_waveform,
            input_finished,
            destroy_stream,
            call_lock: Mutex::new(()),
            _lib: lib,
        })
    }

    /// Embedding dimension reported by the model.
    pub fn dim(&self) -> usize {
        self.dim
    }

    /// Computes an L2-normalised voiceprint for mono 16 kHz audio.
    /// Returns `Ok(None)` when the audio is too short for the extractor.
    pub fn embed(&self, samples_16k: &[f32]) -> Result<Option<Vec<f32>>, VoiceError> {
        if samples_16k.is_empty() {
            return Ok(None);
        }
        let n = i32::try_from(samples_16k.len())
            .map_err(|_| VoiceError::Inference("audio too long for one embedding".into()))?;
        let _guard = self.call_lock.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let stream = OnlineStreamGuard {
                ptr: (self.create_stream)(self.handle),
                destroy: self.destroy_stream,
            };
            if stream.ptr.is_null() {
                return Err(VoiceError::Inference(
                    "SherpaOnnxSpeakerEmbeddingExtractorCreateStream returned NULL".into(),
                ));
            }
            (self.accept_waveform)(stream.ptr, SAMPLE_RATE, samples_16k.as_ptr(), n);
            (self.input_finished)(stream.ptr);
            if (self.is_ready)(self.handle, stream.ptr) == 0 {
                return Ok(None);
            }
            let emb = EmbeddingGuard {
                ptr: (self.compute)(self.handle, stream.ptr),
                destroy: self.destroy_embedding,
            };
            if emb.ptr.is_null() {
                return Err(VoiceError::Inference(
                    "SherpaOnnxSpeakerEmbeddingExtractorComputeEmbedding returned NULL".into(),
                ));
            }
            let raw = std::slice::from_raw_parts(emb.ptr, self.dim).to_vec();
            l2_normalize(raw).map(Some)
        }
    }
}

fn l2_normalize(mut v: Vec<f32>) -> Result<Vec<f32>, VoiceError> {
    let norm = v
        .iter()
        .map(|x| f64::from(*x) * f64::from(*x))
        .sum::<f64>()
        .sqrt();
    if norm <= 0.0 || !norm.is_finite() {
        return Err(VoiceError::Inference(
            "speaker embedding has zero or non-finite norm".into(),
        ));
    }
    for x in &mut v {
        *x = (f64::from(*x) / norm) as f32;
    }
    Ok(v)
}

// ---------------------------------------------------------------------------
// Offline diarizer (Pyannote Segmentation 3.0 + CAM++ + fast clustering)
// ---------------------------------------------------------------------------

/// One speaker turn of a diarization result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiarizationTurn {
    pub start_s: f32,
    pub end_s: f32,
    pub speaker: i32,
}

/// Default fast-clustering distance threshold. Same value as the upstream
/// sherpa-onnx v2.0.3 example `python-api-examples/offline-speaker-diarization.py`.
/// A smaller value gives more speakers; a larger value gives fewer speakers.
pub const DEFAULT_CLUSTER_THRESHOLD: f32 = 0.5;

/// Offline speaker diarization (`SherpaOnnxCreateOfflineSpeakerDiarization`).
pub struct OfflineDiarizer {
    handle: *const SherpaOnnxOfflineSpeakerDiarization,
    destroy: FnDestroyDiarization,
    set_config: FnDiarizationSetConfig,
    process_fn: FnDiarizationProcess,
    num_segments: FnResultGetNumSegments,
    sort_by_start: FnResultSortByStartTime,
    destroy_segment: FnDestroySegment,
    destroy_result: FnDestroyResult,
    call_lock: Mutex<()>,
    _lib: Library,
}

// Safety: see `SpeakerEmbeddingExtractor`; every C call holds `call_lock`.
unsafe impl Send for OfflineDiarizer {}
unsafe impl Sync for OfflineDiarizer {}

impl Drop for OfflineDiarizer {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.destroy)(self.handle) };
        }
    }
}

fn clustering_config(
    num_speakers: Option<i32>,
    cluster_threshold: f32,
) -> SherpaOnnxFastClusteringConfig {
    SherpaOnnxFastClusteringConfig {
        num_clusters: num_speakers.filter(|n| *n > 0).unwrap_or(-1),
        threshold: cluster_threshold,
        compute_confidence: 0,
    }
}

impl OfflineDiarizer {
    /// Opens the diarization pipeline. `num_speakers = Some(n)` with `n > 0`
    /// fixes the number of speakers; otherwise `cluster_threshold` is used.
    pub fn open(
        segmentation_model: &Path,
        embedding_model: &Path,
        num_speakers: Option<i32>,
        cluster_threshold: f32,
    ) -> Result<Self, VoiceError> {
        let lib_path = resolve_runtime_library(default_library_name());
        Self::open_from(
            &lib_path,
            segmentation_model,
            embedding_model,
            num_speakers,
            cluster_threshold,
        )
    }

    pub fn open_from(
        lib_path: &Path,
        segmentation_model: &Path,
        embedding_model: &Path,
        num_speakers: Option<i32>,
        cluster_threshold: f32,
    ) -> Result<Self, VoiceError> {
        validate_model_file(segmentation_model, "Pyannote Segmentation 3.0")?;
        validate_model_file(embedding_model, "3D-Speaker CAM++")?;
        let lib = open_library_isolated(lib_path)?;
        let create: FnCreateDiarization =
            sym(&lib, b"SherpaOnnxCreateOfflineSpeakerDiarization\0")?;
        let destroy: FnDestroyDiarization =
            sym(&lib, b"SherpaOnnxDestroyOfflineSpeakerDiarization\0")?;
        let get_sample_rate: FnDiarizationGetSampleRate =
            sym(&lib, b"SherpaOnnxOfflineSpeakerDiarizationGetSampleRate\0")?;
        let set_config: FnDiarizationSetConfig =
            sym(&lib, b"SherpaOnnxOfflineSpeakerDiarizationSetConfig\0")?;
        let process_fn: FnDiarizationProcess =
            sym(&lib, b"SherpaOnnxOfflineSpeakerDiarizationProcess\0")?;
        let num_segments: FnResultGetNumSegments = sym(
            &lib,
            b"SherpaOnnxOfflineSpeakerDiarizationResultGetNumSegments\0",
        )?;
        let sort_by_start: FnResultSortByStartTime = sym(
            &lib,
            b"SherpaOnnxOfflineSpeakerDiarizationResultSortByStartTime\0",
        )?;
        let destroy_segment: FnDestroySegment =
            sym(&lib, b"SherpaOnnxOfflineSpeakerDiarizationDestroySegment\0")?;
        let destroy_result: FnDestroyResult =
            sym(&lib, b"SherpaOnnxOfflineSpeakerDiarizationDestroyResult\0")?;

        let seg_c = cstr(segmentation_model)?;
        let emb_c = cstr(embedding_model)?;
        let prov_c = provider_cstring();
        let threads = recommended_cpu_threads();
        let cfg = SherpaOnnxOfflineSpeakerDiarizationConfig {
            segmentation: SherpaOnnxOfflineSpeakerSegmentationModelConfig {
                pyannote: SherpaOnnxOfflineSpeakerSegmentationPyannoteModelConfig {
                    model: seg_c.as_ptr(),
                    window_shift_ratio: 0.0, // upstream default 0.1
                },
                num_threads: threads,
                debug: 0,
                provider: prov_c.as_ptr(),
            },
            embedding: SherpaOnnxSpeakerEmbeddingExtractorConfig {
                model: emb_c.as_ptr(),
                num_threads: threads,
                debug: 0,
                provider: prov_c.as_ptr(),
            },
            clustering: clustering_config(num_speakers, cluster_threshold),
            min_duration_on: 0.25,
            min_duration_off: 0.3,
        };
        tracing::info!(
            threads,
            threshold = cluster_threshold,
            "sherpa-onnx: creating OfflineDiarizer"
        );
        let handle = unsafe { create(&cfg) };
        if handle.is_null() {
            return Err(VoiceError::Inference(
                "SherpaOnnxCreateOfflineSpeakerDiarization returned NULL".into(),
            ));
        }
        let sr = unsafe { get_sample_rate(handle) };
        if sr != SAMPLE_RATE {
            unsafe { destroy(handle) };
            return Err(VoiceError::Inference(format!(
                "diarizer expects {sr} Hz audio, Moustache supplies {SAMPLE_RATE} Hz"
            )));
        }
        Ok(Self {
            handle,
            destroy,
            set_config,
            process_fn,
            num_segments,
            sort_by_start,
            destroy_segment,
            destroy_result,
            call_lock: Mutex::new(()),
            _lib: lib,
        })
    }

    /// Changes the clustering settings of the loaded pipeline
    /// (`SherpaOnnxOfflineSpeakerDiarizationSetConfig`, only `clustering` is read).
    pub fn set_clustering(&self, num_speakers: Option<i32>, cluster_threshold: f32) {
        let _guard = self.call_lock.lock().unwrap_or_else(|e| e.into_inner());
        // Safety: an all-zero config is valid C (null pointers, zero numbers);
        // upstream reads only `clustering` in SetConfig.
        let mut cfg: SherpaOnnxOfflineSpeakerDiarizationConfig = unsafe { std::mem::zeroed() };
        cfg.clustering = clustering_config(num_speakers, cluster_threshold);
        unsafe { (self.set_config)(self.handle, &cfg) };
    }

    /// Diarizes mono 16 kHz audio. Turns are sorted by start time.
    pub fn process(&self, samples_16k: &[f32]) -> Result<Vec<DiarizationTurn>, VoiceError> {
        if samples_16k.is_empty() {
            return Ok(Vec::new());
        }
        let n = i32::try_from(samples_16k.len())
            .map_err(|_| VoiceError::Inference("audio too long for diarization".into()))?;
        let _guard = self.call_lock.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let result = DiarizationResultGuard {
                ptr: (self.process_fn)(self.handle, samples_16k.as_ptr(), n),
                destroy: self.destroy_result,
            };
            if result.ptr.is_null() {
                return Err(VoiceError::Inference(
                    "SherpaOnnxOfflineSpeakerDiarizationProcess returned NULL".into(),
                ));
            }
            let count = (self.num_segments)(result.ptr);
            let mut turns = Vec::new();
            if count > 0 {
                let segs = DiarizationSegmentGuard {
                    ptr: (self.sort_by_start)(result.ptr),
                    destroy: self.destroy_segment,
                };
                if !segs.ptr.is_null() {
                    turns = std::slice::from_raw_parts(segs.ptr, count as usize)
                        .iter()
                        .map(|s| DiarizationTurn {
                            start_s: s.start,
                            end_s: s.end,
                            speaker: s.speaker,
                        })
                        .collect();
                }
            }
            Ok(turns)
        }
    }
}

// ---------------------------------------------------------------------------
// VBx glue: windows inside turns, embeddings, refinement
// ---------------------------------------------------------------------------

/// One embedding window inside a diarization turn.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddingWindow {
    pub turn_index: usize,
    pub start_s: f32,
    pub end_s: f32,
}

/// Splits each turn into windows of `win_s` seconds with a `hop_s` hop. A turn
/// shorter than `win_s` gets one window that covers the whole turn.
pub fn plan_embedding_windows(
    turns: &[DiarizationTurn],
    win_s: f32,
    hop_s: f32,
) -> Vec<EmbeddingWindow> {
    let mut out = Vec::new();
    if win_s.is_nan() || hop_s.is_nan() || win_s <= 0.0 || hop_s <= 0.0 {
        return out;
    }
    for (turn_index, t) in turns.iter().enumerate() {
        let len = t.end_s - t.start_s;
        if len.is_nan() || len <= 0.0 {
            continue;
        }
        if len <= win_s {
            out.push(EmbeddingWindow {
                turn_index,
                start_s: t.start_s,
                end_s: t.end_s,
            });
            continue;
        }
        let mut start = t.start_s;
        loop {
            let end = start + win_s;
            if end >= t.end_s {
                // Last window: align to the end of the turn.
                out.push(EmbeddingWindow {
                    turn_index,
                    start_s: (t.end_s - win_s).max(t.start_s),
                    end_s: t.end_s,
                });
                break;
            }
            out.push(EmbeddingWindow {
                turn_index,
                start_s: start,
                end_s: end,
            });
            start += hop_s;
        }
    }
    out
}

/// Gives each turn the majority refined label of its windows. Turns without a
/// window keep their label. Ties keep the original label when it is among the
/// tied labels, else the smallest one.
pub fn relabel_turns(
    turns: &[DiarizationTurn],
    windows: &[EmbeddingWindow],
    refined: &[i32],
) -> Vec<DiarizationTurn> {
    let mut votes: Vec<std::collections::BTreeMap<i32, usize>> =
        vec![Default::default(); turns.len()];
    for (w, label) in windows.iter().zip(refined) {
        if let Some(v) = votes.get_mut(w.turn_index) {
            *v.entry(*label).or_insert(0) += 1;
        }
    }
    turns
        .iter()
        .zip(votes)
        .map(|(t, v)| {
            let max = v.values().copied().max().unwrap_or(0);
            let keep = max == 0 || v.get(&t.speaker) == Some(&max);
            let speaker = if keep {
                t.speaker
            } else {
                v.iter()
                    .find(|(_, c)| **c == max)
                    .map_or(t.speaker, |(l, _)| *l)
            };
            DiarizationTurn {
                speaker,
                ..t.clone()
            }
        })
        .collect()
}

/// Window length and hop for VBx embeddings (1.5 s windows, 0.75 s hop).
pub const VBX_WINDOW_S: f32 = 1.5;
pub const VBX_HOP_S: f32 = 0.75;

/// Refines sherpa-onnx turns with VBx: embeds 1.5 s windows (0.75 s hop) inside
/// each turn, runs [`vbx_refine`] with the turn labels as the initial
/// assignment, and gives each turn the majority refined label. Windows too
/// short for the extractor are skipped.
pub fn refine_turns_with_vbx(
    extractor: &SpeakerEmbeddingExtractor,
    samples_16k: &[f32],
    turns: &[DiarizationTurn],
    params: &VbxParams,
) -> Result<Vec<DiarizationTurn>, VoiceError> {
    if turns.iter().any(|t| t.speaker < 0) {
        return Ok(turns.to_vec());
    }
    let planned = plan_embedding_windows(turns, VBX_WINDOW_S, VBX_HOP_S);
    let mut windows = Vec::with_capacity(planned.len());
    let mut embeddings = Vec::with_capacity(planned.len());
    let mut initial = Vec::with_capacity(planned.len());
    let sr = SAMPLE_RATE as f32;
    for w in planned {
        let a = ((w.start_s * sr).max(0.0) as usize).min(samples_16k.len());
        let b = ((w.end_s * sr).max(0.0) as usize).min(samples_16k.len());
        if b <= a {
            continue;
        }
        if let Some(e) = extractor.embed(&samples_16k[a..b])? {
            initial.push(turns[w.turn_index].speaker as usize);
            embeddings.push(e);
            windows.push(w);
        }
    }
    let refined: Vec<i32> = vbx_refine(&embeddings, &initial, params)
        .into_iter()
        .map(|l| l as i32)
        .collect();
    Ok(relabel_turns(turns, &windows, &refined))
}

// ---------------------------------------------------------------------------
// Lifecycle
// ---------------------------------------------------------------------------

/// Options for [`MeetingModels::diarize`].
#[derive(Debug, Clone, PartialEq)]
pub struct DiarizeOptions {
    /// Known number of speakers (`> 0`), or `None` to use the threshold.
    pub num_speakers: Option<i32>,
    pub cluster_threshold: f32,
    /// Run the VBx refinement pass after sherpa-onnx clustering.
    pub vbx: Option<VbxParams>,
}

impl Default for DiarizeOptions {
    fn default() -> Self {
        Self {
            num_speakers: None,
            cluster_threshold: DEFAULT_CLUSTER_THRESHOLD,
            // Use sherpa-onnx v2.0.3's calibrated native fast cosine clustering
            // rather than an uncalibrated identity-PLDA VBx matrix.
            vbx: None,
        }
    }
}

const PACK_MISSING: &str = "Meeting Notes Pack is not downloaded";

/// Lazily loaded meeting models (CAM++ and Pyannote Segmentation 3.0) with the
/// `MeetingOnlyTtl` residency tier.
pub struct MeetingModels {
    models: Arc<FileModelManager>,
    extractor: tokio::sync::Mutex<Option<Arc<SpeakerEmbeddingExtractor>>>,
    diarizer: tokio::sync::Mutex<Option<Arc<OfflineDiarizer>>>,
}

impl MeetingModels {
    pub fn new(models: Arc<FileModelManager>) -> Self {
        Self {
            models,
            extractor: tokio::sync::Mutex::new(None),
            diarizer: tokio::sync::Mutex::new(None),
        }
    }

    /// `true` when both model files of the Meeting Notes Pack are on disk.
    pub fn is_installed(&self) -> bool {
        self.models
            .installed_primary_file(ModelId::CampPlusSpeakerId)
            .is_some()
            && self
                .models
                .installed_primary_file(ModelId::PyannoteSegmentation3Int8)
                .is_some()
    }

    fn model_file(&self, id: ModelId, label: &str) -> Result<std::path::PathBuf, VoiceError> {
        self.models
            .installed_primary_file(id)
            .ok_or_else(|| VoiceError::ModelMissing(format!("{PACK_MISSING} (missing {label})")))
    }

    /// Returns the CAM++ extractor, loading it on first use.
    pub async fn extractor(&self) -> Result<Arc<SpeakerEmbeddingExtractor>, VoiceError> {
        let mut guard = self.extractor.lock().await;
        if let Some(ex) = guard.as_ref() {
            self.models.touch(ModelId::CampPlusSpeakerId);
            return Ok(Arc::clone(ex));
        }
        let path = self.model_file(ModelId::CampPlusSpeakerId, "3D-Speaker CAM++")?;
        let ex = tokio::task::spawn_blocking(move || SpeakerEmbeddingExtractor::open(&path))
            .await
            .map_err(|e| VoiceError::Inference(e.to_string()))??;
        let ex = Arc::new(ex);
        self.models
            .mark_loaded(ModelId::CampPlusSpeakerId, ResidencyTier::MeetingOnlyTtl);
        *guard = Some(Arc::clone(&ex));
        Ok(ex)
    }

    /// Returns the diarizer, loading it on first use.
    pub async fn diarizer(&self) -> Result<Arc<OfflineDiarizer>, VoiceError> {
        let mut guard = self.diarizer.lock().await;
        if let Some(d) = guard.as_ref() {
            self.models.touch(ModelId::PyannoteSegmentation3Int8);
            self.models.touch(ModelId::CampPlusSpeakerId);
            return Ok(Arc::clone(d));
        }
        let seg = self.model_file(
            ModelId::PyannoteSegmentation3Int8,
            "Pyannote Segmentation 3.0",
        )?;
        let emb = self.model_file(ModelId::CampPlusSpeakerId, "3D-Speaker CAM++")?;
        let d = tokio::task::spawn_blocking(move || {
            OfflineDiarizer::open(&seg, &emb, None, DEFAULT_CLUSTER_THRESHOLD)
        })
        .await
        .map_err(|e| VoiceError::Inference(e.to_string()))??;
        let d = Arc::new(d);
        self.models.mark_loaded(
            ModelId::PyannoteSegmentation3Int8,
            ResidencyTier::MeetingOnlyTtl,
        );
        self.models
            .mark_loaded(ModelId::CampPlusSpeakerId, ResidencyTier::MeetingOnlyTtl);
        *guard = Some(Arc::clone(&d));
        Ok(d)
    }

    /// Diarizes a whole recording (mono 16 kHz) on a blocking thread, with the
    /// optional VBx pass.
    pub async fn diarize(
        &self,
        samples_16k: Vec<f32>,
        options: DiarizeOptions,
    ) -> Result<Vec<DiarizationTurn>, VoiceError> {
        let diarizer = self.diarizer().await?;
        let extractor = match options.vbx {
            Some(_) => Some(self.extractor().await?),
            None => None,
        };
        tokio::task::spawn_blocking(move || {
            diarizer.set_clustering(options.num_speakers, options.cluster_threshold);
            let raw_turns = diarizer.process(&samples_16k)?;
            let refined = match (extractor, options.vbx) {
                (Some(ex), Some(params)) => {
                    refine_turns_with_vbx(&ex, &samples_16k, &raw_turns, &params)?
                }
                _ => raw_turns,
            };
            Ok(postprocess_diarization_turns(&refined))
        })
        .await
        .map_err(|e| VoiceError::Inference(e.to_string()))?
    }

    /// Computes one voiceprint (see [`SpeakerEmbeddingExtractor::embed`]).
    pub async fn embed(&self, samples_16k: Vec<f32>) -> Result<Option<Vec<f32>>, VoiceError> {
        let ex = self.extractor().await?;
        tokio::task::spawn_blocking(move || ex.embed(&samples_16k))
            .await
            .map_err(|e| VoiceError::Inference(e.to_string()))?
    }

    /// `true` when at least one meeting model is loaded.
    pub async fn is_loaded(&self) -> bool {
        self.extractor.lock().await.is_some() || self.diarizer.lock().await.is_some()
    }

    /// Drops both models (the C handles are freed when the last `Arc` clone is
    /// dropped) and marks them unloaded.
    pub async fn unload(&self) {
        self.extractor.lock().await.take();
        self.diarizer.lock().await.take();
        self.models.mark_unloaded(ModelId::CampPlusSpeakerId);
        self.models
            .mark_unloaded(ModelId::PyannoteSegmentation3Int8);
    }
}

/// Post-processes raw diarization turns to eliminate phantom micro-speakers and
/// over-fragmentation while keeping global speaker IDs intact:
/// 1. Drops invalid turns (`end_s <= start_s`) and sorts chronologically.
/// 2. Reassigns isolated single-occurrence speakers whose total duration is
///    `< PHANTOM_SPEAKER_MAX_S` (1.5 s) to their nearest adjacent speaker.
/// 3. Merges adjacent same-speaker turns closer than `DIARIZATION_MERGE_GAP_S` (1.5 s).
pub fn postprocess_diarization_turns(turns: &[DiarizationTurn]) -> Vec<DiarizationTurn> {
    let mut clean: Vec<DiarizationTurn> = turns
        .iter()
        .filter(|t| t.end_s > t.start_s && t.start_s.is_finite() && t.end_s.is_finite())
        .cloned()
        .collect();
    if clean.len() <= 1 {
        return clean;
    }
    clean.sort_by(|a, b| a.start_s.total_cmp(&b.start_s));

    // Count occurrences and total duration per speaker across the entire recording.
    let mut stats: std::collections::HashMap<i32, (usize, f32)> = std::collections::HashMap::new();
    for t in &clean {
        let entry = stats.entry(t.speaker).or_insert((0, 0.0));
        entry.0 += 1;
        entry.1 += t.end_s - t.start_s;
    }

    // Absorb isolated short phantom speakers into their nearest chronological neighbor.
    if stats.len() > 1 {
        for i in 0..clean.len() {
            let sp = clean[i].speaker;
            if let Some(&(count, total_s)) = stats.get(&sp)
                && count == 1
                && total_s < PHANTOM_SPEAKER_MAX_S
            {
                let prev = (i > 0).then(|| &clean[i - 1]).filter(|p| {
                    stats
                        .get(&p.speaker)
                        .is_some_and(|&(c, d)| c > 1 || d >= PHANTOM_SPEAKER_MAX_S)
                });
                let next = (i + 1 < clean.len()).then(|| &clean[i + 1]).filter(|n| {
                    stats
                        .get(&n.speaker)
                        .is_some_and(|&(c, d)| c > 1 || d >= PHANTOM_SPEAKER_MAX_S)
                });
                let neighbor = match (prev, next) {
                    (Some(p), Some(n)) => {
                        let gap_prev = (clean[i].start_s - p.end_s).abs();
                        let gap_next = (n.start_s - clean[i].end_s).abs();
                        if gap_prev <= gap_next {
                            Some(p.speaker)
                        } else {
                            Some(n.speaker)
                        }
                    }
                    (Some(p), None) => Some(p.speaker),
                    (None, Some(n)) => Some(n.speaker),
                    (None, None) => None,
                };
                if let Some(target_sp) = neighbor {
                    clean[i].speaker = target_sp;
                }
            }
        }
    }

    let mut merged: Vec<DiarizationTurn> = Vec::with_capacity(clean.len());
    for t in clean {
        if let Some(last) = merged.last_mut()
            && last.speaker == t.speaker
            && (t.start_s - last.end_s) <= DIARIZATION_MERGE_GAP_S
        {
            last.end_s = last.end_s.max(t.end_s);
        } else {
            merged.push(t);
        }
    }
    merged
}

/// Two diarization clusters whose voiceprints are at least this similar
/// (cosine, CAM++) are the same person and are merged after clustering.
pub const CLUSTER_MERGE_SIMILARITY: f32 = 0.55;
/// Audio taken per cluster for its voiceprint.
const CLUSTER_VOICEPRINT_MAX_S: f32 = 30.0;
/// Clusters with less audio than this get no voiceprint and join the
/// cluster that speaks nearest in time.
const CLUSTER_VOICEPRINT_MIN_S: f32 = 1.5;

/// One diarization cluster for [`merge_clusters_by_voiceprint`].
#[derive(Debug, Clone, PartialEq)]
pub struct ClusterVoice {
    pub cluster: i32,
    pub duration_s: f32,
    pub embedding: Option<Vec<f32>>,
}

/// Maps every cluster to the cluster it is merged into (itself when kept).
///
/// Clusters merge greedily, most similar pair first, while the similarity of
/// their duration-weighted voiceprints is at least `threshold`. The longer
/// cluster keeps its id. Clusters without a voiceprint are left to the caller.
pub fn merge_clusters_by_voiceprint(
    clusters: &[ClusterVoice],
    threshold: f32,
) -> std::collections::HashMap<i32, i32> {
    struct Group {
        id: i32,
        duration: f32,
        centroid: Vec<f32>,
    }
    let mut map: std::collections::HashMap<i32, i32> =
        clusters.iter().map(|c| (c.cluster, c.cluster)).collect();
    let mut groups: Vec<Group> = clusters
        .iter()
        .filter_map(|c| {
            c.embedding.as_ref().map(|e| Group {
                id: c.cluster,
                duration: c.duration_s.max(0.0),
                centroid: e.clone(),
            })
        })
        .collect();
    loop {
        let mut best: Option<(usize, usize, f32)> = None;
        for a in 0..groups.len() {
            for b in (a + 1)..groups.len() {
                let sim = crate::cosine_similarity(&groups[a].centroid, &groups[b].centroid);
                if sim >= threshold && best.is_none_or(|(_, _, s)| sim > s) {
                    best = Some((a, b, sim));
                }
            }
        }
        let Some((a, b, _)) = best else { break };
        let (keep, gone) = if groups[a].duration >= groups[b].duration {
            (a, b)
        } else {
            (b, a)
        };
        let removed = groups.remove(gone);
        let keep = if gone < keep { keep - 1 } else { keep };
        let kept = &mut groups[keep];
        let total = kept.duration + removed.duration;
        if total > 0.0 {
            for (c, r) in kept.centroid.iter_mut().zip(&removed.centroid) {
                *c = (*c * kept.duration + r * removed.duration) / total;
            }
        }
        kept.duration = total;
        let target = kept.id;
        for v in map.values_mut() {
            if *v == removed.id {
                *v = target;
            }
        }
    }
    map
}

/// Gives clusters without a voiceprint (very little audio) the label of the
/// nearest turn in time that belongs to a cluster with one.
fn absorb_unprinted_clusters(
    turns: &mut [DiarizationTurn],
    printed: &std::collections::HashSet<i32>,
) {
    let anchors: Vec<(f32, f32, i32)> = turns
        .iter()
        .filter(|t| printed.contains(&t.speaker))
        .map(|t| (t.start_s, t.end_s, t.speaker))
        .collect();
    if anchors.is_empty() {
        return;
    }
    for t in turns.iter_mut().filter(|t| !printed.contains(&t.speaker)) {
        let gap = |(a, b, _): &(f32, f32, i32)| {
            if t.end_s < *a {
                a - t.end_s
            } else if *b < t.start_s {
                t.start_s - b
            } else {
                0.0
            }
        };
        if let Some(n) = anchors.iter().min_by(|x, y| gap(x).total_cmp(&gap(y))) {
            t.speaker = n.2;
        }
    }
}

impl MeetingModels {
    /// [`Self::diarize`], then merges clusters that are the same voice
    /// ([`merge_clusters_by_voiceprint`] at [`CLUSTER_MERGE_SIMILARITY`]).
    ///
    /// Compressed call audio and long meetings often split one person into many
    /// clusters; this step brings them back together.
    pub async fn diarize_consolidated(
        &self,
        samples_16k: Vec<f32>,
        options: DiarizeOptions,
    ) -> Result<Vec<DiarizationTurn>, VoiceError> {
        let turns = self.diarize(samples_16k.clone(), options).await?;
        let mut ids: Vec<i32> = turns.iter().map(|t| t.speaker).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.len() <= 1 {
            return Ok(turns);
        }
        let mut voices = Vec::with_capacity(ids.len());
        for id in ids {
            let mut audio = Vec::new();
            let mut duration = 0.0f32;
            for t in turns.iter().filter(|t| t.speaker == id) {
                duration += t.end_s - t.start_s;
                if (audio.len() as f32) < CLUSTER_VOICEPRINT_MAX_S * 16_000.0 {
                    let a = ((t.start_s.max(0.0) * 16_000.0) as usize).min(samples_16k.len());
                    let b = ((t.end_s.max(0.0) * 16_000.0) as usize).min(samples_16k.len());
                    audio.extend_from_slice(&samples_16k[a..b]);
                }
            }
            audio.truncate((CLUSTER_VOICEPRINT_MAX_S * 16_000.0) as usize);
            let embedding = if duration >= CLUSTER_VOICEPRINT_MIN_S {
                self.embed(audio).await.ok().flatten()
            } else {
                None
            };
            voices.push(ClusterVoice {
                cluster: id,
                duration_s: duration,
                embedding,
            });
        }
        let map = merge_clusters_by_voiceprint(&voices, CLUSTER_MERGE_SIMILARITY);
        let printed: std::collections::HashSet<i32> = voices
            .iter()
            .filter(|v| v.embedding.is_some())
            .map(|v| v.cluster)
            .collect();
        let mut merged: Vec<DiarizationTurn> = turns
            .into_iter()
            .map(|mut t| {
                t.speaker = map.get(&t.speaker).copied().unwrap_or(t.speaker);
                t
            })
            .collect();
        absorb_unprinted_clusters(&mut merged, &printed);
        let before = voices.len();
        let mut after: Vec<i32> = merged.iter().map(|t| t.speaker).collect();
        after.sort_unstable();
        after.dedup();
        tracing::info!(
            clusters_before = before,
            clusters_after = after.len(),
            "diarization clusters merged by voiceprint"
        );
        Ok(postprocess_diarization_turns(&merged))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lifecycle::ModelLifecycleManager;
    use std::mem::{offset_of, size_of};

    /// Expected values were printed by gcc (x86_64) from the v2.0.3 `c-api.h`.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn ffi_layout_matches_v2_0_3_header() {
        type Emb = SherpaOnnxSpeakerEmbeddingExtractorConfig;
        assert_eq!(size_of::<Emb>(), 24);
        assert_eq!(offset_of!(Emb, model), 0);
        assert_eq!(offset_of!(Emb, num_threads), 8);
        assert_eq!(offset_of!(Emb, debug), 12);
        assert_eq!(offset_of!(Emb, provider), 16);

        type Py = SherpaOnnxOfflineSpeakerSegmentationPyannoteModelConfig;
        assert_eq!(size_of::<Py>(), 16);
        assert_eq!(offset_of!(Py, window_shift_ratio), 8);

        type Seg = SherpaOnnxOfflineSpeakerSegmentationModelConfig;
        assert_eq!(size_of::<Seg>(), 32);
        assert_eq!(offset_of!(Seg, num_threads), 16);
        assert_eq!(offset_of!(Seg, debug), 20);
        assert_eq!(offset_of!(Seg, provider), 24);

        type Fc = SherpaOnnxFastClusteringConfig;
        assert_eq!(size_of::<Fc>(), 12);
        assert_eq!(offset_of!(Fc, threshold), 4);
        assert_eq!(offset_of!(Fc, compute_confidence), 8);

        type Cfg = SherpaOnnxOfflineSpeakerDiarizationConfig;
        assert_eq!(size_of::<Cfg>(), 80);
        assert_eq!(offset_of!(Cfg, embedding), 32);
        assert_eq!(offset_of!(Cfg, clustering), 56);
        assert_eq!(offset_of!(Cfg, min_duration_on), 68);
        assert_eq!(offset_of!(Cfg, min_duration_off), 72);

        type S = SherpaOnnxOfflineSpeakerDiarizationSegment;
        assert_eq!(size_of::<S>(), 16);
        assert_eq!(offset_of!(S, end), 4);
        assert_eq!(offset_of!(S, speaker), 8);
        assert_eq!(offset_of!(S, confidence), 12);
    }

    #[test]
    fn clustering_uses_threshold_unless_speaker_count_known() {
        let c = clustering_config(None, 0.5);
        assert_eq!((c.num_clusters, c.threshold), (-1, 0.5));
        assert_eq!(clustering_config(Some(-1), 0.7).num_clusters, -1);
        assert_eq!(clustering_config(Some(3), 0.7).num_clusters, 3);
    }

    #[test]
    fn plans_windows_inside_turns() {
        let turns = vec![
            DiarizationTurn {
                start_s: 0.0,
                end_s: 1.0,
                speaker: 0,
            },
            DiarizationTurn {
                start_s: 2.0,
                end_s: 5.0,
                speaker: 1,
            },
        ];
        let w = plan_embedding_windows(&turns, 1.5, 0.75);
        assert_eq!(
            w[0],
            EmbeddingWindow {
                turn_index: 0,
                start_s: 0.0,
                end_s: 1.0
            }
        );
        let t1: Vec<(f32, f32)> = w
            .iter()
            .filter(|x| x.turn_index == 1)
            .map(|x| (x.start_s, x.end_s))
            .collect();
        assert_eq!(t1, vec![(2.0, 3.5), (2.75, 4.25), (3.5, 5.0)]);
        assert!(plan_embedding_windows(&turns, 0.0, 0.75).is_empty());
    }

    #[test]
    fn relabels_turns_by_majority_vote() {
        let turns = vec![
            DiarizationTurn {
                start_s: 0.0,
                end_s: 3.0,
                speaker: 0,
            },
            DiarizationTurn {
                start_s: 3.0,
                end_s: 6.0,
                speaker: 1,
            },
            DiarizationTurn {
                start_s: 6.0,
                end_s: 7.0,
                speaker: 1,
            },
        ];
        let windows = vec![
            EmbeddingWindow {
                turn_index: 0,
                start_s: 0.0,
                end_s: 1.5,
            },
            EmbeddingWindow {
                turn_index: 0,
                start_s: 1.5,
                end_s: 3.0,
            },
            EmbeddingWindow {
                turn_index: 1,
                start_s: 3.0,
                end_s: 4.5,
            },
            EmbeddingWindow {
                turn_index: 1,
                start_s: 3.75,
                end_s: 5.25,
            },
            EmbeddingWindow {
                turn_index: 1,
                start_s: 4.5,
                end_s: 6.0,
            },
        ];
        // Turn 0: tie 0/1 keeps 0. Turn 1: 0 wins 2:1. Turn 2: no window keeps 1.
        let out = relabel_turns(&turns, &windows, &[0, 1, 0, 0, 1]);
        let labels: Vec<i32> = out.iter().map(|t| t.speaker).collect();
        assert_eq!(labels, vec![0, 0, 1]);
    }

    #[tokio::test]
    async fn missing_pack_returns_model_missing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mgr = Arc::new(FileModelManager::new(dir.path().to_path_buf()));
        let mm = MeetingModels::new(Arc::clone(&mgr));
        assert!(!mm.is_installed());
        let err = mm.extractor().await.err();
        assert!(
            matches!(&err, Some(VoiceError::ModelMissing(msg)) if msg.contains("Meeting Notes Pack")),
            "unexpected result: {err:?}"
        );
        assert!(matches!(
            mm.diarizer().await,
            Err(VoiceError::ModelMissing(_))
        ));
        assert!(!mm.is_loaded().await);
        mm.unload().await;
        assert!(!mgr.status(ModelId::CampPlusSpeakerId).await.loaded);
    }

    #[test]
    fn l2_normalize_rejects_zero() {
        assert!(l2_normalize(vec![0.0, 0.0]).is_err());
        let v = l2_normalize(vec![3.0, 4.0]).expect("norm");
        assert!((v[0] - 0.6).abs() < 1e-6 && (v[1] - 0.8).abs() < 1e-6);
    }

    #[test]
    fn raii_guards_destroy_handles_even_on_early_drop() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static DESTROYS: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C" fn fake_destroy(_: *const SherpaOnnxOnlineStream) {
            DESTROYS.fetch_add(1, Ordering::Relaxed);
        }
        DESTROYS.store(0, Ordering::Relaxed);
        {
            let _g1 = OnlineStreamGuard {
                ptr: std::ptr::NonNull::<SherpaOnnxOnlineStream>::dangling().as_ptr(),
                destroy: fake_destroy,
            };
            let _g2 = OnlineStreamGuard {
                ptr: std::ptr::null(),
                destroy: fake_destroy,
            };
        }
        assert_eq!(DESTROYS.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn postprocess_merges_close_turns_and_absorbs_short_phantom_speakers() {
        let turns = vec![
            DiarizationTurn {
                start_s: 0.0,
                end_s: 4.0,
                speaker: 0,
            },
            // Isolated 0.9 s phantom speaker #99 -> absorbed into speaker 0
            DiarizationTurn {
                start_s: 4.4,
                end_s: 5.3,
                speaker: 99,
            },
            // Resumes speaker 0 after < 1.5 s total gap -> merged with previous
            DiarizationTurn {
                start_s: 5.8,
                end_s: 10.0,
                speaker: 0,
            },
            // Genuine second speaker (two turns + > 1.5 s)
            DiarizationTurn {
                start_s: 12.0,
                end_s: 16.0,
                speaker: 1,
            },
        ];
        let cleaned = postprocess_diarization_turns(&turns);
        assert_eq!(cleaned.len(), 2);
        assert_eq!(cleaned[0].speaker, 0);
        assert!((cleaned[0].start_s - 0.0).abs() < 1e-4);
        assert!((cleaned[0].end_s - 10.0).abs() < 1e-4);
        assert_eq!(cleaned[1].speaker, 1);
    }

    fn voice(cluster: i32, duration_s: f32, e: Option<Vec<f32>>) -> ClusterVoice {
        ClusterVoice {
            cluster,
            duration_s,
            embedding: e,
        }
    }

    #[test]
    fn merges_clusters_of_the_same_voice_into_the_longest() {
        let a = vec![1.0, 0.0, 0.0];
        let a2 = vec![0.95, 0.1, 0.0];
        let a3 = vec![0.9, 0.2, 0.05];
        let b = vec![0.0, 1.0, 0.0];
        let map = merge_clusters_by_voiceprint(
            &[
                voice(0, 5.0, Some(a2)),
                voice(1, 60.0, Some(a)),
                voice(2, 40.0, Some(b)),
                voice(3, 3.0, Some(a3)),
                voice(4, 0.5, None),
            ],
            CLUSTER_MERGE_SIMILARITY,
        );
        assert_eq!(map[&0], 1);
        assert_eq!(map[&1], 1);
        assert_eq!(map[&3], 1);
        assert_eq!(map[&2], 2, "a different voice stays apart");
        assert_eq!(map[&4], 4, "no voiceprint: left to the caller");
    }

    #[test]
    fn many_fragments_of_two_voices_become_two_clusters() {
        let mut voices = Vec::new();
        for i in 0..97 {
            let jitter = (i as f32 * 0.37).sin() * 0.3;
            let e = if i % 2 == 0 {
                vec![1.0, jitter, 0.1]
            } else {
                vec![jitter, 1.0, 0.1]
            };
            voices.push(voice(i, 2.0 + i as f32, Some(e)));
        }
        let map = merge_clusters_by_voiceprint(&voices, CLUSTER_MERGE_SIMILARITY);
        let mut targets: Vec<i32> = map.values().copied().collect();
        targets.sort_unstable();
        targets.dedup();
        assert_eq!(targets.len(), 2);
    }

    #[test]
    fn unprinted_clusters_join_the_nearest_turn() {
        let mut turns = vec![
            DiarizationTurn {
                start_s: 0.0,
                end_s: 5.0,
                speaker: 1,
            },
            DiarizationTurn {
                start_s: 5.2,
                end_s: 5.8,
                speaker: 7,
            },
            DiarizationTurn {
                start_s: 9.0,
                end_s: 12.0,
                speaker: 2,
            },
        ];
        let printed = [1, 2].into_iter().collect();
        absorb_unprinted_clusters(&mut turns, &printed);
        assert_eq!(turns[1].speaker, 1);
    }
}
