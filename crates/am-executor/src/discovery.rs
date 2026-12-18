//! 从上游接口拉取可用模型列表并提取上下文窗口、最大输出与模态能力。

use std::collections::HashSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use am_core::config::ExecutorConfig;

use crate::security::validate_upstream_base_url;
use crate::state::ExecutorError;

const MAX_MODELS_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredModel {
    pub id: String,
    pub display_name: String,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub supports_thinking: Option<bool>,
    pub supports_images: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FetchModelsResult {
    pub ok: bool,
    pub endpoint: String,
    pub models: Vec<DiscoveredModel>,
    pub message: String,
}

pub fn build_models_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    for suffix in ["/chat/completions", "/responses", "/messages"] {
        if let Some(prefix) = trimmed.strip_suffix(suffix) {
            return format!("{prefix}/models");
        }
    }
    if trimmed.ends_with("/v1") || trimmed.ends_with("/v1beta") {
        format!("{trimmed}/models")
    } else {
        format!("{trimmed}/v1/models")
    }
}

pub async fn fetch_models(cfg: &ExecutorConfig) -> Result<FetchModelsResult, ExecutorError> {
    let validated_base =
        validate_upstream_base_url(&cfg.base_url).map_err(ExecutorError::Invalid)?;
    let primary_url = build_models_url(&validated_base);
    let fallback_url = (!validated_base.ends_with("/v1")
        && !validated_base.ends_with("/v1beta")
        && !validated_base.ends_with("/chat/completions")
        && !validated_base.ends_with("/responses")
        && !validated_base.ends_with("/messages"))
    .then(|| format!("{validated_base}/models"));

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| ExecutorError::Invalid(e.to_string()))?;

    let is_anthropic = matches!(
        cfg.protocol.trim().to_ascii_lowercase().as_str(),
        "anthropic" | "anthropic-messages"
    );

    let first = fetch_models_once(&client, &primary_url, &cfg.api_key, is_anthropic).await;
    match first {
        Ok(models) => {
            let count = models.len();
            Ok(FetchModelsResult {
                ok: true,
                endpoint: primary_url,
                models,
                message: format!("Fetched {count} model(s)"),
            })
        }
        Err((Some(404), _)) if fallback_url.is_some() => {
            let fb = fallback_url.unwrap_or_default();
            match fetch_models_once(&client, &fb, &cfg.api_key, is_anthropic).await {
                Ok(models) => {
                    let count = models.len();
                    Ok(FetchModelsResult {
                        ok: true,
                        endpoint: fb,
                        models,
                        message: format!("Fetched {count} model(s)"),
                    })
                }
                Err((status, msg)) => Ok(FetchModelsResult {
                    ok: false,
                    endpoint: fb,
                    models: Vec::new(),
                    message: format_fetch_error(status, &msg),
                }),
            }
        }
        Err((status, msg)) => Ok(FetchModelsResult {
            ok: false,
            endpoint: primary_url,
            models: Vec::new(),
            message: format_fetch_error(status, &msg),
        }),
    }
}

fn format_fetch_error(status: Option<u16>, msg: &str) -> String {
    match status {
        Some(401) => "Upstream rejected credentials (HTTP 401)".to_string(),
        Some(403) => "Upstream denied access (HTTP 403)".to_string(),
        Some(404) => "Upstream does not expose a /models listing endpoint (HTTP 404)".to_string(),
        Some(code) => format!("Upstream returned HTTP {code}: {msg}"),
        None => msg.to_string(),
    }
}

async fn fetch_models_once(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
    is_anthropic: bool,
) -> Result<Vec<DiscoveredModel>, (Option<u16>, String)> {
    let mut req = client.get(url);
    let key = api_key.trim();
    if is_anthropic {
        req = req.header("anthropic-version", "2023-06-01");
        if !key.is_empty() {
            req = req.header("x-api-key", key);
        }
    } else if !key.is_empty() {
        req = req.bearer_auth(key);
    }

    let mut resp = req
        .send()
        .await
        .map_err(|e| (None, format!("Connection failed: {e}")))?;
    let status = resp.status();
    if !status.is_success() {
        let code = status.as_u16();
        let text = resp.text().await.unwrap_or_default();
        let snippet: String = text.trim().chars().take(180).collect();
        return Err((Some(code), snippet));
    }

    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| (None, format!("Failed to read model listing: {e}")))?
    {
        if buf.len() + chunk.len() > MAX_MODELS_RESPONSE_BYTES {
            return Err((
                None,
                "Model listing exceeded 4 MiB response limit".to_string(),
            ));
        }
        buf.extend_from_slice(&chunk);
    }

    let payload: Value = serde_json::from_slice(&buf).map_err(|_| {
        (
            None,
            "Upstream model listing was not valid JSON".to_string(),
        )
    })?;

    parse_models_payload(&payload).map_err(|msg| (None, msg))
}

pub fn parse_models_payload(payload: &Value) -> Result<Vec<DiscoveredModel>, String> {
    let entries: &[Value] = if let Some(arr) = payload.as_array() {
        arr
    } else if let Some(obj) = payload.as_object() {
        if obj.get("success").and_then(Value::as_bool) == Some(false) {
            return Err("Upstream reported unsuccessful model discovery".to_string());
        }
        let mut found = None;
        for key in ["data", "models", "result"] {
            if let Some(arr) = obj.get(key).and_then(Value::as_array) {
                found = Some(arr.as_slice());
                break;
            }
        }
        found.unwrap_or(&[])
    } else {
        return Err("Unsupported model listing format".to_string());
    };

    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for raw in entries {
        if let Some(model) = parse_discovered_model(raw) {
            if seen.insert(model.id.clone()) {
                models.push(model);
            }
        }
    }
    models.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(models)
}

fn parse_discovered_model(raw: &Value) -> Option<DiscoveredModel> {
    let owned_obj = match raw {
        Value::Object(map) => map,
        Value::String(id) => {
            let clean = id.trim();
            if clean.is_empty() || is_non_chat_category(&clean.to_ascii_lowercase()) {
                return None;
            }
            return Some(DiscoveredModel {
                id: clean.to_string(),
                display_name: clean.to_string(),
                context_window: None,
                max_output_tokens: None,
                supports_thinking: None,
                supports_images: None,
            });
        }
        _ => return None,
    };

    let raw_id = pick_string(owned_obj, &["id", "name", "model"])?;
    let id = raw_id
        .strip_prefix("models/")
        .unwrap_or(&raw_id)
        .to_string();

    let extra_cat =
        pick_string(owned_obj, &["type", "task", "pipeline_tag", "sub_type"]).unwrap_or_default();
    let category = format!("{id} {extra_cat}").to_ascii_lowercase();
    if is_non_chat_category(&category) {
        return None;
    }

    let display_name = pick_string(owned_obj, &["display_name", "displayName", "name"])
        .unwrap_or_else(|| id.clone());

    let mut context_window = pick_u64(
        owned_obj,
        &[
            "contextWindow",
            "context_window",
            "context_length",
            "max_context_length",
            "inputTokenLimit",
        ],
    );
    let mut max_output_tokens = pick_u64(
        owned_obj,
        &[
            "maxTokens",
            "max_tokens",
            "max_output_tokens",
            "maxOutputTokens",
            "outputTokenLimit",
        ],
    );
    if max_output_tokens.is_none() {
        if let Some(top) = owned_obj.get("top_provider").and_then(Value::as_object) {
            max_output_tokens = pick_u64(top, &["max_completion_tokens", "max_output_tokens"]);
        }
    }
    if let Some(limits) = owned_obj.get("limits").and_then(Value::as_object) {
        if context_window.is_none() {
            context_window = pick_u64(limits, &["context", "context_window", "input"]);
        }
        if max_output_tokens.is_none() {
            max_output_tokens = pick_u64(limits, &["output", "max_output_tokens"]);
        }
    }

    let mut supports_thinking = owned_obj.get("reasoning").and_then(Value::as_bool);
    if supports_thinking.is_none() {
        if let Some(params) = owned_obj
            .get("supported_parameters")
            .and_then(Value::as_array)
        {
            if params.iter().any(|p| {
                p.as_str()
                    .is_some_and(|s| matches!(s, "reasoning" | "reasoning_effort"))
            }) {
                supports_thinking = Some(true);
            }
        }
    }

    let inputs_val = owned_obj
        .get("inputs")
        .or_else(|| owned_obj.get("input_modalities"))
        .or_else(|| owned_obj.get("inputModalities"))
        .or_else(|| {
            owned_obj
                .get("architecture")
                .and_then(|a| a.get("input_modalities"))
        });
    let supports_images = inputs_val.and_then(Value::as_array).map(|arr| {
        arr.iter()
            .filter_map(Value::as_str)
            .any(|s| s.trim().eq_ignore_ascii_case("image"))
    });

    Some(DiscoveredModel {
        id,
        display_name,
        context_window,
        max_output_tokens,
        supports_thinking,
        supports_images,
    })
}

fn pick_string(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(s) = obj.get(*k).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn pick_u64(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<u64> {
    for k in keys {
        match obj.get(*k) {
            Some(Value::Number(n)) => {
                if let Some(v) = n.as_u64().filter(|&v| v > 0) {
                    return Some(v);
                }
            }
            Some(Value::String(s)) => {
                if let Ok(v) = s.trim().parse::<u64>() {
                    if v > 0 {
                        return Some(v);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn is_non_chat_category(category: &str) -> bool {
    for non_chat in [
        "embedding",
        "rerank",
        "moderation",
        "text-to-speech",
        "speech-to-text",
        "audio-transcription",
        "whisper",
        "imagen",
        "veo",
        "dall-e",
    ] {
        if category.contains(non_chat) {
            return true;
        }
    }
    category
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| matches!(tok, "aqa" | "tts" | "embed" | "embeddings"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builds_expected_models_urls() {
        assert_eq!(
            build_models_url("https://api.deepseek.com"),
            "https://api.deepseek.com/v1/models"
        );
        assert_eq!(
            build_models_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            build_models_url("https://relay.example.com/v1/chat/completions"),
            "https://relay.example.com/v1/models"
        );
        assert_eq!(
            build_models_url("https://api.anthropic.com/v1/messages"),
            "https://api.anthropic.com/v1/models"
        );
    }

    #[test]
    fn filters_non_chat_and_extracts_metadata() {
        let payload = json!({
            "data": [
                { "id": "text-embedding-3-large" },
                { "id": "whisper-1" },
                {
                    "id": "deepseek-reasoner",
                    "display_name": "DeepSeek Reasoner",
                    "context_length": 128000,
                    "top_provider": { "max_completion_tokens": 32768 },
                    "supported_parameters": ["reasoning", "tools"],
                    "architecture": { "input_modalities": ["text", "image"] }
                },
                { "id": "deepseek-chat" }
            ]
        });

        let models = parse_models_payload(&payload).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "deepseek-chat");
        assert_eq!(models[1].id, "deepseek-reasoner");
        assert_eq!(models[1].context_window, Some(128000));
        assert_eq!(models[1].max_output_tokens, Some(32768));
        assert_eq!(models[1].supports_thinking, Some(true));
        assert_eq!(models[1].supports_images, Some(true));
    }
}
