//! First-class BYOK LLM presets (`Anthropic`, `OpenRouter`, `Ollama`) + OS Keychain
//! storage + global "Use Anthropic for All" mode with per-rule overrides.

use std::time::Instant;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::json;
use specta::Type;

use crate::VoiceError;

const KEYRING_SERVICE: &str = "com.moustache.desktop";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, Default)]
#[serde(rename_all = "snake_case")]
pub enum LlmPreset {
    #[default]
    Anthropic,
    OpenRouter,
    Ollama,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum LlmTask {
    DictationCleanup,
    AppRuleFormatting,
    CorrectionDisambiguation,
    MeetingNotesSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct LlmConfig {
    /// Global one-switch mode: a single Anthropic API key & model drives every
    /// `LlmTask` unless an `AppRule` explicitly overrides preset/model.
    pub use_anthropic_for_all: bool,
    pub preset: LlmPreset,
    pub model: String,
    pub base_url: Option<String>,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            use_anthropic_for_all: false,
            preset: LlmPreset::Anthropic,
            model: "claude-sonnet-4-5".into(),
            base_url: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmRequest {
    pub task: LlmTask,
    pub system_prompt: String,
    pub user_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmResponse {
    pub text: String,
    pub provider_id: &'static str,
    pub latency_ms: u64,
}

#[async_trait]
pub trait LlmProvider: Send + Sync {
    fn preset(&self) -> LlmPreset;
    async fn complete(&self, request: &LlmRequest) -> Result<LlmResponse, VoiceError>;
}

pub fn keyring_account_name(preset: LlmPreset) -> &'static str {
    match preset {
        LlmPreset::Anthropic => "api_key_anthropic",
        LlmPreset::OpenRouter => "api_key_openrouter",
        LlmPreset::Ollama => "api_key_ollama",
    }
}

pub fn save_api_key(account: &str, secret: &str) -> Result<(), VoiceError> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, account)
        .map_err(|e| VoiceError::Provider(format!("keyring init failed: {e}")))?;
    if secret.trim().is_empty() {
        let _ = entry.delete_credential();
        return Ok(());
    }
    entry
        .set_password(secret.trim())
        .map_err(|e| VoiceError::Provider(format!("keyring store failed: {e}")))
}

pub fn read_api_key(account: &str) -> Option<String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, account).ok()?;
    entry.get_password().ok().filter(|s| !s.trim().is_empty())
}

pub struct AnthropicProvider {
    api_key: String,
    model: String,
    client: reqwest::Client,
}

impl AnthropicProvider {
    pub fn new(api_key: String, model: String) -> Self {
        Self {
            api_key,
            model,
            client: reqwest::Client::new(),
        }
    }
}

#[async_trait]
impl LlmProvider for AnthropicProvider {
    fn preset(&self) -> LlmPreset {
        LlmPreset::Anthropic
    }

    async fn complete(&self, request: &LlmRequest) -> Result<LlmResponse, VoiceError> {
        if self.api_key.trim().is_empty() {
            return Err(VoiceError::Provider(
                "Anthropic API key not configured".into(),
            ));
        }
        let started = Instant::now();
        let body = json!({
            "model": self.model,
            "max_tokens": 1024,
            "system": request.system_prompt,
            "messages": [{"role": "user", "content": request.user_text}],
        });
        let resp: serde_json::Value = self
            .client
            .post("https://api.anthropic.com/v1/messages")
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&body)
            .send()
            .await
            .map_err(|e| VoiceError::Provider(e.to_string()))?
            .error_for_status()
            .map_err(|e| VoiceError::Provider(e.to_string()))?
            .json()
            .await
            .map_err(|e| VoiceError::Provider(e.to_string()))?;

        let text = resp["content"]
            .as_array()
            .and_then(|arr| arr.iter().find(|b| b["type"] == "text"))
            .and_then(|b| b["text"].as_str())
            .unwrap_or_default()
            .trim()
            .to_owned();

        Ok(LlmResponse {
            text,
            provider_id: "anthropic",
            latency_ms: started.elapsed().as_millis() as u64,
        })
    }
}

pub struct OpenAiCompatProvider {
    preset: LlmPreset,
    endpoint: String,
    api_key: Option<String>,
    model: String,
    client: reqwest::Client,
}

impl OpenAiCompatProvider {
    pub fn openrouter(api_key: String, model: String) -> Self {
        Self {
            preset: LlmPreset::OpenRouter,
            endpoint: "https://openrouter.ai/api/v1/chat/completions".into(),
            api_key: Some(api_key),
            model,
            client: reqwest::Client::new(),
        }
    }

    pub fn ollama(base_url: Option<&str>, model: String) -> Self {
        let base = base_url
            .unwrap_or("http://127.0.0.1:11434")
            .trim_end_matches('/');
        Self {
            preset: LlmPreset::Ollama,
            endpoint: format!("{base}/v1/chat/completions"),
            api_key: None,
            model,
            client: reqwest::Client::new(),
        }
    }
}

#[async_trait]
impl LlmProvider for OpenAiCompatProvider {
    fn preset(&self) -> LlmPreset {
        self.preset
    }

    async fn complete(&self, request: &LlmRequest) -> Result<LlmResponse, VoiceError> {
        let started = Instant::now();
        let body = json!({
            "model": self.model,
            "temperature": 0.1,
            "messages": [
                {"role": "system", "content": request.system_prompt},
                {"role": "user", "content": request.user_text}
            ]
        });
        let mut req = self.client.post(&self.endpoint).json(&body);
        if let Some(key) = self.api_key.as_deref() {
            if key.trim().is_empty() {
                return Err(VoiceError::Provider(
                    "OpenRouter API key not configured".into(),
                ));
            }
            req = req
                .bearer_auth(key)
                .header("HTTP-Referer", "https://github.com/chillyhtpt/moustache")
                .header("X-Title", "Moustache");
        }
        let resp: serde_json::Value = req
            .send()
            .await
            .map_err(|e| VoiceError::Provider(e.to_string()))?
            .error_for_status()
            .map_err(|e| VoiceError::Provider(e.to_string()))?
            .json()
            .await
            .map_err(|e| VoiceError::Provider(e.to_string()))?;

        let text = resp["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();

        Ok(LlmResponse {
            text,
            provider_id: match self.preset {
                LlmPreset::OpenRouter => "openrouter",
                LlmPreset::Ollama => "ollama",
                LlmPreset::Anthropic => "anthropic",
            },
            latency_ms: started.elapsed().as_millis() as u64,
        })
    }
}

/// Resolves which `(LlmPreset, model)` handles `task` given global config + optional per-rule override.
pub fn resolve_llm_target(
    global: &LlmConfig,
    override_preset: Option<LlmPreset>,
    override_model: Option<&str>,
) -> (LlmPreset, String) {
    if let Some(preset) = override_preset {
        let model = override_model
            .filter(|m| !m.trim().is_empty())
            .unwrap_or(&global.model)
            .to_owned();
        return (preset, model);
    }
    if global.use_anthropic_for_all {
        let model = if global.model.trim().is_empty() {
            "claude-sonnet-4-5".to_owned()
        } else {
            global.model.clone()
        };
        return (LlmPreset::Anthropic, model);
    }
    (global.preset, global.model.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_anthropic_for_all_routes_every_task_unless_rule_overrides() {
        let cfg = LlmConfig {
            use_anthropic_for_all: true,
            preset: LlmPreset::Ollama,
            model: "claude-sonnet-4-5".into(),
            base_url: None,
        };
        assert_eq!(
            resolve_llm_target(&cfg, None, None),
            (LlmPreset::Anthropic, "claude-sonnet-4-5".into())
        );
        assert_eq!(
            resolve_llm_target(
                &cfg,
                Some(LlmPreset::OpenRouter),
                Some("openai/gpt-4o-mini")
            ),
            (LlmPreset::OpenRouter, "openai/gpt-4o-mini".into())
        );
    }
}
