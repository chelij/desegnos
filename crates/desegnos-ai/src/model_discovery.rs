use crate::net::{ERROR_BODY_LIMIT, IDLE, MODELS_BODY_LIMIT, PROBE_IDLE, bounded_body};
use crate::transport::{authorization, check_status};
use crate::{AuthenticationMethod, ChatgptModel};
use reqwest::header::{ACCEPT, AUTHORIZATION};
use serde::Deserialize;
const MAX_CHATGPT_MODELS: usize = 2048;
use crate::{
    ApiKey, CancellationToken, ErrorKind, MAX_OUTPUT_TOKENS, ModelInfo, ProviderError, ProviderId,
    ReasoningEffort, Result,
};
use reqwest::{Client, RequestBuilder, header::HeaderValue};
use serde_json::Value;
use std::collections::HashSet;
use tokio::time::Instant;

const MAX_MODEL_PAGES: usize = 32;
const MAX_MODELS: usize = 4096;
#[derive(Clone, Copy)]
enum Pagination {
    None,
    Offset(usize),
    Token,
    AfterId,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum DiscoveryPricing {
    Catalogue,
    Openrouter,
    Local,
}
#[derive(Clone, Copy)]
pub(crate) struct DiscoveryProfile {
    path: &'static str,
    cursor: &'static str,
    entries: &'static str,
    pagination: Pagination,
    generation_method: Option<&'static str>,
    id_field: &'static str,
    id_prefix: Option<&'static str>,
    name_field: &'static str,
    context_field: &'static str,
    output_field: &'static str,
    pricing: DiscoveryPricing,
}
pub(crate) const STANDARD_DISCOVERY: DiscoveryProfile = DiscoveryProfile {
    path: "models",
    cursor: "after_id",
    entries: "data",
    pagination: Pagination::None,
    generation_method: None,
    id_field: "id",
    id_prefix: None,
    name_field: "display_name",
    context_field: "context_window",
    output_field: "max_output_tokens",
    pricing: DiscoveryPricing::Catalogue,
};
pub(crate) const OPENCODE_GO_DISCOVERY: DiscoveryProfile = DiscoveryProfile {
    path: "v1/models",
    name_field: "name",
    context_field: "context",
    output_field: "output",
    ..STANDARD_DISCOVERY
};
pub(crate) const OPENROUTER_DISCOVERY: DiscoveryProfile = DiscoveryProfile {
    path: "models/user",
    cursor: "offset",
    pagination: Pagination::Offset(100),
    name_field: "name",
    context_field: "context_length",
    pricing: DiscoveryPricing::Openrouter,
    ..STANDARD_DISCOVERY
};
pub(crate) const GOOGLE_DISCOVERY: DiscoveryProfile = DiscoveryProfile {
    cursor: "pageToken",
    entries: "models",
    pagination: Pagination::Token,
    generation_method: Some("generateContent"),
    id_field: "name",
    id_prefix: Some("models/"),
    name_field: "displayName",
    context_field: "inputTokenLimit",
    output_field: "outputTokenLimit",
    ..STANDARD_DISCOVERY
};
pub(crate) const ANTHROPIC_DISCOVERY: DiscoveryProfile = DiscoveryProfile {
    pagination: Pagination::AfterId,
    context_field: "max_input_tokens",
    output_field: "max_tokens",
    ..STANDARD_DISCOVERY
};

pub(crate) const LOCAL_DISCOVERY: DiscoveryProfile = DiscoveryProfile {
    pricing: DiscoveryPricing::Local,
    ..STANDARD_DISCOVERY
};

pub(crate) async fn list_models(
    provider: ProviderId,
    client: &Client,
    endpoint: &str,
    key: &ApiKey,
    cancel: &CancellationToken,
) -> Result<Vec<ModelInfo>> {
    let profile = provider.spec().discovery;
    let deadline = Instant::now() + IDLE;
    let mut cursor: Option<String> = None;
    let mut cursors = HashSet::new();
    let mut ids = HashSet::new();
    let mut result = Vec::new();
    for _ in 0..MAX_MODEL_PAGES {
        if cancel.is_cancelled() {
            return Err(failure(ErrorKind::Cancelled));
        }
        let mut url = reqwest::Url::parse(&format!("{endpoint}/{}", profile.path))
            .map_err(|_| failure(ErrorKind::InvalidSettings))?;
        if let Pagination::Offset(size) = profile.pagination {
            url.query_pairs_mut()
                .append_pair("limit", &size.to_string());
        }
        if let Some(cursor) = &cursor {
            url.query_pairs_mut().append_pair(profile.cursor, cursor);
        }
        let request = client.get(url).header("accept", "application/json");
        let request = authorize(provider, request, key)?;
        let mut response = crate::retry::send(
            request,
            cancel,
            crate::retry::RetryPolicy::new(deadline, PROBE_IDLE, MODELS_BODY_LIMIT),
            &|_| {},
        )
        .await?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = crate::net::bounded_body(&mut response, ERROR_BODY_LIMIT, cancel, deadline)
                .await
                .map_err(|error| failure(error.kind))?;
            return Err(crate::providers::foreign_http_error(
                status, &body, key, None, None,
            ));
        }
        let bytes = crate::net::bounded_body(&mut response, MODELS_BODY_LIMIT, cancel, deadline)
            .await
            .map_err(|error| failure(error.kind))?;
        let body: Value =
            serde_json::from_slice(&bytes).map_err(|_| failure(ErrorKind::Malformed))?;
        let entries = body[profile.entries]
            .as_array()
            .ok_or_else(|| failure(ErrorKind::Malformed))?;
        for entry in entries {
            if ids.len() >= MAX_MODELS {
                return Err(failure(ErrorKind::OutputLimit));
            }
            if provider == ProviderId::OpencodeGo
                && entry.get("type").is_some_and(|kind| kind != "chat")
            {
                continue;
            }
            if let Some(method) = profile.generation_method {
                match entry.get("supportedGenerationMethods") {
                    None | Some(Value::Null) => continue,
                    Some(Value::Array(methods)) => {
                        if !methods.iter().any(|value| value.as_str() == Some(method)) {
                            continue;
                        }
                    }
                    _ => return Err(failure(ErrorKind::Malformed)),
                }
            }
            let mut model = parse_model(provider, entry)?;
            if !ids.insert(model.id.clone())
                || key.appears_in(&model.id)
                || key.appears_in(&model.name)
                || model
                    .reasoning_efforts
                    .iter()
                    .any(|effort| key.appears_in(effort.as_str()))
            {
                return Err(failure(ErrorKind::Malformed));
            }
            if profile.generation_method.is_some() && entry["thinking"] == false {
                model.reasoning_efforts = vec![ReasoningEffort::Other("none".into())];
            }
            result.push(model);
        }
        cursor = match profile.pagination {
            Pagination::Offset(size) if entries.len() == size => Some(
                (cursor
                    .as_ref()
                    .map(|value| value.parse::<usize>())
                    .transpose()
                    .map_err(|_| failure(ErrorKind::Malformed))?
                    .unwrap_or(0)
                    + entries.len())
                .to_string(),
            ),
            Pagination::Token => match body.get("nextPageToken") {
                None | Some(Value::Null) => None,
                Some(Value::String(value)) if value.is_empty() => None,
                Some(Value::String(value)) => Some(value.clone()),
                _ => return Err(failure(ErrorKind::Malformed)),
            },
            Pagination::AfterId => match body.get("has_more") {
                Some(Value::Bool(true)) => Some(
                    body["last_id"]
                        .as_str()
                        .ok_or_else(|| failure(ErrorKind::Malformed))?
                        .into(),
                ),
                None | Some(Value::Bool(false)) => None,
                _ => return Err(failure(ErrorKind::Malformed)),
            },
            _ => None,
        };
        let Some(next) = &cursor else {
            return Ok(result);
        };
        if next.is_empty()
            || next.len() > 2048
            || !next.bytes().all(|byte| byte.is_ascii_graphic())
            || key.appears_in(next)
            || !cursors.insert(next.clone())
        {
            return Err(failure(ErrorKind::Malformed));
        }
    }
    Err(failure(ErrorKind::OutputLimit))
}

pub(crate) async fn probe_model(
    provider: ProviderId,
    client: &Client,
    endpoint: &str,
    model: &str,
    key: &ApiKey,
    cancel: &CancellationToken,
    policy: crate::retry::RetryPolicy,
) -> Result<()> {
    if cancel.is_cancelled() {
        return Err(ProviderError::before(ErrorKind::Cancelled));
    }
    let request = authorize(
        provider,
        client
            .get(format!("{endpoint}/models/{model}"))
            .header("accept", "application/json"),
        key,
    )?;
    let mut response = crate::retry::send(request, cancel, policy, &|_| {}).await?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let request_id = crate::net::request_id(response.headers()).map(str::to_owned);
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let body = bounded_body(&mut response, ERROR_BODY_LIMIT, cancel, policy.deadline).await?;
        return Err(crate::providers::foreign_http_error(
            status,
            &body,
            key,
            content_type.as_deref(),
            request_id.as_deref(),
        ));
    }
    if provider == ProviderId::Openai {
        let bytes = bounded_body(&mut response, ERROR_BODY_LIMIT, cancel, policy.deadline).await?;
        let result: Value = serde_json::from_slice(&bytes)
            .map_err(|_| ProviderError::before(ErrorKind::Malformed))?;
        if result.get("id").and_then(Value::as_str) != Some(model)
            || result.get("object").and_then(Value::as_str) != Some("model")
        {
            return Err(ProviderError::before(ErrorKind::ModelUnavailable));
        }
    }
    Ok(())
}

pub(crate) fn authorize(
    provider: ProviderId,
    request: RequestBuilder,
    key: &ApiKey,
) -> Result<RequestBuilder> {
    use crate::providers::AuthHeader;
    if key.is_anonymous() {
        return if provider == ProviderId::Local {
            Ok(request)
        } else {
            Err(failure(ErrorKind::InvalidCredential))
        };
    }
    let style = provider.spec().auth;
    let value = zeroize::Zeroizing::new(match style {
        AuthHeader::Bearer => format!("Bearer {}", key.expose()),
        _ => key.expose().to_owned(),
    });
    let mut header =
        HeaderValue::from_str(&value).map_err(|_| failure(ErrorKind::InvalidCredential))?;
    header.set_sensitive(true);
    Ok(match style {
        AuthHeader::Bearer => request.header("authorization", header),
        AuthHeader::Anthropic => request
            .header("x-api-key", header)
            .header("anthropic-version", "2023-06-01"),
        AuthHeader::Google => request.header("x-goog-api-key", header),
    })
}

fn supports_image_output(id: &str, name: &str, entry: &Value) -> bool {
    for path in ["/architecture/output_modalities", "/outputModalities", "/output_modalities"] {
        if let Some(modalities) = entry.pointer(path).and_then(Value::as_array) {
            return modalities
                .iter()
                .filter_map(Value::as_str)
                .any(|m| m.eq_ignore_ascii_case("image"));
        }
    }
    let id_lower = id.to_ascii_lowercase();
    let name_lower = name.to_ascii_lowercase();
    let matches_image = |s: &str| {
        s.contains("image")
            || s.contains("imagen")
            || s.contains("dall-e")
            || s.contains("nano-banana")
            || s.contains("banana")
            || s.contains("flux")
            || s.contains("sdxl")
            || s.contains("stable-diffusion")
            || s.contains("recraft")
            || s.contains("ideogram")
    };
    matches_image(&id_lower) || matches_image(&name_lower)
}

fn parse_vision_capability(provider: ProviderId, id: &str, entry: &Value) -> Option<bool> {
    if let Some(modalities) = entry
        .pointer("/architecture/input_modalities")
        .or_else(|| entry.get("input_modalities"))
        .and_then(Value::as_array)
    {
        return Some(modalities.iter().any(|item| item.as_str() == Some("image")));
    }
    if let Some(image) = entry
        .pointer("/capabilities/input/image")
        .and_then(Value::as_bool)
    {
        return Some(image);
    }
    let lower = id.to_ascii_lowercase();
    match provider {
        ProviderId::Anthropic => {
            (lower.starts_with("claude-3")
                || lower.starts_with("claude-sonnet-")
                || lower.starts_with("claude-opus-")
                || lower.starts_with("claude-haiku-"))
            .then_some(true)
        }
        ProviderId::Google => lower.contains("gemini").then_some(true),
        ProviderId::Openai => {
            if lower.starts_with("o1-mini") || lower.starts_with("o1-preview") {
                Some(false)
            } else if lower.starts_with("gpt-4o")
                || lower.starts_with("gpt-4.1")
                || lower.starts_with("gpt-4.5")
                || lower.starts_with("gpt-5")
                || lower.starts_with("gpt-6")
                || lower.starts_with("o1")
                || lower.starts_with("o3")
                || lower.starts_with("o4")
            {
                Some(true)
            } else {
                None
            }
        }
        ProviderId::Deepseek => {
            if lower.contains("deepseek-v4-pro") {
                Some(false)
            } else if lower.contains("deepseek") {
                Some(true)
            } else {
                None
            }
        }
        ProviderId::Openrouter | ProviderId::OpencodeGo | ProviderId::Local | ProviderId::Custom => {
            None
        }
    }
}

fn parse_model(provider: ProviderId, entry: &Value) -> Result<ModelInfo> {
    let profile = provider.spec().discovery;
    let raw = entry[profile.id_field]
        .as_str()
        .ok_or_else(|| failure(ErrorKind::Malformed))?;
    let id = match profile.id_prefix {
        Some(prefix) => raw
            .strip_prefix(prefix)
            .ok_or_else(|| failure(ErrorKind::Malformed))?,
        None => raw,
    };
    let name = match entry.get(profile.name_field) {
        Some(Value::String(name)) if provider == ProviderId::Google && name.trim().is_empty() => {
            None
        }
        Some(Value::String(name)) => Some(name.as_str()),
        None | Some(Value::Null) => None,
        _ => return Err(failure(ErrorKind::Malformed)),
    };
    if let Some(name) = name
        && (name.trim().is_empty() || name.len() > 256 || name.chars().any(char::is_control))
    {
        return Err(failure(ErrorKind::Malformed));
    }
    if !crate::settings::valid_model_id(id) {
        return Err(failure(ErrorKind::Malformed));
    }
    let mut model = provider
        .catalogue()
        .into_iter()
        .find(|model| model.id == id)
        .unwrap_or_else(|| ModelInfo {
            id: id.into(),
            name: id.into(),
            pricing_required: true,
            ..Default::default()
        });
    if let Some(name) = name {
        model.name = name.into();
    }
    if supports_image_output(&model.id, &model.name, entry) {
        model.image_output = true;
    }
    if let Some(vision) = parse_vision_capability(provider, &model.id, entry) {
        model.supports_vision = Some(vision);
    }
    let limits = if provider == ProviderId::OpencodeGo {
        &entry["limit"]
    } else {
        entry
    };
    let allow_zero_limit = provider == ProviderId::Google;
    if let Some(limit) = positive_limit(limits, profile.context_field, allow_zero_limit)? {
        model.context_window_tokens = limit.min(crate::CONTEXT_WINDOW_TOKENS);
    }
    if let Some(limit) = positive_limit(limits, profile.output_field, allow_zero_limit)? {
        model.max_output_tokens = u32::try_from(limit.min(u64::from(MAX_OUTPUT_TOKENS))).unwrap();
    }
    if profile.pricing == DiscoveryPricing::Openrouter {
        if let Some(top) = entry.get("top_provider")
            && let Some(limit) = positive_limit(top, "max_completion_tokens", false)?
        {
            model.max_output_tokens =
                u32::try_from(limit.min(u64::from(MAX_OUTPUT_TOKENS))).unwrap();
        }
        let prompt = price(entry.pointer("/pricing/prompt"), 1_000_000.0)?;
        let completion = price(entry.pointer("/pricing/completion"), 1_000_000.0)?;
        let request = price(entry.pointer("/pricing/request"), 1.0)?
            .or_else(|| entry.pointer("/pricing/request").is_none().then_some(0.0));
        let image = price(entry.pointer("/pricing/image"), 1.0)?
            .or_else(|| entry.pointer("/pricing/image").is_none().then_some(0.0));
        if let (Some(input), Some(output), Some(request_usd), Some(image_usd)) =
            (prompt, completion, request, image)
        {
            model.input_usd_per_million = input;
            model.output_usd_per_million = output;
            model.long_context_input_usd_per_million = input;
            model.long_context_output_usd_per_million = output;
            model.pricing_required = false;
            model.default_pricing = Some(crate::ModelPricing {
                model: model.id.clone(),
                input_usd_per_million: input,
                output_usd_per_million: output,
                request_usd,
                image_usd,
            });
            model.source_url = "https://openrouter.ai/api/v1/models/user".into();
        }
    }
    if profile.pricing == DiscoveryPricing::Local {
        model.default_pricing = Some(crate::ModelPricing {
            model: model.id.clone(),
            ..Default::default()
        });
    }
    if let Some(levels) = entry
        .get("supported_reasoning_levels")
        .filter(|value| !value.is_null())
    {
        let levels = levels
            .as_array()
            .ok_or_else(|| failure(ErrorKind::Malformed))?;
        model.reasoning_efforts = levels
            .iter()
            .map(|level| {
                serde_json::from_value(level["effort"].clone())
                    .map_err(|_| failure(ErrorKind::Malformed))
            })
            .collect::<Result<Vec<_>>>()?;
    } else if provider == ProviderId::OpencodeGo
        && let Some(reasoning) = entry
            .pointer("/capabilities/reasoning")
            .filter(|value| !value.is_null())
    {
        if let Some(efforts) = parse_reasoning_capability(reasoning)? {
            model.reasoning_efforts = efforts;
        }
    } else if let Some(effort) = entry
        .pointer("/capabilities/effort")
        .filter(|value| !value.is_null())
    {
        let effort = effort
            .as_object()
            .ok_or_else(|| failure(ErrorKind::Malformed))?;
        model.reasoning_efforts = effort
            .iter()
            .filter(|(_, support)| support["supported"] == true)
            .map(|(name, _)| {
                ReasoningEffort::try_from(name.clone()).map_err(|_| failure(ErrorKind::Malformed))
            })
            .collect::<Result<Vec<_>>>()?;
    }
    if model.reasoning_efforts.len() > 32
        || model
            .reasoning_efforts
            .iter()
            .enumerate()
            .any(|(index, effort)| model.reasoning_efforts[..index].contains(effort))
    {
        return Err(failure(ErrorKind::Malformed));
    }
    if model.reasoning_efforts.is_empty() {
        model
            .reasoning_efforts
            .push(ReasoningEffort::Other("none".into()));
    }
    Ok(model)
}

fn parse_reasoning_capability(reasoning: &Value) -> Result<Option<Vec<ReasoningEffort>>> {
    let reasoning = reasoning
        .as_object()
        .ok_or_else(|| failure(ErrorKind::Malformed))?;
    if let Some(supported) = reasoning.get("supported") {
        match supported.as_bool() {
            Some(false) => return Ok(Some(vec![ReasoningEffort::Other("none".into())])),
            Some(true) => {}
            None => return Err(failure(ErrorKind::Malformed)),
        }
    }
    let Some(effort) = reasoning.get("effort").filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let effort = effort
        .as_array()
        .ok_or_else(|| failure(ErrorKind::Malformed))?;
    let mut efforts = Vec::new();
    for level in effort {
        let level = level
            .as_str()
            .ok_or_else(|| failure(ErrorKind::Malformed))?;
        let level = ReasoningEffort::try_from(level.to_owned())
            .map_err(|_| failure(ErrorKind::Malformed))?;
        if !efforts.contains(&level) {
            efforts.push(level);
        }
        if efforts.len() > 32 {
            return Err(failure(ErrorKind::Malformed));
        }
    }
    Ok(Some(efforts))
}

fn positive_limit(entry: &Value, field: &str, allow_zero: bool) -> Result<Option<u64>> {
    match entry.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_u64() {
            Some(0) if allow_zero => Ok(None),
            Some(v) if v > 0 => Ok(Some(v)),
            _ => Err(failure(ErrorKind::Malformed)),
        },
    }
}

fn price(value: Option<&Value>, multiplier: f64) -> Result<Option<f64>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => {
            let rate = value
                .as_f64()
                .or_else(|| value.as_str().and_then(|value| value.parse::<f64>().ok()))
                .filter(|value| {
                    value.is_finite() && *value >= 0.0 && *value * multiplier <= 1_000_000.0
                });
            Ok(rate.map(|rate| rate * multiplier))
        }
    }
}

fn failure(kind: ErrorKind) -> ProviderError {
    ProviderError::before(kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AuthenticationMethod, ModelPricing, ProviderSettings, SubmissionOutcome};
    use desegnos_core::GenerationMode;
    use serde_json::json;

    #[tokio::test]
    async fn opencode_go_catalogue_uses_the_workspace_key_and_lists_chat_models() {
        let server = start_server(vec![(
            200,
            json!({"object":"list","data":[
                {"id":"kimi-k3","name":"Kimi K3","type":"chat","limit":{"context":64000,"output":16000},
                 "capabilities":{"reasoning":{"supported":true,"effort":["max"]}}},
                {"id":"text-embedding-3-small","type":"embedding"},
                {"id":"jev-1.14","type":"decision"},
                {"id":"glm-5.3","object":"model"}
            ]}),
        )])
        .await;
        let endpoint = server.endpoint.strip_suffix("/v1").unwrap();
        let models = list_models(
            ProviderId::OpencodeGo,
            &client(),
            &format!("{endpoint}/inference/go"),
            &key(),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].name, "Kimi K3");
        assert_eq!(models[0].context_window_tokens, 64000);
        assert_eq!(models[0].max_output_tokens, 16000);
        assert!(models[0].pricing_required);
        assert_eq!(
            models[0].reasoning_efforts,
            vec![ReasoningEffort::Other("max".into())]
        );
        assert_eq!(models[1].id, "glm-5.3");
        assert_eq!(
            models[1].reasoning_efforts,
            vec![ReasoningEffort::Other("none".into())]
        );
        assert_eq!(models[0].supports_vision, None);
        let requests = server.requests();
        assert_eq!(requests[0].method, "GET");
        assert!(requests[0].path.starts_with("/inference/go/v1/models"));
        assert!(
            requests[0]
                .headers
                .to_ascii_lowercase()
                .contains(&format!("authorization: bearer {}", key().expose()))
        );
    }

    #[tokio::test]
    async fn openrouter_and_opencode_parse_explicit_vision_capabilities_and_keep_unknown_distinct() {
        let server = start_server(vec![(
            200,
            json!({"data":[
                {"id":"vision-model","name":"Vision","architecture":{"input_modalities":["text","image"]},"context_length":64000,"pricing":{"prompt":"0.000001","completion":"0.000002"}},
                {"id":"text-only-model","name":"Text Only","architecture":{"input_modalities":["text"]},"context_length":64000,"pricing":{"prompt":"0.000001","completion":"0.000002"}},
                {"id":"unlisted-model","name":"Unlisted","context_length":64000,"pricing":{"prompt":"0.000001","completion":"0.000002"}}
            ]}),
        )])
        .await;
        let models = list_models(
            ProviderId::Openrouter,
            &client(),
            &server.endpoint,
            &key(),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(models[0].supports_vision, Some(true));
        assert!(models[0].vision_enabled());
        assert_eq!(models[1].supports_vision, Some(false));
        assert!(!models[1].vision_enabled());
        assert_eq!(models[2].supports_vision, None);
        assert!(models[2].vision_enabled());
    }

    async fn start_server(replies: Vec<(u16, Value)>) -> crate::tests::Server {
        crate::tests::Server::start_sequence(
            replies
                .into_iter()
                .map(|(status, body)| crate::tests::Reply::json(status, body))
                .collect(),
        )
        .await
    }
    fn client() -> Client {
        Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .unwrap()
    }
    fn key() -> ApiKey {
        ApiKey::new("synthetic-model-discovery-key".into()).unwrap()
    }

    #[tokio::test]
    async fn custom_catalogue_uses_configured_base_url_and_requires_prices() {
        let server = start_server(vec![(
            200,
            serde_json::json!({"data":[{"id":"hf:deepseek-ai/DeepSeek-V4.1-Flash-1017"}]}),
        )])
        .await;
        let settings = crate::ProviderSettings {
            endpoint: Some(format!(
                "{}/openai/v1/",
                server.endpoint.trim_end_matches("/v1")
            )),
            ..ProviderId::Custom.defaults()
        };
        let adapter = crate::ProviderClient::with_settings(
            ProviderId::Custom,
            crate::OpenAiClient::new().unwrap(),
            &settings,
        )
        .unwrap();
        let models = adapter
            .list_api_models(&key(), &CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(models[0].id, "hf:deepseek-ai/DeepSeek-V4.1-Flash-1017");
        assert!(models[0].pricing_required);
        assert!(models[0].default_pricing.is_none());
        let requests = server.requests();
        assert_eq!(requests[0].method, "GET");
        assert!(requests[0].path.starts_with("/openai/v1/models"));
        assert!(
            requests[0]
                .headers
                .to_ascii_lowercase()
                .contains("authorization: bearer synthetic-model-discovery-key")
        );
    }

    #[tokio::test]
    async fn google_discovery_skips_non_generate_models_with_zero_limits_or_omitted_methods() {
        let server = start_server(vec![(
            200,
            json!({
                "models": [
                    {"name": "models/imagen-3.0-generate-002", "displayName": "Imagen 3", "inputTokenLimit": 480, "outputTokenLimit": 0, "supportedGenerationMethods": ["predict"]},
                    {"name": "models/veo-2.0-generate-001", "inputTokenLimit": 0, "outputTokenLimit": 0},
                    {"name": "models/gemini-2.5-flash", "displayName": "", "inputTokenLimit": 1_048_576, "outputTokenLimit": 0, "supportedGenerationMethods": ["generateContent"]},
                    {"name": "models/gemini-2.5-pro", "displayName": "Gemini 2.5 Pro", "inputTokenLimit": 1_048_576, "outputTokenLimit": 65_536, "supportedGenerationMethods": ["generateContent", "countTokens"]}
                ]
            }),
        )])
        .await;
        let models = list_models(
            ProviderId::Google,
            &client(),
            &server.endpoint,
            &key(),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["gemini-2.5-flash", "gemini-2.5-pro"]
        );
        assert_eq!(models[0].name, "gemini-2.5-flash");
        assert_eq!(models[1].name, "Gemini 2.5 Pro");
        assert_eq!(models[1].max_output_tokens, 65_536);
    }

    #[tokio::test]
    async fn account_catalogues_follow_pagination_and_preserve_provider_metadata() {
        for provider in [
            ProviderId::Openai,
            ProviderId::Anthropic,
            ProviderId::Google,
        ] {
            let pages = match provider {
                ProviderId::Openai => vec![
                    json!({"data":[{"id":"ft:future-model:account:job"},{"id":crate::MODEL_ID}]}),
                ],
                ProviderId::Anthropic => vec![
                    json!({"data":[{"id":"future-claude","display_name":"New Claude","max_input_tokens":100_000,"max_tokens":4096,"capabilities":{"effort":{"supported":true,"low":{"supported":true},"max":{"supported":true}}}}],"has_more":true,"last_id":"future-claude"}),
                    json!({"data":[{"id":"new-claude","display_name":"Another Claude"}],"has_more":false}),
                ],
                _ => vec![
                    json!({"models":[{"name":"models/embed","supportedGenerationMethods":["embedContent"]},{"name":"models/future-gemini","displayName":"New Gemini","inputTokenLimit":120_000,"outputTokenLimit":2048,"thinking":false,"supportedGenerationMethods":["generateContent"]}],"nextPageToken":"cursor/?+"}),
                    json!({"models":[{"name":"models/new-gemini","supportedGenerationMethods":["generateContent"]}]}),
                ],
            };
            let count = pages.len();
            let server = start_server(pages.into_iter().map(|page| (200, page)).collect()).await;
            let models = list_models(
                provider,
                &client(),
                &server.endpoint,
                &key(),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
            assert_eq!(models.len(), 2);
            assert!(models[0].pricing_required);
            assert!(models[0].verified_at.is_empty());
            assert!(models[0].source_url.is_empty());
            if provider == ProviderId::Openai {
                assert!(!models[1].pricing_required);
            }
            if provider == ProviderId::Anthropic {
                assert_eq!(models[0].context_window_tokens, 100_000);
                assert_eq!(models[0].max_output_tokens, 4096);
                assert_eq!(
                    models[0]
                        .reasoning_efforts
                        .iter()
                        .map(ReasoningEffort::as_str)
                        .collect::<Vec<_>>(),
                    ["low", "max"]
                );
            }
            if provider == ProviderId::Google {
                assert_eq!(models[0].max_output_tokens, 2048);
            }
            let captured = server.requests();
            assert_eq!(captured.len(), count);
            let auth_header = match provider {
                ProviderId::Openai => "authorization: bearer ",
                ProviderId::Anthropic => "x-api-key: ",
                _ => "x-goog-api-key: ",
            };
            for request in captured.iter() {
                assert_eq!(request.method, "GET");
                assert!(request.path.starts_with("/v1/models"));
                assert!(request.headers.to_ascii_lowercase().contains(auth_header));
                assert!(!request.path.contains(key().expose()));
            }
            if count == 2 {
                let path = captured[1].path.as_str();
                let url = reqwest::Url::parse(&format!("http://localhost{path}")).unwrap();
                assert_eq!(
                    url.query_pairs().next().unwrap().1,
                    if provider == ProviderId::Google {
                        "cursor/?+"
                    } else {
                        "future-claude"
                    }
                );
            }
        }
    }

    #[test]
    fn opencode_go_reasoning_capability_is_validated_and_deduplicated() {
        let model = |capabilities: Value| {
            parse_model(
                ProviderId::OpencodeGo,
                &json!({
                    "id":"deepseek-v4.1-flash",
                    "name":"DeepSeek V4.1 Flash",
                    "type":"chat",
                    "limit":{"context":1_000_000,"output":32_768},
                    "capabilities":{"reasoning":capabilities}
                }),
            )
        };
        assert_eq!(
            model(json!({"supported":true,"effort":["low","high","max","high"]}))
                .unwrap()
                .reasoning_efforts,
            vec![
                ReasoningEffort::Low,
                ReasoningEffort::High,
                ReasoningEffort::Other("max".into())
            ]
        );
        assert_eq!(
            model(json!({"supported":false,"effort":["low"]}))
                .unwrap()
                .reasoning_efforts,
            vec![ReasoningEffort::Other("none".into())]
        );
        assert_eq!(
            model(json!({"supported":true}))
                .unwrap()
                .reasoning_efforts,
            vec![ReasoningEffort::Other("none".into())]
        );
        assert_eq!(
            model(json!({"supported":true,"effort":["low","bad level"]}))
                .unwrap_err()
                .kind,
            ErrorKind::Malformed
        );
        assert_eq!(
            model(json!({"supported":"yes","effort":["low"]}))
                .unwrap_err()
                .kind,
            ErrorKind::Malformed
        );
    }

    #[test]
    fn zero_prices_allow_a_zero_budget_for_opencode_go_subscriptions() {
        let model = parse_model(
            ProviderId::OpencodeGo,
            &json!({
                "id":"deepseek-v4.1-flash",
                "name":"DeepSeek V4.1 Flash",
                "type":"chat",
                "limit":{"context":1_000_000,"output":32_768}
            }),
        )
        .unwrap();
        assert!(model.pricing_required);
        let mut settings = ProviderSettings {
            model: model.id.clone(),
            max_output_tokens: model.max_output_tokens,
            reasoning_effort: model.reasoning_efforts[0].clone(),
            spending_limit_usd: 0.0,
            pricing: Some(ModelPricing {
                model: model.id.clone(),
                ..Default::default()
            }),
            ..ProviderSettings::default()
        };
        model.validate_api_settings(&settings).unwrap();
        let client =
            crate::ProviderClient::new(ProviderId::OpencodeGo, crate::OpenAiClient::new().unwrap())
                .unwrap();
        let estimate = client
            .estimate(
                AuthenticationMethod::ApiKey,
                &crate::tests::snapshot(GenerationMode::Element),
                GenerationMode::Element,
                &desegnos_core::candidate_schema(),
                &settings,
            )
            .unwrap();
        assert_eq!(estimate.estimate_usd, 0.0);

        settings.pricing.as_mut().unwrap().output_usd_per_million = 1.0;
        assert_eq!(
            model.validate_api_settings(&settings).unwrap_err().kind,
            ErrorKind::InvalidSettings
        );
        settings.pricing = None;
        assert_eq!(
            model.validate_api_settings(&settings).unwrap_err().kind,
            ErrorKind::InvalidSettings
        );
    }

    #[tokio::test]
    async fn openrouter_uses_account_catalogue_pagination_and_prices() {
        let records: Vec<_> = (0..100).map(|i| json!({"id":format!("vendor/future-{i}:free"),"name":format!("Future {i}"),"context_length":100_000,"top_provider":{"max_completion_tokens":4096},"pricing":{"prompt":"0.000002","completion":"0.000008","request":"0.01","image":"0.02"}})).collect();
        let server = start_server(vec![
            (200, json!({"data":records})),
            (
                200,
                json!({"data":[{"id":"vendor/last","pricing":{"prompt":"-1","completion":"0"}}]}),
            ),
        ])
        .await;
        let models = list_models(
            ProviderId::Openrouter,
            &client(),
            &server.endpoint,
            &key(),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(models.len(), 101);
        let quoted = &models[0];
        assert_eq!(quoted.id, "vendor/future-0:free");
        assert_eq!(quoted.context_window_tokens, 100_000);
        assert_eq!(quoted.max_output_tokens, 4096);
        assert!(!quoted.pricing_required);
        let pricing = quoted.default_pricing.as_ref().unwrap();
        assert_eq!(
            (
                pricing.input_usd_per_million,
                pricing.output_usd_per_million,
                pricing.request_usd,
                pricing.image_usd
            ),
            (2.0, 8.0, 0.01, 0.02)
        );
        let mut settings = ProviderSettings {
            model: quoted.id.clone(),
            max_output_tokens: 4096,
            reasoning_effort: ReasoningEffort::Other("none".into()),
            pricing: Some(pricing.clone()),
            ..Default::default()
        };
        quoted.validate_api_settings(&settings).unwrap();
        settings.pricing.as_mut().unwrap().request_usd = 0.0;
        assert!(quoted.validate_api_settings(&settings).is_err());
        assert!(models[100].pricing_required && models[100].default_pricing.is_none());
        let requests = server.requests();
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[0].path, "/v1/models/user?limit=100");
        assert_eq!(
            requests[1].path,
            "/v1/models/user?limit=100&offset=100"
        );
        assert!(
            requests[0]
                .headers
                .to_ascii_lowercase()
                .contains("authorization: bearer ")
        );
    }

    #[tokio::test]
    async fn local_discovery_needs_no_key_and_preserves_server_model_identifiers() {
        let server = start_server(vec![(200,json!({"data":[{"id":"org/model:latest","context_window":100_000,"max_output_tokens":4096}]}))]).await;
        let models = list_models(
            ProviderId::Local,
            &client(),
            &server.endpoint,
            &ApiKey::local_anonymous(),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(models[0].id, "org/model:latest");
        assert_eq!(
            models[0]
                .default_pricing
                .as_ref()
                .unwrap()
                .input_usd_per_million,
            0.0
        );
        assert!(models[0].pricing_required);
        let requests = server.requests();
        assert_eq!(requests[0].method, "GET");
        assert_eq!(requests[0].path, "/v1/models");
        assert!(!requests[0].headers.to_ascii_lowercase().contains("authorization:"));
    }

    #[tokio::test]
    async fn discovery_rejects_bad_metadata_duplicates_errors_and_cancellation() {
        for body in [
            json!({"data":[{"id":"../response"}]}),
            json!({"data":[{"id":".."}]}),
            json!({"data":[{"id":"future","display_name":"control\ncharacter"}]}),
            json!({"data":[{"id":"future","display_name":key().expose()}]}),
            json!({"data":[{"id":"future","context_window":0}]}),
            json!({"data":[{"id":"future"},{"id":"future"}]}),
            json!({"data":[{"id":"future","supported_reasoning_levels":[{"effort":"low"},{"effort":"low"}]}]}),
            json!({"wrong":[]}),
        ] {
            let server = start_server(vec![(200, body)]).await;
            let error = list_models(
                ProviderId::Openai,
                &client(),
                &server.endpoint,
                &key(),
                &CancellationToken::new(),
            )
            .await
            .unwrap_err();
            assert_eq!(error.kind, ErrorKind::Malformed);
            assert_eq!(error.outcome, SubmissionOutcome::NotSubmitted);
            assert!(!error.to_string().contains(key().expose()));
            assert_eq!(server.requests().len(), 1);
        }
        let server = start_server(vec![(429, json!({"error":key().expose()})); 3]).await;
        assert_eq!(
            list_models(
                ProviderId::Openai,
                &client(),
                &server.endpoint,
                &key(),
                &CancellationToken::new()
            )
            .await
            .unwrap_err()
            .kind,
            ErrorKind::RateLimited
        );
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        assert_eq!(
            list_models(
                ProviderId::Openai,
                &client(),
                &server.endpoint,
                &key(),
                &cancellation
            )
            .await
            .unwrap_err()
            .kind,
            ErrorKind::Cancelled
        );
        let server = start_server(vec![(
            200,
            json!({"data":[],"padding":"x".repeat(1024*1024)}),
        )])
        .await;
        let error = list_models(
            ProviderId::Openai,
            &client(),
            &server.endpoint,
            &key(),
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind, ErrorKind::OutputLimit);
        assert_eq!(error.outcome, SubmissionOutcome::NotSubmitted);
        let pages = vec![
            (
                200,
                json!({"data":[{"id":"one"}],"has_more":true,"last_id":"cursor"}),
            ),
            (
                200,
                json!({"data":[{"id":"two"}],"has_more":true,"last_id":"cursor"}),
            ),
        ];
        let server = start_server(pages).await;
        assert_eq!(
            list_models(
                ProviderId::Anthropic,
                &client(),
                &server.endpoint,
                &key(),
                &CancellationToken::new()
            )
            .await
            .unwrap_err()
            .kind,
            ErrorKind::Malformed
        );
    }

    #[test]
    fn advertised_output_limits_climb_to_the_api_ceiling_and_stop_there() {
        fn entry(provider: ProviderId, limit: u64) -> Value {
            match provider {
                ProviderId::Google => json!({"name":"models/future","outputTokenLimit":limit}),
                ProviderId::Anthropic => json!({"id":"future","max_tokens":limit}),
                _ => json!({"id":"future","max_output_tokens":limit}),
            }
        }
        for provider in [
            ProviderId::Openai,
            ProviderId::Anthropic,
            ProviderId::Google,
            ProviderId::Openrouter,
        ] {
            let model = parse_model(provider, &entry(provider, 100_000)).unwrap();
            assert_eq!(model.max_output_tokens, 100_000, "{provider:?}");
            ProviderSettings {
                model: model.id.clone(),
                max_output_tokens: model.max_output_tokens,
                reasoning_effort: model.reasoning_efforts[0].clone(),
                spending_limit_usd: 10_000.0,
                ..ProviderSettings::default()
            }
            .validate()
            .unwrap();
            let model = parse_model(provider, &entry(provider, 200_000)).unwrap();
            assert_eq!(model.max_output_tokens, MAX_OUTPUT_TOKENS, "{provider:?}");
            ProviderSettings {
                model: model.id.clone(),
                max_output_tokens: model.max_output_tokens,
                reasoning_effort: model.reasoning_efforts[0].clone(),
                spending_limit_usd: 10_000.0,
                ..ProviderSettings::default()
            }
            .validate()
            .unwrap();
        }
    }

    #[test]
    fn new_api_models_use_explicit_prices_and_keep_budget_and_token_checks() {
        let snapshot = crate::tests::snapshot(GenerationMode::Element);
        let schema = desegnos_core::candidate_schema();
        for provider in [
            ProviderId::Openai,
            ProviderId::Anthropic,
            ProviderId::Google,
        ] {
            let entry = if provider == ProviderId::Google {
                json!({"name":"models/future","outputTokenLimit":4096})
            } else {
                json!({"id":"future"})
            };
            let model = parse_model(provider, &entry).unwrap();
            let mut settings = ProviderSettings {
                model: model.id.clone(),
                max_output_tokens: 4096,
                reasoning_effort: model.reasoning_efforts[0].clone(),
                spending_limit_usd: 10_000.0,
                ..provider.defaults()
            };
            assert_eq!(
                model.validate_api_settings(&settings).unwrap_err().kind,
                ErrorKind::InvalidSettings
            );
            settings.pricing = Some(ModelPricing {
                model: settings.model.clone(),
                input_usd_per_million: 20.0,
                output_usd_per_million: 80.0,
                ..Default::default()
            });
            let saved: ProviderSettings =
                serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
            model.validate_api_settings(&saved).unwrap();
            let client =
                crate::ProviderClient::new(provider, crate::OpenAiClient::new().unwrap()).unwrap();
            let estimate = client
                .estimate(
                    AuthenticationMethod::ApiKey,
                    &snapshot,
                    GenerationMode::Element,
                    &schema,
                    &saved,
                )
                .unwrap();
            assert!(
                estimate.estimate_usd >= f64::from(saved.max_output_tokens) * 80.0 / 1_000_000.0
            );
            assert_eq!(
                model
                    .validate_api_input(&saved, model.context_window_tokens)
                    .unwrap_err()
                    .kind,
                ErrorKind::ContextLimit
            );
            settings.spending_limit_usd = 0.01;
            assert_eq!(
                client
                    .estimate(
                        AuthenticationMethod::ApiKey,
                        &snapshot,
                        GenerationMode::Element,
                        &schema,
                        &settings
                    )
                    .unwrap_err()
                    .kind,
                ErrorKind::SpendingLimit
            );
            settings.pricing.as_mut().unwrap().model = "different-model".into();
            assert_eq!(
                settings
                    .validate_for_auth(AuthenticationMethod::ApiKey)
                    .unwrap_err()
                    .kind,
                ErrorKind::InvalidSettings
            );
        }
    }
    #[tokio::test]
    async fn model_listing_retries_transient_status_without_duplicating_models() {
        let server = start_server(vec![
            (500, json!({"code":"internal_error"})),
            (200, json!({"data":[{"id":crate::MODEL_ID}]})),
        ])
        .await;
        let models = list_models(
            ProviderId::Openai,
            &client(),
            &server.endpoint,
            &key(),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(models.len(), 1);
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0], requests[1]);
    }
}

impl crate::OpenAiClient {
    pub async fn list_chatgpt_models(
        &self,
        key: &ApiKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ChatgptModel>> {
        self.list_chatgpt_models_inner(key, cancellation)
            .await
            .map_err(|error| error.with_authentication(AuthenticationMethod::Chatgpt))
    }

    async fn list_chatgpt_models_inner(
        &self,
        key: &ApiKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<ChatgptModel>> {
        if cancellation.is_cancelled() {
            return Err(ProviderError::before(ErrorKind::Cancelled));
        }
        let deadline = Instant::now() + self.timeouts.deadline.min(crate::net::IDLE);
        let request = self
            .client
            .get(format!("{}/models", self.endpoint))
            .header(AUTHORIZATION, authorization(key)?)
            .header(ACCEPT, "application/json");
        let mut response = crate::retry::send(
            request,
            cancellation,
            crate::retry::RetryPolicy {
                backoff: self.timeouts.retry_backoff,
                ..crate::retry::RetryPolicy::new(
                    deadline,
                    crate::net::PROBE_IDLE,
                    MODELS_BODY_LIMIT,
                )
            },
            &|_| {},
        )
        .await?;
        check_status(
            &mut response,
            AuthenticationMethod::Chatgpt,
            key,
            cancellation,
            deadline,
        )
        .await?;
        let bytes = bounded_body(&mut response, MODELS_BODY_LIMIT, cancellation, deadline).await?;
        let catalogue: ChatgptCatalogue = serde_json::from_slice(&bytes)
            .map_err(|_| ProviderError::before(ErrorKind::Malformed))?;
        if catalogue.models.len() > MAX_CHATGPT_MODELS {
            return Err(ProviderError::before(ErrorKind::OutputLimit));
        }
        let mut models = Vec::new();
        let mut slugs = std::collections::HashSet::new();
        for model in catalogue.models {
            if !crate::settings::valid_model_id(&model.slug)
                || model.display_name.trim().is_empty()
                || model.display_name.len() > 256
                || model.display_name.chars().any(char::is_control)
                || model.visibility.is_empty()
                || model.visibility.len() > 32
                || !model
                    .visibility
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
                || key.appears_in(&model.slug)
                || key.appears_in(&model.display_name)
                || key.appears_in(&model.visibility)
                || model.context_window == Some(0)
                || model.max_output_tokens == Some(0)
                || !slugs.insert(model.slug.clone())
            {
                return Err(ProviderError::before(ErrorKind::Malformed));
            }
            let mut efforts = match model.supported_reasoning_levels {
                Some(levels) => levels
                    .into_iter()
                    .map(|level| level.effort)
                    .collect::<Vec<_>>(),
                None => crate::settings::default_reasoning_efforts(),
            };
            if efforts.len() > 32
                || efforts.iter().enumerate().any(|(index, effort)| {
                    key.appears_in(effort.as_str()) || efforts[..index].contains(effort)
                })
            {
                return Err(ProviderError::before(ErrorKind::Malformed));
            }
            if efforts.is_empty() {
                efforts.push(crate::ReasoningEffort::Other("none".into()));
            }
            if model.visibility == "list" {
                models.push(ChatgptModel {
                    id: model.slug,
                    name: model.display_name,
                    reasoning_efforts: efforts,
                    context_window_tokens: model.context_window,
                    max_output_tokens: model.max_output_tokens,
                });
            }
        }
        if cancellation.is_cancelled() {
            return Err(ProviderError::before(ErrorKind::Cancelled));
        }
        if Instant::now() >= deadline {
            return Err(ProviderError::before(ErrorKind::Deadline));
        }
        Ok(models)
    }
}

#[derive(Deserialize)]
struct ChatgptCatalogue {
    models: Vec<ChatgptCatalogueModel>,
}

#[derive(Deserialize)]
struct ChatgptCatalogueModel {
    slug: String,
    display_name: String,
    visibility: String,
    #[serde(default)]
    supported_reasoning_levels: Option<Vec<ChatgptReasoningLevel>>,
    #[serde(default)]
    context_window: Option<u64>,
    #[serde(default)]
    max_output_tokens: Option<u32>,
}

#[derive(Deserialize)]
struct ChatgptReasoningLevel {
    effort: crate::ReasoningEffort,
}
