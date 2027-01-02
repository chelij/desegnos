use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{AUTHORIZATION, CONNECTION, CONTENT_TYPE, ORIGIN};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::watch;
use uuid::Uuid;

use crate::host::{AppHandle, Manager, State};
use crate::native_error::{NativeErrorKind, NativeFailure};
use crate::native_files::{LockExt, SMALL_RECORD_BYTES, read_json, write_json};

const SETTINGS_FILE: &str = "mcp-settings.json";
const DISCOVERY_FILE: &str = "mcp-server.json";
const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024;

pub(crate) type McpAuthCheck = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

struct McpAuthGate {
    generation: u64,
    active: bool,
    token: String,
}

struct AtomicCounterGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for AtomicCounterGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::SeqCst);
    }
}

struct ListenerDoneGuard {
    done: Arc<AtomicBool>,
}

impl Drop for ListenerDoneGuard {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpSettingsFile {
    enabled: bool,
}

impl Default for McpSettingsFile {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpDiscoveryFile {
    pub url: String,
    pub token: String,
    pub pid: u32,
    pub version: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpSettingsView {
    pub enabled: bool,
    pub running: bool,
    pub url: Option<String>,
    pub token: Option<String>,
    pub stdio_binary_path: String,
    pub tool_count: usize,
    pub error: Option<String>,
}

struct RunningServer {
    addr: SocketAddr,
    gate: Arc<Mutex<McpAuthGate>>,
    shutdown: watch::Sender<bool>,
    active_conns: Arc<AtomicUsize>,
    in_flight: Arc<AtomicUsize>,
    listener_done: Arc<AtomicBool>,
}

pub(crate) struct McpServerState {
    data_dir: PathBuf,
    enabled: bool,
    next_generation: u64,
    running: Option<RunningServer>,
    last_error: Option<String>,
}

pub type McpState<'a> = State<'a, Mutex<McpServerState>>;

async fn wait_for_shutdown(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

fn generate_token() -> String {
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    format!("{}{}", a.simple(), b.simple())
}

fn stdio_binary_path() -> String {
    let name = if cfg!(windows) {
        "desegnos-mcp.exe"
    } else {
        "desegnos-mcp"
    };
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(name)))
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| name.to_owned())
}

fn origin_is_allowed(origin: &str) -> bool {
    let lower = origin.trim().to_ascii_lowercase();
    lower.starts_with("http://127.0.0.1:")
        || lower == "http://127.0.0.1"
        || lower.starts_with("http://localhost:")
        || lower == "http://localhost"
        || lower.starts_with("http://[::1]:")
        || lower == "http://[::1]"
}

fn write_discovery_file(data_dir: &Path, url: &str, token: &str) -> Result<(), String> {
    let info = McpDiscoveryFile {
        url: url.to_owned(),
        token: token.to_owned(),
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    let path = data_dir.join(DISCOVERY_FILE);
    write_json(&path, &info, SMALL_RECORD_BYTES, "MCP server discovery")
        .map_err(|e| e.to_string())
}

fn remove_discovery_file(data_dir: &Path) {
    let _ = std::fs::remove_file(data_dir.join(DISCOVERY_FILE));
    let _ = std::fs::remove_file(data_dir.join(format!("{DISCOVERY_FILE}.previous")));
}

fn load_enabled_setting(data_dir: &Path) -> bool {
    let path = data_dir.join(SETTINGS_FILE);
    if !path.exists() {
        return true;
    }
    read_json::<McpSettingsFile>(&path, SMALL_RECORD_BYTES, "MCP settings")
        .map(|s| s.enabled)
        .unwrap_or(true)
}

fn save_enabled_setting(data_dir: &Path, enabled: bool) -> Result<(), String> {
    let path = data_dir.join(SETTINGS_FILE);
    write_json(
        &path,
        &McpSettingsFile { enabled },
        SMALL_RECORD_BYTES,
        "MCP settings",
    )
    .map_err(|e| e.to_string())
}

impl McpServerState {
    pub(crate) fn initialize(app: &AppHandle, data_dir: PathBuf) -> Self {
        let enabled = load_enabled_setting(&data_dir);
        let mut state = Self {
            data_dir,
            enabled,
            next_generation: 0,
            running: None,
            last_error: None,
        };
        if enabled {
            if let Err(err) = state.start_locked(app.clone()) {
                state.enabled = false;
                state.last_error = Some(err);
            }
        } else {
            remove_discovery_file(&state.data_dir);
        }
        state
    }

    pub(crate) fn view(&self) -> McpSettingsView {
        let (running, url, token) = match &self.running {
            Some(srv) => {
                let gate = srv.gate.locked();
                if gate.active {
                    (
                        true,
                        Some(format!("http://{}/mcp", srv.addr)),
                        Some(gate.token.clone()),
                    )
                } else {
                    (false, None, None)
                }
            }
            None => (false, None, None),
        };
        McpSettingsView {
            enabled: self.enabled,
            running,
            url,
            token,
            stdio_binary_path: stdio_binary_path(),
            tool_count: crate::mcp_tools::mcp_tool_definitions().len(),
            error: self.last_error.clone(),
        }
    }

    fn start_locked(&mut self, app: AppHandle) -> Result<(), String> {
        if self.running.is_some() {
            return Ok(());
        }
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0")
            .map_err(|_| "Desegnos could not bind a localhost port for the MCP server.".to_owned())?;
        std_listener
            .set_nonblocking(true)
            .map_err(|_| "Desegnos could not configure the MCP listener.".to_owned())?;
        let addr = std_listener
            .local_addr()
            .map_err(|_| "Desegnos could not read the MCP listener address.".to_owned())?;
        self.next_generation = self.next_generation.saturating_add(1);
        let generation = self.next_generation;
        let token_str = generate_token();
        let gate = Arc::new(Mutex::new(McpAuthGate {
            generation,
            active: true,
            token: token_str.clone(),
        }));
        let url = format!("http://{addr}/mcp");
        write_discovery_file(&self.data_dir, &url, &token_str)?;
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let active_conns = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let listener_done = Arc::new(AtomicBool::new(false));
        let gate_for_task = gate.clone();
        let active_conns_for_task = active_conns.clone();
        let in_flight_for_task = in_flight.clone();
        let listener_done_for_task = listener_done.clone();
        crate::host::async_runtime::spawn(async move {
            let _done_guard = ListenerDoneGuard {
                done: listener_done_for_task,
            };
            let Ok(listener) = TcpListener::from_std(std_listener) else {
                return;
            };
            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    accept = listener.accept() => {
                        let Ok((stream, _)) = accept else {
                            continue;
                        };
                        if *shutdown_rx.borrow() {
                            drop(stream);
                            break;
                        }
                        let app_conn = app.clone();
                        let gate_conn = gate_for_task.clone();
                        let in_flight_conn = in_flight_for_task.clone();
                        let mut conn_shutdown = shutdown_rx.clone();
                        let active_conns_c = active_conns_for_task.clone();
                        active_conns_c.fetch_add(1, Ordering::SeqCst);
                        tokio::spawn(async move {
                            let _conn_guard = AtomicCounterGuard {
                                counter: active_conns_c,
                            };
                            let io = TokioIo::new(stream);
                            let service = service_fn(move |req| {
                                handle_http_request(
                                    app_conn.clone(),
                                    gate_conn.clone(),
                                    generation,
                                    in_flight_conn.clone(),
                                    req,
                                )
                            });
                            let mut conn =
                                std::pin::pin!(http1::Builder::new().serve_connection(io, service));
                            tokio::select! {
                                biased;
                                _ = wait_for_shutdown(&mut conn_shutdown) => {
                                    conn.as_mut().graceful_shutdown();
                                    let _ = tokio::time::timeout(
                                        Duration::from_millis(150),
                                        conn,
                                    )
                                    .await;
                                }
                                _ = &mut conn => {}
                            }
                        });
                    }
                }
            }
        });
        self.running = Some(RunningServer {
            addr,
            gate,
            shutdown: shutdown_tx,
            active_conns,
            in_flight,
            listener_done,
        });
        self.last_error = None;
        Ok(())
    }

    pub(crate) fn stop_locked(&mut self) {
        remove_discovery_file(&self.data_dir);
        if let Some(srv) = self.running.take() {
            {
                let mut gate = srv.gate.locked();
                gate.active = false;
                gate.token.clear();
            }
            let _ = srv.shutdown.send(true);
            let deadline = Instant::now() + Duration::from_millis(400);
            while Instant::now() < deadline {
                if srv.listener_done.load(Ordering::SeqCst)
                    && srv.active_conns.load(Ordering::SeqCst) == 0
                    && srv.in_flight.load(Ordering::SeqCst) == 0
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    pub(crate) fn rotate_token_locked(&mut self) -> Result<(), String> {
        let Some(srv) = &self.running else {
            return Err("Start the MCP server before regenerating its token.".into());
        };
        let next_token = generate_token();
        {
            let mut gate = srv.gate.locked();
            if !gate.active {
                return Err("Start the MCP server before regenerating its token.".into());
            }
            gate.token = next_token.clone();
        }
        let url = format!("http://{}/mcp", srv.addr);
        write_discovery_file(&self.data_dir, &url, &next_token)?;
        Ok(())
    }
}

pub(crate) fn shutdown(app: &AppHandle) {
    crate::mcp_ui_bridge::cancel_all(app, "Desegnos is shutting down.");
    if let Some(state) = app.try_state::<Mutex<McpServerState>>() {
        state.locked().stop_locked();
    }
}

pub fn get_mcp_settings(state: McpState<'_>) -> Result<McpSettingsView, NativeFailure> {
    NativeErrorKind::Command.run(|| -> Result<McpSettingsView, String> { Ok(state.locked().view()) })
}

pub fn set_mcp_enabled(
    app: AppHandle,
    state: McpState<'_>,
    enabled: bool,
) -> Result<McpSettingsView, NativeFailure> {
    NativeErrorKind::Command.run(|| -> Result<McpSettingsView, String> {
        let mut guard = state.locked();
        if enabled {
            if let Err(err) = guard.start_locked(app.clone()) {
                guard.enabled = false;
                guard.last_error = Some(err);
                return Ok(guard.view());
            }
            if let Err(err) = save_enabled_setting(&guard.data_dir, true) {
                guard.stop_locked();
                guard.enabled = false;
                guard.last_error = Some(err);
                return Ok(guard.view());
            }
            guard.enabled = true;
            guard.last_error = None;
        } else {
            guard.stop_locked();
            crate::mcp_ui_bridge::cancel_all(
                &app,
                "MCP server was disabled while the request was running.",
            );
            guard.enabled = false;
            if let Err(err) = save_enabled_setting(&guard.data_dir, false) {
                guard.last_error = Some(err);
                return Ok(guard.view());
            }
            guard.last_error = None;
        }
        Ok(guard.view())
    })
}

pub fn rotate_mcp_token(state: McpState<'_>) -> Result<McpSettingsView, NativeFailure> {
    NativeErrorKind::Command.run(|| -> Result<McpSettingsView, String> {
        let mut guard = state.locked();
        guard.rotate_token_locked()?;
        Ok(guard.view())
    })
}

include!(concat!(env!("OUT_DIR"), "/gpui_rpc_mcp_server.rs"));

fn json_response(status: StatusCode, body: Value, session_id: Option<&str>) -> Response<Full<Bytes>> {
    json_response_with_close(status, body, session_id, false)
}

fn json_response_with_close(
    status: StatusCode,
    body: Value,
    session_id: Option<&str>,
    close: bool,
) -> Response<Full<Bytes>> {
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    let mut builder = Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json");
    if let Some(sid) = session_id {
        builder = builder.header("Mcp-Session-Id", sid);
    }
    if close {
        builder = builder.header(CONNECTION, "close");
    }
    builder
        .body(Full::new(Bytes::from(bytes)))
        .expect("valid HTTP response")
}

fn empty_response(status: StatusCode) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .body(Full::new(Bytes::new()))
        .expect("valid HTTP response")
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn gate_allows(gate: &Arc<Mutex<McpAuthGate>>, expected_generation: u64, presented: &str) -> bool {
    let guard = gate.locked();
    guard.active
        && guard.generation == expected_generation
        && !guard.token.is_empty()
        && constant_time_eq(presented, &guard.token)
}

async fn handle_http_request(
    app: AppHandle,
    gate: Arc<Mutex<McpAuthGate>>,
    expected_generation: u64,
    in_flight: Arc<AtomicUsize>,
    req: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    in_flight.fetch_add(1, Ordering::SeqCst);
    let _in_flight_guard = AtomicCounterGuard { counter: in_flight };
    if req.uri().path() != "/mcp" {
        return Ok(json_response(
            StatusCode::NOT_FOUND,
            json!({ "error": "Not found" }),
            None,
        ));
    }
    if let Some(origin) = req.headers().get(ORIGIN).and_then(|v| v.to_str().ok())
        && !origin_is_allowed(origin)
    {
        return Ok(json_response_with_close(
            StatusCode::FORBIDDEN,
            json!({ "error": "Origin not allowed" }),
            None,
            true,
        ));
    }
    let presented_token = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|s| s.trim().to_owned());
    let Some(presented) = presented_token else {
        return Ok(json_response_with_close(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "Invalid or missing bearer token" }),
            None,
            true,
        ));
    };
    if !gate_allows(&gate, expected_generation, &presented) {
        return Ok(json_response_with_close(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "MCP access is disabled or the bearer token is invalid." }),
            None,
            true,
        ));
    }
    let gate_for_auth = gate.clone();
    let presented_for_auth = presented.clone();
    let auth_check: McpAuthCheck = Arc::new(move || {
        if gate_allows(&gate_for_auth, expected_generation, &presented_for_auth) {
            Ok(())
        } else {
            Err("MCP access was disabled or the bearer token changed.".into())
        }
    });
    match *req.method() {
        Method::DELETE => Ok(empty_response(StatusCode::NO_CONTENT)),
        Method::GET => Ok(empty_response(StatusCode::METHOD_NOT_ALLOWED)),
        Method::POST => {
            let incoming_session = req
                .headers()
                .get("mcp-session-id")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);
            let collected = match req.into_body().collect().await {
                Ok(c) => c.to_bytes(),
                Err(_) => {
                    return Ok(json_response(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "jsonrpc": "2.0",
                            "id": null,
                            "error": { "code": -32700, "message": "Could not read request body." }
                        }),
                        None,
                    ));
                }
            };
            if auth_check().is_err() {
                return Ok(json_response_with_close(
                    StatusCode::UNAUTHORIZED,
                    json!({ "error": "MCP access was disabled or the bearer token changed." }),
                    None,
                    true,
                ));
            }
            if collected.len() > MAX_REQUEST_BYTES {
                return Ok(json_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({
                        "jsonrpc": "2.0",
                        "id": null,
                        "error": { "code": -32600, "message": "Request body too large." }
                    }),
                    None,
                ));
            }
            let payload: Value = match serde_json::from_slice(&collected) {
                Ok(v) => v,
                Err(_) => {
                    return Ok(json_response(
                        StatusCode::BAD_REQUEST,
                        json!({
                            "jsonrpc": "2.0",
                            "id": null,
                            "error": { "code": -32700, "message": "Invalid JSON-RPC payload." }
                        }),
                        None,
                    ));
                }
            };
            let (maybe_reply, session_id) =
                handle_jsonrpc_message(&app, payload, incoming_session, auth_check.clone()).await;
            if auth_check().is_err() {
                return Ok(json_response_with_close(
                    StatusCode::UNAUTHORIZED,
                    json!({ "error": "MCP access was disabled or the bearer token changed." }),
                    None,
                    true,
                ));
            }
            match maybe_reply {
                Some(reply) => Ok(json_response(StatusCode::OK, reply, session_id.as_deref())),
                None => Ok(empty_response(StatusCode::ACCEPTED)),
            }
        }
        _ => Ok(empty_response(StatusCode::METHOD_NOT_ALLOWED)),
    }
}

async fn handle_jsonrpc_message(
    app: &AppHandle,
    msg: Value,
    incoming_session: Option<String>,
    auth_check: McpAuthCheck,
) -> (Option<Value>, Option<String>) {
    let method = msg["method"].as_str().unwrap_or_default();
    let id = msg.get("id").cloned();
    if id.is_none() {
        return (None, incoming_session);
    }
    let id = id.unwrap_or(Value::Null);
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
    match method {
        "initialize" => {
            let sid = incoming_session.unwrap_or_else(|| Uuid::new_v4().to_string());
            let reply = json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "desegnos",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }
            });
            (Some(reply), Some(sid))
        }
        "ping" => (
            Some(json!({ "jsonrpc": "2.0", "id": id, "result": {} })),
            incoming_session,
        ),
        "tools/list" => {
            let tools = crate::mcp_tools::mcp_tool_definitions();
            (
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "tools": tools }
                })),
                incoming_session,
            )
        }
        "tools/call" => {
            let Some(name) = params["name"].as_str() else {
                return (
                    Some(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": "Missing tool 'name'." }
                    })),
                    incoming_session,
                );
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let result =
                crate::mcp_tools::execute_mcp_tool(app, name, &args, Some(auth_check)).await;
            let mut content = vec![json!({
                "type": "text",
                "text": result.text,
            })];
            if let Some(png_b64) = result.image_png_base64 {
                content.push(json!({
                    "type": "image",
                    "data": png_b64,
                    "mimeType": "image/png",
                }));
            }
            (
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": content,
                        "isError": result.is_error,
                    }
                })),
                incoming_session,
            )
        }
        "resources/list" => {
            let resources = crate::mcp_tools::list_mcp_resources(app);
            (
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "resources": resources }
                })),
                incoming_session,
            )
        }
        "resources/read" => {
            let Some(uri) = params["uri"].as_str() else {
                return (
                    Some(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32602, "message": "Missing resource 'uri'." }
                    })),
                    incoming_session,
                );
            };
            match crate::mcp_tools::read_mcp_resource(app, uri) {
                Ok((mime, text)) => (
                    Some(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "contents": [{
                                "uri": uri,
                                "mimeType": mime,
                                "text": text,
                            }]
                        }
                    })),
                    incoming_session,
                ),
                Err(err) => (
                    Some(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32002, "message": err }
                    })),
                    incoming_session,
                ),
            }
        }
        other => (
            Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {other}") }
            })),
            incoming_session,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn des365_mcp_http_server_enforces_auth_origin_and_executes_live_tools() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let dir = std::env::temp_dir().join(format!("desegnos-mcp-http-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let app = AppHandle::new();
            let (tx, rx) = std::sync::mpsc::channel();
            app.set_event_sink(tx, std::sync::Arc::new(|| {}));
            app.manage(crate::data_location::DataDirectory::for_test(dir.clone()));
            let project = desegnos_core::Project::new(
                "MCP Live Test".into(),
                desegnos_core::Viewport { width: 1440, height: 900 },
                desegnos_core::Appearance::Dark,
            )
            .unwrap();
            let project_path = dir.join("mcp-live-test.desegnos");
            let db = desegnos_storage::ProjectDatabase::create(&project_path, &project, 0).unwrap();
            drop(db);
            let ws = crate::workspace::Workspace::initialize(&app, dir.clone()).unwrap();
            app.manage(Mutex::new(ws));
            app.manage(Mutex::new(crate::inline_edit::InlineEditState::default()));
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            crate::workspace::open_project(
                app.clone(),
                ws_state,
                None,
                Some(project_path),
                Some(true),
            )
            .await
            .unwrap_or_else(|e| panic!("open_project failed: {}", e.message));
            let server_state = McpServerState::initialize(&app, dir.clone());
            let view = server_state.view();
            assert!(view.running);
            let url = view.url.clone().unwrap();
            let token = view.token.clone().unwrap();
            app.manage(Mutex::new(server_state));

            let client = reqwest::Client::new();
            let unauth = client
                .post(&url)
                .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
                .send()
                .await
                .unwrap();
            assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

            let bad_origin = client
                .post(&url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header(ORIGIN, "https://evil.example")
                .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
                .send()
                .await
                .unwrap();
            assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

            let init_resp = client
                .post(&url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "protocolVersion": MCP_PROTOCOL_VERSION, "capabilities": {}, "clientInfo": { "name": "test", "version": "1.0" } }
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(init_resp.status(), StatusCode::OK);
            let session_id = init_resp
                .headers()
                .get("mcp-session-id")
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            let init_json: Value = init_resp.json().await.unwrap();
            assert_eq!(init_json["result"]["serverInfo"]["name"], json!("desegnos"));

            let list_json: Value = client
                .post(&url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header("Mcp-Session-Id", &session_id)
                .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let tools = list_json["result"]["tools"].as_array().unwrap();
            assert!(tools.iter().any(|t| t["name"] == "create_page"));
            assert!(tools.iter().any(|t| t["name"] == "patch_code"));
            assert!(tools.iter().any(|t| t["name"] == "capture_screenshot"));

            let create_json: Value = client
                .post(&url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header("Mcp-Session-Id", &session_id)
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "create_page",
                        "arguments": { "name": "About", "html": "<div class=\"hero\" data-d=\"22222222-2222-4222-8222-222222222222\">About us</div>" }
                    }
                }))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(create_json["result"]["isError"], json!(false));
            let event = rx.try_recv().expect("MCP mutation must emit workspace-updated");
            assert_eq!(event.0, "workspace-updated");

            let undo_json: Value = client
                .post(&url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header("Mcp-Session-Id", &session_id)
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": { "name": "undo", "arguments": {} }
                }))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(undo_json["result"]["isError"], json!(false));
            let home_page_id = {
                let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
                let ws = ws_state.locked();
                assert_eq!(ws.project().unwrap().pages.len(), 1);
                ws.project().unwrap().pages[0].id
            };

            let keep_alive_client = reqwest::Client::builder()
                .pool_max_idle_per_host(1)
                .pool_idle_timeout(Duration::from_secs(60))
                .build()
                .unwrap();
            let before_disable: Value = keep_alive_client
                .post(&url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header("Mcp-Session-Id", &session_id)
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {
                        "name": "update_page",
                        "arguments": { "pageId": home_page_id, "name": "Before Disable" }
                    }
                }))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(before_disable["result"]["isError"], json!(false));
            let rev_before_disable = {
                let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
                ws_state.locked().project().unwrap().revision
            };

            let disabled_view = set_mcp_enabled(
                app.clone(),
                app.state::<Mutex<McpServerState>>(),
                false,
            )
            .unwrap_or_else(|e| panic!("disable failed: {}", e.message));
            assert!(!disabled_view.enabled);
            assert!(!disabled_view.running);
            assert!(!dir.join(DISCOVERY_FILE).exists());

            let after_disable = keep_alive_client
                .post(&url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .header("Mcp-Session-Id", &session_id)
                .json(&json!({
                    "jsonrpc": "2.0",
                    "id": 6,
                    "method": "tools/call",
                    "params": {
                        "name": "update_page",
                        "arguments": { "pageId": home_page_id, "name": "Mutated After Disable" }
                    }
                }))
                .send()
                .await;
            if let Ok(resp) = after_disable {
                assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
            }
            {
                let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
                let ws = ws_state.locked();
                assert_eq!(ws.project().unwrap().revision, rev_before_disable);
                assert_eq!(ws.project().unwrap().pages[0].name, "Before Disable");
            }

            let reenabled = set_mcp_enabled(
                app.clone(),
                app.state::<Mutex<McpServerState>>(),
                true,
            )
            .unwrap_or_else(|e| panic!("reenable failed: {}", e.message));
            assert!(reenabled.running);
            let new_url = reenabled.url.clone().unwrap();
            let new_token = reenabled.token.clone().unwrap();
            assert_ne!(new_token, token);
            let old_token_on_new = client
                .post(&new_url)
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .json(&json!({ "jsonrpc": "2.0", "id": 7, "method": "ping" }))
                .send()
                .await
                .unwrap();
            assert_eq!(old_token_on_new.status(), StatusCode::UNAUTHORIZED);

            let rotated = rotate_mcp_token(app.state::<Mutex<McpServerState>>())
                .unwrap_or_else(|e| panic!("rotate failed: {}", e.message));
            let rotated_token = rotated.token.clone().unwrap();
            assert_ne!(rotated_token, new_token);
            let stale_after_rotate = client
                .post(&new_url)
                .header(AUTHORIZATION, format!("Bearer {new_token}"))
                .json(&json!({ "jsonrpc": "2.0", "id": 8, "method": "ping" }))
                .send()
                .await
                .unwrap();
            assert_eq!(stale_after_rotate.status(), StatusCode::UNAUTHORIZED);
            let fresh_after_rotate = client
                .post(&new_url)
                .header(AUTHORIZATION, format!("Bearer {rotated_token}"))
                .json(&json!({ "jsonrpc": "2.0", "id": 9, "method": "ping" }))
                .send()
                .await
                .unwrap();
            assert_eq!(fresh_after_rotate.status(), StatusCode::OK);

            shutdown(&app);
            assert!(!dir.join(DISCOVERY_FILE).exists());
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des371_repeated_toggle_and_startup_failure_preserve_truthful_state_and_cleanup() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let dir = std::env::temp_dir().join(format!("desegnos-mcp-371-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let app = AppHandle::new();
            app.manage(crate::data_location::DataDirectory::for_test(dir.clone()));
            let project = desegnos_core::Project::new(
                "DES-371 Toggle".into(),
                desegnos_core::Viewport { width: 1200, height: 800 },
                desegnos_core::Appearance::Dark,
            )
            .unwrap();
            let project_path = dir.join("des371-toggle.desegnos");
            let db = desegnos_storage::ProjectDatabase::create(&project_path, &project, 0).unwrap();
            drop(db);
            let ws = crate::workspace::Workspace::initialize(&app, dir.clone()).unwrap();
            app.manage(Mutex::new(ws));
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            crate::workspace::open_project(
                app.clone(),
                ws_state,
                None,
                Some(project_path),
                Some(true),
            )
            .await
            .unwrap_or_else(|e| panic!("open_project failed: {}", e.message));
            let initial_rev = app
                .state::<Mutex<crate::workspace::Workspace>>()
                .locked()
                .project()
                .unwrap()
                .revision;
            app.manage(Mutex::new(McpServerState::initialize(&app, dir.clone())));

            let first = get_mcp_settings(app.state::<Mutex<McpServerState>>())
                .unwrap_or_else(|e| panic!("{}", e.message));
            assert!(first.enabled);
            assert!(first.running);
            let first_url = first.url.clone().unwrap();
            let first_token = first.token.clone().unwrap();

            let repeated_on = set_mcp_enabled(app.clone(), app.state::<Mutex<McpServerState>>(), true)
                .unwrap_or_else(|e| panic!("{}", e.message));
            assert!(repeated_on.running);
            assert_eq!(repeated_on.url.as_deref(), Some(first_url.as_str()));
            assert_eq!(repeated_on.token.as_deref(), Some(first_token.as_str()));

            for _ in 0..3 {
                let off = set_mcp_enabled(app.clone(), app.state::<Mutex<McpServerState>>(), false)
                    .unwrap_or_else(|e| panic!("{}", e.message));
                assert!(!off.enabled);
                assert!(!off.running);
                assert!(off.url.is_none());
                assert!(off.token.is_none());
                assert!(!dir.join(DISCOVERY_FILE).exists());

                let on = set_mcp_enabled(app.clone(), app.state::<Mutex<McpServerState>>(), true)
                    .unwrap_or_else(|e| panic!("{}", e.message));
                assert!(on.enabled);
                assert!(on.running);
                assert!(on.url.is_some());
                assert!(on.token.is_some());
                assert!(dir.join(DISCOVERY_FILE).exists());
            }

            let off = set_mcp_enabled(app.clone(), app.state::<Mutex<McpServerState>>(), false)
                .unwrap_or_else(|e| panic!("{}", e.message));
            assert!(!off.running);
            std::fs::create_dir_all(dir.join(DISCOVERY_FILE)).unwrap();

            let failed = set_mcp_enabled(app.clone(), app.state::<Mutex<McpServerState>>(), true)
                .unwrap_or_else(|e| panic!("{}", e.message));
            assert!(!failed.enabled);
            assert!(!failed.running);
            assert!(failed.url.is_none());
            assert!(failed.token.is_none());
            assert!(failed.error.as_deref().is_some_and(|e| !e.is_empty()));
            assert!(!load_enabled_setting(&dir));

            std::fs::remove_dir_all(dir.join(DISCOVERY_FILE)).unwrap();
            let recovered = set_mcp_enabled(app.clone(), app.state::<Mutex<McpServerState>>(), true)
                .unwrap_or_else(|e| panic!("{}", e.message));
            assert!(recovered.enabled);
            assert!(recovered.running);
            assert!(recovered.error.is_none());
            assert!(load_enabled_setting(&dir));

            let rev_after = app.state::<Mutex<crate::workspace::Workspace>>().locked().project().unwrap().revision;
            assert_eq!(rev_after, initial_rev);

            shutdown(&app);
            assert!(!dir.join(DISCOVERY_FILE).exists());
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
