use crate::{ApiKey, CancellationToken, ProviderId, ProviderSettings};
use image::ImageReader;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io::Cursor, time::Duration};

const TURN_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone)]
pub struct AgentTurnResponse {
    pub content: Option<String>,
    pub tool_calls: Vec<AgentToolCall>,
    pub finish_reason: Option<String>,
}

pub fn png_to_preview_data_uri(png_bytes: &[u8], max_edge: u32) -> Option<String> {
    let picture = ImageReader::new(Cursor::new(png_bytes))
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let scaled = if picture.width().max(picture.height()) > max_edge {
        picture.resize(max_edge, max_edge, image::imageops::FilterType::Triangle)
    } else {
        picture
    };
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80)
        .encode_image(&scaled.to_rgb8())
        .ok()?;
    Some(desegnos_core::limits::image_data_uri("image/jpeg", &jpeg))
}

fn chat_completions_url(provider: ProviderId, settings: &ProviderSettings) -> Result<String, String> {
    let base = match provider {
        ProviderId::OpencodeGo => "https://opencode.ai/inference/go".to_owned(),
        ProviderId::Openai => "https://api.openai.com/v1".to_owned(),
        ProviderId::Openrouter => "https://openrouter.ai/api/v1".to_owned(),
        ProviderId::Deepseek => "https://api.deepseek.com/v1".to_owned(),
        ProviderId::Local => crate::local_endpoint(settings)
            .map_err(|e| e.to_string())?
            .trim_end_matches('/')
            .to_owned(),
        ProviderId::Custom => crate::custom_endpoint(settings)
            .map_err(|e| e.to_string())?
            .trim_end_matches('/')
            .to_owned(),
        _ => {
            return Err(format!(
                "Inline tool-calling edits are not yet wired for {provider:?}. Switch to OpenCode Go, OpenAI, OpenRouter, DeepSeek, Local, or Custom API."
            ));
        }
    };
    Ok(if provider == ProviderId::OpencodeGo {
        format!("{base}/openai/v1/chat/completions")
    } else {
        format!("{base}/chat/completions")
    })
}

pub async fn run_tool_turn(
    provider: ProviderId,
    settings: &ProviderSettings,
    key: &ApiKey,
    messages: &[Value],
    tools: &[Value],
    cancellation: &CancellationToken,
) -> Result<AgentTurnResponse, String> {
    if cancellation.is_cancelled() {
        return Err("Cancelled.".into());
    }
    let url = chat_completions_url(provider, settings)?;
    let https_only = !matches!(provider, ProviderId::Local | ProviderId::Custom);
    let client = crate::net::hardened_client(https_only)
        .connect_timeout(crate::net::CONNECT_TIMEOUT)
        .timeout(TURN_TIMEOUT)
        .build()
        .map_err(|_| "Could not start the AI HTTP client.".to_owned())?;

    let mut body = json!({
        "model": settings.model,
        "messages": messages,
        "stream": false,
        "max_tokens": settings.max_output_tokens.max(4096),
    });
    if !tools.is_empty() {
        body["tools"] = json!(tools);
        body["tool_choice"] = json!("auto");
    }
    if settings.reasoning_effort.as_str() != "none" {
        body["reasoning_effort"] = json!(settings.reasoning_effort.as_str());
    }
    let body_bytes = serde_json::to_vec(&body).map_err(|e| format!("Could not encode request: {e}"))?;

    let mut req = client
        .post(&url)
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .header("authorization", format!("Bearer {}", key.expose()))
        .body(body_bytes);
    if provider == ProviderId::OpencodeGo {
        req = req.header(
            "x-opencode-session",
            format!("ses_{}", uuid::Uuid::new_v4().simple()),
        );
    }

    let response = tokio::select! {
        _ = cancellation.cancelled() => return Err("Cancelled.".into()),
        res = req.send() => res.map_err(|e| format!("Network error reaching AI provider: {e}"))?,
    };
    let status = response.status();
    let bytes = tokio::select! {
        _ = cancellation.cancelled() => return Err("Cancelled.".into()),
        res = response.bytes() => res.map_err(|e| format!("Interrupted while reading AI reply: {e}"))?,
    };
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err("AI reply exceeded size limit.".into());
    }
    if !status.is_success() {
        let preview = String::from_utf8_lossy(&bytes);
        let detail = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| {
                v.pointer("/error/message")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| preview.chars().take(240).collect());
        return Err(format!("AI provider returned HTTP {status}: {detail}"));
    }

    let parsed: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("AI provider returned invalid JSON: {e}"))?;
    let message = parsed
        .pointer("/choices/0/message")
        .ok_or_else(|| "AI provider returned no message.".to_owned())?;

    let content = message
        .get("content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned);

    let mut tool_calls = Vec::new();
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
        for call in calls {
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("call_{}", uuid::Uuid::new_v4().simple()));
            let Some(name) = call.pointer("/function/name").and_then(Value::as_str) else {
                continue;
            };
            let arguments = match call.pointer("/function/arguments") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => "{}".to_owned(),
            };
            tool_calls.push(AgentToolCall {
                id,
                name: name.to_owned(),
                arguments,
            });
        }
    }

    let finish_reason = parsed
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        .map(str::to_owned);

    Ok(AgentTurnResponse {
        content,
        tool_calls,
        finish_reason,
    })
}
