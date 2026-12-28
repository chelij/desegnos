use crate::{ApiKey, CancellationToken, ProviderId, ProviderSettings, TokenUsage, transport::{LlmTransport, reasoning_effort_for_turn, route_suffix, uses_max_completion_tokens}};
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

fn is_refusal_reason(reason: Option<&str>) -> bool {
    reason.is_some_and(|reason| {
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

fn is_length_reason(reason: Option<&str>) -> bool {
    reason.is_some_and(|reason| {
        reason.eq_ignore_ascii_case("length") || reason.eq_ignore_ascii_case("max_tokens")
    })
}

impl AgentTurnResponse {
    pub fn is_refusal(&self) -> bool {
        self.refusal.is_some() || is_refusal_reason(self.finish_reason.as_deref())
    }

    pub fn is_length_cutoff(&self) -> bool {
        is_length_reason(self.finish_reason.as_deref())
    }

    /// True only when the provider reported an explicit, recognized clean
    /// completion or tool-call terminal state matching the turn payload.
    pub fn is_clean_completion(&self) -> bool {
        if self.is_refusal() || self.is_length_cutoff() {
            return false;
        }
        let Some(reason) = self.finish_reason.as_deref() else {
            return false;
        };
        let lower = reason.to_ascii_lowercase();
        if self.tool_calls.is_empty() {
            matches!(lower.as_str(), "stop" | "end_turn" | "stop_sequence")
        } else {
            matches!(
                lower.as_str(),
                "tool_calls" | "tool_use" | "function_call" | "stop" | "end_turn"
            )
        }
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

fn is_clean_reason_token(reason: &str) -> bool {
    matches!(
        reason.to_ascii_lowercase().as_str(),
        "stop" | "end_turn" | "stop_sequence" | "tool_calls" | "tool_use" | "function_call"
    )
}

fn record_stream_finish_reason(
    slot: &mut Option<String>,
    conflict: &mut bool,
    incoming: &str,
) {
    let trimmed = incoming.trim();
    if trimmed.is_empty() {
        return;
    }
    match slot.as_deref() {
        None => *slot = Some(trimmed.to_owned()),
        Some(existing) if existing.eq_ignore_ascii_case(trimmed) => {}
        Some(existing) => {
            *conflict = true;
            // Never allow a later clean stop reason to overwrite an earlier
            // non-clean reason (refusal, content_filter, length, unknown).
            // Conversely, if an earlier clean reason is followed by a non-clean
            // reason, retain the non-clean reason for truthful diagnostics.
            if is_clean_reason_token(existing) && !is_clean_reason_token(trimmed) {
                *slot = Some(trimmed.to_owned());
            }
        }
    }
}

fn reason_priority(reason: &str) -> u8 {
    if is_refusal_reason(Some(reason)) {
        4
    } else if is_length_reason(Some(reason)) {
        3
    } else if !is_clean_reason_token(reason) {
        2
    } else {
        1
    }
}

fn pick_higher_priority_reason(current: Option<String>, candidate: Option<String>) -> Option<String> {
    match (current, candidate) {
        (None, c) => c,
        (cur, None) => cur,
        (Some(cur), Some(cand)) => {
            if reason_priority(&cand) > reason_priority(&cur) {
                Some(cand)
            } else {
                Some(cur)
            }
        }
    }
}

fn parse_reason_field(raw: Option<&Value>, anthropic: bool) -> Result<Option<String>, String> {
    match raw {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else if anthropic {
                Ok(Some(normalize_anthropic_stop_reason(trimmed)))
            } else {
                Ok(Some(trimmed.to_owned()))
            }
        }
        Some(_) => Err("AI provider returned an invalid stop reason value.".to_owned()),
    }
}

fn extract_error_reason(err_obj: &Value, anthropic: bool) -> Option<String> {
    let mut best: Option<String> = None;
    for key in ["finish_reason", "stop_reason", "code", "type"] {
        if let Some(raw) = err_obj.get(key).and_then(Value::as_str) {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let normalized = if anthropic {
                normalize_anthropic_stop_reason(trimmed)
            } else {
                trimmed.to_owned()
            };
            if is_refusal_reason(Some(normalized.as_str()))
                || is_length_reason(Some(normalized.as_str()))
                || matches!(key, "finish_reason" | "stop_reason")
            {
                best = pick_higher_priority_reason(best, Some(normalized));
            }
        }
    }
    best
}

fn error_message_with_reason(raw_msg: &str, reason: Option<&str>) -> String {
    if is_refusal_reason(reason) {
        format!("The AI provider refused this request ({raw_msg}).")
    } else if is_length_reason(reason) {
        format!(
            "The AI ran out of output tokens ({raw_msg}). Try raising Max output tokens in Settings → AI or simplifying the request."
        )
    } else {
        raw_msg.to_owned()
    }
}

fn conflict_terminal_message(reason: Option<&str>) -> String {
    if is_refusal_reason(reason) {
        "No changes applied. The AI provider refused this request (conflicting terminal status).".into()
    } else if is_length_reason(reason) {
        "No changes applied. The AI ran out of output tokens (conflicting terminal status). Try raising Max output tokens in Settings → AI or simplifying the request.".into()
    } else {
        "No changes applied. The AI provider returned conflicting terminal stop reasons.".into()
    }
}

struct ParsedTurn {
    turn: AgentTurnResponse,
    usage_error: Option<String>,
    terminal_conflict: bool,
    protocol_error: Option<String>,
}

struct ParseFailure {
    message: String,
    usage: Option<TokenUsage>,
    usage_complete: bool,
    finish_reason: Option<String>,
}

fn malformed_usage_message() -> String {
    inline_error(crate::ProviderError::new(
        crate::ErrorKind::Malformed,
        crate::SubmissionOutcome::Unknown,
    ))
}

/// Authoritative per-turn OpenAI-compatible usage ledger.
/// Validates per-component monotonic counters across JSON and SSE frames,
/// never lets a later contradictory/malformed frame overwrite known subtotals,
/// and latches `corrupted` so incomplete/contradictory streams cannot report
/// `usage_complete = true`.
#[derive(Default)]
struct OpenAiUsageTracker {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    total_tokens: Option<u64>,
    corrupted: bool,
    saw_terminal_complete: bool,
    error: Option<String>,
}

impl OpenAiUsageTracker {
    fn mark_corrupted(&mut self) {
        self.corrupted = true;
        self.saw_terminal_complete = false;
        if self.error.is_none() {
            self.error = Some(malformed_usage_message());
        }
    }

    fn absorb_counter(
        target: &mut Option<u64>,
        primary: Option<&Value>,
        alternate: Option<&Value>,
    ) -> (Option<u64>, bool) {
        let mut parsed_vals = Vec::new();
        let mut had_key = false;
        let mut valid = true;
        for raw in [primary, alternate].into_iter().flatten() {
            had_key = true;
            if let Some(v) = raw.as_u64() {
                parsed_vals.push(v);
            } else {
                valid = false;
            }
        }
        if !had_key {
            return (None, true);
        }
        if parsed_vals.len() == 2 && parsed_vals[0] != parsed_vals[1] {
            valid = false;
        }
        let Some(&best) = parsed_vals.iter().max() else {
            return (None, false);
        };
        if target.is_some_and(|prev| best < prev) {
            // Decreasing cumulative counter is a contradiction; preserve prior maximum.
            return (Some(best), false);
        }
        *target = Some(best);
        (Some(best), valid)
    }

    fn absorb(&mut self, value: &Value, is_terminal: bool) {
        let Some(usage_val) = value.get("usage") else {
            return;
        };
        if usage_val.is_null() {
            return;
        }
        let Some(usage) = usage_val.as_object() else {
            self.mark_corrupted();
            return;
        };
        if usage.is_empty() {
            return;
        }

        let (frame_in, in_ok) = Self::absorb_counter(
            &mut self.input_tokens,
            usage.get("prompt_tokens"),
            usage.get("input_tokens"),
        );
        let (frame_out, out_ok) = Self::absorb_counter(
            &mut self.output_tokens,
            usage.get("completion_tokens"),
            usage.get("output_tokens"),
        );

        let mut total_ok = true;
        let cum_counted = self
            .input_tokens
            .unwrap_or(0)
            .checked_add(self.output_tokens.unwrap_or(0));
        if cum_counted.is_none() {
            total_ok = false;
        }
        let frame_counted = match (frame_in, frame_out) {
            (Some(i), Some(o)) => i.checked_add(o),
            _ => None,
        };
        if frame_in.is_some() && frame_out.is_some() && frame_counted.is_none() {
            total_ok = false;
        }

        if let Some(raw_total) = usage.get("total_tokens") {
            if let Some(v) = raw_total.as_u64() {
                let mut ok = true;
                if self.total_tokens.is_some_and(|prev| v < prev) {
                    ok = false;
                }
                if frame_counted.is_some_and(|counted| v < counted) {
                    ok = false;
                }
                if cum_counted.is_some_and(|counted| v < counted) {
                    ok = false;
                }
                if ok {
                    self.total_tokens = Some(self.total_tokens.map_or(v, |prev| prev.max(v)));
                } else {
                    total_ok = false;
                }
            } else {
                total_ok = false;
            }
        }

        let frame_complete =
            in_ok && out_ok && total_ok && frame_in.is_some() && frame_out.is_some() && frame_counted.is_some();
        if !frame_complete {
            self.mark_corrupted();
        } else if !self.corrupted && is_terminal {
            self.saw_terminal_complete = true;
        }
    }

    fn known_usage(&self) -> Option<TokenUsage> {
        if self.input_tokens.is_none()
            && self.output_tokens.is_none()
            && self.total_tokens.is_none()
        {
            return None;
        }
        let input_tokens = self.input_tokens.unwrap_or(0);
        let output_tokens = self.output_tokens.unwrap_or(0);
        let counted = input_tokens.saturating_add(output_tokens);
        let total_tokens = self
            .total_tokens
            .filter(|total| *total >= counted)
            .unwrap_or(counted);
        let effective_output = total_tokens.saturating_sub(input_tokens);
        Some(TokenUsage {
            input_tokens,
            output_tokens: effective_output,
            total_tokens,
        })
    }

    fn is_complete(&self) -> bool {
        !self.corrupted && self.saw_terminal_complete && self.known_usage().is_some()
    }
}

#[derive(Clone, Copy)]
enum AnthropicUsageMode {
    Json,
    MessageStart,
    MessageDelta { has_stop_reason: bool },
    ErrorFrame,
}

/// Authoritative per-turn Anthropic usage ledger.
#[derive(Default)]
struct AnthropicUsageTracker {
    input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    corrupted: bool,
    saw_terminal_complete: bool,
    error: Option<String>,
}

impl AnthropicUsageTracker {
    fn mark_corrupted(&mut self) {
        self.corrupted = true;
        self.saw_terminal_complete = false;
        if self.error.is_none() {
            self.error = Some(malformed_usage_message());
        }
    }

    fn absorb_field(target: &mut Option<u64>, raw: Option<&Value>) -> (Option<u64>, bool) {
        let Some(raw) = raw else {
            return (None, true);
        };
        let Some(v) = raw.as_u64() else {
            return (None, false);
        };
        if target.is_some_and(|prev| v < prev) {
            return (Some(v), false);
        }
        *target = Some(v);
        (Some(v), true)
    }

    fn checked_total(&self) -> Option<u64> {
        self.input_tokens
            .unwrap_or(0)
            .checked_add(self.cache_creation_input_tokens.unwrap_or(0))?
            .checked_add(self.cache_read_input_tokens.unwrap_or(0))?
            .checked_add(self.output_tokens.unwrap_or(0))
    }

    fn absorb(&mut self, value: &Value, mode: AnthropicUsageMode) {
        if value.is_null() {
            return;
        }
        let Some(usage) = value.as_object() else {
            self.mark_corrupted();
            return;
        };
        if usage.is_empty() {
            return;
        }
        let (frame_in, in_ok) = Self::absorb_field(&mut self.input_tokens, usage.get("input_tokens"));
        let (_, cc_ok) = Self::absorb_field(
            &mut self.cache_creation_input_tokens,
            usage.get("cache_creation_input_tokens"),
        );
        let (_, cr_ok) = Self::absorb_field(
            &mut self.cache_read_input_tokens,
            usage.get("cache_read_input_tokens"),
        );
        let (frame_out, out_ok) =
            Self::absorb_field(&mut self.output_tokens, usage.get("output_tokens"));

        let overflowed = self.checked_total().is_none();
        let fields_ok = in_ok && cc_ok && cr_ok && out_ok && !overflowed;
        if !fields_ok {
            self.mark_corrupted();
            return;
        }

        match mode {
            AnthropicUsageMode::Json => {
                if frame_in.is_some() && frame_out.is_some() && !self.corrupted {
                    self.saw_terminal_complete = true;
                } else {
                    self.mark_corrupted();
                }
            }
            AnthropicUsageMode::MessageStart => {}
            AnthropicUsageMode::MessageDelta { has_stop_reason } => {
                if has_stop_reason
                    && !self.corrupted
                    && frame_out.is_some()
                    && self.input_tokens.is_some()
                    && self.output_tokens.is_some()
                {
                    self.saw_terminal_complete = true;
                }
            }
            AnthropicUsageMode::ErrorFrame => {}
        }
    }

    fn known_usage(&self) -> Option<TokenUsage> {
        if self.input_tokens.is_none()
            && self.cache_creation_input_tokens.is_none()
            && self.cache_read_input_tokens.is_none()
            && self.output_tokens.is_none()
        {
            return None;
        }
        let input_tokens = self
            .input_tokens
            .unwrap_or(0)
            .saturating_add(self.cache_creation_input_tokens.unwrap_or(0))
            .saturating_add(self.cache_read_input_tokens.unwrap_or(0));
        let output_tokens = self.output_tokens.unwrap_or(0);
        let total_tokens = input_tokens.saturating_add(output_tokens);
        Some(TokenUsage {
            input_tokens,
            output_tokens,
            total_tokens,
        })
    }

    fn is_complete(&self) -> bool {
        !self.corrupted && self.saw_terminal_complete && self.known_usage().is_some()
    }
}

fn normalize_anthropic_stop_reason(reason: &str) -> String {
    match reason {
        "tool_use" => "tool_calls".to_owned(),
        "end_turn" => "stop".to_owned(),
        "max_tokens" => "length".to_owned(),
        other => other.to_owned(),
    }
}

fn parse_anthropic_response_parsed(parsed: &Value) -> Result<ParsedTurn, ParseFailure> {
    // Extract usage and stop_reason independently BEFORE validating content
    // blocks or error envelopes so nested error.usage and known provider
    // refusals/cutoffs are never discarded.
    let has_error = parsed.get("error").is_some_and(|v| !v.is_null());
    let mut tracker = AnthropicUsageTracker::default();
    tracker.absorb(
        &parsed["usage"],
        if has_error {
            AnthropicUsageMode::ErrorFrame
        } else {
            AnthropicUsageMode::Json
        },
    );
    tracker.absorb(&parsed["message"]["usage"], AnthropicUsageMode::ErrorFrame);
    tracker.absorb(&parsed["error"]["usage"], AnthropicUsageMode::ErrorFrame);
    let usage = tracker.known_usage();
    let usage_complete = !has_error && tracker.is_complete();
    let usage_error = tracker.error;

    let raw_stop_reason = parsed
        .get("stop_reason")
        .or_else(|| parsed.pointer("/message/stop_reason"))
        .or_else(|| parsed.pointer("/delta/stop_reason"));
    let (mut finish_reason, invalid_reason_err) = match parse_reason_field(raw_stop_reason, true) {
        Ok(r) => (r, None),
        Err(err) => (None, Some(err)),
    };
    if let Some(err_obj) = parsed.get("error").filter(|v| !v.is_null()) {
        finish_reason =
            pick_higher_priority_reason(finish_reason, extract_error_reason(err_obj, true));
    }

    if has_error {
        let raw_msg = parsed
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("Anthropic request error.");
        return Err(ParseFailure {
            message: error_message_with_reason(raw_msg, finish_reason.as_deref()),
            usage,
            usage_complete: false,
            finish_reason,
        });
    }
    if let Some(err) = invalid_reason_err {
        return Err(ParseFailure {
            message: err,
            usage,
            usage_complete: false,
            finish_reason,
        });
    }

    let Some(blocks) = parsed.get("content").and_then(Value::as_array) else {
        if is_refusal_reason(finish_reason.as_deref()) || is_length_reason(finish_reason.as_deref())
        {
            let refusal = (finish_reason.as_deref() == Some("refusal")).then(String::new);
            return Ok(ParsedTurn {
                turn: AgentTurnResponse {
                    content: None,
                    refusal,
                    tool_calls: Vec::new(),
                    finish_reason,
                    usage,
                    usage_complete,
                },
                usage_error,
                terminal_conflict: false,
                protocol_error: None,
            });
        }
        return Err(ParseFailure {
            message: "AI provider returned no content.".to_owned(),
            usage,
            usage_complete,
            finish_reason,
        });
    };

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
    let refusal = (finish_reason.as_deref() == Some("refusal"))
        .then(|| content.clone().unwrap_or_default());

    Ok(ParsedTurn {
        turn: AgentTurnResponse {
            content,
            refusal,
            tool_calls,
            finish_reason,
            usage,
            usage_complete,
        },
        usage_error,
        terminal_conflict: false,
        protocol_error: None,
    })
}

#[cfg(test)]
fn parse_anthropic_response(parsed: &Value) -> Result<AgentTurnResponse, String> {
    let parsed_turn = parse_anthropic_response_parsed(parsed).map_err(|e| e.message)?;
    if let Some(err) = parsed_turn.protocol_error {
        return Err(err);
    }
    if parsed_turn.terminal_conflict {
        return Err(conflict_terminal_message(
            parsed_turn.turn.finish_reason.as_deref(),
        ));
    }
    if parsed_turn.turn.is_refusal() || parsed_turn.turn.is_length_cutoff() {
        return Ok(parsed_turn.turn);
    }
    if let Some(err) = parsed_turn.usage_error {
        return Err(err);
    }
    Ok(parsed_turn.turn)
}

fn parse_openai_response_parsed(parsed: &Value) -> Result<ParsedTurn, ParseFailure> {
    // Extract usage and finish_reason independently BEFORE validating message
    // shape or error envelopes so nested error.usage and content_filter/length
    // responses without a message object never lose reason or counters.
    let has_error = parsed.get("error").is_some_and(|v| !v.is_null());
    let mut tracker = OpenAiUsageTracker::default();
    tracker.absorb(parsed, !has_error);
    if let Some(err_obj) = parsed.get("error") {
        tracker.absorb(err_obj, false);
    }
    let usage = tracker.known_usage();
    let usage_complete = !has_error && tracker.is_complete();
    let usage_error = tracker.error;

    let (mut finish_reason, invalid_reason_err) =
        match parse_reason_field(parsed.pointer("/choices/0/finish_reason"), false) {
            Ok(r) => (r, None),
            Err(err) => (None, Some(err)),
        };
    if let Some(err_obj) = parsed.get("error").filter(|v| !v.is_null()) {
        finish_reason =
            pick_higher_priority_reason(finish_reason, extract_error_reason(err_obj, false));
    }

    if has_error {
        let raw_msg = parsed
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("AI provider error.");
        return Err(ParseFailure {
            message: error_message_with_reason(raw_msg, finish_reason.as_deref()),
            usage,
            usage_complete: false,
            finish_reason,
        });
    }
    if let Some(err) = invalid_reason_err {
        return Err(ParseFailure {
            message: err,
            usage,
            usage_complete: false,
            finish_reason,
        });
    }

    let Some(message) = parsed
        .pointer("/choices/0/message")
        .filter(|m| !m.is_null())
    else {
        if is_refusal_reason(finish_reason.as_deref()) || is_length_reason(finish_reason.as_deref())
        {
            return Ok(ParsedTurn {
                turn: AgentTurnResponse {
                    content: None,
                    refusal: None,
                    tool_calls: Vec::new(),
                    finish_reason,
                    usage,
                    usage_complete,
                },
                usage_error,
                terminal_conflict: false,
                protocol_error: None,
            });
        }
        return Err(ParseFailure {
            message: "AI provider returned no message.".to_owned(),
            usage,
            usage_complete,
            finish_reason,
        });
    };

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

    if refusal.is_some() && matches!(finish_reason.as_deref(), None | Some("stop")) {
        finish_reason = Some("refusal".to_owned());
    }

    Ok(ParsedTurn {
        turn: AgentTurnResponse {
            content,
            refusal,
            tool_calls,
            finish_reason,
            usage,
            usage_complete,
        },
        usage_error,
        terminal_conflict: false,
        protocol_error: None,
    })
}

#[cfg(test)]
fn parse_openai_response(parsed: &Value) -> Result<AgentTurnResponse, String> {
    let parsed_turn = parse_openai_response_parsed(parsed).map_err(|e| e.message)?;
    if let Some(err) = parsed_turn.protocol_error {
        return Err(err);
    }
    if parsed_turn.terminal_conflict {
        return Err(conflict_terminal_message(
            parsed_turn.turn.finish_reason.as_deref(),
        ));
    }
    if parsed_turn.turn.is_refusal() || parsed_turn.turn.is_length_cutoff() {
        return Ok(parsed_turn.turn);
    }
    if let Some(err) = parsed_turn.usage_error {
        return Err(err);
    }
    Ok(parsed_turn.turn)
}

#[derive(Default)]
struct PartialToolCall {
    id: String,
    name: String,
    arguments: String,
    extra_content: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum StreamPhase {
    #[default]
    BeforeStart,
    Open,
    Terminated,
    Ended,
}

#[derive(Default)]
struct OpenAiStreamAssembler {
    content: String,
    refusal: String,
    saw_refusal: bool,
    tool_calls: std::collections::BTreeMap<usize, PartialToolCall>,
    finish_reason: Option<String>,
    terminal_conflict: bool,
    phase: StreamPhase,
    protocol_error: Option<String>,
    usage_tracker: OpenAiUsageTracker,
    saw_event: bool,
}

fn openai_delta_has_payload(delta: &Value) -> bool {
    delta
        .get("role")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty())
        || delta
            .get("content")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
        || match delta.get("refusal") {
            Some(Value::String(s)) => !s.is_empty(),
            Some(other) => !other.is_null(),
            None => false,
        }
        || delta
            .get("tool_calls")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty())
}

impl OpenAiStreamAssembler {
    fn feed_data(&mut self, data: &str) -> Result<(), String> {
        let trimmed = data.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        if trimmed == "[DONE]" {
            if self.phase == StreamPhase::Ended {
                if self.protocol_error.is_none() {
                    self.protocol_error = Some(
                        "No changes applied. AI provider emitted duplicate [DONE] markers."
                            .to_owned(),
                    );
                }
            } else {
                self.phase = StreamPhase::Ended;
            }
            return Ok(());
        }
        let parsed: Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("AI provider returned invalid SSE JSON: {e}"))?;

        let already_terminated = matches!(self.phase, StreamPhase::Terminated | StreamPhase::Ended);

        // Extract any valid finish_reason (and reject non-string invalid types)
        // plus usage counters BEFORE error/protocol checks so accounting and
        // provider refusal/cutoff diagnostics are never lost.
        match parse_reason_field(parsed.pointer("/choices/0/finish_reason"), false) {
            Ok(Some(reason)) => {
                record_stream_finish_reason(
                    &mut self.finish_reason,
                    &mut self.terminal_conflict,
                    &reason,
                );
                if self.phase != StreamPhase::Ended {
                    self.phase = StreamPhase::Terminated;
                }
            }
            Ok(None) => {}
            Err(err) => {
                if self.protocol_error.is_none() {
                    self.protocol_error = Some(err);
                }
            }
        }
        if let Some(err_obj) = parsed.get("error").filter(|v| !v.is_null()) {
            if let Some(reason) = extract_error_reason(err_obj, false) {
                self.finish_reason =
                    pick_higher_priority_reason(self.finish_reason.take(), Some(reason));
            }
            self.usage_tracker.absorb(&parsed, false);
            self.usage_tracker.absorb(err_obj, false);
            let raw_msg = err_obj
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("AI provider stream error.");
            return Err(error_message_with_reason(
                raw_msg,
                self.finish_reason.as_deref(),
            ));
        }

        self.saw_event = true;
        if self.phase == StreamPhase::Ended {
            self.usage_tracker.absorb(&parsed, false);
            if self.protocol_error.is_none() {
                self.protocol_error = Some(
                    "No changes applied. AI provider emitted data after stream completion ([DONE])."
                        .to_owned(),
                );
            }
            return Ok(());
        }

        if let Some(choice) = parsed.pointer("/choices/0") {
            if already_terminated && choice.get("message").is_some_and(|v| !v.is_null()) {
                self.usage_tracker.absorb(&parsed, false);
                if self.protocol_error.is_none() {
                    self.protocol_error = Some(
                        "No changes applied. AI provider started a new message after turn termination."
                            .to_owned(),
                    );
                }
                return Ok(());
            }
            if let Some(delta) = choice.get("delta") {
                if already_terminated && openai_delta_has_payload(delta) {
                    self.usage_tracker.absorb(&parsed, false);
                    if self.protocol_error.is_none() {
                        self.protocol_error = Some(
                            "No changes applied. AI provider emitted late content or tool calls after turn termination."
                                .to_owned(),
                        );
                    }
                    return Ok(());
                }
                if self.phase == StreamPhase::BeforeStart {
                    self.phase = StreamPhase::Open;
                }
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
                        if let Some(args) =
                            call.pointer("/function/arguments").and_then(Value::as_str)
                        {
                            entry.arguments.push_str(args);
                        }
                        if let Some(extra) = call.get("extra_content").filter(|v| !v.is_null()) {
                            entry.extra_content = Some(extra.clone());
                        }
                    }
                }
            }
        }
        self.usage_tracker
            .absorb(&parsed, self.finish_reason.is_some() && self.protocol_error.is_none());
        Ok(())
    }

    fn finish_parsed(self) -> Result<ParsedTurn, String> {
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
        let usage = self.usage_tracker.known_usage();
        let usage_complete = !self.terminal_conflict
            && self.protocol_error.is_none()
            && self.usage_tracker.is_complete();
        let usage_error = self.usage_tracker.error;
        Ok(ParsedTurn {
            turn: AgentTurnResponse {
                content,
                refusal,
                tool_calls,
                finish_reason,
                usage,
                usage_complete,
            },
            usage_error,
            terminal_conflict: self.terminal_conflict,
            protocol_error: self.protocol_error,
        })
    }

    #[cfg(test)]
    fn finish(self) -> Result<AgentTurnResponse, String> {
        let parsed = self.finish_parsed()?;
        if let Some(err) = parsed.protocol_error {
            return Err(err);
        }
        if parsed.terminal_conflict {
            return Err(conflict_terminal_message(
                parsed.turn.finish_reason.as_deref(),
            ));
        }
        if parsed.turn.is_refusal() || parsed.turn.is_length_cutoff() {
            return Ok(parsed.turn);
        }
        if let Some(err) = parsed.usage_error {
            return Err(err);
        }
        Ok(parsed.turn)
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
    terminal_conflict: bool,
    phase: StreamPhase,
    saw_message_start: bool,
    protocol_error: Option<String>,
    usage_tracker: AnthropicUsageTracker,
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
        if event_type == "ping" {
            return Ok(());
        }
        if event_type == "error" || parsed.get("error").is_some_and(|v| !v.is_null()) {
            let top_reason = parsed
                .pointer("/delta/stop_reason")
                .or_else(|| parsed.pointer("/message/stop_reason"))
                .or_else(|| parsed.get("stop_reason"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(normalize_anthropic_stop_reason);
            let err_reason = parsed
                .get("error")
                .and_then(|e| extract_error_reason(e, true));
            let combined = pick_higher_priority_reason(top_reason, err_reason);
            if let Some(reason) = combined {
                self.finish_reason =
                    pick_higher_priority_reason(self.finish_reason.take(), Some(reason));
            }
            self.usage_tracker
                .absorb(&parsed["usage"], AnthropicUsageMode::ErrorFrame);
            self.usage_tracker
                .absorb(&parsed["message"]["usage"], AnthropicUsageMode::ErrorFrame);
            self.usage_tracker
                .absorb(&parsed["error"]["usage"], AnthropicUsageMode::ErrorFrame);
            let raw_msg = parsed
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("Anthropic stream error.");
            return Err(error_message_with_reason(
                raw_msg,
                self.finish_reason.as_deref(),
            ));
        }

        if self.phase == StreamPhase::Ended {
            self.usage_tracker
                .absorb(&parsed["usage"], AnthropicUsageMode::ErrorFrame);
            self.usage_tracker
                .absorb(&parsed["message"]["usage"], AnthropicUsageMode::ErrorFrame);
            if self.protocol_error.is_none() {
                self.protocol_error = Some(
                    "No changes applied. AI provider emitted events after message_stop.".to_owned(),
                );
            }
            return Ok(());
        }

        let already_terminated = self.phase == StreamPhase::Terminated;
        match event_type {
            "message_stop" => {
                self.saw_event = true;
                self.phase = StreamPhase::Ended;
            }
            "message_start" => {
                self.saw_event = true;
                match parse_reason_field(parsed.pointer("/message/stop_reason"), true) {
                    Ok(Some(normalized)) => {
                        record_stream_finish_reason(
                            &mut self.finish_reason,
                            &mut self.terminal_conflict,
                            &normalized,
                        );
                    }
                    Ok(None) => {}
                    Err(err) => {
                        if self.protocol_error.is_none() {
                            self.protocol_error = Some(err);
                        }
                    }
                }
                if self.phase != StreamPhase::BeforeStart || self.saw_message_start {
                    // Reject duplicate/restarted logical messages whether before
                    // or after termination while preserving monotonic known usage.
                    self.usage_tracker.absorb(
                        &parsed["message"]["usage"],
                        AnthropicUsageMode::ErrorFrame,
                    );
                    if self.protocol_error.is_none() {
                        self.protocol_error = Some(
                            "No changes applied. AI provider started a duplicate message within a single response stream."
                                .to_owned(),
                        );
                    }
                    return Ok(());
                }
                self.saw_message_start = true;
                self.phase = if self.finish_reason.is_some() {
                    StreamPhase::Terminated
                } else {
                    StreamPhase::Open
                };
                self.usage_tracker
                    .absorb(&parsed["message"]["usage"], AnthropicUsageMode::MessageStart);
            }
            "content_block_start" => {
                self.saw_event = true;
                if already_terminated {
                    if self.protocol_error.is_none() {
                        self.protocol_error = Some(
                            "No changes applied. AI provider emitted late content or tool blocks after turn termination."
                                .to_owned(),
                        );
                    }
                    return Ok(());
                }
                self.phase = StreamPhase::Open;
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
                if already_terminated {
                    if self.protocol_error.is_none() {
                        self.protocol_error = Some(
                            "No changes applied. AI provider emitted late content or tool deltas after turn termination."
                                .to_owned(),
                        );
                    }
                    return Ok(());
                }
                self.phase = StreamPhase::Open;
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
            "content_block_stop" => {
                self.saw_event = true;
                if self.phase == StreamPhase::BeforeStart {
                    self.phase = StreamPhase::Open;
                }
            }
            "message_delta" => {
                self.saw_event = true;
                match parse_reason_field(parsed.pointer("/delta/stop_reason"), true) {
                    Ok(Some(normalized)) => {
                        record_stream_finish_reason(
                            &mut self.finish_reason,
                            &mut self.terminal_conflict,
                            &normalized,
                        );
                        self.phase = StreamPhase::Terminated;
                    }
                    Ok(None) => {
                        if self.phase == StreamPhase::BeforeStart {
                            self.phase = StreamPhase::Open;
                        }
                    }
                    Err(err) => {
                        if self.protocol_error.is_none() {
                            self.protocol_error = Some(err);
                        }
                    }
                }
                self.usage_tracker.absorb(
                    &parsed["usage"],
                    AnthropicUsageMode::MessageDelta {
                        has_stop_reason: self.finish_reason.is_some()
                            && self.protocol_error.is_none(),
                    },
                );
            }
            _ => {
                self.usage_tracker
                    .absorb(&parsed["usage"], AnthropicUsageMode::ErrorFrame);
                self.usage_tracker
                    .absorb(&parsed["message"]["usage"], AnthropicUsageMode::ErrorFrame);
            }
        }
        Ok(())
    }

    fn finish_parsed(self) -> Result<ParsedTurn, String> {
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
        let usage = self.usage_tracker.known_usage();
        let usage_complete = !self.terminal_conflict
            && self.protocol_error.is_none()
            && self.usage_tracker.is_complete();
        let usage_error = self.usage_tracker.error;
        Ok(ParsedTurn {
            turn: AgentTurnResponse {
                content,
                refusal,
                tool_calls,
                finish_reason: self.finish_reason,
                usage,
                usage_complete,
            },
            usage_error,
            terminal_conflict: self.terminal_conflict,
            protocol_error: self.protocol_error,
        })
    }

    #[cfg(test)]
    fn finish(self) -> Result<AgentTurnResponse, String> {
        let parsed = self.finish_parsed()?;
        if let Some(err) = parsed.protocol_error {
            return Err(err);
        }
        if parsed.terminal_conflict {
            return Err(conflict_terminal_message(
                parsed.turn.finish_reason.as_deref(),
            ));
        }
        if parsed.turn.is_refusal() || parsed.turn.is_length_cutoff() {
            return Ok(parsed.turn);
        }
        if let Some(err) = parsed.usage_error {
            return Err(err);
        }
        Ok(parsed.turn)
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
                    let (usage, reason) = if provider == ProviderId::Anthropic {
                        (anthropic.usage_tracker.known_usage(), anthropic.finish_reason)
                    } else {
                        (openai.usage_tracker.known_usage(), openai.finish_reason)
                    };
                    let clean_reason = reason
                        .as_deref()
                        .map(|r| crate::scrub_diagnostic_reply(r, Some(key)));
                    let msg = if cancellation.is_cancelled() {
                        "Cancelled.".to_owned()
                    } else if saw_key_in_wire {
                        "AI provider returned a credential in its response.".to_owned()
                    } else {
                        crate::scrub_diagnostic_reply(&inline_error(error), Some(key))
                    };
                    return Err(TurnFailure::charged(msg, usage, false, clean_reason));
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
                    let (usage, reason) = if provider == ProviderId::Anthropic {
                        (anthropic.usage_tracker.known_usage(), anthropic.finish_reason)
                    } else {
                        (openai.usage_tracker.known_usage(), openai.finish_reason)
                    };
                    let clean_reason = reason
                        .as_deref()
                        .map(|r| crate::scrub_diagnostic_reply(r, Some(key)));
                    let msg = if saw_key_in_wire || key.appears_in(&detail) {
                        "AI provider returned a credential in its response.".to_owned()
                    } else {
                        crate::scrub_diagnostic_reply(&detail, Some(key))
                    };
                    return Err(TurnFailure::charged(msg, usage, false, clean_reason));
                }
            }
        }
        let (partial_usage, partial_reason) = if provider == ProviderId::Anthropic {
            (
                anthropic.usage_tracker.known_usage(),
                anthropic.finish_reason.clone(),
            )
        } else {
            (
                openai.usage_tracker.known_usage(),
                openai.finish_reason.clone(),
            )
        };
        let turn = if provider == ProviderId::Anthropic {
            anthropic.finish_parsed()
        } else {
            openai.finish_parsed()
        };
        return match turn {
            Ok(ParsedTurn {
                turn,
                usage_error,
                terminal_conflict,
                protocol_error,
            }) => {
                let clean_reason = turn
                    .finish_reason
                    .as_deref()
                    .map(|r| crate::scrub_diagnostic_reply(r, Some(key)));
                if saw_key_in_wire || turn_contains_key(&turn, key) {
                    Err(TurnFailure::charged(
                        "AI provider returned a credential in its response.",
                        turn.usage,
                        turn.usage_complete,
                        clean_reason,
                    ))
                } else if let Some(err) = protocol_error {
                    Err(TurnFailure::charged(
                        crate::scrub_diagnostic_reply(&err, Some(key)),
                        turn.usage,
                        false,
                        clean_reason,
                    ))
                } else if terminal_conflict {
                    Err(TurnFailure::charged(
                        conflict_terminal_message(clean_reason.as_deref()),
                        turn.usage,
                        false,
                        clean_reason,
                    ))
                } else if turn.is_refusal() || turn.is_length_cutoff() {
                    Ok(turn)
                } else if let Some(err) = usage_error {
                    Err(TurnFailure::charged(
                        crate::scrub_diagnostic_reply(&err, Some(key)),
                        turn.usage,
                        false,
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
                Err(TurnFailure::charged(msg, partial_usage, false, clean_reason))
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
        parse_anthropic_response_parsed(&parsed)
    } else {
        parse_openai_response_parsed(&parsed)
    };
    match turn_res {
        Ok(ParsedTurn {
            turn,
            usage_error,
            terminal_conflict,
            protocol_error,
        }) => {
            let clean_reason = turn
                .finish_reason
                .as_deref()
                .map(|r| crate::scrub_diagnostic_reply(r, Some(key)));
            if json_has_key || turn_contains_key(&turn, key) {
                Err(TurnFailure::charged(
                    "AI provider returned a credential in its response.",
                    turn.usage,
                    turn.usage_complete,
                    clean_reason,
                ))
            } else if let Some(err) = protocol_error {
                Err(TurnFailure::charged(
                    crate::scrub_diagnostic_reply(&err, Some(key)),
                    turn.usage,
                    false,
                    clean_reason,
                ))
            } else if terminal_conflict {
                Err(TurnFailure::charged(
                    conflict_terminal_message(clean_reason.as_deref()),
                    turn.usage,
                    false,
                    clean_reason,
                ))
            } else if turn.is_refusal() || turn.is_length_cutoff() {
                Ok(turn)
            } else if let Some(err) = usage_error {
                Err(TurnFailure::charged(
                    crate::scrub_diagnostic_reply(&err, Some(key)),
                    turn.usage,
                    false,
                    clean_reason,
                ))
            } else {
                Ok(turn)
            }
        }
        Err(failure) => {
            let msg = if json_has_key || key.appears_in(&failure.message) {
                "AI provider returned a credential in its response.".to_owned()
            } else {
                crate::scrub_diagnostic_reply(&failure.message, Some(key))
            };
            let clean_reason = failure
                .finish_reason
                .as_deref()
                .map(|r| crate::scrub_diagnostic_reply(r, Some(key)));
            Err(TurnFailure::charged(
                msg,
                failure.usage,
                failure.usage_complete,
                clean_reason,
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

    #[tokio::test]
    async fn malformed_terminal_usage_preserves_reason_and_latches_spending_cap() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let responses = [
                // 1. Anthropic SSE: message_start (600/0) -> interim message_delta (stop_reason: null, output_tokens: 1)
                //    -> terminal message_delta (stop_reason: "refusal", malformed output_tokens: "unknown").
                (
                    "text/event-stream",
                    concat!(
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":600,\"output_tokens\":0}}}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":null},\"usage\":{\"output_tokens\":1}}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\"},\"usage\":{\"output_tokens\":\"unknown\"}}\n\n",
                        "event: message_stop\n",
                        "data: {\"type\":\"message_stop\"}\n\n"
                    ),
                ),
                // 2. OpenAI JSON length cutoff with malformed usage.
                (
                    "application/json",
                    r#"{"choices":[{"finish_reason":"length","message":{"role":"assistant","content":"Partial"}}],"usage":{"prompt_tokens":500,"completion_tokens":"unknown"}}"#,
                ),
                // 3. Same-frame OpenAI SSE content_filter with malformed usage.
                (
                    "text/event-stream",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"\"},\"finish_reason\":\"content_filter\"}],\"usage\":{\"prompt_tokens\":\"bad\",\"completion_tokens\":\"bad\"}}\n\ndata: [DONE]\n\n",
                ),
                // 4. Anthropic JSON max_tokens with malformed usage.
                (
                    "application/json",
                    r#"{"stop_reason":"max_tokens","content":[{"type":"text","text":"Cut off"}],"usage":{"input_tokens":400,"output_tokens":"unknown"}}"#,
                ),
                // 5. Normal OpenAI SSE stop with valid interim usage then malformed terminal usage.
                (
                    "text/event-stream",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Done.\"},\"finish_reason\":null}],\"usage\":{\"prompt_tokens\":600,\"completion_tokens\":1,\"total_tokens\":601}}\n\n",
                        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":600,\"completion_tokens\":\"unknown\"}}\n\n",
                        "data: [DONE]\n\n"
                    ),
                ),
                // 6. Anthropic SSE refusal + credential echo + malformed terminal usage.
                (
                    "text/event-stream",
                    concat!(
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_2\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":600,\"output_tokens\":0}}}\n\n",
                        "event: content_block_start\n",
                        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                        "event: content_block_delta\n",
                        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Leaked sk-malformed-cap-key-99\"}}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\"},\"usage\":{\"output_tokens\":\"unknown\"}}\n\n",
                        "event: message_stop\n",
                        "data: {\"type\":\"message_stop\"}\n\n"
                    ),
                ),
            ];
            for (ctype, body) in responses {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let mut ant_settings = ProviderSettings::default();
        ant_settings.endpoint = Some(format!("http://{addr}/v1"));
        ant_settings.model = "claude-sonnet-4-5".into();
        ant_settings.spending_limit_usd = 0.01;
        ant_settings.pricing = Some(crate::ModelPricing {
            model: "claude-sonnet-4-5".into(),
            input_usd_per_million: 1.0,
            output_usd_per_million: 1000.0,
            request_usd: 0.0,
            image_usd: 0.0,
        });
        let mut oa_settings = ant_settings.clone();
        oa_settings.model = "gpt-5-mini".into();
        oa_settings.pricing.as_mut().unwrap().model = "gpt-5-mini".into();
        let key = ApiKey::new("sk-malformed-cap-key-99".into()).unwrap();
        let msgs = [json!({"role": "user", "content": "Edit"})];

        // 1. Anthropic SSE interim delta + malformed terminal refusal
        let t1 = run_tool_turn_accounted(
            ProviderId::Anthropic,
            &ant_settings,
            &key,
            "s1",
            &msgs,
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(t1.is_refusal());
        assert_eq!(t1.finish_reason.as_deref(), Some("refusal"));
        assert_eq!(
            t1.usage,
            Some(TokenUsage { input_tokens: 600, output_tokens: 1, total_tokens: 601 })
        );
        assert!(!t1.usage_complete, "malformed terminal counter must not mark usage complete");
        let mut spend = crate::LlmSpend::new(&ant_settings);
        spend.record_accounted(t1.usage, t1.usage_complete);
        assert!(spend.stop_before("variation 2").is_some());

        // 2. OpenAI JSON length + malformed usage
        let t2 = run_tool_turn_accounted(
            ProviderId::Custom,
            &oa_settings,
            &key,
            "s2",
            &msgs,
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(t2.is_length_cutoff());
        assert_eq!(t2.finish_reason.as_deref(), Some("length"));
        assert_eq!(t2.usage.map(|u| u.input_tokens), Some(500));
        assert!(!t2.usage_complete);

        // 3. Same-frame OpenAI SSE content_filter + malformed usage
        let t3 = run_tool_turn_accounted(
            ProviderId::Custom,
            &oa_settings,
            &key,
            "s3",
            &msgs,
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(t3.is_refusal());
        assert_eq!(t3.finish_reason.as_deref(), Some("content_filter"));
        assert!(!t3.usage_complete);

        // 4. Anthropic JSON max_tokens + malformed usage
        let t4 = run_tool_turn_accounted(
            ProviderId::Anthropic,
            &ant_settings,
            &key,
            "s4",
            &msgs,
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(t4.is_length_cutoff());
        assert_eq!(t4.finish_reason.as_deref(), Some("length"));
        assert_eq!(t4.usage.map(|u| u.input_tokens), Some(400));
        assert!(!t4.usage_complete);

        // 5. Normal OpenAI SSE stop with malformed terminal usage fails closed, preserves subtotal & stop reason
        let e5 = run_tool_turn_accounted(
            ProviderId::Custom,
            &oa_settings,
            &key,
            "s5",
            &msgs,
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(e5.charged);
        assert!(!e5.usage_complete);
        assert_eq!(e5.finish_reason.as_deref(), Some("stop"));
        assert_eq!(e5.usage.map(|u| u.total_tokens), Some(601));

        // 6. Anthropic SSE credential echo + malformed terminal usage scrubs key and latches incomplete usage
        let e6 = run_tool_turn_accounted(
            ProviderId::Anthropic,
            &ant_settings,
            &key,
            "s6",
            &msgs,
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(e6.charged);
        assert!(!e6.usage_complete);
        assert_eq!(e6.finish_reason.as_deref(), Some("refusal"));
        assert!(!e6.message.contains("sk-malformed-cap-key-99"));

        server.await.unwrap();
    }

    #[tokio::test]
    async fn valid_terminal_counters_are_merged_when_sibling_counter_is_malformed_or_missing() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let responses = [
                // 1. Exact Codex V4 repro: OpenAI SSE interim {600, 1} -> terminal length {prompt_tokens:"unknown", completion_tokens:50}
                (
                    "text/event-stream",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Part 1\"},\"finish_reason\":null}],\"usage\":{\"prompt_tokens\":600,\"completion_tokens\":1,\"total_tokens\":601}}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\" Part 2\"},\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":\"unknown\",\"completion_tokens\":50}}\n\n",
                        "data: [DONE]\n\n"
                    ),
                ),
                // 2. Input-only Anthropic message_start (no output_tokens) + malformed terminal output_tokens
                (
                    "text/event-stream",
                    concat!(
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_in\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":600}}}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\"},\"usage\":{\"output_tokens\":\"unknown\"}}\n\n",
                        "event: message_stop\n",
                        "data: {\"type\":\"message_stop\"}\n\n"
                    ),
                ),
                // 3. Input-only Anthropic JSON (missing output_tokens) with max_tokens
                (
                    "application/json",
                    r#"{"stop_reason":"max_tokens","content":[{"type":"text","text":"Truncated"}],"usage":{"input_tokens":750}}"#,
                ),
            ];
            for (ctype, body) in responses {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let mut oa_settings = ProviderSettings::default();
        oa_settings.endpoint = Some(format!("http://{addr}/v1"));
        oa_settings.model = "gpt-5-mini".into();
        oa_settings.spending_limit_usd = 0.01;
        oa_settings.pricing = Some(crate::ModelPricing {
            model: "gpt-5-mini".into(),
            input_usd_per_million: 1.0,
            output_usd_per_million: 1000.0,
            request_usd: 0.0,
            image_usd: 0.0,
        });
        let mut ant_settings = oa_settings.clone();
        ant_settings.model = "claude-sonnet-4-5".into();
        ant_settings.pricing.as_mut().unwrap().model = "claude-sonnet-4-5".into();
        let key = ApiKey::new("sk-merge-counters-key".into()).unwrap();
        let msgs = [json!({"role": "user", "content": "Edit"})];

        // 1. OpenAI SSE: 600 input (from interim) + 50 output (from terminal) = 650 total => $0.0506!
        let t1 = run_tool_turn_accounted(
            ProviderId::Custom,
            &oa_settings,
            &key,
            "m1",
            &msgs,
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(t1.is_length_cutoff());
        assert_eq!(t1.finish_reason.as_deref(), Some("length"));
        assert!(!t1.usage_complete);
        assert_eq!(
            t1.usage,
            Some(TokenUsage {
                input_tokens: 600,
                output_tokens: 50,
                total_tokens: 650,
            })
        );
        let cost = oa_settings.usage_cost_usd(t1.usage.unwrap()).unwrap();
        assert!((cost - 0.0506).abs() < 1e-6, "expected $0.0506 known spend, got ${cost:.6}");
        let mut spend = crate::LlmSpend::new(&oa_settings);
        spend.record_accounted(t1.usage, t1.usage_complete);
        assert!(spend.stop_before("variation 2").is_some());

        // 2. Anthropic SSE input-only message_start + malformed terminal output_tokens preserves 600 input
        let t2 = run_tool_turn_accounted(
            ProviderId::Anthropic,
            &ant_settings,
            &key,
            "m2",
            &msgs,
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(t2.is_refusal());
        assert!(!t2.usage_complete);
        assert_eq!(
            t2.usage,
            Some(TokenUsage {
                input_tokens: 600,
                output_tokens: 0,
                total_tokens: 600,
            })
        );

        // 3. Anthropic JSON input-only preserves 750 input and marks usage_complete=false
        let t3 = run_tool_turn_accounted(
            ProviderId::Anthropic,
            &ant_settings,
            &key,
            "m3",
            &msgs,
            &[],
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert!(t3.is_length_cutoff());
        assert!(!t3.usage_complete);
        assert_eq!(
            t3.usage,
            Some(TokenUsage {
                input_tokens: 750,
                output_tokens: 0,
                total_tokens: 750,
            })
        );

        server.await.unwrap();
    }

    #[tokio::test]
    async fn unified_ledger_rejects_decreasing_counters_preserves_messageless_filter_and_error_frame_usage() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let responses = [
                // 1. Codex V5 repro: decreasing cumulative OpenAI SSE counters 600/50/650 -> 600/1/601
                (
                    "text/event-stream",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Part\"},\"finish_reason\":null}],\"usage\":{\"prompt_tokens\":600,\"completion_tokens\":50,\"total_tokens\":650}}\n\n",
                        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":600,\"completion_tokens\":1,\"total_tokens\":601}}\n\n",
                        "data: [DONE]\n\n"
                    ),
                ),
                // 2. Codex V5 zero-reset decreasing Anthropic SSE counters 600/50 -> 600/0
                (
                    "text/event-stream",
                    concat!(
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_dec\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":600,\"output_tokens\":50}}}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"max_tokens\"},\"usage\":{\"output_tokens\":0}}\n\n",
                        "event: message_stop\n",
                        "data: {\"type\":\"message_stop\"}\n\n"
                    ),
                ),
                // 3. Codex sweep repro: OpenAI JSON choices:[{finish_reason:"content_filter"}] with NO message field + valid usage 600/50
                (
                    "application/json",
                    r#"{"choices":[{"finish_reason":"content_filter"}],"usage":{"prompt_tokens":600,"completion_tokens":50,"total_tokens":650}}"#,
                ),
                // 4. Anthropic JSON stop_reason:"refusal" with NO content array + valid usage 600/50
                (
                    "application/json",
                    r#"{"stop_reason":"refusal","usage":{"input_tokens":600,"output_tokens":50}}"#,
                ),
                // 5. Codex sweep repro: OpenAI SSE post-terminal error frame carrying updated 600/70 known usage
                (
                    "text/event-stream",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Done\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":600,\"completion_tokens\":50,\"total_tokens\":650}}\n\n",
                        "data: {\"error\":{\"message\":\"upstream reset\"},\"usage\":{\"prompt_tokens\":600,\"completion_tokens\":70,\"total_tokens\":670}}\n\n"
                    ),
                ),
                // 6. Anthropic SSE post-terminal error frame carrying updated 600/70 known usage
                (
                    "text/event-stream",
                    concat!(
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_err\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":600,\"output_tokens\":1}}}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":50}}\n\n",
                        "event: error\n",
                        "data: {\"type\":\"error\",\"error\":{\"message\":\"overloaded\"},\"usage\":{\"output_tokens\":70}}\n\n"
                    ),
                ),
                // 7. OpenAI JSON missing finish_reason and unknown finish_reason
                (
                    "application/json",
                    r#"{"choices":[{"message":{"role":"assistant","content":"Done"}}],"usage":{"prompt_tokens":100,"completion_tokens":20,"total_tokens":120}}"#,
                ),
                (
                    "application/json",
                    r#"{"choices":[{"finish_reason":"unexpected_state","message":{"role":"assistant","content":"Done"}}],"usage":{"prompt_tokens":100,"completion_tokens":20,"total_tokens":120}}"#,
                ),
            ];
            for (ctype, body) in responses {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
                let _ = sock.shutdown().await;
            }
        });

        let mut oa_settings = ProviderSettings::default();
        oa_settings.endpoint = Some(format!("http://{addr}/v1"));
        oa_settings.model = "gpt-5-mini".into();
        oa_settings.spending_limit_usd = 0.01;
        oa_settings.pricing = Some(crate::ModelPricing {
            model: "gpt-5-mini".into(),
            input_usd_per_million: 1.0,
            output_usd_per_million: 1000.0,
            request_usd: 0.0,
            image_usd: 0.0,
        });
        let mut ant_settings = oa_settings.clone();
        ant_settings.model = "claude-sonnet-4-5".into();
        ant_settings.pricing.as_mut().unwrap().model = "claude-sonnet-4-5".into();
        let key = ApiKey::new("sk-unified-ledger-key".into()).unwrap();
        let msgs = [json!({"role": "user", "content": "Edit"})];

        // 1. Decreasing OpenAI SSE counters preserve 600/50/650 ($0.0506) and latch usage_complete=false
        let t1 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "u1", &msgs, &[], &CancellationToken::new()).await.unwrap();
        assert!(t1.is_length_cutoff());
        assert!(!t1.usage_complete, "decreasing counters must latch incomplete");
        assert_eq!(t1.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 50, total_tokens: 650 }));
        let mut spend = crate::LlmSpend::new(&oa_settings);
        spend.record_accounted(t1.usage, t1.usage_complete);
        assert!(spend.stop_before("variation 2").is_some());

        // 2. Zero-reset decreasing Anthropic SSE counters preserve 600/50/650 and latch incomplete
        let t2 = run_tool_turn_accounted(ProviderId::Anthropic, &ant_settings, &key, "u2", &msgs, &[], &CancellationToken::new()).await.unwrap();
        assert!(t2.is_length_cutoff());
        assert!(!t2.usage_complete);
        assert_eq!(t2.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 50, total_tokens: 650 }));

        // 3. OpenAI JSON content_filter with no message preserves finish_reason & usage
        let t3 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "u3", &msgs, &[], &CancellationToken::new()).await.unwrap();
        assert!(t3.is_refusal());
        assert_eq!(t3.finish_reason.as_deref(), Some("content_filter"));
        assert!(t3.usage_complete);
        assert_eq!(t3.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 50, total_tokens: 650 }));

        // 4. Anthropic JSON refusal with no content array preserves finish_reason & usage
        let t4 = run_tool_turn_accounted(ProviderId::Anthropic, &ant_settings, &key, "u4", &msgs, &[], &CancellationToken::new()).await.unwrap();
        assert!(t4.is_refusal());
        assert_eq!(t4.finish_reason.as_deref(), Some("refusal"));
        assert!(t4.usage_complete);
        assert_eq!(t4.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 50, total_tokens: 650 }));

        // 5. OpenAI SSE post-terminal error frame preserves updated 600/70/670 usage & stop reason
        let e5 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "u5", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e5.charged);
        assert!(!e5.usage_complete);
        assert_eq!(e5.finish_reason.as_deref(), Some("stop"));
        assert_eq!(e5.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 70, total_tokens: 670 }));

        // 6. Anthropic SSE post-terminal error frame preserves updated 600/70/670 usage & stop reason
        let e6 = run_tool_turn_accounted(ProviderId::Anthropic, &ant_settings, &key, "u6", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e6.charged);
        assert!(!e6.usage_complete);
        assert_eq!(e6.finish_reason.as_deref(), Some("stop"));
        assert_eq!(e6.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 70, total_tokens: 670 }));

        // 7. Missing and unknown finish_reason fail is_clean_completion()
        let t7 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "u7", &msgs, &[], &CancellationToken::new()).await.unwrap();
        assert_eq!(t7.finish_reason, None);
        assert!(!t7.is_clean_completion());
        let t8 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "u8", &msgs, &[], &CancellationToken::new()).await.unwrap();
        assert_eq!(t8.finish_reason.as_deref(), Some("unexpected_state"));
        assert!(!t8.is_clean_completion());

        server.await.unwrap();
    }

    #[tokio::test]
    async fn conflicting_sse_terminal_transitions_and_nested_json_error_usage_fail_closed() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let responses = [
                // 1. OpenAI SSE: length followed by stop -> conflicting terminal transition, preserve length
                (
                    "text/event-stream",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Part\"},\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":600,\"completion_tokens\":50,\"total_tokens\":650}}\n\n",
                        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":600,\"completion_tokens\":50,\"total_tokens\":650}}\n\n",
                        "data: [DONE]\n\n"
                    ),
                ),
                // 2. Anthropic SSE: refusal followed by end_turn -> conflicting terminal transition, preserve refusal
                (
                    "text/event-stream",
                    concat!(
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_c1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":600,\"output_tokens\":1}}}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\"},\"usage\":{\"output_tokens\":50}}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":50}}\n\n",
                        "event: message_stop\n",
                        "data: {\"type\":\"message_stop\"}\n\n"
                    ),
                ),
                // 3. OpenAI SSE identical clean repeat (stop -> stop) remains valid
                (
                    "text/event-stream",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Ok\"},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"total_tokens\":15}}\n\n",
                        "data: [DONE]\n\n"
                    ),
                ),
                // 4. OpenAI JSON error envelope with nested error.usage 600/70 and code content_filter
                (
                    "application/json",
                    r#"{"error":{"message":"blocked by policy","code":"content_filter","usage":{"prompt_tokens":600,"completion_tokens":70,"total_tokens":670}}}"#,
                ),
                // 5. Anthropic JSON error envelope with nested error.usage 600/70 and stop_reason max_tokens
                (
                    "application/json",
                    r#"{"type":"error","error":{"type":"max_tokens","message":"token limit hit","usage":{"input_tokens":600,"output_tokens":70}}}"#,
                ),
            ];
            for (ctype, body) in responses {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
                let _ = sock.shutdown().await;
            }
        });

        let mut oa_settings = ProviderSettings::default();
        oa_settings.endpoint = Some(format!("http://{addr}/v1"));
        oa_settings.model = "gpt-5-mini".into();
        let mut ant_settings = oa_settings.clone();
        ant_settings.model = "claude-sonnet-4-5".into();
        let key = ApiKey::new("sk-conflict-terminal-key".into()).unwrap();
        let msgs = [json!({"role": "user", "content": "Edit"})];

        // 1. OpenAI length -> stop fails closed and preserves length + 600/50
        let e1 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "c1", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e1.charged);
        assert!(!e1.usage_complete);
        assert_eq!(e1.finish_reason.as_deref(), Some("length"));
        assert_eq!(e1.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 50, total_tokens: 650 }));
        assert!(e1.message.to_ascii_lowercase().contains("output tokens"), "{}", e1.message);

        // 2. Anthropic refusal -> end_turn fails closed and preserves refusal + 600/50
        let e2 = run_tool_turn_accounted(ProviderId::Anthropic, &ant_settings, &key, "c2", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e2.charged);
        assert!(!e2.usage_complete);
        assert_eq!(e2.finish_reason.as_deref(), Some("refusal"));
        assert_eq!(e2.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 50, total_tokens: 650 }));
        assert!(e2.message.to_ascii_lowercase().contains("refused"), "{}", e2.message);

        // 3. Identical clean repeat stop -> stop passes
        let t3 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "c3", &msgs, &[], &CancellationToken::new()).await.unwrap();
        assert!(t3.is_clean_completion());
        assert!(t3.usage_complete);
        assert_eq!(t3.finish_reason.as_deref(), Some("stop"));

        // 4. OpenAI JSON error envelope preserves nested error.usage 600/70 + content_filter reason
        let e4 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "c4", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e4.charged);
        assert!(!e4.usage_complete);
        assert_eq!(e4.finish_reason.as_deref(), Some("content_filter"));
        assert_eq!(e4.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 70, total_tokens: 670 }));
        assert!(e4.message.to_ascii_lowercase().contains("refused"), "{}", e4.message);

        // 5. Anthropic JSON error envelope preserves nested error.usage 600/70 + length reason
        let e5 = run_tool_turn_accounted(ProviderId::Anthropic, &ant_settings, &key, "c5", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e5.charged);
        assert!(!e5.usage_complete);
        assert_eq!(e5.finish_reason.as_deref(), Some("length"));
        assert_eq!(e5.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 70, total_tokens: 670 }));
        assert!(e5.message.to_ascii_lowercase().contains("output tokens"), "{}", e5.message);

        server.await.unwrap();
    }

    #[tokio::test]
    async fn late_sse_deltas_invalid_reasons_and_json_error_priority_fail_closed() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let responses = [
                // 1. OpenAI SSE: stop followed by late content delta
                (
                    "text/event-stream",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Done\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":600,\"completion_tokens\":50,\"total_tokens\":650}}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\" late trailer\"},\"finish_reason\":null}]}\n\n",
                        "data: [DONE]\n\n"
                    ),
                ),
                // 2. OpenAI SSE: stop followed by late tool_calls delta
                (
                    "text/event-stream",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Done\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":600,\"completion_tokens\":50,\"total_tokens\":650}}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_late\",\"type\":\"function\",\"function\":{\"name\":\"patch_css\",\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n",
                        "data: [DONE]\n\n"
                    ),
                ),
                // 3. OpenAI SSE: payload after [DONE]
                (
                    "text/event-stream",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Done\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":10,\"total_tokens\":110}}\n\n",
                        "data: [DONE]\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\" after done\"}}]}\n\n"
                    ),
                ),
                // 4. OpenAI SSE: numeric finish_reason: 123
                (
                    "text/event-stream",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Done\"},\"finish_reason\":123}],\"usage\":{\"prompt_tokens\":100,\"completion_tokens\":10,\"total_tokens\":110}}\n\n",
                        "data: [DONE]\n\n"
                    ),
                ),
                // 5. Anthropic SSE: end_turn followed by late content_block_delta
                (
                    "text/event-stream",
                    concat!(
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_late1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":600,\"output_tokens\":1}}}\n\n",
                        "event: content_block_start\n",
                        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"Done\"}}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":50}}\n\n",
                        "event: content_block_delta\n",
                        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\" late\"}}\n\n",
                        "event: message_stop\n",
                        "data: {\"type\":\"message_stop\"}\n\n"
                    ),
                ),
                // 6. Anthropic SSE: event after message_stop
                (
                    "text/event-stream",
                    concat!(
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_late2\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":100,\"output_tokens\":1}}}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":10}}\n\n",
                        "event: message_stop\n",
                        "data: {\"type\":\"message_stop\"}\n\n",
                        "event: content_block_start\n",
                        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_late\",\"name\":\"patch_css\",\"input\":{}}}\n\n"
                    ),
                ),
                // 7. OpenAI JSON error envelope with top stop + nested error.code=content_filter + nested usage
                (
                    "application/json",
                    r#"{"choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"Done"}}],"error":{"message":"policy blocked","code":"content_filter","usage":{"prompt_tokens":600,"completion_tokens":70,"total_tokens":670}}}"#,
                ),
                // 8. OpenAI JSON error envelope with error.finish_reason=unknown + error.code=content_filter
                (
                    "application/json",
                    r#"{"error":{"message":"policy blocked","finish_reason":"unknown","code":"content_filter","usage":{"prompt_tokens":200,"completion_tokens":30,"total_tokens":230}}}"#,
                ),
                // 9. Anthropic JSON error envelope with top end_turn + nested error.type=refusal + nested usage
                (
                    "application/json",
                    r#"{"stop_reason":"end_turn","content":[{"type":"text","text":"Done"}],"error":{"type":"refusal","message":"declined","usage":{"input_tokens":600,"output_tokens":70}}}"#,
                ),
                // 10. OpenAI JSON with numeric finish_reason: 123
                (
                    "application/json",
                    r#"{"choices":[{"finish_reason":123,"message":{"role":"assistant","content":"Done"}}],"usage":{"prompt_tokens":100,"completion_tokens":10,"total_tokens":110}}"#,
                ),
                // 11. Anthropic SSE: duplicate message_start AFTER message_delta end_turn (exact V8 repro, usage 650/55)
                (
                    "text/event-stream",
                    concat!(
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_dup1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":600,\"output_tokens\":1}}}\n\n",
                        "event: content_block_start\n",
                        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"complete\"}}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":50}}\n\n",
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_dup2\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"second completion\"}],\"stop_reason\":null,\"usage\":{\"input_tokens\":650,\"output_tokens\":55}}}\n\n",
                        "event: message_stop\n",
                        "data: {\"type\":\"message_stop\"}\n\n"
                    ),
                ),
                // 12. Anthropic SSE: duplicate message_start BEFORE message_delta (in Open phase)
                (
                    "text/event-stream",
                    concat!(
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_pre1\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":200,\"output_tokens\":1}}}\n\n",
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_pre2\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":250,\"output_tokens\":2}}}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":20}}\n\n",
                        "event: message_stop\n",
                        "data: {\"type\":\"message_stop\"}\n\n"
                    ),
                ),
                // 13. OpenAI SSE: stop followed by new role delta (starting second message after termination)
                (
                    "text/event-stream",
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"Done\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":300,\"completion_tokens\":20,\"total_tokens\":320}}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"},\"finish_reason\":null}]}\n\n",
                        "data: [DONE]\n\n"
                    ),
                ),
            ];
            for (ctype, body) in responses {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
                let _ = sock.shutdown().await;
            }
        });

        let mut oa_settings = ProviderSettings::default();
        oa_settings.endpoint = Some(format!("http://{addr}/v1"));
        oa_settings.model = "gpt-5-mini".into();
        let mut ant_settings = oa_settings.clone();
        ant_settings.model = "claude-sonnet-4-5".into();
        let key = ApiKey::new("sk-late-sse-key".into()).unwrap();
        let msgs = [json!({"role": "user", "content": "Edit"})];

        // 1. OpenAI late content delta after stop
        let e1 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "l1", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e1.charged && !e1.usage_complete);
        assert_eq!(e1.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 50, total_tokens: 650 }));

        // 2. OpenAI late tool_calls delta after stop
        let e2 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "l2", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e2.charged && !e2.usage_complete);
        assert_eq!(e2.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 50, total_tokens: 650 }));

        // 3. OpenAI payload after [DONE]
        let e3 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "l3", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e3.charged && !e3.usage_complete);
        assert_eq!(e3.usage, Some(TokenUsage { input_tokens: 100, output_tokens: 10, total_tokens: 110 }));

        // 4. OpenAI numeric finish_reason: 123
        let e4 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "l4", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e4.charged && !e4.usage_complete);

        // 5. Anthropic late content_block_delta after end_turn
        let e5 = run_tool_turn_accounted(ProviderId::Anthropic, &ant_settings, &key, "l5", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e5.charged && !e5.usage_complete);
        assert_eq!(e5.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 50, total_tokens: 650 }));

        // 6. Anthropic event after message_stop
        let e6 = run_tool_turn_accounted(ProviderId::Anthropic, &ant_settings, &key, "l6", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e6.charged && !e6.usage_complete);
        assert_eq!(e6.usage, Some(TokenUsage { input_tokens: 100, output_tokens: 10, total_tokens: 110 }));

        // 7. OpenAI JSON top stop + error.code=content_filter -> content_filter + refusal message + 600/70
        let e7 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "l7", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e7.charged && !e7.usage_complete);
        assert_eq!(e7.finish_reason.as_deref(), Some("content_filter"));
        assert_eq!(e7.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 70, total_tokens: 670 }));
        assert!(e7.message.to_ascii_lowercase().contains("refused"), "{}", e7.message);

        // 8. OpenAI JSON error.finish_reason=unknown + error.code=content_filter -> content_filter
        let e8 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "l8", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e8.charged && !e8.usage_complete);
        assert_eq!(e8.finish_reason.as_deref(), Some("content_filter"));
        assert!(e8.message.to_ascii_lowercase().contains("refused"), "{}", e8.message);

        // 9. Anthropic JSON top end_turn + error.type=refusal -> refusal + 600/70
        let e9 = run_tool_turn_accounted(ProviderId::Anthropic, &ant_settings, &key, "l9", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e9.charged && !e9.usage_complete);
        assert_eq!(e9.finish_reason.as_deref(), Some("refusal"));
        assert_eq!(e9.usage, Some(TokenUsage { input_tokens: 600, output_tokens: 70, total_tokens: 670 }));
        assert!(e9.message.to_ascii_lowercase().contains("refused"), "{}", e9.message);

        // 10. OpenAI JSON numeric finish_reason: 123
        let e10 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "l10", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e10.charged && !e10.usage_complete);

        // 11. Anthropic duplicate message_start AFTER end_turn fails closed and preserves monotonic 650/55 subtotal
        let e11 = run_tool_turn_accounted(ProviderId::Anthropic, &ant_settings, &key, "l11", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e11.charged && !e11.usage_complete);
        assert_eq!(e11.usage, Some(TokenUsage { input_tokens: 650, output_tokens: 55, total_tokens: 705 }));

        // 12. Anthropic duplicate message_start BEFORE end_turn fails closed and preserves monotonic 250/20 subtotal
        let e12 = run_tool_turn_accounted(ProviderId::Anthropic, &ant_settings, &key, "l12", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e12.charged && !e12.usage_complete);
        assert_eq!(e12.usage, Some(TokenUsage { input_tokens: 250, output_tokens: 20, total_tokens: 270 }));

        // 13. OpenAI stop followed by new role delta fails closed
        let e13 = run_tool_turn_accounted(ProviderId::Custom, &oa_settings, &key, "l13", &msgs, &[], &CancellationToken::new()).await.unwrap_err();
        assert!(e13.charged && !e13.usage_complete);
        assert_eq!(e13.usage, Some(TokenUsage { input_tokens: 300, output_tokens: 20, total_tokens: 320 }));

        server.await.unwrap();
    }
}
