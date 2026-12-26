use crate::net::{DEADLINE, ERROR_BODY_LIMIT, IDLE};
use crate::retry::RetryResponse as Response;
use crate::{
    ApiKey, AuthenticationMethod, ErrorKind, MAX_OUTPUT_TOKENS, ProviderError, ProviderId, ProviderSettings,
    ResponseBodyKind, Result, SubmissionOutcome, TokenUsage,
    identity::prepare_identity_body,
    request::prepare_body,
    sse::{
        MAX_EVENT_BYTES, MAX_STREAM_BYTES, ResponseStream, SseDecoder, error_code,
        event_stream_prefix,
    },
};
use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use tokio::{sync::watch, time::Instant};

pub(crate) fn route_suffix(base: &str, suffix: &str) -> String {
    if base.ends_with(suffix) { base.to_owned() } else { format!("{base}{suffix}") }
}

/// Shared HTTP transport. The wire adapters own request and event schemas, not
/// connection pools, provider authentication, retries or HTTP error handling.
pub(crate) struct LlmTransport;

impl LlmTransport {
    pub(crate) fn client(https_only: bool) -> Result<Client> {
        use std::sync::OnceLock;
        static HTTPS: OnceLock<Option<Client>> = OnceLock::new();
        static LOOPBACK: OnceLock<Option<Client>> = OnceLock::new();
        let pool = if https_only { &HTTPS } else { &LOOPBACK };
        pool.get_or_init(|| crate::net::hardened_client(https_only)
            .connect_timeout(crate::net::CONNECT_TIMEOUT)
            .build()
            .ok())
            .clone()
            .ok_or_else(|| ProviderError::before(ErrorKind::Transport))
    }

    pub(crate) fn post(
        client: &Client,
        url: &str,
        auth: crate::ProviderId,
        key: &ApiKey,
        session: Option<&str>,
        accept: &str,
        body: Vec<u8>,
    ) -> Result<reqwest::RequestBuilder> {
        if body.len() > crate::MAX_REQUEST_BYTES
            || key.appears_in(std::str::from_utf8(&body).map_err(|_| {
                ProviderError::before(ErrorKind::InvalidRequirements)
            })?)
        {
            return Err(ProviderError::before(ErrorKind::InputLimit));
        }
        let request = client.post(url)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, accept)
            .body(body);
        let request = match session {
            Some(session) => request.header("x-opencode-session", session),
            None => request,
        };
        crate::model_discovery::authorize(auth, request, key)
    }

    pub(crate) async fn send(
        request: reqwest::RequestBuilder,
        cancellation: &CancellationToken,
        policy: crate::retry::RetryPolicy,
        progress: &(dyn Fn(ProviderProgress) + Send + Sync),
    ) -> Result<Response> {
        crate::retry::send(request, cancellation, policy, progress).await
    }

    /// Older compatible providers reject the stream usage option. Retry only
    /// an explicit unsupported-field rejection, within the original deadline.
    pub(crate) async fn send_compatible(
        make_request: impl Fn(Vec<u8>) -> Result<reqwest::RequestBuilder>,
        mut body: Vec<u8>,
        key: &ApiKey,
        cancellation: &CancellationToken,
        policy: crate::retry::RetryPolicy,
        progress: &(dyn Fn(ProviderProgress) + Send + Sync),
    ) -> Result<Response> {
        let mut response = Self::send(make_request(body.clone())?, cancellation, policy, progress).await?;
        if matches!(response.status().as_u16(), 400 | 422)
            && let Ok(mut value) = serde_json::from_slice::<Value>(&body)
            && let Some(fields) = value.as_object_mut()
            && fields.remove("stream_options").is_some()
        {
            let head = crate::net::ErrorHead::of(&response);
            let detail = crate::net::bounded_body(
                &mut response, ERROR_BODY_LIMIT, cancellation, policy.deadline,
            ).await?;
            let lower = String::from_utf8_lossy(&detail).to_ascii_lowercase();
            if lower.contains("stream_options") || lower.contains("include_usage") {
                body = serde_json::to_vec(&value)
                    .map_err(|_| ProviderError::before(ErrorKind::InvalidRequirements))?;
                return Self::send(make_request(body)?, cancellation, policy, progress).await;
            }
            return Err(crate::providers::foreign_http_error(
                head.status, &detail, key, head.content_type.as_deref(), head.request_id.as_deref(),
            ));
        }
        Ok(response)
    }

    pub(crate) fn sse<'a>(
        response: &'a mut Response,
        cancellation: &'a CancellationToken,
        deadline: Instant,
        idle: Duration,
        limit: usize,
    ) -> Result<LlmEventStream<'a>> {
        if response.content_length().is_some_and(|bytes| bytes > limit as u64) {
            return Err(ProviderError::new(ErrorKind::OutputLimit, SubmissionOutcome::Unknown));
        }
        Ok(LlmEventStream {
            response, cancellation, deadline, idle, limit, bytes: 0,
            decoder: Some(SseDecoder::default()),
        })
    }

    pub(crate) fn is_event_stream(response: &Response) -> bool {
        response.headers().get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|media| media.trim().eq_ignore_ascii_case("text/event-stream"))
    }
}

pub(crate) struct LlmEventStream<'a> {
    response: &'a mut Response,
    cancellation: &'a CancellationToken,
    deadline: Instant,
    idle: Duration,
    limit: usize,
    pub(crate) bytes: usize,
    decoder: Option<SseDecoder>,
}
impl LlmEventStream<'_> {
    pub(crate) async fn next(&mut self) -> Result<Option<Vec<crate::sse::Frame>>> {
        let error = |kind| ProviderError::new(kind, SubmissionOutcome::Unknown);
        let Some(decoder) = self.decoder.as_mut() else { return Ok(None) };
        let Some(chunk) = crate::net::next_chunk(
            self.response, self.cancellation, self.deadline, self.idle,
        ).await.map_err(|failure| error(failure.kind()))? else {
            if let Some(decoder) = self.decoder.take() {
                decoder.finish()?;
            }
            return Ok(None);
        };
        self.bytes = self.bytes.checked_add(chunk.len()).ok_or_else(|| error(ErrorKind::OutputLimit))?;
        if self.bytes > self.limit {
            return Err(error(ErrorKind::OutputLimit));
        }
        decoder.push(&chunk).map(Some)
    }
}

fn model_leaf(model: &str) -> String {
    model
        .trim()
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_ascii_lowercase()
}

fn is_openai_reasoning_or_gpt5(model: &str) -> bool {
    let leaf = model_leaf(model);
    leaf.starts_with("o1")
        || leaf.starts_with("o3")
        || leaf.starts_with("o4")
        || leaf.starts_with("gpt-5")
}

pub(crate) fn uses_max_completion_tokens(provider: ProviderId, model: &str) -> bool {
    provider == ProviderId::Openai && is_openai_reasoning_or_gpt5(model)
}

pub(crate) fn reasoning_effort_for_turn<'a>(
    provider: ProviderId,
    settings: &'a ProviderSettings,
) -> Option<&'a str> {
    let effort = settings.reasoning_effort.as_str();
    if effort == "none" {
        return None;
    }
    let leaf = model_leaf(&settings.model);
    match provider {
        ProviderId::Openai => is_openai_reasoning_or_gpt5(&settings.model).then_some(effort),
        ProviderId::Google => {
            if leaf.starts_with("gemini-2.5") || leaf.starts_with("gemini-3") || leaf.contains("thinking") {
                Some(match effort {
                    "minimal" => "low",
                    "xhigh" => "high",
                    other => other,
                })
            } else {
                None
            }
        }
        ProviderId::Deepseek => (leaf.contains("reasoner") || leaf.contains("r1") || leaf.starts_with("deepseek-v4") || leaf == "deepseek-flash")
            .then(|| crate::providers::deepseek_reasoning_effort(&settings.reasoning_effort)),
        ProviderId::Openrouter => {
            if is_openai_reasoning_or_gpt5(&settings.model)
                || leaf.starts_with("gemini-2.5")
                || leaf.starts_with("gemini-3")
                || leaf.contains("deepseek-r1")
                || leaf.contains("reasoner")
                || leaf.contains("thinking")
            {
                Some(effort)
            } else {
                None
            }
        }
        ProviderId::OpencodeGo => Some(effort),
        ProviderId::Local | ProviderId::Custom | ProviderId::Anthropic => None,
    }
}

/// Normalize complete OpenAI-compatible counters. Explicit zero is usage;
/// absent usage is not, and failed parsing must not silently become free.
pub(crate) fn chat_usage(value: &Value) -> Result<Option<TokenUsage>> {
    let Some(usage) = value
        .get("usage")
        .filter(|usage| !usage.is_null() && !usage.as_object().is_some_and(|obj| obj.is_empty()))
    else {
        return Ok(None);
    };
    let error = || ProviderError::new(ErrorKind::Malformed, SubmissionOutcome::Unknown);
    let counter = |primary, alternate| {
        usage.get(primary).or_else(|| usage.get(alternate))
            .and_then(Value::as_u64).ok_or_else(error)
    };
    let input_tokens = counter("prompt_tokens", "input_tokens")?;
    let output_tokens = counter("completion_tokens", "output_tokens")?;
    let counted_tokens = input_tokens.checked_add(output_tokens).ok_or_else(error)?;
    let total_tokens = match usage.get("total_tokens") {
        Some(reported) => reported
            .as_u64()
            .filter(|total| *total >= counted_tokens)
            .ok_or_else(error)?,
        None => counted_tokens,
    };
    // Some reasoning providers include thinking tokens only in the total.
    let output_tokens = total_tokens - input_tokens;
    Ok(Some(TokenUsage { input_tokens, output_tokens, total_tokens }))
}

/// Anthropic reports input/cached input at message start and cumulative
/// output at message delta. Keep the fields independently across events.
#[derive(Default)]
pub(crate) struct AnthropicUsage {
    counts: [Option<u64>; 4],
}
impl AnthropicUsage {
    pub(crate) fn absorb(&mut self, value: &Value) -> Result<Option<TokenUsage>> {
        let error = || ProviderError::new(ErrorKind::Malformed, SubmissionOutcome::Unknown);
        for (index, name) in ["input_tokens", "cache_creation_input_tokens",
            "cache_read_input_tokens", "output_tokens"].into_iter().enumerate() {
            if let Some(value) = value.get(name) {
                self.counts[index] = Some(value.as_u64().ok_or_else(error)?);
            }
        }
        let [input, creation, read, output] = self.counts;
        let (Some(input), Some(output_tokens)) = (input, output) else {
            return Ok(None);
        };
        let input_tokens = input.checked_add(creation.unwrap_or(0))
            .and_then(|count| count.checked_add(read.unwrap_or(0))).ok_or_else(error)?;
        let total_tokens = input_tokens.checked_add(output_tokens).ok_or_else(error)?;
        Ok(Some(TokenUsage { input_tokens, output_tokens, total_tokens }))
    }
}

pub fn format_usd(amount: f64) -> String {
    if !amount.is_finite() || amount <= 0.0 {
        "$0.00".into()
    } else if amount >= 0.01 {
        format!("${amount:.2}")
    } else if amount >= 0.0001 {
        format!("${amount:.4}")
    } else {
        format!("${amount:.6}")
    }
}

/// Per-request spending ledger for multi-turn tools, including verification.
/// Retry admission for separately estimated generation calls uses the same cost
/// function but reserves that new call's estimate before it is dispatched.
pub struct LlmSpend<'a> {
    settings: std::borrow::Cow<'a, ProviderSettings>,
    usage: TokenUsage,
    actual_usd: f64,
    token_priced: bool,
    missing_usage: bool,
}
impl<'a> LlmSpend<'a> {
    pub fn new(settings: &'a ProviderSettings) -> Self {
        Self::for_model(settings, None)
    }

    pub fn for_model(settings: &'a ProviderSettings, model: Option<&crate::ModelInfo>) -> Self {
        use std::borrow::Cow;
        let mut settings = Cow::Borrowed(settings);
        if settings.pricing.is_none()
            && let Some(info) = model.filter(|info| info.id == settings.model)
        {
            settings.to_mut().pricing = Some(info.default_pricing.clone().unwrap_or_else(|| {
                crate::ModelPricing {
                    model: info.id.clone(),
                    input_usd_per_million: info.long_context_input_usd_per_million.max(info.input_usd_per_million),
                    output_usd_per_million: info.long_context_output_usd_per_million.max(info.output_usd_per_million),
                    ..Default::default()
                }
            }));
        }
        let token_priced = settings.pricing.as_ref().is_some_and(|pricing|
            pricing.model == settings.model
                && (pricing.input_usd_per_million > 0.0 || pricing.output_usd_per_million > 0.0));
        Self {
            settings,
            usage: TokenUsage { input_tokens: 0, output_tokens: 0, total_tokens: 0 },
            actual_usd: 0.0,
            token_priced,
            missing_usage: false,
        }
    }
    pub fn record(&mut self, usage: Option<TokenUsage>) {
        self.record_accounted(usage, usage.is_some());
    }
    pub fn record_accounted(&mut self, usage: Option<TokenUsage>, complete: bool) {
        if let Some(usage) = usage {
            self.usage.input_tokens = self.usage.input_tokens.saturating_add(usage.input_tokens);
            self.usage.output_tokens = self.usage.output_tokens.saturating_add(usage.output_tokens);
            self.usage.total_tokens = self.usage.total_tokens.saturating_add(usage.total_tokens);
        }
        if self.token_priced && (usage.is_none() || !complete) {
            self.missing_usage = true;
        }
        let zero = TokenUsage { input_tokens: 0, output_tokens: 0, total_tokens: 0 };
        self.actual_usd += self.settings.usage_cost_usd(usage.unwrap_or(zero)).unwrap_or(0.0);
    }
    pub fn usage(&self) -> TokenUsage {
        self.usage
    }
    pub fn stop_before(&self, next: &str) -> Option<String> {
        let limit = self.settings.spending_limit_usd;
        if limit <= 0.0 {
            return None;
        }
        let limit_label = format_usd(limit);
        // Arithmetic on decimal rates can round an exact limit a few ulps below
        // its configured value. A relative tolerance doesn't charge a free turn.
        if self.actual_usd >= limit || limit - self.actual_usd <= limit * 8.0 * f64::EPSILON {
            return Some(format!(
                "Stopped before {next} because estimated spend (${:.4}) reached the {limit_label} spending limit.",
                self.actual_usd,
            ));
        }
        if self.missing_usage {
            return Some(format!(
                "Stopped before {next} because the provider did not report token usage to enforce your {limit_label} spending limit."
            ));
        }
        None
    }
}

struct ResponseSubmission<'a> {
    authentication: AuthenticationMethod,
    job_id: uuid::Uuid,
    requirements_sha256: &'a str,
    settings: &'a ProviderSettings,
    key: &'a ApiKey,
    cancellation: &'a CancellationToken,
    body: Vec<u8>,
}


#[derive(Clone)]
pub struct CancellationToken(watch::Sender<bool>);

impl Default for CancellationToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancellationToken {
    pub fn new() -> Self {
        Self(watch::channel(false).0)
    }
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }
    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }
    pub async fn run_until_cancelled<T>(
        &self,
        future: impl std::future::Future<Output = T>,
    ) -> Option<T> {
        tokio::select! {
            biased;
            _ = self.cancelled() => None,
            value = future => Some(value),
        }
    }

    pub(crate) async fn cancelled(&self) {
        let mut receiver = self.0.subscribe();
        loop {
            if *receiver.borrow_and_update() {
                return;
            }
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderProgress {
    pub retry: Option<ProviderRetry>,
    pub received_bytes: usize,
    pub response_id: Option<String>,
    pub web_search_calls: usize,
    pub citations: usize,
    #[serde(skip)]
    pub text_delta: String,
}
impl ProviderProgress {
    pub(crate) fn new(received_bytes: usize) -> Self {
        Self {
            retry: None,
            received_bytes,
            response_id: None,
            web_search_calls: 0,
            citations: 0,
            text_delta: String::new(),
        }
    }
    pub(crate) fn stream(
        received_bytes: usize,
        response_id: Option<String>,
        web_search_calls: usize,
        citations: usize,
        text_delta: String,
    ) -> Self {
        Self {
            response_id,
            web_search_calls,
            citations,
            text_delta,
            ..Self::new(received_bytes)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderRetry {
    pub attempt: u8,
    pub kind: ErrorKind,
}
impl ProviderRetry {
    pub fn message(&self, provider: crate::ProviderId) -> String {
        let name = crate::provider_catalogue()
            .into_iter()
            .find(|item| item.id == provider)
            .map_or("The AI provider", |item| item.name);
        let reason = match self.kind {
            ErrorKind::Server => "had a server problem",
            ErrorKind::RateLimited => "is rate-limiting requests",
            _ => "lost the connection before replying",
        };
        format!("{name} {reason} — retrying ({} of 3)…", self.attempt)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ProviderResponse {
    pub text: String,
    pub response_id: String,
    pub usage: Option<TokenUsage>,
}

impl std::fmt::Debug for ProviderResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderResponse")
            .field("text_bytes", &self.text.len())
            .field("response_id", &self.response_id)
            .field("usage", &self.usage)
            .finish()
    }
}

#[derive(Clone)]
pub struct OpenAiClient {
    pub(crate) client: Client,
    pub(crate) endpoint: String,
    pub(crate) timeouts: Timeouts,
}

#[derive(Clone)]
pub(crate) struct Timeouts {
    pub deadline: Duration,
    pub idle: Duration,
    pub retry_backoff: [Duration; 2],
}

impl OpenAiClient {
    pub async fn list_api_models(
        &self,
        key: &ApiKey,
        cancellation: &CancellationToken,
    ) -> Result<Vec<crate::ModelInfo>> {
        crate::model_discovery::list_models(
            crate::ProviderId::Openai,
            &self.client,
            &self.endpoint,
            key,
            cancellation,
        )
        .await
    }
    pub fn new() -> Result<Self> {
        Self::build(
            crate::ProviderId::Openai.spec().endpoint.into(),
            true,
            DEADLINE,
        )
    }

    fn build(endpoint: String, https_only: bool, deadline: Duration) -> Result<Self> {
        let client = LlmTransport::client(https_only)?;
        Ok(Self {
            client,
            endpoint,
            timeouts: Timeouts {
                deadline,
                idle: IDLE,
                retry_backoff: crate::retry::DEFAULT_BACKOFF,
            },
        })
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_loopback(endpoint: &str) -> Result<Self> {
        let url = reqwest::Url::parse(endpoint)
            .map_err(|_| ProviderError::before(ErrorKind::InvalidSettings))?;
        if url.scheme() != "http"
            || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
            || url.port().is_none()
            || url.path().trim_end_matches('/') != "/v1"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(ProviderError::before(ErrorKind::InvalidSettings));
        }
        let mut client = Self::build(endpoint.trim_end_matches('/').into(), false, DEADLINE)?;
        client.timeouts.retry_backoff = [Duration::from_millis(20), Duration::from_millis(80)];
        Ok(client)
    }

    #[cfg(test)]
    pub(crate) fn with_test_deadline(mut self, deadline: Duration) -> Self {
        self.timeouts.deadline = deadline;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_test_idle(mut self, idle: Duration) -> Self {
        self.timeouts.idle = idle;
        self
    }

    pub(crate) fn image_api_request(
        &self,
        path: &str,
        key: &ApiKey,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<reqwest::RequestBuilder> {
        Ok(self
            .client
            .post(format!("{}/{path}", self.endpoint))
            .header(AUTHORIZATION, authorization(key)?)
            .header(CONTENT_TYPE, content_type)
            .header(ACCEPT, "application/json")
            .body(body))
    }

    pub(crate) fn responses_request(
        &self,
        key: &ApiKey,
        body: Vec<u8>,
    ) -> Result<reqwest::RequestBuilder> {
        LlmTransport::post(&self.client, &format!("{}/responses", self.endpoint),
            crate::ProviderId::Openai, key, None, "text/event-stream", body)
    }

    pub async fn generate(
        &self,
        request: crate::GenerationRequest<'_>,
        progress: impl Fn(ProviderProgress) + Send + Sync,
    ) -> Result<ProviderResponse> {
        let crate::GenerationRequest {
            authentication,
            snapshot,
            mode,
            schema,
            settings,
            key,
            cancellation,
        } = request;
        async {
            let body = prepare_body(authentication, snapshot, mode, schema, settings)?;
            self.submit_body(
                ResponseSubmission {
                    authentication,
                    job_id: snapshot.job_id,
                    requirements_sha256: &snapshot.sha256,
                    settings,
                    key,
                    cancellation,
                    body,
                },
                progress,
            )
            .await
        }
        .await
        .map_err(|error| error.with_authentication(authentication))
    }

    pub async fn analyze_identity(
        &self,
        request: crate::IdentityRequest<'_>,
        progress: impl Fn(ProviderProgress) + Send + Sync,
    ) -> Result<ProviderResponse> {
        let crate::IdentityRequest {
            authentication,
            snapshot,
            schema,
            settings,
            key,
            cancellation,
            images,
        } = request;
        let result = async {
            let body = prepare_identity_body(authentication, snapshot, schema, settings, images)?;
            self.submit_body(
                ResponseSubmission {
                    authentication,
                    job_id: snapshot.job_id,
                    requirements_sha256: &snapshot.sha256,
                    settings,
                    key,
                    cancellation,
                    body,
                },
                progress,
            )
            .await
        }
        .await;
        result.map_err(|error| error.with_authentication(authentication))
    }

    async fn submit_body(
        &self,
        submission: ResponseSubmission<'_>,
        progress: impl Fn(ProviderProgress) + Send + Sync,
    ) -> Result<ProviderResponse> {
        let ResponseSubmission {
            authentication,
            job_id,
            requirements_sha256,
            settings,
            key,
            cancellation,
            body,
        } = submission;
        if cancellation.is_cancelled() {
            return Err(ProviderError::before(ErrorKind::Cancelled));
        }
        let deadline = Instant::now() + self.timeouts.deadline;
        let request = if authentication == AuthenticationMethod::ApiKey
            && let Some(endpoint) = settings.endpoint.as_deref()
        {
            let endpoint = crate::providers::validated_endpoint(endpoint)?;
            let client = LlmTransport::client(endpoint.starts_with("https:"))?;
            LlmTransport::post(&client, &route_suffix(&endpoint, "/responses"),
                ProviderId::Openai, key, None, "text/event-stream", body)?
        } else {
            self.responses_request(key, body)?
        };
        progress(ProviderProgress::new(0));
        if cancellation.is_cancelled() {
            return Err(ProviderError::before(ErrorKind::Cancelled));
        }
        let mut response = LlmTransport::send(
            request,
            cancellation,
            crate::retry::RetryPolicy {
                backoff: self.timeouts.retry_backoff,
                ..crate::retry::RetryPolicy::new(deadline, self.timeouts.idle, MAX_STREAM_BYTES)
            },
            &progress,
        )
        .await?;
        check_status(&mut response, authentication, key, cancellation, deadline).await?;
        let declared_stream = LlmTransport::is_event_stream(&response);
        let mut decoder = SseDecoder::default();
        let mut stream = ResponseStream::new(
            authentication,
            key,
            job_id.to_string(),
            requirements_sha256,
            match authentication {
                AuthenticationMethod::ApiKey => settings.max_output_tokens,
                AuthenticationMethod::Chatgpt => MAX_OUTPUT_TOKENS,
            },
            crate::net::request_id(response.headers()),
            response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok()),
        );
        if declared_stream {
            stream.body_kind = ResponseBodyKind::EventStream;
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_STREAM_BYTES as u64)
        {
            return Err(stream.byte_limit_error(MAX_STREAM_BYTES, SubmissionOutcome::Unknown));
        }
        let mut streaming = declared_stream;
        let mut prefix = vec![];
        let mut received = 0_usize;
        loop {
            let bytes =
                crate::net::next_chunk(&mut response, cancellation, deadline, self.timeouts.idle)
                    .await
                    .map_err(|failure| stream.error(failure.kind(), SubmissionOutcome::Unknown))?;
            let Some(bytes) = bytes else {
                if !streaming {
                    break;
                }
                return Err(stream.error(ErrorKind::Truncated, SubmissionOutcome::Unknown));
            };
            received = received.checked_add(bytes.len()).ok_or_else(|| {
                stream.byte_limit_error(MAX_STREAM_BYTES, SubmissionOutcome::Unknown)
            })?;
            stream.received_bytes = received;
            if received > MAX_STREAM_BYTES {
                return Err(stream.byte_limit_error(MAX_STREAM_BYTES, SubmissionOutcome::Unknown));
            }
            let bytes = if streaming {
                bytes.as_ref()
            } else {
                prefix.extend_from_slice(&bytes);
                match event_stream_prefix(&prefix) {
                    Some(true) => {
                        streaming = true;
                        stream.body_kind = ResponseBodyKind::EventStream;
                    }
                    Some(false) => break,
                    None => {
                        progress(ProviderProgress::new(received));
                        continue;
                    }
                }
                prefix.as_slice()
            };
            let frames = decoder.push(bytes).map_err(|error| {
                if error.kind == ErrorKind::OutputLimit {
                    stream.byte_limit_error(MAX_EVENT_BYTES, error.outcome)
                } else {
                    stream.error(error.kind, error.outcome)
                }
            })?;
            prefix.clear();
            for frame in frames {
                if let Some(complete) = stream.accept(frame)? {
                    if cancellation.is_cancelled() {
                        return Err(stream.error(ErrorKind::Cancelled, SubmissionOutcome::Received));
                    }
                    if Instant::now() >= deadline {
                        return Err(stream.error(ErrorKind::Deadline, SubmissionOutcome::Received));
                    }
                    progress(ProviderProgress::stream(
                        received,
                        stream.response_id.clone(),
                        stream.web_search_calls(),
                        stream.citations(),
                        stream.take_text_delta(),
                    ));
                    return Ok(complete);
                }
            }
            progress(ProviderProgress::stream(
                received,
                stream.response_id.clone(),
                stream.web_search_calls(),
                stream.citations(),
                stream.take_text_delta(),
            ));
        }
        Err(non_stream_error(
            &mut response,
            authentication,
            key,
            cancellation,
            deadline,
            prefix,
            &progress,
        )
        .await)
    }

    pub async fn test_model_access(
        &self,
        settings: &ProviderSettings,
        key: &ApiKey,
        cancellation: &CancellationToken,
    ) -> Result<()> {
        settings.validate()?;
        crate::model_discovery::probe_model(
            crate::ProviderId::Openai,
            &self.client,
            &self.endpoint,
            &settings.model,
            key,
            cancellation,
            crate::retry::RetryPolicy {
                backoff: self.timeouts.retry_backoff,
                ..crate::retry::RetryPolicy::new(
                    Instant::now() + crate::net::IDLE,
                    crate::net::PROBE_IDLE,
                    ERROR_BODY_LIMIT,
                )
            },
        )
        .await
    }
}

pub(crate) fn authorization(key: &ApiKey) -> Result<HeaderValue> {
    if key.is_anonymous() {
        return Err(ProviderError::before(ErrorKind::InvalidCredential));
    }
    let text = zeroize::Zeroizing::new(format!("Bearer {}", key.expose()));
    let mut value = HeaderValue::from_str(&text)
        .map_err(|_| ProviderError::before(ErrorKind::InvalidCredential))?;
    value.set_sensitive(true);
    Ok(value)
}

async fn non_stream_error(
    response: &mut Response,
    authentication: AuthenticationMethod,
    key: &ApiKey,
    cancellation: &CancellationToken,
    deadline: Instant,
    mut body: Vec<u8>,
    progress: &(impl Fn(ProviderProgress) + Send + Sync),
) -> ProviderError {
    let status = response.status().as_u16();
    let request_id = crate::net::request_id(response.headers()).map(str::to_owned);
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let mut received = body.len();
    let mut truncated = body.len() > ERROR_BODY_LIMIT;
    body.truncate(ERROR_BODY_LIMIT);
    progress(ProviderProgress::new(received));
    while !truncated {
        let chunk = tokio::select! {
            biased;
            _ = cancellation.cancelled() => Err(ProviderError::new(ErrorKind::Cancelled, SubmissionOutcome::Unknown)),
            _ = tokio::time::sleep_until(deadline) => Err(ProviderError::new(ErrorKind::Deadline, SubmissionOutcome::Unknown)),
            result = response.chunk() => result.map_err(|error| ProviderError::new(
                if error.is_timeout() { ErrorKind::Deadline } else { ErrorKind::Transport }, SubmissionOutcome::Unknown)),
        };
        let chunk = match chunk {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(error) => {
                let mut error = error
                    .with_authentication(authentication)
                    .with_provider_metadata(key, Some(status), None, None, request_id.as_deref())
                    .with_response_format(
                        key,
                        content_type.as_deref(),
                        ResponseBodyKind::Unavailable,
                        received,
                        None,
                    );
                error
                    .response_format
                    .as_mut()
                    .expect("response format added")
                    .body_truncated = true;
                return error;
            }
        };
        received = received.saturating_add(chunk.len());
        progress(ProviderProgress::new(received));
        let retained = chunk.len().min(ERROR_BODY_LIMIT - body.len());
        body.extend_from_slice(&chunk[..retained]);
        truncated = retained < chunk.len();
    }
    let json: Option<Value> = if truncated {
        None
    } else {
        serde_json::from_slice(&body).ok()
    };
    let body_kind = response_body_kind(&body, json.as_ref());
    let code = json
        .as_ref()
        .and_then(|value| value.pointer("/error/code").or_else(|| value.get("code")))
        .and_then(Value::as_str);
    let param = json
        .as_ref()
        .and_then(|value| value.pointer("/error/param"))
        .and_then(Value::as_str);
    let message = json.as_ref().and_then(provider_message);
    let (kind, outcome) = match body_kind {
        ResponseBodyKind::JsonError => (
            error_code(authentication, code),
            SubmissionOutcome::Received,
        ),
        ResponseBodyKind::JsonDetail => (ErrorKind::RequestRejected, SubmissionOutcome::Received),
        _ => (
            ErrorKind::UnexpectedResponseFormat,
            SubmissionOutcome::Unknown,
        ),
    };
    let mut error = ProviderError::new(kind, outcome)
        .with_authentication(authentication)
        .with_provider_metadata(key, Some(status), code, param, request_id.as_deref())
        .with_response_format(key, content_type.as_deref(), body_kind, received, message)
        .with_diagnostic_reply(&String::from_utf8_lossy(&body), key);
    if truncated {
        error = error.mark_truncated(ERROR_BODY_LIMIT);
    }
    error
}

pub(crate) fn provider_message(value: &Value) -> Option<&str> {
    value
        .pointer("/error/message")
        .or_else(|| value.get("providerMessage"))
        .or_else(|| value.get("detail"))
        .and_then(Value::as_str)
}

pub(crate) fn response_body_kind(body: &[u8], json: Option<&Value>) -> ResponseBodyKind {
    if body.is_empty() {
        ResponseBodyKind::Empty
    } else if let Some(value) = json {
        if value.get("error").is_some_and(Value::is_object) {
            ResponseBodyKind::JsonError
        } else if value.get("detail").is_some_and(Value::is_string) {
            ResponseBodyKind::JsonDetail
        } else if value.get("object").and_then(Value::as_str) == Some("response") {
            ResponseBodyKind::JsonResponse
        } else {
            ResponseBodyKind::JsonOther
        }
    } else if let Ok(text) = std::str::from_utf8(body) {
        let start = text.trim_start().to_ascii_lowercase();
        if start.starts_with("<!doctype html") || start.starts_with("<html") {
            ResponseBodyKind::Html
        } else {
            ResponseBodyKind::Text
        }
    } else {
        ResponseBodyKind::Binary
    }
}

pub(crate) async fn check_status(
    response: &mut Response,
    authentication: AuthenticationMethod,
    key: &ApiKey,
    cancellation: &CancellationToken,
    deadline: Instant,
) -> Result<()> {
    let status = response.status();
    if status.is_redirection() {
        return Err(
            ProviderError::new(ErrorKind::Redirect, SubmissionOutcome::Rejected)
                .with_provider_metadata(
                    key,
                    Some(status.as_u16()),
                    None,
                    None,
                    crate::net::request_id(response.headers()),
                ),
        );
    }
    if status == StatusCode::OK {
        return Ok(());
    }
    let outcome = SubmissionOutcome::Rejected;
    let crate::net::ErrorHead {
        request_id,
        content_type,
        ..
    } = crate::net::ErrorHead::of(response);
    let body = bounded_body(response, ERROR_BODY_LIMIT, cancellation, deadline)
        .await
        .map_err(|mut error| {
            error.outcome = SubmissionOutcome::Rejected;
            if status.is_server_error() {
                error.kind = ErrorKind::Server;
            }
            error.with_provider_metadata(
                key,
                Some(status.as_u16()),
                None,
                None,
                request_id.as_deref(),
            )
        })?;
    let error: Option<Value> = serde_json::from_slice(&body).ok();
    let code = error
        .as_ref()
        .and_then(|value| value.pointer("/error/code").or_else(|| value.get("code")))
        .and_then(Value::as_str);
    let classified = error_code(authentication, code);
    let kind = if authentication == AuthenticationMethod::Chatgpt
        && classified != ErrorKind::RequestRejected
    {
        classified
    } else {
        match (crate::net::status_kind(status.as_u16()), classified) {
            (ErrorKind::RateLimited, ErrorKind::Quota) => ErrorKind::Quota,
            (ErrorKind::RequestRejected, classified) => classified,
            (kind, _) => kind,
        }
    };
    let param = error
        .as_ref()
        .and_then(|value| value.pointer("/error/param"))
        .and_then(Value::as_str);
    Err(ProviderError::new(kind, outcome)
        .with_authentication(authentication)
        .with_provider_metadata(
            key,
            Some(status.as_u16()),
            code,
            param,
            request_id.as_deref(),
        )
        .with_response_format(
            key,
            content_type.as_deref(),
            response_body_kind(&body, error.as_ref()),
            body.len(),
            error.as_ref().and_then(provider_message),
        )
        .with_diagnostic_reply(&String::from_utf8_lossy(&body), key))
}

use crate::net::bounded_body;

#[cfg(test)]
#[path = "transport_checks.rs"]
mod transport_checks;
