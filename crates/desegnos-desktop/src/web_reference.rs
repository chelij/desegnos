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
use desegnos_core::{
    MAX_GENERATION_SEARCH_QUERIES, MAX_GENERATION_SEARCH_SOURCES, WebSearchSource,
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
    credentials: Arc<CredentialManager>,
}
impl Default for WebSearchState {
    fn default() -> Self {
        Self {
            searches: Mutex::default(),
            credentials: Arc::new(CredentialManager::for_web_search()),
        }
    }
}

#[derive(Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum SearchProvider {
    #[default]
    Automatic,
    Temporary,
    Searxng,
    Firecrawl,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SearchPreferences {
    provider: SearchProvider,
    searxng_url: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSettingsView {
    preferences: SearchPreferences,
    key_saved: bool,
    vault_error: Option<String>,
    automatic_provider: SearchProvider,
    environment_firecrawl_key: bool,
}

fn settings_view(
    preferences: SearchPreferences,
    credentials: &CredentialManager,
) -> SearchSettingsView {
    let status = credentials.status();
    let url = std::env::var("DESEGNOS_SEARXNG_URL").unwrap_or_default();
    let key = std::env::var("FIRECRAWL_API_KEY").unwrap_or_default();
    let automatic_provider = match backend(&url, &key) {
        Backend::Searxng(_) => SearchProvider::Searxng,
        Backend::Firecrawl(_) => SearchProvider::Firecrawl,
        Backend::Temporary => SearchProvider::Temporary,
    };
    SearchSettingsView {
        preferences,
        key_saved: status.configured,
        vault_error: status.vault_error,
        automatic_provider,
        environment_firecrawl_key: !key.trim().is_empty(),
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
                Ok(settings_view(preferences, &credentials))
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
                Ok(settings_view(preferences, &credentials))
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
                Ok(settings_view(preferences, &credentials))
            })
            .await
            .map_err(|_| "Could not remove the Firecrawl key.")?
        })
        .await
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
enum Backend<'a> {
    Searxng(&'a str),
    Firecrawl(&'a str),
    Temporary,
}

fn backend<'a>(searxng: &'a str, key: &'a str) -> Backend<'a> {
    let url = searxng.trim();
    let key = key.trim();
    if !url.is_empty() {
        Backend::Searxng(url)
    } else if !key.is_empty() {
        Backend::Firecrawl(key)
    } else {
        Backend::Temporary
    }
}

pub(crate) fn implicit_search_configured(directory: &Path) -> bool {
    let Ok(pref) = project_location::read_web_search(directory) else { return false; };
    match pref.provider {
        SearchProvider::Automatic => ["DESEGNOS_SEARXNG_URL", "FIRECRAWL_API_KEY"]
            .iter().any(|key| std::env::var(key).is_ok_and(|value| !value.trim().is_empty())),
        _ => true,
    }
}

pub(crate) enum ConfiguredSearch {
    Results(Vec<WebSearchResult>),
    NeedsImage,
}

pub(crate) enum GenerationSearch {
    Sources(Vec<WebSearchSource>),
    NeedsImage,
}

pub(crate) async fn generation_search_sources(
    state: &WebSearchState,
    directory: &Path,
    queries: &[String],
    allow_image_download: bool,
    cancel: &CancellationToken,
) -> Result<GenerationSearch, String> {
    let mut sources = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for query in queries.iter().take(MAX_GENERATION_SEARCH_QUERIES) {
        let results = match search_configured(
            state,
            directory,
            query,
            allow_image_download,
            cancel,
        )
        .await?
        {
            ConfiguredSearch::Results(results) => results,
            ConfiguredSearch::NeedsImage => return Ok(GenerationSearch::NeedsImage),
        };
        for result in results {
            if !seen.insert(result.url.clone()) {
                continue;
            }
            sources.push(WebSearchSource {
                title: result.title,
                url: result.url,
                snippet: result.snippet,
            });
            if sources.len() == MAX_GENERATION_SEARCH_SOURCES {
                return Ok(GenerationSearch::Sources(sources));
            }
        }
    }
    Ok(GenerationSearch::Sources(sources))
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
    let provider = match preferences.provider {
        SearchProvider::Automatic => backend(&automatic_url, &automatic_key),
        SearchProvider::Searxng => Backend::Searxng(
            preferences
                .searxng_url
                .as_deref()
                .ok_or("Enter your SearXNG URL in Settings → Web Search.")?,
        ),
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
            return Ok(ConfiguredSearch::Results(results));
        }
        SearchProvider::Temporary => Backend::Temporary,
    };
    let results = match provider {
        Backend::Searxng(url) => web_reference::search_searxng(url, query, cancel).await?,
        Backend::Firecrawl(key) => cancel
            .run_until_cancelled(web_reference::search_web(query, key))
            .await
            .ok_or("Search canceled.")??,
        Backend::Temporary => {
            #[cfg(target_os = "linux")]
            {
                use crate::temporary_searxng::{self, Preparation};
                let cancellation = cancel.clone();
                let prepared = crate::host::async_runtime::spawn_blocking(move || {
                    temporary_searxng::prepare(allow_image_download, &cancellation)
                })
                .await
                .map_err(|_| "Temporary search could not start.")??;
                match prepared {
                    Preparation::NeedsImage => return Ok(ConfiguredSearch::NeedsImage),
                    Preparation::Ready(instance) => {
                        let result = instance.search(query, cancel).await;
                        crate::host::async_runtime::spawn_blocking(move || instance.finish())
                            .await
                            .map_err(|_| "Temporary search cleanup was interrupted.")??;
                        result?
                    }
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = allow_image_download;
                return Err("Temporary SearXNG requires Linux with rootless Podman. Choose Firecrawl or your own SearXNG in Settings → Web Search instead.".into());
            }
        }
    };
    Ok(ConfiguredSearch::Results(results))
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
    use super::{Backend, backend};
    #[test]
    fn temporary_only_when_both_configured_backends_are_empty() {
        assert_eq!(backend(" ", " "), Backend::Temporary);
        assert_eq!(backend(" ", "key"), Backend::Firecrawl("key"));
        assert_eq!(
            backend("https://search.example", ""),
            Backend::Searxng("https://search.example")
        );
        assert_eq!(
            backend("https://search.example", "key"),
            Backend::Searxng("https://search.example")
        );
        assert_eq!(
            backend("invalid-config-is-not-empty", ""),
            Backend::Searxng("invalid-config-is-not-empty")
        );
    }
}
