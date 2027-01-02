use std::sync::Mutex;
use std::time::Duration;

use desegnos_core::{Command, GridSettings, RulerGuide};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::host::{AppHandle, Manager};
use crate::mcp_server::{McpAuthCheck, McpServerState};
use crate::mcp_tools::{McpToolResult, capture_layout_screenshot_for_mcp, project_overview_json};
use crate::mcp_ui_bridge;
use crate::native_files::LockExt;

const UI_BRIDGE_TIMEOUT: Duration = Duration::from_secs(8);

fn check_auth(auth: Option<&McpAuthCheck>) -> Result<(), String> {
    if let Some(check) = auth {
        check()?;
    }
    Ok(())
}

fn mcp_non_secret_status(app: &AppHandle) -> Value {
    if let Some(state) = app.try_state::<Mutex<McpServerState>>() {
        let view = state.locked().view();
        json!({
            "enabled": view.enabled,
            "running": view.running,
            "toolCount": view.tool_count,
            "error": view.error,
        })
    } else {
        json!({
            "enabled": false,
            "running": false,
            "toolCount": crate::mcp_tools::mcp_tool_definitions().len(),
            "error": null,
        })
    }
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

pub(crate) async fn execute_parity_tool(
    app: &AppHandle,
    auth: Option<&McpAuthCheck>,
    name: &str,
    args: &Value,
) -> Option<McpToolResult> {
    match name {
        "observe_editor" => Some(tool_observe_editor(app, auth, args).await),
        "navigate_and_select" => Some(tool_navigate_and_select(app, auth, args).await),
        "manage_structure" => Some(
            crate::mcp_parity_structure::tool_manage_structure(app, auth, args).await,
        ),
        "clipboard_action" => Some(
            crate::mcp_parity_structure::tool_clipboard_action(app, auth, args).await,
        ),
        "create_and_transform" => Some(
            crate::mcp_parity_design::tool_create_and_transform(app, auth, args).await,
        ),
        "inspect_and_edit_properties" => Some(
            crate::mcp_parity_design::tool_inspect_and_edit_properties(app, auth, args).await,
        ),
        "manage_requests_and_search" => Some(
            crate::mcp_parity_workflow::tool_manage_requests_and_search(app, auth, args).await,
        ),
        "manage_project_lifecycle" => Some(
            crate::mcp_parity_workflow::tool_manage_project_lifecycle(app, auth, args).await,
        ),
        _ => None,
    }
}

async fn tool_observe_editor(
    app: &AppHandle,
    auth: Option<&McpAuthCheck>,
    args: &Value,
) -> McpToolResult {
    if let Err(err) = check_auth(auth) {
        return McpToolResult::err(err);
    }
    let ui_snapshot = mcp_ui_bridge::request_ui(
        app,
        auth,
        "observe_editor",
        args.clone(),
        UI_BRIDGE_TIMEOUT,
    )
    .await;

    let mut payload = {
        let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
        let ws = ws_state.locked();
        let mut ws_json = serde_json::to_value(ws.view()).unwrap_or_else(|_| json!({}));
        if let Some(obj) = ws_json.as_object_mut() {
            obj.remove("project");
        }
        let project_info = ws.project().ok().map(|p| {
            json!({
                "overview": project_overview_json(p),
                "namedViews": p.views,
                "showGrid": p.show_grid,
                "gridSettings": p.grid_settings,
                "rulerGuides": p.ruler_guides,
                "generationMode": p.generation_mode,
            })
        });
        json!({
            "ok": true,
            "uiConnected": ui_snapshot.is_ok(),
            "mcpStatus": mcp_non_secret_status(app),
            "workspace": ws_json,
            "project": project_info,
        })
    };

    match ui_snapshot {
        Ok(ui) => {
            payload["ui"] = ui;
        }
        Err(reason) => {
            payload["uiUnavailableReason"] = json!(reason);
        }
    }

    if args["includeScreenshot"] == true {
        let mut shot_args = json!({});
        if let Some(pid) = args.get("pageId").filter(|v| !v.is_null()) {
            shot_args["pageId"] = pid.clone();
        } else if let Some(pid) = payload["ui"]["activePageId"].as_str() {
            shot_args["pageId"] = json!(pid);
        }
        if let Some(sid) = args.get("sizeId").filter(|v| !v.is_null()) {
            shot_args["sizeId"] = sid.clone();
        } else if let Some(sid) = payload["ui"]["activeSizeId"].as_str() {
            shot_args["sizeId"] = json!(sid);
        }
        if let Some(dark) = args.get("dark") {
            shot_args["dark"] = dark.clone();
        }
        match capture_layout_screenshot_for_mcp(app, auth, &shot_args).await {
            Ok((meta, png)) => {
                payload["screenshot"] = meta;
                return McpToolResult::ok_with_image(payload, &png);
            }
            Err(err) => {
                payload["screenshotError"] = json!(err);
            }
        }
    }

    McpToolResult::ok_json(payload)
}

async fn tool_navigate_and_select(
    app: &AppHandle,
    auth: Option<&McpAuthCheck>,
    args: &Value,
) -> McpToolResult {
    if let Err(err) = check_auth(auth) {
        return McpToolResult::err(err);
    }
    let Some(action) = args["action"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
        return McpToolResult::err("'action' is required for navigate_and_select.");
    };

    match action {
        "save_view" | "update_view" | "remove_view" | "toggle_grid" | "set_grid"
        | "toggle_snap" | "set_grid_settings" | "set_ruler_guides" | "clear_guides" => {
            let ui_camera = if action == "save_view"
                && (args.get("x").is_none() || args.get("y").is_none() || args.get("zoom").is_none())
            {
                mcp_ui_bridge::request_ui(
                    app,
                    auth,
                    "observe_editor",
                    json!({}),
                    UI_BRIDGE_TIMEOUT,
                )
                .await
                .ok()
                .and_then(|v| {
                    Some((
                        v["viewport"]["cameraX"].as_f64()?,
                        v["viewport"]["cameraY"].as_f64()?,
                        v["viewport"]["zoom"].as_f64()?,
                    ))
                })
            } else {
                None
            };

            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            let commit = ws_state.locked().commit_mcp_mutation(
                &format!("MCP {action}"),
                auth,
                |curr| match action {
                    "save_view" => {
                        let name = args["name"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or("'name' is required for save_view.")?
                            .to_owned();
                        let x = args["x"].as_f64().or_else(|| ui_camera.map(|c| c.0)).unwrap_or(0.);
                        let y = args["y"].as_f64().or_else(|| ui_camera.map(|c| c.1)).unwrap_or(0.);
                        let zoom = args["zoom"]
                            .as_f64()
                            .or_else(|| ui_camera.map(|c| c.2))
                            .unwrap_or(1.);
                        if !x.is_finite() || !y.is_finite() || !zoom.is_finite() || zoom <= 0. {
                            return Err("View camera coordinates must be finite and zoom > 0.".into());
                        }
                        let before_ids: std::collections::BTreeSet<Uuid> =
                            curr.views.iter().map(|v| v.id).collect();
                        let next = curr
                            .apply(curr.revision, Command::AddNamedView { name, x, y, zoom })
                            .map_err(|e| e.to_string())?;
                        let created = next
                            .views
                            .iter()
                            .find(|v| !before_ids.contains(&v.id))
                            .cloned();
                        Ok((
                            next,
                            json!({ "ok": true, "action": action, "view": created }),
                        ))
                    }
                    "update_view" => {
                        let view_id = parse_uuid(args, "viewId")?
                            .ok_or("'viewId' is required for update_view.")?;
                        let next = curr
                            .apply(
                                curr.revision,
                                Command::UpdateNamedView {
                                    view_id,
                                    name: args["name"].as_str().map(str::to_owned),
                                    x: args["x"].as_f64(),
                                    y: args["y"].as_f64(),
                                    zoom: args["zoom"].as_f64(),
                                },
                            )
                            .map_err(|e| e.to_string())?;
                        let updated = next.views.iter().find(|v| v.id == view_id).cloned();
                        Ok((
                            next,
                            json!({ "ok": true, "action": action, "view": updated }),
                        ))
                    }
                    "remove_view" => {
                        let view_id = parse_uuid(args, "viewId")?
                            .ok_or("'viewId' is required for remove_view.")?;
                        let next = curr
                            .apply(curr.revision, Command::RemoveNamedView { view_id })
                            .map_err(|e| e.to_string())?;
                        Ok((
                            next,
                            json!({ "ok": true, "action": action, "removedViewId": view_id }),
                        ))
                    }
                    "toggle_grid" | "set_grid" => {
                        let enabled = args["enabled"].as_bool().unwrap_or(!curr.show_grid);
                        let next = curr
                            .apply(curr.revision, Command::SetGrid { enabled })
                            .map_err(|e| e.to_string())?;
                        Ok((
                            next,
                            json!({ "ok": true, "action": action, "showGrid": enabled }),
                        ))
                    }
                    "toggle_snap" => {
                        let mut settings = curr.grid_settings.clone();
                        settings.snap = args["snap"].as_bool().unwrap_or(!settings.snap);
                        let next = curr
                            .apply(
                                curr.revision,
                                Command::SetGridSettings {
                                    settings: settings.clone(),
                                },
                            )
                            .map_err(|e| e.to_string())?;
                        Ok((
                            next,
                            json!({ "ok": true, "action": action, "gridSettings": settings }),
                        ))
                    }
                    "set_grid_settings" => {
                        let settings: GridSettings = serde_json::from_value(args["settings"].clone())
                            .map_err(|e| format!("Invalid grid settings: {e}"))?;
                        let next = curr
                            .apply(
                                curr.revision,
                                Command::SetGridSettings {
                                    settings: settings.clone(),
                                },
                            )
                            .map_err(|e| e.to_string())?;
                        Ok((
                            next,
                            json!({ "ok": true, "action": action, "gridSettings": settings }),
                        ))
                    }
                    "set_ruler_guides" => {
                        let guides: Vec<RulerGuide> = serde_json::from_value(args["guides"].clone())
                            .map_err(|e| format!("Invalid ruler guides: {e}"))?;
                        let next = curr
                            .apply(
                                curr.revision,
                                Command::SetRulerGuides {
                                    guides: guides.clone(),
                                },
                            )
                            .map_err(|e| e.to_string())?;
                        Ok((
                            next,
                            json!({ "ok": true, "action": action, "rulerGuides": guides }),
                        ))
                    }
                    "clear_guides" => {
                        let next = curr
                            .apply(
                                curr.revision,
                                Command::SetRulerGuides { guides: Vec::new() },
                            )
                            .map_err(|e| e.to_string())?;
                        Ok((
                            next,
                            json!({ "ok": true, "action": action, "rulerGuides": [] }),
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
        "select_ids"
        | "select_all"
        | "select_child"
        | "select_parent"
        | "clear_selection"
        | "focus_layout"
        | "zoom_in"
        | "zoom_out"
        | "zoom_reset"
        | "zoom_to"
        | "pan_to"
        | "fit_all"
        | "fit_selection"
        | "go_to_view"
        | "toggle_panel"
        | "open_panel"
        | "close_panel"
        | "hide_panels"
        | "toggle_code"
        | "toggle_rulers"
        | "toggle_guides"
        | "toggle_lock_guides"
        | "toggle_minimap"
        | "set_tool"
        | "play"
        | "preview"
        | "next_slide"
        | "previous_slide"
        | "toggle_presenter_notes"
        | "exit_presentation" => {
            match mcp_ui_bridge::request_ui(
                app,
                auth,
                "navigate_and_select",
                args.clone(),
                UI_BRIDGE_TIMEOUT,
            )
            .await
            {
                Ok(res) => McpToolResult::ok_json(res),
                Err(err) => McpToolResult::err(err),
            }
        }
        other => McpToolResult::err(format!("Unsupported navigate_and_select action '{other}'.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn des373_observe_and_navigate_persist_views_grid_guides_and_cancel_on_disable() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let dir = std::env::temp_dir().join(format!("desegnos-mcp-373-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let app = AppHandle::new();
            app.manage(crate::data_location::DataDirectory::for_test(dir.clone()));
            let project = desegnos_core::Project::new(
                "DES-373 Observe & Navigate".into(),
                desegnos_core::Viewport { width: 1200, height: 800 },
                desegnos_core::Appearance::Dark,
            )
            .unwrap();
            let project_path = dir.join("des373.desegnos");
            let db = desegnos_storage::ProjectDatabase::create(&project_path, &project, 0).unwrap();
            drop(db);
            let ws = crate::workspace::Workspace::initialize(&app, dir.clone()).unwrap();
            app.manage(Mutex::new(ws));
            app.manage(mcp_ui_bridge::McpUiBridge::default());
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
            app.manage(Mutex::new(McpServerState::initialize(&app, dir.clone())));

            let obs = crate::mcp_tools::execute_mcp_tool(&app, "observe_editor", &json!({}), None).await;
            assert!(!obs.is_error, "{}", obs.text);
            let obs_json: Value = serde_json::from_str(&obs.text).unwrap();
            assert_eq!(obs_json["ok"], true);
            assert_eq!(obs_json["uiConnected"], false);
            assert_eq!(obs_json["mcpStatus"]["running"], true);
            assert!(obs_json["mcpStatus"].get("token").is_none());

            let saved = crate::mcp_tools::execute_mcp_tool(
                &app,
                "navigate_and_select",
                &json!({ "action": "save_view", "name": "Hero Focus", "x": 120.0, "y": 40.0, "zoom": 1.5 }),
                None,
            )
            .await;
            assert!(!saved.is_error, "{}", saved.text);
            let saved_json: Value = serde_json::from_str(&saved.text).unwrap();
            let view_id = saved_json["view"]["id"].as_str().unwrap().to_owned();

            let renamed = crate::mcp_tools::execute_mcp_tool(
                &app,
                "navigate_and_select",
                &json!({ "action": "update_view", "viewId": view_id, "name": "Hero Tight" }),
                None,
            )
            .await;
            assert!(!renamed.is_error, "{}", renamed.text);

            let grid = crate::mcp_tools::execute_mcp_tool(
                &app,
                "navigate_and_select",
                &json!({ "action": "set_grid", "enabled": true }),
                None,
            )
            .await;
            assert!(!grid.is_error, "{}", grid.text);
            let grid_json: Value = serde_json::from_str(&grid.text).unwrap();
            assert_eq!(grid_json["showGrid"], true);

            let guides = crate::mcp_tools::execute_mcp_tool(
                &app,
                "navigate_and_select",
                &json!({
                    "action": "set_ruler_guides",
                    "guides": [{ "id": Uuid::new_v4(), "horizontal": false, "position": 160.0 }]
                }),
                None,
            )
            .await;
            assert!(!guides.is_error, "{}", guides.text);
            let cleared = crate::mcp_tools::execute_mcp_tool(
                &app,
                "navigate_and_select",
                &json!({ "action": "clear_guides" }),
                None,
            )
            .await;
            assert!(!cleared.is_error, "{}", cleared.text);
            let cleared_json: Value = serde_json::from_str(&cleared.text).unwrap();
            assert_eq!(cleared_json["rulerGuides"], json!([]));

            let bad = crate::mcp_tools::execute_mcp_tool(
                &app,
                "navigate_and_select",
                &json!({ "action": "select_ids", "elementIds": [] }),
                None,
            )
            .await;
            assert!(bad.is_error);

            let (tx, _rx) = std::sync::mpsc::channel();
            app.set_event_sink(tx, std::sync::Arc::new(|| {}));
            let app_clone = app.clone();
            let pending = tokio::spawn(async move {
                mcp_ui_bridge::request_ui(
                    &app_clone,
                    None,
                    "observe_editor",
                    json!({}),
                    Duration::from_secs(5),
                )
                .await
            });
            tokio::time::sleep(Duration::from_millis(30)).await;
            mcp_ui_bridge::cancel_all(&app, "MCP disabled mid-call");
            let cancelled = pending.await.unwrap();
            assert!(cancelled.is_err());

            crate::mcp_server::shutdown(&app);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
