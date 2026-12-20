use desegnos_ai::{CancellationToken, web_reference};
use std::{
    fs::{self, DirBuilder},
    io::Read,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const IMAGE: &str = "docker.io/searxng/searxng:latest";
const CONTAINER_TIMEOUT: &str = "60";
const SETTINGS_PATH: &str = "/run/desegnos-searxng.yml";

pub enum Preparation {
    NeedsImage,
    Ready(Instance),
}

struct ConfigDirectory(PathBuf);
impl ConfigDirectory {
    fn create(name: &str) -> Result<Self, String> {
        let path = Path::new("/tmp").join(name);
        DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|_| "Could not create a private temporary search configuration.")?;
        let dir = Self(path);
        let secret = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let yaml = format!(
            "use_default_settings: true\nserver:\n  secret_key: {secret}\n  limiter: false\n  public_instance: false\nsearch:\n  formats: [html, json]\noutgoing:\n  request_timeout: 4.0\n  max_request_timeout: 6.0\n"
        );
        fs::write(dir.0.join("settings.yml"), yaml)
            .map_err(|_| "Could not write the temporary search configuration.")?;
        Ok(dir)
    }
}
impl Drop for ConfigDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Container {
    podman: PathBuf,
    name: String,
}
impl Container {
    fn remove(&mut self) -> Result<(), String> {
        if self.name.is_empty() {
            return Ok(());
        }
        let result = run(
            &self.podman,
            &["rm", "--force", "--ignore", &self.name],
            5,
            None,
            false,
        );
        if matches!(result, Ok((Some(0), _))) {
            self.name.clear();
            Ok(())
        } else {
            Err("Could not confirm SearXNG cleanup. Its hard timeout will stop it.".into())
        }
    }
}
impl Drop for Container {
    fn drop(&mut self) {
        let _ = self.remove();
    }
}

pub struct Instance {
    container: Container,
    _config: ConfigDirectory,
    address: String,
}

pub fn prepare(download: bool, cancel: &CancellationToken) -> Result<Preparation, String> {
    let binary = desegnos_storage::system_tools::ToolSearch::default().resolve("podman")
        .map_err(|_| "Temporary search requires rootless Podman. Configure a SearXNG URL or use a website URL instead.")?;
    prepare_with(&binary, download, cancel)
}

fn prepare_with(
    binary: &Path,
    download: bool,
    cancel: &CancellationToken,
) -> Result<Preparation, String> {
    let (status, info) = run(
        binary,
        &["info", "--format", "{{.Host.Security.Rootless}}"],
        8,
        Some(cancel),
        true,
    )?;
    if status != Some(0) || info.trim() != "true" {
        return Err("Temporary search needs a working rootless Podman installation.".into());
    }
    match run(binary, &["image", "exists", IMAGE], 6, Some(cancel), false)?.0 {
        Some(0) => {}
        Some(1) if !download => return Ok(Preparation::NeedsImage),
        Some(1) => {
            let (pulled, _) = run(
                binary,
                &["pull", "--retry=0", IMAGE],
                120,
                Some(cancel),
                false,
            )?;
            if pulled != Some(0) {
                return Err(
                    "Could not download the SearXNG image. Check Podman’s registry access.".into(),
                );
            }
        }
        _ => return Err("Podman could not check for the local SearXNG image.".into()),
    }
    let name = format!("desegnos-search-{}", uuid::Uuid::new_v4().simple());
    let config = ConfigDirectory::create(&name)?;
    let container = Container {
        podman: binary.to_path_buf(),
        name,
    };
    let mount = format!(
        "{}:{SETTINGS_PATH}:ro,Z",
        config.0.join("settings.yml").display()
    );
    let settings = format!("SEARXNG_SETTINGS_PATH={SETTINGS_PATH}");
    let (started, _) = run(
        binary,
        &[
            "run",
            "--detach",
            "--rm",
            "--pull=never",
            "--timeout",
            CONTAINER_TIMEOUT,
            "--stop-timeout",
            "2",
            "--name",
            &container.name,
            "--publish",
            "127.0.0.1::8080",
            "--security-opt=no-new-privileges",
            "--env",
            &settings,
            "--env",
            "FORCE_OWNERSHIP=false",
            "--volume",
            &mount,
            IMAGE,
        ],
        15,
        Some(cancel),
        false,
    )?;
    if started != Some(0) {
        return Err("Podman could not start the temporary SearXNG instance.".into());
    }
    let (status, port) = run(
        binary,
        &["port", &container.name, "8080/tcp"],
        5,
        Some(cancel),
        true,
    )?;
    let address = port
        .trim()
        .parse::<std::net::SocketAddr>()
        .ok()
        .filter(|address| address.ip() == std::net::Ipv4Addr::LOCALHOST && address.port() != 0)
        .filter(|_| status == Some(0))
        .map(|address| format!("http://{address}/"))
        .ok_or("Could not find the temporary instance's loopback port.")?;
    Ok(Preparation::Ready(Instance {
        container,
        _config: config,
        address,
    }))
}

impl Instance {
    pub fn finish(mut self) -> Result<(), String> {
        self.container.remove()
    }

    pub async fn search(
        &self,
        query: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<web_reference::WebSearchResult>, String> {
        let addr = self
            .address
            .trim_start_matches("http://")
            .trim_end_matches('/');
        cancel
            .run_until_cancelled(tokio::time::timeout(Duration::from_secs(12), async {
                loop {
                    if tokio::net::TcpStream::connect(addr).await.is_ok() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }))
            .await
            .ok_or("Search canceled.")?
            .map_err(|_| "Temporary SearXNG did not start in time.")?;
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_millis(800))
            .build()
            .map_err(|_| "Could not check temporary SearXNG.")?;
        cancel
            .run_until_cancelled(tokio::time::timeout(Duration::from_secs(8), async {
                loop {
                    if client
                        .get(&self.address)
                        .send()
                        .await
                        .is_ok_and(|res| res.status().is_success())
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }))
            .await
            .ok_or("Search canceled.")?
            .map_err(|_| "Temporary SearXNG did not become ready.")?;
        web_reference::search_searxng(&self.address, query, cancel).await
    }
}

fn run(
    binary: &Path,
    args: &[&str],
    seconds: u64,
    cancel: Option<&CancellationToken>,
    capture: bool,
) -> Result<(Option<i32>, String), String> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err("Search canceled.".into());
    }
    let mut child = Command::new(binary)
        .arg("--remote=false")
        .args(args)
        .env_remove("CONTAINER_HOST")
        .env_remove("CONTAINER_CONNECTION")
        .env_remove("FIRECRAWL_API_KEY")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(if capture {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()
        .map_err(|_| "Could not run Podman.")?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut out = String::new();
                if let Some(stdout) = child.stdout.take() {
                    stdout
                        .take(4096)
                        .read_to_string(&mut out)
                        .map_err(|_| "Could not read Podman’s reply.")?;
                }
                return Ok((status.code(), out));
            }
            Ok(None)
                if Instant::now() < deadline
                    && !cancel.is_some_and(CancellationToken::is_cancelled) =>
            {
                std::thread::sleep(Duration::from_millis(30))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(if cancel.is_some_and(CancellationToken::is_cancelled) {
                    "Search canceled."
                } else {
                    "Podman did not finish in time."
                }
                .into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ConfigDirectory, Preparation, prepare_with};
    use desegnos_ai::CancellationToken;
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

    fn fixture(has_image: bool, start_ok: bool) -> (ConfigDirectory, PathBuf) {
        let directory = ConfigDirectory::create(&format!(
            "desegnos-search-test-{}",
            uuid::Uuid::new_v4().simple(),
        ))
        .unwrap();
        let binary = directory.0.join("podman");
        let log = directory.0.join("calls");
        let code = format!(
            r#"#!/bin/sh
[ "$1" = "--remote=false" ] || exit 99
shift
printf '%s\n' "$*" >> '{}'
case "$1" in
info) echo true ;;
image) exit {} ;;
pull) echo 'unexpected pull'; exit 98 ;;
run) exit {} ;;
port) echo '127.0.0.1:39999' ;;
rm) exit 0 ;;
*) exit 99 ;;
esac
"#,
            log.display(),
            if has_image { 0 } else { 1 },
            if start_ok { 0 } else { 125 }
        );
        fs::write(&binary, code).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        (directory, binary)
    }

    #[test]
    fn asks_first_without_pulling_or_starting() {
        let (directory, podman) = fixture(false, true);
        assert!(matches!(
            prepare_with(&podman, false, &CancellationToken::new()).unwrap(),
            Preparation::NeedsImage
        ));
        let calls = fs::read_to_string(directory.0.join("calls")).unwrap();
        assert!(
            calls
                .lines()
                .all(|line| line.starts_with("info ") || line.starts_with("image "))
        );
    }

    #[test]
    fn cached_image_is_loopback_only_and_cleaned_before_return() {
        let (directory, podman) = fixture(true, true);
        let Preparation::Ready(instance) =
            prepare_with(&podman, false, &CancellationToken::new()).unwrap()
        else {
            panic!("missing instance")
        };
        assert_eq!(instance.address, "http://127.0.0.1:39999/");
        let name = instance.container.name.clone();
        let config = instance._config.0.clone();
        let settings = fs::read_to_string(config.join("settings.yml")).unwrap();
        assert!(settings.contains("formats: [html, json]"));
        instance.finish().unwrap();
        let calls = fs::read_to_string(directory.0.join("calls")).unwrap();
        assert!(calls.contains("--rm --pull=never --timeout 60"));
        assert!(calls.contains("--publish 127.0.0.1::8080"));
        assert!(calls.contains(&format!("rm --force --ignore {name}")));
        assert!(!config.exists());
    }

    #[test]
    fn failed_start_still_removes_owned_container() {
        let (directory, podman) = fixture(true, false);
        assert!(prepare_with(&podman, false, &CancellationToken::new()).is_err());
        let calls = fs::read_to_string(directory.0.join("calls")).unwrap();
        assert!(calls.contains("rm --force --ignore desegnos-search-"));
    }

    #[test]
    fn already_canceled_does_not_start_podman() {
        let (directory, podman) = fixture(true, true);
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(prepare_with(&podman, false, &cancel).is_err());
        assert!(!directory.0.join("calls").exists());
    }
}
