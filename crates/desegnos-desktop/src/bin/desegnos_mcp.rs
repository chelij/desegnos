use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

fn discovery_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("DESEGNOS_DATA_DIR")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir).join("mcp-server.json"));
    }
    dirs::data_local_dir().map(|base| base.join("io.github.chelij.desegnos").join("mcp-server.json"))
}

fn load_connection() -> Result<(String, String), String> {
    if let (Ok(url), Ok(token)) = (
        std::env::var("DESEGNOS_MCP_URL"),
        std::env::var("DESEGNOS_MCP_TOKEN"),
    ) && !url.trim().is_empty()
        && !token.trim().is_empty()
    {
        return Ok((url.trim().to_owned(), token.trim().to_owned()));
    }
    let path = discovery_path()
        .ok_or_else(|| "Could not determine Desegnos data directory.".to_owned())?;
    let raw = std::fs::read_to_string(&path).map_err(|_| {
        "Desegnos is not running or its MCP server is disabled. Open Desegnos and enable MCP in Settings → MCP."
            .to_owned()
    })?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|_| "Desegnos MCP discovery file is invalid. Restart Desegnos.".to_owned())?;
    let url = parsed["url"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing MCP URL in discovery file.".to_owned())?
        .to_owned();
    let token = parsed["token"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing MCP token in discovery file.".to_owned())?
        .to_owned();
    Ok((url, token))
}

fn write_stdout_line(stdout: &Mutex<io::Stdout>, value: &Value) {
    let mut line = value.to_string();
    line.push('\n');
    if let Ok(mut out) = stdout.lock() {
        let _ = out.write_all(line.as_bytes());
        let _ = out.flush();
    }
}

async fn forward_message(
    client: reqwest::Client,
    stdout: Arc<Mutex<io::Stdout>>,
    session_id: Arc<Mutex<Option<String>>>,
    msg: Value,
) {
    let req_id = msg.get("id").cloned();
    let (url, token) = match load_connection() {
        Ok(pair) => pair,
        Err(message) => {
            if let Some(id) = req_id {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32000, "message": message }
                });
                write_stdout_line(&stdout, &err);
            }
            return;
        }
    };

    let current_sid = session_id.lock().ok().and_then(|g| g.clone());
    let mut req = client
        .post(&url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .header("Connection", "close")
        .json(&msg);
    if let Some(sid) = current_sid.as_deref() {
        req = req.header("Mcp-Session-Id", sid);
    }

    let forward_res: Result<(Option<String>, Option<Value>), String> = async {
        let resp = req.send().await.map_err(|_| {
            "Could not reach the running Desegnos editor. Ensure Desegnos is open with MCP enabled."
                .to_owned()
        })?;
        let next_sid = resp
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        if resp.status() == reqwest::StatusCode::ACCEPTED
            || resp.status() == reqwest::StatusCode::NO_CONTENT
        {
            return Ok((next_sid, None));
        }
        if !resp.status().is_success() {
            return Err(format!(
                "Desegnos MCP server returned HTTP {}.",
                resp.status().as_u16()
            ));
        }
        let body: Value = resp
            .json()
            .await
            .map_err(|_| "Invalid JSON response from Desegnos MCP server.".to_owned())?;
        Ok((next_sid, Some(body)))
    }
    .await;

    match forward_res {
        Ok((next_sid, maybe_body)) => {
            if let Some(sid) = next_sid
                && let Ok(mut guard) = session_id.lock()
            {
                *guard = Some(sid);
            }
            if let Some(body) = maybe_body {
                write_stdout_line(&stdout, &body);
            }
        }
        Err(message) => {
            if let Some(id) = req_id {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32000, "message": message }
                });
                write_stdout_line(&stdout, &err);
            }
        }
    }
}

fn main() {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("desegnos-mcp failed to start runtime: {err}");
            std::process::exit(1);
        }
    };

    let (line_tx, mut line_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            let Ok(raw) = line else { break };
            if line_tx.send(raw).is_err() {
                break;
            }
        }
    });

    rt.block_on(async move {
        let client = match reqwest::Client::builder()
            .no_proxy()
            .pool_max_idle_per_host(0)
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(180))
            .build()
        {
            Ok(c) => c,
            Err(err) => {
                eprintln!("desegnos-mcp failed to initialize HTTP client: {err}");
                std::process::exit(1);
            }
        };

        let stdout = Arc::new(Mutex::new(io::stdout()));
        let session_id = Arc::new(Mutex::new(None::<String>));
        let mut inflight: Vec<tokio::task::JoinHandle<()>> = Vec::new();

        while let Some(raw) = line_rx.recv().await {
            inflight.retain(|h| !h.is_finished());
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let msg: Value = match serde_json::from_str(trimmed) {
                Ok(v) => v,
                Err(_) => {
                    let err = json!({
                        "jsonrpc": "2.0",
                        "id": null,
                        "error": { "code": -32700, "message": "Invalid JSON on stdio." }
                    });
                    write_stdout_line(&stdout, &err);
                    continue;
                }
            };

            let is_handshake = msg.get("method").and_then(Value::as_str) == Some("initialize")
                || session_id
                    .lock()
                    .ok()
                    .is_some_and(|guard| guard.is_none());
            if is_handshake {
                forward_message(
                    client.clone(),
                    Arc::clone(&stdout),
                    Arc::clone(&session_id),
                    msg,
                )
                .await;
            } else {
                let c = client.clone();
                let out = Arc::clone(&stdout);
                let sid = Arc::clone(&session_id);
                inflight.push(tokio::spawn(async move {
                    forward_message(c, out, sid, msg).await;
                }));
            }
        }

        for handle in inflight {
            let _ = handle.await;
        }
    });
}
