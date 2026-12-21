//! Exact `k2-fsa/sherpa-onnx` v2.0.3 C-API ABI mirror & dynamic loader (`libloading`).
//!
//! Layout mirrors [sherpa-onnx-v2.0.3-c-api.h](../../sherpa-onnx-v2.0.3-c-api.h)
//! byte-for-byte so `Parakeet TDT v3` (`greedy_search`) and `Whisper Large v3 Turbo`
//! (`greedy_search`) run without depending on lagging `sherpa-rs`. Parakeet uses
//! greedy decoding without sherpa hotwords on CPU (`modified_beam_search` was about
//! 3.5x slower); custom words are applied by the post-STT dictionary matching in
//! `core-context::phonetic`.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::collections::HashSet;
use std::ffi::{CStr, CString, c_char, c_float, c_int};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use libloading::{Library, Symbol};

use crate::VoiceError;

pub const SHERPA_ONNX_TARGET_TAG: &str = "v2.0.3";

#[repr(C)]
pub struct SherpaOnnxOfflineRecognizer {
    _unused: [u8; 0],
}

#[repr(C)]
pub struct SherpaOnnxOfflineStream {
    _unused: [u8; 0],
}

#[repr(C)]
#[derive(Default)]
pub struct SherpaOnnxFeatureConfig {
    pub sample_rate: i32,
    pub feature_dim: i32,
}

#[repr(C)]
pub struct SherpaOnnxOfflineTransducerModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub joiner: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineParaformerModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineNemoEncDecCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineWhisperModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub language: *const c_char,
    pub task: *const c_char,
    pub tail_paddings: i32,
    pub enable_token_timestamps: i32,
    pub enable_segment_timestamps: i32,
}

#[repr(C)]
pub struct SherpaOnnxOfflineTdnnModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineSenseVoiceModelConfig {
    pub model: *const c_char,
    pub language: *const c_char,
    pub use_itn: i32,
}

#[repr(C)]
pub struct SherpaOnnxOfflineMoonshineModelConfig {
    pub preprocessor: *const c_char,
    pub encoder: *const c_char,
    pub uncached_decoder: *const c_char,
    pub cached_decoder: *const c_char,
    pub merged_decoder: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineFireRedAsrModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineDolphinModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineZipformerCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineCanaryModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub src_lang: *const c_char,
    pub tgt_lang: *const c_char,
    pub use_pnc: i32,
}

#[repr(C)]
pub struct SherpaOnnxOfflineWenetCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineOmnilingualAsrCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineMedAsrCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineFunASRNanoModelConfig {
    pub encoder_adaptor: *const c_char,
    pub llm: *const c_char,
    pub embedding: *const c_char,
    pub tokenizer: *const c_char,
    pub system_prompt: *const c_char,
    pub user_prompt: *const c_char,
    pub max_new_tokens: i32,
    pub temperature: f32,
    pub top_p: f32,
    pub seed: i32,
    pub language: *const c_char,
    pub itn: i32,
    pub hotwords: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineFireRedAsrCtcModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineQwen3ASRModelConfig {
    pub conv_frontend: *const c_char,
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub tokenizer: *const c_char,
    pub max_total_len: i32,
    pub max_new_tokens: i32,
    pub temperature: f32,
    pub top_p: f32,
    pub seed: i32,
    pub hotwords: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineCohereTranscribeModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub language: *const c_char,
    pub use_punct: i32,
    pub use_itn: i32,
}

#[repr(C)]
pub struct SherpaOnnxOfflineModelConfig {
    pub transducer: SherpaOnnxOfflineTransducerModelConfig,
    pub paraformer: SherpaOnnxOfflineParaformerModelConfig,
    pub nemo_ctc: SherpaOnnxOfflineNemoEncDecCtcModelConfig,
    pub whisper: SherpaOnnxOfflineWhisperModelConfig,
    pub tdnn: SherpaOnnxOfflineTdnnModelConfig,
    pub tokens: *const c_char,
    pub num_threads: i32,
    pub debug: i32,
    pub provider: *const c_char,
    pub model_type: *const c_char,
    pub modeling_unit: *const c_char,
    pub bpe_vocab: *const c_char,
    pub telespeech_ctc: *const c_char,
    pub sense_voice: SherpaOnnxOfflineSenseVoiceModelConfig,
    pub moonshine: SherpaOnnxOfflineMoonshineModelConfig,
    pub fire_red_asr: SherpaOnnxOfflineFireRedAsrModelConfig,
    pub dolphin: SherpaOnnxOfflineDolphinModelConfig,
    pub zipformer_ctc: SherpaOnnxOfflineZipformerCtcModelConfig,
    pub canary: SherpaOnnxOfflineCanaryModelConfig,
    pub wenet_ctc: SherpaOnnxOfflineWenetCtcModelConfig,
    pub omnilingual: SherpaOnnxOfflineOmnilingualAsrCtcModelConfig,
    pub medasr: SherpaOnnxOfflineMedAsrCtcModelConfig,
    pub funasr_nano: SherpaOnnxOfflineFunASRNanoModelConfig,
    pub fire_red_asr_ctc: SherpaOnnxOfflineFireRedAsrCtcModelConfig,
    pub qwen3_asr: SherpaOnnxOfflineQwen3ASRModelConfig,
    pub cohere_transcribe: SherpaOnnxOfflineCohereTranscribeModelConfig,
}

#[repr(C)]
pub struct SherpaOnnxOfflineLMConfig {
    pub model: *const c_char,
    pub scale: f32,
}

#[repr(C)]
pub struct SherpaOnnxHomophoneReplacerConfig {
    pub dict_dir: *const c_char,
    pub lexicon: *const c_char,
    pub rule_fsts: *const c_char,
}

#[repr(C)]
pub struct SherpaOnnxOfflineCtcFstDecoderConfig {
    pub graph: *const c_char,
    pub max_active: i32,
}

#[repr(C)]
pub struct SherpaOnnxOfflineRecognizerConfig {
    pub feat_config: SherpaOnnxFeatureConfig,
    pub model_config: SherpaOnnxOfflineModelConfig,
    pub lm_config: SherpaOnnxOfflineLMConfig,
    pub decoding_method: *const c_char,
    pub max_active_paths: i32,
    pub hotwords_file: *const c_char,
    pub hotwords_score: f32,
    pub rule_fsts: *const c_char,
    pub rule_fars: *const c_char,
    pub blank_penalty: f32,
    pub hr: SherpaOnnxHomophoneReplacerConfig,
    pub ctc_fst_decoder_config: SherpaOnnxOfflineCtcFstDecoderConfig,
}

#[repr(C)]
pub struct SherpaOnnxOfflineRecognizerResult {
    pub text: *const c_char,
    pub timestamps: *mut f32,
    pub count: i32,
    pub tokens: *const c_char,
    pub tokens_arr: *const *const c_char,
    pub json: *const c_char,
    pub lang: *const c_char,
    pub emotion: *const c_char,
    pub event: *const c_char,
    pub durations: *mut f32,
    pub ys_log_probs: *mut f32,
    pub segment_timestamps: *const f32,
    pub segment_durations: *const f32,
    pub segment_texts: *const c_char,
    pub segment_texts_arr: *const *const c_char,
    pub segment_count: i32,
}

type FnCreateRecognizer = unsafe extern "C" fn(
    *const SherpaOnnxOfflineRecognizerConfig,
) -> *const SherpaOnnxOfflineRecognizer;
type FnDestroyRecognizer = unsafe extern "C" fn(*const SherpaOnnxOfflineRecognizer);
type FnCreateStream =
    unsafe extern "C" fn(*const SherpaOnnxOfflineRecognizer) -> *const SherpaOnnxOfflineStream;
type FnCreateStreamWithHotwords = unsafe extern "C" fn(
    *const SherpaOnnxOfflineRecognizer,
    *const c_char,
) -> *const SherpaOnnxOfflineStream;
type FnDestroyStream = unsafe extern "C" fn(*const SherpaOnnxOfflineStream);
type FnAcceptWaveform =
    unsafe extern "C" fn(*const SherpaOnnxOfflineStream, c_int, *const c_float, c_int);
type FnDecodeStream =
    unsafe extern "C" fn(*const SherpaOnnxOfflineRecognizer, *const SherpaOnnxOfflineStream);
type FnGetResult = unsafe extern "C" fn(
    *const SherpaOnnxOfflineStream,
) -> *const SherpaOnnxOfflineRecognizerResult;
type FnDestroyResult = unsafe extern "C" fn(*const SherpaOnnxOfflineRecognizerResult);

pub struct SherpaOfflineApi {
    _lib: Library,
    create_recognizer: FnCreateRecognizer,
    destroy_recognizer: FnDestroyRecognizer,
    create_stream: FnCreateStream,
    create_stream_with_hotwords: FnCreateStreamWithHotwords,
    destroy_stream: FnDestroyStream,
    accept_waveform: FnAcceptWaveform,
    decode_stream: FnDecodeStream,
    get_result: FnGetResult,
    destroy_result: FnDestroyResult,
}

// Safety: C symbols point into read-only loaded code section inside `_lib`.
unsafe impl Send for SherpaOfflineApi {}
unsafe impl Sync for SherpaOfflineApi {}

impl SherpaOfflineApi {
    pub fn load_default() -> Result<Self, VoiceError> {
        let candidate = resolve_runtime_library(default_library_name());
        Self::load_from(&candidate)
    }

    pub fn load_from(path: &Path) -> Result<Self, VoiceError> {
        let lib = open_library_isolated(path)?;
        unsafe {
            let create_recognizer: Symbol<FnCreateRecognizer> = lib
                .get(b"SherpaOnnxCreateOfflineRecognizer\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let destroy_recognizer: Symbol<FnDestroyRecognizer> = lib
                .get(b"SherpaOnnxDestroyOfflineRecognizer\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let create_stream: Symbol<FnCreateStream> = lib
                .get(b"SherpaOnnxCreateOfflineStream\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let create_stream_with_hotwords: Symbol<FnCreateStreamWithHotwords> = lib
                .get(b"SherpaOnnxCreateOfflineStreamWithHotwords\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let destroy_stream: Symbol<FnDestroyStream> = lib
                .get(b"SherpaOnnxDestroyOfflineStream\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let accept_waveform: Symbol<FnAcceptWaveform> = lib
                .get(b"SherpaOnnxAcceptWaveformOffline\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let decode_stream: Symbol<FnDecodeStream> = lib
                .get(b"SherpaOnnxDecodeOfflineStream\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let get_result: Symbol<FnGetResult> = lib
                .get(b"SherpaOnnxGetOfflineStreamResult\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let destroy_result: Symbol<FnDestroyResult> = lib
                .get(b"SherpaOnnxDestroyOfflineRecognizerResult\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;

            Ok(Self {
                create_recognizer: *create_recognizer,
                destroy_recognizer: *destroy_recognizer,
                create_stream: *create_stream,
                create_stream_with_hotwords: *create_stream_with_hotwords,
                destroy_stream: *destroy_stream,
                accept_waveform: *accept_waveform,
                decode_stream: *decode_stream,
                get_result: *get_result,
                destroy_result: *destroy_result,
                _lib: lib,
            })
        }
    }
}

pub fn default_library_name() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "sherpa-onnx-c-api.dll"
    }
    #[cfg(target_os = "macos")]
    {
        "libsherpa-onnx-c-api.dylib"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "libsherpa-onnx-c-api.so"
    }
}

/// Resolves a runtime shared library bundled inside Tauri's `resources/bin/` directory
/// next to the executable before falling back to the executable directory or system `PATH`.
pub fn resolve_runtime_library(filename: &str) -> PathBuf {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    resolve_runtime_library_in_exe_dir(exe_dir.as_deref(), filename)
}

fn resolve_runtime_library_in_exe_dir(exe_dir: Option<&Path>, filename: &str) -> PathBuf {
    if let Some(dir) = exe_dir {
        let bundled = dir.join("resources").join("bin").join(filename);
        if bundled.exists() {
            return bundled;
        }
        // macOS `.app` bundle layout: `Contents/MacOS/<exe>` -> `Contents/Resources/resources/bin/`.
        if let Some(contents_dir) = dir.parent() {
            let mac_bundled = contents_dir
                .join("Resources")
                .join("resources")
                .join("bin")
                .join(filename);
            if mac_bundled.exists() {
                return mac_bundled;
            }
            let mac_flat = contents_dir.join("Resources").join("bin").join(filename);
            if mac_flat.exists() {
                return mac_flat;
            }
        }
        let sibling = dir.join(filename);
        if sibling.exists() {
            return sibling;
        }
    }
    PathBuf::from(filename)
}

/// Returns `true` only when `DirectML.dll` is co-located beside the executable or
/// inside `resources/bin/`, matching actual DirectML runtime availability.
pub fn has_bundled_directml() -> bool {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    has_bundled_directml_in_exe_dir(exe_dir.as_deref())
}

fn has_bundled_directml_in_exe_dir(exe_dir: Option<&Path>) -> bool {
    let Some(dir) = exe_dir else {
        return false;
    };
    dir.join("resources")
        .join("bin")
        .join("DirectML.dll")
        .exists()
        || dir.join("DirectML.dll").exists()
}

pub(crate) fn open_library_isolated(path: &Path) -> Result<Library, VoiceError> {
    #[cfg(target_os = "windows")]
    {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
            Library as WinLibrary,
        };
        if path.is_absolute() || path.components().count() > 1 {
            let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS;
            return unsafe { WinLibrary::load_with_flags(path, flags) }
                .map(Library::from)
                .map_err(|e| {
                    VoiceError::ModelMissing(format!("sherpa-onnx C-API ({}): {e}", path.display()))
                });
        }
    }
    unsafe { Library::new(path) }.map_err(|e| {
        VoiceError::ModelMissing(format!("sherpa-onnx C-API ({}): {e}", path.display()))
    })
}

#[repr(C)]
pub struct SherpaOnnxVoiceActivityDetector {
    _unused: [u8; 0],
}

#[repr(C)]
pub struct SherpaOnnxSileroVadModelConfig {
    pub model: *const c_char,
    pub threshold: f32,
    pub min_silence_duration: f32,
    pub min_speech_duration: f32,
    pub window_size: i32,
    pub max_speech_duration: f32,
}

#[repr(C)]
pub struct SherpaOnnxTenVadModelConfig {
    pub model: *const c_char,
    pub threshold: f32,
    pub min_silence_duration: f32,
    pub min_speech_duration: f32,
    pub window_size: i32,
    pub max_speech_duration: f32,
}

#[repr(C)]
pub struct SherpaOnnxVadModelConfig {
    pub silero_vad: SherpaOnnxSileroVadModelConfig,
    pub sample_rate: i32,
    pub num_threads: i32,
    pub provider: *const c_char,
    pub debug: i32,
    pub ten_vad: SherpaOnnxTenVadModelConfig,
}

#[repr(C)]
pub struct SherpaOnnxSpeechSegment {
    pub start: i64,
    pub samples: *mut f32,
    pub n: i32,
}

type FnCreateVad = unsafe extern "C" fn(
    *const SherpaOnnxVadModelConfig,
    c_float,
) -> *const SherpaOnnxVoiceActivityDetector;
type FnDestroyVad = unsafe extern "C" fn(*const SherpaOnnxVoiceActivityDetector);
type FnVadAccept =
    unsafe extern "C" fn(*const SherpaOnnxVoiceActivityDetector, *const c_float, c_int);
type FnVadEmpty = unsafe extern "C" fn(*const SherpaOnnxVoiceActivityDetector) -> c_int;
type FnVadDetected = unsafe extern "C" fn(*const SherpaOnnxVoiceActivityDetector) -> c_int;
type FnVadFront =
    unsafe extern "C" fn(*const SherpaOnnxVoiceActivityDetector) -> *const SherpaOnnxSpeechSegment;
type FnVadPop = unsafe extern "C" fn(*const SherpaOnnxVoiceActivityDetector);
type FnVadFlush = unsafe extern "C" fn(*const SherpaOnnxVoiceActivityDetector);
type FnVadReset = unsafe extern "C" fn(*const SherpaOnnxVoiceActivityDetector);
type FnDestroySegment = unsafe extern "C" fn(*const SherpaOnnxSpeechSegment);

pub struct SherpaSileroVad {
    _lib: Library,
    handle: *const SherpaOnnxVoiceActivityDetector,
    destroy: FnDestroyVad,
    accept: FnVadAccept,
    empty: FnVadEmpty,
    detected: FnVadDetected,
    front: FnVadFront,
    pop: FnVadPop,
    flush: FnVadFlush,
    reset: FnVadReset,
    destroy_segment: FnDestroySegment,
}

unsafe impl Send for SherpaSileroVad {}

impl Drop for SherpaSileroVad {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.destroy)(self.handle) };
        }
    }
}

impl SherpaSileroVad {
    pub fn open(model_path: &Path, threshold: f32, provider: &str) -> Result<Self, VoiceError> {
        let lib_path = resolve_runtime_library(default_library_name());
        Self::open_from(&lib_path, model_path, threshold, provider)
    }

    pub fn open_from(
        lib_path: &Path,
        model_path: &Path,
        threshold: f32,
        provider: &str,
    ) -> Result<Self, VoiceError> {
        validate_model_file(model_path, "Silero VAD")?;
        let lib = open_library_isolated(lib_path)?;
        let model_c = cstr(model_path)?;
        let prov_c = CString::new(provider).map_err(|e| VoiceError::Inference(e.to_string()))?;

        unsafe {
            let create: Symbol<FnCreateVad> = lib
                .get(b"SherpaOnnxCreateVoiceActivityDetector\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let destroy: Symbol<FnDestroyVad> = lib
                .get(b"SherpaOnnxDestroyVoiceActivityDetector\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let accept: Symbol<FnVadAccept> = lib
                .get(b"SherpaOnnxVoiceActivityDetectorAcceptWaveform\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let empty: Symbol<FnVadEmpty> = lib
                .get(b"SherpaOnnxVoiceActivityDetectorEmpty\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let detected: Symbol<FnVadDetected> = lib
                .get(b"SherpaOnnxVoiceActivityDetectorDetected\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let front: Symbol<FnVadFront> = lib
                .get(b"SherpaOnnxVoiceActivityDetectorFront\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let pop: Symbol<FnVadPop> = lib
                .get(b"SherpaOnnxVoiceActivityDetectorPop\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let flush: Symbol<FnVadFlush> = lib
                .get(b"SherpaOnnxVoiceActivityDetectorFlush\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let reset: Symbol<FnVadReset> = lib
                .get(b"SherpaOnnxVoiceActivityDetectorReset\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;
            let destroy_segment: Symbol<FnDestroySegment> = lib
                .get(b"SherpaOnnxDestroySpeechSegment\0")
                .map_err(|e| VoiceError::Inference(e.to_string()))?;

            let mut cfg: SherpaOnnxVadModelConfig = std::mem::zeroed();
            cfg.silero_vad.model = model_c.as_ptr();
            cfg.silero_vad.threshold = threshold;
            cfg.silero_vad.min_silence_duration = 0.25;
            cfg.silero_vad.min_speech_duration = 0.10;
            cfg.silero_vad.window_size = 512;
            cfg.silero_vad.max_speech_duration = 30.0;
            cfg.sample_rate = 16_000;
            cfg.num_threads = 1;
            cfg.provider = prov_c.as_ptr();

            let handle = create(&cfg, 60.0);
            if handle.is_null() {
                return Err(VoiceError::Inference(
                    "SherpaOnnxCreateVoiceActivityDetector returned NULL".into(),
                ));
            }
            tracing::debug!(model = %model_path.display(), "sherpa-onnx Silero VAD initialized");
            Ok(Self {
                handle,
                destroy: *destroy,
                accept: *accept,
                empty: *empty,
                detected: *detected,
                front: *front,
                pop: *pop,
                flush: *flush,
                reset: *reset,
                destroy_segment: *destroy_segment,
                _lib: lib,
            })
        }
    }

    pub fn accept_512_samples(&mut self, frame_16k: &[f32]) -> bool {
        unsafe {
            (self.accept)(self.handle, frame_16k.as_ptr(), frame_16k.len() as i32);
            (self.detected)(self.handle) != 0
        }
    }

    /// Discards finished segments queued internally by Silero VAD without resetting
    /// the live detection buffer or allocating Rust vectors.
    pub fn pop_completed_segments(&mut self) {
        unsafe {
            while (self.empty)(self.handle) == 0 {
                let _seg = VadSegmentGuard {
                    ptr: (self.front)(self.handle),
                    destroy: self.destroy_segment,
                };
                (self.pop)(self.handle);
            }
        }
    }

    pub fn collect_speech_segments(&mut self) -> Vec<f32> {
        unsafe { (self.flush)(self.handle) };
        let mut out = Vec::new();
        unsafe {
            while (self.empty)(self.handle) == 0 {
                let seg = VadSegmentGuard {
                    ptr: (self.front)(self.handle),
                    destroy: self.destroy_segment,
                };
                if !seg.ptr.is_null() {
                    let s = &*seg.ptr;
                    if !s.samples.is_null() && s.n > 0 {
                        out.extend_from_slice(std::slice::from_raw_parts(s.samples, s.n as usize));
                    }
                }
                drop(seg);
                (self.pop)(self.handle);
            }
        }
        out
    }

    pub fn reset(&mut self) {
        unsafe { (self.reset)(self.handle) };
    }
}

struct VadSegmentGuard {
    ptr: *const SherpaOnnxSpeechSegment,
    destroy: FnDestroySegment,
}

impl Drop for VadSegmentGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.destroy)(self.ptr) };
        }
    }
}

struct OfflineStreamGuard {
    ptr: *const SherpaOnnxOfflineStream,
    destroy: FnDestroyStream,
}

impl Drop for OfflineStreamGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.destroy)(self.ptr) };
        }
    }
}

struct OfflineResultGuard {
    ptr: *const SherpaOnnxOfflineRecognizerResult,
    destroy: FnDestroyResult,
}

impl Drop for OfflineResultGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { (self.destroy)(self.ptr) };
        }
    }
}

/// Caps ONNX Runtime threads to physical cores (max 4) so CPU inference avoids
/// hyperthread contention and excessive per-thread arena memory.
pub fn recommended_cpu_threads() -> i32 {
    std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(2, 4) as i32)
        .unwrap_or(2)
}

/// Validates a native model artifact exists and is non-empty before crossing C-FFI.
pub(crate) fn validate_model_file(path: &Path, label: &str) -> Result<(), VoiceError> {
    let meta = std::fs::metadata(path)
        .map_err(|_| VoiceError::ModelMissing(format!("{label} missing at {}", path.display())))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(VoiceError::Inference(format!(
            "{label} model file is empty or unreadable: {}",
            path.display()
        )));
    }
    Ok(())
}

/// SentencePiece (`▁`) vocabulary loaded from a recognizer's `tokens.txt` so
/// plain Custom Dictionary words can be tokenized into valid subword pieces before
/// calling `SherpaOnnxCreateOfflineStreamWithHotwords`.
#[derive(Debug, Clone)]
pub struct HotwordVocab {
    tokens: HashSet<String>,
    max_token_chars: usize,
}

impl HotwordVocab {
    /// Parses a sherpa-onnx `tokens.txt` file (`<piece> <id>` per line).
    pub fn from_tokens_file(path: &Path) -> Result<Self, VoiceError> {
        let content = std::fs::read_to_string(path)?;
        Ok(Self::from_tokens_str(&content))
    }

    /// Parses `tokens.txt` text content (`<piece> <id>` per line).
    pub fn from_tokens_str(content: &str) -> Self {
        let mut tokens = HashSet::new();
        let mut max_token_chars = 0usize;
        for raw_line in content.lines() {
            let line = raw_line.trim_end_matches('\r');
            if line.is_empty() {
                continue;
            }
            let Some((tok, _id)) = line.rsplit_once(' ') else {
                continue;
            };
            if tok.is_empty()
                || matches!(tok, "<blk>" | "<unk>" | "<s>" | "</s>" | "<pad>")
                || (tok.starts_with('<') && tok.ends_with('>') && tok.len() > 2)
            {
                continue;
            }
            max_token_chars = max_token_chars.max(tok.chars().count());
            tokens.insert(tok.to_owned());
        }
        Self {
            tokens,
            max_token_chars,
        }
    }

    /// Encodes one whitespace-delimited word with SentencePiece `\u{2581}` prefix into the
    /// shortest sequence of valid `tokens.txt` subwords (breaking ties by longest prefix).
    fn encode_word_exact(&self, prefixed_word: &str) -> Option<Vec<String>> {
        if self.tokens.is_empty() || self.max_token_chars == 0 || prefixed_word.is_empty() {
            return None;
        }
        let boundaries: Vec<usize> = prefixed_word
            .char_indices()
            .map(|(idx, _)| idx)
            .chain(std::iter::once(prefixed_word.len()))
            .collect();
        let n = boundaries.len() - 1;
        // dp[i] = Some((piece_count, next_char_idx)) for best suffix &prefixed_word[boundaries[i]..]
        let mut dp: Vec<Option<(usize, usize)>> = vec![None; n + 1];
        dp[n] = Some((0, n));

        for i in (0..n).rev() {
            let max_j = (i + self.max_token_chars).min(n);
            let mut best: Option<(usize, usize)> = None;
            // Iterate longest candidate first so ties prefer the longest leading piece.
            for j in (i + 1..=max_j).rev() {
                let Some((rest_len, _)) = dp[j] else {
                    continue;
                };
                let slice = &prefixed_word[boundaries[i]..boundaries[j]];
                if self.tokens.contains(slice) {
                    let cand_len = 1 + rest_len;
                    if best.is_none_or(|(best_len, _)| cand_len < best_len) {
                        best = Some((cand_len, j));
                    }
                }
            }
            dp[i] = best;
        }

        dp[0]?;
        let mut pieces = Vec::new();
        let mut idx = 0usize;
        while idx < n {
            let (_, next_idx) = dp[idx]?;
            pieces.push(prefixed_word[boundaries[idx]..boundaries[next_idx]].to_owned());
            idx = next_idx;
        }
        Some(pieces)
    }

    fn encode_word(&self, word: &str) -> Option<Vec<String>> {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            return None;
        }
        let exact = format!("\u{2581}{trimmed}");
        if let Some(pieces) = self.encode_word_exact(&exact) {
            return Some(pieces);
        }
        let mut chars = trimmed.chars();
        if let Some(first) = chars.next() {
            let rest: String = chars.collect();
            let first_lower: String = first.to_lowercase().chain(rest.chars()).collect();
            let cand = format!("\u{2581}{first_lower}");
            if let Some(pieces) = self.encode_word_exact(&cand) {
                return Some(pieces);
            }
        }
        let all_lower = format!("\u{2581}{}", trimmed.to_lowercase());
        self.encode_word_exact(&all_lower)
    }

    /// Encodes a single custom dictionary phrase into space-separated `tokens.txt` subwords.
    /// Returns `None` if any word cannot be cleanly represented by `tokens.txt`.
    pub fn encode_phrase(&self, phrase: &str) -> Option<String> {
        let cleaned = phrase.replace(['\r', '\n'], " ");
        let words: Vec<&str> = cleaned.split_whitespace().collect();
        if words.is_empty() {
            return None;
        }
        let mut tokens = Vec::new();
        for w in words {
            tokens.extend(self.encode_word(w)?);
        }
        (!tokens.is_empty()).then(|| tokens.join(" "))
    }

    /// Encodes a list of custom dictionary hotwords into newline-separated BPE token lines.
    /// Unencodable/OOV entries are skipped cleanly rather than aborting the whole list.
    /// Returns `None` when zero hotwords could be encoded.
    pub fn encode_hotwords(&self, phrases: &[String]) -> Option<String> {
        let mut encoded = Vec::new();
        for phrase in phrases {
            if let Some(line) = self.encode_phrase(phrase) {
                encoded.push(line);
            } else if !phrase.trim().is_empty() {
                tracing::debug!(
                    hotword = phrase.trim(),
                    "sherpa-onnx: skipping unencodable hotword not representable in tokens.txt"
                );
            }
        }
        (!encoded.is_empty()).then(|| encoded.join("\n"))
    }
}

/// Decoding settings for the Parakeet TDT v3 recognizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParakeetDecodingPlan {
    /// Value for the sherpa `decoding_method` field.
    pub decoding_method: &'static str,
    /// Whether custom hotwords are encoded and passed to sherpa.
    pub hotwords_enabled: bool,
}

impl ParakeetDecodingPlan {
    /// Default CPU plan: greedy search, no sherpa hotwords (dictionary matching runs after STT).
    pub const fn default_cpu() -> Self {
        Self {
            decoding_method: "greedy_search",
            hotwords_enabled: false,
        }
    }

    /// Beam search with the dictionary as sherpa hotwords (slower; for benchmarks).
    pub const fn beam_with_hotwords() -> Self {
        Self {
            decoding_method: "modified_beam_search",
            hotwords_enabled: true,
        }
    }
}

/// Boost for hotword tokens in `modified_beam_search`.
pub const PARAKEET_HOTWORDS_SCORE: f32 = 1.5;

pub struct SherpaOfflineRecognizer {
    api: SherpaOfflineApi,
    handle: *const SherpaOnnxOfflineRecognizer,
    hotword_vocab: Option<HotwordVocab>,
}

unsafe impl Send for SherpaOfflineRecognizer {}
unsafe impl Sync for SherpaOfflineRecognizer {}

impl Drop for SherpaOfflineRecognizer {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.api.destroy_recognizer)(self.handle) };
        }
    }
}

impl SherpaOfflineRecognizer {
    pub fn open_parakeet_tdt(
        api: SherpaOfflineApi,
        encoder: &Path,
        decoder: &Path,
        joiner: &Path,
        tokens: &Path,
        provider: &str,
    ) -> Result<Self, VoiceError> {
        Self::open_parakeet_tdt_with_plan(
            api,
            encoder,
            decoder,
            joiner,
            tokens,
            provider,
            ParakeetDecodingPlan::default_cpu(),
        )
    }

    pub fn open_parakeet_tdt_with_plan(
        api: SherpaOfflineApi,
        encoder: &Path,
        decoder: &Path,
        joiner: &Path,
        tokens: &Path,
        provider: &str,
        plan: ParakeetDecodingPlan,
    ) -> Result<Self, VoiceError> {
        validate_model_file(encoder, "Parakeet encoder")?;
        validate_model_file(decoder, "Parakeet decoder")?;
        validate_model_file(joiner, "Parakeet joiner")?;
        validate_model_file(tokens, "Parakeet tokens")?;
        let enc = cstr(encoder)?;
        let dec = cstr(decoder)?;
        let join = cstr(joiner)?;
        let tok = cstr(tokens)?;
        let prov = CString::new(provider).map_err(|e| VoiceError::Inference(e.to_string()))?;
        let model_type = CString::new("nemo_transducer").expect("valid cstr");
        let decoding = CString::new(plan.decoding_method).expect("valid cstr");
        let threads = recommended_cpu_threads();

        let hotword_vocab = if plan.hotwords_enabled {
            match HotwordVocab::from_tokens_file(tokens) {
                Ok(v) if !v.tokens.is_empty() => Some(v),
                Ok(_) => None,
                Err(err) => {
                    tracing::warn!(%err, "sherpa-onnx: failed to read Parakeet tokens.txt for hotword encoding");
                    None
                }
            }
        } else {
            None
        };

        let mut cfg: SherpaOnnxOfflineRecognizerConfig = unsafe { std::mem::zeroed() };
        cfg.feat_config.sample_rate = 16_000;
        cfg.feat_config.feature_dim = 80;
        cfg.model_config.transducer.encoder = enc.as_ptr();
        cfg.model_config.transducer.decoder = dec.as_ptr();
        cfg.model_config.transducer.joiner = join.as_ptr();
        cfg.model_config.tokens = tok.as_ptr();
        cfg.model_config.num_threads = threads;
        cfg.model_config.provider = prov.as_ptr();
        cfg.model_config.model_type = model_type.as_ptr();
        cfg.decoding_method = decoding.as_ptr();
        cfg.max_active_paths = 4;
        if plan.hotwords_enabled {
            cfg.hotwords_score = PARAKEET_HOTWORDS_SCORE;
        }

        tracing::info!(
            provider,
            threads,
            decoding = plan.decoding_method,
            "sherpa-onnx: creating Parakeet TDT v3 recognizer"
        );
        let handle = unsafe { (api.create_recognizer)(&cfg) };
        if handle.is_null() {
            return Err(VoiceError::Inference(
                "SherpaOnnxCreateOfflineRecognizer returned NULL for Parakeet TDT v3".into(),
            ));
        }
        Ok(Self {
            api,
            handle,
            hotword_vocab,
        })
    }

    pub fn open_whisper_turbo(
        api: SherpaOfflineApi,
        encoder: &Path,
        decoder: &Path,
        tokens: &Path,
        language_hint: Option<&str>,
        provider: &str,
    ) -> Result<Self, VoiceError> {
        validate_model_file(encoder, "Whisper encoder")?;
        validate_model_file(decoder, "Whisper decoder")?;
        validate_model_file(tokens, "Whisper tokens")?;
        let enc = cstr(encoder)?;
        let dec = cstr(decoder)?;
        let tok = cstr(tokens)?;
        let lang = CString::new(language_hint.unwrap_or("")).expect("valid cstr");
        let task = CString::new("transcribe").expect("valid cstr");
        let prov = CString::new(provider).map_err(|e| VoiceError::Inference(e.to_string()))?;
        let decoding = CString::new("greedy_search").expect("valid cstr");
        let threads = recommended_cpu_threads();

        let mut cfg: SherpaOnnxOfflineRecognizerConfig = unsafe { std::mem::zeroed() };
        cfg.feat_config.sample_rate = 16_000;
        cfg.feat_config.feature_dim = 80;
        cfg.model_config.whisper.encoder = enc.as_ptr();
        cfg.model_config.whisper.decoder = dec.as_ptr();
        cfg.model_config.whisper.language = lang.as_ptr();
        cfg.model_config.whisper.task = task.as_ptr();
        cfg.model_config.tokens = tok.as_ptr();
        cfg.model_config.num_threads = threads;
        cfg.model_config.provider = prov.as_ptr();
        cfg.decoding_method = decoding.as_ptr();

        tracing::info!(
            provider,
            threads,
            lang = language_hint.unwrap_or("auto"),
            "sherpa-onnx: creating Whisper Large v3 Turbo recognizer"
        );
        let handle = unsafe { (api.create_recognizer)(&cfg) };
        if handle.is_null() {
            return Err(VoiceError::Inference(
                "SherpaOnnxCreateOfflineRecognizer returned NULL for Whisper Turbo".into(),
            ));
        }
        Ok(Self {
            api,
            handle,
            // Whisper Turbo runs greedy_search; hotwords are unsupported in sherpa-onnx.
            hotword_vocab: None,
        })
    }

    pub fn decode_16khz(
        &self,
        samples_16k: &[f32],
        hotwords: &[String],
    ) -> Result<(String, Option<String>), VoiceError> {
        self.decode_16khz_detailed(samples_16k, hotwords)
            .map(|d| (d.text, d.lang))
    }

    /// Like [`Self::decode_16khz`], plus token texts, token start times (seconds
    /// into `samples_16k`) and token log-probabilities when the model reports them.
    pub fn decode_16khz_detailed(
        &self,
        samples_16k: &[f32],
        hotwords: &[String],
    ) -> Result<DecodeDetail, VoiceError> {
        let encoded_hotwords = if hotwords.is_empty() {
            None
        } else {
            self.hotword_vocab
                .as_ref()
                .and_then(|v| v.encode_hotwords(hotwords))
        };

        let stream_ptr = if let Some(joined) = encoded_hotwords {
            let hw = CString::new(joined).map_err(|e| VoiceError::Inference(e.to_string()))?;
            unsafe { (self.api.create_stream_with_hotwords)(self.handle, hw.as_ptr()) }
        } else {
            unsafe { (self.api.create_stream)(self.handle) }
        };
        if stream_ptr.is_null() {
            return Err(VoiceError::Inference(
                "failed to allocate sherpa offline stream".into(),
            ));
        }
        let stream = OfflineStreamGuard {
            ptr: stream_ptr,
            destroy: self.api.destroy_stream,
        };
        let n = i32::try_from(samples_16k.len())
            .map_err(|_| VoiceError::Inference("audio chunk exceeds i32 length".into()))?;
        unsafe {
            (self.api.accept_waveform)(stream.ptr, 16_000, samples_16k.as_ptr(), n);
            (self.api.decode_stream)(self.handle, stream.ptr);
            let res_guard = OfflineResultGuard {
                ptr: (self.api.get_result)(stream.ptr),
                destroy: self.api.destroy_result,
            };
            if res_guard.ptr.is_null() {
                return Ok(DecodeDetail::default());
            }
            let res = &*res_guard.ptr;
            let text = if res.text.is_null() {
                String::new()
            } else {
                CStr::from_ptr(res.text).to_string_lossy().trim().to_owned()
            };
            let lang = if res.lang.is_null() {
                None
            } else {
                let s = CStr::from_ptr(res.lang).to_string_lossy().trim().to_owned();
                (!s.is_empty()).then_some(s)
            };
            let count = usize::try_from(res.count).unwrap_or(0);
            let mut tokens = Vec::with_capacity(count);
            if !res.tokens_arr.is_null() {
                for i in 0..count {
                    let t = *res.tokens_arr.add(i);
                    tokens.push(if t.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(t).to_string_lossy().into_owned()
                    });
                }
            }
            let timestamps = if res.timestamps.is_null() || count == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(res.timestamps, count).to_vec()
            };
            let log_probs = (!res.ys_log_probs.is_null() && count > 0)
                .then(|| std::slice::from_raw_parts(res.ys_log_probs, count).to_vec());
            Ok(DecodeDetail {
                text,
                lang,
                tokens,
                timestamps,
                log_probs,
            })
        }
    }
}

/// Full result of one decode call.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DecodeDetail {
    pub text: String,
    pub lang: Option<String>,
    /// Token texts as the model emits them (a leading space or `▁` starts a word).
    pub tokens: Vec<String>,
    /// Start time of each token in seconds; empty when the model gives none.
    pub timestamps: Vec<f32>,
    /// Log-probability of each token, when the model reports it.
    pub log_probs: Option<Vec<f32>>,
}

pub(crate) fn cstr(path: &Path) -> Result<CString, VoiceError> {
    let s = path
        .to_str()
        .ok_or_else(|| VoiceError::Inference(format!("non-UTF8 path: {}", path.display())))?;
    CString::new(s).map_err(|e| VoiceError::Inference(e.to_string()))
}

#[allow(dead_code)]
fn _null_ptr() -> *const c_char {
    let _ = null_mut::<c_char>();
    null()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_bundled_resources_bin_before_fallback() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin = dir.path().join("resources").join("bin");
        std::fs::create_dir_all(&bin).expect("mkdir");
        let dll = bin.join("onnxruntime.dll");
        std::fs::write(&dll, b"stub").expect("write");

        let found = resolve_runtime_library_in_exe_dir(Some(dir.path()), "onnxruntime.dll");
        assert_eq!(found, dll);
        assert!(!has_bundled_directml_in_exe_dir(Some(dir.path())));

        std::fs::write(bin.join("DirectML.dll"), b"dml").expect("write dml");
        assert!(has_bundled_directml_in_exe_dir(Some(dir.path())));

        let fallback = resolve_runtime_library_in_exe_dir(Some(dir.path()), "missing.dll");
        assert_eq!(fallback, PathBuf::from("missing.dll"));
    }

    #[test]
    fn parakeet_default_cpu_plan_uses_greedy_search_without_hotwords() {
        let plan = ParakeetDecodingPlan::default_cpu();
        assert_eq!(plan.decoding_method, "greedy_search");
        assert!(!plan.hotwords_enabled);
    }

    #[test]
    fn bpe_hotword_vocab_encodes_custom_dictionary_words_and_skips_oov() {
        let tokens_txt = concat!(
            "<unk> 0\n",
            "<blk> 1\n",
            "\u{2581}A 10\n",
            "\u{2581}Av 11\n",
            "\u{2581}v 12\n",
            "b 20\n",
            "re 21\n",
            "sch 22\n",
            "an 23\n",
            "con 24\n",
            "nij 25\n",
            "ders 26\n",
            "er 32\n",
            "\u{2581}Da 27\n",
            "ifu 28\n",
            "ku 29\n",
            "\u{2581}S 30\n",
            "SL 31\n",
        );
        let vocab = HotwordVocab::from_tokens_str(tokens_txt);
        assert_eq!(
            vocab.encode_phrase("Abresch").as_deref(),
            Some("\u{2581}A b re sch")
        );
        assert_eq!(
            vocab.encode_phrase("Avancon").as_deref(),
            Some("\u{2581}Av an con")
        );
        assert_eq!(
            vocab.encode_phrase("Snijders").as_deref(),
            Some("\u{2581}S nij ders")
        );
        // Falls back cleanly to lowercase initial `▁v` when `▁V` is absent:
        assert_eq!(
            vocab.encode_phrase("Vaner").as_deref(),
            Some("\u{2581}v an er")
        );
        // Multi-word phrase:
        assert_eq!(
            vocab.encode_phrase("Daifuku SSL").as_deref(),
            Some("\u{2581}Da ifu ku \u{2581}S SL")
        );

        // One unencodable word ("Zyzzyva") is cleanly skipped without failing the rest.
        let encoded = vocab
            .encode_hotwords(&[
                "Abresch".into(),
                "Zyzzyva".into(),
                "Avancon".into(),
                "Snijders".into(),
            ])
            .expect("valid hotwords");
        assert_eq!(
            encoded,
            "\u{2581}A b re sch\n\u{2581}Av an con\n\u{2581}S nij ders"
        );
        assert_eq!(vocab.encode_hotwords(&["Zyzzyva".into()]), None);
    }
}
