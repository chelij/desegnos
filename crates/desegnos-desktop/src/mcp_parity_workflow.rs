use std::path::PathBuf;
use std::sync::Mutex;

use desegnos_core::{
    Appearance, Brief, CanvasTemplate, CodeDraft, Command, GenerationMode, LayoutCodeDraft,
    PendingRequest, Rect, RequestArea, RequestAttachment, RequestTarget, Scope, WebCapture,
    clean_document_code, extract_project_tokens, project_find_matches,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::host::{AppHandle, Manager};
use crate::mcp_server::McpAuthCheck;
use crate::mcp_tools::{McpToolResult, ensure_no_active_inline_run, resolve_layout_ids};
use crate::native_files::LockExt;

fn check_auth(auth: Option<&McpAuthCheck>) -> Result<(), String> {
    if let Some(check) = auth {
        check()?;
    }
    Ok(())
}

fn parse_uuid(args: &Value, key: &str) -> Result<Option<Uuid>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(Value::String(s)) => Uuid::parse_str(s.trim())
            .map(Some)
            .map_err(|_| format!("'{key}' must be a valid UUID.")),
        Some(_) => Err(format!("'{key}' must be a UUID string.")),
    }
}

fn parse_uuid_list(args: &Value, key: &str) -> Result<Vec<Uuid>, String> {
    let Some(arr) = args.get(key).and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        let s = v
            .as_str()
            .ok_or_else(|| format!("All items in '{key}' must be UUID strings."))?;
        let id = Uuid::parse_str(s.trim())
            .map_err(|_| format!("Invalid UUID '{s}' in '{key}'."))?;
        out.push(id);
    }
    Ok(out)
}

fn parse_generation_mode(s: &str) -> Result<GenerationMode, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "element" => Ok(GenerationMode::Element),
        "page" => Ok(GenerationMode::Page),
        "global" => Ok(GenerationMode::Global),
        other => Err(format!("Unsupported generation mode '{other}'.")),
    }
}

fn parse_appearance(s: &str) -> Result<Appearance, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "light" => Ok(Appearance::Light),
        "dark" => Ok(Appearance::Dark),
        other => Err(format!("Unsupported appearance '{other}'.")),
    }
}

fn strip_project_from_workspace_json(mut val: Value) -> Value {
    if let Some(obj) = val.as_object_mut() {
        obj.remove("project");
    }
    val
}

#[derive(serde::Deserialize)]
struct McpLayoutCodeDraft {
    #[serde(alias = "pageId")]
    page_id: Uuid,
    #[serde(alias = "sizeId")]
    size_id: Uuid,
    #[serde(default)]
    html: Option<Value>,
    #[serde(default)]
    css: Option<Value>,
    #[serde(default)]
    js: Option<Value>,
}

fn parse_code_draft_field(val: Option<Value>, current_text: &str) -> Result<Option<CodeDraft>, String> {
    match val {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(CodeDraft {
            expected: current_text.to_owned(),
            text,
        })),
        Some(obj) => serde_json::from_value::<CodeDraft>(obj)
            .map(Some)
            .map_err(|e| format!("Invalid CodeDraft object: {e}")),
    }
}

fn parse_rect_value(val: &Value, key: &str) -> Result<Rect, String> {
    let rect: Rect =
        serde_json::from_value(val.clone()).map_err(|e| format!("Invalid '{key}' rect: {e}"))?;
    rect.validate().map_err(|e| e.to_string())?;
    Ok(rect)
}

fn extract_retry_prompt_and_prior(
    history: &[crate::inline_edit::InlineTurn],
    override_prompt: Option<String>,
) -> Option<(String, Option<Vec<crate::inline_edit::InlineTurn>>)> {
    let idx = history
        .iter()
        .rposition(|turn| turn.role == "user" && !turn.text.trim().is_empty());
    let prompt = override_prompt.or_else(|| idx.map(|i| history[i].text.trim().to_owned()))?;
    let prior = idx.and_then(|i| {
        let mut turns = history[..i].to_vec();
        while turns.last().is_some_and(|t| t.role == "divider") {
            turns.pop();
        }
        (!turns.is_empty()).then_some(turns)
    });
    Some((prompt, prior))
}

pub(crate) async fn sync_workspace_ui(
    app: &AppHandle,
    auth: Option<&McpAuthCheck>,
    enter_canvas: bool,
) {
    let view_json = {
        let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
        let ws = ws_state.locked();
        serde_json::to_value(ws.view()).ok()
    };
    let pid = view_json
        .as_ref()
        .and_then(|v| v.get("project"))
        .and_then(|p| p.get("id"))
        .cloned()
        .unwrap_or(Value::Null);
    if let Some(view) = view_json {
        let synced = crate::mcp_ui_bridge::request_ui(
            app,
            auth,
            "sync_workspace",
            json!({ "enterCanvas": enter_canvas, "workspace": view }),
            std::time::Duration::from_millis(2000),
        )
        .await;
        if synced.is_ok() {
            return;
        }
    }
    app.push_ui_event(
        "workspace-updated",
        json!({ "projectId": pid, "enterCanvas": enter_canvas }),
    );
}

pub(crate) async fn tool_manage_requests_and_search(
    app: &AppHandle,
    auth: Option<&McpAuthCheck>,
    args: &Value,
) -> McpToolResult {
    if let Err(err) = check_auth(auth) {
        return McpToolResult::err(err);
    }
    let Some(action) = args["action"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return McpToolResult::err("'action' is required for manage_requests_and_search.");
    };

    let project_snapshot = {
        let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
        let ws = ws_state.locked();
        match ws.project().cloned() {
            Ok(p) => p,
            Err(err) => return McpToolResult::err(err.to_string()),
        }
    };

    match action {
        "get_request_status" => {
            let Some(inline_state) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>() else {
                return McpToolResult::ok_json(json!({ "ok": true, "action": action, "status": null }));
            };
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            match crate::inline_edit::get_inline_edit(ws_state, inline_state, project_snapshot.id) {
                Ok(view) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "inlineEdit": view })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "cancel_request" => {
            let Some(inline_state) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>() else {
                return McpToolResult::err("Inline edit state is not initialized.");
            };
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            match crate::inline_edit::cancel_inline_edit(
                app.clone(),
                ws_state,
                inline_state,
                project_snapshot.id,
                None,
            ) {
                Ok(view) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "inlineEdit": view })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "list_request_history" => {
            let Some(inline_state) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>() else {
                return McpToolResult::err("Inline edit state is not initialized.");
            };
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            match crate::generation::list_generations(
                app.clone(),
                ws_state,
                inline_state,
                project_snapshot.id,
            ) {
                Ok(entries) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "entries": entries })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "get_request_history_entry" => {
            let request_id = match parse_uuid(args, "requestId") {
                Ok(Some(id)) => id,
                Ok(None) => return McpToolResult::err("'requestId' is required."),
                Err(err) => return McpToolResult::err(err),
            };
            let Some(inline_state) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>() else {
                return McpToolResult::err("Inline edit state is not initialized.");
            };
            let source = crate::request_log::RequestSource::Inline;
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            match crate::generation::get_request_history_entry(
                app.clone(),
                ws_state,
                inline_state,
                project_snapshot.id,
                request_id,
                source,
            ) {
                Ok(entry) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "entry": entry })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "discard_variations" => {
            let Some(inline_state) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>() else {
                return McpToolResult::err("Inline edit state is not initialized.");
            };
            let run_id = match parse_uuid(args, "runId") {
                Ok(Some(id)) => id,
                Ok(None) => return McpToolResult::err("'runId' is required for discard_variations."),
                Err(err) => return McpToolResult::err(err),
            };
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            match crate::inline_edit::discard_inline_variations(
                app.clone(),
                ws_state,
                inline_state,
                project_snapshot.id,
                run_id,
                None,
            ) {
                Ok(view) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "inlineEdit": view })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "pin_variation" => {
            let Some(inline_state) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>() else {
                return McpToolResult::err("Inline edit state is not initialized.");
            };
            let run_id = match parse_uuid(args, "runId") {
                Ok(Some(id)) => id,
                Ok(None) => return McpToolResult::err("'runId' is required for pin_variation."),
                Err(err) => return McpToolResult::err(err),
            };
            let index = match args["variationIndex"].as_u64() {
                Some(i) => i as usize,
                None => return McpToolResult::err("'variationIndex' integer is required."),
            };
            let rect = desegnos_core::Rect {
                x: args["x"].as_f64().unwrap_or(-320.),
                y: args["y"].as_f64().unwrap_or(0.),
                width: args["width"].as_f64().unwrap_or(320.),
                height: args["height"].as_f64().unwrap_or(200.),
            };
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            match crate::inline_edit::pin_inline_variation(
                app.clone(),
                ws_state,
                inline_state,
                project_snapshot.id,
                run_id,
                index,
                rect,
            ) {
                Ok(view) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "inlineEdit": view })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "apply_variation" => {
            let Some(inline_state) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>() else {
                return McpToolResult::err("Inline edit state is not initialized.");
            };
            let run_id = match parse_uuid(args, "runId") {
                Ok(Some(id)) => id,
                Ok(None) => return McpToolResult::err("'runId' is required for apply_variation."),
                Err(err) => return McpToolResult::err(err),
            };
            let index = match args["variationIndex"].as_u64() {
                Some(i) => i as usize,
                None => return McpToolResult::err("'variationIndex' integer is required."),
            };
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            match crate::inline_edit::apply_inline_variation(
                app.clone(),
                ws_state,
                inline_state,
                project_snapshot.id,
                run_id,
                index,
            )
            .await
            {
                Ok(view) => {
                    app.push_ui_event("workspace-updated", json!({ "projectId": project_snapshot.id }));
                    McpToolResult::ok_json(json!({ "ok": true, "action": action, "inlineEdit": view }))
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "apply_proposed_code" => {
            let Some(inline_state) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>() else {
                return McpToolResult::err("Inline edit state is not initialized.");
            };
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            let thread_id = match parse_uuid(args, "threadId") {
                Ok(v) => v,
                Err(err) => return McpToolResult::err(err),
            };
            let layouts: Vec<crate::inline_edit::ProposedLayoutCode> = if args["layouts"].is_array() {
                match serde_json::from_value(args["layouts"].clone()) {
                    Ok(v) => v,
                    Err(err) => return McpToolResult::err(format!("Invalid ProposedLayoutCode list: {err}")),
                }
            } else {
                match crate::inline_edit::get_inline_edit(
                    ws_state.clone(),
                    inline_state.clone(),
                    project_snapshot.id,
                ) {
                    Ok(Some(view)) if !view.proposed_layouts.is_empty() => view.proposed_layouts,
                    Ok(_) => return McpToolResult::err("No proposed code changes are available to apply."),
                    Err(err) => return McpToolResult::err(err.message),
                }
            };
            match crate::inline_edit::apply_inline_proposed_code(
                app.clone(),
                ws_state,
                inline_state,
                project_snapshot.id,
                None,
                thread_id,
                layouts,
            )
            .await
            {
                Ok(view) => {
                    app.push_ui_event("workspace-updated", json!({ "projectId": project_snapshot.id }));
                    McpToolResult::ok_json(json!({ "ok": true, "action": action, "inlineEdit": view }))
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "code_find" => {
            let Some(query) = args["query"].as_str().filter(|s| !s.is_empty()) else {
                return McpToolResult::err("'query' is required for code_find.");
            };
            let scope = args["scope"].as_str().unwrap_or("all");
            let case_sensitive = args["caseSensitive"] == true;
            let matches: Vec<Value> = project_find_matches(&project_snapshot, query, scope, case_sensitive)
                .into_iter()
                .map(|m| {
                    json!({
                        "pageId": m.page_id,
                        "sizeId": m.size_id,
                        "elementId": m.element_id,
                        "location": m.location,
                        "field": m.field,
                        "preview": m.preview,
                    })
                })
                .collect();
            McpToolResult::ok_json(json!({
                "ok": true,
                "action": action,
                "query": query,
                "count": matches.len(),
                "matches": matches,
            }))
        }
        "import_website" => {
            let Some(import_state) = app.try_state::<Mutex<crate::website_import::WebsiteImportState>>() else {
                return McpToolResult::err("Website import state is not initialized.");
            };
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            if args["captures"].is_array() {
                let captures: Vec<WebCapture> = match serde_json::from_value(args["captures"].clone()) {
                    Ok(v) => v,
                    Err(err) => return McpToolResult::err(format!("Invalid WebCapture list: {err}")),
                };
                return match crate::website_import::import_website_pages(
                    import_state,
                    ws_state,
                    captures,
                )
                .await
                {
                    Ok(result) => {
                        sync_workspace_ui(app, auth, false).await;
                        McpToolResult::ok_json(json!({ "ok": true, "action": action, "result": result }))
                    }
                    Err(err) => McpToolResult::err(err.message),
                };
            }
            let mut local_paths: Vec<PathBuf> = Vec::new();
            for key in ["path", "filePath", "folderPath"] {
                if let Some(p) = args[key].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    local_paths.push(PathBuf::from(p));
                }
            }
            if let Some(arr) = args["paths"].as_array() {
                for item in arr {
                    if let Some(p) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        local_paths.push(PathBuf::from(p));
                    }
                }
            }
            if !local_paths.is_empty() {
                let Some(identity_state) = app.try_state::<Mutex<crate::identity::IdentityService>>() else {
                    return McpToolResult::err("Identity service is not initialized.");
                };
                let extractor = args["extractor"].as_str().unwrap_or("").to_owned();
                let prepared = match crate::website_import::prepare_website_import_local(
                    import_state.clone(),
                    identity_state,
                    local_paths,
                    extractor,
                )
                .await
                {
                    Ok(view) => view,
                    Err(err) => return McpToolResult::err(err.message),
                };
                if args["prepareOnly"] == true || prepared.pages.is_empty() {
                    return McpToolResult::ok_json(json!({
                        "ok": true,
                        "action": action,
                        "prepared": prepared,
                    }));
                }
                let selected_routes: Option<Vec<String>> = args["routes"].as_array().map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                });
                let prepared_for_cef = prepared.clone();
                let (captures, capture_warnings) = match tokio::task::spawn_blocking(move || {
                    crate::canvas_capture::capture_website_import_cef(
                        &prepared_for_cef,
                        selected_routes.as_deref(),
                    )
                })
                .await
                {
                    Ok(Ok(pair)) => pair,
                    Ok(Err(err)) => return McpToolResult::err(err),
                    Err(err) => return McpToolResult::err(err.to_string()),
                };
                return match crate::website_import::import_website_pages(
                    import_state,
                    ws_state,
                    captures,
                )
                .await
                {
                    Ok(result) => {
                        sync_workspace_ui(app, auth, false).await;
                        McpToolResult::ok_json(json!({
                            "ok": true,
                            "action": action,
                            "prepared": prepared,
                            "result": result,
                            "captureWarnings": capture_warnings,
                        }))
                    }
                    Err(err) => McpToolResult::err(err.message),
                };
            }
            if let Some(url) = args["url"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                if args["confirmProviderCall"] != true {
                    return McpToolResult::err(
                        "Fetching an external website URL requires explicit owner confirmation. Re-call with confirmProviderCall: true.",
                    );
                }
                let Some(identity_state) = app.try_state::<Mutex<crate::identity::IdentityService>>() else {
                    return McpToolResult::err("Identity service is not initialized.");
                };
                let extractor = args["extractor"].as_str().unwrap_or("").to_owned();
                let prepared = match crate::website_import::prepare_website_import_url(
                    import_state.clone(),
                    identity_state,
                    url.to_owned(),
                    extractor,
                )
                .await
                {
                    Ok(view) => view,
                    Err(err) => return McpToolResult::err(err.message),
                };
                if args["capture"] == true && !prepared.pages.is_empty() {
                    let selected_routes: Option<Vec<String>> = args["routes"].as_array().map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect()
                    });
                    let prepared_for_cef = prepared.clone();
                    let (captures, capture_warnings) = match tokio::task::spawn_blocking(move || {
                        crate::canvas_capture::capture_website_import_cef(
                            &prepared_for_cef,
                            selected_routes.as_deref(),
                        )
                    })
                    .await
                    {
                        Ok(Ok(pair)) => pair,
                        Ok(Err(err)) => return McpToolResult::err(err),
                        Err(err) => return McpToolResult::err(err.to_string()),
                    };
                    return match crate::website_import::import_website_pages(
                        import_state,
                        ws_state,
                        captures,
                    )
                    .await
                    {
                        Ok(result) => {
                            sync_workspace_ui(app, auth, false).await;
                            McpToolResult::ok_json(json!({
                                "ok": true,
                                "action": action,
                                "prepared": prepared,
                                "result": result,
                                "captureWarnings": capture_warnings,
                            }))
                        }
                        Err(err) => McpToolResult::err(err.message),
                    };
                }
                return McpToolResult::ok_json(json!({ "ok": true, "action": action, "prepared": prepared }));
            }
            McpToolResult::err("Provide 'path'/'filePath'/'folderPath'/'paths' for local import, 'captures' array, or 'url' (with confirmProviderCall: true) for import_website.")
        }
        "import_context" => {
            let Some(identity_state) = app.try_state::<Mutex<crate::identity::IdentityService>>() else {
                return McpToolResult::err("Identity service is not initialized.");
            };
            let analysis_id = match parse_uuid(args, "analysisId")
                .transpose()
                .or_else(|| parse_uuid(args, "identityAnalysisId").transpose())
            {
                Some(Ok(id)) => id,
                Some(Err(err)) => return McpToolResult::err(err),
                None => return McpToolResult::err("'analysisId' is required for import_context."),
            };
            let finding_indices: Vec<usize> = args["findingIndices"]
                .as_array()
                .map(|arr| arr.iter().filter_map(|v| v.as_u64().map(|n| n as usize)).collect())
                .unwrap_or_default();
            let asset_ids = match parse_uuid_list(args, "assetIds") {
                Ok(v) => v,
                Err(err) => return McpToolResult::err(err),
            };
            let photo_ids = if args["photoIds"].is_array() {
                match parse_uuid_list(args, "photoIds") {
                    Ok(v) => Some(v),
                    Err(err) => return McpToolResult::err(err),
                }
            } else {
                None
            };
            let item_indices: Option<Vec<usize>> = args["itemIndices"].as_array().map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_u64().map(|n| n as usize))
                    .collect()
            });
            let page_paths: Option<Vec<String>> = args["pagePaths"].as_array().map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            });
            let attach_matching_pages = args["attachMatchingPages"].as_bool();
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            match crate::workspace::import_context(
                ws_state,
                identity_state,
                project_snapshot.revision,
                analysis_id,
                finding_indices,
                asset_ids,
                photo_ids,
                item_indices,
                page_paths,
                attach_matching_pages,
            ) {
                Ok(view) => {
                    app.push_ui_event("workspace-updated", json!({ "projectId": project_snapshot.id }));
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    McpToolResult::ok_json(val)
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "submit_request"
        | "retry_request"
        | "reply_request"
        | "search_web_reference"
        | "inspect_website_reference"
        | "analyze_identity" => {
            if args["confirmProviderCall"] != true {
                return McpToolResult::err(format!(
                    "Action '{action}' invokes an external AI/network provider and may incur usage cost. Re-call with confirmProviderCall: true after owner confirmation."
                ));
            }
            match action {
                "submit_request" => {
                    let draft = match parse_uuid(args, "requestId") {
                        Ok(Some(rid)) => match project_snapshot.requests.iter().find(|r| r.id == rid) {
                            Some(found) => Some(found.clone()),
                            None => return McpToolResult::err(format!("Request draft {rid} does not exist.")),
                        },
                        Ok(None) => None,
                        Err(err) => return McpToolResult::err(err),
                    };
                    let prompt = args["prompt"]
                        .as_str()
                        .or_else(|| args["text"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .or_else(|| {
                            draft
                                .as_ref()
                                .map(|d| d.text.trim().to_owned())
                                .filter(|s| !s.is_empty())
                        });
                    let Some(prompt) = prompt else {
                        return McpToolResult::err("'prompt' (or a described 'requestId' draft) is required for submit_request.");
                    };
                    let mut default_layout: Option<(Uuid, Uuid)> = None;
                    let mut area_rect: Option<Rect> = None;
                    if args["areaRect"].is_object() {
                        match parse_rect_value(&args["areaRect"], "areaRect") {
                            Ok(r) => area_rect = Some(r),
                            Err(err) => return McpToolResult::err(err),
                        }
                    } else if args["area"].is_object() {
                        let parsed_area: RequestArea = match serde_json::from_value(args["area"].clone()) {
                            Ok(a) => a,
                            Err(err) => return McpToolResult::err(format!("Invalid RequestArea: {err}")),
                        };
                        if let Err(err) = parsed_area.validate() {
                            return McpToolResult::err(err.to_string());
                        }
                        if let (Some(p), Some(s)) = (parsed_area.page, parsed_area.size) {
                            default_layout = Some((p, s));
                        }
                        area_rect = Some(parsed_area.shape.bounds());
                    } else if let Some(draft_area) = draft.as_ref().and_then(|d| d.area.as_ref()) {
                        if let (Some(p), Some(s)) = (draft_area.page, draft_area.size) {
                            default_layout = Some((p, s));
                        }
                        area_rect = Some(draft_area.shape.bounds());
                    }
                    let mut target_ids = match parse_uuid_list(args, "elementIds") {
                        Ok(v) => v,
                        Err(err) => return McpToolResult::err(err),
                    };
                    let mut pointer_ids = match parse_uuid_list(args, "pointerIds") {
                        Ok(v) => v,
                        Err(err) => return McpToolResult::err(err),
                    };
                    if let Some(d) = &draft {
                        if target_ids.is_empty() {
                            for target in &d.targets {
                                match target {
                                    RequestTarget::Element { page, size, id } => {
                                        if default_layout.is_none()
                                            && let Some(sz) = *size
                                        {
                                            default_layout = Some((*page, sz));
                                        }
                                        target_ids.push(*id);
                                    }
                                    RequestTarget::Boundary { page, size } => {
                                        if default_layout.is_none()
                                            && let Some(sz) = *size
                                        {
                                            default_layout = Some((*page, sz));
                                        }
                                    }
                                    RequestTarget::Pointer { id } => {
                                        if !pointer_ids.contains(id) {
                                            pointer_ids.push(*id);
                                        }
                                    }
                                    RequestTarget::Reference { .. } => {}
                                }
                            }
                        }
                    }
                    let (page_id, size_id) = match resolve_layout_ids(&project_snapshot, args, default_layout) {
                        Ok(ids) => ids,
                        Err(err) => return McpToolResult::err(err),
                    };
                    let Some(inline_state) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>() else {
                        return McpToolResult::err("Inline edit state is not initialized.");
                    };
                    let Some(ai_state) = app.try_state::<Mutex<crate::ai_settings::AiSettingsStore>>() else {
                        return McpToolResult::err("AI settings are not configured.");
                    };
                    let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
                    let mode = match args["mode"].as_str().map(parse_generation_mode).transpose() {
                        Ok(m) => m,
                        Err(err) => return McpToolResult::err(err),
                    };
                    let expected_owner = match parse_uuid(args, "expectedOwner") {
                        Ok(v) => v,
                        Err(err) => return McpToolResult::err(err),
                    };
                    match crate::inline_edit::start_inline_edit(
                        app.clone(),
                        ws_state,
                        ai_state,
                        inline_state,
                        project_snapshot.id,
                        Some(page_id),
                        Some(size_id),
                        area_rect,
                        (!target_ids.is_empty()).then_some(target_ids),
                        (!pointer_ids.is_empty()).then_some(pointer_ids),
                        prompt,
                        None,
                        None,
                        None,
                        None,
                        expected_owner,
                        mode,
                        args["variations"].as_u64().map(|v| v as u8),
                    )
                    .await
                    {
                        Ok(view) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "inlineEdit": view })),
                        Err(err) => McpToolResult::err(err.message),
                    }
                }
                "retry_request" => {
                    let Some(inline_state) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>() else {
                        return McpToolResult::err("Inline edit state is not initialized.");
                    };
                    let Some(ai_state) = app.try_state::<Mutex<crate::ai_settings::AiSettingsStore>>() else {
                        return McpToolResult::err("AI settings are not configured.");
                    };
                    let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
                    let override_prompt = args["prompt"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let override_mode = match args["mode"].as_str().map(parse_generation_mode).transpose() {
                        Ok(m) => m,
                        Err(err) => return McpToolResult::err(err),
                    };
                    let override_variations = args["variations"]
                        .as_u64()
                        .and_then(|v| u8::try_from(v).ok())
                        .filter(|v| matches!(v, 1 | 3));
                    let req_id_arg = match parse_uuid(args, "requestId") {
                        Ok(v) => v,
                        Err(err) => return McpToolResult::err(err),
                    };
                    let live_matching_view = crate::inline_edit::get_inline_edit(
                        ws_state.clone(),
                        inline_state.clone(),
                        project_snapshot.id,
                    )
                    .ok()
                    .flatten()
                    .filter(|view| {
                        req_id_arg
                            .is_none_or(|req_id| view.thread_id == req_id || view.run_id == req_id)
                    });
                    let (
                        prompt,
                        prior_history,
                        page_id,
                        size_id,
                        area_rect,
                        target_ids,
                        pointer_ids,
                        retry_thread_id,
                        expected_owner,
                        mode,
                        variations,
                    ) = if let Some(view) = live_matching_view {
                        if view.status == "working" {
                            return McpToolResult::err(
                                "This request is still running. Cancel it before retrying.",
                            );
                        }
                        let Some((prompt, prior_history)) =
                            extract_retry_prompt_and_prior(&view.history, override_prompt)
                        else {
                            return McpToolResult::err("The current request has no saved prompt to retry.");
                        };
                        let mode = override_mode.or(Some(view.generation_mode));
                        let requested_variations = override_variations
                            .or_else(|| matches!(view.variation_count, 1 | 3).then_some(view.variation_count))
                            .or_else(|| (view.variations.len() == 3).then_some(3))
                            .unwrap_or(1);
                        let variations = if mode == Some(GenerationMode::Global) {
                            1u8
                        } else {
                            requested_variations
                        };
                        (
                            prompt,
                            prior_history,
                            view.page_id,
                            view.size_id,
                            view.area_rect,
                            (!view.element_ids.is_empty()).then_some(view.element_ids),
                            (!view.pointer_ids.is_empty()).then_some(view.pointer_ids),
                            Some(view.thread_id),
                            Some(view.owner),
                            mode,
                            Some(variations),
                        )
                    } else if let Some(req_id) = req_id_arg {
                        let entry = match crate::generation::get_request_history_entry(
                            app.clone(),
                            ws_state.clone(),
                            inline_state.clone(),
                            project_snapshot.id,
                            req_id,
                            crate::request_log::RequestSource::Inline,
                        ) {
                            Ok(e) => e,
                            Err(err) => return McpToolResult::err(err.message),
                        };
                        if entry.status == "working" {
                            return McpToolResult::err(
                                "This request is still running. Cancel it before retrying.",
                            );
                        }
                        let Some((prompt, prior_history)) =
                            extract_retry_prompt_and_prior(&entry.history, override_prompt)
                        else {
                            return McpToolResult::err("The selected request history entry has no prompt to retry.");
                        };
                        let mode = override_mode.or(entry.generation_mode);
                        let requested_variations = override_variations
                            .or_else(|| entry.variation_count.filter(|v| matches!(v, 1 | 3)))
                            .or_else(|| (entry.variation_finish_reasons.len() == 3).then_some(3))
                            .unwrap_or(1);
                        let variations = if mode == Some(GenerationMode::Global) {
                            1u8
                        } else {
                            requested_variations
                        };
                        (
                            prompt,
                            prior_history,
                            entry.page_id,
                            entry.size_id,
                            entry.area_rect,
                            (!entry.element_ids.is_empty()).then_some(entry.element_ids),
                            (!entry.pointer_ids.is_empty()).then_some(entry.pointer_ids),
                            Some(entry.request_id),
                            entry.owner,
                            mode,
                            Some(variations),
                        )
                    } else {
                        return McpToolResult::err(
                            "No active or failed request to retry. Provide 'requestId' or start a request first.",
                        );
                    };
                    match crate::inline_edit::start_inline_edit(
                        app.clone(),
                        ws_state,
                        ai_state,
                        inline_state,
                        project_snapshot.id,
                        page_id,
                        size_id,
                        area_rect,
                        target_ids,
                        pointer_ids,
                        prompt,
                        prior_history,
                        None,
                        retry_thread_id,
                        None,
                        expected_owner,
                        mode,
                        variations,
                    )
                    .await
                    {
                        Ok(view) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "inlineEdit": view })),
                        Err(err) => McpToolResult::err(err.message),
                    }
                }
                "reply_request" => {
                    let request_id = match parse_uuid(args, "requestId") {
                        Ok(Some(id)) => id,
                        Ok(None) => return McpToolResult::err("'requestId' is required for reply_request."),
                        Err(err) => return McpToolResult::err(err),
                    };
                    let prompt = match args["prompt"]
                        .as_str()
                        .or_else(|| args["text"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        Some(p) => p.to_owned(),
                        None => return McpToolResult::err("'prompt' is required for reply_request."),
                    };
                    let Some(inline_state) = app.try_state::<Mutex<crate::inline_edit::InlineEditState>>() else {
                        return McpToolResult::err("Inline edit state is not initialized.");
                    };
                    let Some(ai_state) = app.try_state::<Mutex<crate::ai_settings::AiSettingsStore>>() else {
                        return McpToolResult::err("AI settings are not configured.");
                    };
                    let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
                    let mode = args["mode"]
                        .as_str()
                        .map(parse_generation_mode)
                        .transpose()
                        .unwrap_or(None);
                    let variations = args["variations"]
                        .as_u64()
                        .and_then(|v| u8::try_from(v).ok())
                        .filter(|v| matches!(v, 1 | 3));
                    match crate::generation::reply_to_request_history_entry_with_options(
                        app.clone(),
                        ws_state,
                        inline_state,
                        ai_state,
                        project_snapshot.id,
                        request_id,
                        crate::request_log::RequestSource::Inline,
                        prompt,
                        mode,
                        variations,
                    )
                    .await
                    {
                        Ok(view) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "inlineEdit": view })),
                        Err(err) => McpToolResult::err(err.message),
                    }
                }
                "search_web_reference" => {
                    let query = match args["query"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        Some(q) => q.to_owned(),
                        None => return McpToolResult::err("'query' is required for search_web_reference."),
                    };
                    let Some(search_state) = app.try_state::<crate::web_reference::WebSearchState>() else {
                        return McpToolResult::err("Web search state is not initialized.");
                    };
                    let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
                    let context = parse_uuid(args, "contextId").ok().flatten().unwrap_or_else(Uuid::new_v4);
                    match crate::web_reference::search_web_reference(
                        search_state,
                        ws_state,
                        query,
                        context,
                        args["allowImageDownload"].as_bool(),
                    )
                    .await
                    {
                        Ok(reply) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "reply": reply })),
                        Err(err) => McpToolResult::err(err.message),
                    }
                }
                "inspect_website_reference" => {
                    let url = match args["url"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        Some(u) => u.to_owned(),
                        None => return McpToolResult::err("'url' is required for inspect_website_reference."),
                    };
                    match crate::web_reference::inspect_website_reference(url).await {
                        Ok(reference) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "reference": reference })),
                        Err(err) => McpToolResult::err(err.message),
                    }
                }
                "analyze_identity" => {
                    let source_id = match parse_uuid(args, "sourceId") {
                        Ok(Some(id)) => id,
                        Ok(None) => return McpToolResult::err("'sourceId' is required for analyze_identity."),
                        Err(err) => return McpToolResult::err(err),
                    };
                    let file_ids = match parse_uuid_list(args, "fileIds") {
                        Ok(v) => v,
                        Err(err) => return McpToolResult::err(err),
                    };
                    let Some(identity_state) = app.try_state::<Mutex<crate::identity::IdentityService>>() else {
                        return McpToolResult::err("Identity service is not initialized.");
                    };
                    match crate::identity::analyze_identity(app.clone(), identity_state, source_id, file_ids) {
                        Ok(view) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "analysis": view })),
                        Err(err) => McpToolResult::err(err.message),
                    }
                }
                _ => unreachable!(),
            }
        }
        "create_request"
        | "update_request"
        | "remove_requests"
        | "set_generation_mode"
        | "update_element_context"
        | "attach_reference_context"
        | "set_brief"
        | "set_decision"
        | "remove_decision"
        | "add_exception"
        | "remove_exception"
        | "project_find_replace"
        | "clean_code"
        | "code_format"
        | "code_apply_drafts"
        | "extract_styles" => {
            if let Err(err) = ensure_no_active_inline_run(app, project_snapshot.id) {
                return McpToolResult::err(err);
            }
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            let commit = ws_state.locked().commit_mcp_mutation(
                &format!("MCP {action}"),
                auth,
                |curr| match action {
                    "create_request" => {
                        let text = args["text"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or("'text' is required for create_request.")?
                            .to_owned();
                        let targets: Vec<RequestTarget> = if args["targets"].is_array() {
                            serde_json::from_value(args["targets"].clone())
                                .map_err(|e| format!("Invalid RequestTarget list: {e}"))?
                        } else {
                            Vec::new()
                        };
                        let area: Option<RequestArea> = if args["area"].is_object() {
                            Some(
                                serde_json::from_value(args["area"].clone())
                                    .map_err(|e| format!("Invalid RequestArea: {e}"))?,
                            )
                        } else {
                            None
                        };
                        if targets.is_empty() && area.is_none() {
                            return Err("Provide at least one target or a spatial area for create_request.".into());
                        }
                        let id = Uuid::new_v4();
                        let ts = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0);
                        let req = PendingRequest {
                            id,
                            text,
                            attachments: Vec::new(),
                            targets,
                            area,
                            requested_at: format!("{ts}"),
                            boundary_retry_order: Vec::new(),
                        };
                        let next = curr
                            .apply(curr.revision, Command::AddRequest { request: req })
                            .map_err(|e| e.to_string())?;
                        Ok((next, json!({ "ok": true, "action": action, "requestId": id })))
                    }
                    "update_request" => {
                        let request_id = parse_uuid(args, "requestId")?
                            .ok_or("'requestId' is required for update_request.")?;
                        let mut existing = curr
                            .requests
                            .iter()
                            .find(|r| r.id == request_id)
                            .cloned()
                            .ok_or_else(|| format!("Request {request_id} does not exist."))?;
                        if let Some(t) = args["text"].as_str() {
                            existing.text = t.to_owned();
                        }
                        if args["targets"].is_array() {
                            existing.targets = serde_json::from_value(args["targets"].clone())
                                .map_err(|e| format!("Invalid targets: {e}"))?;
                        }
                        if args["area"].is_object() {
                            existing.area = Some(
                                serde_json::from_value(args["area"].clone())
                                    .map_err(|e| format!("Invalid area: {e}"))?,
                            );
                        }
                        let next = curr
                            .apply(curr.revision, Command::UpdateRequest { request: existing })
                            .map_err(|e| e.to_string())?;
                        Ok((next, json!({ "ok": true, "action": action, "requestId": request_id })))
                    }
                    "remove_requests" => {
                        let ids = parse_uuid_list(args, "requestIds")?;
                        if ids.is_empty() {
                            return Err("'requestIds' is required.".into());
                        }
                        let next = curr
                            .apply(curr.revision, Command::RemoveRequests { ids: ids.clone() })
                            .map_err(|e| e.to_string())?;
                        Ok((next, json!({ "ok": true, "action": action, "removedIds": ids })))
                    }
                    "set_generation_mode" => {
                        let mode = parse_generation_mode(
                            args["mode"].as_str().ok_or("'mode' is required.")?,
                        )?;
                        let next = curr
                            .apply(curr.revision, Command::SetGenerationMode { mode })
                            .map_err(|e| e.to_string())?;
                        Ok((next, json!({ "ok": true, "action": action, "mode": mode })))
                    }
                    "update_element_context" => {
                        let element_id = parse_uuid(args, "elementId")?
                            .ok_or("'elementId' is required.")?;
                        let context: Vec<RequestAttachment> =
                            serde_json::from_value(args["context"].clone())
                                .map_err(|e| format!("Invalid RequestAttachment list: {e}"))?;
                        let next = curr
                            .apply(
                                curr.revision,
                                Command::UpdateElementContext { element_id, context },
                            )
                            .map_err(|e| e.to_string())?;
                        Ok((next, json!({ "ok": true, "action": action, "elementId": element_id })))
                    }
                    "attach_reference_context" => {
                        let request_ids = parse_uuid_list(args, "requestIds")?;
                        let item_ids = parse_uuid_list(args, "itemIds")?;
                        let next = curr
                            .apply(
                                curr.revision,
                                Command::AttachReferenceContext {
                                    request_ids,
                                    item_ids,
                                },
                            )
                            .map_err(|e| e.to_string())?;
                        Ok((next, json!({ "ok": true, "action": action })))
                    }
                    "set_brief" => {
                        let brief: Brief = serde_json::from_value(args["brief"].clone())
                            .map_err(|e| format!("Invalid Brief: {e}"))?;
                        let next = curr
                            .apply(curr.revision, Command::SetBrief { brief })
                            .map_err(|e| e.to_string())?;
                        Ok((next, json!({ "ok": true, "action": action })))
                    }
                    "set_decision" => {
                        let topic = args["topic"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                            .ok_or("'topic' is required.")?
                            .to_owned();
                        let value = args["value"]
                            .as_str()
                            .ok_or("'value' is required.")?
                            .to_owned();
                        let scope: Scope = if args["scope"].is_object() || args["scope"].is_string() {
                            serde_json::from_value(args["scope"].clone())
                                .map_err(|e| format!("Invalid Scope: {e}"))?
                        } else {
                            Scope::Project
                        };
                        let protected = args["protected"] == true;
                        let next = curr
                            .apply(
                                curr.revision,
                                Command::SetDecision {
                                    topic,
                                    value,
                                    scope,
                                    protected,
                                },
                            )
                            .map_err(|e| e.to_string())?;
                        Ok((next, json!({ "ok": true, "action": action })))
                    }
                    "remove_decision" => {
                        let decision_id = parse_uuid(args, "decisionId")?
                            .ok_or("'decisionId' is required.")?;
                        let next = curr
                            .apply(curr.revision, Command::RemoveDecision { decision_id })
                            .map_err(|e| e.to_string())?;
                        Ok((next, json!({ "ok": true, "action": action, "removedId": decision_id })))
                    }
                    "add_exception" => {
                        let rule = args["rule"].as_str().ok_or("'rule' is required.")?.to_owned();
                        let reason = args["reason"].as_str().ok_or("'reason' is required.")?.to_owned();
                        let scope: Scope = if args["scope"].is_object() || args["scope"].is_string() {
                            serde_json::from_value(args["scope"].clone())
                                .map_err(|e| format!("Invalid Scope: {e}"))?
                        } else {
                            Scope::Project
                        };
                        let next = curr
                            .apply(
                                curr.revision,
                                Command::AddException { rule, reason, scope },
                            )
                            .map_err(|e| e.to_string())?;
                        Ok((next, json!({ "ok": true, "action": action })))
                    }
                    "remove_exception" => {
                        let exception_id = parse_uuid(args, "exceptionId")?
                            .ok_or("'exceptionId' is required.")?;
                        let next = curr
                            .apply(curr.revision, Command::RemoveException { exception_id })
                            .map_err(|e| e.to_string())?;
                        Ok((next, json!({ "ok": true, "action": action, "removedId": exception_id })))
                    }
                    "project_find_replace" => {
                        let query = args["query"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .ok_or("'query' is required for project_find_replace.")?
                            .to_owned();
                        let replacement = args["replacement"]
                            .as_str()
                            .ok_or("'replacement' string is required for project_find_replace.")?
                            .to_owned();
                        let scope = args["scope"].as_str().unwrap_or("all").to_owned();
                        let case_sensitive = args["caseSensitive"] == true;
                        let next = curr
                            .apply(
                                curr.revision,
                                Command::ProjectFindReplace {
                                    query,
                                    replacement,
                                    scope,
                                    case_sensitive,
                                },
                            )
                            .map_err(|e| e.to_string())?;
                        Ok((next, json!({ "ok": true, "action": action })))
                    }
                    "clean_code" => {
                        let (page_id, size_id) = resolve_layout_ids(curr, args, None)?;
                        let code = curr
                            .page(page_id)
                            .map_err(|e| e.to_string())?
                            .size(size_id)
                            .and_then(|s| s.code())
                            .ok_or("Layout has no page code.")?;
                        let cleaned = clean_document_code(code.as_ref(), Some(code))
                            .map_err(|e| e.to_string())?;
                        let (next, changed, removed) = if let Some((next_code, count)) = cleaned {
                            let next = curr
                                .apply(
                                    curr.revision,
                                    Command::SetLayoutCode {
                                        page_id,
                                        size_id,
                                        code: next_code,
                                    },
                                )
                                .map_err(|e| e.to_string())?;
                            (next, true, count)
                        } else {
                            (curr.clone(), false, 0)
                        };
                        Ok((next, json!({ "ok": true, "action": action, "changed": changed, "removedCount": removed })))
                    }
                    "code_format" => {
                        let (page_id, size_id) = resolve_layout_ids(curr, args, None)?;
                        let page = curr.page(page_id).map_err(|e| e.to_string())?;
                        let size = page.size(size_id).ok_or("Layout does not exist.")?;
                        let base = desegnos_core::generate_layout_code(curr, page_id, size_id)
                            .map_err(|e| e.to_string())?;
                        let rewrite_hooks = size
                            .document_source()
                            .is_none_or(|doc| desegnos_core::document_cleanup_can_rewrite_hooks(&base, doc));
                        let (after_slots, materialized) = if rewrite_hooks {
                            desegnos_core::materialize_model_slots(curr, page_id, size_id, &base)
                        } else {
                            (base.clone(), 0)
                        };
                        let (mut formatted, renamed) = if rewrite_hooks {
                            desegnos_core::with_editor_layout_elements(curr, page, size_id, |elements| {
                                desegnos_core::humanize_class_names(&after_slots, elements)
                            })
                        } else {
                            (after_slots, 0)
                        };
                        if let Some((cleaned, _)) = clean_document_code(&formatted, size.code()).map_err(|e| e.to_string())? {
                            formatted = cleaned;
                        }
                        let changed = formatted != base;
                        let next = if changed {
                            curr.apply(
                                curr.revision,
                                Command::SetLayoutCode {
                                    page_id,
                                    size_id,
                                    code: formatted,
                                },
                            )
                            .map_err(|e| e.to_string())?
                        } else {
                            curr.clone()
                        };
                        Ok((
                            next,
                            json!({
                                "ok": true,
                                "action": action,
                                "changed": changed,
                                "materializedSlots": materialized,
                                "renamedClasses": renamed,
                            }),
                        ))
                    }
                    "code_apply_drafts" => {
                        let raw_layouts: Vec<McpLayoutCodeDraft> =
                            serde_json::from_value(args["layouts"].clone())
                                .map_err(|e| format!("Invalid LayoutCodeDraft list: {e}"))?;
                        if raw_layouts.is_empty() {
                            return Err("'layouts' must be a non-empty array of code drafts.".into());
                        }
                        let mut layouts: Vec<LayoutCodeDraft> = Vec::with_capacity(raw_layouts.len());
                        for draft in raw_layouts {
                            let current = curr
                                .page(draft.page_id)
                                .ok()
                                .and_then(|p| p.size(draft.size_id))
                                .and_then(|s| s.code());
                            let (cur_html, cur_css, cur_js) = current
                                .map(|c| (c.html.as_str(), c.css.as_str(), c.js.as_str()))
                                .unwrap_or(("", "", ""));
                            layouts.push(LayoutCodeDraft {
                                page_id: draft.page_id,
                                size_id: draft.size_id,
                                html: parse_code_draft_field(draft.html, cur_html)?,
                                css: parse_code_draft_field(draft.css, cur_css)?,
                                js: parse_code_draft_field(draft.js, cur_js)?,
                            });
                        }
                        let publish = args["publish"] == true;
                        let count = layouts.len();
                        let cmd = if publish {
                            Command::PublishCodeDrafts { layouts }
                        } else {
                            Command::ApplyCodeDrafts { layouts }
                        };
                        let next = curr.apply(curr.revision, cmd).map_err(|e| e.to_string())?;
                        Ok((
                            next,
                            json!({
                                "ok": true,
                                "action": action,
                                "published": publish,
                                "layoutCount": count,
                            }),
                        ))
                    }
                    "extract_styles" => {
                        let extracted = extract_project_tokens(curr);
                        let apply = args["apply"] == true;
                        let next = if apply {
                            curr.apply(
                                curr.revision,
                                Command::ApplyExtractedStyles {
                                    colours: extracted.colours.clone(),
                                    text: extracted.text.clone(),
                                    tokens: extracted.tokens.clone(),
                                },
                            )
                            .map_err(|e| e.to_string())?
                        } else {
                            curr.clone()
                        };
                        Ok((
                            next,
                            json!({
                                "ok": true,
                                "action": action,
                                "applied": apply,
                                "colourCount": extracted.colours.len(),
                                "textStyleCount": extracted.text.len(),
                            }),
                        ))
                    }
                    _ => unreachable!(),
                },
            );
            match commit {
                Ok((rev, pid, mut payload)) => {
                    payload["revision"] = json!(rev);
                    app.push_ui_event("workspace-updated", json!({ "projectId": pid }));
                    McpToolResult::ok_json(payload)
                }
                Err(err) => McpToolResult::err(err.to_string()),
            }
        }
        other => McpToolResult::err(format!("Unsupported manage_requests_and_search action '{other}'.")),
    }
}

pub(crate) async fn tool_manage_project_lifecycle(
    app: &AppHandle,
    auth: Option<&McpAuthCheck>,
    args: &Value,
) -> McpToolResult {
    if let Err(err) = check_auth(auth) {
        return McpToolResult::err(err);
    }
    let Some(action) = args["action"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return McpToolResult::err("'action' is required for manage_project_lifecycle.");
    };

    let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();

    match action {
        "new_project" => {
            let appearance = match args["appearance"].as_str() {
                Some(a) => match parse_appearance(a) {
                    Ok(v) => Some(v),
                    Err(e) => return McpToolResult::err(e),
                },
                None => None,
            };
            let template: Option<CanvasTemplate> = if args["template"].is_string() {
                serde_json::from_value(args["template"].clone()).ok()
            } else {
                None
            };
            match crate::workspace::new_untitled_project(ws_state, appearance, template) {
                Ok(view) => {
                    let pid = view.project.as_ref().map(|p| p.id);
                    sync_workspace_ui(app, auth, true).await;
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    val["projectId"] = json!(pid);
                    McpToolResult::ok_json(val)
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "open_project" => {
            let path = match args["path"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(p) => PathBuf::from(p),
                None => return McpToolResult::err("'path' to a .desegnos file is required."),
            };
            let discard_recovery = args["discardRecovery"].as_bool();
            match crate::workspace::open_project(
                app.clone(),
                ws_state,
                None,
                Some(path),
                discard_recovery,
            )
            .await
            {
                Ok(Some(view)) => {
                    let pid = view.project.as_ref().map(|p| p.id);
                    sync_workspace_ui(app, auth, true).await;
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    val["projectId"] = json!(pid);
                    McpToolResult::ok_json(val)
                }
                Ok(None) => McpToolResult::err("No project was opened."),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "open_recent" => {
            let path = match args["path"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(p) => PathBuf::from(p),
                None => return McpToolResult::err("'path' is required for open_recent."),
            };
            match crate::workspace::open_recent_project(ws_state, path, args["discardRecovery"].as_bool()) {
                Ok(view) => {
                    let pid = view.project.as_ref().map(|p| p.id);
                    sync_workspace_ui(app, auth, true).await;
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    val["projectId"] = json!(pid);
                    McpToolResult::ok_json(val)
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "list_recent" => match crate::workspace::get_recent_projects(ws_state) {
            Ok(recent) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "recent": recent })),
            Err(err) => McpToolResult::err(err.message),
        },
        "forget_recent" => {
            let path = match args["path"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(p) => PathBuf::from(p),
                None => return McpToolResult::err("'path' is required."),
            };
            match crate::recent::forget_recent_project(ws_state, path) {
                Ok(recent) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "recent": recent })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "pin_recent" => {
            let path = match args["path"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(p) => PathBuf::from(p),
                None => return McpToolResult::err("'path' is required."),
            };
            let pinned = args["pinned"].as_bool().unwrap_or(true);
            match crate::recent::set_recent_project_pin(ws_state, path, pinned) {
                Ok(recent) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "recent": recent })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "switch_project" => {
            let pid = match parse_uuid(args, "projectId") {
                Ok(Some(id)) => id,
                Ok(None) => return McpToolResult::err("'projectId' is required."),
                Err(err) => return McpToolResult::err(err),
            };
            match crate::workspace::switch_project(ws_state, pid) {
                Ok(view) => {
                    sync_workspace_ui(app, auth, true).await;
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    val["projectId"] = json!(pid);
                    McpToolResult::ok_json(val)
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "rename_project" => {
            let name = match args["name"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(n) => n.to_owned(),
                None => return McpToolResult::err("'name' is required for rename_project."),
            };
            let rev = {
                let ws = ws_state.locked();
                match ws.project() {
                    Ok(p) => p.revision,
                    Err(e) => return McpToolResult::err(e.to_string()),
                }
            };
            match crate::workspace::rename_project(ws_state, rev, name) {
                Ok(view) => {
                    let val = serde_json::to_value(&view).unwrap_or_else(|_| json!({}));
                    sync_workspace_ui(app, auth, false).await;
                    McpToolResult::ok_json(json!({ "ok": true, "action": action, "result": val }))
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "save" => {
            let is_untitled = {
                let ws = ws_state.locked();
                let view_json = serde_json::to_value(ws.view()).unwrap_or_else(|_| json!({}));
                view_json["untitled"] == true
            };
            let label = args["label"].as_str().map(str::to_owned);
            if is_untitled {
                let current_name = {
                    let ws = ws_state.locked();
                    ws.project()
                        .ok()
                        .map(|p| p.name.trim().to_owned())
                        .filter(|s| !s.is_empty())
                };
                let name = args["name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or(current_name)
                    .unwrap_or_else(|| "Untitled".to_owned());
                let path = args["path"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from);
                match crate::workspace::save_untitled_project(
                    app.clone(),
                    ws_state,
                    name,
                    path,
                    label,
                ) {
                    Ok(outcome) => {
                        sync_workspace_ui(app, auth, false).await;
                        let val = serde_json::to_value(&outcome).unwrap_or_else(|_| json!({}));
                        McpToolResult::ok_json(json!({ "ok": true, "action": action, "outcome": val }))
                    }
                    Err(err) => McpToolResult::err(err.message),
                }
            } else {
                match crate::workspace::save_project_checked(app.clone(), ws_state, false, label).await {
                    Ok(outcome) => {
                        sync_workspace_ui(app, auth, false).await;
                        let val = serde_json::to_value(&outcome).unwrap_or_else(|_| json!({}));
                        McpToolResult::ok_json(json!({ "ok": true, "action": action, "outcome": val }))
                    }
                    Err(err) => McpToolResult::err(err.message),
                }
            }
        }
        "save_as" => {
            let path = match args["path"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(p) => PathBuf::from(p),
                None => return McpToolResult::err("'path' destination .desegnos file is required for save_as."),
            };
            let label = args["label"].as_str().map(str::to_owned);
            match crate::workspace::save_project_as_path(app.clone(), ws_state, path, label).await {
                Ok(outcome) => {
                    sync_workspace_ui(app, auth, false).await;
                    let val = serde_json::to_value(&outcome).unwrap_or_else(|_| json!({}));
                    McpToolResult::ok_json(json!({ "ok": true, "action": action, "outcome": val }))
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "resolve_save_conflict" => {
            let token = match parse_uuid(args, "token") {
                Ok(Some(id)) => id,
                Ok(None) => return McpToolResult::err("'token' is required for resolve_save_conflict."),
                Err(err) => return McpToolResult::err(err),
            };
            let choice = match args["choice"]
                .as_str()
                .map(str::trim)
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("replace") => crate::workspace::SaveConflictChoice::Replace,
                Some("copy") => crate::workspace::SaveConflictChoice::Copy,
                Some("cancel") => crate::workspace::SaveConflictChoice::Cancel,
                _ => {
                    return McpToolResult::err(
                        "'choice' must be 'replace', 'copy', or 'cancel'.",
                    );
                }
            };
            match crate::workspace::resolve_save_conflict(app.clone(), ws_state.clone(), token, choice).await {
                Ok(outcome) => {
                    sync_workspace_ui(app, auth, false).await;
                    let val = serde_json::to_value(&outcome).unwrap_or_else(|_| json!({}));
                    McpToolResult::ok_json(json!({ "ok": true, "action": action, "outcome": val }))
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "save_copy" => {
            let path = match args["path"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(p) => PathBuf::from(p),
                None => return McpToolResult::err("'path' destination .desegnos file is required for save_copy."),
            };
            let project = {
                let ws = ws_state.locked();
                match ws.project().cloned() {
                    Ok(p) => p,
                    Err(e) => return McpToolResult::err(e.to_string()),
                }
            };
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match desegnos_storage::ProjectDatabase::create(&path, &project, 0) {
                Ok(_) => McpToolResult::ok_json(json!({
                    "ok": true,
                    "action": action,
                    "path": path.to_string_lossy(),
                })),
                Err(err) => McpToolResult::err(err.to_string()),
            }
        }
        "close_project" => {
            let pid = match parse_uuid(args, "projectId") {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            let discard = args["discard"] == true;
            match crate::workspace::close_project(app.clone(), ws_state, pid, discard) {
                Ok(view) => {
                    sync_workspace_ui(app, auth, false).await;
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    McpToolResult::ok_json(val)
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "list_versions" => {
            let pid = match parse_uuid(args, "projectId") {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            match crate::workspace::get_project_history(ws_state, pid) {
                Ok(hist) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "history": hist })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "restore_version" => {
            let Some(version) = args["version"].as_i64() else {
                return McpToolResult::err("'version' integer is required.");
            };
            match crate::workspace::restore_version(ws_state, version) {
                Ok(view) => {
                    sync_workspace_ui(app, auth, false).await;
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    McpToolResult::ok_json(val)
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "compact_history" => match crate::workspace::compact_history(ws_state) {
            Ok(report) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "report": report })),
            Err(err) => McpToolResult::err(err.message),
        },
        "create_alternative" => {
            let name = match args["name"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(n) => n.to_owned(),
                None => return McpToolResult::err("'name' is required for create_alternative."),
            };
            match crate::workspace::create_alternative(ws_state, name) {
                Ok(view) => {
                    sync_workspace_ui(app, auth, false).await;
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    McpToolResult::ok_json(val)
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "switch_alternative" => {
            let branch = match args["branch"]
                .as_str()
                .or_else(|| args["name"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(b) => b.to_owned(),
                None => return McpToolResult::err("'branch' name is required for switch_alternative."),
            };
            match crate::workspace::switch_alternative(ws_state, branch) {
                Ok(view) => {
                    sync_workspace_ui(app, auth, false).await;
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    McpToolResult::ok_json(val)
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "rename_alternative" => {
            let from = match args["from"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(s) => s.to_owned(),
                None => return McpToolResult::err("'from' is required."),
            };
            let to = match args["to"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(s) => s.to_owned(),
                None => return McpToolResult::err("'to' is required."),
            };
            match crate::workspace::rename_alternative(ws_state, from, to) {
                Ok(view) => {
                    sync_workspace_ui(app, auth, false).await;
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    McpToolResult::ok_json(val)
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "delete_alternative" => {
            let name = match args["name"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(n) => n.to_owned(),
                None => return McpToolResult::err("'name' is required."),
            };
            match crate::workspace::delete_alternative(ws_state, name) {
                Ok(view) => {
                    sync_workspace_ui(app, auth, false).await;
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    McpToolResult::ok_json(val)
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "recover_project" => {
            let pid = match parse_uuid(args, "projectId") {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            match crate::workspace::recover_project(ws_state, pid) {
                Ok(view) => {
                    sync_workspace_ui(app, auth, true).await;
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    McpToolResult::ok_json(val)
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "dismiss_recovery" => {
            let pid = match parse_uuid(args, "projectId") {
                Ok(Some(id)) => id,
                Ok(None) => return McpToolResult::err("'projectId' is required."),
                Err(err) => return McpToolResult::err(err),
            };
            match crate::workspace::dismiss_recovery(ws_state, pid) {
                Ok(view) => {
                    sync_workspace_ui(app, auth, false).await;
                    let mut val = strip_project_from_workspace_json(
                        serde_json::to_value(&view).unwrap_or_else(|_| json!({})),
                    );
                    val["ok"] = json!(true);
                    val["action"] = json!(action);
                    McpToolResult::ok_json(val)
                }
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "get_export_job" => {
            let Some(export_state) = app.try_state::<Mutex<crate::export::ExportService>>() else {
                return McpToolResult::err("Export service is not initialized.");
            };
            let pid = match parse_uuid(args, "projectId") {
                Ok(Some(id)) => id,
                Ok(None) => match ws_state.locked().project() {
                    Ok(p) => p.id,
                    Err(e) => return McpToolResult::err(e.to_string()),
                },
                Err(err) => return McpToolResult::err(err),
            };
            match crate::export::get_export_job(ws_state, export_state, pid) {
                Ok(job) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "job": job })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "cancel_export" => {
            let Some(export_state) = app.try_state::<Mutex<crate::export::ExportService>>() else {
                return McpToolResult::err("Export service is not initialized.");
            };
            let job_id = match parse_uuid(args, "jobId") {
                Ok(Some(id)) => id,
                Ok(None) => return McpToolResult::err("'jobId' is required for cancel_export."),
                Err(err) => return McpToolResult::err(err),
            };
            match crate::export::cancel_export(export_state, job_id) {
                Ok(job) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "job": job })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "recheck_export" => {
            let pid = match parse_uuid(args, "projectId") {
                Ok(Some(id)) => id,
                Ok(None) => match ws_state.locked().project() {
                    Ok(p) => p.id,
                    Err(e) => return McpToolResult::err(e.to_string()),
                },
                Err(err) => return McpToolResult::err(err),
            };
            match crate::export::recheck_export(ws_state, pid) {
                Ok(check) => McpToolResult::ok_json(json!({ "ok": true, "action": action, "check": check })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "close_preview" => {
            let Some(export_state) = app.try_state::<Mutex<crate::export::ExportService>>() else {
                return McpToolResult::err("Export service is not initialized.");
            };
            let Some(site_state) = app.try_state::<Mutex<crate::local_site::LocalSite>>() else {
                return McpToolResult::err("Preview server state is not initialized.");
            };
            match crate::export::close_preview(export_state, site_state) {
                Ok(()) => McpToolResult::ok_json(json!({ "ok": true, "action": action })),
                Err(err) => McpToolResult::err(err.message),
            }
        }
        "get_preferences" => {
            let settings = crate::project_location::get_app_settings(ws_state)
                .map(|v| serde_json::to_value(&v).unwrap_or_else(|_| json!({})))
                .unwrap_or_else(|_| json!({}));
            McpToolResult::ok_json(json!({
                "ok": true,
                "action": action,
                "settings": settings,
            }))
        }
        "set_preferences" => {
            let mut updated = None;
            if let Some(show) = args["showStartPage"].as_bool() {
                match crate::project_location::set_show_start_page(
                    app.state::<Mutex<crate::workspace::Workspace>>(),
                    show,
                ) {
                    Ok(v) => updated = Some(serde_json::to_value(&v).unwrap_or_else(|_| json!({}))),
                    Err(e) => return McpToolResult::err(e.message),
                }
            }
            if let Some(enter) = args["requestEnterSends"].as_bool() {
                match crate::project_location::set_request_enter_sends(
                    app.state::<Mutex<crate::workspace::Workspace>>(),
                    enter,
                ) {
                    Ok(v) => updated = Some(serde_json::to_value(&v).unwrap_or_else(|_| json!({}))),
                    Err(e) => return McpToolResult::err(e.message),
                }
            }
            if let Some(theme_str) = args["editorTheme"].as_str() {
                let theme: crate::project_location::EditorTheme =
                    match serde_json::from_value(json!(theme_str)) {
                        Ok(t) => t,
                        Err(_) => return McpToolResult::err(format!("Invalid editorTheme '{theme_str}'.")),
                    };
                match crate::project_location::set_editor_theme(
                    app.state::<Mutex<crate::workspace::Workspace>>(),
                    theme,
                ) {
                    Ok(v) => updated = Some(serde_json::to_value(&v).unwrap_or_else(|_| json!({}))),
                    Err(e) => return McpToolResult::err(e.message),
                }
            }
            if let Some(scale_val) = args.get("editorUiScale") {
                let scale = scale_val.as_u64().map(|v| v as u16);
                match crate::project_location::set_editor_ui_scale(
                    app.state::<Mutex<crate::workspace::Workspace>>(),
                    scale,
                ) {
                    Ok(v) => updated = Some(serde_json::to_value(&v).unwrap_or_else(|_| json!({}))),
                    Err(e) => return McpToolResult::err(e.message),
                }
            }
            if let Some(pm_str) = args["pasteMode"].as_str() {
                let pm = match pm_str {
                    "linked" => crate::project_location::PasteMode::Linked,
                    "unlinked" => crate::project_location::PasteMode::Unlinked,
                    other => return McpToolResult::err(format!("Invalid pasteMode '{other}'.")),
                };
                match crate::project_location::set_paste_mode(
                    app.state::<Mutex<crate::workspace::Workspace>>(),
                    pm,
                ) {
                    Ok(v) => updated = Some(serde_json::to_value(&v).unwrap_or_else(|_| json!({}))),
                    Err(e) => return McpToolResult::err(e.message),
                }
            }
            let Some(settings) = updated else {
                return McpToolResult::err("Provide at least one preference field to update.");
            };
            app.push_ui_event("app-settings-updated", json!({}));
            McpToolResult::ok_json(json!({
                "ok": true,
                "action": action,
                "settings": settings,
            }))
        }
        other => McpToolResult::err(format!(
            "Unsupported or owner-only manage_project_lifecycle action '{other}'."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn setup_full_app() -> (AppHandle, PathBuf) {
        let dir = std::env::temp_dir().join(format!("desegnos-mcp-378-379-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let app = AppHandle::new();
        app.manage(crate::data_location::DataDirectory::for_test(dir.clone()));
        let ws = crate::workspace::Workspace::initialize(&app, dir.clone()).unwrap();
        let guard = ws.switch_guard.clone();
        let settings = crate::ai_settings::AiSettingsStore::initialize(&dir, guard.clone()).unwrap();
        let identity = crate::identity::IdentityService::initialize(&dir, guard.clone());
        let exports = crate::export::ExportService::initialize(&dir, guard);
        app.manage(Mutex::new(ws));
        app.manage(Mutex::new(identity));
        app.manage(Mutex::new(crate::website_import::WebsiteImportState::default()));
        app.manage(Mutex::new(exports));
        app.manage(Mutex::new(crate::local_site::LocalSite::default()));
        app.manage(crate::chatgpt::ChatgptState::initialize(settings.chatgpt_directory()));
        app.manage(Mutex::new(settings));
        app.manage(Mutex::new(crate::inline_edit::InlineEditState::default()));
        app.manage(crate::mcp_ui_bridge::McpUiBridge::default());
        app.manage(Mutex::new(
            crate::mcp_parity_structure::McpClipboardState::default(),
        ));
        app.manage(Mutex::new(
            crate::mcp_server::McpServerState::initialize(&app, dir.clone()),
        ));
        (app, dir)
    }

    #[test]
    fn des378_manage_requests_and_search_covers_spatial_requests_find_replace_cleanup_and_cost_guard() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir) = setup_full_app().await;

            let created = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "new_project", "appearance": "dark" }),
                None,
            )
            .await;
            assert!(!created.is_error, "{}", created.text);

            let boundary = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "create_boundary", "name": "Home", "width": 1440, "height": 900 }),
                None,
            )
            .await;
            assert!(!boundary.is_error, "{}", boundary.text);
            let boundary_json: Value = serde_json::from_str(&boundary.text).unwrap();
            let page_id = boundary_json["pageId"].as_str().unwrap().to_owned();
            let size_id = boundary_json["sizeId"].as_str().unwrap().to_owned();

            let heading = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "kind": "heading",
                    "text": "OldBrand Studio",
                    "x": 40.0,
                    "y": 40.0,
                    "width": 400.0,
                    "height": 64.0
                }),
                None,
            )
            .await;
            assert!(!heading.is_error, "{}", heading.text);
            let el_id = serde_json::from_str::<Value>(&heading.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .to_owned();

            let unconfirmed = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({ "action": "submit_request", "prompt": "Add footer" }),
                None,
            )
            .await;
            assert!(unconfirmed.is_error);
            assert!(unconfirmed.text.contains("confirmProviderCall"));

            let spatial = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({
                    "action": "create_request",
                    "text": "Add animated subtle glow behind this heading",
                    "targets": [{ "kind": "element", "page": page_id, "size": size_id, "id": el_id }]
                }),
                None,
            )
            .await;
            assert!(!spatial.is_error, "{}", spatial.text);

            let replace = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({
                    "action": "project_find_replace",
                    "query": "OldBrand",
                    "replacement": "Desegnos",
                    "scope": "all"
                }),
                None,
            )
            .await;
            assert!(!replace.is_error, "{}", replace.text);

            let code_after = crate::mcp_tools::execute_mcp_tool(
                &app,
                "read_code",
                &json!({ "pageId": page_id, "sizeId": size_id, "kind": "html" }),
                None,
            )
            .await;
            assert!(code_after.text.contains("Desegnos Studio"));

            crate::mcp_server::shutdown(&app);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des379_end_to_end_blank_to_export_mcp_parity_workflow() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir) = setup_full_app().await;

            let new_res = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "new_project", "appearance": "dark" }),
                None,
            )
            .await;
            assert!(!new_res.is_error, "{}", new_res.text);

            let save_path = dir.join("parity-e2e.desegnos");
            let saved = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({
                    "action": "save",
                    "name": "Parity E2E",
                    "path": save_path.to_string_lossy()
                }),
                None,
            )
            .await;
            assert!(!saved.is_error, "{}", saved.text);
            assert!(save_path.exists());

            let boundary = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "create_boundary", "name": "Home", "width": 1440, "height": 900 }),
                None,
            )
            .await;
            assert!(!boundary.is_error, "{}", boundary.text);
            let boundary_json: Value = serde_json::from_str(&boundary.text).unwrap();
            let page_id = boundary_json["pageId"].as_str().unwrap().to_owned();
            let desktop_id = boundary_json["sizeId"].as_str().unwrap().to_owned();

            let h1 = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": desktop_id,
                    "kind": "heading",
                    "text": "Design Without Limits",
                    "x": 64.0,
                    "y": 64.0,
                    "width": 520.0,
                    "height": 72.0,
                    "color": "#f8fafc"
                }),
                None,
            )
            .await;
            assert!(!h1.is_error, "{}", h1.text);
            let h1_id = serde_json::from_str::<Value>(&h1.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .to_owned();

            let cta = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": desktop_id,
                    "kind": "button",
                    "text": "Get Started",
                    "x": 64.0,
                    "y": 160.0,
                    "width": 180.0,
                    "height": 48.0,
                    "fill": "#3b82f6"
                }),
                None,
            )
            .await;
            assert!(!cta.is_error, "{}", cta.text);
            let cta_id = serde_json::from_str::<Value>(&cta.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .to_owned();

            let logical_grp = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "group_logical",
                    "pageId": page_id,
                    "sizeId": desktop_id,
                    "elementIds": [h1_id, cta_id]
                }),
                None,
            )
            .await;
            assert!(!logical_grp.is_error, "{}", logical_grp.text);
            assert_eq!(
                serde_json::from_str::<Value>(&logical_grp.text).unwrap()["domCssUnchanged"],
                true
            );

            let phone = crate::mcp_tools::execute_mcp_tool(
                &app,
                "add_layout",
                &json!({ "pageId": page_id, "label": "Phone", "width": 390, "height": 844 }),
                None,
            )
            .await;
            assert!(!phone.is_error, "{}", phone.text);
            let phone_id = serde_json::from_str::<Value>(&phone.text).unwrap()["sizeId"]
                .as_str()
                .unwrap()
                .to_owned();

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "copy", "pageId": page_id, "sizeId": desktop_id, "elementIds": [cta_id] }),
                None,
            ).await.is_error);
            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "paste", "pageId": page_id, "sizeId": phone_id }),
                None,
            ).await.is_error);

            let svg_paste = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({
                    "action": "paste_content",
                    "pageId": page_id,
                    "sizeId": desktop_id,
                    "kind": "svg",
                    "content": "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"32\" height=\"32\"><circle cx=\"16\" cy=\"16\" r=\"14\" fill=\"#38bdf8\"/></svg>",
                    "x": 280.0,
                    "y": 160.0,
                    "width": 32.0,
                    "height": 32.0
                }),
                None,
            )
            .await;
            assert!(!svg_paste.is_error, "{}", svg_paste.text);

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({ "action": "set_page_background", "pageId": page_id, "background": "#0f172a" }),
                None,
            ).await.is_error);

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "navigate_and_select",
                &json!({ "action": "save_view", "name": "Hero Shot", "x": 0.0, "y": 0.0, "zoom": 1.0 }),
                None,
            ).await.is_error);

            assert!(!crate::mcp_tools::execute_mcp_tool(&app, "undo", &json!({}), None).await.is_error);
            assert!(!crate::mcp_tools::execute_mcp_tool(&app, "redo", &json!({}), None).await.is_error);

            let save2 = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "save", "label": "E2E checkpoint" }),
                None,
            )
            .await;
            assert!(!save2.is_error, "{}", save2.text);

            let versions = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "list_versions" }),
                None,
            )
            .await;
            assert!(!versions.is_error, "{}", versions.text);
            let default_branch = serde_json::from_str::<Value>(&versions.text).unwrap()["history"]["currentBranch"]
                .as_str()
                .unwrap_or("Main")
                .to_owned();

            let alt = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "create_alternative", "name": "warm-variant" }),
                None,
            )
            .await;
            assert!(!alt.is_error, "{}", alt.text);
            let back = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "switch_alternative", "branch": default_branch }),
                None,
            )
            .await;
            assert!(!back.is_error, "{}", back.text);

            let closed = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "close_project", "discard": false }),
                None,
            )
            .await;
            assert!(!closed.is_error, "{}", closed.text);

            let reopened = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "open_project", "path": save_path.to_string_lossy(), "discardRecovery": true }),
                None,
            )
            .await;
            assert!(!reopened.is_error, "{}", reopened.text);

            let obs = crate::mcp_tools::execute_mcp_tool(&app, "observe_editor", &json!({}), None).await;
            assert!(!obs.is_error, "{}", obs.text);
            assert!(obs.text.contains("Hero Shot"));

            let export_dir = dir.join("exported-site");
            std::fs::create_dir_all(&export_dir).unwrap();
            let exported = crate::mcp_tools::execute_mcp_tool(
                &app,
                "export_project",
                &json!({ "destination": export_dir.to_string_lossy() }),
                None,
            )
            .await;
            assert!(!exported.is_error, "{}", exported.text);
            let exp_json: Value = serde_json::from_str(&exported.text).unwrap();
            let out_root = exp_json["outputFolder"]
                .as_str()
                .or_else(|| exp_json["destination"].as_str())
                .map(PathBuf::from)
                .unwrap_or_else(|| export_dir.clone());
            let mut found_html = false;
            let mut found_asset = false;
            let mut stack = vec![out_root, export_dir.clone()];
            while let Some(d) = stack.pop() {
                if let Ok(entries) = std::fs::read_dir(&d) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.is_dir() {
                            stack.push(p);
                        } else if p.extension().and_then(|e| e.to_str()) == Some("html") {
                            if let Ok(txt) = std::fs::read_to_string(&p)
                                && txt.contains("Design Without Limits")
                            {
                                found_html = true;
                            }
                        } else if p.extension().and_then(|e| e.to_str()) == Some("svg") {
                            found_asset = true;
                        }
                    }
                }
            }
            assert!(found_html, "Exported HTML missing design content: {}", exported.text);
            assert!(found_asset, "Exported SVG asset missing: {}", exported.text);

            let refused_owner = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "set_mcp_enabled", "enabled": true }),
                None,
            )
            .await;
            assert!(refused_owner.is_error);

            crate::mcp_server::shutdown(&app);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des378_des379_code_find_format_save_workspace_sync_and_export_lifecycle() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir) = setup_full_app().await;
            let (tx, rx) = std::sync::mpsc::channel();
            app.set_event_sink(tx, std::sync::Arc::new(|| {}));

            let created = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "new_project", "appearance": "dark" }),
                None,
            )
            .await;
            assert!(!created.is_error, "{}", created.text);

            let boundary = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "create_boundary", "name": "Landing", "width": 1440, "height": 900 }),
                None,
            )
            .await;
            assert!(!boundary.is_error, "{}", boundary.text);
            let b_json: Value = serde_json::from_str(&boundary.text).unwrap();
            let page_id = b_json["pageId"].as_str().unwrap().to_owned();
            let size_id = b_json["sizeId"].as_str().unwrap().to_owned();

            let h = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "kind": "heading",
                    "text": "UniqueSearchMarker",
                    "x": 40.0,
                    "y": 40.0,
                    "width": 320.0,
                    "height": 60.0
                }),
                None,
            )
            .await;
            assert!(!h.is_error, "{}", h.text);

            let found = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({ "action": "code_find", "query": "UniqueSearchMarker" }),
                None,
            )
            .await;
            assert!(!found.is_error, "{}", found.text);
            let found_json: Value = serde_json::from_str(&found.text).unwrap();
            assert!(found_json["count"].as_u64().unwrap() >= 1);

            let formatted = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({ "action": "code_format", "pageId": page_id, "sizeId": size_id }),
                None,
            )
            .await;
            assert!(!formatted.is_error, "{}", formatted.text);

            for guarded in [
                "retry_request",
                "reply_request",
                "search_web_reference",
                "inspect_website_reference",
                "analyze_identity",
            ] {
                let refused = crate::mcp_tools::execute_mcp_tool(
                    &app,
                    "manage_requests_and_search",
                    &json!({ "action": guarded }),
                    None,
                )
                .await;
                assert!(refused.is_error, "{guarded} must require confirmProviderCall");
                assert!(refused.text.contains("confirmProviderCall"));
            }

            let _: Vec<_> = rx.try_iter().collect();

            let save_path = dir.join("saved-sync-test.desegnos");
            let saved = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({
                    "action": "save",
                    "name": "Saved Sync Site",
                    "path": save_path.to_string_lossy()
                }),
                None,
            )
            .await;
            assert!(!saved.is_error, "{}", saved.text);
            let save_events: Vec<(String, Value)> = rx.try_iter().collect();
            assert!(
                save_events.iter().any(|(name, _)| name == "workspace-updated"),
                "save must push workspace-updated so GPUI title bar and Unsaved footer refresh immediately"
            );

            let ws_view = serde_json::to_value(
                app.state::<Mutex<crate::workspace::Workspace>>()
                    .locked()
                    .view(),
            )
            .unwrap();
            assert_eq!(ws_view["untitled"], json!(false));
            assert_eq!(ws_view["dirty"], json!(false));

            let prefs = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "set_preferences", "pasteMode": "unlinked" }),
                None,
            )
            .await;
            assert!(!prefs.is_error, "{}", prefs.text);
            let pref_events: Vec<(String, Value)> = rx.try_iter().collect();
            assert!(
                pref_events.iter().any(|(name, _)| name == "app-settings-updated"),
                "set_preferences must emit app-settings-updated"
            );

            let job = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "get_export_job" }),
                None,
            )
            .await;
            assert!(!job.is_error, "{}", job.text);

            let recheck = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "recheck_export" }),
                None,
            )
            .await;
            assert!(!recheck.is_error, "{}", recheck.text);

            let close_prev = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "close_preview" }),
                None,
            )
            .await;
            assert!(!close_prev.is_error, "{}", close_prev.text);

            crate::mcp_server::shutdown(&app);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des378_v3_retry_preserves_thread_element_scope_3x_spatial_area_camelcase_drafts_and_local_import() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir) = setup_full_app().await;
            {
                let ai_state = app.state::<Mutex<crate::ai_settings::AiSettingsStore>>();
                let mut guard = ai_state.locked();
                guard.provider = desegnos_ai::ProviderId::Openai;
                guard.authentication = desegnos_ai::AuthenticationMethod::ApiKey;
            }

            let created = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "new_project", "appearance": "dark" }),
                None,
            )
            .await;
            assert!(!created.is_error, "{}", created.text);

            let boundary = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "create_boundary", "name": "Home", "width": 1440, "height": 900 }),
                None,
            )
            .await;
            assert!(!boundary.is_error, "{}", boundary.text);
            let b_json: Value = serde_json::from_str(&boundary.text).unwrap();
            let page_id = b_json["pageId"].as_str().unwrap().to_owned();
            let desktop_id = b_json["sizeId"].as_str().unwrap().to_owned();

            let phone = crate::mcp_tools::execute_mcp_tool(
                &app,
                "add_layout",
                &json!({ "pageId": page_id, "label": "Phone", "width": 390, "height": 844 }),
                None,
            )
            .await;
            assert!(!phone.is_error, "{}", phone.text);
            let phone_id = serde_json::from_str::<Value>(&phone.text).unwrap()["sizeId"]
                .as_str()
                .unwrap()
                .to_owned();

            let heading = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": desktop_id,
                    "kind": "heading",
                    "text": "Hero Headline",
                    "x": 40.0,
                    "y": 40.0,
                    "width": 360.0,
                    "height": 64.0
                }),
                None,
            )
            .await;
            assert!(!heading.is_error, "{}", heading.text);
            let el_id = serde_json::from_str::<Value>(&heading.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .to_owned();

            let submitted = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({
                    "action": "submit_request",
                    "pageId": page_id,
                    "sizeId": desktop_id,
                    "elementIds": [el_id],
                    "areaRect": { "x": 30.0, "y": 30.0, "width": 400.0, "height": 120.0 },
                    "mode": "element",
                    "variations": 3,
                    "prompt": "Refine typography hierarchy",
                    "confirmProviderCall": true
                }),
                None,
            )
            .await;
            assert!(!submitted.is_error, "{}", submitted.text);
            let sub_json: Value = serde_json::from_str(&submitted.text).unwrap();
            let thread_id = sub_json["inlineEdit"]["threadId"].as_str().unwrap().to_owned();
            assert_eq!(sub_json["inlineEdit"]["status"], json!("failed"));
            assert_eq!(sub_json["inlineEdit"]["variationCount"], json!(3));
            assert_eq!(sub_json["inlineEdit"]["generationMode"], json!("element"));
            assert_eq!(sub_json["inlineEdit"]["elementIds"], json!([el_id]));
            assert_eq!(sub_json["inlineEdit"]["areaRect"]["width"], json!(400.0));

            let retried = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({
                    "action": "retry_request",
                    "requestId": thread_id,
                    "sizeId": phone_id,
                    "confirmProviderCall": true
                }),
                None,
            )
            .await;
            assert!(!retried.is_error, "{}", retried.text);
            let retry_json: Value = serde_json::from_str(&retried.text).unwrap();
            assert_eq!(
                retry_json["inlineEdit"]["threadId"],
                json!(thread_id),
                "retry_request must reuse the exact same threadId"
            );
            assert_eq!(
                retry_json["inlineEdit"]["sizeId"],
                json!(desktop_id),
                "retry_request must preserve the original Desktop layout instead of caller Phone sizeId"
            );
            assert_eq!(retry_json["inlineEdit"]["elementIds"], json!([el_id]));
            assert_eq!(retry_json["inlineEdit"]["generationMode"], json!("element"));
            assert_eq!(retry_json["inlineEdit"]["variationCount"], json!(3));
            assert_eq!(retry_json["inlineEdit"]["areaRect"]["width"], json!(400.0));

            let hist = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({ "action": "list_request_history" }),
                None,
            )
            .await;
            assert!(!hist.is_error, "{}", hist.text);
            let hist_json: Value = serde_json::from_str(&hist.text).unwrap();
            assert_eq!(
                hist_json["entries"]["jobs"].as_array().map(Vec::len),
                Some(1),
                "retrying a failed thread must not create a duplicate history thread: {}",
                hist.text
            );

            let draft = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({
                    "action": "code_apply_drafts",
                    "layouts": [{
                        "pageId": page_id,
                        "sizeId": desktop_id,
                        "html": format!("<main class=\"desegnos-page\" data-desegnos-id=\"{page_id}\"><h1 data-d=\"{el_id}\">CamelCase Draft</h1></main>"),
                        "css": format!("[data-d=\"{el_id}\"] {{ color: #38bdf8; }}"),
                        "js": ""
                    }]
                }),
                None,
            )
            .await;
            assert!(!draft.is_error, "camelCase code_apply_drafts failed: {}", draft.text);

            let local_html = dir.join("local-site.html");
            std::fs::write(
                &local_html,
                "<!doctype html><html><head><title>Local Sample</title><style>body{margin:0;background:#111;color:#fff}.hero{padding:32px;font-size:28px}</style></head><body><section class=\"hero\">Imported Locally</section></body></html>",
            )
            .unwrap();
            let imported = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({
                    "action": "import_website",
                    "path": local_html.to_string_lossy()
                }),
                None,
            )
            .await;
            assert!(!imported.is_error, "local import_website failed: {}", imported.text);
            let imp_json: Value = serde_json::from_str(&imported.text).unwrap();
            assert!(imp_json["result"]["pages"].as_u64().unwrap_or(0) >= 1);

            crate::mcp_server::shutdown(&app);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des379_v3_save_as_rebinds_workspace_preserves_history_and_clears_dirty() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir) = setup_full_app().await;

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "new_project", "appearance": "dark" }),
                None,
            ).await.is_error);

            let path_a = dir.join("project-a.desegnos");
            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "save", "name": "Project A", "path": path_a.to_string_lossy(), "label": "v1" }),
                None,
            ).await.is_error);

            let b = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "create_boundary", "name": "Home", "width": 1440, "height": 900 }),
                None,
            )
            .await;
            assert!(!b.is_error, "{}", b.text);
            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "save", "label": "v2" }),
                None,
            ).await.is_error);

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "create_boundary", "name": "About", "width": 1440, "height": 900 }),
                None,
            ).await.is_error);

            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            assert_eq!(serde_json::to_value(ws_state.locked().view()).unwrap()["dirty"], json!(true));

            let path_b = dir.join("project-b.desegnos");
            let save_as = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({
                    "action": "save_as",
                    "path": path_b.to_string_lossy(),
                    "label": "v3-save-as"
                }),
                None,
            )
            .await;
            assert!(!save_as.is_error, "save_as failed: {}", save_as.text);
            assert!(path_b.exists());

            let view_after = serde_json::to_value(ws_state.locked().view()).unwrap();
            assert_eq!(view_after["dirty"], json!(false));
            assert_eq!(view_after["untitled"], json!(false));
            let active_path = view_after["path"].as_str().unwrap_or_default().to_ascii_lowercase();
            assert!(
                active_path.ends_with("project-b.desegnos"),
                "save_as must rebind active workspace path to project-b.desegnos, got {active_path}"
            );

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "create_boundary", "name": "Pricing", "width": 1440, "height": 900 }),
                None,
            ).await.is_error);
            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "save", "label": "v2-on-rebound" }),
                None,
            ).await.is_error);

            let versions = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "list_versions" }),
                None,
            )
            .await;
            assert!(!versions.is_error, "{}", versions.text);
            let hist_json: Value = serde_json::from_str(&versions.text).unwrap();
            assert!(
                hist_json["history"]["versions"].as_array().map(Vec::len).unwrap_or(0) >= 2,
                "subsequent save after save_as must append version to rebound file: {}",
                versions.text
            );

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "create_boundary", "name": "Contact", "width": 1440, "height": 900 }),
                None,
            ).await.is_error);
            let path_c = dir.join("project-c-copy.desegnos");
            let copy = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "save_copy", "path": path_c.to_string_lossy() }),
                None,
            )
            .await;
            assert!(!copy.is_error, "{}", copy.text);
            let view_after_copy = serde_json::to_value(ws_state.locked().view()).unwrap();
            assert_eq!(view_after_copy["dirty"], json!(true));
            assert!(
                view_after_copy["path"]
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .ends_with("project-b.desegnos"),
                "save_copy must NOT rebind active workspace path"
            );

            crate::mcp_server::shutdown(&app);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des379_v4_save_as_preserves_full_version_history_branches_restore_and_leaves_original_unchanged() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir) = setup_full_app().await;

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "new_project", "appearance": "dark" }),
                None,
            ).await.is_error);

            let path_a = dir.join("history-orig.desegnos");
            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "save", "name": "History Project", "path": path_a.to_string_lossy(), "label": "Checkpoint 1" }),
                None,
            ).await.is_error);

            for (idx, page_name) in ["Landing", "Features", "Pricing"].iter().enumerate() {
                assert!(!crate::mcp_tools::execute_mcp_tool(
                    &app,
                    "create_and_transform",
                    &json!({ "action": "create_boundary", "name": page_name, "width": 1440, "height": 900 }),
                    None,
                ).await.is_error);
                assert!(!crate::mcp_tools::execute_mcp_tool(
                    &app,
                    "manage_project_lifecycle",
                    &json!({ "action": "save", "label": format!("Checkpoint {}", idx + 2) }),
                    None,
                ).await.is_error);
            }

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "create_alternative", "name": "warm-branch" }),
                None,
            ).await.is_error);
            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "create_boundary", "name": "Warm Promo", "width": 1440, "height": 900 }),
                None,
            ).await.is_error);
            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "save", "label": "Warm Save" }),
                None,
            ).await.is_error);

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "switch_alternative", "branch": "Main" }),
                None,
            ).await.is_error);

            let before_hist = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "list_versions" }),
                None,
            )
            .await;
            assert!(!before_hist.is_error, "{}", before_hist.text);
            let before_json: Value = serde_json::from_str(&before_hist.text).unwrap();
            let before_versions = before_json["history"]["versions"].as_array().unwrap();
            let before_ids: Vec<i64> = before_versions
                .iter()
                .map(|v| v["id"].as_i64().unwrap())
                .collect();
            assert!(
                before_ids.len() >= 4,
                "expected >= 4 saved versions before Save As, got {:?}",
                before_ids
            );

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "create_boundary", "name": "Dirty Before Save As", "width": 1440, "height": 900 }),
                None,
            ).await.is_error);

            let path_b = dir.join("history-saveas.desegnos");
            let save_as = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({
                    "action": "save_as",
                    "path": path_b.to_string_lossy(),
                    "label": "Save As Head"
                }),
                None,
            )
            .await;
            assert!(!save_as.is_error, "save_as failed: {}", save_as.text);
            assert!(path_b.exists());

            let after_hist = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "list_versions" }),
                None,
            )
            .await;
            assert!(!after_hist.is_error, "{}", after_hist.text);
            let after_json: Value = serde_json::from_str(&after_hist.text).unwrap();
            let after_versions = after_json["history"]["versions"].as_array().unwrap();
            let after_ids: Vec<i64> = after_versions
                .iter()
                .map(|v| v["id"].as_i64().unwrap())
                .collect();
            for id in &before_ids {
                assert!(
                    after_ids.contains(id),
                    "Save As lost prior version id {id}: before={before_ids:?}, after={after_ids:?}"
                );
            }
            assert!(
                after_ids.len() > before_ids.len(),
                "dirty Save As should preserve all prior versions plus new head: before={before_ids:?}, after={after_ids:?}"
            );
            let branch_names: Vec<&str> = after_json["history"]["branches"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|b| b["name"].as_str())
                .collect();
            assert!(
                branch_names.contains(&"Main") && branch_names.contains(&"warm-branch"),
                "Save As must preserve all branches: {branch_names:?}"
            );

            let path_clean = dir.join("history-saveas-clean.desegnos");
            let clean_save_as = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "save_as", "path": path_clean.to_string_lossy() }),
                None,
            )
            .await;
            assert!(!clean_save_as.is_error, "clean save_as failed: {}", clean_save_as.text);
            let clean_hist = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "list_versions" }),
                None,
            )
            .await;
            let clean_ids: Vec<i64> = serde_json::from_str::<Value>(&clean_hist.text).unwrap()["history"]["versions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["id"].as_i64().unwrap())
                .collect();
            assert_eq!(
                clean_ids, after_ids,
                "clean Save As without label must keep exact version IDs intact"
            );

            let restored = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "restore_version", "version": before_ids[0] }),
                None,
            )
            .await;
            assert!(!restored.is_error, "restore_version on Save As file failed: {}", restored.text);

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "close_project", "discard": true }),
                None,
            ).await.is_error);
            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "open_project", "path": path_b.to_string_lossy(), "discardRecovery": true }),
                None,
            ).await.is_error);
            let reopened_hist = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "list_versions" }),
                None,
            )
            .await;
            let reopened_ids: Vec<i64> = serde_json::from_str::<Value>(&reopened_hist.text).unwrap()["history"]["versions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v["id"].as_i64().unwrap())
                .collect();
            assert_eq!(reopened_ids, after_ids, "Save As history must survive close + reopen");

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "close_project", "discard": true }),
                None,
            ).await.is_error);
            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "open_project", "path": path_a.to_string_lossy(), "discardRecovery": true }),
                None,
            ).await.is_error);
            let orig_hist = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "list_versions" }),
                None,
            )
            .await;
            assert!(
                !orig_hist.text.contains("Save As Head"),
                "original file must remain unmodified by Save As: {}",
                orig_hist.text
            );

            crate::mcp_server::shutdown(&app);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des378_and_des379_multiturn_3x_reply_retry_renamed_save_multipage_preview_and_export_sync() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir) = setup_full_app().await;
            {
                let ai_state = app.state::<Mutex<crate::ai_settings::AiSettingsStore>>();
                let mut guard = ai_state.locked();
                guard.provider = desegnos_ai::ProviderId::Openai;
                guard.authentication = desegnos_ai::AuthenticationMethod::ApiKey;
            }

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "new_project", "appearance": "dark" }),
                None,
            ).await.is_error);

            // DES-379 Bug A: rename_project("Breakwater Coffee") -> save(path) without `name`
            // must preserve "Breakwater Coffee" instead of resetting to "Untitled".
            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "rename_project", "name": "Breakwater Coffee" }),
                None,
            ).await.is_error);

            let saved_path = dir.join("breakwater.desegnos");
            let saved = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "save", "path": saved_path.to_string_lossy() }),
                None,
            )
            .await;
            assert!(!saved.is_error, "{}", saved.text);
            {
                let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
                let ws = ws_state.locked();
                assert_eq!(
                    ws.project().unwrap().name,
                    "Breakwater Coffee",
                    "save without explicit name on renamed untitled project must keep renamed title"
                );
            }

            // Create multi-page website (Home + About) with Phone layout on Home.
            let home = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "create_boundary", "name": "Home", "width": 1440, "height": 900 }),
                None,
            )
            .await;
            assert!(!home.is_error, "{}", home.text);
            let home_json: Value = serde_json::from_str(&home.text).unwrap();
            let home_id = home_json["pageId"].as_str().unwrap().to_owned();
            let desktop_id = home_json["sizeId"].as_str().unwrap().to_owned();

            let about = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_page",
                &json!({ "name": "About", "path": "/about", "width": 1440, "height": 900 }),
                None,
            )
            .await;
            assert!(!about.is_error, "{}", about.text);
            let about_id = serde_json::from_str::<Value>(&about.text).unwrap()["pageId"]
                .as_str()
                .unwrap()
                .to_owned();

            let phone = crate::mcp_tools::execute_mcp_tool(
                &app,
                "add_layout",
                &json!({
                    "pageId": home_id,
                    "sourceSizeId": desktop_id,
                    "label": "Phone",
                    "width": 390,
                    "height": 844
                }),
                None,
            )
            .await;
            assert!(!phone.is_error, "{}", phone.text);
            let phone_id = serde_json::from_str::<Value>(&phone.text).unwrap()["sizeId"]
                .as_str()
                .unwrap()
                .to_owned();

            let hero = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": home_id,
                    "sizeId": phone_id,
                    "kind": "heading",
                    "text": "Small-Batch Roastery",
                    "x": 24.0,
                    "y": 32.0,
                    "width": 320.0,
                    "height": 56.0
                }),
                None,
            )
            .await;
            assert!(!hero.is_error, "{}", hero.text);
            let hero_id = serde_json::from_str::<Value>(&hero.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .to_owned();

            // DES-379 Bug B & C: multi-page prepare_preview succeeds with omitted pageIds AND with [home, about],
            // and export_project advances revision cleanly without leaving preview stale.
            let prev_default = crate::mcp_tools::execute_mcp_tool(
                &app,
                "prepare_preview",
                &json!({}),
                None,
            )
            .await;
            assert!(!prev_default.is_error, "omitted pageIds multi-page preview failed: {}", prev_default.text);

            let prev_both = crate::mcp_tools::execute_mcp_tool(
                &app,
                "prepare_preview",
                &json!({ "pageIds": [home_id, about_id] }),
                None,
            )
            .await;
            assert!(!prev_both.is_error, "multi-page pageIds preview failed: {}", prev_both.text);

            let (tx, rx) = std::sync::mpsc::channel();
            app.set_event_sink(tx, std::sync::Arc::new(|| {}));
            let export_dir = dir.join("exported-site");
            std::fs::create_dir_all(&export_dir).unwrap();
            let exported = crate::mcp_tools::execute_mcp_tool(
                &app,
                "export_project",
                &json!({ "destination": export_dir.to_string_lossy() }),
                None,
            )
            .await;
            assert!(!exported.is_error, "{}", exported.text);
            let export_events: Vec<(String, Value)> = rx.try_iter().collect();
            assert!(
                export_events.iter().any(|(name, _)| name == "workspace-updated"),
                "export_project must push workspace-updated after RecordExport bumps workspace revision"
            );
            let exported_json: Value = serde_json::from_str(&exported.text).unwrap();
            let written_dir = std::path::PathBuf::from(
                exported_json["result"]["path"]
                    .as_str()
                    .expect("export result path"),
            );
            assert!(
                written_dir.join("index.html").is_file()
                    || written_dir.join("home.html").is_file(),
                "expected index.html or home.html in {written_dir:?}"
            );
            assert!(written_dir.join("about.html").is_file());
            assert!(written_dir.join("about.css").is_file());
            let about_html = std::fs::read_to_string(written_dir.join("about.html")).unwrap();
            assert!(
                about_html.contains("about.css") && !about_html.contains("index.css"),
                "DES-382: secondary page about.html must link about.css and never index.css: {about_html}"
            );

            // DES-378: 3x Phone request -> reply_request follow-up -> retry_request(requestId=thread, pageId=Home, sizeId=Desktop)
            // preserves threadId, Phone sizeId, hero element scope, and 3 variations on the fast live-thread path.
            let turn1 = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({
                    "action": "submit_request",
                    "pageId": home_id,
                    "sizeId": phone_id,
                    "elementIds": [hero_id],
                    "mode": "element",
                    "variations": 3,
                    "prompt": "Tighten mobile headline leading",
                    "confirmProviderCall": true
                }),
                None,
            )
            .await;
            assert!(!turn1.is_error, "{}", turn1.text);
            let turn1_json: Value = serde_json::from_str(&turn1.text).unwrap();
            let thread_id = turn1_json["inlineEdit"]["threadId"].as_str().unwrap().to_owned();
            assert_eq!(turn1_json["inlineEdit"]["variationCount"], json!(3));

            let turn2 = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({
                    "action": "reply_request",
                    "requestId": thread_id,
                    "prompt": "Also warm the subtitle contrast",
                    "confirmProviderCall": true
                }),
                None,
            )
            .await;
            assert!(!turn2.is_error, "{}", turn2.text);
            let turn2_json: Value = serde_json::from_str(&turn2.text).unwrap();
            assert_eq!(turn2_json["inlineEdit"]["threadId"], json!(thread_id));
            assert_eq!(
                turn2_json["inlineEdit"]["variationCount"],
                json!(3),
                "reply_request must preserve 3x variation_count on follow-up turns"
            );

            let retried = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({
                    "action": "retry_request",
                    "requestId": thread_id,
                    "pageId": home_id,
                    "sizeId": desktop_id,
                    "confirmProviderCall": true
                }),
                None,
            )
            .await;
            assert!(!retried.is_error, "{}", retried.text);
            let retry_json: Value = serde_json::from_str(&retried.text).unwrap();
            assert_eq!(retry_json["inlineEdit"]["threadId"], json!(thread_id));
            assert_eq!(
                retry_json["inlineEdit"]["sizeId"],
                json!(phone_id),
                "retry_request must keep the Phone follow-up layout even when incidental Desktop sizeId is passed"
            );
            assert_eq!(retry_json["inlineEdit"]["elementIds"], json!([hero_id]));
            assert_eq!(retry_json["inlineEdit"]["variationCount"], json!(3));

            crate::mcp_server::shutdown(&app);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
