pub mod chatgpt;
mod credentials;
mod error;
mod estimate;
mod identity;
mod image_access;
mod image_generation;
pub mod inline_agent;
pub mod licensed_images;
mod model_discovery;
mod net;
mod providers;
mod public_fetch;
pub mod redact;
mod request;
mod retry;
mod schema_wire;
mod settings;
mod sse;
mod transport;
mod website;
pub mod web_reference;

#[cfg(any(test, feature = "test-support"))]
pub use chatgpt::ChatgptTestVault;
pub use chatgpt::{
    ChatgptAccount, ChatgptAuthorization, ChatgptError, ChatgptErrorKind, ChatgptManager,
    ChatgptResult, ChatgptSignIn, ChatgptSignInStatus, ChatgptView,
};
pub use credentials::{
    ApiKey, CredentialInfo, CredentialLocation, CredentialManager, CredentialStorage,
};
pub use error::{
    ErrorKind, ProviderError, ResponseRejection, SubmissionOutcome, scrub_diagnostic_reply,
};

pub use identity::{
    IdentityImage, MAX_IDENTITY_IMAGE_URI_BYTES, MAX_IDENTITY_IMAGE_URI_TOTAL_BYTES,
    MAX_IDENTITY_IMAGES,
};

pub use image_access::{ImageAccess, ImageAvailability, image_access_now, use_image_key};
pub use providers::{
    DEFAULT_LOCAL_ENDPOINT, GenerationPlan, GenerationQuestion, GenerationRequest,
    IdentityRequest, ProviderClient, ProviderDescriptor, ProviderId, SearchPlanRequest,
    custom_endpoint, estimate_identity_for_provider, local_endpoint,
    models_error, models_need_key, provider_catalogue,
};

pub use settings::{
    AuthenticationMethod, ChatgptModel, CostEstimate, MAX_OUTPUT_BYTES, MAX_REQUIREMENTS_BYTES,
    MODEL_ID, ModelInfo, ModelPricing, ProviderSettings, ReasoningEffort, TokenUsage,
    chatgpt_model_catalogue,
};

pub use transport::{
    CancellationToken, LlmSpend, OpenAiClient, ProviderProgress, ProviderResponse, ProviderRetry,
    format_usd,
};
pub use website::{WebUrl, WebsiteFetcher, website_address};

pub type Result<T> = std::result::Result<T, ProviderError>;

pub(crate) use error::{
    CorrelationCause, ResponseBodyKind, ResponseCorrelation, ResponseFormat, TerminalOutput,
};
pub(crate) use identity::estimate_identity_for_auth;
pub(crate) use request::estimate_for_auth;
pub(crate) use settings::{
    CHATGPT_MAX_OUTPUT_TOKENS, CONTEXT_WINDOW_TOKENS, DEFAULT_MAX_OUTPUT_TOKENS, MAX_OUTPUT_TOKENS,
    MAX_REQUEST_BYTES, MAX_SCHEMA_BYTES, WINDOW_BYTES_PER_TOKEN, model_catalogue,
};

#[cfg(test)]
use identity::{IDENTITY_IMAGE_TOKEN_RESERVE, IDENTITY_PHOTO_TOKEN_RESERVE};
#[cfg(test)]
use providers::deepseek_reasoning_effort;
#[cfg(test)]
mod tests;
