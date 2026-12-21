//! Pluggable `SttProvider` implementations:
//! - Local NVIDIA Parakeet TDT v3 (default 25 European languages + hotwords)
//! - On-demand Local Whisper Large v3 Turbo fallback (99+ languages)
//! - BYOK Cloud STT (`OpenAiTranscribe`, `DeepgramFlux`, `ElevenLabsScribe`)

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::chunked::{
    CHUNK_THRESHOLD_SAMPLES, compress_long_dead_silence_for_whisper, join_window_transcripts,
    normalize_dictation_gain, split_16khz_into_windows,
};
use crate::lifecycle::{ExecutionProvider, FileModelManager, ModelLifecycleManager};
use crate::sherpa_ffi::{
    DecodeDetail, ParakeetDecodingPlan, SherpaOfflineApi, SherpaOfflineRecognizer,
};
use crate::{DiagnosticLevel, ModelId, ResidencyTier, RuntimeDiagnostic, VoiceError};

/// 25 European languages natively handled by Parakeet TDT v3.
const PARAKEET_LANGUAGES: &[&str] = &[
    "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv", "lt", "mt",
    "pl", "pt", "ro", "ru", "sk", "sl", "es", "sv", "uk",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum CloudSttPreset {
    OpenAiTranscribe,
    DeepgramFlux,
    ElevenLabsScribe,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SttRequest {
    pub language_hint: Option<String>,
    /// Up to ~1,000 ranked terms passed into Parakeet hotwords / Cloud keyterms.
    pub hotwords: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptResult {
    pub text: String,
    pub detected_language: Option<String>,
    pub provider_id: String,
    #[specta(type = f64)]
    pub latency_ms: u64,
}

#[async_trait]
pub trait SttProvider: Send + Sync {
    fn id(&self) -> &'static str;
    async fn transcribe_16khz(
        &self,
        samples_16k: &[f32],
        request: &SttRequest,
    ) -> Result<TranscriptResult, VoiceError>;
}

pub fn supports_parakeet_language(hint: Option<&str>) -> bool {
    let Some(code) = hint else {
        return true;
    };
    let primary = code
        .split(['-', '_'])
        .next()
        .unwrap_or(code)
        .to_ascii_lowercase();
    PARAKEET_LANGUAGES.contains(&primary.as_str())
}

fn open_with_ep_fallback<T, F>(
    source: &str,
    mut opener: F,
) -> Result<(T, Option<RuntimeDiagnostic>), VoiceError>
where
    F: FnMut(&str) -> Result<T, VoiceError>,
{
    let candidates = ExecutionProvider::candidates_for_host();
    let mut last_err: Option<VoiceError> = None;
    let mut fallback_diag: Option<RuntimeDiagnostic> = None;

    for (idx, ep) in candidates.iter().enumerate() {
        match opener(ep.sherpa_provider_name()) {
            Ok(val) => {
                if idx > 0 {
                    let prev_name = candidates[idx - 1].sherpa_provider_name();
                    let detail = last_err
                        .as_ref()
                        .map_or_else(String::new, |e| format!(" ({e})"));
                    fallback_diag = Some(RuntimeDiagnostic {
                        level: DiagnosticLevel::Warning,
                        source: source.to_owned(),
                        message: format!(
                            "EP '{prev_name}' unavailable{detail}; fell back to '{}' EP.",
                            ep.sherpa_provider_name()
                        ),
                    });
                }
                return Ok((val, fallback_diag));
            }
            Err(err) => {
                tracing::warn!(
                    source,
                    ep = ep.sherpa_provider_name(),
                    "execution provider initialization failed: {err}"
                );
                last_err = Some(err);
            }
        }
    }
    Err(last_err
        .unwrap_or_else(|| VoiceError::Inference(format!("{source}: no execution provider"))))
}

pub struct LocalParakeetStt {
    models: Arc<FileModelManager>,
    recognizer: tokio::sync::Mutex<Option<Arc<SherpaOfflineRecognizer>>>,
    plan: ParakeetDecodingPlan,
}

impl LocalParakeetStt {
    pub fn new(models: Arc<FileModelManager>) -> Self {
        Self::with_plan(models, ParakeetDecodingPlan::default_cpu())
    }

    /// A recognizer with another decoding plan (for example beam search with
    /// hotwords, used by `moustache-cli bench`).
    pub fn with_plan(models: Arc<FileModelManager>, plan: ParakeetDecodingPlan) -> Self {
        Self {
            models,
            recognizer: tokio::sync::Mutex::new(None),
            plan,
        }
    }

    /// Asynchronously pre-warms Parakeet TDT v3 when already downloaded on disk so
    /// recording start overlaps model cold-start load with user speech.
    pub async fn prewarm(&self) {
        if self
            .models
            .installed_primary_file(ModelId::ParakeetTdtV3Int8)
            .is_none()
        {
            return;
        }
        if let Err(err) = self.get_or_load().await {
            tracing::debug!("Parakeet prewarm skipped: {err}");
        }
    }

    /// Drops the cached Parakeet recognizer handle cleanly.
    pub async fn unload(&self) {
        self.recognizer.lock().await.take();
        self.models.mark_unloaded(ModelId::ParakeetTdtV3Int8);
    }

    async fn get_or_load(
        &self,
    ) -> Result<(Arc<SherpaOfflineRecognizer>, Option<RuntimeDiagnostic>), VoiceError> {
        let mut guard = self.recognizer.lock().await;
        if let Some(rec) = guard.as_ref() {
            self.models.touch(ModelId::ParakeetTdtV3Int8);
            return Ok((Arc::clone(rec), None));
        }
        let dir = self.models.model_dir(ModelId::ParakeetTdtV3Int8);
        let encoder = dir.join("encoder.int8.onnx");
        if !encoder.exists() {
            return Err(VoiceError::ModelMissing("Parakeet TDT v3 INT8".into()));
        }
        let decoder = dir.join("decoder.int8.onnx");
        let joiner = dir.join("joiner.int8.onnx");
        let tokens = dir.join("tokens.txt");
        let plan = self.plan;
        let (rec, diag) = open_with_ep_fallback("parakeet-tdt-v3", |ep| {
            let api = SherpaOfflineApi::load_default()?;
            SherpaOfflineRecognizer::open_parakeet_tdt_with_plan(
                api, &encoder, &decoder, &joiner, &tokens, ep, plan,
            )
        })?;
        let rec = Arc::new(rec);
        self.models
            .mark_loaded(ModelId::ParakeetTdtV3Int8, ResidencyTier::SessionHot);
        *guard = Some(Arc::clone(&rec));
        Ok((rec, diag))
    }

    pub async fn transcribe_16khz_with_diagnostics(
        &self,
        samples_16k: &[f32],
        request: &SttRequest,
    ) -> Result<(TranscriptResult, Option<RuntimeDiagnostic>), VoiceError> {
        let started = Instant::now();
        let (rec, diag) = self.get_or_load().await?;
        let audio = samples_16k.to_vec();
        let hotwords = request.hotwords.clone();
        let silero_path = self.models.installed_primary_file(ModelId::SileroVadV6);
        let (text, lang) = tokio::task::spawn_blocking(move || {
            decode_recognizer_chunked(&rec, &audio, &hotwords, silero_path.as_deref(), false)
        })
        .await
        .map_err(|e| VoiceError::Inference(e.to_string()))??;
        Ok((
            TranscriptResult {
                text,
                detected_language: lang.or_else(|| request.language_hint.clone()),
                provider_id: self.id().to_owned(),
                latency_ms: started.elapsed().as_millis() as u64,
            },
            diag,
        ))
    }
}

impl LocalParakeetStt {
    /// Decodes one meeting segment. Segments that fit one decode call also return
    /// token timings and log-probabilities; longer audio falls back to the
    /// windowed decode without them.
    pub async fn transcribe_segment(
        &self,
        samples_16k: &[f32],
        request: &SttRequest,
    ) -> Result<(TranscriptResult, Option<DecodeDetail>), VoiceError> {
        if samples_16k.len() > CHUNK_THRESHOLD_SAMPLES {
            return self
                .transcribe_16khz_with_diagnostics(samples_16k, request)
                .await
                .map(|(r, _)| (r, None));
        }
        let started = Instant::now();
        let (rec, _) = self.get_or_load().await?;
        let mut audio = samples_16k.to_vec();
        let hotwords = request.hotwords.clone();
        let detail = tokio::task::spawn_blocking(move || {
            let _ = normalize_dictation_gain(&mut audio);
            rec.decode_16khz_detailed(&audio, &hotwords)
        })
        .await
        .map_err(|e| VoiceError::Inference(e.to_string()))??;
        Ok((
            TranscriptResult {
                text: detail.text.clone(),
                detected_language: detail
                    .lang
                    .clone()
                    .or_else(|| request.language_hint.clone()),
                provider_id: self.id().to_owned(),
                latency_ms: started.elapsed().as_millis() as u64,
            },
            Some(detail),
        ))
    }
}

impl LocalWhisperTurboStt {
    /// True when the Whisper weights are on disk. Post-call passes use Whisper
    /// only then; they never start a download.
    pub fn is_installed(&self) -> bool {
        self.models
            .installed_primary_file(ModelId::WhisperLargeV3TurboInt8)
            .is_some()
    }
}

#[async_trait]
impl SttProvider for LocalParakeetStt {
    fn id(&self) -> &'static str {
        "parakeet-tdt-v3"
    }

    async fn transcribe_16khz(
        &self,
        samples_16k: &[f32],
        request: &SttRequest,
    ) -> Result<TranscriptResult, VoiceError> {
        let (res, _) = self
            .transcribe_16khz_with_diagnostics(samples_16k, request)
            .await?;
        Ok(res)
    }
}

pub struct LocalWhisperTurboStt {
    models: Arc<FileModelManager>,
    cached: tokio::sync::Mutex<Option<(Option<String>, Arc<SherpaOfflineRecognizer>)>>,
    last_used: std::sync::Mutex<Option<Instant>>,
}

impl LocalWhisperTurboStt {
    pub fn new(models: Arc<FileModelManager>) -> Self {
        Self {
            models,
            cached: tokio::sync::Mutex::new(None),
            last_used: std::sync::Mutex::new(None),
        }
    }

    fn touch_used(&self) {
        *self.last_used.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }

    /// Unloads the cached Whisper recognizer when idle longer than `ttl` to keep RAM low.
    pub async fn evict_if_idle(&self, ttl: std::time::Duration) -> bool {
        let should_evict = self
            .last_used
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|t| t.elapsed() >= ttl);
        if !should_evict {
            return false;
        }
        let existed = self.cached.lock().await.take().is_some();
        *self.last_used.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if existed {
            self.models.mark_unloaded(ModelId::WhisperLargeV3TurboInt8);
            tracing::info!("unloaded idle Whisper Turbo recognizer");
        }
        existed
    }

    async fn get_or_load(
        &self,
        lang_hint: Option<&str>,
    ) -> Result<(Arc<SherpaOfflineRecognizer>, Option<RuntimeDiagnostic>), VoiceError> {
        let normalized_hint = lang_hint.map(str::to_owned);
        let mut guard = self.cached.lock().await;
        if let Some((cached_lang, rec)) = guard.as_ref()
            && *cached_lang == normalized_hint
        {
            self.models.touch(ModelId::WhisperLargeV3TurboInt8);
            self.touch_used();
            return Ok((Arc::clone(rec), None));
        }
        let dir = self
            .models
            .ensure_downloaded(ModelId::WhisperLargeV3TurboInt8)
            .await?;
        let hint_clone = normalized_hint.clone();
        let (rec, diag) = tokio::task::spawn_blocking(move || {
            open_with_ep_fallback("whisper-large-v3-turbo", |ep| {
                let api = SherpaOfflineApi::load_default()?;
                SherpaOfflineRecognizer::open_whisper_turbo(
                    api,
                    &dir.join("turbo-encoder.int8.onnx"),
                    &dir.join("turbo-decoder.int8.onnx"),
                    &dir.join("turbo-tokens.txt"),
                    hint_clone.as_deref(),
                    ep,
                )
            })
        })
        .await
        .map_err(|e| VoiceError::Inference(e.to_string()))??;
        let rec = Arc::new(rec);
        self.models
            .mark_loaded(ModelId::WhisperLargeV3TurboInt8, ResidencyTier::OnDemandTtl);
        self.touch_used();
        *guard = Some((normalized_hint, Arc::clone(&rec)));
        Ok((rec, diag))
    }

    pub async fn unload(&self) {
        self.cached.lock().await.take();
        *self.last_used.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.models.mark_unloaded(ModelId::WhisperLargeV3TurboInt8);
    }

    pub async fn transcribe_16khz_with_diagnostics(
        &self,
        samples_16k: &[f32],
        request: &SttRequest,
    ) -> Result<(TranscriptResult, Option<RuntimeDiagnostic>), VoiceError> {
        let started = Instant::now();
        let (rec, diag) = self.get_or_load(request.language_hint.as_deref()).await?;
        let audio = samples_16k.to_vec();
        let silero_path = self.models.installed_primary_file(ModelId::SileroVadV6);
        let (text, lang) = tokio::task::spawn_blocking(move || {
            decode_recognizer_chunked(&rec, &audio, &[], silero_path.as_deref(), true)
        })
        .await
        .map_err(|e| VoiceError::Inference(e.to_string()))??;

        Ok((
            TranscriptResult {
                text,
                detected_language: lang.or_else(|| request.language_hint.clone()),
                provider_id: self.id().to_owned(),
                latency_ms: started.elapsed().as_millis() as u64,
            },
            diag,
        ))
    }
}

#[async_trait]
impl SttProvider for LocalWhisperTurboStt {
    fn id(&self) -> &'static str {
        "whisper-large-v3-turbo"
    }

    async fn transcribe_16khz(
        &self,
        samples_16k: &[f32],
        request: &SttRequest,
    ) -> Result<TranscriptResult, VoiceError> {
        let (res, _) = self
            .transcribe_16khz_with_diagnostics(samples_16k, request)
            .await?;
        Ok(res)
    }
}

fn decode_recognizer_chunked(
    rec: &SherpaOfflineRecognizer,
    samples_16k: &[f32],
    hotwords: &[String],
    silero_path: Option<&Path>,
    is_whisper: bool,
) -> Result<(String, Option<String>), VoiceError> {
    if samples_16k.len() <= CHUNK_THRESHOLD_SAMPLES {
        let mut buf = if is_whisper {
            compress_long_dead_silence_for_whisper(samples_16k)
        } else {
            samples_16k.to_vec()
        };
        let _ = normalize_dictation_gain(&mut buf);
        return rec.decode_16khz(&buf, hotwords);
    }
    let windows = split_16khz_into_windows(samples_16k, silero_path);
    if windows.is_empty() {
        return Ok((String::new(), None));
    }
    let mut parts: Vec<(String, bool)> = Vec::with_capacity(windows.len());
    let mut detected_lang = None;
    for win in windows {
        let mut buf = if is_whisper {
            compress_long_dead_silence_for_whisper(&win.samples)
        } else {
            win.samples
        };
        let _ = normalize_dictation_gain(&mut buf);
        let (text, lang) = rec.decode_16khz(&buf, hotwords)?;
        if detected_lang.is_none() {
            detected_lang = lang;
        }
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            parts.push((trimmed.to_owned(), win.split_mid_thought));
        }
    }
    Ok((join_window_transcripts(&parts), detected_lang))
}

pub struct CloudStt {
    preset: CloudSttPreset,
    api_key: String,
    client: reqwest::Client,
}

impl CloudStt {
    pub fn new(preset: CloudSttPreset, api_key: String) -> Self {
        Self {
            preset,
            api_key,
            client: reqwest::Client::new(),
        }
    }
}

#[async_trait]
impl SttProvider for CloudStt {
    fn id(&self) -> &'static str {
        match self.preset {
            CloudSttPreset::OpenAiTranscribe => "openai-transcribe",
            CloudSttPreset::DeepgramFlux => "deepgram-nova3",
            CloudSttPreset::ElevenLabsScribe => "elevenlabs-scribe",
        }
    }

    async fn transcribe_16khz(
        &self,
        samples_16k: &[f32],
        request: &SttRequest,
    ) -> Result<TranscriptResult, VoiceError> {
        if self.api_key.trim().is_empty() {
            return Err(VoiceError::Provider("cloud STT API key is missing".into()));
        }
        let started = Instant::now();
        let wav_bytes = encode_pcm16_wav_16k(samples_16k);

        let text = match self.preset {
            CloudSttPreset::OpenAiTranscribe => {
                let file_part = reqwest::multipart::Part::bytes(wav_bytes)
                    .file_name("audio.wav")
                    .mime_str("audio/wav")
                    .map_err(|e| VoiceError::Provider(e.to_string()))?;
                let mut form = reqwest::multipart::Form::new()
                    .text("model", "gpt-4o-transcribe")
                    .part("file", file_part);
                if let Some(lang) = request.language_hint.as_deref() {
                    form = form.text("language", lang.to_owned());
                }
                if !request.hotwords.is_empty() {
                    let hint_str = request
                        .hotwords
                        .iter()
                        .take(200)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ");
                    form = form.text("prompt", hint_str);
                }
                let resp: serde_json::Value = self
                    .client
                    .post("https://api.openai.com/v1/audio/transcriptions")
                    .bearer_auth(&self.api_key)
                    .multipart(form)
                    .send()
                    .await
                    .map_err(|e| VoiceError::Provider(e.to_string()))?
                    .error_for_status()
                    .map_err(|e| VoiceError::Provider(e.to_string()))?
                    .json()
                    .await
                    .map_err(|e| VoiceError::Provider(e.to_string()))?;
                resp["text"].as_str().unwrap_or_default().to_owned()
            }
            CloudSttPreset::DeepgramFlux => {
                let mut req_builder = self
                    .client
                    .post("https://api.deepgram.com/v1/listen?model=nova-3&smart_format=true")
                    .header("Authorization", format!("Token {}", self.api_key))
                    .header("Content-Type", "audio/wav");
                for term in request.hotwords.iter().take(100) {
                    req_builder = req_builder.query(&[("keyterm", term.as_str())]);
                }
                let resp: serde_json::Value = req_builder
                    .body(wav_bytes)
                    .send()
                    .await
                    .map_err(|e| VoiceError::Provider(e.to_string()))?
                    .error_for_status()
                    .map_err(|e| VoiceError::Provider(e.to_string()))?
                    .json()
                    .await
                    .map_err(|e| VoiceError::Provider(e.to_string()))?;
                resp["results"]["channels"][0]["alternatives"][0]["transcript"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            }
            CloudSttPreset::ElevenLabsScribe => {
                let file_part = reqwest::multipart::Part::bytes(wav_bytes)
                    .file_name("audio.wav")
                    .mime_str("audio/wav")
                    .map_err(|e| VoiceError::Provider(e.to_string()))?;
                let form = reqwest::multipart::Form::new()
                    .text("model_id", "scribe_v2")
                    .part("file", file_part);
                let resp: serde_json::Value = self
                    .client
                    .post("https://api.elevenlabs.io/v1/speech-to-text")
                    .header("xi-api-key", &self.api_key)
                    .multipart(form)
                    .send()
                    .await
                    .map_err(|e| VoiceError::Provider(e.to_string()))?
                    .error_for_status()
                    .map_err(|e| VoiceError::Provider(e.to_string()))?
                    .json()
                    .await
                    .map_err(|e| VoiceError::Provider(e.to_string()))?;
                resp["text"].as_str().unwrap_or_default().to_owned()
            }
        };

        Ok(TranscriptResult {
            text,
            detected_language: request.language_hint.clone(),
            provider_id: self.id().to_owned(),
            latency_ms: started.elapsed().as_millis() as u64,
        })
    }
}

pub fn encode_pcm16_wav_16k(samples: &[f32]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut buf = Vec::with_capacity(44 + data_len as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_len).to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&16_000u32.to_le_bytes());
    buf.extend_from_slice(&(16_000u32 * 2).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        let i16_val = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        buf.extend_from_slice(&i16_val.to_le_bytes());
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_european_to_parakeet_and_cjk_to_whisper_fallback() {
        assert!(supports_parakeet_language(None));
        assert!(supports_parakeet_language(Some("en-US")));
        assert!(supports_parakeet_language(Some("nl")));
        assert!(!supports_parakeet_language(Some("ja")));
        assert!(!supports_parakeet_language(Some("zh-CN")));
    }

    #[test]
    fn encodes_valid_riff_wav_header() {
        let wav = encode_pcm16_wav_16k(&[0.0, 0.5, -0.5]);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 6);
    }
}
