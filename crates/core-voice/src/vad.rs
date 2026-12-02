//! Voice Activity Detection & Semantic Turn Endpointing:
//! - Silero VAD v6.3 routed through `sherpa-onnx` v2.0.3 C-API (`SherpaSileroVad`)
//!   so ASR + VAD live inside one `sherpa-onnx` runtime.
//! - Pipecat Smart-Turn v3.2 (`smart-turn-v3.2-cpu.onnx`) running via `ort` 2.0
//!   dynamically sharing the exact same `onnxruntime.dll` (1.28.2 >= ORT_API_VERSION 17),
//!   evaluating verified tensor `"input_features"` `[1, 80, 800]` -> `"logits"` `[1, 1]`
//!   (post-Sigmoid probability `[0.0, 1.0]`).

use std::path::Path;
use std::sync::{Arc, OnceLock};

use ort::session::Session;
use ort::value::Tensor;
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

use crate::sherpa_ffi::SherpaSileroVad;
use crate::{RuntimeDiagnostic, VoiceError};

const SILERO_FRAME: usize = 512;

const WHISPER_SR: usize = 16_000;
const SMART_TURN_SAMPLES: usize = 8 * WHISPER_SR;
const WHISPER_N_FFT: usize = 400;
const WHISPER_HOP: usize = 160;
const WHISPER_N_MELS: usize = 80;
const SMART_TURN_FRAMES: usize = 800;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VadDecision {
    pub is_speech: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnDecision {
    /// Post-Sigmoid probability emitted by `smart-turn-v3.2-cpu.onnx` (`logits` tensor, > 0.5 => complete).
    pub completion_probability: f32,
    pub turn_complete: bool,
}

pub trait VadDetector: Send {
    fn reset(&mut self);
    fn process_512_samples(&mut self, frame_16k: &[f32]) -> Result<VadDecision, VoiceError>;
    fn drain_speech(&mut self) -> Vec<f32>;
    /// Drops already-completed segments in O(1) without flushing live VAD state.
    fn discard_pending_segments(&mut self) {}
}

pub trait TurnDetector: Send {
    /// Evaluated strictly at VAD silence transitions over trailing <=8 s 16 kHz audio.
    fn is_turn_complete(&mut self, trailing_16k: &[f32]) -> Result<TurnDecision, VoiceError>;
}

/// Silero VAD routed through `sherpa-onnx` C-API (`SherpaOnnxCreateVoiceActivityDetector`).
pub struct SileroVadSession {
    inner: SherpaSileroVad,
}

impl SileroVadSession {
    pub fn load(onnx_path: &Path, threshold: f32) -> Result<Self, VoiceError> {
        let inner = SherpaSileroVad::open(onnx_path, threshold, "cpu")?;
        Ok(Self { inner })
    }
}

impl VadDetector for SileroVadSession {
    fn reset(&mut self) {
        self.inner.reset();
    }

    fn process_512_samples(&mut self, frame_16k: &[f32]) -> Result<VadDecision, VoiceError> {
        if frame_16k.len() != SILERO_FRAME {
            return Err(VoiceError::Inference(format!(
                "Silero VAD expects 512 samples at 16 kHz, got {}",
                frame_16k.len()
            )));
        }
        let is_speech = self.inner.accept_512_samples(frame_16k);
        Ok(VadDecision { is_speech })
    }

    fn drain_speech(&mut self) -> Vec<f32> {
        self.inner.collect_speech_segments()
    }

    fn discard_pending_segments(&mut self) {
        self.inner.pop_completed_segments();
    }
}

/// `ort` 2.0 runner for Pipecat Smart-Turn v3.2 (`smart-turn-v3.2-cpu.onnx`), sharing
/// `onnxruntime.dll` (`1.28.2`, C-API >= 17) dynamically via `ort::init_from`.
pub struct SmartTurnSession {
    session: Session,
}

impl SmartTurnSession {
    pub fn load(onnx_path: &Path, shared_ort_dylib: Option<&Path>) -> Result<Self, VoiceError> {
        let (session, _) = Self::load_with_diagnostics(onnx_path, shared_ort_dylib)?;
        Ok(session)
    }

    pub fn load_with_diagnostics(
        onnx_path: &Path,
        shared_ort_dylib: Option<&Path>,
    ) -> Result<(Self, Option<RuntimeDiagnostic>), VoiceError> {
        let builder = match shared_ort_dylib.filter(|p| p.exists()) {
            Some(dylib) => ort::init_from(dylib).map_err(|e| {
                VoiceError::Inference(format!("ort init_from {}: {e}", dylib.display()))
            })?,
            None => ort::init(),
        };
        let env = builder
            .with_name("moustache-smart-turn")
            .build()
            .map_err(|e| VoiceError::Inference(format!("ort build env: {e}")))?;

        let session = Session::builder(&env)
            .and_then(|mut b| b.commit_from_file(onnx_path))
            .map_err(|e| VoiceError::Inference(format!("load Smart-Turn v3.2: {e}")))?;

        Ok((Self { session }, None))
    }

    /// Computes normalized `[1, 80, 800]` WhisperFeatureExtractor (`Slaney` mel) features.
    pub fn extract_features(&self, trailing_16k: &[f32]) -> Vec<f32> {
        extract_smart_turn_features(trailing_16k)
    }
}

impl TurnDetector for SmartTurnSession {
    fn is_turn_complete(&mut self, trailing_16k: &[f32]) -> Result<TurnDecision, VoiceError> {
        let features = extract_smart_turn_features(trailing_16k);
        let tensor = Tensor::from_array(([1usize, WHISPER_N_MELS, SMART_TURN_FRAMES], features))
            .map_err(|e| VoiceError::Inference(e.to_string()))?;

        let outputs = self
            .session
            .run(ort::inputs!["input_features" => tensor])
            .map_err(|e| VoiceError::Inference(e.to_string()))?;

        // Verified on `smart-turn-v3.2-cpu.onnx`: output tensor `"logits"` already ends in `Sigmoid`.
        let (_, data) = outputs["logits"]
            .try_extract_tensor::<f32>()
            .map_err(|e| VoiceError::Inference(e.to_string()))?;
        let prob = data.first().copied().unwrap_or(0.0);
        calibrate_turn_decision(prob)
    }
}

/// Validates and calibrates the post-Sigmoid probability returned by Smart-Turn v3.2.
pub fn calibrate_turn_decision(raw_prob: f32) -> Result<TurnDecision, VoiceError> {
    if !raw_prob.is_finite() {
        return Err(VoiceError::Inference(format!(
            "Smart-Turn returned non-finite probability: {raw_prob}"
        )));
    }
    let prob = raw_prob.clamp(0.0, 1.0);
    Ok(TurnDecision {
        completion_probability: prob,
        turn_complete: prob > 0.5,
    })
}

struct WhisperFeatureCache {
    mel_bank: Vec<Vec<f32>>,
    hann: Vec<f32>,
    fft: Arc<dyn rustfft::Fft<f32>>,
}

fn feature_cache() -> &'static WhisperFeatureCache {
    static CACHE: OnceLock<WhisperFeatureCache> = OnceLock::new();
    CACHE.get_or_init(|| {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(WHISPER_N_FFT);
        let hann: Vec<f32> = (0..WHISPER_N_FFT)
            .map(|i| {
                0.5 * (1.0
                    - (2.0 * std::f32::consts::PI * (i as f32) / (WHISPER_N_FFT as f32)).cos())
            })
            .collect();
        let mel_bank = build_whisper_slaney_mel_bank();
        WhisperFeatureCache {
            mel_bank,
            hann,
            fft,
        }
    })
}

/// Exact Rust implementation of HuggingFace `WhisperFeatureExtractor(chunk_length=8)`
/// with `do_normalize=True`, center reflect padding (`200`), 80 Slaney mel bins,
/// `log10(clamp(x, 1e-10))`, `max - 8.0` clamp, and `(x + 4.0) / 4.0`.
pub fn extract_smart_turn_features(trailing_16k: &[f32]) -> Vec<f32> {
    let cache = feature_cache();
    let mut padded = truncate_or_left_pad_8s(trailing_16k);
    zero_mean_unit_variance_normalize(&mut padded);

    let pad = WHISPER_N_FFT / 2;
    let reflected = reflect_pad_centered(&padded, pad);

    let n_bins = WHISPER_N_FFT / 2 + 1;
    let mut mel_spec = vec![0.0f32; WHISPER_N_MELS * SMART_TURN_FRAMES];
    let mut fft_buf = vec![Complex::new(0.0f32, 0.0f32); WHISPER_N_FFT];
    let mut mags = vec![0.0f32; n_bins];

    let mut max_log = f32::NEG_INFINITY;
    for frame_idx in 0..SMART_TURN_FRAMES {
        let start = frame_idx * WHISPER_HOP;
        for i in 0..WHISPER_N_FFT {
            let s = reflected[start + i];
            fft_buf[i] = Complex::new(s * cache.hann[i], 0.0);
        }
        cache.fft.process(&mut fft_buf);
        for (k, c) in fft_buf.iter().take(n_bins).enumerate() {
            mags[k] = c.norm_sqr();
        }
        for mel in 0..WHISPER_N_MELS {
            let mut energy = 0.0f32;
            for k in 0..n_bins {
                energy += cache.mel_bank[mel][k] * mags[k];
            }
            let log_val = energy.max(1e-10).log10();
            if log_val > max_log {
                max_log = log_val;
            }
            mel_spec[mel * SMART_TURN_FRAMES + frame_idx] = log_val;
        }
    }

    let floor = max_log - 8.0;
    for v in &mut mel_spec {
        *v = (v.max(floor) + 4.0) / 4.0;
    }
    mel_spec
}

fn zero_mean_unit_variance_normalize(samples: &mut [f32]) {
    if samples.is_empty() {
        return;
    }
    let n = samples.len() as f64;
    let mean = samples.iter().map(|&s| f64::from(s)).sum::<f64>() / n;
    let var = samples
        .iter()
        .map(|&s| {
            let d = f64::from(s) - mean;
            d * d
        })
        .sum::<f64>()
        / n;
    let std_inv = 1.0 / (var + 1e-7).sqrt();
    for s in samples {
        *s = ((f64::from(*s) - mean) * std_inv) as f32;
    }
}

fn reflect_pad_centered(samples: &[f32], pad: usize) -> Vec<f32> {
    let len = samples.len();
    let mut out = Vec::with_capacity(len + pad * 2);
    for idx in (1..=pad).rev() {
        out.push(samples[idx.min(len - 1)]);
    }
    out.extend_from_slice(samples);
    for idx in 1..=pad {
        let rev = len.saturating_sub(1 + idx);
        out.push(samples[rev]);
    }
    out
}

pub fn truncate_or_left_pad_8s(samples: &[f32]) -> Vec<f32> {
    if samples.len() >= SMART_TURN_SAMPLES {
        samples[samples.len() - SMART_TURN_SAMPLES..].to_vec()
    } else {
        let mut out = vec![0.0f32; SMART_TURN_SAMPLES - samples.len()];
        out.extend_from_slice(samples);
        out
    }
}

/// Slaney mel scale matching `transformers.audio_utils.hertz_to_mel(..., mel_scale="slaney")`.
fn hz_to_mel_slaney(hz: f32) -> f32 {
    const MIN_LOG_HZ: f32 = 1000.0;
    const MIN_LOG_MEL: f32 = 15.0;
    if hz < MIN_LOG_HZ {
        3.0 * hz / 200.0
    } else {
        let logstep = 27.0 / 6.4f32.ln();
        MIN_LOG_MEL + (hz / MIN_LOG_HZ).ln() * logstep
    }
}

fn mel_to_hz_slaney(mel: f32) -> f32 {
    const MIN_LOG_HZ: f32 = 1000.0;
    const MIN_LOG_MEL: f32 = 15.0;
    if mel < MIN_LOG_MEL {
        (200.0 / 3.0) * mel
    } else {
        let logstep = 6.4f32.ln() / 27.0;
        MIN_LOG_HZ * ((mel - MIN_LOG_MEL) * logstep).exp()
    }
}

fn build_whisper_slaney_mel_bank() -> Vec<Vec<f32>> {
    let n_bins = WHISPER_N_FFT / 2 + 1;
    let mel_min = hz_to_mel_slaney(0.0);
    let mel_max = hz_to_mel_slaney((WHISPER_SR / 2) as f32);
    let mut mel_pts = Vec::with_capacity(WHISPER_N_MELS + 2);
    for i in 0..=(WHISPER_N_MELS + 1) {
        let m = mel_min + (mel_max - mel_min) * (i as f32) / ((WHISPER_N_MELS + 1) as f32);
        mel_pts.push(mel_to_hz_slaney(m));
    }

    let mut bank = vec![vec![0.0f32; n_bins]; WHISPER_N_MELS];
    let df = (WHISPER_SR as f32) / (WHISPER_N_FFT as f32);
    for m in 0..WHISPER_N_MELS {
        let f_left = mel_pts[m];
        let f_center = mel_pts[m + 1];
        let f_right = mel_pts[m + 2];
        let norm = 2.0 / (f_right - f_left).max(1e-6);
        for (k, weight) in bank[m].iter_mut().enumerate() {
            let hz = (k as f32) * df;
            if hz >= f_left && hz <= f_center {
                *weight = ((hz - f_left) / (f_center - f_left).max(1e-6)) * norm;
            } else if hz > f_center && hz <= f_right {
                *weight = ((f_right - hz) / (f_right - f_center).max(1e-6)) * norm;
            }
        }
    }
    bank
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_turn_left_pads_short_audio_to_exact_8s() {
        let out = truncate_or_left_pad_8s(&[0.5, -0.5]);
        assert_eq!(out.len(), SMART_TURN_SAMPLES);
        assert_eq!(out[SMART_TURN_SAMPLES - 2], 0.5);
        assert_eq!(out[0], 0.0);
    }

    #[test]
    fn smart_turn_features_match_whisper_slaney_spec() {
        // Check exact Slaney piecewise breakpoint at 1000 Hz = 15.0 mel.
        assert!((hz_to_mel_slaney(1000.0) - 15.0).abs() < 1e-4);
        assert!((mel_to_hz_slaney(hz_to_mel_slaney(4500.0)) - 4500.0).abs() < 1e-2);

        // Digital silence: every bin yields log10(1e-10) = -10.0 -> (-10 + 4)/4 = -1.5.
        let silence_feats = extract_smart_turn_features(&vec![0.0f32; WHISPER_SR]);
        assert_eq!(silence_feats.len(), WHISPER_N_MELS * SMART_TURN_FRAMES);
        assert!(
            silence_feats
                .iter()
                .all(|v| v.is_finite() && (*v + 1.5).abs() < 1e-5)
        );

        // Synthetic vowel-like formant burst in trailing 2 seconds of an 8s window.
        let mut speech_like = vec![0.0f32; 6 * WHISPER_SR];
        for i in 0..(2 * WHISPER_SR) {
            let t = i as f32 / WHISPER_SR as f32;
            let sample = 0.5 * (2.0 * std::f32::consts::PI * 300.0 * t).sin()
                + 0.3 * (2.0 * std::f32::consts::PI * 900.0 * t).sin();
            speech_like.push(sample);
        }
        let speech_feats = extract_smart_turn_features(&speech_like);
        assert_eq!(speech_feats.len(), WHISPER_N_MELS * SMART_TURN_FRAMES);
        assert!(
            speech_feats
                .iter()
                .all(|v| v.is_finite() && *v >= -1.5 && *v <= 2.5)
        );

        // Frame 700 (inside active vowel segment) must exceed silent initial frame 100 in low-mid bins.
        let low_mel_row = 6; // ~400 Hz Slaney bin
        let active_val = speech_feats[low_mel_row * SMART_TURN_FRAMES + 700];
        let silent_val = speech_feats[low_mel_row * SMART_TURN_FRAMES + 100];
        assert!(active_val > silent_val + 0.5);
    }

    #[test]
    fn smart_turn_sigmoid_decision_is_finite_and_calibrated() {
        let incomplete = calibrate_turn_decision(0.14).expect("valid probability");
        assert!(!incomplete.turn_complete);
        assert!((incomplete.completion_probability - 0.14).abs() < 1e-6);

        let complete = calibrate_turn_decision(0.89).expect("valid probability");
        assert!(complete.turn_complete);
        assert!((complete.completion_probability - 0.89).abs() < 1e-6);

        assert!(calibrate_turn_decision(f32::NAN).is_err());
        assert!(calibrate_turn_decision(f32::INFINITY).is_err());
    }
}
