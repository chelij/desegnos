use crate::{ApiKey, CancellationToken, ProviderId, ProviderSettings};
use image::ImageReader;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io::Cursor, time::Duration};

const TURN_TIMEOUT: Duration = Duration::from_secs(180);
const LOCAL_TURN_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

fn turn_timeout(provider: ProviderId) -> Duration {
    if matches!(provider, ProviderId::Local | ProviderId::Custom) {
        LOCAL_TURN_TIMEOUT
    } else {
        TURN_TIMEOUT
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_content: Option<Value>,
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

const ANTHROPIC_API_VERSION: &str = "2023-06-01";

fn provider_endpoint_url(provider: ProviderId, settings: &ProviderSettings) -> Result<String, String> {
    match provider {
        ProviderId::OpencodeGo => Ok("https://opencode.ai/inference/go/openai/v1/chat/completions".to_owned()),
        ProviderId::Openai => Ok("https://api.openai.com/v1/chat/completions".to_owned()),
        ProviderId::Google => Ok("https://generativelanguage.googleapis.com/v1beta/openai/chat/completions".to_owned()),
        ProviderId::Anthropic => Ok("https://api.anthropic.com/v1/messages".to_owned()),
        ProviderId::Openrouter => Ok("https://openrouter.ai/api/v1/chat/completions".to_owned()),
        ProviderId::Deepseek => Ok("https://api.deepseek.com/v1/chat/completions".to_owned()),
        ProviderId::Local => {
            let base = crate::local_endpoint(settings)
                .map_err(|e| e.to_string())?
                .trim_end_matches('/')
                .to_owned();
            Ok(format!("{base}/chat/completions"))
        }
        ProviderId::Custom => {
            let base = crate::custom_endpoint(settings)
                .map_err(|e| e.to_string())?
                .trim_end_matches('/')
                .to_owned();
            Ok(format!("{base}/chat/completions"))
        }
    }
}

fn data_uri_to_anthropic_image(url: &str) -> Option<Value> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let media_type = meta.strip_suffix(";base64")?;
    if media_type.is_empty() || data.is_empty() {
        return None;
    }
    Some(json!({
        "type": "image",
        "source": {
            "type": "base64",
            "media_type": media_type,
            "data": data,
        }
    }))
}

fn push_anthropic_user_blocks(out: &mut Vec<Value>, blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.get("role").and_then(Value::as_str) == Some("user")
        && let Some(arr) = last.get_mut("content").and_then(Value::as_array_mut)
    {
        arr.extend(blocks);
        return;
    }
    out.push(json!({ "role": "user", "content": blocks }));
}

fn build_anthropic_body(settings: &ProviderSettings, messages: &[Value], tools: &[Value]) -> Value {
    let mut system_parts: Vec<String> = Vec::new();
    let mut translated: Vec<Value> = Vec::new();

    for msg in messages {
        let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
        match role {
            "system" => {
                if let Some(text) = msg.get("content").and_then(Value::as_str)
                    && !text.trim().is_empty()
                {
                    system_parts.push(text.to_owned());
                }
            }
            "user" => {
                let mut blocks = Vec::new();
                match msg.get("content") {
                    Some(Value::String(text)) => {
                        blocks.push(json!({ "type": "text", "text": text }));
                    }
                    Some(Value::Array(parts)) => {
                        for part in parts {
                            match part.get("type").and_then(Value::as_str) {
                                Some("text") => {
                                    if let Some(text) = part.get("text").and_then(Value::as_str) {
                                        blocks.push(json!({ "type": "text", "text": text }));
                                    }
                                }
                                Some("image_url") => {
                                    if let Some(url) = part.pointer("/image_url/url").and_then(Value::as_str)
                                        && let Some(img) = data_uri_to_anthropic_image(url)
                                    {
                                        blocks.push(img);
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
                push_anthropic_user_blocks(&mut translated, blocks);
            }
            "assistant" => {
                let mut blocks = Vec::new();
                if let Some(text) = msg.get("content").and_then(Value::as_str)
                    && !text.is_empty()
                {
                    blocks.push(json!({ "type": "text", "text": text }));
                }
                if let Some(calls) = msg.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let id = call
                            .get("id")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("toolu_{}", uuid::Uuid::new_v4().simple()));
                        let Some(name) = call.pointer("/function/name").and_then(Value::as_str) else {
                            continue;
                        };
                        let input = match call.pointer("/function/arguments") {
                            Some(Value::String(raw)) => serde_json::from_str::<Value>(raw)
                                .ok()
                                .filter(Value::is_object)
                                .unwrap_or_else(|| json!({})),
                            Some(obj) if obj.is_object() => obj.clone(),
                            _ => json!({}),
                        };
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": id,
                            "name": name,
                            "input": input,
                        }));
                    }
                }
                if !blocks.is_empty() {
                    translated.push(json!({ "role": "assistant", "content": blocks }));
                }
            }
            "tool" => {
                let tool_use_id = msg
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let content = match msg.get("content") {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => String::new(),
                };
                push_anthropic_user_blocks(
                    &mut translated,
                    vec![json!({
                        "type": "tool_result",
                        "tool_use_id": tool_use_id,
                        "content": content,
                    })],
                );
            }
            _ => {}
        }
    }

    let mut body = json!({
        "model": settings.model,
        "messages": translated,
        "max_tokens": settings.max_output_tokens.max(4096),
    });
    if !system_parts.is_empty() {
        body["system"] = json!(system_parts.join("\n\n"));
    }
    if !tools.is_empty() {
        let anthropic_tools: Vec<Value> = tools
            .iter()
            .filter_map(|tool| {
                let func = tool.get("function")?;
                let name = func.get("name")?.as_str()?;
                let description = func.get("description").and_then(Value::as_str).unwrap_or("");
                let input_schema = func
                    .get("parameters")
                    .cloned()
                    .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
                Some(json!({
                    "name": name,
                    "description": description,
                    "input_schema": input_schema,
                }))
            })
            .collect();
        if !anthropic_tools.is_empty() {
            body["tools"] = json!(anthropic_tools);
            body["tool_choice"] = json!({ "type": "auto" });
        }
    }
    body
}

fn parse_anthropic_response(parsed: &Value) -> Result<AgentTurnResponse, String> {
    let blocks = parsed
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| "AI provider returned no content.".to_owned())?;

    let mut text_parts = Vec::new();
    let mut tool_calls = Vec::new();
    for block in blocks {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        text_parts.push(trimmed.to_owned());
                    }
                }
            }
            Some("tool_use") => {
                let id = block
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("call_{}", uuid::Uuid::new_v4().simple()));
                let Some(name) = block.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let arguments = block
                    .get("input")
                    .map(Value::to_string)
                    .unwrap_or_else(|| "{}".to_owned());
                tool_calls.push(AgentToolCall {
                    id,
                    name: name.to_owned(),
                    arguments,
                    extra_content: None,
                });
            }
            _ => {}
        }
    }

    let content = (!text_parts.is_empty()).then(|| text_parts.join("\n"));
    let finish_reason = parsed.get("stop_reason").and_then(Value::as_str).map(|r| match r {
        "tool_use" => "tool_calls".to_owned(),
        "end_turn" => "stop".to_owned(),
        "max_tokens" => "length".to_owned(),
        other => other.to_owned(),
    });

    Ok(AgentTurnResponse {
        content,
        tool_calls,
        finish_reason,
    })
}

fn parse_openai_response(parsed: &Value) -> Result<AgentTurnResponse, String> {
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
            let extra_content = call.get("extra_content").filter(|v| !v.is_null()).cloned();
            tool_calls.push(AgentToolCall {
                id,
                name: name.to_owned(),
                arguments,
                extra_content,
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

pub async fn run_tool_turn(
    provider: ProviderId,
    settings: &ProviderSettings,
    key: &ApiKey,
    session_id: &str,
    messages: &[Value],
    tools: &[Value],
    cancellation: &CancellationToken,
) -> Result<AgentTurnResponse, String> {
    if cancellation.is_cancelled() {
        return Err("Cancelled.".into());
    }
    let url = provider_endpoint_url(provider, settings)?;
    let https_only = !matches!(provider, ProviderId::Local | ProviderId::Custom);
    let timeout = turn_timeout(provider);
    let client = crate::net::hardened_client(https_only)
        .connect_timeout(crate::net::CONNECT_TIMEOUT)
        .timeout(timeout)
        .build()
        .map_err(|_| "Could not start the AI HTTP client.".to_owned())?;

    let body = if provider == ProviderId::Anthropic {
        build_anthropic_body(settings, messages, tools)
    } else {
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
        let effort = settings.reasoning_effort.as_str();
        if effort != "none" {
            let mapped = if provider == ProviderId::Google {
                match effort {
                    "minimal" => "low",
                    "xhigh" => "high",
                    other => other,
                }
            } else {
                effort
            };
            body["reasoning_effort"] = json!(mapped);
        }
        body
    };
    let body_bytes = serde_json::to_vec(&body).map_err(|e| format!("Could not encode request: {e}"))?;

    let mut req = client
        .post(&url)
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .body(body_bytes);
    if provider == ProviderId::Anthropic {
        req = req
            .header("x-api-key", key.expose())
            .header("anthropic-version", ANTHROPIC_API_VERSION);
    } else {
        req = req.header("authorization", format!("Bearer {}", key.expose()));
    }
    if provider == ProviderId::OpencodeGo {
        req = req.header("x-opencode-session", session_id);
    }

    let deadline = tokio::time::Instant::now() + timeout;
    let policy = crate::retry::RetryPolicy::new(deadline, timeout, MAX_RESPONSE_BYTES);
    let mut response = crate::retry::send(req, cancellation, policy, &|_| {})
        .await
        .map_err(|err| match err.kind {
            crate::ErrorKind::Cancelled => "Cancelled.".to_owned(),
            crate::ErrorKind::Deadline => "Timed out waiting for AI provider.".to_owned(),
            _ => format!("Network error reaching AI provider: {err}"),
        })?;
    let status = response.status();
    if let Some(len) = response.content_length()
        && len > MAX_RESPONSE_BYTES as u64
    {
        return Err(format!(
            "AI reply exceeded size limit ({len} bytes > max {MAX_RESPONSE_BYTES} bytes)."
        ));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = tokio::select! {
        biased;
        _ = cancellation.cancelled() => return Err("Cancelled.".into()),
        res = response.chunk() => res.map_err(|e| format!("Interrupted while reading AI reply: {e}"))?,
    } {
        let next_len = bytes.len().saturating_add(chunk.len());
        if next_len > MAX_RESPONSE_BYTES {
            return Err(format!(
                "AI reply exceeded size limit ({next_len} bytes > max {MAX_RESPONSE_BYTES} bytes)."
            ));
        }
        bytes.extend_from_slice(&chunk);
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
    if provider == ProviderId::Anthropic {
        parse_anthropic_response(&parsed)
    } else {
        parse_openai_response(&parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_resolves_an_inline_endpoint() {
        for provider in [
            ProviderId::Openai,
            ProviderId::Anthropic,
            ProviderId::Google,
            ProviderId::Openrouter,
            ProviderId::Deepseek,
            ProviderId::OpencodeGo,
            ProviderId::Custom,
            ProviderId::Local,
        ] {
            let settings = provider.defaults();
            let url = provider_endpoint_url(provider, &settings)
                .unwrap_or_else(|e| panic!("{provider:?} failed: {e}"));
            assert!(url.starts_with("http://") || url.starts_with("https://"));
        }
        assert_eq!(
            provider_endpoint_url(ProviderId::Google, &ProviderId::Google.defaults()).unwrap(),
            "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
        );
        assert_eq!(
            provider_endpoint_url(ProviderId::Anthropic, &ProviderId::Anthropic.defaults()).unwrap(),
            "https://api.anthropic.com/v1/messages"
        );
    }

    #[test]
    fn anthropic_request_and_response_round_trip_tools_and_images() {
        let settings = ProviderId::Anthropic.defaults();
        let messages = vec![
            json!({"role": "system", "content": "Be concise."}),
            json!({"role": "user", "content": [
                {"type": "text", "text": "Fix button"},
                {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64,AAAA"}}
            ]}),
            json!({"role": "assistant", "content": "Checking", "tool_calls": [
                {"id": "call_1", "type": "function", "function": {"name": "read_code", "arguments": "{\"tab\":\"css\"}"}}
            ]}),
            json!({"role": "tool", "tool_call_id": "call_1", "content": ".btn { color: red; }"}),
        ];
        let tools = vec![json!({
            "type": "function",
            "function": {
                "name": "read_code",
                "description": "Read layout code",
                "parameters": {"type": "object", "properties": {"tab": {"type": "string"}}}
            }
        })];

        let body = build_anthropic_body(&settings, &messages, &tools);
        assert_eq!(body["system"], "Be concise.");
        assert_eq!(body["tools"][0]["name"], "read_code");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(body["messages"][0]["content"][1]["type"], "image");
        assert_eq!(body["messages"][0]["content"][1]["source"]["media_type"], "image/jpeg");
        assert_eq!(body["messages"][1]["content"][1]["type"], "tool_use");
        assert_eq!(body["messages"][1]["content"][1]["input"]["tab"], "css");
        assert_eq!(body["messages"][2]["role"], "user");
        assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
        assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "call_1");

        let reply = json!({
            "content": [
                {"type": "text", "text": "Updated."},
                {"type": "tool_use", "id": "toolu_2", "name": "patch_code", "input": {"css": "x"}}
            ],
            "stop_reason": "tool_use"
        });
        let parsed = parse_anthropic_response(&reply).unwrap();
        assert_eq!(parsed.content.as_deref(), Some("Updated."));
        assert_eq!(parsed.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(parsed.tool_calls.len(), 1);
        assert_eq!(parsed.tool_calls[0].id, "toolu_2");
        assert_eq!(parsed.tool_calls[0].name, "patch_code");
        assert_eq!(parsed.tool_calls[0].arguments, r#"{"css":"x"}"#);
        assert_eq!(parsed.tool_calls[0].extra_content, None);
    }

    #[test]
    fn openai_response_preserves_gemini_thought_signature_and_leaves_unsigned_siblings_none() {
        let reply = json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [
                        {
                            "id": "call_signed",
                            "type": "function",
                            "function": {"name": "read_code", "arguments": "{\"tab\":\"html\"}"},
                            "extra_content": {"google": {"thought_signature": "opaque_sig_123"}}
                        },
                        {
                            "id": "call_unsigned",
                            "type": "function",
                            "function": {"name": "read_code", "arguments": "{\"tab\":\"css\"}"}
                        }
                    ]
                }
            }]
        });
        let parsed = parse_openai_response(&reply).unwrap();
        assert_eq!(parsed.tool_calls.len(), 2);
        assert_eq!(parsed.tool_calls[0].id, "call_signed");
        assert_eq!(
            parsed.tool_calls[0].extra_content,
            Some(json!({"google": {"thought_signature": "opaque_sig_123"}}))
        );
        assert_eq!(parsed.tool_calls[1].id, "call_unsigned");
        assert_eq!(parsed.tool_calls[1].extra_content, None);
    }
}
