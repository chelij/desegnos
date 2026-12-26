use crate::{ApiKey, CancellationToken, ProviderId, ProviderSettings, TokenUsage, transport::{AnthropicUsage, LlmTransport, chat_usage, reasoning_effort_for_turn, route_suffix, uses_max_completion_tokens}};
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
    pub refusal: Option<String>,
    pub tool_calls: Vec<AgentToolCall>,
    pub finish_reason: Option<String>,
    pub usage: Option<TokenUsage>,
    pub usage_complete: bool,
}

impl AgentTurnResponse {
    pub fn is_refusal(&self) -> bool {
        if self.refusal.is_some() {
            return true;
        }
        self.finish_reason.as_deref().is_some_and(|reason| {
            matches!(
                reason.to_ascii_lowercase().as_str(),
                "refusal"
                    | "content_filter"
                    | "safety"
                    | "prohibited_content"
                    | "blocklist"
                    | "spii"
            )
        })
    }

    pub fn is_length_cutoff(&self) -> bool {
        self.finish_reason.as_deref().is_some_and(|reason| {
            reason.eq_ignore_ascii_case("length") || reason.eq_ignore_ascii_case("max_tokens")
        })
    }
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

fn provider_endpoint_url(provider: ProviderId, settings: &ProviderSettings) -> Result<String, String> {
    if !matches!(provider, ProviderId::Local | ProviderId::Custom)
        && let Some(custom) = settings
            .endpoint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        let suffix = if provider == ProviderId::Anthropic {
            "/messages"
        } else {
            "/chat/completions"
        };
        let validated = crate::providers::validated_endpoint(custom).map_err(|err| err.to_string())?;
        return Ok(route_suffix(&validated, suffix));
    }
    match provider {
        ProviderId::OpencodeGo => Ok("https://opencode.ai/inference/go/openai/v1/chat/completions".to_owned()),
        ProviderId::Openai => Ok("https://api.openai.com/v1/chat/completions".to_owned()),
        ProviderId::Google => Ok("https://generativelanguage.googleapis.com/v1beta/openai/chat/completions".to_owned()),
        ProviderId::Anthropic => Ok("https://api.anthropic.com/v1/messages".to_owned()),
        ProviderId::Openrouter => Ok("https://openrouter.ai/api/v1/chat/completions".to_owned()),
        ProviderId::Deepseek => Ok("https://api.deepseek.com/v1/chat/completions".to_owned()),
        ProviderId::Local => {
            let base = crate::local_endpoint(settings).map_err(|e| e.to_string())?;
            Ok(route_suffix(&base, "/chat/completions"))
        }
        ProviderId::Custom => {
            let base = crate::custom_endpoint(settings).map_err(|e| e.to_string())?;
            Ok(route_suffix(&base, "/chat/completions"))
        }
    }
}

pub(crate) fn build_openai_turn_body(
    provider: ProviderId,
    settings: &ProviderSettings,
    messages: &[Value],
    tools: &[Value],
) -> Value {
    let max_out = settings.max_output_tokens;
    let mut body = json!({
        "model": settings.model,
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if uses_max_completion_tokens(provider, &settings.model) {
        body["max_completion_tokens"] = json!(max_out);
    } else {
        body["max_tokens"] = json!(max_out);
    }
    if !tools.is_empty() {
        body["tools"] = json!(tools);
        body["tool_choice"] = json!("auto");
    }
    if let Some(mapped) = reasoning_effort_for_turn(provider, settings) {
        body["reasoning_effort"] = json!(mapped);
    }
    body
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
        "max_tokens": settings.max_output_tokens,
        "stream": true,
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

    let refusal = (finish_reason.as_deref() == Some("refusal"))
        .then(|| content.clone().unwrap_or_default());
    let usage = AnthropicUsage::default()
        .absorb(&parsed["usage"])
        .map_err(inline_error)?;
    let usage_complete = usage.is_some();

    Ok(AgentTurnResponse {
        content,
        refusal,
        tool_calls,
        finish_reason,
        usage,
        usage_complete,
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

    let refusal = match message.get("refusal") {
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Some(other) if !other.is_null() => Some(other.to_string()),
        _ => None,
    };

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

    let mut finish_reason = parsed
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if refusal.is_some() && matches!(finish_reason.as_deref(), None | Some("stop")) {
        finish_reason = Some("refusal".to_owned());
    }
    let usage = chat_usage(parsed).map_err(inline_error)?;
    let usage_complete = usage.is_some();

    Ok(AgentTurnResponse {
        content,
        refusal,
        tool_calls,
        finish_reason,
        usage,
        usage_complete,
    })
}

#[derive(Default)]
struct PartialToolCall {
    id: String,
    name: String,
    arguments: String,
    extra_content: Option<Value>,
}

#[derive(Default)]
struct OpenAiStreamAssembler {
    content: String,
    refusal: String,
    saw_refusal: bool,
    tool_calls: std::collections::BTreeMap<usize, PartialToolCall>,
    finish_reason: Option<String>,
    usage: Option<TokenUsage>,
    saw_usage: bool,
    saw_event: bool,
}

impl OpenAiStreamAssembler {
    fn feed_data(&mut self, data: &str) -> Result<(), String> {
        let trimmed = data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return Ok(());
        }
        let parsed: Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("AI provider returned invalid SSE JSON: {e}"))?;
        if let Some(err) = parsed.pointer("/error/message").and_then(Value::as_str) {
            return Err(err.to_owned());
        }
        self.saw_event = true;
        if let Some(usage) = chat_usage(&parsed).map_err(inline_error)? {
            self.usage = Some(usage);
            self.saw_usage = true;
        }
        if let Some(choice) = parsed.pointer("/choices/0") {
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str)
                && !reason.is_empty()
            {
                self.finish_reason = Some(reason.to_owned());
            }
            if let Some(delta) = choice.get("delta") {
                if let Some(text) = delta.get("content").and_then(Value::as_str) {
                    self.content.push_str(text);
                }
                match delta.get("refusal") {
                    Some(Value::String(text)) if !text.is_empty() => {
                        self.saw_refusal = true;
                        self.refusal.push_str(text);
                    }
                    Some(other) if !other.is_null() && !other.is_string() => {
                        self.saw_refusal = true;
                        self.refusal.push_str(&other.to_string());
                    }
                    _ => {}
                }
                if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let idx = call
                            .get("index")
                            .and_then(Value::as_u64)
                            .map(|n| n as usize)
                            .unwrap_or_else(|| self.tool_calls.len());
                        let entry = self.tool_calls.entry(idx).or_default();
                        if let Some(id) = call.get("id").and_then(Value::as_str)
                            && !id.is_empty()
                        {
                            entry.id.push_str(id);
                        }
                        if let Some(name) = call.pointer("/function/name").and_then(Value::as_str) {
                            entry.name.push_str(name);
                        }
                        if let Some(args) = call.pointer("/function/arguments").and_then(Value::as_str) {
                            entry.arguments.push_str(args);
                        }
                        if let Some(extra) = call.get("extra_content").filter(|v| !v.is_null()) {
                            entry.extra_content = Some(extra.clone());
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<AgentTurnResponse, String> {
        if !self.saw_event {
            return Err("AI provider returned an empty stream.".to_owned());
        }
        if self.finish_reason.is_none() {
            return Err("AI provider ended the stream before completing the turn.".to_owned());
        }
        let content = {
            let trimmed = self.content.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        };
        let refusal = if self.saw_refusal {
            let trimmed = self.refusal.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        } else {
            None
        };
        let mut finish_reason = self.finish_reason;
        if refusal.is_some() && matches!(finish_reason.as_deref(), None | Some("stop")) {
            finish_reason = Some("refusal".to_owned());
        }
        let tool_calls = self
            .tool_calls
            .into_values()
            .filter(|call| !call.name.is_empty())
            .map(|call| AgentToolCall {
                id: if call.id.is_empty() {
                    format!("call_{}", uuid::Uuid::new_v4().simple())
                } else {
                    call.id
                },
                name: call.name,
                arguments: if call.arguments.is_empty() {
                    "{}".to_owned()
                } else {
                    call.arguments
                },
                extra_content: call.extra_content,
            })
            .collect();
        let usage_complete = self.saw_usage && self.usage.is_some();
        Ok(AgentTurnResponse {
            content,
            refusal,
            tool_calls,
            finish_reason,
            usage: self.usage,
            usage_complete,
        })
    }
}

enum AnthropicStreamBlock {
    Text(String),
    ToolUse {
        id: String,
        name: String,
        partial_json: String,
        initial_input: Option<Value>,
    },
}

#[derive(Default)]
struct AnthropicStreamAssembler {
    blocks: std::collections::BTreeMap<usize, AnthropicStreamBlock>,
    finish_reason: Option<String>,
    counters: AnthropicUsage,
    usage: Option<TokenUsage>,
    saw_delta_usage: bool,
    saw_event: bool,
}

impl AnthropicStreamAssembler {
    fn feed_data(&mut self, data: &str) -> Result<(), String> {
        let trimmed = data.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let parsed: Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("AI provider returned invalid SSE JSON: {e}"))?;
        let event_type = parsed.get("type").and_then(Value::as_str).unwrap_or("");
        match event_type {
            "error" => {
                let msg = parsed
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("Anthropic stream error.");
                return Err(msg.to_owned());
            }
            "message_start" => {
                self.saw_event = true;
                if let Some(reason) = parsed.pointer("/message/stop_reason").and_then(Value::as_str)
                    && !reason.is_empty()
                {
                    self.finish_reason = Some(match reason {
                        "tool_use" => "tool_calls".to_owned(),
                        "end_turn" => "stop".to_owned(),
                        "max_tokens" => "length".to_owned(),
                        other => other.to_owned(),
                    });
                }
                self.usage = self.counters.absorb(&parsed["message"]["usage"]).map_err(inline_error)?;
            }
            "content_block_start" => {
                self.saw_event = true;
                let idx = parsed
                    .get("index")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize)
                    .unwrap_or_else(|| self.blocks.len());
                if let Some(block) = parsed.get("content_block") {
                    match block.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            let initial = block
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            self.blocks.insert(idx, AnthropicStreamBlock::Text(initial));
                        }
                        Some("tool_use") => {
                            let id = block
                                .get("id")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .unwrap_or_else(|| format!("call_{}", uuid::Uuid::new_v4().simple()));
                            let name = block
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_owned();
                            let initial_input = block
                                .get("input")
                                .filter(|v| v.as_object().is_some_and(|m| !m.is_empty()))
                                .cloned();
                            self.blocks.insert(
                                idx,
                                AnthropicStreamBlock::ToolUse {
                                    id,
                                    name,
                                    partial_json: String::new(),
                                    initial_input,
                                },
                            );
                        }
                        _ => {}
                    }
                }
            }
            "content_block_delta" => {
                self.saw_event = true;
                let idx = parsed
                    .get("index")
                    .and_then(Value::as_u64)
                    .map(|n| n as usize)
                    .unwrap_or(0);
                if let Some(delta) = parsed.get("delta") {
                    match delta.get("type").and_then(Value::as_str) {
                        Some("text_delta") => {
                            if let Some(text) = delta.get("text").and_then(Value::as_str) {
                                match self.blocks.get_mut(&idx) {
                                    Some(AnthropicStreamBlock::Text(buf)) => buf.push_str(text),
                                    None => {
                                        self.blocks.insert(
                                            idx,
                                            AnthropicStreamBlock::Text(text.to_owned()),
                                        );
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Some("input_json_delta") => {
                            if let Some(part) = delta.get("partial_json").and_then(Value::as_str)
                                && let Some(AnthropicStreamBlock::ToolUse { partial_json, .. }) =
                                    self.blocks.get_mut(&idx)
                            {
                                partial_json.push_str(part);
                            }
                        }
                        _ => {}
                    }
                }
            }
            "message_delta" => {
                self.saw_event = true;
                if let Some(reason) = parsed.pointer("/delta/stop_reason").and_then(Value::as_str) {
                    self.finish_reason = Some(match reason {
                        "tool_use" => "tool_calls".to_owned(),
                        "end_turn" => "stop".to_owned(),
                        "max_tokens" => "length".to_owned(),
                        other => other.to_owned(),
                    });
                }
                let delta_has_output = parsed
                    .pointer("/usage/output_tokens")
                    .and_then(Value::as_u64)
                    .is_some();
                self.usage = self.counters.absorb(&parsed["usage"]).map_err(inline_error)?;
                if delta_has_output && self.usage.is_some() {
                    self.saw_delta_usage = true;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn finish(self) -> Result<AgentTurnResponse, String> {
        if !self.saw_event {
            return Err("AI provider returned an empty stream.".to_owned());
        }
        if self.finish_reason.is_none() {
            return Err("AI provider ended the stream before completing the turn.".to_owned());
        }
        let mut text_parts = Vec::new();
        let mut tool_calls = Vec::new();
        for block in self.blocks.into_values() {
            match block {
                AnthropicStreamBlock::Text(text) => {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        text_parts.push(trimmed.to_owned());
                    }
                }
                AnthropicStreamBlock::ToolUse {
                    id,
                    name,
                    partial_json,
                    initial_input,
                } => {
                    if name.is_empty() {
                        continue;
                    }
                    let arguments = if !partial_json.trim().is_empty() {
                        partial_json
                    } else if let Some(val) = initial_input {
                        val.to_string()
                    } else {
                        "{}".to_owned()
                    };
                    tool_calls.push(AgentToolCall {
                        id,
                        name,
                        arguments,
                        extra_content: None,
                    });
                }
            }
        }
        let content = (!text_parts.is_empty()).then(|| text_parts.join("\n"));
        let refusal = (self.finish_reason.as_deref() == Some("refusal"))
            .then(|| content.clone().unwrap_or_default());
        let usage_complete = self.saw_delta_usage && self.usage.is_some();
        Ok(AgentTurnResponse {
            content,
            refusal,
            tool_calls,
            finish_reason: self.finish_reason,
            usage: self.usage,
            usage_complete,
        })
    }
}

#[derive(Debug, Clone)]
pub struct TurnFailure {
    pub message: String,
    pub usage: Option<TokenUsage>,
    pub usage_complete: bool,
    pub finish_reason: Option<String>,
    pub charged: bool,
}

impl TurnFailure {
    fn uncharged(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            usage: None,
            usage_complete: false,
            finish_reason: None,
            charged: false,
        }
    }

    fn charged(
        message: impl Into<String>,
        usage: Option<TokenUsage>,
        usage_complete: bool,
        finish_reason: Option<String>,
    ) -> Self {
        Self {
            message: message.into(),
            usage,
            usage_complete,
            finish_reason,
            charged: true,
        }
    }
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
    run_tool_turn_accounted(
        provider,
        settings,
        key,
        session_id,
        messages,
        tools,
        cancellation,
    )
    .await
    .map_err(|err| err.message)
}

pub async fn run_tool_turn_accounted(
    provider: ProviderId,
    settings: &ProviderSettings,
    key: &ApiKey,
    session_id: &str,
    messages: &[Value],
    tools: &[Value],
    cancellation: &CancellationToken,
) -> Result<AgentTurnResponse, TurnFailure> {
    if cancellation.is_cancelled() {
        return Err(TurnFailure::uncharged("Cancelled."));
    }
    let url = provider_endpoint_url(provider, settings).map_err(TurnFailure::uncharged)?;
    let timeout = turn_timeout(provider);
    let client = LlmTransport::client(url.starts_with("https:"))
        .map_err(inline_error)
        .map_err(TurnFailure::uncharged)?;
    let body = if provider == ProviderId::Anthropic {
        build_anthropic_body(settings, messages, tools)
    } else {
        build_openai_turn_body(provider, settings, messages, tools)
    };
    let body = serde_json::to_vec(&body)
        .map_err(|_| TurnFailure::uncharged("Could not encode the AI request."))?;
    // Gemini's official Chat Completions endpoint uses Bearer auth. Native
    // Gemini generation uses its Google API key header and native SSE schema.
    let auth = if provider == ProviderId::Google { ProviderId::Openai } else { provider };
    let deadline = tokio::time::Instant::now() + timeout;
    let policy = crate::retry::RetryPolicy::new(deadline, timeout, MAX_RESPONSE_BYTES);
    let mut response = LlmTransport::send_compatible(
        |payload| LlmTransport::post(&client, &url, auth, key,
            (provider == ProviderId::OpencodeGo).then_some(session_id),
            "text/event-stream, application/json", payload),
        body, key, cancellation, policy, &|_| {},
    )
    .await
    .map_err(inline_error)
    .map_err(TurnFailure::uncharged)?;
    if !response.status().is_success() {
        let error = crate::providers::read_http_error(&mut response, key, cancellation, deadline).await;
        return Err(TurnFailure::uncharged(inline_error(error)));
    }
    if LlmTransport::is_event_stream(&response) {
        let mut openai = OpenAiStreamAssembler::default();
        let mut anthropic = AnthropicStreamAssembler::default();
        let mut saw_key_in_wire = false;
        let mut frames = LlmTransport::sse(
            &mut response, cancellation, deadline, timeout, MAX_RESPONSE_BYTES,
        )
        .map_err(inline_error)
        .map_err(TurnFailure::uncharged)?;
        loop {
            let batch = match frames.next().await {
                Ok(Some(batch)) => batch,
                Ok(None) => break,
                Err(error) => {
                    let (usage, complete, reason) = if provider == ProviderId::Anthropic {
                        (
                            anthropic.usage,
                            anthropic.saw_delta_usage && anthropic.finish_reason.is_some() && anthropic.usage.is_some(),
                            anthropic.finish_reason,
                        )
                    } else {
                        (
                            openai.usage,
                            openai.saw_usage && openai.finish_reason.is_some() && openai.usage.is_some(),
                            openai.finish_reason,
                        )
                    };
                    let msg = if cancellation.is_cancelled() {
                        "Cancelled.".to_owned()
                    } else if saw_key_in_wire {
                        "AI provider returned a credential in its response.".to_owned()
                    } else {
                        crate::scrub_diagnostic_reply(&inline_error(error), Some(key))
                    };
                    return Err(TurnFailure::charged(msg, usage, complete, reason));
                }
            };
            for frame in batch {
                if key.appears_in(&frame.data) {
                    saw_key_in_wire = true;
                }
                let feed_result = if provider == ProviderId::Anthropic {
                    anthropic.feed_data(&frame.data)
                } else {
                    openai.feed_data(&frame.data)
                };
                if let Err(detail) = feed_result {
                    let (usage, complete, reason) = if provider == ProviderId::Anthropic {
                        (
                            anthropic.usage,
                            anthropic.saw_delta_usage && anthropic.finish_reason.is_some() && anthropic.usage.is_some(),
                            anthropic.finish_reason,
                        )
                    } else {
                        (
                            openai.usage,
                            openai.saw_usage && openai.finish_reason.is_some() && openai.usage.is_some(),
                            openai.finish_reason,
                        )
                    };
                    let msg = if saw_key_in_wire || key.appears_in(&detail) {
                        "AI provider returned a credential in its response.".to_owned()
                    } else {
                        crate::scrub_diagnostic_reply(&detail, Some(key))
                    };
                    return Err(TurnFailure::charged(msg, usage, complete, reason));
                }
            }
        }
        let (partial_usage, partial_complete, partial_reason) = if provider == ProviderId::Anthropic {
            (
                anthropic.usage,
                anthropic.saw_delta_usage && anthropic.finish_reason.is_some() && anthropic.usage.is_some(),
                anthropic.finish_reason.clone(),
            )
        } else {
            (
                openai.usage,
                openai.saw_usage && openai.finish_reason.is_some() && openai.usage.is_some(),
                openai.finish_reason.clone(),
            )
        };
        let turn = if provider == ProviderId::Anthropic {
            anthropic.finish()
        } else {
            openai.finish()
        };
        return match turn {
            Ok(turn) => {
                if saw_key_in_wire || turn_contains_key(&turn, key) {
                    let clean_reason = turn
                        .finish_reason
                        .as_deref()
                        .map(|r| crate::scrub_diagnostic_reply(r, Some(key)));
                    Err(TurnFailure::charged(
                        "AI provider returned a credential in its response.",
                        turn.usage,
                        turn.usage_complete,
                        clean_reason,
                    ))
                } else {
                    Ok(turn)
                }
            }
            Err(detail) => {
                let msg = if saw_key_in_wire || key.appears_in(&detail) {
                    "AI provider returned a credential in its response.".to_owned()
                } else {
                    crate::scrub_diagnostic_reply(&detail, Some(key))
                };
                let clean_reason = partial_reason
                    .as_deref()
                    .map(|r| crate::scrub_diagnostic_reply(r, Some(key)));
                Err(TurnFailure::charged(msg, partial_usage, partial_complete, clean_reason))
            }
        };
    }

    let bytes = crate::net::bounded_body(&mut response, MAX_RESPONSE_BYTES, cancellation, deadline)
        .await
        .map_err(|error| TurnFailure::charged(inline_error(error), None, false, None))?;
    let raw_has_key = key.appears_in(&String::from_utf8_lossy(&bytes));
    let parsed: Value = serde_json::from_slice(&bytes).map_err(|_| {
        TurnFailure::charged(
            if raw_has_key {
                "AI provider returned a credential in its response."
            } else {
                "AI provider returned invalid JSON."
            },
            None,
            false,
            None,
        )
    })?;
    let json_has_key = raw_has_key || key.appears_in(&parsed.to_string());
    let turn_res = if provider == ProviderId::Anthropic {
        parse_anthropic_response(&parsed)
    } else {
        parse_openai_response(&parsed)
    };
    let fallback_usage = if provider == ProviderId::Anthropic {
        AnthropicUsage::default().absorb(&parsed["usage"]).ok().flatten()
    } else {
        chat_usage(&parsed).ok().flatten()
    };
    match turn_res {
        Ok(turn) => {
            if json_has_key || turn_contains_key(&turn, key) {
                let clean_reason = turn
                    .finish_reason
                    .as_deref()
                    .map(|r| crate::scrub_diagnostic_reply(r, Some(key)));
                let merged_usage = turn.usage.or(fallback_usage);
                Err(TurnFailure::charged(
                    "AI provider returned a credential in its response.",
                    merged_usage,
                    turn.usage_complete || fallback_usage.is_some(),
                    clean_reason,
                ))
            } else {
                Ok(turn)
            }
        }
        Err(detail) => {
            let msg = if json_has_key || key.appears_in(&detail) {
                "AI provider returned a credential in its response.".to_owned()
            } else {
                crate::scrub_diagnostic_reply(&detail, Some(key))
            };
            Err(TurnFailure::charged(
                msg,
                fallback_usage,
                fallback_usage.is_some(),
                None,
            ))
        }
    }
}

fn inline_error(error: crate::ProviderError) -> String {
    match error.kind {
        crate::ErrorKind::Cancelled => "Cancelled.".to_owned(),
        crate::ErrorKind::Deadline => "Timed out waiting for AI provider.".to_owned(),
        _ => error.to_string(),
    }
}

fn turn_contains_key(turn: &AgentTurnResponse, key: &ApiKey) -> bool {
    turn.content.as_deref().is_some_and(|text| key.appears_in(text))
        || turn.refusal.as_deref().is_some_and(|text| key.appears_in(text))
        || turn.finish_reason.as_deref().is_some_and(|text| key.appears_in(text))
        || turn.tool_calls.iter().any(|call| {
            [&call.id, &call.name, &call.arguments]
                .into_iter()
                .any(|val| key.appears_in(val))
                || call
                    .extra_content
                    .as_ref()
                    .is_some_and(|extra| key.appears_in(&extra.to_string()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sse::SseDecoder;

    fn drain_sse_events(decoder: &mut SseDecoder, bytes: &[u8],
        mut on_data: impl FnMut(&str) -> Result<(), String>) -> Result<(), String> {
        for frame in decoder.push(bytes).map_err(inline_error)? {
            on_data(&frame.data)?;
        }
        Ok(())
    }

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

    #[test]
    fn openai_wire_shape_custom_endpoints_usage_and_redaction() {
        // 1. OpenAI gpt-5 / o3 use max_completion_tokens + reasoning_effort; gpt-4o uses max_tokens and omits reasoning_effort.
        let mut s = ProviderSettings::default();
        s.model = "gpt-5-mini".into();
        s.reasoning_effort = crate::ReasoningEffort::Medium;
        let body = build_openai_turn_body(ProviderId::Openai, &s, &[], &[]);
        assert!(body.get("max_completion_tokens").is_some());
        assert!(body.get("max_tokens").is_none());
        assert_eq!(body["reasoning_effort"], "medium");

        s.model = "gpt-4o".into();
        let body_4o = build_openai_turn_body(ProviderId::Openai, &s, &[], &[]);
        assert!(body_4o.get("max_tokens").is_some());
        assert!(body_4o.get("max_completion_tokens").is_none());
        assert!(body_4o.get("reasoning_effort").is_none());

        // 2. Local/Custom omit reasoning_effort for strict local servers.
        let mut local = ProviderSettings::default();
        local.model = "qwen3-coder".into();
        local.reasoning_effort = crate::ReasoningEffort::High;
        let local_body = build_openai_turn_body(ProviderId::Local, &local, &[], &[]);
        assert!(local_body.get("reasoning_effort").is_none());

        // 3. Custom settings.endpoint overrides default URL for cloud providers.
        let mut custom_oa = ProviderSettings::default();
        custom_oa.endpoint = Some("http://127.0.0.1:9999/v1".into());
        assert_eq!(
            provider_endpoint_url(ProviderId::Openai, &custom_oa).unwrap(),
            "http://127.0.0.1:9999/v1/chat/completions"
        );
        let mut custom_ant = ProviderSettings::default();
        custom_ant.endpoint = Some("http://127.0.0.1:9999/v1".into());
        assert_eq!(
            provider_endpoint_url(ProviderId::Anthropic, &custom_ant).unwrap(),
            "http://127.0.0.1:9999/v1/messages"
        );

        // 4. TokenUsage is parsed from OpenAI and Anthropic responses.
        let oa_parsed = parse_openai_response(&json!({
            "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "Done"}}],
            "usage": {"prompt_tokens": 120, "completion_tokens": 45, "total_tokens": 165}
        }))
        .unwrap();
        assert_eq!(
            oa_parsed.usage,
            Some(TokenUsage {
                input_tokens: 120,
                output_tokens: 45,
                total_tokens: 165
            })
        );
        let ant_parsed = parse_anthropic_response(&json!({
            "stop_reason": "end_turn",
            "content": [{"type": "text", "text": "Done"}],
            "usage": {"input_tokens": 200, "output_tokens": 50}
        }))
        .unwrap();
        assert_eq!(
            ant_parsed.usage,
            Some(TokenUsage {
                input_tokens: 200,
                output_tokens: 50,
                total_tokens: 250
            })
        );

        // 5. Raw API keys and secret tokens are scrubbed from error details.
        let key = ApiKey::new("sk-live-secret-999999".to_string()).unwrap();
        let scrubbed = crate::scrub_diagnostic_reply("Invalid key sk-live-secret-999999 for bearer sk-other-123", Some(&key));
        assert!(!scrubbed.contains("sk-live-secret-999999"), "{scrubbed}");
        assert!(!scrubbed.contains("sk-other-123"), "{scrubbed}");
    }

    #[test]
    fn openai_sse_assembles_fragmented_tool_calls_text_and_thought_signature() {
        let mut decoder = SseDecoder::default();
        let mut asm = OpenAiStreamAssembler::default();
        let chunks = [
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"Checking \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"styles.\",\"tool_calls\":[{\"index\":0,\"id\":\"call_42\",\"type\":\"function\",\"function\":{\"name\":\"patch_\",\"arguments\":\"{\\\"tab\\\":\"},\"extra_content\":{\"google\":{\"thought_signature\":\"sig_xyz\"}}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"code\",\"arguments\":\"\\\"css\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":80,\"completion_tokens\":25,\"total_tokens\":105}}\n\n",
            "data: [DONE]\n\n",
        ];
        for chunk in chunks {
            drain_sse_events(&mut decoder, chunk.as_bytes(), |data| asm.feed_data(data)).unwrap();
        }
        let resp = asm.finish().unwrap();
        assert_eq!(resp.content.as_deref(), Some("Checking styles."));
        assert_eq!(resp.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "call_42");
        assert_eq!(resp.tool_calls[0].name, "patch_code");
        assert_eq!(resp.tool_calls[0].arguments, r#"{"tab":"css"}"#);
        assert_eq!(
            resp.tool_calls[0].extra_content,
            Some(json!({"google": {"thought_signature": "sig_xyz"}}))
        );
        assert_eq!(
            resp.usage,
            Some(TokenUsage {
                input_tokens: 80,
                output_tokens: 25,
                total_tokens: 105
            })
        );
    }

    #[test]
    fn anthropic_sse_assembles_fragmented_input_json_deltas() {
        let mut decoder = SseDecoder::default();
        let mut asm = AnthropicStreamAssembler::default();
        let chunks = [
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":150,\"output_tokens\":1}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Updating CSS.\"}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_9\",\"name\":\"patch_code\",\"input\":{}}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"css\\\":\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\".a{color:red}\\\"}\"}}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":40}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        ];
        for chunk in chunks {
            drain_sse_events(&mut decoder, chunk.as_bytes(), |data| asm.feed_data(data)).unwrap();
        }
        let resp = asm.finish().unwrap();
        assert_eq!(resp.content.as_deref(), Some("Updating CSS."));
        assert_eq!(resp.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].id, "toolu_9");
        assert_eq!(resp.tool_calls[0].name, "patch_code");
        assert_eq!(resp.tool_calls[0].arguments, r#"{"css":".a{color:red}"}"#);
        assert_eq!(
            resp.usage,
            Some(TokenUsage {
                input_tokens: 150,
                output_tokens: 40,
                total_tokens: 190
            })
        );
    }

    #[test]
    fn openai_and_anthropic_refusals_and_length_cutoffs_are_classified_explicitly() {
        let oa_refusal = parse_openai_response(&json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {"role": "assistant", "content": null, "refusal": "Policy block"}
            }]
        }))
        .unwrap();
        assert!(oa_refusal.is_refusal());
        assert!(!oa_refusal.is_length_cutoff());
        assert_eq!(oa_refusal.finish_reason.as_deref(), Some("refusal"));
        assert_eq!(oa_refusal.refusal.as_deref(), Some("Policy block"));

        let oa_empty_refusal_field = parse_openai_response(&json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {"role": "assistant", "content": "Done", "refusal": ""}
            }]
        }))
        .unwrap();
        assert!(!oa_empty_refusal_field.is_refusal());
        assert_eq!(oa_empty_refusal_field.finish_reason.as_deref(), Some("stop"));

        let oa_filter = parse_openai_response(&json!({
            "choices": [{
                "finish_reason": "content_filter",
                "message": {"role": "assistant", "content": null}
            }]
        }))
        .unwrap();
        assert!(oa_filter.is_refusal());

        let mut decoder = SseDecoder::default();
        let mut oa_sse = OpenAiStreamAssembler::default();
        for chunk in [
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"refusal\":\"Cannot \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"refusal\":\"fulfill.\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ] {
            drain_sse_events(&mut decoder, chunk.as_bytes(), |d| oa_sse.feed_data(d)).unwrap();
        }
        let oa_sse_resp = oa_sse.finish().unwrap();
        assert!(oa_sse_resp.is_refusal());
        assert_eq!(oa_sse_resp.finish_reason.as_deref(), Some("refusal"));
        assert_eq!(oa_sse_resp.refusal.as_deref(), Some("Cannot fulfill."));

        let ant_refusal = parse_anthropic_response(&json!({
            "stop_reason": "refusal",
            "content": [{"type": "text", "text": "Declined"}],
            "usage": {"input_tokens": 10, "output_tokens": 2}
        }))
        .unwrap();
        assert!(ant_refusal.is_refusal());
        assert_eq!(ant_refusal.finish_reason.as_deref(), Some("refusal"));

        let mut ant_decoder = SseDecoder::default();
        let mut ant_sse = AnthropicStreamAssembler::default();
        for chunk in [
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":12,\"output_tokens\":0}}}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\"},\"usage\":{\"output_tokens\":1}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        ] {
            drain_sse_events(&mut ant_decoder, chunk.as_bytes(), |d| ant_sse.feed_data(d)).unwrap();
        }
        let ant_sse_resp = ant_sse.finish().unwrap();
        assert!(ant_sse_resp.is_refusal());
        assert_eq!(ant_sse_resp.finish_reason.as_deref(), Some("refusal"));

        let ant_max = parse_anthropic_response(&json!({
            "stop_reason": "max_tokens",
            "content": [{"type": "text", "text": "Cut off"}],
            "usage": {"input_tokens": 10, "output_tokens": 64}
        }))
        .unwrap();
        assert!(ant_max.is_length_cutoff());
    }

    #[test]
    fn sse_preserves_multibyte_utf8_split_at_every_byte_boundary() {
        let sample = "Teks café 🌷";
        let oa_stream = format!(
            "data: {{\"choices\":[{{\"delta\":{{\"role\":\"assistant\",\"content\":\"{sample}\",\"tool_calls\":[{{\"index\":0,\"id\":\"call_u\",\"type\":\"function\",\"function\":{{\"name\":\"patch_code\",\"arguments\":\"{{\\\"html\\\":\\\"{sample}\\\"}}\"}}}}]}}}}]}}\n\ndata: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"tool_calls\"}}]}}\n\ndata: [DONE]\n\n"
        );
        let oa_bytes = oa_stream.as_bytes();
        // Feed 1 byte at a time so every multi-byte UTF-8 character (`é` and `🌷`) is split across chunks.
        let mut decoder = SseDecoder::default();
        let mut oa = OpenAiStreamAssembler::default();
        for &b in oa_bytes {
            drain_sse_events(&mut decoder, &[b], |data| oa.feed_data(data)).unwrap();
        }
        let oa_resp = oa.finish().unwrap();
        assert_eq!(oa_resp.content.as_deref(), Some(sample));
        assert_eq!(oa_resp.tool_calls[0].arguments, format!(r#"{{"html":"{sample}"}}"#));

        let ant_stream = format!(
            "event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n\
             event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"{sample}\"}}}}\n\n\
             event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":1,\"content_block\":{{\"type\":\"tool_use\",\"id\":\"toolu_u\",\"name\":\"patch_code\",\"input\":{{}}}}}}\n\n\
             event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":1,\"delta\":{{\"type\":\"input_json_delta\",\"partial_json\":\"{{\\\"html\\\":\\\"{sample}\\\"}}\"}}}}\n\n\
             event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}}}}\n\n"
        );
        let mut decoder = SseDecoder::default();
        let mut ant = AnthropicStreamAssembler::default();
        for &b in ant_stream.as_bytes() {
            drain_sse_events(&mut decoder, &[b], |data| ant.feed_data(data)).unwrap();
        }
        let ant_resp = ant.finish().unwrap();
        assert_eq!(ant_resp.content.as_deref(), Some(sample));
        assert_eq!(ant_resp.tool_calls[0].arguments, format!(r#"{{"html":"{sample}"}}"#));
    }

    #[tokio::test]
    async fn sse_loopback_preserves_utf8_emoji_split_across_tcp_chunks() {
        use tokio::io::AsyncWriteExt;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let sample = "Teks café 🌷";
        let payload = format!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{sample}\"}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n"
        );
        let bytes = payload.into_bytes();
        // Split right in the middle of the 4-byte 🌷 emoji (F0 9F 8C B7).
        let tulip_pos = bytes.windows(4).position(|w| w == "🌷".as_bytes()).unwrap();
        let split_at = tulip_pos + 2;
        let part1 = bytes[..split_at].to_vec();
        let part2 = bytes[split_at..].to_vec();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 2048];
            let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut req_buf).await;
            let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
            socket.write_all(header.as_bytes()).await.unwrap();
            socket
                .write_all(format!("{:x}\r\n", part1.len()).as_bytes())
                .await
                .unwrap();
            socket.write_all(&part1).await.unwrap();
            socket.write_all(b"\r\n").await.unwrap();
            socket.flush().await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            socket
                .write_all(format!("{:x}\r\n", part2.len()).as_bytes())
                .await
                .unwrap();
            socket.write_all(&part2).await.unwrap();
            socket.write_all(b"\r\n0\r\n\r\n").await.unwrap();
            socket.flush().await.unwrap();
        });

        let mut settings = ProviderSettings::default();
        settings.endpoint = Some(format!("http://{addr}/v1"));
        settings.model = "test-model".into();
        let key = ApiKey::new("sk-test-key-1234".to_string()).unwrap();
        let resp = run_tool_turn(
            ProviderId::Local,
            &settings,
            &key,
            "ses_utf8",
            &[json!({"role": "user", "content": "hi"})],
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(resp.content.as_deref(), Some(sample));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn sse_requests_include_usage_and_retries_without_stream_options_on_400() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            // 1st request: assert stream_options.include_usage is present, return 400 rejecting it.
            let (mut s1, _) = listener.accept().await.unwrap();
            let mut buf1 = [0u8; 4096];
            let n1 = s1.read(&mut buf1).await.unwrap();
            let req1 = String::from_utf8_lossy(&buf1[..n1]);
            assert!(req1.contains("\"include_usage\":true"), "req1: {req1}");
            let err_body = r#"{"error":{"message":"Unknown parameter: stream_options"}}"#;
            let resp1 = format!(
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                err_body.len(),
                err_body
            );
            s1.write_all(resp1.as_bytes()).await.unwrap();
            drop(s1);

            // 2nd request: assert stream_options was stripped, return valid SSE.
            let (mut s2, _) = listener.accept().await.unwrap();
            let mut buf2 = [0u8; 4096];
            let n2 = s2.read(&mut buf2).await.unwrap();
            let req2 = String::from_utf8_lossy(&buf2[..n2]);
            assert!(!req2.contains("stream_options"), "req2: {req2}");
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Retried OK\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
            let resp2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sse.len(),
                sse
            );
            s2.write_all(resp2.as_bytes()).await.unwrap();
        });

        let mut settings = ProviderSettings::default();
        settings.endpoint = Some(format!("http://{addr}/v1"));
        settings.model = "test-model".into();
        let key = ApiKey::new("sk-test-key-1234".to_string()).unwrap();
        let resp = run_tool_turn(
            ProviderId::Local,
            &settings,
            &key,
            "ses_stream_opts",
            &[json!({"role": "user", "content": "hi"})],
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(resp.content.as_deref(), Some("Retried OK"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn sse_stream_respects_mid_stream_cancellation() {
        use tokio::io::AsyncWriteExt;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let cancel = CancellationToken::new();
        let cancel_server = cancel.clone();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut req_buf).await;
            let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
            let _ = socket.write_all(header.as_bytes()).await;
            let first = "data: {\"choices\":[{\"delta\":{\"content\":\"Hello\"}}]}\n\n";
            let chunk = format!("{:x}\r\n{}\r\n", first.len(), first);
            let _ = socket.write_all(chunk.as_bytes()).await;
            let _ = socket.flush().await;
            tokio::time::sleep(Duration::from_millis(60)).await;
            cancel_server.cancel();
            tokio::time::sleep(Duration::from_secs(2)).await;
        });

        let mut settings = ProviderSettings::default();
        settings.endpoint = Some(format!("http://{addr}/v1"));
        settings.model = "test-model".into();
        let key = ApiKey::new("sk-test-key-1234".to_string()).unwrap();
        let err = run_tool_turn(
            ProviderId::Local,
            &settings,
            &key,
            "ses_cancel",
            &[json!({"role": "user", "content": "hi"})],
            &[],
            &cancel,
        )
        .await
        .unwrap_err();
        assert_eq!(err, "Cancelled.");
        server.abort();
    }

    #[test]
    fn whitespace_only_sse_refusal_matches_json_normal_stop() {
        let mut assembler = OpenAiStreamAssembler::default();
        assembler
            .feed_data(r#"{"choices":[{"delta":{"refusal":"   ","content":"Updated."},"finish_reason":null}]}"#)
            .unwrap();
        assembler
            .feed_data(r#"{"choices":[{"delta":{"refusal":"\n\t"},"finish_reason":"stop"}]}"#)
            .unwrap();
        let turn = assembler.finish().unwrap();
        assert_eq!(turn.refusal, None);
        assert_eq!(turn.finish_reason.as_deref(), Some("stop"));
        assert!(!turn.is_refusal());
        assert_eq!(turn.content.as_deref(), Some("Updated."));

        let json_turn = parse_openai_response(&json!({
            "choices": [{
                "message": {"role": "assistant", "content": "Updated.", "refusal": "   "},
                "finish_reason": "stop"
            }]
        }))
        .unwrap();
        assert_eq!(json_turn.refusal, None);
        assert_eq!(json_turn.finish_reason.as_deref(), Some("stop"));
        assert!(!json_turn.is_refusal());
    }

    #[tokio::test]
    async fn split_chunk_sse_and_json_credential_echo_preserve_charged_usage_without_leaking_key() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            // 1. JSON refusal echoing full key
            let (mut s1, _) = listener.accept().await.unwrap();
            let mut b1 = [0u8; 4096];
            let _ = s1.read(&mut b1).await;
            let json_body = r#"{"choices":[{"message":{"role":"assistant","content":null,"refusal":"Blocked key sk-secret-echo-987654"},"finish_reason":"stop"}],"usage":{"prompt_tokens":40,"completion_tokens":10,"total_tokens":50}}"#;
            let r1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                json_body.len(),
                json_body
            );
            s1.write_all(r1.as_bytes()).await.unwrap();
            drop(s1);

            // 2. SSE refusal splitting key across two delta chunks
            let (mut s2, _) = listener.accept().await.unwrap();
            let mut b2 = [0u8; 4096];
            let _ = s2.read(&mut b2).await;
            let sse_body = concat!(
                "data: {\"choices\":[{\"delta\":{\"refusal\":\"Echo sk-secret-\"},\"finish_reason\":null}]}\n\n",
                "data: {\"choices\":[{\"delta\":{\"refusal\":\"echo-987654\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":60,\"completion_tokens\":15,\"total_tokens\":75}}\n\n",
                "data: [DONE]\n\n"
            );
            let r2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                sse_body.len(),
                sse_body
            );
            s2.write_all(r2.as_bytes()).await.unwrap();
        });

        let mut settings = ProviderSettings::default();
        settings.endpoint = Some(format!("http://{addr}/v1"));
        settings.model = "test-model".into();
        let key = ApiKey::new("sk-secret-echo-987654".to_string()).unwrap();

        let err1 = run_tool_turn_accounted(
            ProviderId::Custom,
            &settings,
            &key,
            "ses_echo_1",
            &[json!({"role": "user", "content": "hi"})],
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(err1.charged);
        assert_eq!(err1.usage.map(|u| u.total_tokens), Some(50));
        assert_eq!(err1.finish_reason.as_deref(), Some("refusal"));
        assert!(!err1.message.contains("sk-secret-echo-987654"));

        let err2 = run_tool_turn_accounted(
            ProviderId::Custom,
            &settings,
            &key,
            "ses_echo_2",
            &[json!({"role": "user", "content": "hi"})],
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(err2.charged);
        assert!(err2.usage_complete);
        assert_eq!(err2.usage.map(|u| u.total_tokens), Some(75));
        assert_eq!(err2.finish_reason.as_deref(), Some("refusal"));
        assert!(!err2.message.contains("sk-secret-echo-987654"));

        server.await.unwrap();
    }

    #[tokio::test]
    async fn anthropic_mid_stream_eof_marks_provisional_message_start_usage_incomplete() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let partial_sse = concat!(
                "event: message_start\n",
                "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":600,\"output_tokens\":0}}}\n\n",
                "event: content_block_start\n",
                "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                "event: content_block_delta\n",
                "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Drafting hero...\"}}\n\n"
            );
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                partial_sse.len(),
                partial_sse
            );
            sock.write_all(head.as_bytes()).await.unwrap();
        });

        let mut settings = ProviderSettings::default();
        settings.endpoint = Some(format!("http://{addr}/v1"));
        settings.model = "claude-sonnet-4-5".into();
        settings.spending_limit_usd = 0.01;
        settings.pricing = Some(crate::ModelPricing {
            model: "claude-sonnet-4-5".into(),
            input_usd_per_million: 3.0,
            output_usd_per_million: 15.0,
            request_usd: 0.0,
            image_usd: 0.0,
        });
        let key = ApiKey::new("sk-ant-partial-eof-key".into()).unwrap();

        let err = run_tool_turn_accounted(
            ProviderId::Anthropic,
            &settings,
            &key,
            "ses_ant_eof",
            &[json!({"role": "user", "content": "Design 3 options"})],
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(err.charged);
        assert_eq!(err.finish_reason, None);
        assert_eq!(
            err.usage,
            Some(TokenUsage {
                input_tokens: 600,
                output_tokens: 0,
                total_tokens: 600,
            })
        );
        assert!(
            !err.usage_complete,
            "provisional message_start usage without message_delta must be marked incomplete"
        );

        let mut token_spend = crate::LlmSpend::new(&settings);
        token_spend.record_accounted(err.usage, err.usage_complete);
        let stop = token_spend
            .stop_before("variation 2")
            .expect("incomplete token usage must latch spending-cap uncertainty");
        assert!(stop.contains("did not report token usage"), "unexpected stop reason: {stop}");

        // Flat-fee-only and free-model controls remain unaffected by missing output token deltas.
        let mut flat_settings = settings.clone();
        flat_settings.pricing = Some(crate::ModelPricing {
            model: "claude-sonnet-4-5".into(),
            input_usd_per_million: 0.0,
            output_usd_per_million: 0.0,
            request_usd: 0.004,
            image_usd: 0.0,
        });
        let mut flat_spend = crate::LlmSpend::new(&flat_settings);
        flat_spend.record_accounted(err.usage, err.usage_complete);
        assert_eq!(flat_spend.stop_before("variation 2"), None);

        server.await.unwrap();
    }
}
