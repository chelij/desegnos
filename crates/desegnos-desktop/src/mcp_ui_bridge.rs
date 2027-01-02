use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::host::{AppHandle, Manager};
use crate::mcp_server::McpAuthCheck;

pub struct McpUiBridge {
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>,
}

impl Default for McpUiBridge {
    fn default() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
        }
    }
}

impl McpUiBridge {
    fn register(&self) -> (u64, oneshot::Receiver<Result<Value, String>>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);
        (id, rx)
    }

    fn take(&self, id: u64) -> Option<oneshot::Sender<Result<Value, String>>> {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id)
    }

    fn drain_all(&self) -> Vec<oneshot::Sender<Result<Value, String>>> {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .map(|(_, tx)| tx)
            .collect()
    }
}

pub fn respond_ui(app: &AppHandle, id: u64, result: Result<Value, String>) {
    if let Some(bridge) = app.try_state::<McpUiBridge>()
        && let Some(tx) = bridge.take(id)
    {
        let _ = tx.send(result);
    }
}

pub fn cancel_all(app: &AppHandle, reason: &str) {
    if let Some(bridge) = app.try_state::<McpUiBridge>() {
        for tx in bridge.drain_all() {
            let _ = tx.send(Err(reason.to_owned()));
        }
    }
}

pub async fn request_ui(
    app: &AppHandle,
    auth: Option<&McpAuthCheck>,
    action: &str,
    args: Value,
    timeout: Duration,
) -> Result<Value, String> {
    if let Some(check) = auth {
        check()?;
    }
    let Some(bridge) = app.try_state::<McpUiBridge>() else {
        return Err("No live editor UI bridge is available.".to_owned());
    };
    let (id, rx) = bridge.register();
    let payload = json!({
        "id": id,
        "action": action,
        "args": args,
    });
    if !app.push_ui_event("mcp-ui-request", payload) {
        let _ = bridge.take(id);
        return Err("No live editor UI window is connected.".to_owned());
    }
    let response = match tokio::time::timeout(timeout, rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err("The live editor UI closed before answering the MCP request.".to_owned()),
        Err(_) => {
            let _ = bridge.take(id);
            Err("Timed out waiting for the live editor UI to respond.".to_owned())
        }
    };
    if let Some(check) = auth {
        check()?;
    }
    response
}
