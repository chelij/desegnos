use crate::{
    native_error::{NativeErrorKind, NativeFailure},
    native_files::LockExt,
    project_location,
    workspace::Workspace,
};
use desegnos_ai::{
    ApiKey, CancellationToken, CredentialManager, CredentialStorage,
    web_reference::{self, WebSearchResult, WebsiteDesignReference},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
};
use crate::host::State;
use uuid::Uuid;

pub struct WebSearchState {
    searches: Mutex<BTreeMap<Uuid, CancellationToken>>,
    setup_cancel: Mutex<Option<CancellationToken>>,
    credentials: Arc<CredentialManager>,
}
impl Default for WebSearchState {
    fn default() -> Self {
        Self {
            searches: Mutex::default(),
            setup_cancel: Mutex::default(),
            credentials: Arc::new(CredentialManager::for_web_search()),
        }
    }
}
impl Drop for WebSearchState {
    fn drop(&mut self) {
        if let Ok(slot) = self.setup_cancel.lock()
            && let Some(cancel) = slot.as_ref()
        {
            cancel.cancel();
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum SearchProvider {
    #[default]
    Automatic,
    Temporary,
    Searxng,
    Firecrawl,
}

#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SearchPreferences {
    provider: SearchProvider,
    searxng_url: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemporarySetupOutcome {
    kind: crate::temporary_searxng::TemporarySetupOutcomeKind,
    message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSettingsView {
    preferences: SearchPreferences,
    key_saved: bool,
    vault_error: Option<String>,
    automatic_provider: Option<SearchProvider>,
    #[serde(skip_serializing_if = "Option::is_none")]
    automatic_error: Option<String>,
    environment_firecrawl_key: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    temporary_status: Option<crate::temporary_searxng::TemporarySearchStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temporary_setup_outcome: Option<TemporarySetupOutcome>,
}

fn settings_view(
    preferences: SearchPreferences,
    credentials: &CredentialManager,
    probe_temporary: bool,
) -> SearchSettingsView {
    let status = credentials.status();
    let url = std::env::var("DESEGNOS_SEARXNG_URL").unwrap_or_default();
    let key = std::env::var("FIRECRAWL_API_KEY").unwrap_or_default();
    let (automatic_provider, automatic_error) = match resolve_automatic_env(&url, &key) {
        AutomaticResolution::Searxng(_) => (Some(SearchProvider::Searxng), None),
        AutomaticResolution::Firecrawl(_) => (Some(SearchProvider::Firecrawl), None),
        AutomaticResolution::InvalidSearxng(err) | AutomaticResolution::InvalidFirecrawl(err) => {
            (None, Some(err))
        }
        AutomaticResolution::Unconfigured => (None, None),
    };
    let temporary_status = if probe_temporary || preferences.provider == SearchProvider::Temporary {
        Some(crate::temporary_searxng::probe_status(None))
    } else {
        None
    };
    SearchSettingsView {
        preferences,
        key_saved: status.configured,
        vault_error: status.vault_error,
        automatic_provider,
        automatic_error,
        environment_firecrawl_key: !key.trim().is_empty(),
        temporary_status,
        temporary_setup_outcome: None,
    }
}

pub async fn get_web_search_settings(
    state: State<'_, WebSearchState>,
    workspace: State<'_, Mutex<Workspace>>,
) -> Result<SearchSettingsView, NativeFailure> {
    let directory = workspace.locked().directory().to_owned();
    let credentials = state.credentials.clone();
    NativeErrorKind::Command
        .run_async(async move {
            crate::host::async_runtime::spawn_blocking(move || {
                let preferences = project_location::read_web_search(&directory)?;
                Ok(settings_view(preferences, &credentials, false))
            })
            .await
            .map_err(|_| "Could not read Web Search preferences.")?
        })
        .await
}

pub(crate) async fn set_web_search_settings(
    state: State<'_, WebSearchState>,
    workspace: State<'_, Mutex<Workspace>>,
    preferences: SearchPreferences,
    key: Option<String>,
) -> Result<SearchSettingsView, NativeFailure> {
    let directory = workspace.locked().directory().to_owned();
    let credentials = state.credentials.clone();
    NativeErrorKind::Command
        .run_async(async move {
            crate::host::async_runtime::spawn_blocking(move || {
                let mut preferences = preferences;
                preferences.searxng_url =
                    validate_saved_endpoint(preferences.searxng_url.as_deref())?;
                if preferences.provider == SearchProvider::Searxng
                    && preferences.searxng_url.is_none()
                {
                    return Err("Enter your SearXNG URL.".into());
                }
                if preferences.provider == SearchProvider::Firecrawl {
                    if let Some(key) = key {
                        credentials
                            .set_key(key, CredentialStorage::System)
                            .map_err(|error| error.message().to_owned())?;
                    } else {
                        firecrawl_key(&credentials)?;
                    }
                } else if key.is_some() {
                    return Err("Choose Firecrawl before saving a Firecrawl API key.".into());
                }
                project_location::write_web_search(&directory, preferences.clone())?;
                Ok(settings_view(preferences, &credentials, false))
            })
            .await
            .map_err(|_| "Could not save Web Search preferences.")?
        })
        .await
}

fn validate_saved_endpoint(address: Option<&str>) -> Result<Option<String>, String> {
    let Some(address) = address.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if address.len() > 2048 || address.chars().any(char::is_control) {
        return Err("Enter a valid SearXNG address.".into());
    }
    web_reference::searxng_search_endpoint(address)?;
    Ok(Some(address.to_owned()))
}

fn firecrawl_key(credentials: &CredentialManager) -> Result<ApiKey, String> {
    credentials
        .key()
        .or_else(|error| {
            let env = std::env::var("FIRECRAWL_API_KEY").unwrap_or_default();
            if env.trim().is_empty() {
                Err(error)
            } else {
                ApiKey::new(env.trim().to_owned())
            }
        })
        .map_err(|error| {
            format!(
                "Firecrawl: {} Check Settings → Web Search.",
                error.message()
            )
        })
}

pub async fn remove_web_search_key(
    state: State<'_, WebSearchState>,
    workspace: State<'_, Mutex<Workspace>>,
) -> Result<SearchSettingsView, NativeFailure> {
    let directory = workspace.locked().directory().to_owned();
    let credentials = state.credentials.clone();
    NativeErrorKind::Command
        .run_async(async move {
            crate::host::async_runtime::spawn_blocking(move || {
                let preferences = project_location::read_web_search(&directory)?;
                credentials
                    .remove_key()
                    .map_err(|error| error.message().to_owned())?;
                Ok(settings_view(preferences, &credentials, false))
            })
            .await
            .map_err(|_| "Could not remove the Firecrawl key.")?
        })
        .await
}

struct SetupCancelGuard<'a>(&'a WebSearchState);
impl Drop for SetupCancelGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.0.setup_cancel.lock() {
            *slot = None;
        }
    }
}

pub async fn check_temporary_web_search(
    state: State<'_, WebSearchState>,
    workspace: State<'_, Mutex<Workspace>>,
) -> Result<SearchSettingsView, NativeFailure> {
    let directory = workspace.locked().directory().to_owned();
    let credentials = state.credentials.clone();
    NativeErrorKind::Command
        .run_async(async move {
            crate::host::async_runtime::spawn_blocking(move || {
                let preferences = project_location::read_web_search(&directory)?;
                Ok(settings_view(preferences, &credentials, true))
            })
            .await
            .map_err(|_| "Could not check temporary web search availability.")?
        })
        .await
}

pub async fn pull_temporary_web_search_image(
    state: State<'_, WebSearchState>,
    workspace: State<'_, Mutex<Workspace>>,
) -> Result<SearchSettingsView, NativeFailure> {
    let directory = workspace.locked().directory().to_owned();
    let credentials = state.credentials.clone();
    NativeErrorKind::Command
        .run_async(async {
            let cancel = CancellationToken::new();
            {
                let mut slot = state
                    .setup_cancel
                    .lock()
                    .map_err(|_| "Search setup state is unavailable.")?;
                if slot.is_some() {
                    return Err("Another Temporary SearXNG setup action is already running.".into());
                }
                *slot = Some(cancel.clone());
            }
            let _guard = SetupCancelGuard(&state);
            crate::host::async_runtime::spawn_blocking(move || {
                let temporary_status = crate::temporary_searxng::pull_image(&cancel)?;
                let preferences = project_location::read_web_search(&directory)?;
                let mut view = settings_view(preferences, &credentials, false);
                view.temporary_status = Some(temporary_status);
                Ok(view)
            })
            .await
            .map_err(|_| "Could not finish downloading the SearXNG image.")?
        })
        .await
}

pub async fn run_temporary_web_search_setup(
    state: State<'_, WebSearchState>,
    workspace: State<'_, Mutex<Workspace>>,
    action: crate::temporary_searxng::TemporarySetupActionId,
) -> Result<SearchSettingsView, NativeFailure> {
    let directory = workspace.locked().directory().to_owned();
    let credentials = state.credentials.clone();
    NativeErrorKind::Command
        .run_async(async {
            let cancel = CancellationToken::new();
            {
                let mut slot = state
                    .setup_cancel
                    .lock()
                    .map_err(|_| "Search setup state is unavailable.")?;
                if slot.is_some() {
                    return Err("Another Temporary SearXNG setup action is already running.".into());
                }
                *slot = Some(cancel.clone());
            }
            let _guard = SetupCancelGuard(&state);
            crate::host::async_runtime::spawn_blocking(move || {
                let result = crate::temporary_searxng::run_setup_action(action, &cancel)?;
                let preferences = project_location::read_web_search(&directory)?;
                let mut view = settings_view(preferences, &credentials, false);
                view.temporary_status = Some(result.status);
                view.temporary_setup_outcome = Some(TemporarySetupOutcome {
                    kind: result.outcome,
                    message: result.message,
                });
                Ok(view)
            })
            .await
            .map_err(|_| "Could not finish Temporary SearXNG setup.")?
        })
        .await
}

pub fn cancel_temporary_web_search_setup(
    state: State<'_, WebSearchState>,
) -> Result<(), NativeFailure> {
    NativeErrorKind::Command.run(|| -> Result<(), String> {
        let slot = state
            .setup_cancel
            .lock()
            .map_err(|_| "Search setup state is unavailable.")?;
        if let Some(cancel) = slot.as_ref() {
            cancel.cancel();
        }
        Ok(())
    })
}

struct SearchGuard<'a>(&'a WebSearchState, Uuid);
impl Drop for SearchGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut searches) = self.0.searches.lock() {
            searches.remove(&self.1);
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SearchReply {
    Results { results: Vec<WebSearchResult> },
    NeedsImage,
}

#[derive(Debug, PartialEq, Eq)]
enum AutomaticResolution {
    Searxng(String),
    InvalidSearxng(String),
    Firecrawl(String),
    InvalidFirecrawl(String),
    Unconfigured,
}

fn resolve_automatic_env(searxng: &str, key: &str) -> AutomaticResolution {
    let url = searxng.trim();
    let key = key.trim();
    if !url.is_empty() {
        match validate_saved_endpoint(Some(url)) {
            Ok(Some(valid)) => AutomaticResolution::Searxng(valid),
            _ => AutomaticResolution::InvalidSearxng(
                "DESEGNOS_SEARXNG_URL is not a valid SearXNG address. Fix or unset it, or choose My SearXNG, Firecrawl, or Temporary SearXNG in Settings → Web Search.".into(),
            ),
        }
    } else if !key.is_empty() {
        match ApiKey::new(key.to_owned()) {
            Ok(_) => AutomaticResolution::Firecrawl(key.to_owned()),
            Err(_) => AutomaticResolution::InvalidFirecrawl(
                "FIRECRAWL_API_KEY is not a valid API key. Fix or unset it, or choose a provider in Settings → Web Search.".into(),
            ),
        }
    } else {
        AutomaticResolution::Unconfigured
    }
}

#[derive(Clone)]
enum FrozenTarget {
    Searxng(String),
    Firecrawl(ApiKey),
    Temporary(crate::temporary_searxng::PinnedEngine),
}

#[derive(Clone)]
pub(crate) struct FrozenSearchConfig {
    preferences: SearchPreferences,
    target: FrozenTarget,
}

pub(crate) async fn resolve_inline_search_config(
    state: &WebSearchState,
    directory: std::path::PathBuf,
    cancel: &CancellationToken,
) -> Option<FrozenSearchConfig> {
    let pref = project_location::read_web_search(&directory).ok()?;
    let target = match pref.provider {
        SearchProvider::Automatic => {
            let url = std::env::var("DESEGNOS_SEARXNG_URL").unwrap_or_default();
            let key = std::env::var("FIRECRAWL_API_KEY").unwrap_or_default();
            match resolve_automatic_env(&url, &key) {
                AutomaticResolution::Searxng(valid) => FrozenTarget::Searxng(valid),
                AutomaticResolution::Firecrawl(valid) => {
                    FrozenTarget::Firecrawl(ApiKey::new(valid).ok()?)
                }
                AutomaticResolution::InvalidSearxng(_)
                | AutomaticResolution::InvalidFirecrawl(_)
                | AutomaticResolution::Unconfigured => return None,
            }
        }
        SearchProvider::Searxng => {
            let valid = validate_saved_endpoint(pref.searxng_url.as_deref())
                .ok()
                .flatten()?;
            FrozenTarget::Searxng(valid)
        }
        SearchProvider::Firecrawl => {
            let credentials = state.credentials.clone();
            let key = crate::host::async_runtime::spawn_blocking(move || firecrawl_key(&credentials))
                .await
                .ok()?
                .ok()?;
            FrozenTarget::Firecrawl(key)
        }
        SearchProvider::Temporary => {
            let cancel = cancel.clone();
            let engine = crate::host::async_runtime::spawn_blocking(move || {
                crate::temporary_searxng::probe_ready_engine(Some(&cancel))
            })
            .await
            .ok()??;
            FrozenTarget::Temporary(engine)
        }
    };
    Some(FrozenSearchConfig {
        preferences: pref,
        target,
    })
}

pub(crate) enum ConfiguredSearch {
    Results(Vec<WebSearchResult>),
    NeedsImage,
}

pub(crate) async fn search_with_frozen_config(
    frozen: &FrozenSearchConfig,
    directory: &Path,
    query: &str,
    cancel: &CancellationToken,
) -> Result<ConfiguredSearch, String> {
    let query = web_reference::validate_search_query(query)?;
    let current = project_location::read_web_search(directory)?;
    if current != frozen.preferences {
        return Err(
            "Web search settings changed while this request was running. Start a new request to use the updated provider.".into(),
        );
    }
    match &frozen.target {
        FrozenTarget::Searxng(url) => {
            let results = web_reference::search_searxng(url, query, cancel).await?;
            Ok(ConfiguredSearch::Results(results))
        }
        FrozenTarget::Firecrawl(key) => {
            let results = cancel
                .run_until_cancelled(web_reference::search_web_with_key(query, key))
                .await
                .ok_or("Search canceled.")??;
            Ok(ConfiguredSearch::Results(results))
        }
        FrozenTarget::Temporary(engine) => {
            use crate::temporary_searxng::{self, Preparation};
            let engine = engine.clone();
            let cancellation = cancel.clone();
            let prepared = crate::host::async_runtime::spawn_blocking(move || {
                temporary_searxng::start_pinned(engine, &cancellation)
            })
            .await
            .map_err(|_| "Temporary search could not start.")??;
            match prepared {
                Preparation::NeedsImage => Ok(ConfiguredSearch::NeedsImage),
                Preparation::Ready(instance) => {
                    let result = instance.search(query, cancel).await;
                    crate::host::async_runtime::spawn_blocking(move || instance.finish())
                        .await
                        .map_err(|_| "Temporary search cleanup was interrupted.")??;
                    Ok(ConfiguredSearch::Results(result?))
                }
            }
        }
    }
}

pub(crate) async fn search_configured(
    state: &WebSearchState,
    directory: &Path,
    query: &str,
    allow_image_download: bool,
    cancel: &CancellationToken,
) -> Result<ConfiguredSearch, String> {
    let query = web_reference::validate_search_query(query)?;
    let preferences = project_location::read_web_search(directory)?;
    let automatic_url = std::env::var("DESEGNOS_SEARXNG_URL").unwrap_or_default();
    let automatic_key = std::env::var("FIRECRAWL_API_KEY").unwrap_or_default();
    match preferences.provider {
        SearchProvider::Automatic => match resolve_automatic_env(&automatic_url, &automatic_key) {
            AutomaticResolution::Searxng(url) => {
                let results = web_reference::search_searxng(&url, query, cancel).await?;
                Ok(ConfiguredSearch::Results(results))
            }
            AutomaticResolution::Firecrawl(key) => {
                let results = cancel
                    .run_until_cancelled(web_reference::search_web(query, &key))
                    .await
                    .ok_or("Search canceled.")??;
                Ok(ConfiguredSearch::Results(results))
            }
            AutomaticResolution::InvalidSearxng(err) | AutomaticResolution::InvalidFirecrawl(err) => {
                Err(err)
            }
            AutomaticResolution::Unconfigured => Err(
                "No web search provider is configured. Choose My SearXNG, Firecrawl, or Temporary SearXNG in Settings → Web Search.".into(),
            ),
        },
        SearchProvider::Searxng => {
            let url = validate_saved_endpoint(preferences.searxng_url.as_deref())?
                .ok_or("Enter your SearXNG URL in Settings → Web Search.")?;
            let results = web_reference::search_searxng(&url, query, cancel).await?;
            Ok(ConfiguredSearch::Results(results))
        }
        SearchProvider::Firecrawl => {
            let credentials = state.credentials.clone();
            let saved_key =
                crate::host::async_runtime::spawn_blocking(move || firecrawl_key(&credentials))
                    .await
                    .map_err(|_| "Could not read the Firecrawl key.")??;
            let results = cancel
                .run_until_cancelled(web_reference::search_web_with_key(query, &saved_key))
                .await
                .ok_or("Search canceled.")??;
            Ok(ConfiguredSearch::Results(results))
        }
        SearchProvider::Temporary => {
            use crate::temporary_searxng::{self, Preparation};
            let cancellation = cancel.clone();
            let prepared = crate::host::async_runtime::spawn_blocking(move || {
                temporary_searxng::prepare(allow_image_download, &cancellation)
            })
            .await
            .map_err(|_| "Temporary search could not start.")??;
            match prepared {
                Preparation::NeedsImage => Ok(ConfiguredSearch::NeedsImage),
                Preparation::Ready(instance) => {
                    let result = instance.search(query, cancel).await;
                    crate::host::async_runtime::spawn_blocking(move || instance.finish())
                        .await
                        .map_err(|_| "Temporary search cleanup was interrupted.")??;
                    Ok(ConfiguredSearch::Results(result?))
                }
            }
        }
    }
}

pub async fn search_web_reference(
    state: State<'_, WebSearchState>,
    workspace: State<'_, Mutex<Workspace>>,
    query: String,
    context: Uuid,
    allow_image_download: Option<bool>,
) -> Result<SearchReply, NativeFailure> {
    NativeErrorKind::Command.run_async(async {
        let query = web_reference::validate_search_query(&query)?;
        let cancel = CancellationToken::new();
        {
            let mut searches = state.searches.lock().map_err(|_| "Search state is unavailable.")?;
            if searches.contains_key(&context) { return Err("That search is already running.".into()); }
            searches.insert(context, cancel.clone());
        }
        let _guard = SearchGuard(&state, context);
        let directory = workspace.locked().directory().to_owned();
        match search_configured(
            state.inner(),
            &directory,
            query,
            allow_image_download.unwrap_or(false),
            &cancel,
        )
        .await?
        {
            ConfiguredSearch::Results(results) => Ok(SearchReply::Results { results }),
            ConfiguredSearch::NeedsImage => Ok(SearchReply::NeedsImage),
        }
    }).await
}

pub fn cancel_web_reference_search(
    state: State<'_, WebSearchState>,
    context: Uuid,
) -> Result<(), NativeFailure> {
    NativeErrorKind::Command.run(|| -> Result<(), String> {
        let searches = state
            .searches
            .lock()
            .map_err(|_| "Search state is unavailable.")?;
        if let Some(cancel) = searches.get(&context) {
            cancel.cancel();
        }
        Ok(())
    })
}

pub async fn inspect_website_reference(
    url: String,
) -> Result<WebsiteDesignReference, NativeFailure> {
    NativeErrorKind::Command
        .run_async(async { web_reference::inspect_website_reference(&url).await })
        .await
}

include!(concat!(env!("OUT_DIR"), "/gpui_rpc_web_reference.rs"));

#[cfg(test)]
mod tests {
    use super::{
        AutomaticResolution, FrozenSearchConfig, FrozenTarget, SearchPreferences, SearchProvider,
        resolve_automatic_env, search_with_frozen_config,
    };
    use desegnos_ai::CancellationToken;

    #[test]
    fn automatic_resolver_validates_urls_and_never_silently_falls_back_to_firecrawl() {
        assert_eq!(resolve_automatic_env(" ", " "), AutomaticResolution::Unconfigured);
        assert_eq!(
            resolve_automatic_env(" ", "fc-key-123"),
            AutomaticResolution::Firecrawl("fc-key-123".into())
        );
        assert_eq!(
            resolve_automatic_env("https://search.example", ""),
            AutomaticResolution::Searxng("https://search.example".into())
        );
        assert_eq!(
            resolve_automatic_env("https://search.example", "fc-key-123"),
            AutomaticResolution::Searxng("https://search.example".into())
        );
        assert!(matches!(
            resolve_automatic_env("not-a-url", ""),
            AutomaticResolution::InvalidSearxng(_)
        ));
        assert!(matches!(
            resolve_automatic_env("not-a-url", "fc-key-123"),
            AutomaticResolution::InvalidSearxng(_)
        ));
    }

    #[test]
    fn mid_run_settings_change_refuses_silently_routing_to_new_provider() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let dir = std::env::temp_dir().join(format!(
                "desegnos-midrun-search-{}",
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let initial = SearchPreferences {
                provider: SearchProvider::Searxng,
                searxng_url: Some("http://127.0.0.1:18080".into()),
            };
            crate::project_location::write_web_search(&dir, initial.clone()).unwrap();
            let frozen = FrozenSearchConfig {
                preferences: initial,
                target: FrozenTarget::Searxng("http://127.0.0.1:18080".into()),
            };
            crate::project_location::write_web_search(
                &dir,
                SearchPreferences {
                    provider: SearchProvider::Automatic,
                    searxng_url: None,
                },
            )
            .unwrap();
            let err = search_with_frozen_config(
                &frozen,
                &dir,
                "st louis museum",
                &CancellationToken::new(),
            )
            .await
            .err()
            .expect("mid-run provider switch must refuse");
            assert!(err.contains("changed while this request was running"), "{err}");
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn web_search_state_drop_cancels_active_setup_token() {
        let cancel = CancellationToken::new();
        let state = super::WebSearchState::default();
        *state.setup_cancel.lock().unwrap() = Some(cancel.clone());
        assert!(!cancel.is_cancelled());
        drop(state);
        assert!(cancel.is_cancelled(), "dropping WebSearchState must cancel active setup");
    }
}
