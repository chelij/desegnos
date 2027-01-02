use desegnos_ai::{CancellationToken, web_reference};
use desegnos_storage::system_tools::ToolSearch;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, DirBuilder},
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub const IMAGE: &str = "docker.io/searxng/searxng:latest";
const DEFAULT_CONTAINER_TIMEOUT_SECS: u64 = 60;
const DEFAULT_WATCHDOG_RM_TIMEOUT_MS: u64 = 5_000;
const SETTINGS_PATH: &str = "/run/desegnos-searxng.yml";
const OWNED_NAME_PREFIX: &str = "desegnos-search-";
const OWNED_CONFIG_MARKER: &str = ".desegnos-owned";
const CREATED_MARKER: &str = ".desegnos-created";
const CLEANUP_NOW_MARKER: &str = ".desegnos-cleanup-now";
const PENDING_SETTLEMENT_GRACE_SECS: u64 = 2;
const OWNER_LABEL_KEY: &str = "desegnos.temporary-search";
const OWNER_TOKEN_LABEL_KEY: &str = "desegnos.owner-token";
const INSPECT_OWNERSHIP_FORMAT: &str =
    "{{index .Config.Labels `desegnos.temporary-search`}}\t{{index .Config.Labels `desegnos.owner-token`}}\t{{.Id}}";

const CONTAINER_LIFETIME_WRAPPER: &str = "ep=/usr/local/searxng/entrypoint.sh; [ -x \"$ep\" ] || ep=/usr/local/searxng/dockerfiles/docker-entrypoint.sh; [ -x \"$ep\" ] || exit 127; trap 'kill -TERM $c 2>/dev/null; wait $c' TERM INT; \"$ep\" & c=$!; (sleep \"$1\"; kill -TERM $c 2>/dev/null; sleep 2; kill -KILL $c 2>/dev/null) & t=$!; wait $c; rc=$?; kill $t 2>/dev/null; exit $rc";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ContainerEngineKind {
    Podman,
    Docker,
}

impl ContainerEngineKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Podman => "Podman",
            Self::Docker => "Docker",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TemporarySearchState {
    Ready,
    NeedsImage,
    MissingEngine,
    DaemonStopped,
    WindowsContainerMode,
    RemoteContext,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TemporarySetupActionId {
    InstallDockerDesktop,
    InstallPodman,
    OpenDockerDownload,
    OpenPodmanDownload,
    StartDockerDesktop,
    StartPodmanMachine,
    SwitchDockerToLinux,
    OpenDockerLinuxDocs,
    OpenPodmanLinuxDocs,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TemporarySetupActionKind {
    PackageInstall,
    LocalSetup,
    LaunchApp,
    OfficialDownload,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TemporarySetupOption {
    pub id: TemporarySetupActionId,
    pub kind: TemporarySetupActionKind,
    pub title: String,
    pub action_label: String,
    pub source: String,
    pub requirements: String,
    pub privilege_note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_action_id: Option<TemporarySetupActionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_action_label: Option<String>,
    pub primary: bool,
    pub cancellable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TemporarySearchSetup {
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<TemporarySetupOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guidance: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TemporarySetupOutcomeKind {
    Completed,
    RestartRequired,
    OpenedExternal,
    LaunchedApp,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TemporarySetupResult {
    pub outcome: TemporarySetupOutcomeKind,
    pub message: String,
    pub status: TemporarySearchStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostPlatform {
    Windows,
    MacOs,
    Linux,
}

impl HostPlatform {
    fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TemporarySearchStatus {
    pub state: TemporarySearchState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<ContainerEngineKind>,
    pub image_cached: bool,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<TemporarySearchSetup>,
}

impl TemporarySearchStatus {
    fn new(
        state: TemporarySearchState,
        engine: Option<ContainerEngineKind>,
        image_cached: bool,
        message: impl Into<String>,
    ) -> Self {
        Self {
            state,
            engine,
            image_cached,
            message: message.into(),
            setup: None,
        }
    }
}

#[cfg(test)]
impl TemporarySearchStatus {
    pub fn is_ready(&self) -> bool {
        self.state == TemporarySearchState::Ready
    }
}

pub enum Preparation {
    NeedsImage,
    Ready(Instance),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
enum PinnedEndpoint {
    LinuxLocalPodman,
    DockerHost(String),
    PodmanHost {
        uri: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        identity: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
enum LeaseState {
    #[default]
    Pending,
    Created,
    Removing,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct EngineHandle {
    kind: ContainerEngineKind,
    binary: PathBuf,
    pinned: PinnedEndpoint,
}

#[derive(Debug, Clone)]
pub(crate) struct PinnedEngine(EngineHandle);

impl EngineHandle {
    fn is_linux_local_podman(&self) -> bool {
        matches!(self.pinned, PinnedEndpoint::LinuxLocalPodman)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct LeaseRecord {
    name: String,
    #[serde(default)]
    owner_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    container_id: Option<String>,
    #[serde(default)]
    state: LeaseState,
    owner_pid: u32,
    engine: EngineHandle,
    config_dir: PathBuf,
    expires_at_unix_secs: u64,
}

static LEASE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_valid_hex_uuid(hex: &str) -> bool {
    hex.len() == 32
        && hex
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && uuid::Uuid::parse_str(hex).is_ok()
}

fn is_valid_owned_container_name(name: &str) -> bool {
    let Some(hex) = name.strip_prefix(OWNED_NAME_PREFIX) else {
        return false;
    };
    is_valid_hex_uuid(hex)
}

fn is_valid_owner_token(token: &str) -> bool {
    is_valid_hex_uuid(token)
}

fn is_valid_container_id(id: &str) -> bool {
    (12..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_pinned_local_endpoint(kind: ContainerEngineKind, pinned: &PinnedEndpoint) -> bool {
    match (kind, pinned) {
        (ContainerEngineKind::Podman, PinnedEndpoint::LinuxLocalPodman) => cfg!(target_os = "linux"),
        (ContainerEngineKind::Docker, PinnedEndpoint::DockerHost(host)) => {
            is_local_docker_host(host)
        }
        (ContainerEngineKind::Podman, PinnedEndpoint::PodmanHost { uri, .. }) => {
            is_local_podman_uri(uri)
        }
        _ => false,
    }
}

fn private_config_root() -> PathBuf {
    std::env::temp_dir().join("desegnos-searxng-cfg")
}

fn expected_owned_marker(name: &str, owner_token: &str) -> String {
    format!("{name}\n{owner_token}")
}

fn is_verified_owned_config_dir(config_dir: &Path, name: &str, owner_token: &str) -> bool {
    if !is_valid_owned_container_name(name) || !is_valid_owner_token(owner_token) {
        return false;
    }
    if config_dir.file_name().and_then(|n| n.to_str()) != Some(name) {
        return false;
    }
    let Ok(meta) = fs::symlink_metadata(config_dir) else {
        return false;
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return false;
    }
    let root = private_config_root();
    let (Ok(canon_root), Some(parent)) = (fs::canonicalize(&root), config_dir.parent()) else {
        return false;
    };
    let Ok(canon_parent) = fs::canonicalize(parent) else {
        return false;
    };
    if canon_parent != canon_root {
        return false;
    }
    let marker = config_dir.join(OWNED_CONFIG_MARKER);
    let Ok(marker_meta) = fs::symlink_metadata(&marker) else {
        return false;
    };
    if !marker_meta.is_file() || marker_meta.file_type().is_symlink() {
        return false;
    }
    let expected = expected_owned_marker(name, owner_token);
    fs::read_to_string(&marker)
        .map(|text| text.trim() == expected)
        .unwrap_or(false)
}

fn binaries_match_trusted(recorded: &Path, trusted: &Path) -> bool {
    if recorded == trusted {
        return true;
    }
    match (fs::canonicalize(recorded), fs::canonicalize(trusted)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum OwnershipCheck {
    Owned(String),
    AlreadyGone,
    NotOwned,
    Unavailable,
}

fn is_container_absent_output(output: &str, target: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    if lower.contains("endpoint")
        || lower.contains("cannot connect")
        || lower.contains("connection refused")
        || lower.contains("permission denied")
        || lower.contains("is the docker daemon running")
        || lower.contains("pipe")
        || lower.contains("socket")
    {
        return false;
    }
    let has_absent_phrase = lower.contains("no such container")
        || lower.contains("no such object")
        || lower.contains("no such image or container")
        || lower.contains("no container with name or id");
    if !has_absent_phrase {
        return false;
    }
    let target_lower = target.trim().to_ascii_lowercase();
    if target_lower.is_empty() {
        return false;
    }
    lower.contains(&target_lower)
        || matches!(
            lower.trim(),
            "no such container"
                | "no such object"
                | "error: no such container"
                | "error: no such object"
        )
}

fn verify_owned_container_on_engine(
    engine: &EngineHandle,
    target: &str,
    expected_token: &str,
    expected_id: Option<&str>,
    cancel: Option<&CancellationToken>,
) -> OwnershipCheck {
    if target.is_empty() || !is_valid_owner_token(expected_token) {
        return OwnershipCheck::NotOwned;
    }
    let inspect_args = [
        "inspect",
        "--type",
        "container",
        "--format",
        INSPECT_OWNERSHIP_FORMAT,
        target,
    ];
    let Ok((status, output)) = run_engine(engine, &inspect_args, 5, cancel, true) else {
        return OwnershipCheck::Unavailable;
    };
    if status == Some(0) {
        let mut parts = output.trim().split('\t');
        let flag = parts.next().unwrap_or("").trim();
        let token = parts.next().unwrap_or("").trim();
        let cid = parts.next().unwrap_or("").trim();
        let extra = parts.next();
        let id_matches = expected_id.is_none_or(|want| want == cid);
        if extra.is_none()
            && flag == "1"
            && token == expected_token
            && is_valid_container_id(cid)
            && id_matches
        {
            OwnershipCheck::Owned(cid.to_owned())
        } else {
            OwnershipCheck::NotOwned
        }
    } else if is_container_absent_output(&output, target) {
        OwnershipCheck::AlreadyGone
    } else {
        OwnershipCheck::Unavailable
    }
}

fn default_lease_manifest_path() -> PathBuf {
    std::env::var_os("DESEGNOS_TEMPORARY_SEARCH_LEASE_FILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("desegnos-searxng-leases.json"))
}

struct CrossProcessLeaseLock(PathBuf);
impl Drop for CrossProcessLeaseLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

fn acquire_lease_lock(manifest_path: &Path) -> Result<CrossProcessLeaseLock, String> {
    if let Ok(meta) = fs::symlink_metadata(manifest_path)
        && (meta.is_dir() || meta.file_type().is_symlink())
    {
        return Err(
            "Temporary SearXNG cannot record durable container cleanup state because the lease path is a directory or symbolic link.".into(),
        );
    }
    let parent = manifest_path.parent().ok_or_else(|| {
        "Temporary SearXNG lease path has no parent directory.".to_owned()
    })?;
    fs::create_dir_all(parent).map_err(|_| {
        "Temporary SearXNG could not create its durable lease directory.".to_owned()
    })?;
    let parent_meta = fs::symlink_metadata(parent).map_err(|_| {
        "Temporary SearXNG could not inspect its durable lease directory.".to_owned()
    })?;
    if !parent_meta.is_dir() || parent_meta.file_type().is_symlink() {
        return Err(
            "Temporary SearXNG lease directory is not a real writable folder.".into(),
        );
    }
    let lock_name = format!(
        ".{}.lockdir",
        manifest_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("desegnos-searxng-leases")
    );
    let lock_path = parent.join(lock_name);
    let deadline = Instant::now() + Duration::from_secs(10);
    let jitter_ms = u64::from(std::process::id() % 13) + 7;
    loop {
        match fs::create_dir(&lock_path) {
            Ok(()) => {
                return Ok(CrossProcessLeaseLock(lock_path));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                if let Ok(meta) = fs::symlink_metadata(&lock_path)
                    && let Ok(modified) = meta.modified()
                    && modified.elapsed().unwrap_or_default() > Duration::from_secs(30)
                    && fs::remove_dir(&lock_path).is_ok()
                {
                    continue;
                }
                if Instant::now() >= deadline {
                    return Err(
                        "Timed out acquiring the temporary SearXNG lease lock.".into(),
                    );
                }
                std::thread::sleep(Duration::from_millis(jitter_ms));
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::PermissionDenied
                    && fs::symlink_metadata(&lock_path).is_ok()
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(jitter_ms));
            }
            Err(_) => {
                return Err(
                    "Temporary SearXNG cannot write durable container cleanup state at the configured lease location.".into(),
                );
            }
        }
    }
}

fn probe_lease_storage(path: &Path) -> Result<(), String> {
    let _in_proc = LEASE_LOCK.lock().ok();
    let _xproc = acquire_lease_lock(path)?;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.is_dir() || meta.file_type().is_symlink() {
            return Err(
                "Temporary SearXNG cannot record durable container cleanup state because the lease path is a directory or symbolic link.".into(),
            );
        }
        if meta.permissions().readonly() {
            return Err(
                "Temporary SearXNG lease file is read-only and cannot record durable cleanup state.".into(),
            );
        }
        let _ = read_leases_checked(path)?;
    }
    Ok(())
}

fn read_leases_checked(path: &Path) -> Result<Vec<LeaseRecord>, String> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && (meta.is_dir() || meta.file_type().is_symlink())
    {
        return Err(
            "Temporary SearXNG cannot read durable container cleanup state because the lease path is a directory or symbolic link.".into(),
        );
    }
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => {
            return Err(
                "Temporary SearXNG lease manifest is unreadable. Inspect or remove it before retrying Temporary SearXNG.".into(),
            );
        }
    };
    serde_json::from_slice(&bytes).map_err(|_| {
        "Temporary SearXNG lease manifest is corrupted. Inspect or remove it before retrying Temporary SearXNG.".to_owned()
    })
}

fn write_leases_unlocked(path: &Path, leases: &[LeaseRecord]) -> Result<(), String> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && (meta.is_dir() || meta.file_type().is_symlink())
    {
        return Err(
            "Temporary SearXNG lease path is a directory or symbolic link.".into(),
        );
    }
    if leases.is_empty() {
        if path.exists() {
            let mut removed = false;
            for _ in 0..10 {
                match fs::remove_file(path) {
                    Ok(()) => {
                        removed = true;
                        break;
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        removed = true;
                        break;
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(25)),
                }
            }
            if !removed {
                return Err("Could not clear temporary SearXNG lease file.".to_owned());
            }
        }
        return Ok(());
    }
    let bytes = serde_json::to_vec_pretty(leases)
        .map_err(|_| "Could not serialize temporary SearXNG lease manifest.".to_owned())?;
    let parent = path
        .parent()
        .ok_or_else(|| "Temporary SearXNG lease path has no parent.".to_owned())?;
    fs::create_dir_all(parent)
        .map_err(|_| "Could not create temporary SearXNG lease directory.".to_owned())?;
    let tmp = parent.join(format!(
        ".desegnos-lease-{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    {
        use std::io::Write;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|_| "Could not write temporary SearXNG lease file.".to_owned())?;
        f.write_all(&bytes)
            .and_then(|()| f.sync_all())
            .map_err(|_| {
                let _ = fs::remove_file(&tmp);
                "Could not flush temporary SearXNG lease file.".to_owned()
            })?;
    }
    let mut moved = false;
    for _ in 0..10 {
        if fs::rename(&tmp, path).is_ok() {
            moved = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if !moved {
        let _ = fs::remove_file(&tmp);
        return Err("Could not commit temporary SearXNG durable lease file.".into());
    }
    Ok(())
}

fn record_lease(path: &Path, record: LeaseRecord) -> Result<(), String> {
    let _in_proc = LEASE_LOCK.lock().ok();
    let _xproc = acquire_lease_lock(path)?;
    let mut leases = read_leases_checked(path)?;
    leases.retain(|r| r.name != record.name);
    leases.push(record);
    write_leases_unlocked(path, &leases)
}

fn clear_lease(path: &Path, name: &str) -> Result<(), String> {
    let _in_proc = LEASE_LOCK.lock().ok();
    let _xproc = acquire_lease_lock(path)?;
    let mut leases = read_leases_checked(path)?;
    let before = leases.len();
    leases.retain(|r| r.name != name);
    if leases.len() != before {
        write_leases_unlocked(path, &leases)?;
    }
    Ok(())
}

fn reconcile_expired_leases_at(
    path: &Path,
    search: &ToolSearch,
    cancel: Option<&CancellationToken>,
) -> Result<(), String> {
    let snapshot = {
        let _in_proc = LEASE_LOCK.lock().ok();
        let _xproc = acquire_lease_lock(path)?;
        read_leases_checked(path)?
    };
    if snapshot.is_empty() {
        return Ok(());
    }
    let now = unix_now_secs();
    let mut drop_names = Vec::new();
    for lease in snapshot {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            break;
        }
        let valid_identity = is_valid_owned_container_name(&lease.name)
            && is_valid_owner_token(&lease.owner_token)
            && is_valid_pinned_local_endpoint(lease.engine.kind, &lease.engine.pinned)
            && is_verified_owned_config_dir(&lease.config_dir, &lease.name, &lease.owner_token);
        if !valid_identity {
            drop_names.push(lease.name);
            continue;
        }
        if now < lease.expires_at_unix_secs {
            continue;
        }
        let tool_name = match lease.engine.kind {
            ContainerEngineKind::Podman => "podman",
            ContainerEngineKind::Docker => "docker",
        };
        let Ok(trusted_binary) = search.resolve(tool_name) else {
            continue;
        };
        if !binaries_match_trusted(&lease.engine.binary, &trusted_binary) {
            drop_names.push(lease.name);
            continue;
        }
        let trusted_engine = EngineHandle {
            kind: lease.engine.kind,
            binary: trusted_binary,
            pinned: lease.engine.pinned.clone(),
        };
        let target = lease
            .container_id
            .as_deref()
            .filter(|id| is_valid_container_id(id))
            .unwrap_or(&lease.name);
        match verify_owned_container_on_engine(
            &trusted_engine,
            target,
            &lease.owner_token,
            lease.container_id.as_deref().filter(|id| is_valid_container_id(id)),
            cancel,
        ) {
            OwnershipCheck::Owned(verified_id) => {
                let rm_args: &[&str] = match trusted_engine.kind {
                    ContainerEngineKind::Podman => &["rm", "--force", "--ignore", &verified_id],
                    ContainerEngineKind::Docker => &["rm", "--force", &verified_id],
                };
                let removed = match run_engine(&trusted_engine, rm_args, 5, cancel, true) {
                    Ok((Some(0), _)) => true,
                    Ok((_, out)) if is_container_absent_output(&out, &verified_id) => true,
                    _ => false,
                };
                if removed {
                    if is_verified_owned_config_dir(
                        &lease.config_dir,
                        &lease.name,
                        &lease.owner_token,
                    ) {
                        let _ = fs::remove_dir_all(&lease.config_dir);
                    }
                    drop_names.push(lease.name);
                }
            }
            OwnershipCheck::AlreadyGone => {
                if lease.state == LeaseState::Pending
                    && now < lease.expires_at_unix_secs.saturating_add(PENDING_SETTLEMENT_GRACE_SECS)
                {
                    continue;
                }
                if is_verified_owned_config_dir(
                    &lease.config_dir,
                    &lease.name,
                    &lease.owner_token,
                ) {
                    let _ = fs::remove_dir_all(&lease.config_dir);
                }
                drop_names.push(lease.name);
            }
            OwnershipCheck::NotOwned => {
                if is_verified_owned_config_dir(
                    &lease.config_dir,
                    &lease.name,
                    &lease.owner_token,
                ) {
                    let _ = fs::remove_dir_all(&lease.config_dir);
                }
                drop_names.push(lease.name);
            }
            OwnershipCheck::Unavailable => {
            }
        }
    }
    if !drop_names.is_empty() {
        let _in_proc = LEASE_LOCK.lock().ok();
        let _xproc = acquire_lease_lock(path)?;
        let mut leases = read_leases_checked(path)?;
        leases.retain(|r| !drop_names.contains(&r.name));
        write_leases_unlocked(path, &leases)?;
    }
    Ok(())
}

fn container_timeout_secs() -> u64 {
    std::env::var("DESEGNOS_TEMPORARY_SEARCH_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|v| v.clamp(2, DEFAULT_CONTAINER_TIMEOUT_SECS))
        .unwrap_or(DEFAULT_CONTAINER_TIMEOUT_SECS)
}

fn watchdog_rm_timeout_ms() -> u64 {
    std::env::var("DESEGNOS_TEMPORARY_SEARCH_RM_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|v| v.clamp(250, 15_000))
        .unwrap_or(DEFAULT_WATCHDOG_RM_TIMEOUT_MS)
}

fn has_unsafe_endpoint_chars(value: &str) -> bool {
    value.is_empty()
        || value
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '@' | '?' | '#'))
}

fn valid_local_pipe_name(pipe_name: &str) -> bool {
    if pipe_name.is_empty()
        || pipe_name.starts_with('/')
        || pipe_name.starts_with('\\')
        || pipe_name.contains("..")
    {
        return false;
    }
    pipe_name
        .chars()
        .all(|c| !c.is_control() && !c.is_whitespace() && !matches!(c, '@' | '?' | '#' | ':'))
}

fn is_local_docker_host(host: &str) -> bool {
    let trimmed = host.trim();
    if has_unsafe_endpoint_chars(trimmed) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("unix://") {
        return rest.starts_with('/')
            && !rest.starts_with("//")
            && rest.len() > 1
            && !rest.split('/').any(|seg| seg == "..");
    }
    for prefix in [
        "npipe:////./pipe/",
        "npipe://./pipe/",
        "//./pipe/",
        r"\\.\pipe\",
    ] {
        if let Some(pipe_name) = lower.strip_prefix(prefix) {
            return valid_local_pipe_name(pipe_name);
        }
    }
    false
}

fn normalize_docker_endpoint_for_compare(endpoint: &str) -> String {
    let lower = endpoint.trim().to_ascii_lowercase().replace('\\', "/");
    if let Some(name) = lower
        .strip_prefix("npipe:////./pipe/")
        .or_else(|| lower.strip_prefix("npipe://./pipe/"))
        .or_else(|| lower.strip_prefix("//./pipe/"))
    {
        return format!("npipe:////./pipe/{name}");
    }
    lower
}

fn is_local_podman_uri(uri: &str) -> bool {
    let trimmed = uri.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '?' | '#'))
    {
        return false;
    }
    if is_local_docker_host(trimmed) {
        return true;
    }
    if let Ok(parsed) = reqwest::Url::parse(trimmed)
        && parsed.scheme().eq_ignore_ascii_case("ssh")
        && let Some(host) = parsed.host_str()
        && let Some(port) = parsed.port()
        && port != 0
    {
        let path = parsed.path();
        return matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1")
            && path.starts_with('/')
            && path.len() > 1
            && !path.split('/').any(|seg| seg == "..");
    }
    false
}

struct ConfigDirectory {
    path: PathBuf,
    detached: bool,
}
impl ConfigDirectory {
    fn create(name: &str, owner_token: &str) -> Result<Self, String> {
        if !is_valid_owned_container_name(name) || !is_valid_owner_token(owner_token) {
            return Err("Invalid temporary search instance identity.".into());
        }
        let root = private_config_root();
        fs::create_dir_all(&root)
            .map_err(|_| "Could not create the temporary search configuration root.")?;
        let path = root.join(name);
        #[allow(unused_mut)]
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder
            .create(&path)
            .map_err(|_| "Could not create a private temporary search configuration.")?;
        let dir = Self {
            path,
            detached: false,
        };
        fs::write(
            dir.path.join(OWNED_CONFIG_MARKER),
            expected_owned_marker(name, owner_token),
        )
        .map_err(|_| "Could not mark the temporary search configuration.")?;
        let secret = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let yaml = format!(
            "use_default_settings: true\nserver:\n  secret_key: {secret}\n  limiter: false\n  public_instance: false\nsearch:\n  formats: [html, json]\noutgoing:\n  request_timeout: 4.0\n  max_request_timeout: 6.0\n"
        );
        fs::write(dir.path.join("settings.yml"), yaml)
            .map_err(|_| "Could not write the temporary search configuration.")?;
        Ok(dir)
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn detach(&mut self) {
        self.detached = true;
    }
}
impl Drop for ConfigDirectory {
    fn drop(&mut self) {
        if !self.detached {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

struct Watchdog(Option<Child>);
impl Watchdog {
    fn spawn(
        engine: &EngineHandle,
        name: &str,
        owner_token: &str,
        config_dir: &Path,
        timeout_secs: u64,
    ) -> Result<Self, String> {
        let parent_pid = std::process::id();
        let is_podman = matches!(engine.kind, ContainerEngineKind::Podman);
        let rm_timeout_ms = watchdog_rm_timeout_ms();
        #[cfg(unix)]
        let linux_local_podman = engine.is_linux_local_podman();
        #[cfg(unix)]
        let child = {
            use std::os::unix::process::CommandExt;
            let rm_timeout_secs = rm_timeout_ms.div_ceil(1000).max(1);
            let script = r#"
parent="$1"; limit="$2"; engine="$3"; is_podman="$4"; is_linux_podman="$5"; name="$6"; dir="$7"; call_secs="$8"; token="$9"
elapsed=0
while [ "$elapsed" -lt "$limit" ]; do
  [ -f "$dir/.desegnos-cleanup-now" ] && break
  kill -0 "$parent" 2>/dev/null || break
  sleep 1
  elapsed=$((elapsed + 1))
done
expected_prefix=$(printf '1\t%s\t' "$token")
fmt='{{index .Config.Labels `desegnos.temporary-search`}}	{{index .Config.Labels `desegnos.owner-token`}}	{{.Id}}'
pending_limit=$((limit + 1))
if [ "$pending_limit" -gt 15 ]; then pending_limit=15; fi
pending_elapsed=0
removed=0
absent_streak=0
attempt=0
while [ "$attempt" -lt 8 ]; do
  is_created=0
  target="$name"
  expected_cid=""
  if [ -f "$dir/.desegnos-created" ]; then
    is_created=1
    raw_cid=$(tr -d '\r\n ' < "$dir/.desegnos-created" 2>/dev/null)
    case "$raw_cid" in
      *[!0-9a-fA-F]*|"") ;;
      *)
        if [ "${#raw_cid}" -ge 12 ] && [ "${#raw_cid}" -le 64 ]; then
          target="$raw_cid"
          expected_cid="$raw_cid"
        fi
        ;;
    esac
  fi
  insp_file="$dir/.inspect.out"
  if [ "$is_podman" = "1" ] && [ "$is_linux_podman" = "1" ]; then
    "$engine" --remote=false inspect --type container --format "$fmt" "$target" >"$insp_file" 2>&1 &
  else
    "$engine" inspect --type container --format "$fmt" "$target" >"$insp_file" 2>&1 &
  fi
  insp_pid=$!
  (sleep "$call_secs"; kill -KILL "$insp_pid" 2>/dev/null) &
  ikiller_pid=$!
  wait "$insp_pid"
  irc=$?
  kill "$ikiller_pid" 2>/dev/null || true
  wait "$ikiller_pid" 2>/dev/null || true
  iout=""
  if [ -f "$insp_file" ]; then iout=$(tr -d '\r\n' < "$insp_file" 2>/dev/null); rm -f "$insp_file" 2>/dev/null; fi
  cid=""
  if [ "$irc" -eq 0 ]; then
    case "$iout" in
      "$expected_prefix"*)
        cid="${iout#"$expected_prefix"}"
        case "$cid" in
          *[!0-9a-fA-F]*|"") break ;;
        esac
        if [ "${#cid}" -lt 12 ] || [ "${#cid}" -gt 64 ]; then break; fi
        if [ -n "$expected_cid" ] && [ "$cid" != "$expected_cid" ]; then break; fi
        ;;
      *)
        break
        ;;
    esac
  else
    case "$iout" in
      *"endpoint"*|*"cannot connect"*|*"connection refused"*|*"permission denied"*|*"pipe"*|*"socket"*)
        attempt=$((attempt + 1)); sleep 1; continue ;;
      *"No such container"*|*"no such container"*|*"No such object"*|*"no such object"*|*"no container with name or ID"*|*"no container with name or id"*)
        case "$iout" in
          *"$target"*)
            if [ "$is_created" = "0" ]; then
              if [ "$pending_elapsed" -lt "$pending_limit" ]; then
                sleep 1
                pending_elapsed=$((pending_elapsed + 1))
                continue
              fi
              break
            fi
            absent_streak=$((absent_streak + 1))
            if [ "$absent_streak" -ge 2 ]; then removed=1; break; fi
            sleep 1; continue ;;
        esac
        attempt=$((attempt + 1)); sleep 1; continue ;;
      *)
        attempt=$((attempt + 1)); sleep 1; continue ;;
    esac
  fi
  out_file="$dir/.rm.out"
  if [ "$is_podman" = "1" ] && [ "$is_linux_podman" = "1" ]; then
    "$engine" --remote=false rm --force --ignore "$cid" >"$out_file" 2>&1 &
  elif [ "$is_podman" = "1" ]; then
    "$engine" rm --force --ignore "$cid" >"$out_file" 2>&1 &
  else
    "$engine" rm --force "$cid" >"$out_file" 2>&1 &
  fi
  rm_pid=$!
  (sleep "$call_secs"; kill -KILL "$rm_pid" 2>/dev/null) &
  killer_pid=$!
  wait "$rm_pid"
  rc=$?
  kill "$killer_pid" 2>/dev/null || true
  wait "$killer_pid" 2>/dev/null || true
  out=""
  if [ -f "$out_file" ]; then out=$(cat "$out_file" 2>/dev/null); rm -f "$out_file" 2>/dev/null; fi
  if [ "$rc" -eq 0 ]; then removed=1; break; fi
  case "$out" in
    *"endpoint"*|*"cannot connect"*|*"connection refused"*) ;;
    *"No such container"*|*"no such container"*|*"No such object"*|*"no such object"*)
      case "$out" in *"$cid"*) removed=1; break ;; esac ;;
  esac
  attempt=$((attempt + 1))
  sleep 1
done
if [ "$removed" = "1" ] && [ -n "$dir" ] && [ -f "$dir/.desegnos-owned" ]; then
  rm -rf "$dir" >/dev/null 2>&1 || true
fi
"#;
            let mut cmd = Command::new("/bin/sh");
            cmd.arg("-c")
                .arg(script)
                .arg("_")
                .arg(parent_pid.to_string())
                .arg(timeout_secs.to_string())
                .arg(&engine.binary)
                .arg(if is_podman { "1" } else { "0" })
                .arg(if linux_local_podman { "1" } else { "0" })
                .arg(name)
                .arg(config_dir)
                .arg(rm_timeout_secs.to_string())
                .arg(owner_token)
                .env_remove("FIRECRAWL_API_KEY")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0);
            apply_pinned_env(&mut cmd, &engine.pinned);
            cmd.spawn()
                .map_err(|_| "Could not establish bounded lifetime cleanup guard for temporary SearXNG.".to_owned())?
        };
        #[cfg(windows)]
        let child = {
            use std::os::windows::process::CommandExt;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let script = "$ppid = [int]$env:DESEGNOS_WD_PID; $limit = [int]$env:DESEGNOS_WD_LIMIT; $engine = $env:DESEGNOS_WD_ENGINE; $isPodman = $env:DESEGNOS_WD_IS_PODMAN -eq '1'; $name = $env:DESEGNOS_WD_NAME; $token = $env:DESEGNOS_WD_TOKEN; $fmt = $env:DESEGNOS_WD_FMT; $dir = $env:DESEGNOS_WD_DIR; $callMs = [int]$env:DESEGNOS_WD_CALL_MS; $deadline = [DateTime]::UtcNow.AddSeconds($limit); $cleanupFlag = if ($dir) { Join-Path $dir '.desegnos-cleanup-now' } else { '' }; $createdFlag = if ($dir) { Join-Path $dir '.desegnos-created' } else { '' }; while ([DateTime]::UtcNow -lt $deadline) { if ($cleanupFlag -and (Test-Path -LiteralPath $cleanupFlag)) { break }; try { $p = [System.Diagnostics.Process]::GetProcessById($ppid); if ($p.HasExited) { break } } catch { break }; Start-Sleep -Milliseconds 300 }; function Invoke-Eng($argStr) { $psi = New-Object System.Diagnostics.ProcessStartInfo; if ($engine -match '\\.(cmd|bat)$') { $psi.FileName = $env:ComSpec; $psi.Arguments = '/c \"\"' + $engine + '\" ' + $argStr + '\"' } else { $psi.FileName = $engine; $psi.Arguments = $argStr }; $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true; $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true; $proc = [System.Diagnostics.Process]::Start($psi); if ($proc.WaitForExit($callMs)) { return @{ ok = $true; code = $proc.ExitCode; out = ($proc.StandardOutput.ReadToEnd() + $proc.StandardError.ReadToEnd()).Trim() } } else { try { & taskkill /T /F /PID $proc.Id 2>$null | Out-Null } catch {}; try { $proc.Kill() } catch {}; return @{ ok = $false; code = -1; out = '' } } }; function Is-Absent($text, $tgt) { if ($text -match 'endpoint|cannot connect|connection refused|permission denied|pipe|socket') { return $false }; return ($text -match 'no such container|no such object|no container with name or id') -and ($text -like ('*' + $tgt + '*')) }; $settleSecs = [Math]::Min($limit + 1, 15); $pendingEnd = [DateTime]::UtcNow.AddSeconds($settleSecs); if ($limit -le 15 -and $deadline -gt $pendingEnd) { $pendingEnd = $deadline }; $removed = $false; $absentStreak = 0; $attempts = 0; while ($attempts -lt 8) { try { $isCreated = $createdFlag -and (Test-Path -LiteralPath $createdFlag); $target = $name; $expectedCid = ''; if ($isCreated) { $rawCid = Get-Content -LiteralPath $createdFlag -Raw -ErrorAction SilentlyContinue; if ($rawCid) { $rawCid = $rawCid.Trim(); if ($rawCid -match '^[0-9a-fA-F]{12,64}$') { $target = $rawCid; $expectedCid = $rawCid } } }; $inspArgs = 'inspect --type container --format \"' + $fmt + '\" ' + $target; $insp = Invoke-Eng $inspArgs; if ($insp.ok) { if ($insp.code -eq 0) { $parts = $insp.out -split \"`t\"; if ($parts.Length -ne 3 -or $parts[0].Trim() -ne '1' -or $parts[1].Trim() -ne $token -or $parts[2].Trim() -notmatch '^[0-9a-fA-F]{12,64}$') { break }; $cid = $parts[2].Trim(); if ($expectedCid -and $cid -ne $expectedCid) { break }; $rmArgs = if ($isPodman) { 'rm --force --ignore ' + $cid } else { 'rm --force ' + $cid }; $rm = Invoke-Eng $rmArgs; if ($rm.ok -and ($rm.code -eq 0 -or (Is-Absent $rm.out $cid))) { $removed = $true; break }; $attempts++; Start-Sleep -Milliseconds 400; continue } elseif (Is-Absent $insp.out $target) { if (-not $isCreated) { if ([DateTime]::UtcNow -lt $pendingEnd) { Start-Sleep -Milliseconds 300; continue }; break }; $absentStreak++; if ($absentStreak -ge 2) { $removed = $true; break }; Start-Sleep -Milliseconds 400; continue } else { $attempts++; Start-Sleep -Milliseconds 400; continue } } else { $attempts++; Start-Sleep -Milliseconds 400; continue } } catch { $attempts++; Start-Sleep -Milliseconds 400 } }; if ($removed -and $dir -and (Test-Path -LiteralPath (Join-Path $dir '.desegnos-owned'))) { Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue }";
            let mut cmd = Command::new("powershell.exe");
            cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", script])
                .env("DESEGNOS_WD_PID", parent_pid.to_string())
                .env("DESEGNOS_WD_LIMIT", timeout_secs.to_string())
                .env("DESEGNOS_WD_ENGINE", &engine.binary)
                .env("DESEGNOS_WD_IS_PODMAN", if is_podman { "1" } else { "0" })
                .env("DESEGNOS_WD_NAME", name)
                .env("DESEGNOS_WD_TOKEN", owner_token)
                .env("DESEGNOS_WD_FMT", INSPECT_OWNERSHIP_FORMAT)
                .env("DESEGNOS_WD_DIR", config_dir)
                .env("DESEGNOS_WD_CALL_MS", rm_timeout_ms.to_string())
                .env_remove("FIRECRAWL_API_KEY")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
            apply_pinned_env(&mut cmd, &engine.pinned);
            cmd.spawn()
                .map_err(|_| "Could not establish bounded lifetime cleanup guard for temporary SearXNG.".to_owned())?
        };
        Ok(Self(Some(child)))
    }

    fn disarm(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn detach(&mut self) {
        let _ = self.0.take();
    }
}
impl Drop for Watchdog {
    fn drop(&mut self) {
        self.disarm();
    }
}

fn apply_pinned_env(cmd: &mut Command, pinned: &PinnedEndpoint) {
    match pinned {
        PinnedEndpoint::LinuxLocalPodman => {
            cmd.env_remove("CONTAINER_HOST")
                .env_remove("CONTAINER_CONNECTION")
                .env_remove("CONTAINER_SSHKEY");
        }
        PinnedEndpoint::DockerHost(host) => {
            cmd.env("DOCKER_HOST", host).env_remove("DOCKER_CONTEXT");
        }
        PinnedEndpoint::PodmanHost { uri, identity } => {
            cmd.env("CONTAINER_HOST", uri)
                .env_remove("CONTAINER_CONNECTION");
            match identity {
                Some(id) if !id.is_empty() => {
                    cmd.env("CONTAINER_SSHKEY", id);
                }
                _ => {
                    cmd.env_remove("CONTAINER_SSHKEY");
                }
            }
        }
    }
}

struct Container {
    engine: EngineHandle,
    name: String,
    owner_token: String,
    container_id: Option<String>,
    state: LeaseState,
    startup_uncertain: bool,
    timeout_secs: u64,
    expires_at_unix_secs: u64,
    lease_path: PathBuf,
    watchdog: Watchdog,
    config: Option<ConfigDirectory>,
}
impl Container {
    fn persist_state(&self, state: LeaseState) -> Result<(), String> {
        let cfg = self.config.as_ref().ok_or_else(|| {
            "Temporary SearXNG configuration directory is unavailable for durable lease persistence."
                .to_owned()
        })?;
        record_lease(
            &self.lease_path,
            LeaseRecord {
                name: self.name.clone(),
                owner_token: self.owner_token.clone(),
                container_id: self.container_id.clone(),
                state,
                owner_pid: std::process::id(),
                engine: self.engine.clone(),
                config_dir: cfg.path().to_path_buf(),
                expires_at_unix_secs: self.expires_at_unix_secs,
            },
        )
    }

    fn remove(&mut self) -> Result<(), String> {
        if self.name.is_empty() {
            self.watchdog.disarm();
            self.config = None;
            return Ok(());
        }
        if !self.startup_uncertain && self.state == LeaseState::Created {
            self.state = LeaseState::Removing;
            let _ = self.persist_state(LeaseState::Removing);
        }
        let target = self
            .container_id
            .as_deref()
            .filter(|id| is_valid_container_id(id))
            .unwrap_or(&self.name);
        let expected_id = self
            .container_id
            .as_deref()
            .filter(|id| is_valid_container_id(id));
        let removed = match verify_owned_container_on_engine(
            &self.engine,
            target,
            &self.owner_token,
            expected_id,
            None,
        ) {
            OwnershipCheck::Owned(verified_id) => {
                let result = match self.engine.kind {
                    ContainerEngineKind::Podman => run_engine(
                        &self.engine,
                        &["rm", "--force", "--ignore", &verified_id],
                        5,
                        None,
                        true,
                    ),
                    ContainerEngineKind::Docker => run_engine(
                        &self.engine,
                        &["rm", "--force", &verified_id],
                        5,
                        None,
                        true,
                    ),
                };
                match result {
                    Ok((Some(0), _)) => true,
                    Ok((_, output)) if is_container_absent_output(&output, &verified_id) => true,
                    _ => false,
                }
            }
            OwnershipCheck::AlreadyGone => {
                !self.startup_uncertain
            }
            OwnershipCheck::NotOwned => {
                let _ = clear_lease(&self.lease_path, &self.name);
                self.name.clear();
                self.watchdog.disarm();
                self.config = None;
                return Err(
                    "Refused to remove container because its ownership labels did not match this Desegnos session.".into(),
                );
            }
            OwnershipCheck::Unavailable => false,
        };
        if removed {
            let _ = clear_lease(&self.lease_path, &self.name);
            self.name.clear();
            self.watchdog.disarm();
            self.config = None;
            Ok(())
        } else {
            if let Some(cfg) = &mut self.config {
                let _ = fs::write(cfg.path().join(CLEANUP_NOW_MARKER), "1");
                cfg.detach();
            }
            self.watchdog.detach();
            Err(format!(
                "Could not confirm SearXNG container removal while the container engine is unavailable or settling. The container enforces its own {}s timeout, a background cleanup watchdog remains active, and Desegnos recorded it for cleanup when the engine recovers.",
                self.timeout_secs
            ))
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
    address: String,
}

fn default_tool_search() -> ToolSearch {
    #[cfg(windows)]
    {
        let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).filter(|d| d.is_absolute()).collect())
            .unwrap_or_default();
        for extra in [
            r"C:\Program Files\Docker\Docker\resources\bin",
            r"C:\Program Files\Docker\Docker",
            r"C:\Program Files\RedHat\Podman",
        ] {
            let candidate = PathBuf::from(extra);
            if candidate.is_dir() && !dirs.contains(&candidate) {
                dirs.push(candidate);
            }
        }
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            let win_apps = local_app_data.join("Microsoft").join("WindowsApps");
            if win_apps.is_dir() && !dirs.contains(&win_apps) {
                dirs.push(win_apps);
            }
        }
        ToolSearch::from_directories(dirs)
    }
    #[cfg(not(windows))]
    {
        ToolSearch::default()
    }
}

fn inspect_podman(
    binary: PathBuf,
    cancel: Option<&CancellationToken>,
) -> Result<(EngineHandle, TemporarySearchStatus), String> {
    let linux_local_podman = cfg!(target_os = "linux");
    if linux_local_podman {
        let handle = EngineHandle {
            kind: ContainerEngineKind::Podman,
            binary,
            pinned: PinnedEndpoint::LinuxLocalPodman,
        };
        let (status, info) = run_engine(
            &handle,
            &["info", "--format", "{{.Host.Security.Rootless}}"],
            8,
            cancel,
            true,
        )?;
        if status != Some(0) {
            return Ok((
                handle,
                TemporarySearchStatus::new(
                    TemporarySearchState::DaemonStopped,
                    Some(ContainerEngineKind::Podman),
                    false,
                    "Podman is installed, but rootless Podman could not be reached. Check your local Podman setup and try again.",
                ),
            ));
        }
        if info.trim() != "true" {
            return Ok((
                handle,
                TemporarySearchStatus::new(
                    TemporarySearchState::DaemonStopped,
                    Some(ContainerEngineKind::Podman),
                    false,
                    "Temporary SearXNG requires a working rootless Podman setup (or a local Linux Docker daemon).",
                ),
            ));
        }
        return finish_podman_image_check(handle, cancel);
    }

    let env_host = std::env::var("CONTAINER_HOST")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let env_conn = std::env::var("CONTAINER_CONNECTION")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let env_sshkey = std::env::var("CONTAINER_SSHKEY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let pinned = if let Some(host) = env_host.as_deref() && env_conn.is_none() {
        if !is_local_podman_uri(host) {
            return Ok((
                EngineHandle {
                    kind: ContainerEngineKind::Podman,
                    binary,
                    pinned: PinnedEndpoint::PodmanHost {
                        uri: host.to_owned(),
                        identity: env_sshkey,
                    },
                },
                TemporarySearchStatus::new(
                    TemporarySearchState::RemoteContext,
                    Some(ContainerEngineKind::Podman),
                    false,
                    format!(
                        "CONTAINER_HOST points to a remote or unverified Podman host ({host}). Temporary SearXNG only runs on a local Podman machine; unset CONTAINER_HOST or choose My SearXNG or Firecrawl."
                    ),
                ),
            ));
        }
        PinnedEndpoint::PodmanHost {
            uri: host.to_owned(),
            identity: env_sshkey,
        }
    } else {
        let (conn_status, conn_list) = run_raw_cli(
            &binary,
            ContainerEngineKind::Podman,
            &[
                "system",
                "connection",
                "list",
                "--format",
                "{{.Name}}\t{{.URI}}\t{{.Identity}}\t{{.Default}}",
            ],
            6,
            cancel,
            true,
        )?;
        if conn_status != Some(0) {
            return Ok((
                EngineHandle {
                    kind: ContainerEngineKind::Podman,
                    binary,
                    pinned: PinnedEndpoint::PodmanHost {
                        uri: String::new(),
                        identity: None,
                    },
                },
                TemporarySearchStatus::new(
                    TemporarySearchState::RemoteContext,
                    Some(ContainerEngineKind::Podman),
                    false,
                    "Podman could not verify that its active connection is a local Podman machine. Check `podman system connection list` or choose My SearXNG or Firecrawl.",
                ),
            ));
        }
        let mut matched: Option<(String, String, Option<String>)> = None;
        for line in conn_list.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            let (name, uri, identity, is_default) = if parts.len() >= 4 {
                (
                    parts[0].trim(),
                    parts[1].trim(),
                    Some(parts[2].trim()).filter(|s| !s.is_empty()).map(str::to_owned),
                    parts[3].trim().eq_ignore_ascii_case("true"),
                )
            } else if parts.len() == 3 {
                (
                    parts[0].trim(),
                    parts[1].trim(),
                    None,
                    parts[2].trim().eq_ignore_ascii_case("true"),
                )
            } else {
                continue;
            };
            let active = env_conn
                .as_deref()
                .map_or(is_default, |wanted| wanted == name);
            if active {
                matched = Some((name.to_owned(), uri.to_owned(), identity));
                break;
            }
        }
        let Some((name, uri, identity)) = matched.filter(|(_, uri, _)| !uri.is_empty()) else {
            return Ok((
                EngineHandle {
                    kind: ContainerEngineKind::Podman,
                    binary,
                    pinned: PinnedEndpoint::PodmanHost {
                        uri: String::new(),
                        identity: None,
                    },
                },
                TemporarySearchStatus::new(
                    if env_conn.is_some() {
                        TemporarySearchState::RemoteContext
                    } else {
                        TemporarySearchState::DaemonStopped
                    },
                    Some(ContainerEngineKind::Podman),
                    false,
                    if let Some(conn) = env_conn {
                        format!(
                            "Podman could not verify CONTAINER_CONNECTION \"{conn}\". Check `podman system connection list` or choose My SearXNG or Firecrawl."
                        )
                    } else {
                        "Podman has no active local Linux machine connection. Initialize and start one with `podman machine init && podman machine start` and check again.".into()
                    },
                ),
            ));
        };
        if !is_local_podman_uri(&uri) {
            return Ok((
                EngineHandle {
                    kind: ContainerEngineKind::Podman,
                    binary,
                    pinned: PinnedEndpoint::PodmanHost {
                        uri: uri.clone(),
                        identity,
                    },
                },
                TemporarySearchStatus::new(
                    TemporarySearchState::RemoteContext,
                    Some(ContainerEngineKind::Podman),
                    false,
                    format!(
                        "Podman is pointed at remote connection \"{name}\" ({uri}). Switch to a local Podman machine or choose My SearXNG or Firecrawl."
                    ),
                ),
            ));
        }
        if let Some(host) = env_host.as_deref()
            && (!is_local_podman_uri(host)
                || normalize_docker_endpoint_for_compare(host)
                    != normalize_docker_endpoint_for_compare(&uri))
        {
            return Ok((
                EngineHandle {
                    kind: ContainerEngineKind::Podman,
                    binary,
                    pinned: PinnedEndpoint::PodmanHost {
                        uri: uri.clone(),
                        identity,
                    },
                },
                TemporarySearchStatus::new(
                    TemporarySearchState::RemoteContext,
                    Some(ContainerEngineKind::Podman),
                    false,
                    "Both CONTAINER_HOST and CONTAINER_CONNECTION are set and disagree. Unset the conflicting variable or choose My SearXNG or Firecrawl.",
                ),
            ));
        }
        PinnedEndpoint::PodmanHost {
            uri,
            identity: env_sshkey.or(identity),
        }
    };

    let handle = EngineHandle {
        kind: ContainerEngineKind::Podman,
        binary,
        pinned,
    };
    let (status, info) = run_engine(
        &handle,
        &["info", "--format", "{{.Host.OS}}"],
        8,
        cancel,
        true,
    )?;
    if status != Some(0) {
        return Ok((
            handle,
            TemporarySearchStatus::new(
                TemporarySearchState::DaemonStopped,
                Some(ContainerEngineKind::Podman),
                false,
                "Podman is installed, but its local Linux machine is not running. Start it with `podman machine start` (or initialize one with `podman machine init && podman machine start`) and check again.",
            ),
        ));
    }
    if !info.trim().eq_ignore_ascii_case("linux") {
        return Ok((
            handle,
            TemporarySearchStatus::new(
                TemporarySearchState::DaemonStopped,
                Some(ContainerEngineKind::Podman),
                false,
                format!(
                    "Podman reported host OS \"{}\" instead of Linux. Start a local Linux Podman machine and check again.",
                    info.trim()
                ),
            ),
        ));
    }
    finish_podman_image_check(handle, cancel)
}

fn finish_podman_image_check(
    handle: EngineHandle,
    cancel: Option<&CancellationToken>,
) -> Result<(EngineHandle, TemporarySearchStatus), String> {
    match run_engine(&handle, &["image", "exists", IMAGE], 6, cancel, false)?.0 {
        Some(0) => Ok((
            handle,
            TemporarySearchStatus::new(
                TemporarySearchState::Ready,
                Some(ContainerEngineKind::Podman),
                true,
                format!(
                    "Ready using local Podman. {IMAGE} is cached locally and starts only for each search."
                ),
            ),
        )),
        Some(1) => Ok((
            handle,
            TemporarySearchStatus::new(
                TemporarySearchState::NeedsImage,
                Some(ContainerEngineKind::Podman),
                false,
                format!(
                    "Local Podman is running, but {IMAGE} is not downloaded yet. Click Download SearXNG image below or pull it manually; Desegnos never downloads images automatically."
                ),
            ),
        )),
        _ => Ok((
            handle,
            TemporarySearchStatus::new(
                TemporarySearchState::DaemonStopped,
                Some(ContainerEngineKind::Podman),
                false,
                "Podman could not check for the local SearXNG image.",
            ),
        )),
    }
}

fn inspect_docker_context_endpoint(
    binary: &Path,
    explicit_context: Option<&str>,
    cancel: Option<&CancellationToken>,
) -> Result<Option<(String, String)>, String> {
    let mut args = vec![
        "context",
        "inspect",
        "--format",
        "{{.Name}}\t{{.Endpoints.docker.Host}}",
    ];
    if let Some(ctx) = explicit_context {
        args.push(ctx);
    }
    let (ctx_status, ctx_out) =
        run_raw_cli(binary, ContainerEngineKind::Docker, &args, 6, cancel, true)?;
    if ctx_status != Some(0) {
        return Ok(None);
    }
    Ok(ctx_out.lines().next().and_then(|line| {
        let mut parts = line.split('\t');
        let name = parts.next()?.trim();
        let endpoint = parts.next()?.trim();
        (!name.is_empty() && !endpoint.is_empty()).then(|| (name.to_owned(), endpoint.to_owned()))
    }))
}

fn inspect_docker(
    binary: PathBuf,
    cancel: Option<&CancellationToken>,
) -> Result<(EngineHandle, TemporarySearchStatus), String> {
    let env_ctx = std::env::var("DOCKER_CONTEXT")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let env_host = std::env::var("DOCKER_HOST")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());

    let verified_host = if let Some(ctx) = env_ctx.as_deref() {
        let Some((ctx_name, endpoint)) =
            inspect_docker_context_endpoint(&binary, Some(ctx), cancel)?
        else {
            return Ok((
                EngineHandle {
                    kind: ContainerEngineKind::Docker,
                    binary,
                    pinned: PinnedEndpoint::DockerHost(String::new()),
                },
                TemporarySearchStatus::new(
                    TemporarySearchState::RemoteContext,
                    Some(ContainerEngineKind::Docker),
                    false,
                    format!(
                        "Docker could not verify DOCKER_CONTEXT \"{ctx}\" as a local engine (`docker context inspect` failed or returned no endpoint). Unset DOCKER_CONTEXT, switch to a local context, or choose My SearXNG or Firecrawl."
                    ),
                ),
            ));
        };
        if !is_local_docker_host(&endpoint) {
            return Ok((
                EngineHandle {
                    kind: ContainerEngineKind::Docker,
                    binary,
                    pinned: PinnedEndpoint::DockerHost(endpoint.clone()),
                },
                TemporarySearchStatus::new(
                    TemporarySearchState::RemoteContext,
                    Some(ContainerEngineKind::Docker),
                    false,
                    format!(
                        "DOCKER_CONTEXT \"{ctx_name}\" points to a remote or unverified endpoint ({endpoint}). Switch to a local Docker context or choose My SearXNG or Firecrawl."
                    ),
                ),
            ));
        }
        if let Some(host) = env_host.as_deref()
            && (!is_local_docker_host(host)
                || normalize_docker_endpoint_for_compare(host)
                    != normalize_docker_endpoint_for_compare(&endpoint))
        {
            return Ok((
                EngineHandle {
                    kind: ContainerEngineKind::Docker,
                    binary,
                    pinned: PinnedEndpoint::DockerHost(endpoint),
                },
                TemporarySearchStatus::new(
                    TemporarySearchState::RemoteContext,
                    Some(ContainerEngineKind::Docker),
                    false,
                    format!(
                        "Both DOCKER_CONTEXT (\"{ctx_name}\") and DOCKER_HOST ({host}) are set and do not match the same verified local Docker engine. Unset the conflicting variable or choose My SearXNG or Firecrawl."
                    ),
                ),
            ));
        }
        endpoint
    } else if let Some(host) = env_host {
        if !is_local_docker_host(&host) {
            return Ok((
                EngineHandle {
                    kind: ContainerEngineKind::Docker,
                    binary,
                    pinned: PinnedEndpoint::DockerHost(host.clone()),
                },
                TemporarySearchStatus::new(
                    TemporarySearchState::RemoteContext,
                    Some(ContainerEngineKind::Docker),
                    false,
                    format!(
                        "DOCKER_HOST points to a remote or unverified engine ({host}). Temporary SearXNG only runs on a local Linux container engine; unset DOCKER_HOST or choose My SearXNG or Firecrawl."
                    ),
                ),
            ));
        }
        host
    } else {
        let Some((ctx_name, endpoint)) = inspect_docker_context_endpoint(&binary, None, cancel)?
        else {
            return Ok((
                EngineHandle {
                    kind: ContainerEngineKind::Docker,
                    binary,
                    pinned: PinnedEndpoint::DockerHost(String::new()),
                },
                TemporarySearchStatus::new(
                    TemporarySearchState::RemoteContext,
                    Some(ContainerEngineKind::Docker),
                    false,
                    "Docker could not verify that the active context points to a local engine (`docker context inspect` failed or returned no endpoint). Verify your local Docker context or choose My SearXNG or Firecrawl.",
                ),
            ));
        };
        if !is_local_docker_host(&endpoint) {
            return Ok((
                EngineHandle {
                    kind: ContainerEngineKind::Docker,
                    binary,
                    pinned: PinnedEndpoint::DockerHost(endpoint.clone()),
                },
                TemporarySearchStatus::new(
                    TemporarySearchState::RemoteContext,
                    Some(ContainerEngineKind::Docker),
                    false,
                    format!(
                        "Docker is pointed at remote or unverified context \"{ctx_name}\" ({endpoint}). Switch to a local Docker context (for example `docker context use desktop-linux` or `default`) or choose My SearXNG or Firecrawl."
                    ),
                ),
            ));
        }
        endpoint
    };

    let handle = EngineHandle {
        kind: ContainerEngineKind::Docker,
        binary,
        pinned: PinnedEndpoint::DockerHost(verified_host),
    };

    let (status, info) = run_engine(
        &handle,
        &["info", "--format", "{{.OSType}}"],
        8,
        cancel,
        true,
    )?;
    if status != Some(0) {
        return Ok((
            handle,
            TemporarySearchStatus::new(
                TemporarySearchState::DaemonStopped,
                Some(ContainerEngineKind::Docker),
                false,
                "Docker is installed, but its local engine is not running. Start Docker Desktop (or the local Docker daemon) and check again.",
            ),
        ));
    }
    let os_type = info.trim().to_ascii_lowercase();
    if os_type == "windows" {
        return Ok((
            handle,
            TemporarySearchStatus::new(
                TemporarySearchState::WindowsContainerMode,
                Some(ContainerEngineKind::Docker),
                false,
                "Docker is running in Windows-container mode, but SearXNG requires Linux containers. Switch Docker Desktop to Linux containers and check again.",
            ),
        ));
    }
    if os_type != "linux" {
        return Ok((
            handle,
            TemporarySearchStatus::new(
                TemporarySearchState::DaemonStopped,
                Some(ContainerEngineKind::Docker),
                false,
                format!(
                    "Docker reported container OS \"{}\" instead of Linux. Switch to a local Linux container engine and check again.",
                    info.trim()
                ),
            ),
        ));
    }

    let (inspect_status, _) = run_engine(
        &handle,
        &["image", "inspect", "--format", "{{.Id}}", IMAGE],
        6,
        cancel,
        true,
    )?;
    if inspect_status == Some(0) {
        Ok((
            handle,
            TemporarySearchStatus::new(
                TemporarySearchState::Ready,
                Some(ContainerEngineKind::Docker),
                true,
                format!(
                    "Ready using local Docker. {IMAGE} is cached locally and starts only for each search."
                ),
            ),
        ))
    } else {
        Ok((
            handle,
            TemporarySearchStatus::new(
                TemporarySearchState::NeedsImage,
                Some(ContainerEngineKind::Docker),
                false,
                format!(
                    "Local Docker is running, but {IMAGE} is not downloaded yet. Click Download SearXNG image below or run `docker pull {IMAGE}`; Desegnos never downloads images automatically."
                ),
            ),
        ))
    }
}

fn status_rank(state: TemporarySearchState) -> u8 {
    match state {
        TemporarySearchState::Ready => 5,
        TemporarySearchState::NeedsImage => 4,
        TemporarySearchState::WindowsContainerMode => 3,
        TemporarySearchState::RemoteContext => 2,
        TemporarySearchState::DaemonStopped => 1,
        TemporarySearchState::MissingEngine => 0,
    }
}

fn detect_with_search(
    search: &ToolSearch,
    cancel: Option<&CancellationToken>,
) -> Result<(Option<EngineHandle>, TemporarySearchStatus), String> {
    let order = if cfg!(target_os = "linux") {
        [ContainerEngineKind::Podman, ContainerEngineKind::Docker]
    } else {
        [ContainerEngineKind::Docker, ContainerEngineKind::Podman]
    };

    let mut best: Option<(Option<EngineHandle>, TemporarySearchStatus)> = None;
    for kind in order {
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err("Search canceled.".into());
        }
        let tool_name = match kind {
            ContainerEngineKind::Podman => "podman",
            ContainerEngineKind::Docker => "docker",
        };
        let Ok(binary) = search.resolve(tool_name) else {
            continue;
        };
        let inspected = match kind {
            ContainerEngineKind::Podman => inspect_podman(binary, cancel),
            ContainerEngineKind::Docker => inspect_docker(binary, cancel),
        };
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err("Search canceled.".into());
        }
        let candidate = match inspected {
            Ok((handle, status)) => (Some(handle), status),
            Err(message) => (
                None,
                TemporarySearchStatus::new(
                    TemporarySearchState::DaemonStopped,
                    Some(kind),
                    false,
                    message,
                ),
            ),
        };
        if candidate.1.state == TemporarySearchState::Ready {
            return Ok((candidate.0, candidate.1));
        }
        let replace = match &best {
            None => true,
            Some((_, current)) => status_rank(candidate.1.state) > status_rank(current.state),
        };
        if replace {
            best = Some(candidate);
        }
    }

    if let Some((handle, status)) = best {
        Ok((handle, status))
    } else {
        let install_hint = if cfg!(target_os = "linux") {
            "No local container engine found. Install rootless Podman or Docker for optional Temporary SearXNG, or choose My SearXNG or Firecrawl."
        } else {
            "No local container engine found. Install Docker Desktop or Podman (with a Linux machine) for optional Temporary SearXNG, or choose My SearXNG or Firecrawl."
        };
        Ok((
            None,
            TemporarySearchStatus::new(
                TemporarySearchState::MissingEngine,
                None,
                false,
                install_hint,
            ),
        ))
    }
}

pub fn probe_status(cancel: Option<&CancellationToken>) -> TemporarySearchStatus {
    let search = default_tool_search();
    let lease_path = default_lease_manifest_path();
    probe_status_with_search(&search, &lease_path, cancel)
}

fn probe_status_with_search(
    search: &ToolSearch,
    lease_path: &Path,
    cancel: Option<&CancellationToken>,
) -> TemporarySearchStatus {
    probe_status_with_search_for_platform(search, lease_path, HostPlatform::current(), cancel)
}

fn probe_status_with_search_for_platform(
    search: &ToolSearch,
    lease_path: &Path,
    platform: HostPlatform,
    cancel: Option<&CancellationToken>,
) -> TemporarySearchStatus {
    let reconcile_err = reconcile_expired_leases_at(lease_path, search, cancel).err();
    match detect_with_search(search, cancel) {
        Ok((_, mut status)) => {
            if let Some(err) = reconcile_err {
                return TemporarySearchStatus::new(
                    TemporarySearchState::DaemonStopped,
                    status.engine,
                    status.image_cached,
                    err,
                );
            }
            if matches!(
                status.state,
                TemporarySearchState::Ready | TemporarySearchState::NeedsImage
            ) && let Err(err) = probe_lease_storage(lease_path)
            {
                return TemporarySearchStatus::new(
                    TemporarySearchState::DaemonStopped,
                    status.engine,
                    status.image_cached,
                    err,
                );
            }
            status.setup = build_setup_plan(&status, search, platform, cancel);
            status
        }
        Err(message) => TemporarySearchStatus::new(
            TemporarySearchState::DaemonStopped,
            None,
            false,
            message,
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinuxPkgManager {
    Dnf,
    AptGet,
    Pacman,
    Zypper,
}

impl LinuxPkgManager {
    fn binary_name(self) -> &'static str {
        match self {
            Self::Dnf => "dnf",
            Self::AptGet => "apt-get",
            Self::Pacman => "pacman",
            Self::Zypper => "zypper",
        }
    }

    fn podman_args(self) -> &'static [&'static str] {
        match self {
            Self::Dnf => &["install", "-y", "podman"],
            Self::AptGet => &["install", "-y", "podman"],
            Self::Pacman => &["-S", "--noconfirm", "--needed", "podman"],
            Self::Zypper => &["--non-interactive", "install", "podman"],
        }
    }

    fn manual_podman_command(self) -> &'static str {
        match self {
            Self::Dnf => "sudo dnf install -y podman",
            Self::AptGet => "sudo apt-get update && sudo apt-get install -y podman",
            Self::Pacman => "sudo pacman -S --needed podman",
            Self::Zypper => "sudo zypper install podman",
        }
    }
}

fn detect_linux_pkg_manager(search: &ToolSearch) -> Option<(LinuxPkgManager, PathBuf)> {
    for mgr in [
        LinuxPkgManager::Dnf,
        LinuxPkgManager::AptGet,
        LinuxPkgManager::Pacman,
        LinuxPkgManager::Zypper,
    ] {
        if let Ok(path) = search.resolve(mgr.binary_name()) {
            return Some((mgr, path));
        }
    }
    None
}

fn macos_docker_app_exists(search: &ToolSearch) -> bool {
    if search.resolve("Docker Desktop").is_ok() {
        return true;
    }
    if Path::new("/Applications/Docker.app").is_dir() {
        return true;
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .is_some_and(|home| home.join("Applications").join("Docker.app").is_dir())
}

fn official_download_url(action: TemporarySetupActionId, platform: HostPlatform) -> Option<&'static str> {
    match (action, platform) {
        (TemporarySetupActionId::OpenDockerDownload, HostPlatform::Windows) => {
            Some("https://docs.docker.com/desktop/setup/install/windows-install/")
        }
        (TemporarySetupActionId::OpenDockerDownload, HostPlatform::MacOs) => {
            Some("https://docs.docker.com/desktop/setup/install/mac-install/")
        }
        (TemporarySetupActionId::OpenDockerDownload, HostPlatform::Linux) => {
            Some("https://docs.docker.com/engine/install/")
        }
        (TemporarySetupActionId::OpenPodmanDownload, HostPlatform::Windows) => {
            Some("https://podman.io/docs/installation#windows")
        }
        (TemporarySetupActionId::OpenPodmanDownload, HostPlatform::MacOs) => {
            Some("https://podman.io/docs/installation#macos")
        }
        (TemporarySetupActionId::OpenPodmanDownload, HostPlatform::Linux) => {
            Some("https://podman.io/docs/installation#installing-on-linux")
        }
        (TemporarySetupActionId::OpenDockerLinuxDocs, _) => {
            Some("https://docs.docker.com/engine/install/linux-postinstall/")
        }
        (TemporarySetupActionId::OpenPodmanLinuxDocs, _) => {
            Some("https://github.com/containers/podman/blob/main/docs/tutorials/rootless_tutorial.md")
        }
        _ => None,
    }
}

fn build_setup_plan(
    status: &TemporarySearchStatus,
    search: &ToolSearch,
    platform: HostPlatform,
    cancel: Option<&CancellationToken>,
) -> Option<TemporarySearchSetup> {
    match status.state {
        TemporarySearchState::Ready | TemporarySearchState::NeedsImage => None,
        TemporarySearchState::MissingEngine => Some(build_missing_engine_setup(search, platform)),
        TemporarySearchState::DaemonStopped => {
            Some(build_daemon_stopped_setup(status, search, platform, cancel))
        }
        TemporarySearchState::WindowsContainerMode => {
            Some(build_windows_container_mode_setup(search, platform))
        }
        TemporarySearchState::RemoteContext => Some(build_remote_context_setup(status.engine)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PodmanMachineEntry {
    name: String,
    running: bool,
    is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PodmanActiveConnection {
    name: Option<String>,
    uri: Option<String>,
    from_env: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PodmanActiveConnectionQuery {
    Found(PodmanActiveConnection),
    NoDefaultConnection,
    QueryFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PodmanMachineInspectMeta {
    ssh_port: Option<u16>,
    socket_path: Option<String>,
    pipe_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PodmanMachinePlan {
    InitDefault,
    StartNamed {
        name: String,
        is_default_machine: bool,
    },
    OtherMachineRunning {
        target: Option<String>,
        running: Vec<String>,
    },
    TargetAlreadyRunning {
        name: String,
    },
    NoDefaultConnection {
        names: Vec<String>,
    },
    Ambiguous {
        names: Vec<String>,
        active_connection: Option<String>,
    },
    ListFailed(String),
}

fn parse_podman_machine_list(output: &str) -> Vec<PodmanMachineEntry> {
    let mut machines = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split('\t');
        let Some(raw_name) = parts.next().map(str::trim) else {
            continue;
        };
        if raw_name.is_empty() || raw_name.eq_ignore_ascii_case("name") {
            continue;
        }
        let is_default = raw_name.ends_with('*');
        let name = raw_name.trim_end_matches('*').trim();
        if name.is_empty() || name.chars().any(|c| c.is_control() || c.is_whitespace()) {
            continue;
        }
        let running = parts
            .next()
            .is_some_and(|flag| flag.trim().eq_ignore_ascii_case("true"));
        if !machines.iter().any(|m: &PodmanMachineEntry| m.name == name) {
            machines.push(PodmanMachineEntry {
                name: name.to_owned(),
                running,
                is_default,
            });
        }
    }
    machines
}

fn query_active_podman_connection(
    podman: &Path,
    cancel: Option<&CancellationToken>,
) -> PodmanActiveConnectionQuery {
    let env_host = std::env::var("CONTAINER_HOST")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let env_conn = std::env::var("CONTAINER_CONNECTION")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if let Some(host) = env_host
        && env_conn.is_none()
    {
        return PodmanActiveConnectionQuery::Found(PodmanActiveConnection {
            name: None,
            uri: Some(host),
            from_env: true,
        });
    }
    let Ok((conn_status, conn_list)) = run_raw_cli(
        podman,
        ContainerEngineKind::Podman,
        &[
            "system",
            "connection",
            "list",
            "--format",
            "{{.Name}}\t{{.URI}}\t{{.Identity}}\t{{.Default}}",
        ],
        6,
        cancel,
        true,
    ) else {
        return PodmanActiveConnectionQuery::QueryFailed;
    };
    if conn_status != Some(0) {
        return PodmanActiveConnectionQuery::QueryFailed;
    }
    for line in conn_list.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        let (name, uri, is_default) = if parts.len() >= 4 {
            (
                parts[0].trim(),
                parts[1].trim(),
                parts[3].trim().eq_ignore_ascii_case("true"),
            )
        } else if parts.len() == 3 {
            (
                parts[0].trim(),
                parts[1].trim(),
                parts[2].trim().eq_ignore_ascii_case("true"),
            )
        } else {
            continue;
        };
        let active = env_conn
            .as_deref()
            .map_or(is_default, |wanted| wanted == name);
        if active && !uri.is_empty() {
            return PodmanActiveConnectionQuery::Found(PodmanActiveConnection {
                name: (!name.is_empty()).then(|| name.to_owned()),
                uri: Some(uri.to_owned()),
                from_env: env_conn.is_some(),
            });
        }
    }
    if let Some(name) = env_conn {
        return PodmanActiveConnectionQuery::Found(PodmanActiveConnection {
            name: Some(name),
            uri: None,
            from_env: true,
        });
    }
    PodmanActiveConnectionQuery::NoDefaultConnection
}

fn inspect_podman_machine_meta(
    podman: &Path,
    machine_name: &str,
    cancel: Option<&CancellationToken>,
) -> Option<PodmanMachineInspectMeta> {
    let (code, out) = run_raw_cli(
        podman,
        ContainerEngineKind::Podman,
        &["machine", "inspect", machine_name],
        6,
        cancel,
        true,
    )
    .ok()?;
    if code != Some(0) {
        return None;
    }
    let parsed: serde_json::Value = serde_json::from_str(out.trim()).ok()?;
    let entry = parsed
        .as_array()
        .and_then(|arr| arr.first())
        .unwrap_or(&parsed);
    let ssh_port = entry
        .pointer("/SSHConfig/Port")
        .and_then(|v| v.as_u64())
        .and_then(|p| u16::try_from(p).ok())
        .filter(|&p| p != 0);
    let socket_path = entry
        .pointer("/ConnectionInfo/PodmanSocket/Path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let pipe_path = entry
        .pointer("/ConnectionInfo/PodmanPipe/Path")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if ssh_port.is_none() && socket_path.is_none() && pipe_path.is_none() {
        return None;
    }
    Some(PodmanMachineInspectMeta {
        ssh_port,
        socket_path,
        pipe_path,
    })
}

fn podman_inspect_matches_uri(meta: &PodmanMachineInspectMeta, uri: &str) -> Option<bool> {
    let trimmed = uri.trim();
    if let Ok(parsed) = reqwest::Url::parse(trimmed)
        && parsed.scheme().eq_ignore_ascii_case("ssh")
        && let Some(port) = parsed.port()
    {
        return meta.ssh_port.map(|mp| mp == port);
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("npipe://")
        || lower.starts_with("//./pipe/")
        || lower.starts_with(r"\\.\pipe\")
    {
        let norm_uri = normalize_docker_endpoint_for_compare(trimmed);
        return meta.pipe_path.as_deref().map(|pipe| {
            normalize_docker_endpoint_for_compare(pipe) == norm_uri
        });
    }
    if lower.starts_with("unix://") {
        let norm_uri = normalize_docker_endpoint_for_compare(trimmed);
        return meta.socket_path.as_deref().map(|sock| {
            let s = sock.trim();
            let norm_sock = if s.to_ascii_lowercase().starts_with("unix://") {
                s.to_ascii_lowercase()
            } else {
                format!("unix://{s}").to_ascii_lowercase()
            };
            norm_uri == norm_sock
        });
    }
    None
}

fn resolve_podman_machine_plan(
    podman: &Path,
    cancel: Option<&CancellationToken>,
) -> PodmanMachinePlan {
    let (list_code, list_out) = match run_raw_cli(
        podman,
        ContainerEngineKind::Podman,
        &["machine", "list", "--format", "{{.Name}}\t{{.Running}}"],
        15,
        cancel,
        true,
    ) {
        Ok(res) => res,
        Err(err) => return PodmanMachinePlan::ListFailed(err),
    };
    if list_code != Some(0) {
        return PodmanMachinePlan::ListFailed(sanitize_setup_output(&list_out));
    }
    let machines = parse_podman_machine_list(&list_out);
    let conn_query = query_active_podman_connection(podman, cancel);
    if machines.is_empty() {
        if let PodmanActiveConnectionQuery::Found(conn) = conn_query
            && conn.from_env
        {
            return PodmanMachinePlan::Ambiguous {
                names: Vec::new(),
                active_connection: conn.name.or(conn.uri),
            };
        }
        return PodmanMachinePlan::InitDefault;
    }

    let running_names: Vec<String> = machines
        .iter()
        .filter(|m| m.running)
        .map(|m| m.name.clone())
        .collect();

    let active_conn = match conn_query {
        PodmanActiveConnectionQuery::Found(conn) => conn,
        PodmanActiveConnectionQuery::NoDefaultConnection => {
            return PodmanMachinePlan::NoDefaultConnection {
                names: machines.into_iter().map(|m| m.name).collect(),
            };
        }
        PodmanActiveConnectionQuery::QueryFailed => {
            return PodmanMachinePlan::Ambiguous {
                names: machines.into_iter().map(|m| m.name).collect(),
                active_connection: None,
            };
        }
    };

    let mut matched: Option<&PodmanMachineEntry> = None;
    let mut uri_matches: Vec<&PodmanMachineEntry> = Vec::new();
    let mut contradicted: Vec<&str> = Vec::new();
    let mut uninspected: Vec<&PodmanMachineEntry> = Vec::new();
    if let Some(uri) = active_conn.uri.as_deref() {
        for m in &machines {
            match inspect_podman_machine_meta(podman, &m.name, cancel)
                .and_then(|meta| podman_inspect_matches_uri(&meta, uri))
            {
                Some(true) => uri_matches.push(m),
                Some(false) => contradicted.push(m.name.as_str()),
                None => uninspected.push(m),
            }
        }
        if uri_matches.len() == 1 {
            matched = Some(uri_matches[0]);
        } else if uri_matches.len() > 1 {
            return PodmanMachinePlan::Ambiguous {
                names: uri_matches.into_iter().map(|m| m.name.clone()).collect(),
                active_connection: active_conn.name.or(active_conn.uri),
            };
        } else if contradicted.len() == machines.len() {
            return PodmanMachinePlan::Ambiguous {
                names: machines.into_iter().map(|m| m.name).collect(),
                active_connection: active_conn.name.or(active_conn.uri),
            };
        }
    } else {
        uninspected.extend(machines.iter());
    }

    if matched.is_none()
        && let Some(conn_name) = active_conn.name.as_deref()
    {
        let exact: Vec<&PodmanMachineEntry> = uninspected
            .iter()
            .copied()
            .filter(|m| m.name == conn_name || format!("{}-root", m.name) == conn_name)
            .collect();
        if exact.len() == 1 {
            matched = Some(exact[0]);
        }
    }

    if matched.is_none() && machines.len() == 1 && contradicted.is_empty() {
        matched = Some(&machines[0]);
    }

    if let Some(target) = matched {
        if target.running {
            return PodmanMachinePlan::TargetAlreadyRunning {
                name: target.name.clone(),
            };
        }
        if !running_names.is_empty() {
            return PodmanMachinePlan::OtherMachineRunning {
                target: Some(target.name.clone()),
                running: running_names,
            };
        }
        return PodmanMachinePlan::StartNamed {
            is_default_machine: target.is_default || target.name == "podman-machine-default",
            name: target.name.clone(),
        };
    }

    if !running_names.is_empty() {
        return PodmanMachinePlan::OtherMachineRunning {
            target: None,
            running: running_names,
        };
    }

    PodmanMachinePlan::Ambiguous {
        names: machines.into_iter().map(|m| m.name).collect(),
        active_connection: active_conn.name.or(active_conn.uri),
    }
}

fn podman_machine_start_supports_update_connection(
    podman: &Path,
    cancel: &CancellationToken,
) -> bool {
    run_raw_cli(
        podman,
        ContainerEngineKind::Podman,
        &["machine", "start", "--help"],
        6,
        Some(cancel),
        true,
    )
    .is_ok_and(|(code, out)| code == Some(0) && out.contains("--update-connection"))
}

fn podman_plan_guidance(plan: &PodmanMachinePlan) -> Option<String> {
    match plan {
        PodmanMachinePlan::OtherMachineRunning { target, running } => {
            let active_list = running.join(", ");
            Some(if let Some(name) = target {
                format!(
                    "Podman machine \"{active_list}\" is already running while your configured connection points to stopped machine \"{name}\". Desegnos will not stop another machine or change your global default connection. Switch to \"{active_list}\" or stop it and run `podman machine start {name}`, then click Check again."
                )
            } else {
                format!(
                    "Podman machine \"{active_list}\" is already running, but your active Podman connection could not be reached. Desegnos will not stop another machine or change your global default connection. Check `podman system connection list`, then click Check again."
                )
            })
        }
        PodmanMachinePlan::TargetAlreadyRunning { name } => Some(format!(
            "Local Podman machine \"{name}\" is already running, but could not be reached. Check your local connection or restart \"{name}\" manually, then click Check again."
        )),
        PodmanMachinePlan::NoDefaultConnection { names } => {
            let list = names.join(", ");
            Some(format!(
                "Local Podman machine(s) exist ({list}), but no default Podman connection is selected. Desegnos will not change your global default connection. Run `podman system connection default <connection>` (or set CONTAINER_CONNECTION) and start the machine, then click Check again."
            ))
        }
        PodmanMachinePlan::Ambiguous {
            names,
            active_connection,
        } => {
            if names.is_empty() {
                let conn = active_connection
                    .as_deref()
                    .unwrap_or("your configured connection");
                Some(format!(
                    "No local Podman machine matches {conn}. Desegnos will not initialize a new machine or change your global connection. Check `podman system connection list` or initialize/start the intended machine manually, then click Check again."
                ))
            } else {
                let list = names.join(", ");
                Some(format!(
                    "Multiple local Podman machines exist ({list}) and none uniquely matches your active Podman connection. Desegnos will not guess which machine to start or change your global default connection. Run `podman machine start <name>` for the machine you want, then click Check again."
                ))
            }
        }
        PodmanMachinePlan::ListFailed(detail) => Some(format!(
            "Could not inspect local Podman machines{}. Check your Podman installation or start your local Podman machine manually, then click Check again.",
            if detail.is_empty() {
                String::new()
            } else {
                format!(" ({detail})")
            }
        )),
        PodmanMachinePlan::InitDefault | PodmanMachinePlan::StartNamed { .. } => None,
    }
}

fn build_missing_engine_setup(search: &ToolSearch, platform: HostPlatform) -> TemporarySearchSetup {
    match platform {
        HostPlatform::Windows => {
            let has_winget = search.resolve("winget").is_ok();
            let docker = if has_winget {
                TemporarySetupOption {
                    id: TemporarySetupActionId::InstallDockerDesktop,
                    kind: TemporarySetupActionKind::PackageInstall,
                    title: "Docker Desktop".into(),
                    action_label: "Install Docker Desktop".into(),
                    source: "Microsoft winget (Docker.DockerDesktop)".into(),
                    requirements: "Windows 10/11 with WSL 2 and hardware virtualization enabled. Uses Linux containers.".into(),
                    privilege_note: "Windows may request administrator permission and a sign-out or restart.".into(),
                    url: Some(official_download_url(TemporarySetupActionId::OpenDockerDownload, platform).unwrap().into()),
                    command_hint: None,
                    secondary_action_id: Some(TemporarySetupActionId::OpenDockerDownload),
                    secondary_action_label: Some("Official download".into()),
                    primary: true,
                    cancellable: true,
                }
            } else {
                TemporarySetupOption {
                    id: TemporarySetupActionId::OpenDockerDownload,
                    kind: TemporarySetupActionKind::OfficialDownload,
                    title: "Docker Desktop".into(),
                    action_label: "Open Docker Desktop download".into(),
                    source: "Official Docker website (docs.docker.com)".into(),
                    requirements: "Windows 10/11 with WSL 2 and hardware virtualization enabled. winget was not found on this PC.".into(),
                    privilege_note: "The official installer may request administrator permission and a sign-out or restart.".into(),
                    url: Some(official_download_url(TemporarySetupActionId::OpenDockerDownload, platform).unwrap().into()),
                    command_hint: None,
                    secondary_action_id: None,
                    secondary_action_label: None,
                    primary: true,
                    cancellable: false,
                }
            };
            let podman = if has_winget {
                TemporarySetupOption {
                    id: TemporarySetupActionId::InstallPodman,
                    kind: TemporarySetupActionKind::PackageInstall,
                    title: "Podman".into(),
                    action_label: "Install Podman".into(),
                    source: "Microsoft winget (RedHat.Podman)".into(),
                    requirements: "Windows 10/11 with WSL 2 and virtualization enabled. Requires initializing a local Linux Podman machine after install.".into(),
                    privilege_note: "Windows may request administrator permission and a restart if WSL 2 is being enabled.".into(),
                    url: Some(official_download_url(TemporarySetupActionId::OpenPodmanDownload, platform).unwrap().into()),
                    command_hint: None,
                    secondary_action_id: Some(TemporarySetupActionId::OpenPodmanDownload),
                    secondary_action_label: Some("Official download".into()),
                    primary: false,
                    cancellable: true,
                }
            } else {
                TemporarySetupOption {
                    id: TemporarySetupActionId::OpenPodmanDownload,
                    kind: TemporarySetupActionKind::OfficialDownload,
                    title: "Podman".into(),
                    action_label: "Open Podman download".into(),
                    source: "Official Podman website (podman.io)".into(),
                    requirements: "Windows 10/11 with WSL 2 and virtualization enabled. winget was not found on this PC.".into(),
                    privilege_note: "The official installer may request administrator permission and a restart.".into(),
                    url: Some(official_download_url(TemporarySetupActionId::OpenPodmanDownload, platform).unwrap().into()),
                    command_hint: None,
                    secondary_action_id: None,
                    secondary_action_label: None,
                    primary: false,
                    cancellable: false,
                }
            };
            TemporarySearchSetup {
                summary: "Install a local Linux-container engine (optional — Automatic, My SearXNG, and Firecrawl do not need one).".into(),
                options: vec![docker, podman],
                guidance: Some("Desegnos never installs software, pulls container images, or changes your saved search provider without your explicit click.".into()),
            }
        }
        HostPlatform::MacOs => {
            let has_brew = search.resolve("brew").is_ok();
            let docker = if has_brew {
                TemporarySetupOption {
                    id: TemporarySetupActionId::InstallDockerDesktop,
                    kind: TemporarySetupActionKind::PackageInstall,
                    title: "Docker Desktop".into(),
                    action_label: "Install Docker Desktop".into(),
                    source: "Homebrew Cask (docker)".into(),
                    requirements: "macOS on Apple silicon or Intel with virtualization support. Launch Docker Desktop once after installing.".into(),
                    privilege_note: "Docker Desktop may request administrator approval on first launch.".into(),
                    url: Some(official_download_url(TemporarySetupActionId::OpenDockerDownload, platform).unwrap().into()),
                    command_hint: None,
                    secondary_action_id: Some(TemporarySetupActionId::OpenDockerDownload),
                    secondary_action_label: Some("Official download".into()),
                    primary: true,
                    cancellable: true,
                }
            } else {
                TemporarySetupOption {
                    id: TemporarySetupActionId::OpenDockerDownload,
                    kind: TemporarySetupActionKind::OfficialDownload,
                    title: "Docker Desktop".into(),
                    action_label: "Open Docker Desktop download".into(),
                    source: "Official Docker website (docs.docker.com)".into(),
                    requirements: "macOS on Apple silicon or Intel. Homebrew was not found on this Mac.".into(),
                    privilege_note: "Docker Desktop may request administrator approval on first launch.".into(),
                    url: Some(official_download_url(TemporarySetupActionId::OpenDockerDownload, platform).unwrap().into()),
                    command_hint: None,
                    secondary_action_id: None,
                    secondary_action_label: None,
                    primary: true,
                    cancellable: false,
                }
            };
            let podman = if has_brew {
                TemporarySetupOption {
                    id: TemporarySetupActionId::InstallPodman,
                    kind: TemporarySetupActionKind::PackageInstall,
                    title: "Podman".into(),
                    action_label: "Install Podman".into(),
                    source: "Homebrew (podman)".into(),
                    requirements: "Installs the Podman CLI. After installing, initialize and start a local Linux Podman machine.".into(),
                    privilege_note: "Usually requires no administrator password with Homebrew.".into(),
                    url: Some(official_download_url(TemporarySetupActionId::OpenPodmanDownload, platform).unwrap().into()),
                    command_hint: None,
                    secondary_action_id: Some(TemporarySetupActionId::OpenPodmanDownload),
                    secondary_action_label: Some("Official download".into()),
                    primary: false,
                    cancellable: true,
                }
            } else {
                TemporarySetupOption {
                    id: TemporarySetupActionId::OpenPodmanDownload,
                    kind: TemporarySetupActionKind::OfficialDownload,
                    title: "Podman".into(),
                    action_label: "Open Podman download".into(),
                    source: "Official Podman website (podman.io)".into(),
                    requirements: "Homebrew was not found on this Mac. Install Podman and then start a local Linux machine.".into(),
                    privilege_note: "The official macOS installer may request administrator approval.".into(),
                    url: Some(official_download_url(TemporarySetupActionId::OpenPodmanDownload, platform).unwrap().into()),
                    command_hint: None,
                    secondary_action_id: None,
                    secondary_action_label: None,
                    primary: false,
                    cancellable: false,
                }
            };
            TemporarySearchSetup {
                summary: "Install a local Linux-container engine (optional — Automatic, My SearXNG, and Firecrawl do not need one).".into(),
                options: vec![docker, podman],
                guidance: Some("Desegnos never installs software, pulls container images, or changes your saved search provider without your explicit click.".into()),
            }
        }
        HostPlatform::Linux => {
            let pkg_mgr = detect_linux_pkg_manager(search).map(|(mgr, _)| mgr);
            let has_pkexec = search.resolve("pkexec").is_ok();
            let podman = if has_pkexec && let Some(mgr) = pkg_mgr {
                TemporarySetupOption {
                    id: TemporarySetupActionId::InstallPodman,
                    kind: TemporarySetupActionKind::PackageInstall,
                    title: "Rootless Podman".into(),
                    action_label: "Install rootless Podman".into(),
                    source: format!("System package manager ({} via pkexec)", mgr.binary_name()),
                    requirements: "Linux user namespaces for rootless containers (no background root daemon needed).".into(),
                    privilege_note: "Your desktop will prompt for administrator approval (polkit) to install podman.".into(),
                    url: Some(official_download_url(TemporarySetupActionId::OpenPodmanDownload, platform).unwrap().into()),
                    command_hint: None,
                    secondary_action_id: Some(TemporarySetupActionId::OpenPodmanDownload),
                    secondary_action_label: Some("Official instructions".into()),
                    primary: true,
                    cancellable: true,
                }
            } else {
                TemporarySetupOption {
                    id: TemporarySetupActionId::OpenPodmanDownload,
                    kind: TemporarySetupActionKind::OfficialDownload,
                    title: "Rootless Podman".into(),
                    action_label: "Open Podman Linux setup".into(),
                    source: "Official Podman Linux documentation (podman.io)".into(),
                    requirements: "Linux user namespaces for rootless containers (no background root daemon needed).".into(),
                    privilege_note: "Requires administrator privileges in a terminal via your distribution's package manager.".into(),
                    url: Some(official_download_url(TemporarySetupActionId::OpenPodmanDownload, platform).unwrap().into()),
                    command_hint: pkg_mgr.map(|m| m.manual_podman_command().to_owned()),
                    secondary_action_id: None,
                    secondary_action_label: None,
                    primary: true,
                    cancellable: false,
                }
            };
            let docker = TemporarySetupOption {
                id: TemporarySetupActionId::OpenDockerDownload,
                kind: TemporarySetupActionKind::OfficialDownload,
                title: "Local Docker Engine".into(),
                action_label: "Open Docker Linux setup".into(),
                source: "Official Docker Engine documentation (docs.docker.com)".into(),
                requirements: "Requires local Linux Docker Engine with rootless Docker or membership in the docker group.".into(),
                privilege_note: "Requires administrator setup and signing out/in if adding your user to the docker group.".into(),
                url: Some(official_download_url(TemporarySetupActionId::OpenDockerDownload, platform).unwrap().into()),
                command_hint: None,
                secondary_action_id: None,
                secondary_action_label: None,
                primary: false,
                cancellable: false,
            };
            TemporarySearchSetup {
                summary: "Install a local Linux-container engine (optional — Automatic, My SearXNG, and Firecrawl do not need one).".into(),
                options: vec![podman, docker],
                guidance: Some("Desegnos never installs software, elevates silently, pulls images, or starts unrelated daemons.".into()),
            }
        }
    }
}

fn build_daemon_stopped_setup(
    status: &TemporarySearchStatus,
    search: &ToolSearch,
    platform: HostPlatform,
    cancel: Option<&CancellationToken>,
) -> TemporarySearchSetup {
    match (status.engine, platform) {
        (Some(ContainerEngineKind::Docker), HostPlatform::Windows) => {
            if search.resolve("Docker Desktop").is_ok() {
                TemporarySearchSetup {
                    summary: "Docker is already installed. Start Docker Desktop instead of reinstalling.".into(),
                    options: vec![TemporarySetupOption {
                        id: TemporarySetupActionId::StartDockerDesktop,
                        kind: TemporarySetupActionKind::LaunchApp,
                        title: "Docker Desktop".into(),
                        action_label: "Start Docker Desktop".into(),
                        source: "Installed Docker Desktop application".into(),
                        requirements: "Starts your existing Docker Desktop so its local Linux engine becomes ready.".into(),
                        privilege_note: "Uses your installed app; no new software is downloaded or installed.".into(),
                        url: None,
                        command_hint: None,
                        secondary_action_id: None,
                        secondary_action_label: None,
                        primary: true,
                        cancellable: false,
                    }],
                    guidance: Some("After Docker Desktop finishes starting, click Check again.".into()),
                }
            } else {
                TemporarySearchSetup {
                    summary: "Docker CLI is installed, but its local engine is not running.".into(),
                    options: Vec::new(),
                    guidance: Some("Start Docker Desktop or your local Linux Docker daemon, then click Check again.".into()),
                }
            }
        }
        (Some(ContainerEngineKind::Docker), HostPlatform::MacOs) => {
            if macos_docker_app_exists(search) && search.resolve("open").is_ok() {
                TemporarySearchSetup {
                    summary: "Docker is already installed. Start Docker Desktop instead of reinstalling.".into(),
                    options: vec![TemporarySetupOption {
                        id: TemporarySetupActionId::StartDockerDesktop,
                        kind: TemporarySetupActionKind::LaunchApp,
                        title: "Docker Desktop".into(),
                        action_label: "Start Docker Desktop".into(),
                        source: "Installed Docker Desktop app".into(),
                        requirements: "Launches your existing Docker Desktop app so its local Linux engine becomes ready.".into(),
                        privilege_note: "Uses your installed app; no new software is downloaded or installed.".into(),
                        url: None,
                        command_hint: None,
                        secondary_action_id: None,
                        secondary_action_label: None,
                        primary: true,
                        cancellable: false,
                    }],
                    guidance: Some("After Docker Desktop finishes starting, click Check again.".into()),
                }
            } else {
                TemporarySearchSetup {
                    summary: "Docker CLI is installed, but its local engine is not running.".into(),
                    options: Vec::new(),
                    guidance: Some("Start Docker Desktop (or your local Linux Docker runtime), then click Check again.".into()),
                }
            }
        }
        (Some(ContainerEngineKind::Docker), HostPlatform::Linux) => TemporarySearchSetup {
            summary: "Docker is installed, but its local daemon could not be reached.".into(),
            options: vec![TemporarySetupOption {
                id: TemporarySetupActionId::OpenDockerLinuxDocs,
                kind: TemporarySetupActionKind::OfficialDownload,
                title: "Start local Docker daemon".into(),
                action_label: "Open Docker Linux setup guide".into(),
                source: "Official Docker Engine documentation (docs.docker.com)".into(),
                requirements: "Requires local Docker daemon access (rootless Docker or membership in the docker group).".into(),
                privilege_note: "Desegnos does not start system daemons automatically. Start Docker in your terminal, then click Check again.".into(),
                url: Some(official_download_url(TemporarySetupActionId::OpenDockerLinuxDocs, platform).unwrap().into()),
                command_hint: Some("systemctl --user start docker  # or: sudo systemctl start docker".into()),
                secondary_action_id: None,
                secondary_action_label: None,
                primary: false,
                cancellable: false,
            }],
            guidance: None,
        },
        (Some(ContainerEngineKind::Podman), HostPlatform::Windows | HostPlatform::MacOs) => {
            if let Ok(podman) = search.resolve("podman") {
                let plan = resolve_podman_machine_plan(&podman, cancel);
                return match plan {
                    PodmanMachinePlan::InitDefault => TemporarySearchSetup {
                        summary: "Podman is already installed. Initialize and start a local Linux machine instead of reinstalling.".into(),
                        options: vec![TemporarySetupOption {
                            id: TemporarySetupActionId::StartPodmanMachine,
                            kind: TemporarySetupActionKind::LocalSetup,
                            title: "Local Podman machine".into(),
                            action_label: "Set up & start Podman machine".into(),
                            source: "Installed Podman CLI (podman machine init && start)".into(),
                            requirements: "Uses local virtualization/WSL to initialize and start a default Linux Podman machine. Existing unrelated containers are untouched.".into(),
                            privilege_note: "First-time initialization downloads the Podman Linux VM image via Podman and may take a minute.".into(),
                            url: None,
                            command_hint: Some("podman machine init && podman machine start".into()),
                            secondary_action_id: None,
                            secondary_action_label: None,
                            primary: true,
                            cancellable: true,
                        }],
                        guidance: None,
                    },
                    PodmanMachinePlan::StartNamed {
                        name,
                        is_default_machine,
                    } => {
                        let action_label = if is_default_machine && name == "podman-machine-default" {
                            "Start Podman machine".into()
                        } else {
                            format!("Start Podman machine ({name})")
                        };
                        TemporarySearchSetup {
                            summary: format!(
                                "Podman is already installed. Start local Linux machine \"{name}\" instead of reinstalling."
                            ),
                            options: vec![TemporarySetupOption {
                                id: TemporarySetupActionId::StartPodmanMachine,
                                kind: TemporarySetupActionKind::LocalSetup,
                                title: format!("Local Podman machine ({name})"),
                                action_label,
                                source: format!("Installed Podman CLI (podman machine start {name})"),
                                requirements: format!(
                                    "Starts your existing local Podman machine \"{name}\" using local virtualization/WSL without changing your global default connection or unrelated containers."
                                ),
                                privilege_note: "Starts your existing local Podman machine without installing new software or downloading images.".into(),
                                url: None,
                                command_hint: Some(format!("podman machine start {name}")),
                                secondary_action_id: None,
                                secondary_action_label: None,
                                primary: true,
                                cancellable: true,
                            }],
                            guidance: None,
                        }
                    }
                    other => TemporarySearchSetup {
                        summary: "Podman is already installed, but its local machine could not be started automatically.".into(),
                        options: Vec::new(),
                        guidance: podman_plan_guidance(&other),
                    },
                };
            }
            let needs_init = status.message.contains("no active local Linux machine connection");
            TemporarySearchSetup {
                summary: "Podman is already installed. Set up or start its local Linux machine instead of reinstalling.".into(),
                options: vec![TemporarySetupOption {
                    id: TemporarySetupActionId::StartPodmanMachine,
                    kind: TemporarySetupActionKind::LocalSetup,
                    title: "Local Podman machine".into(),
                    action_label: if needs_init {
                        "Set up & start Podman machine".into()
                    } else {
                        "Start Podman machine".into()
                    },
                    source: "Installed Podman CLI (podman machine)".into(),
                    requirements: "Uses local virtualization/WSL to run a Linux Podman machine. Existing unrelated containers are untouched.".into(),
                    privilege_note: if needs_init {
                        "First-time initialization downloads the Podman Linux VM image via Podman and may take a minute.".into()
                    } else {
                        "Starts your existing local Podman machine without installing new software.".into()
                    },
                    url: None,
                    command_hint: Some(if needs_init {
                        "podman machine init && podman machine start".into()
                    } else {
                        "podman machine start".into()
                    }),
                    secondary_action_id: None,
                    secondary_action_label: None,
                    primary: true,
                    cancellable: true,
                }],
                guidance: None,
            }
        }
        (Some(ContainerEngineKind::Podman), HostPlatform::Linux) => TemporarySearchSetup {
            summary: "Podman is installed, but rootless Podman could not be reached.".into(),
            options: vec![TemporarySetupOption {
                id: TemporarySetupActionId::OpenPodmanLinuxDocs,
                kind: TemporarySetupActionKind::OfficialDownload,
                title: "Verify rootless Podman".into(),
                action_label: "Open rootless Podman guide".into(),
                source: "Official Podman documentation (github.com/containers/podman)".into(),
                requirements: "Requires Linux user namespaces and configured subuid/subgid ranges.".into(),
                privilege_note: "No background daemon is required for rootless Podman. After fixing your setup, click Check again.".into(),
                url: Some(official_download_url(TemporarySetupActionId::OpenPodmanLinuxDocs, platform).unwrap().into()),
                command_hint: Some("podman system migrate && podman info".into()),
                secondary_action_id: None,
                secondary_action_label: None,
                primary: false,
                cancellable: false,
            }],
            guidance: None,
        },
        (None, _) => TemporarySearchSetup {
            summary: "The local container engine is unavailable.".into(),
            options: Vec::new(),
            guidance: Some("Start your local Linux container engine and click Check again.".into()),
        },
    }
}

fn build_windows_container_mode_setup(
    search: &ToolSearch,
    platform: HostPlatform,
) -> TemporarySearchSetup {
    let mut options = Vec::new();
    if platform == HostPlatform::Windows && search.resolve("DockerCli").is_ok() {
        options.push(TemporarySetupOption {
            id: TemporarySetupActionId::SwitchDockerToLinux,
            kind: TemporarySetupActionKind::LocalSetup,
            title: "Switch Docker Desktop to Linux containers".into(),
            action_label: "Switch to Linux containers".into(),
            source: "Installed Docker Desktop CLI (DockerCli.exe -SwitchLinuxEngine)".into(),
            requirements: "Docker is already installed in Windows-container mode; SearXNG requires Linux containers.".into(),
            privilege_note: "Existing Windows containers are preserved, though switching engine mode pauses Windows-container access until you switch back.".into(),
            url: None,
            command_hint: None,
            secondary_action_id: None,
            secondary_action_label: None,
            primary: true,
            cancellable: true,
        });
    }
    TemporarySearchSetup {
        summary: "Docker is already installed, so no new installation is needed.".into(),
        options,
        guidance: Some("You can also right-click the Docker Desktop tray icon, choose Switch to Linux containers, and click Check again.".into()),
    }
}

fn build_remote_context_setup(engine: Option<ContainerEngineKind>) -> TemporarySearchSetup {
    let guidance = match engine {
        Some(ContainerEngineKind::Podman) => {
            "Temporary SearXNG only runs locally and never changes your global Podman connections or environment variables. Switch to a local Podman machine yourself (check `podman system connection list` or unset CONTAINER_HOST / CONTAINER_CONNECTION) and click Check again, or choose My SearXNG or Firecrawl."
        }
        _ => {
            "Temporary SearXNG only runs locally and never changes your global Docker context or environment variables. Switch to a local Docker context yourself (for example `docker context use desktop-linux` or `docker context use default`, or unset DOCKER_HOST / DOCKER_CONTEXT) and click Check again, or choose My SearXNG or Firecrawl."
        }
    };
    TemporarySearchSetup {
        summary: "Remote container contexts are blocked for Temporary SearXNG.".into(),
        options: Vec::new(),
        guidance: Some(guidance.into()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SetupExitClass {
    Success,
    RestartRequired,
    AlreadyRunning,
    PermissionOrCancel,
    Failed(String),
}

fn sanitize_setup_output(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len().min(256));
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for esc in chars.by_ref() {
                    if ('@'..='~').contains(&esc) {
                        break;
                    }
                }
            }
            continue;
        }
        if c.is_control() {
            if !cleaned.ends_with(' ') {
                cleaned.push(' ');
            }
        } else {
            cleaned.push(c);
        }
        if cleaned.len() >= 220 {
            break;
        }
    }
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn classify_setup_exit(
    platform: HostPlatform,
    used_pkexec: bool,
    code: Option<i32>,
    output: &str,
) -> SetupExitClass {
    let lower = output.to_ascii_lowercase();
    if code == Some(0) {
        if lower.contains("reboot required")
            || lower.contains("restart required")
            || lower.contains("restart your computer")
        {
            return SetupExitClass::RestartRequired;
        }
        return SetupExitClass::Success;
    }
    const WINGET_REBOOT_FOR_INSTALL: i32 = 0x8A15_002B_u32 as i32;
    const WINGET_REBOOT_TO_FINISH: i32 = 0x8A15_0056_u32 as i32;
    const WINGET_ALREADY_RUNNING: i32 = 0x8A15_002F_u32 as i32;
    const WIN_CANCELLED_HRESULT: i32 = 0x8007_04C7_u32 as i32;
    if matches!(
        code,
        Some(3010) | Some(1641) | Some(WINGET_REBOOT_FOR_INSTALL) | Some(WINGET_REBOOT_TO_FINISH)
    ) || lower.contains("reboot required")
        || lower.contains("restart required")
        || lower.contains("restart your computer")
    {
        return SetupExitClass::RestartRequired;
    }
    if matches!(code, Some(1618) | Some(WINGET_ALREADY_RUNNING))
        || lower.contains("another installation is already in progress")
        || lower.contains("installer is already running")
        || lower.contains("another installer is already running")
    {
        return SetupExitClass::AlreadyRunning;
    }
    let pkexec_refused = platform == HostPlatform::Linux && used_pkexec && matches!(code, Some(126) | Some(127));
    if pkexec_refused
        || matches!(code, Some(1223) | Some(1602) | Some(5) | Some(WIN_CANCELLED_HRESULT))
        || lower.contains("access is denied")
        || lower.contains("permission denied")
        || lower.contains("canceled by the user")
        || lower.contains("cancelled by user")
        || lower.contains("request dismissed")
        || lower.contains("not authorized")
    {
        return SetupExitClass::PermissionOrCancel;
    }
    SetupExitClass::Failed(sanitize_setup_output(output))
}

fn spawn_bounded_reader(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        const MAX_KEEP: usize = 8192;
        let mut buf = [0u8; 2048];
        let mut kept = Vec::new();
        loop {
            match pipe.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    kept.extend_from_slice(&buf[..n]);
                    if kept.len() > MAX_KEEP {
                        let drop_len = kept.len() - MAX_KEEP;
                        kept.drain(..drop_len);
                    }
                }
            }
        }
        String::from_utf8_lossy(&kept).into_owned()
    })
}

fn kill_setup_child(child: &mut Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let pid = child.id().to_string();
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn run_setup_command(
    binary: &Path,
    args: &[&str],
    seconds: u64,
    cancel: &CancellationToken,
    action_name: &str,
) -> Result<(Option<i32>, String), String> {
    if cancel.is_cancelled() {
        return Err(format!("{action_name} canceled."));
    }
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .env_remove("FIRECRAWL_API_KEY")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|_| format!("Could not start {action_name}."))?;
    let stdout_handle = child.stdout.take().map(spawn_bounded_reader);
    let stderr_handle = child.stderr.take().map(spawn_bounded_reader);
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = stdout_handle
                    .and_then(|h| h.join().ok())
                    .unwrap_or_default();
                let err = stderr_handle
                    .and_then(|h| h.join().ok())
                    .unwrap_or_default();
                let combined = if err.trim().is_empty() {
                    out
                } else if out.trim().is_empty() {
                    err
                } else {
                    format!("{out}\n{err}")
                };
                return Ok((status.code(), combined));
            }
            Ok(None) if Instant::now() < deadline && !cancel.is_cancelled() => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => {
                kill_setup_child(&mut child);
                let _ = stdout_handle.map(|h| h.join());
                let _ = stderr_handle.map(|h| h.join());
                return Err(if cancel.is_cancelled() {
                    format!("{action_name} canceled.")
                } else {
                    format!("{action_name} did not finish in time.")
                });
            }
        }
    }
}

pub fn run_setup_action(
    action: TemporarySetupActionId,
    cancel: &CancellationToken,
) -> Result<TemporarySetupResult, String> {
    let lease_path = default_lease_manifest_path();
    run_setup_action_with_env(
        action,
        default_tool_search,
        &lease_path,
        HostPlatform::current(),
        cancel,
        |url| {
            crate::system_open::open(url).map_err(|_| {
                "Could not open your browser. Visit the official download page manually, then click Check again.".to_owned()
            })
        },
    )
}

fn run_setup_action_with_env<S, F>(
    action: TemporarySetupActionId,
    refresh_search: S,
    lease_path: &Path,
    platform: HostPlatform,
    cancel: &CancellationToken,
    mut open_url: F,
) -> Result<TemporarySetupResult, String>
where
    S: Fn() -> ToolSearch,
    F: FnMut(&str) -> Result<(), String>,
{
    if cancel.is_cancelled() {
        return Err("Temporary SearXNG setup canceled.".into());
    }
    let search = refresh_search();
    let current = probe_status_with_search_for_platform(&search, lease_path, platform, Some(cancel));
    if cancel.is_cancelled() {
        return Err("Temporary SearXNG setup canceled.".into());
    }

    if let Some(url) = official_download_url(action, platform) {
        if matches!(
            action,
            TemporarySetupActionId::OpenDockerDownload | TemporarySetupActionId::OpenPodmanDownload
        ) && current.state != TemporarySearchState::MissingEngine
        {
            return Err("A local container engine is already installed. Use the status actions below instead of installing again.".into());
        }
        open_url(url)?;
        let refreshed_search = refresh_search();
        let refreshed =
            probe_status_with_search_for_platform(&refreshed_search, lease_path, platform, Some(cancel));
        return Ok(TemporarySetupResult {
            outcome: TemporarySetupOutcomeKind::OpenedExternal,
            message: format!(
                "Opened {url} in your browser. After finishing setup there, return here and click Check again."
            ),
            status: refreshed,
        });
    }

    match action {
        TemporarySetupActionId::InstallDockerDesktop | TemporarySetupActionId::InstallPodman => {
            if current.state != TemporarySearchState::MissingEngine {
                return Err("A local container engine is already installed. Use the status actions below instead of installing again.".into());
            }
            let engine_name = if action == TemporarySetupActionId::InstallDockerDesktop {
                "Docker Desktop"
            } else if platform == HostPlatform::Linux {
                "Rootless Podman"
            } else {
                "Podman"
            };
            let (binary, owned_args, used_pkexec): (PathBuf, Vec<String>, bool) = match (platform, action) {
                (HostPlatform::Windows, TemporarySetupActionId::InstallDockerDesktop) => {
                    let winget = search.resolve("winget").map_err(|_| {
                        "winget was not found on this PC. Use Open Docker Desktop download instead.".to_owned()
                    })?;
                    (
                        winget,
                        vec![
                            "install",
                            "--exact",
                            "--id",
                            "Docker.DockerDesktop",
                            "--source",
                            "winget",
                            "--accept-source-agreements",
                            "--accept-package-agreements",
                        ]
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                        false,
                    )
                }
                (HostPlatform::Windows, TemporarySetupActionId::InstallPodman) => {
                    let winget = search.resolve("winget").map_err(|_| {
                        "winget was not found on this PC. Use Open Podman download instead.".to_owned()
                    })?;
                    (
                        winget,
                        vec![
                            "install",
                            "--exact",
                            "--id",
                            "RedHat.Podman",
                            "--source",
                            "winget",
                            "--accept-source-agreements",
                            "--accept-package-agreements",
                        ]
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                        false,
                    )
                }
                (HostPlatform::MacOs, TemporarySetupActionId::InstallDockerDesktop) => {
                    let brew = search.resolve("brew").map_err(|_| {
                        "Homebrew was not found on this Mac. Use Open Docker Desktop download instead.".to_owned()
                    })?;
                    (
                        brew,
                        vec!["install", "--cask", "docker"]
                            .into_iter()
                            .map(str::to_owned)
                            .collect(),
                        false,
                    )
                }
                (HostPlatform::MacOs, TemporarySetupActionId::InstallPodman) => {
                    let brew = search.resolve("brew").map_err(|_| {
                        "Homebrew was not found on this Mac. Use Open Podman download instead.".to_owned()
                    })?;
                    (
                        brew,
                        vec!["install", "podman"]
                            .into_iter()
                            .map(str::to_owned)
                            .collect(),
                        false,
                    )
                }
                (HostPlatform::Linux, TemporarySetupActionId::InstallPodman) => {
                    let pkexec = search.resolve("pkexec").map_err(|_| {
                        "Graphical administrator elevation (pkexec) was not found. Use Open Podman Linux setup instead.".to_owned()
                    })?;
                    let (mgr, mgr_path) = detect_linux_pkg_manager(&search).ok_or_else(|| {
                        "No supported Linux package manager (dnf, apt-get, pacman, zypper) was found. Use Open Podman Linux setup instead.".to_owned()
                    })?;
                    let mut args = vec![mgr_path.to_string_lossy().into_owned()];
                    args.extend(mgr.podman_args().iter().map(|s| (*s).to_owned()));
                    (pkexec, args, true)
                }
                (HostPlatform::Linux, TemporarySetupActionId::InstallDockerDesktop) => {
                    return Err("Use Open Docker Linux setup to install Docker Engine on Linux.".into());
                }
                _ => unreachable!(),
            };
            let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
            let (code, output) = run_setup_command(
                &binary,
                &arg_refs,
                600,
                cancel,
                &format!("{engine_name} installation"),
            )?;
            match classify_setup_exit(platform, used_pkexec, code, &output) {
                SetupExitClass::Success => {
                    let refreshed_search = refresh_search();
                    let refreshed = probe_status_with_search_for_platform(
                        &refreshed_search,
                        lease_path,
                        platform,
                        Some(cancel),
                    );
                    let (outcome, message) = match refreshed.state {
                        TemporarySearchState::Ready => (
                            TemporarySetupOutcomeKind::Completed,
                            format!("{engine_name} is installed and ready for Temporary SearXNG."),
                        ),
                        TemporarySearchState::NeedsImage => (
                            TemporarySetupOutcomeKind::Completed,
                            format!("{engine_name} is installed and running. Click Download SearXNG image when you are ready."),
                        ),
                        TemporarySearchState::DaemonStopped => (
                            TemporarySetupOutcomeKind::Completed,
                            format!("{engine_name} is installed. Start it below (or finish any first-run setup), then click Check again."),
                        ),
                        TemporarySearchState::MissingEngine => (
                            TemporarySetupOutcomeKind::RestartRequired,
                            format!("{engine_name} installation finished, but the container engine is not available yet. Finish any installer prompts or sign out/restart if prompted, then click Check again."),
                        ),
                        _ => (
                            TemporarySetupOutcomeKind::Completed,
                            format!("{engine_name} installation finished. Review the status below and click Check again."),
                        ),
                    };
                    Ok(TemporarySetupResult {
                        outcome,
                        message,
                        status: refreshed,
                    })
                }
                SetupExitClass::RestartRequired => {
                    let refreshed_search = refresh_search();
                    let refreshed = probe_status_with_search_for_platform(
                        &refreshed_search,
                        lease_path,
                        platform,
                        Some(cancel),
                    );
                    Ok(TemporarySetupResult {
                        outcome: TemporarySetupOutcomeKind::RestartRequired,
                        message: format!(
                            "{engine_name} installation requires a restart to finish setup. Restart your computer, then return to Settings → Web Search and click Check again."
                        ),
                        status: refreshed,
                    })
                }
                SetupExitClass::AlreadyRunning => Err(
                    "Another installer is already open. Finish or close the open installer, then try again.".into(),
                ),
                SetupExitClass::PermissionOrCancel => Err(
                    "Installation was canceled or administrator permission was declined. No settings were changed.".into(),
                ),
                SetupExitClass::Failed(detail) => {
                    let detail_suffix = if detail.is_empty() {
                        String::new()
                    } else {
                        format!(" ({detail})")
                    };
                    let code_suffix = code
                        .map(|c| format!(" (exit code {c})"))
                        .unwrap_or_default();
                    Err(format!(
                        "{engine_name} installation failed{code_suffix}{detail_suffix}. You can try again or use Official download."
                    ))
                }
            }
        }
        TemporarySetupActionId::StartDockerDesktop => {
            if current.state == TemporarySearchState::RemoteContext {
                return Err("Temporary SearXNG cannot change a remote Docker context. Switch to a local context yourself and click Check again.".into());
            }
            if current.state != TemporarySearchState::DaemonStopped
                || current.engine != Some(ContainerEngineKind::Docker)
            {
                return Err("Docker Desktop only needs to be started when Docker is installed and stopped.".into());
            }
            match platform {
                HostPlatform::Windows => {
                    let exe = search.resolve("Docker Desktop").map_err(|_| {
                        "Docker Desktop executable was not found. Start Docker Desktop from the Start menu, then click Check again.".to_owned()
                    })?;
                    let mut cmd = Command::new(&exe);
                    cmd.env_remove("FIRECRAWL_API_KEY")
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    #[cfg(windows)]
                    if exe
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
                    {
                        use std::os::windows::process::CommandExt;
                        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                        cmd.creation_flags(CREATE_NO_WINDOW);
                    }
                    cmd.spawn().map_err(|_| {
                        "Could not launch Docker Desktop. Start it from the Start menu and click Check again.".to_owned()
                    })?;
                }
                HostPlatform::MacOs => {
                    if !macos_docker_app_exists(&search) {
                        return Err("Docker.app was not found. Start Docker Desktop manually and click Check again.".into());
                    }
                    let open_bin = search.resolve("open").map_err(|_| {
                        "Could not locate macOS `open`. Launch Docker Desktop from Applications and click Check again.".to_owned()
                    })?;
                    let (code, out) = run_setup_command(
                        &open_bin,
                        &["-a", "Docker"],
                        15,
                        cancel,
                        "Launching Docker Desktop",
                    )?;
                    if code != Some(0) {
                        let detail = sanitize_setup_output(&out);
                        return Err(format!(
                            "Could not launch Docker Desktop{}. Open Docker Desktop from Applications and click Check again.",
                            if detail.is_empty() { String::new() } else { format!(" ({detail})") }
                        ));
                    }
                }
                HostPlatform::Linux => {
                    return Err("Start your local Linux Docker daemon from a terminal, then click Check again.".into());
                }
            }
            let refreshed_search = refresh_search();
            let mut refreshed = probe_status_with_search_for_platform(&refreshed_search, lease_path, platform, Some(cancel));
            for _ in 0..4 {
                if cancel.is_cancelled()
                    || matches!(
                        refreshed.state,
                        TemporarySearchState::Ready
                            | TemporarySearchState::NeedsImage
                            | TemporarySearchState::WindowsContainerMode
                    )
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(350));
                let poll_search = refresh_search();
                refreshed = probe_status_with_search_for_platform(&poll_search, lease_path, platform, Some(cancel));
            }
            if cancel.is_cancelled() {
                return Err("Temporary SearXNG setup canceled.".into());
            }
            let (outcome, message) = match refreshed.state {
                TemporarySearchState::Ready => (
                    TemporarySetupOutcomeKind::Completed,
                    "Docker Desktop started and Temporary SearXNG is ready.".into(),
                ),
                TemporarySearchState::NeedsImage => (
                    TemporarySetupOutcomeKind::Completed,
                    "Docker Desktop is running. Click Download SearXNG image when you are ready.".into(),
                ),
                TemporarySearchState::WindowsContainerMode => (
                    TemporarySetupOutcomeKind::Completed,
                    "Docker Desktop started in Windows-container mode. Switch it to Linux containers below.".into(),
                ),
                _ => (
                    TemporarySetupOutcomeKind::LaunchedApp,
                    "Docker Desktop is starting. Wait for its local Linux engine to finish starting, then click Check again.".into(),
                ),
            };
            Ok(TemporarySetupResult {
                outcome,
                message,
                status: refreshed,
            })
        }
        TemporarySetupActionId::StartPodmanMachine => {
            if current.state == TemporarySearchState::RemoteContext {
                return Err("Temporary SearXNG cannot change a remote Podman connection. Switch to a local Podman machine yourself and click Check again.".into());
            }
            if current.state != TemporarySearchState::DaemonStopped
                || current.engine != Some(ContainerEngineKind::Podman)
                || platform == HostPlatform::Linux
            {
                return Err("Podman machine setup only applies when Podman is installed on Windows or macOS and its local machine is stopped.".into());
            }
            let podman = search.resolve("podman").map_err(|_| {
                "Podman executable was not found. Install Podman first, then check again.".to_owned()
            })?;
            let plan = resolve_podman_machine_plan(&podman, Some(cancel));
            match plan {
                PodmanMachinePlan::InitDefault => {
                    let (init_code, init_out) = run_setup_command(
                        &podman,
                        &["machine", "init"],
                        300,
                        cancel,
                        "Podman machine initialization",
                    )?;
                    match classify_setup_exit(platform, false, init_code, &init_out) {
                        SetupExitClass::Success => {}
                        SetupExitClass::RestartRequired => {
                            let refreshed_search = refresh_search();
                            let refreshed = probe_status_with_search_for_platform(&refreshed_search, lease_path, platform, Some(cancel));
                            return Ok(TemporarySetupResult {
                                outcome: TemporarySetupOutcomeKind::RestartRequired,
                                message: "Podman machine setup requires a restart (for example to finish enabling WSL 2). Restart your computer, then return here and click Check again.".into(),
                                status: refreshed,
                            });
                        }
                        SetupExitClass::AlreadyRunning => {
                            return Err("Another Podman machine operation is already running. Wait for it to finish, then try again.".into());
                        }
                        SetupExitClass::PermissionOrCancel => {
                            return Err("Podman machine initialization was canceled or administrator permission was declined.".into());
                        }
                        SetupExitClass::Failed(detail) => {
                            return Err(format!(
                                "Podman machine initialization failed{}. Ensure virtualization/WSL is enabled and try again.",
                                if detail.is_empty() { String::new() } else { format!(" ({detail})") }
                            ));
                        }
                    }
                    let (start_code, start_out) = run_setup_command(
                        &podman,
                        &["machine", "start"],
                        180,
                        cancel,
                        "Starting Podman machine",
                    )?;
                    match classify_setup_exit(platform, false, start_code, &start_out) {
                        SetupExitClass::Success => {}
                        SetupExitClass::RestartRequired => {
                            let refreshed_search = refresh_search();
                            let refreshed = probe_status_with_search_for_platform(&refreshed_search, lease_path, platform, Some(cancel));
                            return Ok(TemporarySetupResult {
                                outcome: TemporarySetupOutcomeKind::RestartRequired,
                                message: "Podman requires a restart before its local Linux machine can start. Restart your computer, then click Check again.".into(),
                                status: refreshed,
                            });
                        }
                        SetupExitClass::AlreadyRunning => {
                            return Err("Another Podman machine operation is already running. Wait for it to finish, then try again.".into());
                        }
                        SetupExitClass::PermissionOrCancel => {
                            return Err("Starting the Podman machine was canceled or permission was declined.".into());
                        }
                        SetupExitClass::Failed(detail) => {
                            return Err(format!(
                                "Could not start the local Podman machine{}. Check virtualization/WSL and try again.",
                                if detail.is_empty() { String::new() } else { format!(" ({detail})") }
                            ));
                        }
                    }
                }
                PodmanMachinePlan::StartNamed { name, .. } => {
                    let supports_no_update =
                        podman_machine_start_supports_update_connection(&podman, cancel);
                    let (start_code, start_out) = if supports_no_update {
                        let first = run_setup_command(
                            &podman,
                            &["machine", "start", "--update-connection=false", &name],
                            180,
                            cancel,
                            &format!("Starting Podman machine ({name})"),
                        )?;
                        if first.0 != Some(0)
                            && first
                                .1
                                .to_ascii_lowercase()
                                .contains("unknown flag")
                        {
                            run_setup_command(
                                &podman,
                                &["machine", "start", &name],
                                180,
                                cancel,
                                &format!("Starting Podman machine ({name})"),
                            )?
                        } else {
                            first
                        }
                    } else {
                        run_setup_command(
                            &podman,
                            &["machine", "start", &name],
                            180,
                            cancel,
                            &format!("Starting Podman machine ({name})"),
                        )?
                    };
                    match classify_setup_exit(platform, false, start_code, &start_out) {
                        SetupExitClass::Success => {}
                        SetupExitClass::RestartRequired => {
                            let refreshed_search = refresh_search();
                            let refreshed = probe_status_with_search_for_platform(&refreshed_search, lease_path, platform, Some(cancel));
                            return Ok(TemporarySetupResult {
                                outcome: TemporarySetupOutcomeKind::RestartRequired,
                                message: format!(
                                    "Podman requires a restart before local machine \"{name}\" can start. Restart your computer, then click Check again."
                                ),
                                status: refreshed,
                            });
                        }
                        SetupExitClass::AlreadyRunning => {
                            return Err("Another Podman machine operation is already running. Wait for it to finish, then try again.".into());
                        }
                        SetupExitClass::PermissionOrCancel => {
                            return Err(format!(
                                "Starting Podman machine \"{name}\" was canceled or permission was declined."
                            ));
                        }
                        SetupExitClass::Failed(detail) => {
                            return Err(format!(
                                "Could not start local Podman machine \"{name}\"{}. Check virtualization/WSL and try again.",
                                if detail.is_empty() { String::new() } else { format!(" ({detail})") }
                            ));
                        }
                    }
                }
                other => {
                    return Err(podman_plan_guidance(&other).unwrap_or_else(|| {
                        "Could not safely determine which local Podman machine to start. Start it manually and click Check again.".into()
                    }));
                }
            }
            let refreshed_search = refresh_search();
            let refreshed = probe_status_with_search_for_platform(&refreshed_search, lease_path, platform, Some(cancel));
            let message = match refreshed.state {
                TemporarySearchState::Ready => {
                    "Podman machine is running and Temporary SearXNG is ready.".into()
                }
                TemporarySearchState::NeedsImage => {
                    "Podman machine is running. Click Download SearXNG image when you are ready.".into()
                }
                _ => {
                    "Podman machine command finished, but the local Linux engine is not ready yet. Review the status below and click Check again.".into()
                }
            };
            Ok(TemporarySetupResult {
                outcome: TemporarySetupOutcomeKind::Completed,
                message,
                status: refreshed,
            })
        }
        TemporarySetupActionId::SwitchDockerToLinux => {
            if current.state != TemporarySearchState::WindowsContainerMode
                || current.engine != Some(ContainerEngineKind::Docker)
                || platform != HostPlatform::Windows
            {
                return Err("Switching Docker Desktop to Linux containers only applies when Docker is running in Windows-container mode on Windows.".into());
            }
            let docker_cli = search.resolve("DockerCli").map_err(|_| {
                "DockerCli.exe was not found. Right-click the Docker Desktop tray icon and select Switch to Linux containers, then click Check again.".to_owned()
            })?;
            let (code, output) = run_setup_command(
                &docker_cli,
                &["-SwitchLinuxEngine"],
                90,
                cancel,
                "Switching Docker Desktop to Linux containers",
            )?;
            match classify_setup_exit(platform, false, code, &output) {
                SetupExitClass::Success => {
                    let refreshed_search = refresh_search();
                    let refreshed = probe_status_with_search_for_platform(&refreshed_search, lease_path, platform, Some(cancel));
                    let message = match refreshed.state {
                        TemporarySearchState::Ready => {
                            "Docker Desktop switched to Linux containers and Temporary SearXNG is ready.".into()
                        }
                        TemporarySearchState::NeedsImage => {
                            "Docker Desktop switched to Linux containers. Click Download SearXNG image when you are ready.".into()
                        }
                        _ => {
                            "Docker Desktop is switching to Linux containers. Wait a moment, then click Check again.".into()
                        }
                    };
                    Ok(TemporarySetupResult {
                        outcome: TemporarySetupOutcomeKind::Completed,
                        message,
                        status: refreshed,
                    })
                }
                SetupExitClass::RestartRequired => {
                    let refreshed_search = refresh_search();
                    let refreshed = probe_status_with_search_for_platform(&refreshed_search, lease_path, platform, Some(cancel));
                    Ok(TemporarySetupResult {
                        outcome: TemporarySetupOutcomeKind::RestartRequired,
                        message: "Switching to Linux containers requires a restart. Restart Windows, then return here and click Check again.".into(),
                        status: refreshed,
                    })
                }
                SetupExitClass::AlreadyRunning => Err(
                    "Another Docker Desktop operation is already running. Wait for it to finish, then try again.".into(),
                ),
                SetupExitClass::PermissionOrCancel => Err(
                    "Switching Docker Desktop to Linux containers was canceled or permission was declined.".into(),
                ),
                SetupExitClass::Failed(detail) => Err(format!(
                    "Could not switch Docker Desktop to Linux containers{}. Right-click the Docker Desktop tray icon to switch manually, then click Check again.",
                    if detail.is_empty() { String::new() } else { format!(" ({detail})") }
                )),
            }
        }
        TemporarySetupActionId::OpenDockerDownload
        | TemporarySetupActionId::OpenPodmanDownload
        | TemporarySetupActionId::OpenDockerLinuxDocs
        | TemporarySetupActionId::OpenPodmanLinuxDocs => unreachable!(),
    }
}

pub(crate) fn probe_ready_engine(cancel: Option<&CancellationToken>) -> Option<PinnedEngine> {
    let search = default_tool_search();
    let lease_path = default_lease_manifest_path();
    reconcile_expired_leases_at(&lease_path, &search, cancel).ok()?;
    probe_lease_storage(&lease_path).ok()?;
    let (handle, status) = detect_with_search(&search, cancel).ok()?;
    (status.state == TemporarySearchState::Ready)
        .then(|| handle.map(PinnedEngine))
        .flatten()
}

pub(crate) fn start_pinned(
    engine: PinnedEngine,
    cancel: &CancellationToken,
) -> Result<Preparation, String> {
    let search = default_tool_search();
    let lease_path = default_lease_manifest_path();
    reconcile_expired_leases_at(&lease_path, &search, Some(cancel))?;
    probe_lease_storage(&lease_path)?;
    start_instance(engine.0, &lease_path, cancel)
}

pub fn pull_image(cancel: &CancellationToken) -> Result<TemporarySearchStatus, String> {
    let search = default_tool_search();
    let lease_path = default_lease_manifest_path();
    pull_image_with_search_and_lease(&search, &lease_path, cancel)
}

fn pull_image_with_search_and_lease(
    search: &ToolSearch,
    lease_path: &Path,
    cancel: &CancellationToken,
) -> Result<TemporarySearchStatus, String> {
    reconcile_expired_leases_at(lease_path, search, Some(cancel))?;
    probe_lease_storage(lease_path)?;
    let (handle, status) = detect_with_search(search, Some(cancel))?;
    match status.state {
        TemporarySearchState::Ready => return Ok(status),
        TemporarySearchState::NeedsImage => {}
        _ => return Err(status.message),
    }
    let handle = handle.ok_or_else(|| status.message.clone())?;
    let pull_args: &[&str] = match handle.kind {
        ContainerEngineKind::Podman => &["pull", "--retry=0", IMAGE],
        ContainerEngineKind::Docker => &["pull", IMAGE],
    };
    let (pulled, _) = run_engine(&handle, pull_args, 180, Some(cancel), false)?;
    if pulled != Some(0) {
        return Err(format!(
            "Could not download {IMAGE}. Check {}’s registry access and try again.",
            handle.kind.label()
        ));
    }
    probe_lease_storage(lease_path)?;
    let (_, refreshed) = detect_with_search(search, Some(cancel))?;
    if refreshed.state != TemporarySearchState::Ready {
        return Err(refreshed.message);
    }
    Ok(refreshed)
}

pub fn prepare(download: bool, cancel: &CancellationToken) -> Result<Preparation, String> {
    let search = default_tool_search();
    let lease_path = default_lease_manifest_path();
    prepare_with_search_and_lease(&search, &lease_path, download, cancel)
}

fn prepare_with_search_and_lease(
    search: &ToolSearch,
    lease_path: &Path,
    download: bool,
    cancel: &CancellationToken,
) -> Result<Preparation, String> {
    if cancel.is_cancelled() {
        return Err("Search canceled.".into());
    }
    reconcile_expired_leases_at(lease_path, search, Some(cancel))?;
    probe_lease_storage(lease_path)?;
    let (handle, status) = detect_with_search(search, Some(cancel))?;
    match status.state {
        TemporarySearchState::Ready => {}
        TemporarySearchState::NeedsImage if !download => {
            return Ok(Preparation::NeedsImage);
        }
        TemporarySearchState::NeedsImage => {
            let handle = handle
                .as_ref()
                .ok_or_else(|| status.message.clone())?;
            let pull_args: &[&str] = match handle.kind {
                ContainerEngineKind::Podman => &["pull", "--retry=0", IMAGE],
                ContainerEngineKind::Docker => &["pull", IMAGE],
            };
            let (pulled, _) = run_engine(handle, pull_args, 180, Some(cancel), false)?;
            if pulled != Some(0) {
                return Err(format!(
                    "Could not download {IMAGE}. Check {}’s registry access.",
                    handle.kind.label()
                ));
            }
        }
        _ => return Err(status.message),
    }
    let engine = handle.ok_or_else(|| status.message.clone())?;
    start_instance(engine, lease_path, cancel)
}

fn start_instance(
    engine: EngineHandle,
    lease_path: &Path,
    cancel: &CancellationToken,
) -> Result<Preparation, String> {
    start_instance_with_timeout(engine, lease_path, container_timeout_secs(), cancel)
}

fn start_instance_with_timeout(
    engine: EngineHandle,
    lease_path: &Path,
    timeout_secs: u64,
    cancel: &CancellationToken,
) -> Result<Preparation, String> {
    let timeout_str = timeout_secs.to_string();
    let name = format!("{OWNED_NAME_PREFIX}{}", uuid::Uuid::new_v4().simple());
    let owner_token = uuid::Uuid::new_v4().simple().to_string();
    probe_lease_storage(lease_path)?;
    let config = ConfigDirectory::create(&name, &owner_token)?;
    let expires_at_unix_secs = unix_now_secs().saturating_add(timeout_secs).saturating_add(1);
    let config_dir_path = config.path().to_path_buf();
    record_lease(
        lease_path,
        LeaseRecord {
            name: name.clone(),
            owner_token: owner_token.clone(),
            container_id: None,
            state: LeaseState::Pending,
            owner_pid: std::process::id(),
            engine: engine.clone(),
            config_dir: config_dir_path.clone(),
            expires_at_unix_secs,
        },
    )?;
    let watchdog = match Watchdog::spawn(&engine, &name, &owner_token, &config_dir_path, timeout_secs) {
        Ok(wd) => wd,
        Err(err) => {
            let _ = clear_lease(lease_path, &name);
            return Err(err);
        }
    };
    let settings_file = config_dir_path.join("settings.yml");
    let mut container = Container {
        engine: engine.clone(),
        name,
        owner_token: owner_token.clone(),
        container_id: None,
        state: LeaseState::Pending,
        startup_uncertain: true,
        timeout_secs,
        expires_at_unix_secs,
        lease_path: lease_path.to_path_buf(),
        watchdog,
        config: Some(config),
    };
    let mount = if engine.is_linux_local_podman() {
        format!("{}:{SETTINGS_PATH}:ro,Z", settings_file.display())
    } else {
        let host_path = settings_file.to_string_lossy().replace('\\', "/");
        format!("{host_path}:{SETTINGS_PATH}:ro")
    };
    let settings_env = format!("SEARXNG_SETTINGS_PATH={SETTINGS_PATH}");
    let owner_label = format!("{OWNER_LABEL_KEY}=1");
    let token_label = format!("{OWNER_TOKEN_LABEL_KEY}={owner_token}");

    let mut create_args: Vec<&str> = vec!["create", "--rm", "--pull=never"];
    if matches!(engine.kind, ContainerEngineKind::Podman) {
        create_args.push("--timeout");
        create_args.push(&timeout_str);
    }
    create_args.extend_from_slice(&[
        "--stop-timeout",
        "2",
        "--label",
        &owner_label,
        "--label",
        &token_label,
        "--name",
        &container.name,
        "--publish",
        "127.0.0.1::8080",
        "--security-opt=no-new-privileges",
        "--env",
        &settings_env,
        "--env",
        "FORCE_OWNERSHIP=false",
        "--volume",
        &mount,
        "--entrypoint",
        "/bin/sh",
        IMAGE,
        "-c",
        CONTAINER_LIFETIME_WRAPPER,
        "_",
        &timeout_str,
    ]);

    let (created_status, create_out) = match run_engine(&engine, &create_args, 15, Some(cancel), true) {
        Ok(res) => res,
        Err(err) => {
            return Err(err);
        }
    };
    if created_status != Some(0) {
        container.startup_uncertain = false;
        return Err(format!(
            "{} could not create the temporary SearXNG instance.",
            engine.kind.label()
        ));
    }
    let cid = create_out
        .lines()
        .map(str::trim)
        .find(|line| is_valid_container_id(line))
        .map(str::to_owned)
        .or_else(|| {
            match verify_owned_container_on_engine(
                &engine,
                &container.name,
                &container.owner_token,
                None,
                Some(cancel),
            ) {
                OwnershipCheck::Owned(id) => Some(id),
                _ => None,
            }
        });
    let Some(cid) = cid else {
        return Err(format!(
            "{} did not report a verifiable temporary SearXNG container ID.",
            engine.kind.label()
        ));
    };
    container.container_id = Some(cid.clone());
    container.startup_uncertain = false;
    container.persist_state(LeaseState::Created)?;
    container.state = LeaseState::Created;
    if let Some(cfg) = &container.config {
        let _ = fs::write(cfg.path().join(CREATED_MARKER), &cid);
    }

    let (started, _) = run_engine(&engine, &["start", &cid], 15, Some(cancel), true)?;
    if started != Some(0) {
        return Err(format!(
            "{} could not start the temporary SearXNG instance.",
            engine.kind.label()
        ));
    }
    let (status, port_output) =
        run_engine(&engine, &["port", &cid, "8080/tcp"], 5, Some(cancel), true)?;
    let address = port_output
        .lines()
        .find_map(|line| {
            line.trim()
                .parse::<std::net::SocketAddr>()
                .ok()
                .filter(|addr| addr.ip() == std::net::Ipv4Addr::LOCALHOST && addr.port() != 0)
        })
        .filter(|_| status == Some(0))
        .map(|addr| format!("http://{addr}/"))
        .ok_or("Could not find the temporary instance’s loopback port.")?;
    Ok(Preparation::Ready(Instance {
        container,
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

fn run_raw_cli(
    binary: &Path,
    kind: ContainerEngineKind,
    args: &[&str],
    seconds: u64,
    cancel: Option<&CancellationToken>,
    capture: bool,
) -> Result<(Option<i32>, String), String> {
    run_cli_with_env(binary, kind, None, args, seconds, cancel, capture)
}

fn run_engine(
    engine: &EngineHandle,
    args: &[&str],
    seconds: u64,
    cancel: Option<&CancellationToken>,
    capture: bool,
) -> Result<(Option<i32>, String), String> {
    run_cli_with_env(
        &engine.binary,
        engine.kind,
        Some(&engine.pinned),
        args,
        seconds,
        cancel,
        capture,
    )
}

fn run_cli_with_env(
    binary: &Path,
    kind: ContainerEngineKind,
    pinned: Option<&PinnedEndpoint>,
    args: &[&str],
    seconds: u64,
    cancel: Option<&CancellationToken>,
    capture: bool,
) -> Result<(Option<i32>, String), String> {
    if cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err("Search canceled.".into());
    }
    let mut cmd = Command::new(binary);
    if let Some(pinned) = pinned {
        if matches!(pinned, PinnedEndpoint::LinuxLocalPodman) {
            cmd.arg("--remote=false");
        }
        apply_pinned_env(&mut cmd, pinned);
    }
    cmd.args(args)
        .env_remove("FIRECRAWL_API_KEY")
        .stdin(Stdio::null())
        .stderr(if capture { Stdio::piped() } else { Stdio::null() })
        .stdout(if capture { Stdio::piped() } else { Stdio::null() });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|_| format!("Could not run {}.", kind.label()))?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut out = String::new();
                if let Some(stdout) = child.stdout.take() {
                    let _ = stdout.take(4096).read_to_string(&mut out);
                }
                if out.trim().is_empty()
                    && let Some(stderr) = child.stderr.take()
                {
                    let _ = stderr.take(4096).read_to_string(&mut out);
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
                    "The container engine did not finish in time."
                }
                .into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ConfigDirectory, ContainerEngineKind, IMAGE, LeaseState, Preparation, TemporarySearchState,
        detect_with_search, is_container_absent_output, is_local_docker_host, is_local_podman_uri,
        prepare_with_search_and_lease, probe_status_with_search, pull_image_with_search_and_lease,
    };
    use desegnos_ai::CancellationToken;
    use desegnos_storage::system_tools::ToolSearch;
    use std::{fs, path::PathBuf};

    struct FakeEngineSpec {
        name: &'static str,
        context_exit: i32,
        context_out: &'static str,
        info_exit: i32,
        info_out: &'static str,
        image_cached: bool,
        pull_exit: i32,
        run_exit: i32,
        port_out: &'static str,
        rm_fail_times: usize,
    }

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "desegnos-test-{tag}-{}",
                uuid::Uuid::new_v4().simple()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn register_fake_container(
        dir: &TestDir,
        engine: &str,
        name: &str,
        cid: &str,
        label_line: &str,
    ) {
        let tok_dir = dir.0.join(format!("{engine}-tokens"));
        fs::create_dir_all(&tok_dir).unwrap();
        let content = format!("{label_line}\n");
        fs::write(tok_dir.join(format!("{name}.txt")), &content).unwrap();
        if !cid.is_empty() {
            fs::write(tok_dir.join(format!("{cid}.txt")), &content).unwrap();
        }
    }

    fn install_fake_engine(dir: &TestDir, spec: &FakeEngineSpec) -> (ToolSearch, PathBuf) {
        let log = dir.0.join(format!("{}-calls.log", spec.name));
        let marker = dir.0.join(format!("{}-pulled", spec.name));
        let rm_count = dir.0.join(format!("{}-rm-count", spec.name));
        let tok_dir = dir.0.join(format!("{}-tokens", spec.name));
        fs::create_dir_all(&tok_dir).unwrap();
        #[cfg(windows)]
        let binary = {
            let path = dir.0.join(format!("{}.cmd", spec.name));
            let script = format!(
                r#"@echo off
setlocal enabledelayedexpansion
set "LOG={log}"
set "MARKER={marker}"
set "RMCOUNT={rm_count}"
set "TOKDIR={tok_dir}"
echo [%DOCKER_HOST%,%CONTAINER_HOST%,%CONTAINER_CONNECTION%] %*>>"!LOG!"
set "A1=%~1"
if "!A1!"=="--remote=false" (
  shift
  set "A1=%~1"
)
if "!A1!"=="context" (
  echo {ctx}
  exit /b {ctx_exit}
)
if "!A1!"=="system" (
  echo {ctx}
  exit /b {ctx_exit}
)
if "!A1!"=="info" (
  echo {info}
  exit /b {info_exit}
)
if "!A1!"=="image" (
  if "{cached}"=="1" exit /b 0
  if exist "!MARKER!" exit /b 0
  exit /b 1
)
if "!A1!"=="pull" (
  if "{pull_exit}"=="0" echo pulled>"!MARKER!"
  exit /b {pull_exit}
)
if "!A1!"=="create" goto :do_create
if "!A1!"=="run" goto :do_create
if "!A1!"=="start" exit /b 0
if "!A1!"=="inspect" goto :do_inspect
if "!A1!"=="port" (
  echo {port}
  exit /b 0
)
if "!A1!"=="rm" goto :do_rm
exit /b 99
:do_create
set "RNAME="
set "RTOK="
:parse_run
if "%~1"=="" goto :finish_run
set "CUR=%~1"
if "!CUR!"=="--name" (
  set "RNAME=%~2"
  shift
) else if "!CUR!"=="desegnos.owner-token" (
  set "RTOK=%~2"
  shift
) else if "!CUR:~0,21!"=="desegnos.owner-token=" (
  set "RTOK=!CUR:~21!"
)
shift
goto :parse_run
:finish_run
if not "!RNAME!"=="" if not "!RTOK!"=="" (
  set "RCID=a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4!RTOK!"
  >"!TOKDIR!\!RNAME!.txt" echo 1	!RTOK!	!RCID!
  >"!TOKDIR!\!RCID!.txt" echo 1	!RTOK!	!RCID!
  if "{run_exit}"=="0" echo !RCID!
)
exit /b {run_exit}
:do_inspect
:find_insp_target
if "%~2"=="" goto :got_insp_target
shift
goto :find_insp_target
:got_insp_target
set "TARGET=%~1"
if exist "!TOKDIR!\!TARGET!.txt" (
  type "!TOKDIR!\!TARGET!.txt"
  exit /b 0
)
>&2 echo Error: No such object: !TARGET!
exit /b 1
:do_rm
set /a N=0
if exist "!RMCOUNT!" set /p N=<"!RMCOUNT!"
set /a N=N+1
>"!RMCOUNT!" echo !N!
if !N! LEQ {rm_fail_times} (
  >&2 echo transient rm failure
  exit /b 1
)
exit /b 0
"#,
                log = log.display(),
                marker = marker.display(),
                rm_count = rm_count.display(),
                tok_dir = tok_dir.display(),
                ctx = spec.context_out,
                ctx_exit = spec.context_exit,
                info = spec.info_out,
                info_exit = spec.info_exit,
                cached = if spec.image_cached { "1" } else { "0" },
                pull_exit = spec.pull_exit,
                run_exit = spec.run_exit,
                port = spec.port_out,
                rm_fail_times = spec.rm_fail_times,
            );
            fs::write(&path, script.replace('\n', "\r\n")).unwrap();
            path
        };
        #[cfg(unix)]
        let binary = {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.0.join(spec.name);
            let script = format!(
                r#"#!/bin/sh
LOG='{log}'
MARKER='{marker}'
RMCOUNT='{rm_count}'
TOKDIR='{tok_dir}'
printf '[%s,%s,%s] %s\n' "$DOCKER_HOST" "$CONTAINER_HOST" "$CONTAINER_CONNECTION" "$*" >> "$LOG"
if [ "$1" = "--remote=false" ]; then shift; fi
case "$1" in
context) printf '%s\n' '{ctx}'; exit {ctx_exit} ;;
system) printf '%s\n' '{ctx}'; exit {ctx_exit} ;;
info) printf '%s\n' '{info}'; exit {info_exit} ;;
image)
  if [ "{cached}" = "1" ] || [ -f "$MARKER" ]; then exit 0; fi
  exit 1
  ;;
pull)
  if [ "{pull_exit}" = "0" ]; then touch "$MARKER"; fi
  exit {pull_exit}
  ;;
create|run)
  rname=""; rtok=""
  shift
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --name) rname="$2"; shift 2 ;;
      --label)
        case "$2" in
          desegnos.owner-token=*) rtok="${{2#desegnos.owner-token=}}" ;;
        esac
        shift 2
        ;;
      *) shift ;;
    esac
  done
  if [ -n "$rname" ] && [ -n "$rtok" ]; then
    rcid="a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4$rtok"
    printf '1\t%s\t%s\n' "$rtok" "$rcid" > "$TOKDIR/$rname.txt"
    printf '1\t%s\t%s\n' "$rtok" "$rcid" > "$TOKDIR/$rcid.txt"
    if [ "{run_exit}" = "0" ]; then printf '%s\n' "$rcid"; fi
  fi
  exit {run_exit}
  ;;
start) exit 0 ;;
inspect)
  target=""
  for arg in "$@"; do target="$arg"; done
  if [ -f "$TOKDIR/$target.txt" ]; then
    cat "$TOKDIR/$target.txt"
    exit 0
  fi
  echo "Error: No such object: $target" >&2
  exit 1
  ;;
port) printf '%s\n' '{port}'; exit 0 ;;
rm)
  n=0
  if [ -f "$RMCOUNT" ]; then n=$(cat "$RMCOUNT"); fi
  n=$((n + 1))
  printf '%s' "$n" > "$RMCOUNT"
  if [ "$n" -le {rm_fail_times} ]; then echo "transient rm failure" >&2; exit 1; fi
  exit 0
  ;;
*) exit 99 ;;
esac
"#,
                log = log.display(),
                marker = marker.display(),
                rm_count = rm_count.display(),
                tok_dir = tok_dir.display(),
                ctx = spec.context_out,
                ctx_exit = spec.context_exit,
                info = spec.info_out,
                info_exit = spec.info_exit,
                cached = if spec.image_cached { "1" } else { "0" },
                pull_exit = spec.pull_exit,
                run_exit = spec.run_exit,
                port = spec.port_out,
                rm_fail_times = spec.rm_fail_times,
            );
            fs::write(&path, script).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            path
        };
        let _ = binary;
        (ToolSearch::from_directories([dir.0.clone()]), log)
    }

    #[test]
    fn host_uri_classification_rejects_remote_endpoints() {
        assert!(!is_local_docker_host(""));
        assert!(is_local_docker_host("unix:///var/run/docker.sock"));
        assert!(!is_local_docker_host("unix://remote-host/var/run/docker.sock"));
        assert!(!is_local_docker_host("unix:///var/run/../docker.sock"));
        assert!(is_local_docker_host("npipe:////./pipe/docker_engine"));
        assert!(is_local_docker_host("npipe://./pipe/docker_engine"));
        assert!(is_local_docker_host("//./pipe/dockerDesktopLinuxEngine"));
        assert!(is_local_docker_host(r"\\.\pipe\dockerDesktopLinuxEngine"));
        assert!(!is_local_docker_host("npipe:////remote-host/pipe/docker_engine"));
        assert!(!is_local_docker_host("npipe:////127.0.0.1/pipe/docker_engine"));
        assert!(!is_local_docker_host("npipe:////localhost/pipe/docker_engine"));
        assert!(!is_local_docker_host(r"\\remote-host\pipe\docker_engine"));
        assert!(!is_local_docker_host("npipe:////./pipe/"));
        assert!(!is_local_docker_host("ssh://user@build-server"));
        assert!(!is_local_docker_host("tcp://192.168.1.50:2376"));

        assert!(!is_local_podman_uri(""));
        assert!(is_local_podman_uri("unix:///run/user/1000/podman/podman.sock"));
        assert!(is_local_podman_uri("npipe:////./pipe/podman-machine-default"));
        assert!(!is_local_podman_uri("npipe:////remote-host/pipe/podman-machine-default"));
        assert!(is_local_podman_uri("ssh://core@127.0.0.1:54321/run/user/501/podman/podman.sock"));
        assert!(is_local_podman_uri("ssh://core@localhost:54321/run/user/501/podman/podman.sock"));
        assert!(!is_local_podman_uri("ssh://core@127.0.0.1/run/user/501/podman/podman.sock"));
        assert!(!is_local_podman_uri("ssh://core@10.0.0.8:22/run/podman/podman.sock"));
        assert!(!is_local_podman_uri("tcp://remote.example:2375"));
    }

    #[test]
    fn distinguishes_missing_stopped_windows_mode_remote_needs_image_and_ready() {
        let empty_dir = TestDir::new("empty");
        let (_, missing) =
            detect_with_search(&ToolSearch::from_directories([empty_dir.0.clone()]), None).unwrap();
        assert_eq!(missing.state, TemporarySearchState::MissingEngine);
        assert_eq!(missing.engine, None);

        let dir = TestDir::new("stopped");
        let (search, _) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine",
                info_exit: 1,
                info_out: "cannot connect to docker daemon",
                image_cached: false,
                pull_exit: 1,
                run_exit: 1,
                port_out: "",
                rm_fail_times: 0,
            },
        );
        let (_, stopped) = detect_with_search(&search, None).unwrap();
        assert_eq!(stopped.state, TemporarySearchState::DaemonStopped);
        assert_eq!(stopped.engine, Some(ContainerEngineKind::Docker));

        let dir = TestDir::new("winmode");
        let (search, _) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "default\tnpipe:////./pipe/docker_engine",
                info_exit: 0,
                info_out: "windows",
                image_cached: false,
                pull_exit: 1,
                run_exit: 1,
                port_out: "",
                rm_fail_times: 0,
            },
        );
        let (_, win_mode) = detect_with_search(&search, None).unwrap();
        assert_eq!(win_mode.state, TemporarySearchState::WindowsContainerMode);
        assert!(win_mode.message.contains("Linux containers"));

        let dir = TestDir::new("remote");
        let (search, _) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "prod-ssh\tssh://ops@10.20.30.40",
                info_exit: 0,
                info_out: "linux",
                image_cached: true,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:40001",
                rm_fail_times: 0,
            },
        );
        let (_, remote) = detect_with_search(&search, None).unwrap();
        assert_eq!(remote.state, TemporarySearchState::RemoteContext);
        assert!(remote.message.contains("prod-ssh"));

        let dir = TestDir::new("ctx-fail");
        let (search, _) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 19,
                context_out: "",
                info_exit: 0,
                info_out: "linux",
                image_cached: true,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:40002",
                rm_fail_times: 0,
            },
        );
        let (_, unproven) = detect_with_search(&search, None).unwrap();
        assert_eq!(unproven.state, TemporarySearchState::RemoteContext);
        assert!(!unproven.is_ready(), "unverified context must never report Ready");

        let (search_dual, _) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "podman",
                context_exit: 0,
                context_out: "podman-machine-default\tssh://core@127.0.0.1:54321/run/podman.sock\ttrue",
                info_exit: 0,
                info_out: if cfg!(target_os = "linux") { "true" } else { "linux" },
                image_cached: true,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:40003",
                rm_fail_times: 0,
            },
        );
        let (_, secondary) = detect_with_search(&search_dual, None).unwrap();
        assert_eq!(secondary.state, TemporarySearchState::Ready);
        assert_eq!(secondary.engine, Some(ContainerEngineKind::Podman));
    }

    #[test]
    fn uncached_never_auto_pulls_and_opt_in_pull_transitions_to_ready() {
        let dir = TestDir::new("optin");
        let lease_path = dir.0.join("leases.json");
        let (search, log) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine",
                info_exit: 0,
                info_out: "linux",
                image_cached: false,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:39999",
                rm_fail_times: 0,
            },
        );
        let cancel = CancellationToken::new();
        let prep = prepare_with_search_and_lease(&search, &lease_path, false, &cancel).unwrap();
        assert!(matches!(prep, Preparation::NeedsImage));
        let calls_before = fs::read_to_string(&log).unwrap();
        assert!(!calls_before.contains("pull "), "must never auto-pull: {calls_before}");

        let status = pull_image_with_search_and_lease(&search, &lease_path, &cancel).unwrap();
        assert_eq!(status.state, TemporarySearchState::Ready);
        assert!(status.image_cached);
        let calls_after = fs::read_to_string(&log).unwrap();
        assert!(calls_after.contains(&format!("pull {IMAGE}")), "{calls_after}");

        let Preparation::Ready(instance) =
            prepare_with_search_and_lease(&search, &lease_path, false, &cancel).unwrap()
        else {
            panic!("expected ready instance after pull")
        };
        assert_eq!(instance.address, "http://127.0.0.1:39999/");
        let cid = instance.container.container_id.clone().expect("must record immutable container ID");
        let config_dir = instance.container.config.as_ref().unwrap().path().to_path_buf();
        let settings = fs::read_to_string(config_dir.join("settings.yml")).unwrap();
        assert!(settings.contains("formats: [html, json]"));
        instance.finish().unwrap();
        let calls_final = fs::read_to_string(&log).unwrap();
        assert!(calls_final.contains("create --rm") && calls_final.contains("--pull=never"), "{calls_final}");
        assert!(calls_final.contains(&format!("start {cid}")), "{calls_final}");
        assert!(calls_final.contains("--publish 127.0.0.1::8080"), "{calls_final}");
        assert!(calls_final.contains("--entrypoint /bin/sh"), "create must install container-side lifetime wrapper: {calls_final}");
        assert!(calls_final.contains("desegnos.owner-token"), "{calls_final}");
        assert!(calls_final.contains("inspect --type container"), "{calls_final}");
        assert!(calls_final.contains(&format!("rm --force {cid}")), "rm must target immutable ID: {calls_final}");
        assert!(!config_dir.exists());
    }

    #[test]
    fn failed_start_cleans_owned_container_and_canceled_does_not_run() {
        let dir = TestDir::new("failstart");
        let lease_path = dir.0.join("leases.json");
        let (search, log) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine",
                info_exit: 0,
                info_out: "linux",
                image_cached: true,
                pull_exit: 0,
                run_exit: 125,
                port_out: "",
                rm_fail_times: 0,
            },
        );
        let cancel = CancellationToken::new();
        assert!(prepare_with_search_and_lease(&search, &lease_path, false, &cancel).is_err());
        let calls = fs::read_to_string(&log).unwrap();
        assert!(calls.contains("rm --force a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4"), "failed create must clean created container by immutable ID: {calls}");

        let cancel2 = CancellationToken::new();
        cancel2.cancel();
        let before_len = calls.len();
        assert!(prepare_with_search_and_lease(&search, &lease_path, false, &cancel2).is_err());
        let after_len = fs::read_to_string(&log).unwrap().len();
        assert_eq!(before_len, after_len, "canceled search must not invoke engine");
    }

    #[test]
    fn watchdog_removes_owned_container_by_immutable_id_and_config_after_abrupt_exit() {
        let dir = TestDir::new("watchdog");
        let (search, log) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine",
                info_exit: 0,
                info_out: "linux",
                image_cached: true,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:41111",
                rm_fail_times: 0,
            },
        );
        let owned_name = format!("desegnos-search-{}", uuid::Uuid::new_v4().simple());
        let owner_token = uuid::Uuid::new_v4().simple().to_string();
        let owned_cid = format!("deadbeefcafebabe0011223344556677{owner_token}");
        register_fake_container(
            &dir,
            "docker",
            &owned_name,
            &owned_cid,
            &format!("1\t{owner_token}\t{owned_cid}"),
        );
        let mut owned_cfg = ConfigDirectory::create(&owned_name, &owner_token).unwrap();
        let owned_cfg_path = owned_cfg.path().to_path_buf();
        owned_cfg.detach();
        drop(owned_cfg);

        let engine = super::EngineHandle {
            kind: ContainerEngineKind::Docker,
            binary: search.resolve("docker").unwrap(),
            pinned: super::PinnedEndpoint::DockerHost(
                "npipe:////./pipe/dockerDesktopLinuxEngine".into(),
            ),
        };
        let mut watchdog =
            super::Watchdog::spawn(&engine, &owned_name, &owner_token, &owned_cfg_path, 2).unwrap();
        watchdog.detach();
        drop(watchdog);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut cleaned = false;
        while std::time::Instant::now() < deadline {
            let calls = fs::read_to_string(&log).unwrap_or_default();
            if calls.contains(&format!("rm --force {owned_cid}")) && !owned_cfg_path.exists() {
                cleaned = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        assert!(
            cleaned,
            "watchdog did not remove owned container by immutable ID via pinned DOCKER_HOST within bound; log={:?}, cfg_exists={}",
            fs::read_to_string(&log),
            owned_cfg_path.exists()
        );
    }

    #[test]
    fn failed_rm_keeps_watchdog_armed_and_retries_cleanup_within_bound() {
        let dir = TestDir::new("rmfail");
        let (search, log) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine",
                info_exit: 0,
                info_out: "linux",
                image_cached: true,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:41112",
                rm_fail_times: 2,
            },
        );
        let engine = super::EngineHandle {
            kind: ContainerEngineKind::Docker,
            binary: search.resolve("docker").unwrap(),
            pinned: super::PinnedEndpoint::DockerHost(
                "npipe:////./pipe/dockerDesktopLinuxEngine".into(),
            ),
        };
        let owned_name = format!("desegnos-search-{}", uuid::Uuid::new_v4().simple());
        let owner_token = uuid::Uuid::new_v4().simple().to_string();
        let owned_cid = format!("feedfacecafebabe0011223344556677{owner_token}");
        register_fake_container(
            &dir,
            "docker",
            &owned_name,
            &owned_cid,
            &format!("1\t{owner_token}\t{owned_cid}"),
        );
        let config = ConfigDirectory::create(&owned_name, &owner_token).unwrap();
        let config_path = config.path().to_path_buf();
        let lease_path = dir.0.join("leases.json");
        let watchdog =
            super::Watchdog::spawn(&engine, &owned_name, &owner_token, &config_path, 2).unwrap();
        let instance = super::Instance {
            container: super::Container {
                engine,
                name: owned_name.clone(),
                owner_token,
                container_id: Some(owned_cid.clone()),
                state: LeaseState::Created,
                startup_uncertain: false,
                timeout_secs: 2,
                expires_at_unix_secs: super::unix_now_secs() + 2,
                lease_path,
                watchdog,
                config: Some(config),
            },
            address: "http://127.0.0.1:41112/".into(),
        };
        assert!(instance.finish().is_err());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut rm_calls = 0usize;
        while std::time::Instant::now() < deadline {
            let calls = fs::read_to_string(&log).unwrap_or_default();
            rm_calls = calls
                .lines()
                .filter(|line| line.contains(&format!("rm --force {owned_cid}")))
                .count();
            if rm_calls >= 3 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        assert!(
            rm_calls >= 3,
            "watchdog was disarmed or failed to retry after failed rm; rm_calls={rm_calls}, log={:?}",
            fs::read_to_string(&log)
        );
    }

    #[test]
    fn remote_unc_named_pipe_is_rejected_and_durable_lease_reconciles_owned_only() {
        let dir = TestDir::new("unc");
        let (search, _) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "corp-win\tnpipe:////remote-host/pipe/docker_engine",
                info_exit: 0,
                info_out: "linux",
                image_cached: true,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:41113",
                rm_fail_times: 0,
            },
        );
        let (_, status) = detect_with_search(&search, None).unwrap();
        assert_eq!(status.state, TemporarySearchState::RemoteContext);
        assert!(!status.is_ready(), "remote UNC named pipe must never report Ready");

        let dir2 = TestDir::new("reconcile");
        let (search2, log2) = install_fake_engine(
            &dir2,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine",
                info_exit: 0,
                info_out: "linux",
                image_cached: true,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:41114",
                rm_fail_times: 0,
            },
        );
        let engine = super::EngineHandle {
            kind: ContainerEngineKind::Docker,
            binary: search2.resolve("docker").unwrap(),
            pinned: super::PinnedEndpoint::DockerHost(
                "npipe:////./pipe/dockerDesktopLinuxEngine".into(),
            ),
        };
        let owned_name = format!("desegnos-search-{}", uuid::Uuid::new_v4().simple());
        let owned_token = uuid::Uuid::new_v4().simple().to_string();
        let owned_cid = format!("abcdef0123456789abcdef0123456789{owned_token}");
        register_fake_container(
            &dir2,
            "docker",
            &owned_name,
            &owned_cid,
            &format!("1\t{owned_token}\t{owned_cid}"),
        );
        let mut owned_cfg = ConfigDirectory::create(&owned_name, &owned_token).unwrap();
        let owned_cfg_path = owned_cfg.path().to_path_buf();
        owned_cfg.detach();
        drop(owned_cfg);
        let unrelated_dir = std::env::temp_dir().join("desegnos-search-not-an-owned-id");
        let _ = fs::create_dir_all(&unrelated_dir);
        fs::write(unrelated_dir.join("keep.txt"), "safe").unwrap();
        let lease_path = dir2.0.join("leases.json");
        super::record_lease(
            &lease_path,
            super::LeaseRecord {
                name: owned_name.clone(),
                owner_token: owned_token,
                container_id: None,
                state: LeaseState::Pending,
                owner_pid: 999_999,
                engine: engine.clone(),
                config_dir: owned_cfg_path.clone(),
                expires_at_unix_secs: 1,
            },
        )
        .unwrap();
        super::record_lease(
            &lease_path,
            super::LeaseRecord {
                name: "desegnos-search-not-an-owned-id".into(),
                owner_token: uuid::Uuid::new_v4().simple().to_string(),
                container_id: None,
                state: LeaseState::Pending,
                owner_pid: 999_999,
                engine: super::EngineHandle {
                    kind: ContainerEngineKind::Docker,
                    binary: search2.resolve("docker").unwrap(),
                    pinned: super::PinnedEndpoint::DockerHost(
                        "npipe:////remote-host/pipe/docker_engine".into(),
                    ),
                },
                config_dir: unrelated_dir.clone(),
                expires_at_unix_secs: 1,
            },
        )
        .unwrap();
        super::record_lease(
            &lease_path,
            super::LeaseRecord {
                name: "unrelated-user-container".into(),
                owner_token: uuid::Uuid::new_v4().simple().to_string(),
                container_id: None,
                state: LeaseState::Pending,
                owner_pid: 999_999,
                engine: engine.clone(),
                config_dir: dir2.0.clone(),
                expires_at_unix_secs: 1,
            },
        )
        .unwrap();
        super::reconcile_expired_leases_at(&lease_path, &search2, None).unwrap();
        let calls = fs::read_to_string(&log2).unwrap_or_default();
        assert!(calls.contains(&format!("rm --force {owned_cid}")), "reconciler must rm by immutable ID, not mutable name: {calls}");
        assert!(!calls.contains(&format!("rm --force {owned_name}")), "reconciler must never rm by mutable name: {calls}");
        assert!(!calls.contains("unrelated-user-container"), "must never remove unrelated container: {calls}");
        assert!(!calls.contains("desegnos-search-not-an-owned-id"), "must never act on malformed lease id: {calls}");
        assert!(!calls.contains("remote-host"), "must never invoke rm with poisoned remote pipe: {calls}");
        assert!(!owned_cfg_path.exists(), "owned config dir must be cleaned");
        assert!(unrelated_dir.join("keep.txt").exists(), "unrelated dir with matching prefix must stay intact");
        assert!(dir2.0.exists(), "unrelated dir must never be deleted");
        assert!(!lease_path.exists(), "lease file should be cleared after reconciliation");
        let _ = fs::remove_dir_all(&unrelated_dir);

        assert!(super::probe_lease_storage(&dir2.0).is_err());

        let shared_lease = dir2.0.join("concurrent-leases.json");
        let mut handles = Vec::new();
        for _ in 0..8 {
            let lp = shared_lease.clone();
            let eng = engine.clone();
            let cfg_p = dir2.0.clone();
            handles.push(std::thread::spawn(move || {
                let id = format!("desegnos-search-{}", uuid::Uuid::new_v4().simple());
                super::record_lease(
                    &lp,
                    super::LeaseRecord {
                        name: id,
                        owner_token: uuid::Uuid::new_v4().simple().to_string(),
                        container_id: None,
                        state: LeaseState::Pending,
                        owner_pid: std::process::id(),
                        engine: eng,
                        config_dir: cfg_p,
                        expires_at_unix_secs: super::unix_now_secs() + 60,
                    },
                )
                .unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let persisted: Vec<super::LeaseRecord> =
            serde_json::from_slice(&fs::read(&shared_lease).unwrap()).unwrap();
        assert_eq!(persisted.len(), 8, "all 8 concurrent leases must persist without loss");
    }

    #[test]
    fn corrupt_lease_manifest_fails_closed_and_preserves_exact_bytes() {
        let dir = TestDir::new("corrupt-manifest");
        let (search, log) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine",
                info_exit: 0,
                info_out: "linux",
                image_cached: true,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:41120",
                rm_fail_times: 0,
            },
        );
        let lease_path = dir.0.join("corrupt-leases.json");
        let corrupt_bytes = b"{not valid json [truncated lease manifest";
        fs::write(&lease_path, corrupt_bytes).unwrap();

        assert!(super::probe_lease_storage(&lease_path).is_err());
        assert!(super::reconcile_expired_leases_at(&lease_path, &search, None).is_err());
        assert!(super::clear_lease(&lease_path, "desegnos-search-00000000000000000000000000000000").is_err());
        assert!(
            super::record_lease(
                &lease_path,
                super::LeaseRecord {
                    name: format!("desegnos-search-{}", uuid::Uuid::new_v4().simple()),
                    owner_token: uuid::Uuid::new_v4().simple().to_string(),
                    container_id: None,
                    state: LeaseState::Pending,
                    owner_pid: std::process::id(),
                    engine: super::EngineHandle {
                        kind: ContainerEngineKind::Docker,
                        binary: search.resolve("docker").unwrap(),
                        pinned: super::PinnedEndpoint::DockerHost(
                            "npipe:////./pipe/dockerDesktopLinuxEngine".into(),
                        ),
                    },
                    config_dir: dir.0.clone(),
                    expires_at_unix_secs: super::unix_now_secs() + 60,
                },
            )
            .is_err()
        );
        assert_eq!(fs::read(&lease_path).unwrap(), corrupt_bytes);
        assert!(!log.exists(), "corrupt manifest must fail before touching engine");
    }

    #[test]
    fn forged_valid_uuid_lease_and_unowned_container_never_trigger_rm() {
        let dir = TestDir::new("forged-ownership");
        let (search, log) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine",
                info_exit: 0,
                info_out: "linux",
                image_cached: true,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:41121",
                rm_fail_times: 0,
            },
        );
        let trusted_bin = search.resolve("docker").unwrap();
        let engine = super::EngineHandle {
            kind: ContainerEngineKind::Docker,
            binary: trusted_bin,
            pinned: super::PinnedEndpoint::DockerHost(
                "npipe:////./pipe/dockerDesktopLinuxEngine".into(),
            ),
        };
        let lease_path = dir.0.join("leases.json");

        let forged_no_sentinel = format!("desegnos-search-{}", uuid::Uuid::new_v4().simple());
        register_fake_container(&dir, "docker", &forged_no_sentinel, "", "\t\t");
        super::record_lease(
            &lease_path,
            super::LeaseRecord {
                name: forged_no_sentinel.clone(),
                owner_token: String::new(),
                container_id: None,
                state: LeaseState::Pending,
                owner_pid: 999_999,
                engine: engine.clone(),
                config_dir: dir.0.join("nonexistent-config"),
                expires_at_unix_secs: 1,
            },
        )
        .unwrap();

        let forged_bogus_bin = format!("desegnos-search-{}", uuid::Uuid::new_v4().simple());
        let bogus_tok = uuid::Uuid::new_v4().simple().to_string();
        let bogus_cid = format!("11223344556677881122334455667788{bogus_tok}");
        register_fake_container(
            &dir,
            "docker",
            &forged_bogus_bin,
            &bogus_cid,
            &format!("1\t{bogus_tok}\t{bogus_cid}"),
        );
        let mut bogus_cfg = ConfigDirectory::create(&forged_bogus_bin, &bogus_tok).unwrap();
        let bogus_cfg_path = bogus_cfg.path().to_path_buf();
        bogus_cfg.detach();
        drop(bogus_cfg);
        super::record_lease(
            &lease_path,
            super::LeaseRecord {
                name: forged_bogus_bin.clone(),
                owner_token: bogus_tok,
                container_id: None,
                state: LeaseState::Pending,
                owner_pid: 999_999,
                engine: super::EngineHandle {
                    kind: ContainerEngineKind::Docker,
                    binary: PathBuf::from(r"C:\nonexistent\forged-docker.exe"),
                    pinned: engine.pinned.clone(),
                },
                config_dir: bogus_cfg_path.clone(),
                expires_at_unix_secs: 1,
            },
        )
        .unwrap();

        let unowned_name = format!("desegnos-search-{}", uuid::Uuid::new_v4().simple());
        let expected_tok = uuid::Uuid::new_v4().simple().to_string();
        let different_tok = uuid::Uuid::new_v4().simple().to_string();
        let unowned_cid = format!("99887766554433229988776655443322{different_tok}");
        register_fake_container(
            &dir,
            "docker",
            &unowned_name,
            &unowned_cid,
            &format!("1\t{different_tok}\t{unowned_cid}"),
        );
        let mut unowned_cfg = ConfigDirectory::create(&unowned_name, &expected_tok).unwrap();
        let unowned_cfg_path = unowned_cfg.path().to_path_buf();
        unowned_cfg.detach();
        drop(unowned_cfg);
        super::record_lease(
            &lease_path,
            super::LeaseRecord {
                name: unowned_name.clone(),
                owner_token: expected_tok.clone(),
                container_id: None,
                state: LeaseState::Pending,
                owner_pid: 999_999,
                engine: engine.clone(),
                config_dir: unowned_cfg_path,
                expires_at_unix_secs: 1,
            },
        )
        .unwrap();

        super::reconcile_expired_leases_at(&lease_path, &search, None).unwrap();
        let calls = fs::read_to_string(&log).unwrap_or_default();
        assert!(!calls.contains("rm --force"), "must issue 0 rm calls for forged/unowned entries: {calls}");
        assert!(!calls.contains(&forged_no_sentinel), "must not even inspect lease without sentinel: {calls}");
        assert!(!calls.contains(&forged_bogus_bin), "must not inspect lease with bogus binary: {calls}");
        assert!(calls.contains("inspect --type container"), "must inspect before refusing unowned: {calls}");
        let _ = fs::remove_dir_all(&bogus_cfg_path);

        let cfg4 = ConfigDirectory::create(&unowned_name, &expected_tok).unwrap();
        let wd4 = super::Watchdog::spawn(&engine, &unowned_name, &expected_tok, cfg4.path(), 30).unwrap();
        let mut c4 = super::Container {
            engine: engine.clone(),
            name: unowned_name.clone(),
            owner_token: expected_tok,
            container_id: None,
            state: LeaseState::Created,
            startup_uncertain: false,
            timeout_secs: 30,
            expires_at_unix_secs: super::unix_now_secs() + 30,
            lease_path: dir.0.join("c4-leases.json"),
            watchdog: wd4,
            config: Some(cfg4),
        };
        let err = c4.remove().unwrap_err();
        assert!(err.to_ascii_lowercase().contains("ownership"), "{err}");
        let calls_after = fs::read_to_string(&log).unwrap_or_default();
        assert!(!calls_after.contains("rm --force"), "Container::remove must issue 0 rm calls for unowned container: {calls_after}");
    }

    #[test]
    fn readonly_manifest_gates_needs_image_pull_and_uncertain_cancel_retains_state() {
        let dir = TestDir::new("readonly-gate");
        let (search, log) = install_fake_engine(
            &dir,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine",
                info_exit: 0,
                info_out: "linux",
                image_cached: false,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:41130",
                rm_fail_times: 0,
            },
        );
        let ro_lease = dir.0.join("readonly-leases.json");
        fs::write(&ro_lease, b"[]").unwrap();
        let mut perms = fs::metadata(&ro_lease).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro_lease, perms).unwrap();

        let status = probe_status_with_search(&search, &ro_lease, None);
        assert_eq!(status.state, TemporarySearchState::DaemonStopped, "read-only manifest must not report NeedsImage/Ready: {status:?}");
        let cancel = CancellationToken::new();
        assert!(pull_image_with_search_and_lease(&search, &ro_lease, &cancel).is_err());
        assert!(prepare_with_search_and_lease(&search, &ro_lease, false, &cancel).is_err());
        let calls = fs::read_to_string(&log).unwrap_or_default();
        assert!(!calls.contains("pull "), "read-only manifest must fail BEFORE dispatching pull: {calls}");
        assert_eq!(fs::read(&ro_lease).unwrap(), b"[]");

        let mut wperms = fs::metadata(&ro_lease).unwrap().permissions();
        wperms.set_readonly(false);
        fs::set_permissions(&ro_lease, wperms).unwrap();

        assert!(!is_container_absent_output(
            "Unable to find local engine endpoint",
            "desegnos-search-0123456789abcdef0123456789abcdef"
        ));
        assert!(is_container_absent_output(
            "Error: No such object: desegnos-search-0123456789abcdef0123456789abcdef",
            "desegnos-search-0123456789abcdef0123456789abcdef"
        ));

        let dir_u = TestDir::new("uncertain-cancel");
        let (search_u, _) = install_fake_engine(
            &dir_u,
            &FakeEngineSpec {
                name: "docker",
                context_exit: 0,
                context_out: "desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine",
                info_exit: 0,
                info_out: "linux",
                image_cached: true,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:41131",
                rm_fail_times: 0,
            },
        );
        let eng_u = super::EngineHandle {
            kind: ContainerEngineKind::Docker,
            binary: search_u.resolve("docker").unwrap(),
            pinned: super::PinnedEndpoint::DockerHost(
                "npipe:////./pipe/dockerDesktopLinuxEngine".into(),
            ),
        };
        let u_name = format!("desegnos-search-{}", uuid::Uuid::new_v4().simple());
        let u_tok = uuid::Uuid::new_v4().simple().to_string();
        let u_cfg = ConfigDirectory::create(&u_name, &u_tok).unwrap();
        let u_cfg_path = u_cfg.path().to_path_buf();
        let u_lease = dir_u.0.join("u-leases.json");
        super::record_lease(
            &u_lease,
            super::LeaseRecord {
                name: u_name.clone(),
                owner_token: u_tok.clone(),
                container_id: None,
                state: LeaseState::Pending,
                owner_pid: std::process::id(),
                engine: eng_u.clone(),
                config_dir: u_cfg_path.clone(),
                expires_at_unix_secs: super::unix_now_secs() + 2,
            },
        )
        .unwrap();
        let u_wd = super::Watchdog::spawn(&eng_u, &u_name, &u_tok, &u_cfg_path, 30).unwrap();
        let mut c_u = super::Container {
            engine: eng_u,
            name: u_name.clone(),
            owner_token: u_tok,
            container_id: None,
            state: LeaseState::Pending,
            startup_uncertain: true,
            timeout_secs: 30,
            expires_at_unix_secs: super::unix_now_secs() + 30,
            lease_path: u_lease.clone(),
            watchdog: u_wd,
            config: Some(u_cfg),
        };
        assert!(c_u.remove().is_err());
        assert!(u_cfg_path.join(super::OWNED_CONFIG_MARKER).exists(), "uncertain cancel must preserve .desegnos-owned sentinel");
        let saved: Vec<super::LeaseRecord> = serde_json::from_slice(&fs::read(&u_lease).unwrap()).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].state, LeaseState::Pending);
        let _ = fs::remove_dir_all(&u_cfg_path);

        let dir_p = TestDir::new("podman-pin");
        let (search_p, log_p) = install_fake_engine(
            &dir_p,
            &FakeEngineSpec {
                name: "podman",
                context_exit: 0,
                context_out: "podman-machine-default\tssh://core@127.0.0.1:54321/run/podman.sock\t\ttrue",
                info_exit: 0,
                info_out: "linux",
                image_cached: true,
                pull_exit: 0,
                run_exit: 0,
                port_out: "127.0.0.1:41132",
                rm_fail_times: 0,
            },
        );
        let pod_eng = super::EngineHandle {
            kind: ContainerEngineKind::Podman,
            binary: search_p.resolve("podman").unwrap(),
            pinned: super::PinnedEndpoint::PodmanHost {
                uri: "ssh://core@127.0.0.1:54321/run/podman.sock".into(),
                identity: None,
            },
        };
        let _ = super::run_engine(&pod_eng, &["info", "--format", "{{.Host.OS}}"], 5, None, true).unwrap();
        let pod_calls = fs::read_to_string(&log_p).unwrap();
        assert!(
            pod_calls.contains(",ssh://core@127.0.0.1:54321/run/podman.sock,]"),
            "Podman operational call must pin CONTAINER_HOST and leave CONTAINER_CONNECTION empty: {pod_calls}"
        );
    }

    #[test]
    fn durable_created_transition_fails_closed_under_sharing_lock_and_corrupt_manifest() {
        fn install_gated_create_docker(dir: &TestDir) -> (ToolSearch, PathBuf, PathBuf, PathBuf) {
            let log = dir.0.join("docker-calls.log");
            let entered = dir.0.join("create-entered");
            let proceed = dir.0.join("create-proceed");
            let tok_dir = dir.0.join("docker-tokens");
            fs::create_dir_all(&tok_dir).unwrap();
            #[cfg(windows)]
            {
                let path = dir.0.join("docker.cmd");
                let script = format!(
                    r#"@echo off
setlocal enabledelayedexpansion
set "LOG={log}"
set "ENTERED={entered}"
set "PROCEED={proceed}"
set "TOKDIR={tok_dir}"
echo [%DOCKER_HOST%] %*>>"!LOG!"
set "A1=%~1"
if "!A1!"=="context" (
  echo desktop-linux	npipe:////./pipe/dockerDesktopLinuxEngine
  exit /b 0
)
if "!A1!"=="info" (
  echo linux
  exit /b 0
)
if "!A1!"=="image" exit /b 0
if "!A1!"=="create" goto :do_create
if "!A1!"=="start" exit /b 0
if "!A1!"=="port" (
  echo 127.0.0.1:41140
  exit /b 0
)
if "!A1!"=="inspect" goto :do_inspect
if "!A1!"=="rm" exit /b 0
exit /b 99
:do_create
set "RNAME="
set "RTOK="
:parse_run
if "%~1"=="" goto :finish_run
set "CUR=%~1"
if "!CUR!"=="--name" (
  set "RNAME=%~2"
  shift
) else if "!CUR!"=="desegnos.owner-token" (
  set "RTOK=%~2"
  shift
) else if "!CUR:~0,21!"=="desegnos.owner-token=" (
  set "RTOK=!CUR:~21!"
)
shift
goto :parse_run
:finish_run
set "RCID=b1b2c3d4e5f6b1b2c3d4e5f6b1b2c3d4!RTOK!"
>"!TOKDIR!\!RNAME!.txt" echo 1	!RTOK!	!RCID!
>"!TOKDIR!\!RCID!.txt" echo 1	!RTOK!	!RCID!
>"!ENTERED!" echo !RNAME!	!RTOK!	!RCID!
set /a W=0
:wait_loop
if exist "!PROCEED!" goto :done_wait
if !W! GEQ 80 goto :done_wait
set /a W=W+1
ping -n 1 -w 100 127.0.0.1 >nul
goto :wait_loop
:done_wait
echo !RCID!
exit /b 0
:do_inspect
:find_insp_target
if "%~2"=="" goto :got_insp_target
shift
goto :find_insp_target
:got_insp_target
set "TARGET=%~1"
if exist "!TOKDIR!\!TARGET!.txt" (
  type "!TOKDIR!\!TARGET!.txt"
  exit /b 0
)
>&2 echo Error: No such object: !TARGET!
exit /b 1
"#,
                    log = log.display(),
                    entered = entered.display(),
                    proceed = proceed.display(),
                    tok_dir = tok_dir.display(),
                );
                fs::write(&path, script.replace('\n', "\r\n")).unwrap();
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let path = dir.0.join("docker");
                let script = format!(
                    r#"#!/bin/sh
LOG='{log}'
ENTERED='{entered}'
PROCEED='{proceed}'
TOKDIR='{tok_dir}'
printf '[%s] %s\n' "$DOCKER_HOST" "$*" >> "$LOG"
case "$1" in
context) printf 'desktop-linux\tunix:///var/run/docker.sock\n'; exit 0 ;;
info) printf 'linux\n'; exit 0 ;;
image) exit 0 ;;
create)
  rname=""; rtok=""
  shift
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --name) rname="$2"; shift 2 ;;
      --label)
        case "$2" in
          desegnos.owner-token=*) rtok="${{2#desegnos.owner-token=}}" ;;
        esac
        shift 2
        ;;
      *) shift ;;
    esac
  done
  rcid="b1b2c3d4e5f6b1b2c3d4e5f6b1b2c3d4$rtok"
  printf '1\t%s\t%s\n' "$rtok" "$rcid" > "$TOKDIR/$rname.txt"
  printf '1\t%s\t%s\n' "$rtok" "$rcid" > "$TOKDIR/$rcid.txt"
  printf '%s\t%s\t%s\n' "$rname" "$rtok" "$rcid" > "$ENTERED"
  w=0
  while [ ! -f "$PROCEED" ] && [ "$w" -lt 80 ]; do
    sleep 0.1
    w=$((w + 1))
  done
  printf '%s\n' "$rcid"
  exit 0
  ;;
start) exit 0 ;;
port) printf '127.0.0.1:41140\n'; exit 0 ;;
inspect)
  target=""
  for arg in "$@"; do target="$arg"; done
  if [ -f "$TOKDIR/$target.txt" ]; then cat "$TOKDIR/$target.txt"; exit 0; fi
  echo "Error: No such object: $target" >&2
  exit 1
  ;;
rm) exit 0 ;;
*) exit 99 ;;
esac
"#,
                    log = log.display(),
                    entered = entered.display(),
                    proceed = proceed.display(),
                    tok_dir = tok_dir.display(),
                );
                fs::write(&path, script).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            (ToolSearch::from_directories([dir.0.clone()]), log, entered, proceed)
        }

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let dir = TestDir::new("share-lock-create");
            let lease_path = dir.0.join("leases.json");
            let (search, log, entered, proceed) = install_gated_create_docker(&dir);
            let eng = super::EngineHandle {
                kind: ContainerEngineKind::Docker,
                binary: search.resolve("docker").unwrap(),
                pinned: super::PinnedEndpoint::DockerHost(
                    "npipe:////./pipe/dockerDesktopLinuxEngine".into(),
                ),
            };
            let lp_bg = lease_path.clone();
            let handle = std::thread::spawn(move || {
                let cancel = CancellationToken::new();
                super::start_instance_with_timeout(eng, &lp_bg, 5, &cancel)
            });

            let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let cid = loop {
                if let Ok(info) = fs::read_to_string(&entered)
                    && let Some(cid) = info.trim().split('\t').nth(2).filter(|s| !s.is_empty())
                {
                    break cid.to_owned();
                }
                assert!(
                    std::time::Instant::now() < wait_deadline,
                    "fake create did not finish writing entered marker"
                );
                std::thread::sleep(std::time::Duration::from_millis(25));
            };
            let pending_bytes = fs::read(&lease_path).unwrap();

            let read_lock = fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&lease_path)
                .unwrap();
            fs::write(&proceed, "go").unwrap();

            let result = handle.join().unwrap();
            assert!(result.is_err(), "must refuse to start when durable Created transition fails");
            let calls = fs::read_to_string(&log).unwrap();
            assert!(!calls.contains(" start "), "must NEVER start container when Created persistence fails: {calls}");
            assert!(!calls.contains(" port "), "must NEVER query port when Created persistence fails: {calls}");
            assert!(
                calls.contains(&format!("rm --force {cid}")),
                "must clean created container by immutable ID on persist failure: {calls}"
            );
            assert_eq!(
                fs::read(&lease_path).unwrap(),
                pending_bytes,
                "Pending manifest bytes must remain intact while share lock is held"
            );

            drop(read_lock);
            super::reconcile_expired_leases_at(&lease_path, &search, None).unwrap();
            assert!(!lease_path.exists(), "stale Pending lease must clear once share lock is released");
        }

        {
            let dir = TestDir::new("corrupt-during-create");
            let lease_path = dir.0.join("leases.json");
            let (search, log, entered, proceed) = install_gated_create_docker(&dir);
            let eng = super::EngineHandle {
                kind: ContainerEngineKind::Docker,
                binary: search.resolve("docker").unwrap(),
                pinned: super::PinnedEndpoint::DockerHost(if cfg!(windows) {
                    "npipe:////./pipe/dockerDesktopLinuxEngine".into()
                } else {
                    "unix:///var/run/docker.sock".into()
                }),
            };
            let lp_bg = lease_path.clone();
            let handle = std::thread::spawn(move || {
                let cancel = CancellationToken::new();
                super::start_instance_with_timeout(eng, &lp_bg, 5, &cancel)
            });

            let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let cid = loop {
                if let Ok(info) = fs::read_to_string(&entered)
                    && let Some(cid) = info.trim().split('\t').nth(2).filter(|s| !s.is_empty())
                {
                    break cid.to_owned();
                }
                assert!(
                    std::time::Instant::now() < wait_deadline,
                    "fake create did not finish writing entered marker"
                );
                std::thread::sleep(std::time::Duration::from_millis(25));
            };
            let corrupt = b"{corrupt manifest written during create";
            fs::write(&lease_path, corrupt).unwrap();
            fs::write(&proceed, "go").unwrap();

            let result = handle.join().unwrap();
            assert!(result.is_err(), "must refuse to start when lease manifest is corrupt");
            let calls = fs::read_to_string(&log).unwrap();
            assert!(!calls.contains(" start "), "must NEVER start container with corrupt lease: {calls}");
            assert!(
                calls.contains(&format!("rm --force {cid}")),
                "must clean created container by immutable ID when lease is corrupt: {calls}"
            );
            assert_eq!(
                fs::read(&lease_path).unwrap(),
                corrupt,
                "corrupt manifest bytes must be preserved untouched"
            );
        }
    }

    #[test]
    fn cancel_during_create_preserves_sentinel_and_cleans_delayed_container() {
        fn install_hanging_create_docker(dir: &TestDir) -> (ToolSearch, PathBuf, PathBuf) {
            let log = dir.0.join("docker-calls.log");
            let entered = dir.0.join("create-entered");
            let tok_dir = dir.0.join("docker-tokens");
            fs::create_dir_all(&tok_dir).unwrap();
            #[cfg(windows)]
            {
                let path = dir.0.join("docker.cmd");
                let script = format!(
                    r#"@echo off
setlocal enabledelayedexpansion
set "LOG={log}"
set "ENTERED={entered}"
set "TOKDIR={tok_dir}"
echo [%DOCKER_HOST%] %*>>"!LOG!"
set "A1=%~1"
if "!A1!"=="context" (
  echo desktop-linux	npipe:////./pipe/dockerDesktopLinuxEngine
  exit /b 0
)
if "!A1!"=="info" (
  echo linux
  exit /b 0
)
if "!A1!"=="image" exit /b 0
if "!A1!"=="create" goto :do_create
if "!A1!"=="inspect" goto :do_inspect
if "!A1!"=="rm" exit /b 0
exit /b 99
:do_create
set "RNAME="
set "RTOK="
:parse_run
if "%~1"=="" goto :finish_run
set "CUR=%~1"
if "!CUR!"=="--name" (
  set "RNAME=%~2"
  shift
) else if "!CUR!"=="desegnos.owner-token" (
  set "RTOK=%~2"
  shift
) else if "!CUR:~0,21!"=="desegnos.owner-token=" (
  set "RTOK=!CUR:~21!"
)
shift
goto :parse_run
:finish_run
>"!ENTERED!" echo !RNAME!	!RTOK!
ping -n 15 127.0.0.1 >nul
exit /b 1
:do_inspect
:find_insp_target
if "%~2"=="" goto :got_insp_target
shift
goto :find_insp_target
:got_insp_target
set "TARGET=%~1"
if exist "!TOKDIR!\!TARGET!.txt" (
  type "!TOKDIR!\!TARGET!.txt"
  exit /b 0
)
>&2 echo Error: No such object: !TARGET!
exit /b 1
"#,
                    log = log.display(),
                    entered = entered.display(),
                    tok_dir = tok_dir.display(),
                );
                fs::write(&path, script.replace('\n', "\r\n")).unwrap();
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let path = dir.0.join("docker");
                let script = format!(
                    r#"#!/bin/sh
LOG='{log}'
ENTERED='{entered}'
TOKDIR='{tok_dir}'
printf '[%s] %s\n' "$DOCKER_HOST" "$*" >> "$LOG"
case "$1" in
context) printf 'desktop-linux\tunix:///var/run/docker.sock\n'; exit 0 ;;
info) printf 'linux\n'; exit 0 ;;
image) exit 0 ;;
create)
  rname=""; rtok=""
  shift
  while [ "$#" -gt 0 ]; do
    case "$1" in
      --name) rname="$2"; shift 2 ;;
      --label)
        case "$2" in
          desegnos.owner-token=*) rtok="${{2#desegnos.owner-token=}}" ;;
        esac
        shift 2
        ;;
      *) shift ;;
    esac
  done
  printf '%s\t%s\n' "$rname" "$rtok" > "$ENTERED"
  sleep 15
  exit 1
  ;;
inspect)
  target=""
  for arg in "$@"; do target="$arg"; done
  if [ -f "$TOKDIR/$target.txt" ]; then cat "$TOKDIR/$target.txt"; exit 0; fi
  echo "Error: No such object: $target" >&2
  exit 1
  ;;
rm) exit 0 ;;
*) exit 99 ;;
esac
"#,
                    log = log.display(),
                    entered = entered.display(),
                    tok_dir = tok_dir.display(),
                );
                fs::write(&path, script).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            (ToolSearch::from_directories([dir.0.clone()]), log, entered)
        }

        {
            let dir = TestDir::new("cancel-delay-2500");
            let lease_path = dir.0.join("leases.json");
            let (search, log, entered) = install_hanging_create_docker(&dir);
            let eng = super::EngineHandle {
                kind: ContainerEngineKind::Docker,
                binary: search.resolve("docker").unwrap(),
                pinned: super::PinnedEndpoint::DockerHost(if cfg!(windows) {
                    "npipe:////./pipe/dockerDesktopLinuxEngine".into()
                } else {
                    "unix:///var/run/docker.sock".into()
                }),
            };
            let cancel = CancellationToken::new();
            let cancel_bg = cancel.clone();
            let lp_bg = lease_path.clone();
            let handle = std::thread::spawn(move || {
                super::start_instance_with_timeout(eng, &lp_bg, 3, &cancel_bg)
            });

            let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let (rname, rtok) = loop {
                if let Ok(info) = fs::read_to_string(&entered) {
                    let mut parts = info.trim().split('\t');
                    if let (Some(n), Some(t)) = (
                        parts.next().filter(|s| !s.is_empty()),
                        parts.next().filter(|s| !s.is_empty()),
                    ) {
                        break (n.to_owned(), t.to_owned());
                    }
                }
                assert!(
                    std::time::Instant::now() < wait_deadline,
                    "fake create did not finish writing entered marker"
                );
                std::thread::sleep(std::time::Duration::from_millis(25));
            };
            let rcid = format!("c1c2c3d4e5f6c1c2c3d4e5f6c1c2c3d4{rtok}");

            let canceled_at = std::time::Instant::now();
            cancel.cancel();
            assert!(handle.join().unwrap().is_err());

            let cfg_dir = super::private_config_root().join(&rname);
            std::thread::sleep(std::time::Duration::from_millis(1400));
            assert!(
                cfg_dir.join(super::OWNED_CONFIG_MARKER).exists(),
                "watchdog prematurely deleted .desegnos-owned during Pending create settlement!"
            );

            let target_expose = canceled_at + std::time::Duration::from_millis(2500);
            if let Some(rem) = target_expose.checked_duration_since(std::time::Instant::now()) {
                std::thread::sleep(rem);
            }
            register_fake_container(
                &dir,
                "docker",
                &rname,
                &rcid,
                &format!("1\t{rtok}\t{rcid}"),
            );

            let cleanup_deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
            let mut removed = false;
            while std::time::Instant::now() < cleanup_deadline {
                let calls = fs::read_to_string(&log).unwrap_or_default();
                if calls.contains(&format!("rm --force {rcid}")) && !cfg_dir.exists() {
                    removed = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            assert!(
                removed,
                "watchdog failed to clean 2500ms-delayed container by immutable ID; cfg_exists={}, log={:?}",
                cfg_dir.exists(),
                fs::read_to_string(&log)
            );
        }

        {
            let dir = TestDir::new("cancel-delay-reconcile");
            let lease_path = dir.0.join("leases.json");
            let (search, log, entered) = install_hanging_create_docker(&dir);
            let eng = super::EngineHandle {
                kind: ContainerEngineKind::Docker,
                binary: search.resolve("docker").unwrap(),
                pinned: super::PinnedEndpoint::DockerHost(if cfg!(windows) {
                    "npipe:////./pipe/dockerDesktopLinuxEngine".into()
                } else {
                    "unix:///var/run/docker.sock".into()
                }),
            };
            let cancel = CancellationToken::new();
            let cancel_bg = cancel.clone();
            let lp_bg = lease_path.clone();
            let handle = std::thread::spawn(move || {
                super::start_instance_with_timeout(eng, &lp_bg, 2, &cancel_bg)
            });

            let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !entered.exists() && std::time::Instant::now() < wait_deadline {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            assert!(entered.exists(), "fake create did not start");
            let info = fs::read_to_string(&entered).unwrap();
            let mut parts = info.trim().split('\t');
            let rname = parts.next().unwrap().to_owned();
            let rtok = parts.next().unwrap().to_owned();
            let rcid = format!("d1d2d3d4e5f6d1d2d3d4e5f6d1d2d3d4{rtok}");

            cancel.cancel();
            assert!(handle.join().unwrap().is_err());

            std::thread::sleep(std::time::Duration::from_millis(4200));
            let cfg_dir = super::private_config_root().join(&rname);
            assert!(
                cfg_dir.join(super::OWNED_CONFIG_MARKER).exists(),
                "watchdog must preserve .desegnos-owned when Pending container never appeared"
            );

            register_fake_container(
                &dir,
                "docker",
                &rname,
                &rcid,
                &format!("1\t{rtok}\t{rcid}"),
            );
            super::reconcile_expired_leases_at(&lease_path, &search, None).unwrap();
            let calls = fs::read_to_string(&log).unwrap_or_default();
            assert!(
                calls.contains(&format!("rm --force {rcid}")),
                "reconciler must remove late-materialized container by immutable ID: {calls}"
            );
            assert!(!cfg_dir.exists(), "reconciler must clean owned config dir");
            assert!(!lease_path.exists(), "reconciler must clear lease after removal");
        }
    }

    fn write_test_script(dir: &TestDir, name: &str, windows_body: &str, unix_body: &str) -> PathBuf {
        #[cfg(windows)]
        {
            let _ = unix_body;
            let path = dir.0.join(format!("{name}.cmd"));
            fs::write(&path, windows_body).unwrap();
            path
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = windows_body;
            let path = dir.0.join(name);
            fs::write(&path, unix_body).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            path
        }
    }

    #[test]
    fn des337_setup_plans_cover_windows_macos_linux_and_all_states() {
        use super::{
            HostPlatform, TemporarySearchStatus, TemporarySetupActionId, TemporarySetupActionKind,
            build_setup_plan,
        };

        let missing = TemporarySearchStatus::new(
            TemporarySearchState::MissingEngine,
            None,
            false,
            "No local container engine found.",
        );
        let empty = TestDir::new("plan-empty");
        let empty_search = ToolSearch::from_directories([empty.0.clone()]);
        let win_no_winget = build_setup_plan(&missing, &empty_search, HostPlatform::Windows, None).unwrap();
        assert_eq!(win_no_winget.options.len(), 2);
        assert_eq!(win_no_winget.options[0].id, TemporarySetupActionId::OpenDockerDownload);
        assert_eq!(win_no_winget.options[0].kind, TemporarySetupActionKind::OfficialDownload);
        assert_eq!(win_no_winget.options[1].id, TemporarySetupActionId::OpenPodmanDownload);
        for opt in &win_no_winget.options {
            assert!(!opt.source.is_empty() && !opt.requirements.is_empty() && !opt.privilege_note.is_empty());
            assert!(opt.url.as_deref().is_some_and(|u| u.starts_with("https://")));
        }

        let with_winget = TestDir::new("plan-winget");
        write_test_script(&with_winget, "winget", "@echo off\r\nexit /b 0\r\n", "#!/bin/sh\nexit 0\n");
        let winget_search = ToolSearch::from_directories([with_winget.0.clone()]);
        let win_winget = build_setup_plan(&missing, &winget_search, HostPlatform::Windows, None).unwrap();
        assert_eq!(win_winget.options[0].id, TemporarySetupActionId::InstallDockerDesktop);
        assert_eq!(win_winget.options[0].kind, TemporarySetupActionKind::PackageInstall);
        assert_eq!(win_winget.options[0].secondary_action_id, Some(TemporarySetupActionId::OpenDockerDownload));
        assert_eq!(win_winget.options[1].id, TemporarySetupActionId::InstallPodman);
        assert_eq!(win_winget.options[1].kind, TemporarySetupActionKind::PackageInstall);

        let mac_no_brew = build_setup_plan(&missing, &empty_search, HostPlatform::MacOs, None).unwrap();
        assert_eq!(mac_no_brew.options[0].id, TemporarySetupActionId::OpenDockerDownload);
        assert_eq!(mac_no_brew.options[1].id, TemporarySetupActionId::OpenPodmanDownload);

        let with_brew = TestDir::new("plan-brew");
        write_test_script(&with_brew, "brew", "@echo off\r\nexit /b 0\r\n", "#!/bin/sh\nexit 0\n");
        let brew_search = ToolSearch::from_directories([with_brew.0.clone()]);
        let mac_brew = build_setup_plan(&missing, &brew_search, HostPlatform::MacOs, None).unwrap();
        assert_eq!(mac_brew.options[0].id, TemporarySetupActionId::InstallDockerDesktop);
        assert_eq!(mac_brew.options[1].id, TemporarySetupActionId::InstallPodman);

        let with_linux_pkg = TestDir::new("plan-linux-pkg");
        write_test_script(&with_linux_pkg, "pkexec", "@echo off\r\nexit /b 0\r\n", "#!/bin/sh\nexit 0\n");
        write_test_script(&with_linux_pkg, "apt-get", "@echo off\r\nexit /b 0\r\n", "#!/bin/sh\nexit 0\n");
        let linux_search = ToolSearch::from_directories([with_linux_pkg.0.clone()]);
        let linux_plan = build_setup_plan(&missing, &linux_search, HostPlatform::Linux, None).unwrap();
        assert_eq!(linux_plan.options[0].id, TemporarySetupActionId::InstallPodman);
        assert_eq!(linux_plan.options[0].kind, TemporarySetupActionKind::PackageInstall);
        assert_eq!(linux_plan.options[1].id, TemporarySetupActionId::OpenDockerDownload);
        assert_eq!(linux_plan.options[1].kind, TemporarySetupActionKind::OfficialDownload);

        let linux_no_pkexec = TestDir::new("plan-linux-no-pkexec");
        write_test_script(&linux_no_pkexec, "dnf", "@echo off\r\nexit /b 0\r\n", "#!/bin/sh\nexit 0\n");
        let linux_no_pkexec_plan = build_setup_plan(
            &missing,
            &ToolSearch::from_directories([linux_no_pkexec.0.clone()]),
            HostPlatform::Linux,
            None,
        )
        .unwrap();
        assert_eq!(linux_no_pkexec_plan.options[0].id, TemporarySetupActionId::OpenPodmanDownload);
        assert!(linux_no_pkexec_plan.options[0].command_hint.as_deref().is_some_and(|c| c.contains("dnf install")));

        let stopped_docker = TemporarySearchStatus::new(
            TemporarySearchState::DaemonStopped,
            Some(ContainerEngineKind::Docker),
            false,
            "Docker is installed, but stopped.",
        );
        let with_dd = TestDir::new("plan-dd");
        write_test_script(&with_dd, "Docker Desktop", "@echo off\r\nexit /b 0\r\n", "#!/bin/sh\nexit 0\n");
        let dd_plan = build_setup_plan(
            &stopped_docker,
            &ToolSearch::from_directories([with_dd.0.clone()]),
            HostPlatform::Windows,
            None,
        )
        .unwrap();
        assert_eq!(dd_plan.options.len(), 1);
        assert_eq!(dd_plan.options[0].id, TemporarySetupActionId::StartDockerDesktop);

        let linux_stopped_docker = build_setup_plan(&stopped_docker, &empty_search, HostPlatform::Linux, None).unwrap();
        assert_eq!(linux_stopped_docker.options[0].id, TemporarySetupActionId::OpenDockerLinuxDocs);
        assert!(linux_stopped_docker.options[0].command_hint.is_some());

        let stopped_podman = TemporarySearchStatus::new(
            TemporarySearchState::DaemonStopped,
            Some(ContainerEngineKind::Podman),
            false,
            "Podman has no active local Linux machine connection.",
        );
        let podman_win = build_setup_plan(&stopped_podman, &empty_search, HostPlatform::Windows, None).unwrap();
        assert_eq!(podman_win.options[0].id, TemporarySetupActionId::StartPodmanMachine);
        assert!(podman_win.options[0].action_label.contains("Set up"));

        let win_mode = TemporarySearchStatus::new(
            TemporarySearchState::WindowsContainerMode,
            Some(ContainerEngineKind::Docker),
            false,
            "Windows container mode.",
        );
        let with_dcli = TestDir::new("plan-dcli");
        write_test_script(&with_dcli, "DockerCli", "@echo off\r\nexit /b 0\r\n", "#!/bin/sh\nexit 0\n");
        let switch_plan = build_setup_plan(
            &win_mode,
            &ToolSearch::from_directories([with_dcli.0.clone()]),
            HostPlatform::Windows,
            None,
        )
        .unwrap();
        assert_eq!(switch_plan.options.len(), 1);
        assert_eq!(switch_plan.options[0].id, TemporarySetupActionId::SwitchDockerToLinux);

        let remote = TemporarySearchStatus::new(
            TemporarySearchState::RemoteContext,
            Some(ContainerEngineKind::Docker),
            false,
            "Remote context.",
        );
        let remote_plan = build_setup_plan(&remote, &winget_search, HostPlatform::Windows, None).unwrap();
        assert!(remote_plan.options.is_empty());
        assert!(remote_plan.guidance.as_deref().is_some_and(|g| g.contains("never changes")));

        let needs_img = TemporarySearchStatus::new(
            TemporarySearchState::NeedsImage,
            Some(ContainerEngineKind::Docker),
            false,
            "Needs image.",
        );
        let ready = TemporarySearchStatus::new(
            TemporarySearchState::Ready,
            Some(ContainerEngineKind::Docker),
            true,
            "Ready.",
        );
        assert!(build_setup_plan(&needs_img, &winget_search, HostPlatform::Windows, None).is_none());
        assert!(build_setup_plan(&ready, &winget_search, HostPlatform::Windows, None).is_none());
    }

    #[test]
    fn des337_setup_runner_handles_install_reprobe_errors_cancel_and_state_guards() {
        use super::{
            HostPlatform, TemporarySetupActionId, TemporarySetupOutcomeKind,
            run_setup_action_with_env,
        };

        {
            let dir = TestDir::new("run-winget-ok");
            let lease_path = dir.0.join("leases.json");
            let log = dir.0.join("winget.log");
            let docker_path = dir.0.join(if cfg!(windows) { "docker.cmd" } else { "docker" });
            let docker_win = "@echo off\r\nif \"%~1\"==\"context\" (echo desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine& exit /b 0)\r\nif \"%~1\"==\"info\" (echo linux& exit /b 0)\r\nif \"%~1\"==\"image\" exit /b 1\r\nexit /b 99\r\n";
            let docker_unix = "#!/bin/sh\nif [ \"$1\" = context ]; then printf 'desktop-linux\\tunix:///var/run/docker.sock\\n'; exit 0; fi\nif [ \"$1\" = info ]; then echo linux; exit 0; fi\nif [ \"$1\" = image ]; then exit 1; fi\nexit 99\n";
            let payload_file = dir.0.join("docker.payload");
            fs::write(&payload_file, if cfg!(windows) { docker_win } else { docker_unix }).unwrap();
            write_test_script(
                &dir,
                "winget",
                &format!(
                    "@echo off\r\necho %*>>\"{log}\"\r\ncopy /Y \"{src}\" \"{dst}\" >nul\r\nexit /b 0\r\n",
                    log = log.display(),
                    src = payload_file.display(),
                    dst = docker_path.display()
                ),
                &format!(
                    "#!/bin/sh\necho \"$@\" >> '{log}'\ncp '{src}' '{dst}'\nchmod +x '{dst}'\nexit 0\n",
                    log = log.display(),
                    src = payload_file.display(),
                    dst = docker_path.display()
                ),
            );
            let cancel = CancellationToken::new();
            let res = run_setup_action_with_env(
                TemporarySetupActionId::InstallDockerDesktop,
                || ToolSearch::from_directories([dir.0.clone()]),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| panic!("should not open browser when winget succeeds"),
            )
            .unwrap();
            assert_eq!(res.outcome, TemporarySetupOutcomeKind::Completed);
            assert_eq!(res.status.state, TemporarySearchState::NeedsImage);
            assert!(!res.status.image_cached, "must never auto-pull image after install");
            let wlog = fs::read_to_string(&log).unwrap();
            assert!(wlog.contains("Docker.DockerDesktop"), "{wlog}");
        }

        for (tag, code, expect_ok, expect_substr) in [
            ("reboot", 3010, true, "restart"),
            ("already", 1618, false, "already open"),
            ("denied", 1223, false, "declined"),
            ("failed", 42, false, "failed"),
        ] {
            let dir = TestDir::new(&format!("run-winget-{tag}"));
            let lease_path = dir.0.join("leases.json");
            write_test_script(
                &dir,
                "winget",
                &format!("@echo off\r\necho synthetic {tag}\r\nexit /b {code}\r\n"),
                &format!("#!/bin/sh\necho 'synthetic {tag}'\nexit {code}\n"),
            );
            let cancel = CancellationToken::new();
            let res = run_setup_action_with_env(
                TemporarySetupActionId::InstallDockerDesktop,
                || ToolSearch::from_directories([dir.0.clone()]),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            );
            if expect_ok {
                let ok = res.unwrap();
                assert_eq!(ok.outcome, TemporarySetupOutcomeKind::RestartRequired);
                assert_eq!(ok.status.state, TemporarySearchState::MissingEngine);
                assert!(ok.message.to_ascii_lowercase().contains(expect_substr), "{}", ok.message);
            } else {
                let err = res.unwrap_err();
                assert!(err.to_ascii_lowercase().contains(expect_substr), "{tag}: {err}");
            }
        }

        {
            let dir = TestDir::new("run-open-url");
            let lease_path = dir.0.join("leases.json");
            let cancel = CancellationToken::new();
            let mut opened = Vec::new();
            let res = run_setup_action_with_env(
                TemporarySetupActionId::OpenDockerDownload,
                || ToolSearch::from_directories([dir.0.clone()]),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |url| {
                    opened.push(url.to_owned());
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(res.outcome, TemporarySetupOutcomeKind::OpenedExternal);
            assert_eq!(res.status.state, TemporarySearchState::MissingEngine);
            assert_eq!(
                opened,
                vec!["https://docs.docker.com/desktop/setup/install/windows-install/"]
            );

            let err = run_setup_action_with_env(
                TemporarySetupActionId::InstallDockerDesktop,
                || ToolSearch::from_directories([dir.0.clone()]),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            )
            .unwrap_err();
            assert!(err.contains("winget"), "{err}");
        }

        {
            let dir = TestDir::new("run-start-dd");
            let lease_path = dir.0.join("leases.json");
            let started_flag = dir.0.join("dd-started");
            write_test_script(
                &dir,
                "docker",
                &format!(
                    "@echo off\r\nif \"%~1\"==\"context\" (echo desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine& exit /b 0)\r\nif \"%~1\"==\"info\" (if exist \"{flag}\" (echo linux& exit /b 0) else (echo stopped& exit /b 1))\r\nif \"%~1\"==\"image\" exit /b 0\r\nexit /b 99\r\n",
                    flag = started_flag.display()
                ),
                &format!(
                    "#!/bin/sh\nif [ \"$1\" = context ]; then printf 'desktop-linux\\tunix:///var/run/docker.sock\\n'; exit 0; fi\nif [ \"$1\" = info ]; then if [ -f '{flag}' ]; then echo linux; exit 0; else echo stopped; exit 1; fi; fi\nif [ \"$1\" = image ]; then exit 0; fi\nexit 99\n",
                    flag = started_flag.display()
                ),
            );
            write_test_script(
                &dir,
                "Docker Desktop",
                &format!("@echo off\r\necho started>\"{}\"\r\nexit /b 0\r\n", started_flag.display()),
                &format!("#!/bin/sh\necho started > '{}'\nexit 0\n", started_flag.display()),
            );
            let cancel = CancellationToken::new();
            let err = run_setup_action_with_env(
                TemporarySetupActionId::InstallDockerDesktop,
                || ToolSearch::from_directories([dir.0.clone()]),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            )
            .unwrap_err();
            assert!(err.contains("already installed"), "{err}");

            let res = run_setup_action_with_env(
                TemporarySetupActionId::StartDockerDesktop,
                || ToolSearch::from_directories([dir.0.clone()]),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(res.outcome, TemporarySetupOutcomeKind::Completed);
            assert_eq!(res.status.state, TemporarySearchState::Ready);
            assert!(res.status.image_cached);
        }

        {
            let dir = TestDir::new("run-podman-machine");
            let lease_path = dir.0.join("leases.json");
            let started_flag = dir.0.join("pm-started");
            let log = dir.0.join("pm.log");
            write_test_script(
                &dir,
                "podman",
                &format!(
                    "@echo off\r\necho %*>>\"{log}\"\r\nif \"%~1\"==\"system\" (if exist \"{flag}\" (echo podman-machine-default\tnpipe:////./pipe/podman-machine-default\t\ttrue& exit /b 0) else (exit /b 0))\r\nif \"%~1\"==\"machine\" (\r\n  if \"%~2\"==\"list\" exit /b 0\r\n  if \"%~2\"==\"init\" exit /b 0\r\n  if \"%~2\"==\"start\" (echo ok>\"{flag}\"& exit /b 0)\r\n)\r\nif \"%~1\"==\"info\" (if exist \"{flag}\" (echo linux& exit /b 0) else (exit /b 1))\r\nif \"%~1\"==\"image\" exit /b 1\r\nexit /b 99\r\n",
                    log = log.display(),
                    flag = started_flag.display()
                ),
                &format!(
                    "#!/bin/sh\necho \"$@\" >> '{log}'\nif [ \"$1\" = system ]; then [ -f '{flag}' ] && printf 'podman-machine-default\\tunix:///tmp/podman.sock\\t\\ttrue\\n'; exit 0; fi\nif [ \"$1\" = machine ]; then\n  [ \"$2\" = list ] && exit 0\n  [ \"$2\" = init ] && exit 0\n  if [ \"$2\" = start ]; then echo ok > '{flag}'; exit 0; fi\nfi\nif [ \"$1\" = info ]; then [ -f '{flag}' ] && echo linux && exit 0; exit 1; fi\nif [ \"$1\" = image ]; then exit 1; fi\nexit 99\n",
                    log = log.display(),
                    flag = started_flag.display()
                ),
            );
            let cancel = CancellationToken::new();
            let res = run_setup_action_with_env(
                TemporarySetupActionId::StartPodmanMachine,
                || ToolSearch::from_directories([dir.0.clone()]),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(res.status.state, TemporarySearchState::NeedsImage);
            let plog = fs::read_to_string(&log).unwrap();
            assert!(plog.contains("machine init") && plog.contains("machine start"), "{plog}");
        }

        {
            let dir = TestDir::new("run-switch-linux");
            let lease_path = dir.0.join("leases.json");
            let linux_flag = dir.0.join("linux-mode");
            write_test_script(
                &dir,
                "docker",
                &format!(
                    "@echo off\r\nif \"%~1\"==\"context\" (echo desktop-linux\tnpipe:////./pipe/dockerDesktopLinuxEngine& exit /b 0)\r\nif \"%~1\"==\"info\" (if exist \"{flag}\" (echo linux& exit /b 0) else (echo windows& exit /b 0))\r\nif \"%~1\"==\"image\" exit /b 1\r\nexit /b 99\r\n",
                    flag = linux_flag.display()
                ),
                &format!(
                    "#!/bin/sh\nif [ \"$1\" = context ]; then printf 'desktop-linux\\tunix:///var/run/docker.sock\\n'; exit 0; fi\nif [ \"$1\" = info ]; then [ -f '{flag}' ] && echo linux || echo windows; exit 0; fi\nif [ \"$1\" = image ]; then exit 1; fi\nexit 99\n",
                    flag = linux_flag.display()
                ),
            );
            write_test_script(
                &dir,
                "DockerCli",
                &format!("@echo off\r\nif \"%~1\"==\"-SwitchLinuxEngine\" (echo ok>\"{flag}\"& exit /b 0)\r\nexit /b 1\r\n", flag = linux_flag.display()),
                &format!("#!/bin/sh\nif [ \"$1\" = -SwitchLinuxEngine ]; then echo ok > '{flag}'; exit 0; fi\nexit 1\n", flag = linux_flag.display()),
            );
            let cancel = CancellationToken::new();
            let res = run_setup_action_with_env(
                TemporarySetupActionId::SwitchDockerToLinux,
                || ToolSearch::from_directories([dir.0.clone()]),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(res.status.state, TemporarySearchState::NeedsImage);
        }

        {
            let dir = TestDir::new("run-remote-refuse");
            let lease_path = dir.0.join("leases.json");
            let (search, log) = install_fake_engine(
                &dir,
                &FakeEngineSpec {
                    name: "docker",
                    context_exit: 0,
                    context_out: "prod-ssh\tssh://ops@10.20.30.40",
                    info_exit: 0,
                    info_out: "linux",
                    image_cached: true,
                    pull_exit: 0,
                    run_exit: 0,
                    port_out: "",
                    rm_fail_times: 0,
                },
            );
            let cancel = CancellationToken::new();
            for action in [
                TemporarySetupActionId::InstallDockerDesktop,
                TemporarySetupActionId::StartDockerDesktop,
                TemporarySetupActionId::OpenDockerDownload,
            ] {
                let err = run_setup_action_with_env(
                    action,
                    || search.clone(),
                    &lease_path,
                    HostPlatform::Windows,
                    &cancel,
                    |_| Ok(()),
                )
                .unwrap_err();
                assert!(!err.is_empty());
            }
            let calls = fs::read_to_string(&log).unwrap_or_default();
            assert!(!calls.contains("context use"), "must never mutate global docker context: {calls}");
        }

        {
            let dir = TestDir::new("run-cancel-install");
            let lease_path = dir.0.join("leases.json");
            let started = dir.0.join("started");
            write_test_script(
                &dir,
                "winget",
                &format!(
                    "@echo off\r\necho running>\"{started}\"\r\nping -n 30 127.0.0.1 >nul\r\nexit /b 0\r\n",
                    started = started.display()
                ),
                &format!(
                    "#!/bin/sh\necho running > '{started}'\nsleep 30\nexit 0\n",
                    started = started.display()
                ),
            );
            let cancel = CancellationToken::new();
            let cancel_bg = cancel.clone();
            let dir_path = dir.0.clone();
            let lp = lease_path.clone();
            let handle = std::thread::spawn(move || {
                run_setup_action_with_env(
                    TemporarySetupActionId::InstallDockerDesktop,
                    || ToolSearch::from_directories([dir_path.clone()]),
                    &lp,
                    HostPlatform::Windows,
                    &cancel_bg,
                    |_| Ok(()),
                )
            });
            let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !started.exists() && std::time::Instant::now() < wait_deadline {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert!(started.exists(), "fake installer did not start");
            let t0 = std::time::Instant::now();
            cancel.cancel();
            let err = handle.join().unwrap().unwrap_err();
            assert!(err.to_ascii_lowercase().contains("canceled"), "{err}");
            assert!(t0.elapsed() < std::time::Duration::from_secs(5), "cancel took too long: {:?}", t0.elapsed());
        }
    }

    #[test]
    fn des337_podman_named_machine_resolution_and_guards() {
        use super::{
            HostPlatform, TemporarySetupActionId, TemporarySetupOutcomeKind,
            probe_status_with_search_for_platform, run_setup_action_with_env,
        };

        {
            let dir = TestDir::new("pm-single-named");
            let lease_path = dir.0.join("leases.json");
            let started_flag = dir.0.join("design-vm-started");
            let log = dir.0.join("pm.log");
            write_test_script(
                &dir,
                "podman",
                &format!(
                    "@echo off\r\necho %*>>\"{log}\"\r\nif \"%~1\"==\"system\" (echo design-vm\tssh://user@127.0.0.1:54321/run/user/1000/podman/podman.sock\t\ttrue& exit /b 0)\r\nif \"%~1\"==\"machine\" (\r\n  if \"%~2\"==\"list\" (if exist \"{flag}\" (echo design-vm*\ttrue) else (echo design-vm*\tfalse)& exit /b 0)\r\n  if \"%~2\"==\"start\" (\r\n    if \"%~3\"==\"--help\" (echo   --update-connection   Update default connection& exit /b 0)\r\n    if \"%~3\"==\"--update-connection=false\" if \"%~4\"==\"design-vm\" (echo ok>\"{flag}\"& exit /b 0)\r\n    >&2 echo Error: podman-machine-default: VM does not exist\r\n    exit /b 125\r\n  )\r\n)\r\nif \"%~1\"==\"info\" (if exist \"{flag}\" (echo linux& exit /b 0) else (exit /b 125))\r\nif \"%~1\"==\"image\" exit /b 1\r\nexit /b 99\r\n",
                    log = log.display(),
                    flag = started_flag.display()
                ),
                &format!(
                    "#!/bin/sh\necho \"$@\" >> '{log}'\nif [ \"$1\" = system ]; then printf 'design-vm\\tssh://user@127.0.0.1:54321/run/user/1000/podman/podman.sock\\t\\ttrue\\n'; exit 0; fi\nif [ \"$1\" = machine ]; then\n  if [ \"$2\" = list ]; then [ -f '{flag}' ] && printf 'design-vm*\\ttrue\\n' || printf 'design-vm*\\tfalse\\n'; exit 0; fi\n  if [ \"$2\" = start ]; then\n    if [ \"$3\" = --help ]; then echo '  --update-connection   Update default connection'; exit 0; fi\n    if [ \"$3\" = --update-connection=false ] && [ \"$4\" = design-vm ]; then echo ok > '{flag}'; exit 0; fi\n    echo 'Error: podman-machine-default: VM does not exist' >&2; exit 125\n  fi\nfi\nif [ \"$1\" = info ]; then [ -f '{flag}' ] && echo linux && exit 0; exit 125; fi\nif [ \"$1\" = image ]; then exit 1; fi\nexit 99\n",
                    log = log.display(),
                    flag = started_flag.display()
                ),
            );
            let search = ToolSearch::from_directories([dir.0.clone()]);
            let cancel = CancellationToken::new();
            let status = probe_status_with_search_for_platform(
                &search,
                &lease_path,
                HostPlatform::Windows,
                Some(&cancel),
            );
            assert_eq!(status.state, TemporarySearchState::DaemonStopped);
            let setup = status.setup.as_ref().expect("setup plan");
            assert_eq!(setup.options.len(), 1);
            assert!(setup.options[0].action_label.contains("design-vm"), "{}", setup.options[0].action_label);
            assert_eq!(setup.options[0].command_hint.as_deref(), Some("podman machine start design-vm"));

            let res = run_setup_action_with_env(
                TemporarySetupActionId::StartPodmanMachine,
                || ToolSearch::from_directories([dir.0.clone()]),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(res.outcome, TemporarySetupOutcomeKind::Completed);
            assert_eq!(res.status.state, TemporarySearchState::NeedsImage);
            assert!(!res.status.image_cached);
            let plog = fs::read_to_string(&log).unwrap();
            assert!(
                plog.contains("machine start")
                    && plog.contains("--update-connection=false")
                    && plog.contains("design-vm"),
                "{plog}"
            );
            assert!(!plog.contains("pull "), "must never auto-pull: {plog}");
        }

        {
            let dir = TestDir::new("pm-multi-inspect-match");
            let lease_path = dir.0.join("leases.json");
            let started_flag = dir.0.join("work-vm-started");
            let log = dir.0.join("pm.log");
            let inspect_work = r#"[{"Name":"work-vm","SSHConfig":{"Port":55555}}]"#;
            let inspect_other = r#"[{"Name":"other-vm","SSHConfig":{"Port":54444}}]"#;
            fs::write(dir.0.join("work-vm.json"), inspect_work).unwrap();
            fs::write(dir.0.join("other-vm.json"), inspect_other).unwrap();
            write_test_script(
                &dir,
                "podman",
                &format!(
                    "@echo off\r\necho %*>>\"{log}\"\r\nif \"%~1\"==\"system\" (echo custom-local\tssh://user@127.0.0.1:55555/run/podman/podman.sock\t\ttrue& exit /b 0)\r\nif \"%~1\"==\"machine\" (\r\n  if \"%~2\"==\"list\" (echo other-vm\tfalse& if exist \"{flag}\" (echo work-vm\ttrue) else (echo work-vm\tfalse)& exit /b 0)\r\n  if \"%~2\"==\"inspect\" (type \"{dir}\\%~3.json\"& exit /b 0)\r\n  if \"%~2\"==\"start\" (\r\n    if \"%~3\"==\"--help\" exit /b 1\r\n    if \"%~3\"==\"work-vm\" (echo ok>\"{flag}\"& exit /b 0)\r\n    exit /b 1\r\n  )\r\n)\r\nif \"%~1\"==\"info\" (if exist \"{flag}\" (echo linux& exit /b 0) else (exit /b 1))\r\nif \"%~1\"==\"image\" exit /b 1\r\nexit /b 99\r\n",
                    log = log.display(),
                    flag = started_flag.display(),
                    dir = dir.0.display()
                ),
                &format!(
                    "#!/bin/sh\necho \"$@\" >> '{log}'\nif [ \"$1\" = system ]; then printf 'custom-local\\tssh://user@127.0.0.1:55555/run/podman/podman.sock\\t\\ttrue\\n'; exit 0; fi\nif [ \"$1\" = machine ]; then\n  if [ \"$2\" = list ]; then printf 'other-vm\\tfalse\\n'; [ -f '{flag}' ] && printf 'work-vm\\ttrue\\n' || printf 'work-vm\\tfalse\\n'; exit 0; fi\n  if [ \"$2\" = inspect ]; then cat '{dir}/'\"$3\"'.json'; exit 0; fi\n  if [ \"$2\" = start ]; then\n    [ \"$3\" = --help ] && exit 1\n    if [ \"$3\" = work-vm ]; then echo ok > '{flag}'; exit 0; fi\n    exit 1\n  fi\nfi\nif [ \"$1\" = info ]; then [ -f '{flag}' ] && echo linux && exit 0; exit 1; fi\nif [ \"$1\" = image ]; then exit 1; fi\nexit 99\n",
                    log = log.display(),
                    flag = started_flag.display(),
                    dir = dir.0.display()
                ),
            );
            let cancel = CancellationToken::new();
            let res = run_setup_action_with_env(
                TemporarySetupActionId::StartPodmanMachine,
                || ToolSearch::from_directories([dir.0.clone()]),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(res.status.state, TemporarySearchState::NeedsImage);
            let plog = fs::read_to_string(&log).unwrap();
            assert!(plog.contains("machine start work-vm"), "{plog}");
        }

        {
            let dir = TestDir::new("pm-multi-ambiguous");
            let lease_path = dir.0.join("leases.json");
            let log = dir.0.join("pm.log");
            write_test_script(
                &dir,
                "podman",
                &format!(
                    "@echo off\r\necho %*>>\"{log}\"\r\nif \"%~1\"==\"system\" (echo mystery-conn\tssh://user@127.0.0.1:51111/run/podman.sock\t\ttrue& exit /b 0)\r\nif \"%~1\"==\"machine\" (\r\n  if \"%~2\"==\"list\" (echo vm-a\tfalse& echo vm-b\tfalse& exit /b 0)\r\n  exit /b 1\r\n)\r\nif \"%~1\"==\"info\" exit /b 1\r\nexit /b 99\r\n",
                    log = log.display()
                ),
                &format!(
                    "#!/bin/sh\necho \"$@\" >> '{log}'\nif [ \"$1\" = system ]; then printf 'mystery-conn\\tssh://user@127.0.0.1:51111/run/podman.sock\\t\\ttrue\\n'; exit 0; fi\nif [ \"$1\" = machine ]; then [ \"$2\" = list ] && printf 'vm-a\\tfalse\\nvm-b\\tfalse\\n' && exit 0; exit 1; fi\nif [ \"$1\" = info ]; then exit 1; fi\nexit 99\n",
                    log = log.display()
                ),
            );
            let search = ToolSearch::from_directories([dir.0.clone()]);
            let cancel = CancellationToken::new();
            let status = probe_status_with_search_for_platform(
                &search,
                &lease_path,
                HostPlatform::Windows,
                Some(&cancel),
            );
            let setup = status.setup.as_ref().unwrap();
            assert!(setup.options.is_empty(), "ambiguous machines must hide Start button");
            assert!(setup.guidance.as_deref().is_some_and(|g| g.contains("vm-a") && g.contains("vm-b")));

            let err = run_setup_action_with_env(
                TemporarySetupActionId::StartPodmanMachine,
                || search.clone(),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            )
            .unwrap_err();
            assert!(err.contains("vm-a") && err.contains("vm-b"), "{err}");
            let plog = fs::read_to_string(&log).unwrap();
            assert!(!plog.contains("machine start") && !plog.contains("machine init"), "{plog}");
        }

        {
            let dir = TestDir::new("pm-unrelated-active");
            let lease_path = dir.0.join("leases.json");
            let log = dir.0.join("pm.log");
            write_test_script(
                &dir,
                "podman",
                &format!(
                    "@echo off\r\necho %*>>\"{log}\"\r\nif \"%~1\"==\"system\" (echo design-vm\tssh://user@127.0.0.1:54321/run/podman.sock\t\ttrue& exit /b 0)\r\nif \"%~1\"==\"machine\" (\r\n  if \"%~2\"==\"list\" (echo design-vm\tfalse& echo other-active\ttrue& exit /b 0)\r\n  exit /b 1\r\n)\r\nif \"%~1\"==\"info\" exit /b 1\r\nexit /b 99\r\n",
                    log = log.display()
                ),
                &format!(
                    "#!/bin/sh\necho \"$@\" >> '{log}'\nif [ \"$1\" = system ]; then printf 'design-vm\\tssh://user@127.0.0.1:54321/run/podman.sock\\t\\ttrue\\n'; exit 0; fi\nif [ \"$1\" = machine ]; then [ \"$2\" = list ] && printf 'design-vm\\tfalse\\nother-active\\ttrue\\n' && exit 0; exit 1; fi\nif [ \"$1\" = info ]; then exit 1; fi\nexit 99\n",
                    log = log.display()
                ),
            );
            let search = ToolSearch::from_directories([dir.0.clone()]);
            let cancel = CancellationToken::new();
            let status = probe_status_with_search_for_platform(
                &search,
                &lease_path,
                HostPlatform::Windows,
                Some(&cancel),
            );
            let setup = status.setup.as_ref().unwrap();
            assert!(setup.options.is_empty(), "unrelated active machine must hide Start button");
            assert!(setup.guidance.as_deref().is_some_and(|g| g.contains("other-active") && g.contains("design-vm")));

            let err = run_setup_action_with_env(
                TemporarySetupActionId::StartPodmanMachine,
                || search.clone(),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            )
            .unwrap_err();
            assert!(err.contains("other-active") && err.contains("design-vm"), "{err}");
            let plog = fs::read_to_string(&log).unwrap();
            assert!(!plog.contains("machine start") && !plog.contains("machine init"), "{plog}");
        }
    }

    #[test]
    fn des337_podman_endpoint_uri_precedence_and_no_default_guidance() {
        use super::{
            HostPlatform, TemporarySetupActionId, probe_status_with_search_for_platform,
            run_setup_action_with_env,
        };
        {
            let dir = TestDir::new("pm-alias-collision");
            let lease_path = dir.0.join("leases.json");
            let log = dir.0.join("pm.log");
            let started_flag = dir.0.join("other-started");
            fs::write(
                dir.0.join("design-vm.json"),
                r#"[{"Name":"design-vm","SSHConfig":{"Port":54321}}]"#,
            )
            .unwrap();
            fs::write(
                dir.0.join("other-vm.json"),
                r#"[{"Name":"other-vm","SSHConfig":{"Port":55222}}]"#,
            )
            .unwrap();
            write_test_script(
                &dir,
                "podman",
                &format!(
                    "@echo off\r\necho %*>>\"{log}\"\r\nif \"%~1\"==\"system\" (echo design-vm\tssh://user@127.0.0.1:55222/run/podman/podman.sock\t\ttrue& exit /b 0)\r\nif \"%~1\"==\"machine\" (\r\n  if \"%~2\"==\"list\" (\r\n    echo design-vm\tfalse\r\n    if exist \"{flag}\" (echo other-vm\ttrue) else (echo other-vm\tfalse)\r\n    exit /b 0\r\n  )\r\n  if \"%~2\"==\"inspect\" (type \"{dir}\\%~3.json\"& exit /b 0)\r\n  if \"%~2\"==\"start\" (\r\n    if \"%~3\"==\"--help\" (echo --update-connection& exit /b 0)\r\n    if \"%~3\"==\"--update-connection=false\" if \"%~4\"==\"other-vm\" (echo ok>\"{flag}\"& exit /b 0)\r\n    exit /b 1\r\n  )\r\n)\r\nif \"%~1\"==\"info\" (if exist \"{flag}\" (echo linux& exit /b 0) else (exit /b 1))\r\nif \"%~1\"==\"image\" exit /b 1\r\nexit /b 99\r\n",
                    log = log.display(),
                    flag = started_flag.display(),
                    dir = dir.0.display()
                ),
                &format!(
                    "#!/bin/sh\necho \"$@\" >> '{log}'\nif [ \"$1\" = system ]; then printf 'design-vm\\tssh://user@127.0.0.1:55222/run/podman/podman.sock\\t\\ttrue\\n'; exit 0; fi\nif [ \"$1\" = machine ]; then\n  if [ \"$2\" = list ]; then printf 'design-vm\\tfalse\\n'; [ -f '{flag}' ] && printf 'other-vm\\ttrue\\n' || printf 'other-vm\\tfalse\\n'; exit 0; fi\n  if [ \"$2\" = inspect ]; then cat '{dir}/'\"$3\"'.json'; exit 0; fi\n  if [ \"$2\" = start ]; then\n    [ \"$3\" = --help ] && echo --update-connection && exit 0\n    if [ \"$3\" = --update-connection=false ] && [ \"$4\" = other-vm ]; then echo ok > '{flag}'; exit 0; fi\n    exit 1\n  fi\nfi\nif [ \"$1\" = info ]; then [ -f '{flag}' ] && echo linux && exit 0; exit 1; fi\nif [ \"$1\" = image ]; then exit 1; fi\nexit 99\n",
                    log = log.display(),
                    flag = started_flag.display(),
                    dir = dir.0.display()
                ),
            );
            let search = ToolSearch::from_directories([dir.0.clone()]);
            let cancel = CancellationToken::new();
            let status = probe_status_with_search_for_platform(
                &search,
                &lease_path,
                HostPlatform::Windows,
                Some(&cancel),
            );
            let setup = status.setup.as_ref().unwrap();
            assert_eq!(setup.options.len(), 1);
            assert!(
                setup.options[0].action_label.contains("other-vm"),
                "must advertise inspected target other-vm, got: {}",
                setup.options[0].action_label
            );

            let res = run_setup_action_with_env(
                TemporarySetupActionId::StartPodmanMachine,
                || search.clone(),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            )
            .unwrap();
            assert_eq!(res.status.state, TemporarySearchState::NeedsImage);
            let plog = fs::read_to_string(&log).unwrap().replace('"', "");
            assert!(plog.contains("machine start --update-connection=false other-vm"), "{plog}");
            assert!(!plog.contains("machine start --update-connection=false design-vm"), "{plog}");
        }

        {
            let dir = TestDir::new("pm-alias-contradicted");
            let lease_path = dir.0.join("leases.json");
            let log = dir.0.join("pm.log");
            fs::write(
                dir.0.join("design-vm.json"),
                r#"[{"Name":"design-vm","SSHConfig":{"Port":54321}}]"#,
            )
            .unwrap();
            fs::write(
                dir.0.join("other-vm.json"),
                r#"[{"Name":"other-vm","SSHConfig":{"Port":55222}}]"#,
            )
            .unwrap();
            write_test_script(
                &dir,
                "podman",
                &format!(
                    "@echo off\r\necho %*>>\"{log}\"\r\nif \"%~1\"==\"system\" (echo design-vm\tssh://user@127.0.0.1:59999/run/podman/podman.sock\t\ttrue& exit /b 0)\r\nif \"%~1\"==\"machine\" (\r\n  if \"%~2\"==\"list\" (echo design-vm\tfalse& echo other-vm\tfalse& exit /b 0)\r\n  if \"%~2\"==\"inspect\" (type \"{dir}\\%~3.json\"& exit /b 0)\r\n  exit /b 1\r\n)\r\nif \"%~1\"==\"info\" exit /b 1\r\nexit /b 99\r\n",
                    log = log.display(),
                    dir = dir.0.display()
                ),
                &format!(
                    "#!/bin/sh\necho \"$@\" >> '{log}'\nif [ \"$1\" = system ]; then printf 'design-vm\\tssh://user@127.0.0.1:59999/run/podman/podman.sock\\t\\ttrue\\n'; exit 0; fi\nif [ \"$1\" = machine ]; then\n  [ \"$2\" = list ] && printf 'design-vm\\tfalse\\nother-vm\\tfalse\\n' && exit 0\n  [ \"$2\" = inspect ] && cat '{dir}/'\"$3\"'.json' && exit 0\n  exit 1\nfi\nif [ \"$1\" = info ]; then exit 1; fi\nexit 99\n",
                    log = log.display(),
                    dir = dir.0.display()
                ),
            );
            let search = ToolSearch::from_directories([dir.0.clone()]);
            let cancel = CancellationToken::new();
            let status = probe_status_with_search_for_platform(
                &search,
                &lease_path,
                HostPlatform::Windows,
                Some(&cancel),
            );
            assert!(status.setup.as_ref().unwrap().options.is_empty());
            assert!(run_setup_action_with_env(
                TemporarySetupActionId::StartPodmanMachine,
                || search.clone(),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            )
            .is_err());
            let plog = fs::read_to_string(&log).unwrap();
            assert!(!plog.contains("machine start"), "{plog}");
        }

        {
            let dir = TestDir::new("pm-no-default-conn");
            let lease_path = dir.0.join("leases.json");
            let log = dir.0.join("pm.log");
            write_test_script(
                &dir,
                "podman",
                &format!(
                    "@echo off\r\necho %*>>\"{log}\"\r\nif \"%~1\"==\"system\" (echo design-vm\tssh://user@127.0.0.1:54321/run/podman/podman.sock\t\tfalse& exit /b 0)\r\nif \"%~1\"==\"machine\" (\r\n  if \"%~2\"==\"list\" (echo design-vm\tfalse& exit /b 0)\r\n  exit /b 1\r\n)\r\nif \"%~1\"==\"info\" exit /b 1\r\nexit /b 99\r\n",
                    log = log.display()
                ),
                &format!(
                    "#!/bin/sh\necho \"$@\" >> '{log}'\nif [ \"$1\" = system ]; then printf 'design-vm\\tssh://user@127.0.0.1:54321/run/podman/podman.sock\\t\\tfalse\\n'; exit 0; fi\nif [ \"$1\" = machine ]; then [ \"$2\" = list ] && printf 'design-vm\\tfalse\\n' && exit 0; exit 1; fi\nif [ \"$1\" = info ]; then exit 1; fi\nexit 99\n",
                    log = log.display()
                ),
            );
            let search = ToolSearch::from_directories([dir.0.clone()]);
            let cancel = CancellationToken::new();
            let status = probe_status_with_search_for_platform(
                &search,
                &lease_path,
                HostPlatform::Windows,
                Some(&cancel),
            );
            let setup = status.setup.as_ref().unwrap();
            assert!(setup.options.is_empty(), "missing default connection must hide Start button");
            assert!(
                setup
                    .guidance
                    .as_deref()
                    .is_some_and(|g| g.contains("podman system connection default")),
                "must guide explicit default selection without global rewrite: {:?}",
                setup.guidance
            );
            assert!(run_setup_action_with_env(
                TemporarySetupActionId::StartPodmanMachine,
                || search.clone(),
                &lease_path,
                HostPlatform::Windows,
                &cancel,
                |_| Ok(()),
            )
            .is_err());
            let plog = fs::read_to_string(&log).unwrap();
            assert!(!plog.contains("machine start") && !plog.contains("machine init"), "{plog}");
        }
    }
}
