use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::host::{AppHandle, State};
use crate::release::REPOSITORY;

pub const UPDATE_PROGRESS_EVENT: &str = "desegnos://update-progress";
const UPDATE_ENDPOINT: &str =
    "https://github.com/chelij/desegnos/releases/latest/download/latest.json";
const FAILED: &str = "Couldn't check for updates. Check your connection and try again.";

#[derive(Default)]
pub struct UpdateState(pub tokio::sync::Mutex<Option<Release>>);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheck {
    pub current: String,
    pub latest: Option<Release>,
    pub newer: bool,
    pub install_supported: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: String,
    pub notes: Option<String>,
    pub url: String,
}

#[derive(Deserialize)]
struct LatestManifest {
    version: String,
    #[serde(default)]
    notes: Option<String>,
}

fn parse_version_tuple(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw.trim().trim_start_matches('v').split('-').next()?;
    let mut parts = clean.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

fn is_newer(current: &str, latest: &str) -> bool {
    match (parse_version_tuple(current), parse_version_tuple(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

pub async fn check_for_updates(
    app: AppHandle,
    state: State<'_, UpdateState>,
) -> Result<UpdateCheck, crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command
        .run_async(async {
            let mut pending = state
                .0
                .try_lock()
                .map_err(|_| "An update is already in progress.")?;
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .user_agent(format!("Desegnos/{}", app.package_info().version))
                .build()
                .map_err(|_| FAILED.to_owned())?;
            let response = client
                .get(UPDATE_ENDPOINT)
                .send()
                .await
                .map_err(|_| FAILED.to_owned())?;
            if response.status() == reqwest::StatusCode::NOT_FOUND {
                *pending = None;
                return Ok(UpdateCheck {
                    current: app.package_info().version.to_owned(),
                    latest: None,
                    newer: false,
                    install_supported: false,
                });
            }
            if !response.status().is_success() {
                return Err(FAILED.to_owned());
            }
            let manifest: LatestManifest = response
                .json()
                .await
                .map_err(|_| FAILED.to_owned())?;
            let current = app.package_info().version.to_owned();
            let newer = is_newer(&current, &manifest.version);
            let release = Release {
                version: manifest.version,
                notes: manifest.notes,
                url: format!("{REPOSITORY}/releases/latest"),
            };
            *pending = if newer { Some(release.clone()) } else { None };
            Ok(UpdateCheck {
                current,
                latest: Some(release),
                newer,
                install_supported: false,
            })
        })
        .await
}

pub async fn install_update(
    _app: AppHandle,
    _state: State<'_, UpdateState>,
    _version: String,
) -> Result<(), crate::native_error::NativeFailure> {
    Err(crate::native_error::NativeErrorKind::Command
        .failure()("Download this update from GitHub.".to_owned()))
}

include!(concat!(env!("OUT_DIR"), "/gpui_rpc_updates.rs"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_tuple_comparison_detects_newer_releases() {
        assert_eq!(env!("CARGO_PKG_VERSION"), "0.3.0");
        assert!(is_newer("0.3.0", "0.3.1"));
        assert!(is_newer("0.3.0", "v0.4.0"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.3.0", "0.2.2"));
    }
}
