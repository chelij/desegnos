use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use desegnos_core::{
    CascadeLens, Command, DocumentSiblingOrder, DocumentStructure, ElementPatch, PictureData,
    Project, Rect, ReferenceItem, ReferenceKind,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::host::{AppHandle, Manager};
use crate::mcp_server::McpAuthCheck;
use crate::mcp_tools::{
    McpToolResult, asset_extension, ensure_no_active_inline_run, resolve_layout_ids,
};
use crate::native_files::LockExt;

#[derive(Default)]
pub(crate) struct McpClipboardState {
    pub authored_bundle: Option<Value>,
    pub source_project_id: Option<Uuid>,
    pub source_layout: Option<(Uuid, Uuid)>,
    pub source_ids: Vec<Uuid>,
    pub is_cut: bool,
    pub paste_count: usize,
    pub style_clipboard: Option<BTreeMap<String, String>>,
}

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

fn parse_rect(val: &Value) -> Result<Rect, String> {
    let x = val["x"].as_f64().ok_or("rect.x must be a finite number.")?;
    let y = val["y"].as_f64().ok_or("rect.y must be a finite number.")?;
    let width = val["width"]
        .as_f64()
        .ok_or("rect.width must be a finite number.")?;
    let height = val["height"]
        .as_f64()
        .ok_or("rect.height must be a finite number.")?;
    if !x.is_finite() || !y.is_finite() || !width.is_finite() || !height.is_finite() {
        return Err("rect coordinates must be finite numbers.".into());
    }
    Ok(Rect { x, y, width, height })
}

fn parse_rects_map(args: &Value) -> Result<BTreeMap<Uuid, Rect>, String> {
    let mut out = BTreeMap::new();
    let Some(map) = args.get("rects").and_then(Value::as_object) else {
        return Ok(out);
    };
    for (k, v) in map {
        let id = Uuid::parse_str(k.trim())
            .map_err(|_| format!("Invalid UUID key '{k}' in rects."))?;
        out.insert(id, parse_rect(v)?);
    }
    Ok(out)
}

pub(crate) fn extract_measured_layers_map(geom: &Value) -> BTreeMap<Uuid, Rect> {
    let mut out = BTreeMap::new();
    if let Some(layers) = geom.get("layers").and_then(Value::as_object) {
        for (k, v) in layers {
            if let Ok(id) = Uuid::parse_str(k.trim())
                && let (Some(x), Some(y), Some(w), Some(h)) = (
                    v["x"].as_f64(),
                    v["y"].as_f64(),
                    v["width"].as_f64(),
                    v["height"].as_f64(),
                )
                && x.is_finite()
                && y.is_finite()
                && w.is_finite()
                && h.is_finite()
                && w > 0.
                && h > 0.
            {
                out.insert(
                    id,
                    Rect {
                        x,
                        y,
                        width: w,
                        height: h,
                    },
                );
            }
        }
    }
    out
}

pub(crate) fn measure_authoritative_rects(
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
    ids: &[Uuid],
    provided: &BTreeMap<Uuid, Rect>,
) -> Result<BTreeMap<Uuid, Rect>, String> {
    if ids.is_empty() && provided.is_empty() {
        return Ok(BTreeMap::new());
    }
    let (_, geom) = crate::canvas_capture::capture_layout_screenshot_and_geometry(
        project, page_id, size_id, None,
    )?;
    let measured = extract_measured_layers_map(&geom);
    const STALE_TOLERANCE_PX: f64 = 2.0;
    for (&pid, &prect) in provided {
        let Some(&actual) = measured.get(&pid) else {
            return Err(format!(
                "Stale or unknown layer geometry precondition for layer {pid}: layer is not measurable in the current layout."
            ));
        };
        if (prect.x - actual.x).abs() > STALE_TOLERANCE_PX
            || (prect.y - actual.y).abs() > STALE_TOLERANCE_PX
            || (prect.width - actual.width).abs() > STALE_TOLERANCE_PX
            || (prect.height - actual.height).abs() > STALE_TOLERANCE_PX
        {
            return Err(format!(
                "Stale layer geometry precondition for layer {pid}: supplied ({:.1},{:.1},{:.1}x{:.1}) does not match live browser bounds ({:.1},{:.1},{:.1}x{:.1}). Re-read bounds or omit 'rects' to use live browser geometry.",
                prect.x, prect.y, prect.width, prect.height, actual.x, actual.y, actual.width, actual.height
            ));
        }
    }
    let mut out = BTreeMap::new();
    let mut missing = Vec::new();
    for &id in ids {
        if let Some(&rect) = measured.get(&id) {
            out.insert(id, rect);
        } else {
            missing.push(id.to_string());
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "Could not measure authoritative browser geometry for layer(s): {}. Ensure the layer(s) exist and are visible in the target layout.",
            missing.join(", ")
        ));
    }
    Ok(out)
}

pub(crate) fn layer_is_locked(project: &Project, page_id: Uuid, size_id: Uuid, id: Uuid) -> bool {
    let Ok(page) = project.page(page_id) else {
        return false;
    };
    let Some(size) = page.size(size_id) else {
        return false;
    };
    let Some(code) = size.document_source() else {
        return false;
    };
    let Ok(index) = code.layer_index() else {
        return false;
    };
    let mut cursor = Some(id);
    while let Some(curr) = cursor {
        if let Some(node) = index.get(curr) {
            if node.editor_locked == Some(true) {
                return true;
            }
            cursor = node.parent;
        } else {
            break;
        }
    }
    false
}

fn stack_order(mut before: Vec<Uuid>, picked: &BTreeSet<Uuid>, direction: &str) -> Vec<Uuid> {
    if before.len() < 2 || picked.is_empty() {
        return before;
    }
    match direction {
        "front" => {
            let (moving, stay): (Vec<_>, Vec<_>) =
                before.into_iter().partition(|id| picked.contains(id));
            [stay, moving].concat()
        }
        "back" => {
            let (moving, stay): (Vec<_>, Vec<_>) =
                before.into_iter().partition(|id| picked.contains(id));
            [moving, stay].concat()
        }
        "forward" => {
            for i in (0..before.len() - 1).rev() {
                if picked.contains(&before[i]) && !picked.contains(&before[i + 1]) {
                    before.swap(i, i + 1);
                }
            }
            before
        }
        "backward" => {
            for i in 1..before.len() {
                if picked.contains(&before[i]) && !picked.contains(&before[i - 1]) {
                    before.swap(i - 1, i);
                }
            }
            before
        }
        _ => before,
    }
}

pub(crate) fn ensure_unlocked(
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
    ids: &[Uuid],
    verb: &str,
) -> Result<(), String> {
    for &id in ids {
        if layer_is_locked(project, page_id, size_id, id) {
            return Err(format!(
                "Layer {id} is locked (directly or by an ancestor). Unlock it before {verb}."
            ));
        }
    }
    Ok(())
}

pub(crate) async fn tool_manage_structure(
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
        return McpToolResult::err("'action' is required for manage_structure.");
    };

    let project_snapshot = {
        let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
        let ws = ws_state.locked();
        match ws.project().cloned() {
            Ok(p) => p,
            Err(err) => return McpToolResult::err(err.to_string()),
        }
    };
    if let Err(err) = ensure_no_active_inline_run(app, project_snapshot.id) {
        return McpToolResult::err(err);
    }

    let (page_id, size_id) = match resolve_layout_ids(&project_snapshot, args, None) {
        Ok(ids) => ids,
        Err(err) => return McpToolResult::err(err),
    };

    let provided_rects = match parse_rects_map(args) {
        Ok(r) => r,
        Err(err) => return McpToolResult::err(err),
    };

    let measured_rects = if matches!(
        action,
        "wrap_in_stack" | "ungroup_stack" | "link_layers" | "reparent"
    ) {
        let ids = if action == "ungroup_stack" {
            let group_id = match parse_uuid(args, "groupId")
                .transpose()
                .or_else(|| parse_uuid(args, "elementId").transpose())
            {
                Some(Ok(id)) => id,
                Some(Err(err)) => return McpToolResult::err(err),
                None => return McpToolResult::err("'groupId' is required for ungroup_stack."),
            };
            let Some(code) = project_snapshot
                .page(page_id)
                .ok()
                .and_then(|p| p.size(size_id))
                .and_then(|s| s.document_source())
            else {
                return McpToolResult::err("Layout has no document source.");
            };
            let index = match code.layer_index() {
                Ok(idx) => idx,
                Err(err) => return McpToolResult::err(err.to_string()),
            };
            let Some(node) = index.get(group_id) else {
                return McpToolResult::err(format!("Stack {group_id} does not exist in this layout."));
            };
            if node.children.is_empty() {
                return McpToolResult::err("Choose a non-empty Stack to ungroup.");
            }
            node.children.clone()
        } else {
            let mut v = match parse_uuid_list(args, "elementIds") {
                Ok(v) => v,
                Err(err) => return McpToolResult::err(err),
            };
            if let Ok(Some(eid)) = parse_uuid(args, "elementId")
                && !v.contains(&eid)
            {
                v.push(eid);
            }
            v
        };
        let proj_for_measure = project_snapshot.clone();
        let prov = provided_rects.clone();
        match tokio::task::spawn_blocking(move || {
            measure_authoritative_rects(&proj_for_measure, page_id, size_id, &ids, &prov)
        })
        .await
        {
            Ok(Ok(rects)) => rects,
            Ok(Err(err)) => return McpToolResult::err(err),
            Err(err) => return McpToolResult::err(format!("Browser geometry measurement failed: {err}")),
        }
    } else {
        provided_rects
    };

    let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
    let commit = ws_state.locked().commit_mcp_mutation(
        &format!("MCP structure {action}"),
        auth,
        |curr| match action {
            "group_logical" => {
                let ids = parse_uuid_list(args, "elementIds")?;
                if ids.len() < 2 {
                    return Err("Select at least two sibling layers for group_logical.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &ids, "grouping")?;
                let before_code = curr
                    .page(page_id)
                    .ok()
                    .and_then(|p| p.size(size_id))
                    .and_then(|s| s.code())
                    .map(|c| (c.html.clone(), c.css.clone()));
                let group_id = Uuid::new_v4();
                let rects: BTreeMap<Uuid, Rect> = ids
                    .iter()
                    .map(|&id| (id, Rect { x: 0., y: 0., width: 1., height: 1. }))
                    .collect();
                let next = curr
                    .apply(
                        curr.revision,
                        Command::StructureDocumentLayers {
                            page_id,
                            size_id,
                            edit: DocumentStructure::Group {
                                group_id,
                                rects,
                                stack: false,
                            },
                        },
                    )
                    .map_err(|e| e.to_string())?;
                let after_code = next
                    .page(page_id)
                    .ok()
                    .and_then(|p| p.size(size_id))
                    .and_then(|s| s.code())
                    .map(|c| (c.html.clone(), c.css.clone()));
                let dom_css_unchanged = before_code == after_code;
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "pageId": page_id,
                        "sizeId": size_id,
                        "groupId": group_id,
                        "memberIds": ids,
                        "domCssUnchanged": dom_css_unchanged,
                    }),
                ))
            }
            "ungroup_logical" => {
                let group_id = parse_uuid(args, "groupId")?
                    .or(parse_uuid(args, "elementId")?)
                    .ok_or("'groupId' is required for ungroup_logical.")?;
                ensure_unlocked(curr, page_id, size_id, &[group_id], "ungrouping")?;
                let before_code = curr
                    .page(page_id)
                    .ok()
                    .and_then(|p| p.size(size_id))
                    .and_then(|s| s.code())
                    .map(|c| (c.html.clone(), c.css.clone()));
                let mut rects = BTreeMap::new();
                rects.insert(group_id, Rect { x: 0., y: 0., width: 1., height: 1. });
                let next = curr
                    .apply(
                        curr.revision,
                        Command::StructureDocumentLayers {
                            page_id,
                            size_id,
                            edit: DocumentStructure::Ungroup { group_id, rects },
                        },
                    )
                    .map_err(|e| e.to_string())?;
                let after_code = next
                    .page(page_id)
                    .ok()
                    .and_then(|p| p.size(size_id))
                    .and_then(|s| s.code())
                    .map(|c| (c.html.clone(), c.css.clone()));
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "pageId": page_id,
                        "sizeId": size_id,
                        "ungroupedId": group_id,
                        "domCssUnchanged": before_code == after_code,
                    }),
                ))
            }
            "attach_logical_members" => {
                let group_id = parse_uuid(args, "groupId")?
                    .ok_or("'groupId' is required for attach_logical_members.")?;
                let members = parse_uuid_list(args, "elementIds")?;
                if members.is_empty() {
                    return Err("'elementIds' must be non-empty.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &members, "attaching to logical group")?;
                let index = args["index"].as_u64().map(|v| v as usize);
                let next = curr
                    .apply(
                        curr.revision,
                        Command::StructureDocumentLayers {
                            page_id,
                            size_id,
                            edit: DocumentStructure::AttachLogicalMembers {
                                group_id,
                                members: members.clone(),
                                index,
                            },
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "groupId": group_id,
                        "memberIds": members,
                    }),
                ))
            }
            "detach_logical_members" => {
                let members = parse_uuid_list(args, "elementIds")?;
                if members.is_empty() {
                    return Err("'elementIds' must be non-empty.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &members, "detaching from logical group")?;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::StructureDocumentLayers {
                            page_id,
                            size_id,
                            edit: DocumentStructure::DetachLogicalMembers {
                                members: members.clone(),
                            },
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "detachedIds": members,
                    }),
                ))
            }
            "wrap_in_stack" => {
                let ids = parse_uuid_list(args, "elementIds")?;
                if ids.is_empty() {
                    return Err("'elementIds' must contain at least one layer for wrap_in_stack.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &ids, "wrapping in Stack")?;
                let group_id = Uuid::new_v4();
                let mut rects = BTreeMap::new();
                for &id in &ids {
                    let r = measured_rects.get(&id).copied().ok_or_else(|| {
                        format!("Missing authoritative browser geometry for layer {id}.")
                    })?;
                    rects.insert(id, r);
                }
                let next = curr
                    .apply(
                        curr.revision,
                        Command::StructureDocumentLayers {
                            page_id,
                            size_id,
                            edit: DocumentStructure::Group {
                                group_id,
                                rects,
                                stack: true,
                            },
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "pageId": page_id,
                        "sizeId": size_id,
                        "stackId": group_id,
                        "memberIds": ids,
                    }),
                ))
            }
            "ungroup_stack" => {
                let group_id = parse_uuid(args, "groupId")?
                    .or(parse_uuid(args, "elementId")?)
                    .ok_or("'groupId' is required for ungroup_stack.")?;
                ensure_unlocked(curr, page_id, size_id, &[group_id], "ungrouping Stack")?;
                let code = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .and_then(|s| s.document_source())
                    .ok_or("Layout has no document source.")?;
                let index = code.layer_index().map_err(|e| e.to_string())?;
                let node = index
                    .get(group_id)
                    .ok_or_else(|| format!("Stack {group_id} does not exist in this layout."))?;
                if node.children.is_empty() {
                    return Err("Choose a non-empty Stack to ungroup.".into());
                }
                let mut rects = BTreeMap::new();
                for &child_id in &node.children {
                    let r = measured_rects.get(&child_id).copied().ok_or_else(|| {
                        format!("Missing authoritative browser geometry for stack child {child_id}.")
                    })?;
                    rects.insert(child_id, r);
                }
                let next = curr
                    .apply(
                        curr.revision,
                        Command::StructureDocumentLayers {
                            page_id,
                            size_id,
                            edit: DocumentStructure::Ungroup { group_id, rects },
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "pageId": page_id,
                        "sizeId": size_id,
                        "ungroupedId": group_id,
                    }),
                ))
            }
            "duplicate" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if ids.is_empty()
                    && let Some(id) = parse_uuid(args, "elementId")?
                {
                    ids.push(id);
                }
                if ids.is_empty() {
                    return Err("'elementIds' or 'elementId' is required for duplicate.".into());
                }
                let parent_id = parse_uuid(args, "parentId")?;
                let targets: Vec<(Uuid, Uuid, Uuid)> =
                    ids.iter().map(|&id| (page_id, size_id, id)).collect();
                let bundle = curr
                    .capture_authored_copy(&targets)
                    .map_err(|e| e.to_string())?
                    .ok_or("Selected layer(s) could not be captured for duplication.")?;
                let default_offset = if curr.authored_clipboard_uses_flow_layout(&bundle) {
                    0.
                } else {
                    24.
                };
                let dx = args["offsetX"].as_f64().unwrap_or(default_offset);
                let dy = args["offsetY"].as_f64().unwrap_or(default_offset);
                let (commands, created_ids) = curr
                    .plan_authored_paste_at(&bundle, page_id, size_id, parent_id, [dx, dy])
                    .map_err(|e| e.to_string())?;
                let mut next = curr.clone();
                if commands.len() == 1 {
                    next = next
                        .apply(next.revision, commands.into_iter().next().unwrap())
                        .map_err(|e| e.to_string())?;
                } else {
                    next = next
                        .apply(
                            next.revision,
                            Command::EditBatch {
                                commands,
                                nudge: false,
                            },
                        )
                        .map_err(|e| e.to_string())?;
                }
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "pageId": page_id,
                        "sizeId": size_id,
                        "createdIds": created_ids,
                    }),
                ))
            }
            "reparent" => {
                let ids = parse_uuid_list(args, "elementIds")?;
                if ids.is_empty() {
                    return Err("'elementIds' is required for reparent.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &ids, "reparenting")?;
                let parent = parse_uuid(args, "parentId")?;
                let next_id = parse_uuid(args, "nextId")?;
                let code = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .and_then(|s| s.document_source())
                    .ok_or("Layout has no document source.")?;
                let index = code.layer_index().map_err(|e| e.to_string())?;
                let before = match parent {
                    Some(p) => index
                        .get(p)
                        .ok_or_else(|| format!("Target parent {p} does not exist."))?
                        .children
                        .clone(),
                    None => index.roots().to_vec(),
                };
                let mut rects = BTreeMap::new();
                for &id in &ids {
                    let r = measured_rects.get(&id).copied().ok_or_else(|| {
                        format!("Missing authoritative browser geometry for layer {id}.")
                    })?;
                    rects.insert(id, r);
                }
                let next = curr
                    .apply(
                        curr.revision,
                        Command::StructureDocumentLayers {
                            page_id,
                            size_id,
                            edit: DocumentStructure::Reparent {
                                parent,
                                before,
                                next: next_id,
                                rects,
                            },
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "parentId": parent,
                        "movedIds": ids,
                    }),
                ))
            }
            "reorder" => {
                let order = parse_uuid_list(args, "order")?;
                if order.is_empty() {
                    return Err("'order' is required for reorder.".into());
                }
                let parent = parse_uuid(args, "parentId")?;
                let code = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .and_then(|s| s.document_source())
                    .ok_or("Layout has no document source.")?;
                let index = code.layer_index().map_err(|e| e.to_string())?;
                let before = match parent {
                    Some(p) => index
                        .get(p)
                        .ok_or_else(|| format!("Parent {p} does not exist."))?
                        .children
                        .clone(),
                    None => index.roots().to_vec(),
                };
                ensure_unlocked(curr, page_id, size_id, &order, "reordering")?;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::ReorderDocumentLayers {
                            orders: vec![DocumentSiblingOrder {
                                page_id,
                                size_id,
                                parent,
                                before,
                                after: order.clone(),
                                moving: order.clone(),
                            }],
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "order": order,
                    }),
                ))
            }
            "z_order" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if ids.is_empty()
                    && let Some(id) = parse_uuid(args, "elementId")?
                {
                    ids.push(id);
                }
                if ids.is_empty() {
                    return Err("'elementIds' is required for z_order.".into());
                }
                let direction = args["direction"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| matches!(*s, "forward" | "backward" | "front" | "back"))
                    .ok_or("'direction' must be forward, backward, front, or back.")?;
                ensure_unlocked(curr, page_id, size_id, &ids, "changing z-order")?;
                let code = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .and_then(|s| s.document_source())
                    .ok_or("Layout has no document source.")?;
                let index = code.layer_index().map_err(|e| e.to_string())?;
                let first_node = index
                    .get(ids[0])
                    .ok_or_else(|| format!("Layer {} does not exist.", ids[0]))?;
                let dom_parent = match first_node.parent {
                    Some(p) if code.logical_groups().contains_key(&p) => {
                        index.get(p).and_then(|n| n.parent)
                    }
                    other => other,
                };
                let before = match dom_parent {
                    Some(p) => index
                        .get(p)
                        .ok_or_else(|| format!("Parent {p} does not exist."))?
                        .children
                        .clone(),
                    None => index.roots().to_vec(),
                };
                let mut picked = BTreeSet::new();
                for &id in &ids {
                    if code.logical_groups().contains_key(&id)
                        && let Ok(sub) = index.editor_subtree(&[id])
                    {
                        for m in sub {
                            if before.contains(&m) {
                                picked.insert(m);
                            }
                        }
                    } else {
                        picked.insert(id);
                    }
                }
                let after = stack_order(before.clone(), &picked, direction);
                let changed = before != after;
                let next = if changed {
                    curr.apply(
                        curr.revision,
                        Command::ReorderDocumentLayers {
                            orders: vec![DocumentSiblingOrder {
                                page_id,
                                size_id,
                                parent: dom_parent,
                                before,
                                after: after.clone(),
                                moving: picked.into_iter().collect(),
                            }],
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
                        "direction": direction,
                        "changed": changed,
                        "order": after,
                    }),
                ))
            }
            "rename" => {
                let id = parse_uuid(args, "elementId")?
                    .ok_or("'elementId' is required for rename.")?;
                let name = args["name"]
                    .as_str()
                    .ok_or("'name' string is required for rename.")?
                    .to_owned();
                ensure_unlocked(curr, page_id, size_id, &[id], "renaming")?;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::UpdateElements {
                            page_id,
                            patches: vec![ElementPatch {
                                id,
                                size_id: Some(size_id),
                                name: Some(Some(name.clone())),
                                ..Default::default()
                            }],
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "elementId": id, "name": name }),
                ))
            }
            "set_locked" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if ids.is_empty()
                    && let Some(id) = parse_uuid(args, "elementId")?
                {
                    ids.push(id);
                }
                if ids.is_empty() {
                    return Err("'elementIds' or 'elementId' is required for set_locked.".into());
                }
                let locked = args["locked"]
                    .as_bool()
                    .ok_or("'locked' boolean is required for set_locked.")?;
                let patches: Vec<ElementPatch> = ids
                    .iter()
                    .map(|&id| ElementPatch {
                        id,
                        size_id: Some(size_id),
                        locked: Some(locked),
                        ..Default::default()
                    })
                    .collect();
                let next = curr
                    .apply(curr.revision, Command::UpdateElements { page_id, patches })
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "elementIds": ids, "locked": locked }),
                ))
            }
            "set_visible" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if ids.is_empty()
                    && let Some(id) = parse_uuid(args, "elementId")?
                {
                    ids.push(id);
                }
                if ids.is_empty() {
                    return Err("'elementIds' or 'elementId' is required for set_visible.".into());
                }
                let visible = args["visible"]
                    .as_bool()
                    .ok_or("'visible' boolean is required for set_visible.")?;
                ensure_unlocked(curr, page_id, size_id, &ids, "changing visibility")?;
                let patches: Vec<ElementPatch> = ids
                    .iter()
                    .map(|&id| ElementPatch {
                        id,
                        size_id: Some(size_id),
                        visible: Some(visible),
                        ..Default::default()
                    })
                    .collect();
                let next = curr
                    .apply(curr.revision, Command::UpdateElements { page_id, patches })
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "elementIds": ids, "visible": visible }),
                ))
            }
            "delete" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if ids.is_empty()
                    && let Some(id) = parse_uuid(args, "elementId")?
                {
                    ids.push(id);
                }
                let ref_ids = parse_uuid_list(args, "referenceIds")?;
                let ptr_ids = parse_uuid_list(args, "pointerIds")?;
                let req_ids = parse_uuid_list(args, "requestIds")?;
                let linked_ids = parse_uuid_list(args, "linkedIds")?;
                if ids.is_empty()
                    && ref_ids.is_empty()
                    && ptr_ids.is_empty()
                    && req_ids.is_empty()
                    && linked_ids.is_empty()
                {
                    return Err("Provide at least one ID list to delete.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &ids, "deleting")?;
                let mut commands = Vec::new();
                if !ids.is_empty() {
                    commands.push(Command::RemoveDocumentLayers {
                        page_id,
                        size_id,
                        ids: ids.clone(),
                    });
                }
                if !ref_ids.is_empty()
                    || !ptr_ids.is_empty()
                    || !req_ids.is_empty()
                    || !linked_ids.is_empty()
                {
                    commands.push(Command::DeleteItems {
                        elements: Vec::new(),
                        reference_ids: ref_ids.clone(),
                        pointer_ids: ptr_ids.clone(),
                        request_ids: req_ids.clone(),
                        page_ids: Vec::new(),
                        size_ids: Vec::new(),
                        linked_ids: linked_ids.clone(),
                    });
                }
                let next = if commands.len() == 1 {
                    curr.apply(curr.revision, commands.into_iter().next().unwrap())
                        .map_err(|e| e.to_string())?
                } else {
                    curr.apply(
                        curr.revision,
                        Command::EditBatch {
                            commands,
                            nudge: false,
                        },
                    )
                    .map_err(|e| e.to_string())?
                };
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "removedElementIds": ids,
                        "removedReferenceIds": ref_ids,
                        "removedPointerIds": ptr_ids,
                        "removedRequestIds": req_ids,
                        "removedLinkedIds": linked_ids,
                    }),
                ))
            }
            "link_layers" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if ids.is_empty()
                    && let Some(id) = parse_uuid(args, "elementId")?
                {
                    ids.push(id);
                }
                if ids.is_empty() {
                    return Err("'elementIds' or 'elementId' is required for link_layers.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &ids, "linking")?;
                let before_defs: BTreeSet<Uuid> = curr.linked.keys().copied().collect();
                let mut rects = BTreeMap::new();
                for &id in &ids {
                    let r = measured_rects.get(&id).copied().ok_or_else(|| {
                        format!("Missing authoritative browser geometry for layer {id}.")
                    })?;
                    rects.insert(id, r);
                }
                let cmd = if ids.len() == 1 {
                    Command::LinkDocumentLayer {
                        page_id,
                        size_id,
                        id: ids[0],
                        rects,
                    }
                } else {
                    let source_id = parse_uuid(args, "sourceId")?.unwrap_or(ids[0]);
                    Command::LinkDocumentLayers {
                        page_id,
                        size_id,
                        source_id,
                        ids: ids.clone(),
                        rects,
                    }
                };
                let next = curr.apply(curr.revision, cmd).map_err(|e| e.to_string())?;
                let def_id = next
                    .linked
                    .keys()
                    .find(|k| !before_defs.contains(k))
                    .copied()
                    .or_else(|| {
                        desegnos_core::link_location_in_layout(&next, page_id, size_id, ids[0])
                            .map(|l| l.definition)
                    });
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "definitionId": def_id,
                        "linkedIds": ids,
                    }),
                ))
            }
            "insert_linked_instance" => {
                let definition = parse_uuid(args, "definitionId")?
                    .ok_or("'definitionId' is required for insert_linked_instance.")?;
                let x = args["x"].as_f64().unwrap_or(40.);
                let y = args["y"].as_f64().unwrap_or(40.);
                let before_ids: BTreeSet<Uuid> = curr
                    .page(page_id)
                    .ok()
                    .and_then(|p| p.size(size_id))
                    .and_then(|s| s.document_source())
                    .and_then(|c| c.layer_index().ok())
                    .map(|idx| idx.document_order().iter().copied().collect())
                    .unwrap_or_default();
                let next = curr
                    .apply(
                        curr.revision,
                        Command::InsertLinkedDocumentInstance {
                            page_id,
                            size_id,
                            definition,
                            x,
                            y,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                let created: Vec<Uuid> = next
                    .page(page_id)
                    .ok()
                    .and_then(|p| p.size(size_id))
                    .and_then(|s| s.document_source())
                    .and_then(|c| c.layer_index().ok())
                    .map(|idx| {
                        idx.document_order()
                            .iter()
                            .copied()
                            .filter(|id| !before_ids.contains(id))
                            .collect()
                    })
                    .unwrap_or_default();
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "definitionId": definition,
                        "createdIds": created,
                    }),
                ))
            }
            "unlink_layers" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if ids.is_empty()
                    && let Some(id) = parse_uuid(args, "elementId")?
                {
                    ids.push(id);
                }
                if ids.is_empty() {
                    return Err("'elementIds' is required for unlink_layers.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &ids, "unlinking")?;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::UnlinkLayoutLayers {
                            page_id,
                            size_id,
                            ids: ids.clone(),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "unlinkedIds": ids }),
                ))
            }
            "rename_linked" => {
                let id = parse_uuid(args, "definitionId")?
                    .ok_or("'definitionId' is required for rename_linked.")?;
                let name = args["name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or("'name' is required for rename_linked.")?
                    .to_owned();
                let next = curr
                    .apply(
                        curr.revision,
                        Command::RenameLinkedDefinition {
                            id,
                            name: name.clone(),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "definitionId": id, "name": name }),
                ))
            }
            "remove_linked" => {
                let id = parse_uuid(args, "definitionId")?
                    .ok_or("'definitionId' is required for remove_linked.")?;
                let next = curr
                    .apply(curr.revision, Command::RemoveLinkedDefinition { id })
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "removedDefinitionId": id }),
                ))
            }
            "set_component_overrides" => {
                let element_id = parse_uuid(args, "elementId")?
                    .ok_or("'elementId' is required for set_component_overrides.")?;
                ensure_unlocked(curr, page_id, size_id, &[element_id], "updating overrides")?;
                let overrides = serde_json::from_value(args["overrides"].clone())
                    .map_err(|e| format!("Invalid component overrides: {e}"))?;
                let picture_data_uri = args["pictureDataUri"].as_str().map(str::to_owned);
                let slot_id = parse_uuid(args, "slotId")?;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::SetComponentOverrides {
                            page_id,
                            size_id,
                            element_id,
                            overrides,
                            picture_data_uri,
                            slot_id,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "elementId": element_id }),
                ))
            }
            "reset_component_overrides" => {
                let element_id = parse_uuid(args, "elementId")?
                    .ok_or("'elementId' is required for reset_component_overrides.")?;
                ensure_unlocked(curr, page_id, size_id, &[element_id], "resetting overrides")?;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::ResetComponentOverrides {
                            page_id,
                            size_id,
                            element_id,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "elementId": element_id }),
                ))
            }
            "element_to_reference" => {
                let element_id = parse_uuid(args, "elementId")?
                    .ok_or("'elementId' is required for element_to_reference.")?;
                ensure_unlocked(curr, page_id, size_id, &[element_id], "converting to reference")?;
                let rect = if args["rect"].is_object() {
                    parse_rect(&args["rect"])?
                } else {
                    Rect { x: -320., y: 0., width: 240., height: 120. }
                };
                let is_doc = curr
                    .page(page_id)
                    .ok()
                    .and_then(|p| p.size(size_id))
                    .and_then(|s| s.document_source())
                    .is_some();
                let before_refs: BTreeSet<Uuid> = curr.reference.iter().map(|r| r.id).collect();
                let next = if is_doc {
                    let reference_id = Uuid::new_v4();
                    let preview_data_uri =
                        "data:image/svg+xml;utf8,%3Csvg%20xmlns%3D%22http%3A//www.w3.org/2000/svg%22%20width%3D%221%22%20height%3D%221%22/%3E".to_owned();
                    curr.apply(
                        curr.revision,
                        Command::MoveDocumentToReference {
                            page_id,
                            size_id,
                            layer: element_id,
                            reference_id,
                            origin: Rect { x: 0., y: 0., width: rect.width, height: rect.height },
                            rect,
                            preview_data_uri,
                        },
                    )
                    .map_err(|e| e.to_string())?
                } else {
                    curr.apply(
                        curr.revision,
                        Command::ElementToReference {
                            page_id,
                            element_id,
                            rect,
                            size_id: Some(size_id),
                        },
                    )
                    .map_err(|e| e.to_string())?
                };
                let created_ref = next
                    .reference
                    .iter()
                    .find(|r| !before_refs.contains(&r.id))
                    .map(|r| r.id);
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "referenceId": created_ref,
                    }),
                ))
            }
            "reference_to_element" => {
                let item_id = parse_uuid(args, "itemId")?
                    .ok_or("'itemId' is required for reference_to_element.")?;
                let rect = if args["rect"].is_object() {
                    parse_rect(&args["rect"])?
                } else {
                    Rect { x: 40., y: 40., width: 240., height: 120. }
                };
                let next = curr
                    .apply(
                        curr.revision,
                        Command::ReferenceToElement {
                            item_id,
                            page_id,
                            rect,
                            size_id: Some(size_id),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "itemId": item_id,
                        "pageId": page_id,
                        "sizeId": size_id,
                    }),
                ))
            }
            other => Err(format!("Unsupported manage_structure action '{other}'.")),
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

const STYLE_COPY_PROPS: [&str; 17] = [
    "background-color",
    "background-image",
    "color",
    "font-family",
    "font-size",
    "font-weight",
    "font-style",
    "line-height",
    "letter-spacing",
    "text-align",
    "text-decoration",
    "border",
    "border-color",
    "border-width",
    "border-radius",
    "opacity",
    "box-shadow",
];

fn capture_element_style_map(project: &Project, page_id: Uuid, size_id: Uuid, id: Uuid) -> Result<BTreeMap<String, String>, String> {
    let page = project.page(page_id).map_err(|e| e.to_string())?;
    let size = page
        .size(size_id)
        .ok_or("Layout does not exist.")?;
    let code = size.code().ok_or("Layout has no page code.")?;
    let lens = CascadeLens::for_project(project, code, f64::from(size.width));
    let mut out = BTreeMap::new();
    for prop in STYLE_COPY_PROPS {
        if let Some(decl) = lens.get(id, desegnos_core::CascadeState::Default, prop)
            && !decl.raw_value.trim().is_empty()
        {
            out.insert(prop.to_owned(), decl.raw_value.trim().to_owned());
        }
    }
    Ok(out)
}

pub(crate) async fn tool_clipboard_action(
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
        return McpToolResult::err("'action' is required for clipboard_action.");
    };

    if action == "set_paste_default" {
        let mode = match args.get("mode") {
            Some(Value::Null) | None => None,
            Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
                "linked" => Some(crate::project_location::PasteMode::Linked),
                "unlinked" | "independent" => Some(crate::project_location::PasteMode::Unlinked),
                _ => {
                    return McpToolResult::err(
                        "'mode' must be 'linked', 'unlinked', 'independent', or null.",
                    );
                }
            },
            _ => {
                return McpToolResult::err(
                    "'mode' must be 'linked', 'unlinked', 'independent', or null.",
                );
            }
        };
        let ws = app.state::<Mutex<crate::workspace::Workspace>>();
        let updated = match crate::project_location::set_paste_mode_option(ws, mode) {
            Ok(v) => v,
            Err(err) => return McpToolResult::err(err.message),
        };
        let mode_label = match updated.paste_mode() {
            Some(crate::project_location::PasteMode::Linked) => Some("linked"),
            Some(crate::project_location::PasteMode::Unlinked) => Some("unlinked"),
            None => None,
        };
        app.push_ui_event("app-settings-updated", json!({ "pasteMode": mode_label }));
        return McpToolResult::ok_json(json!({
            "ok": true,
            "action": action,
            "mode": mode_label,
        }));
    }

    let project_snapshot = {
        let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
        let ws = ws_state.locked();
        match ws.project().cloned() {
            Ok(p) => p,
            Err(err) => return McpToolResult::err(err.to_string()),
        }
    };
    let (page_id, size_id) = match resolve_layout_ids(&project_snapshot, args, None) {
        Ok(ids) => ids,
        Err(err) => return McpToolResult::err(err),
    };

    let resolve_ids = |args: &Value| -> Result<Vec<Uuid>, String> {
        let mut ids = parse_uuid_list(args, "elementIds")?;
        if ids.is_empty()
            && let Some(id) = parse_uuid(args, "elementId")?
        {
            ids.push(id);
        }
        Ok(ids)
    };

    match action {
        "copy" | "cut" => {
            let ids = match resolve_ids(args) {
                Ok(v) if !v.is_empty() => v,
                Ok(_) => return McpToolResult::err("'elementIds' or 'elementId' is required."),
                Err(err) => return McpToolResult::err(err),
            };
            let is_cut = action == "cut";
            if is_cut
                && let Err(err) = ensure_unlocked(&project_snapshot, page_id, size_id, &ids, "cutting")
            {
                return McpToolResult::err(err);
            }
            let targets: Vec<(Uuid, Uuid, Uuid)> =
                ids.iter().map(|&id| (page_id, size_id, id)).collect();
            let bundle = match project_snapshot.capture_authored_copy(&targets) {
                Ok(Some(b)) => b,
                Ok(None) => return McpToolResult::err("Could not capture authored clipboard bundle."),
                Err(err) => return McpToolResult::err(err.to_string()),
            };
            let asset_count = bundle["pictures"]
                .as_object()
                .map_or(0, serde_json::Map::len);
            if let Some(clip) = app.try_state::<Mutex<McpClipboardState>>() {
                let mut guard = clip.locked();
                guard.authored_bundle = Some(bundle.clone());
                guard.source_project_id = Some(project_snapshot.id);
                guard.source_layout = Some((page_id, size_id));
                guard.source_ids = ids.clone();
                guard.is_cut = is_cut;
                guard.paste_count = 0;
            }
            McpToolResult::ok_json(json!({
                "ok": true,
                "action": action,
                "copiedIds": ids,
                "pendingCut": is_cut,
                "assetCount": asset_count,
                "bundle": bundle,
            }))
        }
        "paste" | "paste_linked" | "paste_unlinked" | "paste_choice" => {
            if let Err(err) = ensure_no_active_inline_run(app, project_snapshot.id) {
                return McpToolResult::err(err);
            }
            let ws_for_settings = app.state::<Mutex<crate::workspace::Workspace>>();
            let persisted_paste_mode = match crate::project_location::get_app_settings(ws_for_settings) {
                Ok(settings) => settings.paste_mode(),
                Err(err) => return McpToolResult::err(err.message),
            };
            let persisted_label = match persisted_paste_mode {
                Some(crate::project_location::PasteMode::Linked) => Some("linked"),
                Some(crate::project_location::PasteMode::Unlinked) => Some("unlinked"),
                None => None,
            };
            let (bundle_opt, src_project, src_layout, src_ids, is_cut, paste_count) = {
                let Some(clip) = app.try_state::<Mutex<McpClipboardState>>() else {
                    return McpToolResult::err("Clipboard state is not initialized.");
                };
                let guard = clip.locked();
                (
                    guard.authored_bundle.clone(),
                    guard.source_project_id,
                    guard.source_layout,
                    guard.source_ids.clone(),
                    guard.is_cut,
                    guard.paste_count,
                )
            };
            let same_project = src_project == Some(project_snapshot.id);
            let same_layout = same_project && src_layout == Some((page_id, size_id));
            let source_layers_exist = same_layout
                && !src_ids.is_empty()
                && project_snapshot
                    .page(page_id)
                    .ok()
                    .and_then(|p| p.size(size_id))
                    .and_then(|s| s.document_source())
                    .and_then(|c| c.layer_index().ok())
                    .is_some_and(|idx| src_ids.iter().all(|id| idx.get(*id).is_some()));
            let (can_link, cannot_link_reason) = if bundle_opt.is_none() {
                (false, Some("MCP clipboard is empty. Call clipboard_action(copy) first."))
            } else if is_cut {
                (false, Some("Cut layers cannot be pasted as linked copies."))
            } else if !same_project {
                (
                    false,
                    Some("Linked copies require the copied layers to belong to the active project."),
                )
            } else if !same_layout {
                (
                    false,
                    Some("Linked copies must stay in the same layout. Choose Unlinked to paste here."),
                )
            } else if !source_layers_exist {
                (
                    false,
                    Some("Copy a document layer again before pasting a linked copy."),
                )
            } else {
                (true, None)
            };
            if action == "paste_choice" && args.get("choice").and_then(Value::as_str).is_none() {
                let choices: Vec<&str> = if can_link {
                    vec!["linked", "unlinked"]
                } else {
                    vec!["unlinked"]
                };
                return McpToolResult::ok_json(json!({
                    "ok": true,
                    "action": action,
                    "requiresChoice": true,
                    "choices": choices,
                    "canLink": can_link,
                    "cannotLinkReason": cannot_link_reason,
                    "defaultPasteMode": persisted_label,
                }));
            }
            let explicit_choice = if action == "paste_choice" {
                match args["choice"].as_str().map(str::trim).map(str::to_ascii_lowercase).as_deref() {
                    Some("linked") => Some(crate::project_location::PasteMode::Linked),
                    Some("unlinked" | "independent") => Some(crate::project_location::PasteMode::Unlinked),
                    Some(other) => {
                        return McpToolResult::err(format!(
                            "Invalid paste_choice '{other}'. Use 'linked' or 'unlinked'."
                        ));
                    }
                    None => None,
                }
            } else {
                None
            };
            let remember_choice = if args["remember"] == true {
                explicit_choice
            } else {
                None
            };
            let parent_id = match parse_uuid(args, "parentId") {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            let Some(bundle) = bundle_opt else {
                return McpToolResult::err("MCP clipboard is empty. Call clipboard_action(copy) or clipboard_action(cut) first.");
            };
            let step = (paste_count + 1) as f64;
            let want_linked = match action {
                "paste_linked" => true,
                "paste_unlinked" => false,
                "paste_choice" => matches!(explicit_choice, Some(crate::project_location::PasteMode::Linked)),
                _ => {
                    can_link
                        && matches!(
                            persisted_paste_mode,
                            Some(crate::project_location::PasteMode::Linked)
                        )
                }
            };
            let default_offset = if !want_linked
                && project_snapshot.authored_clipboard_uses_flow_layout(&bundle)
            {
                0.
            } else {
                24. * step
            };
            let dx = args["offsetX"].as_f64().unwrap_or(default_offset);
            let dy = args["offsetY"].as_f64().unwrap_or(default_offset);
            if want_linked && !can_link {
                return McpToolResult::err(
                    cannot_link_reason.unwrap_or(
                        "Linked copies must stay in the same layout. Choose Unlinked to paste here.",
                    ),
                );
            }

            let linked_rects = if want_linked && same_layout && !src_ids.is_empty() {
                let proj_clone = project_snapshot.clone();
                let ids_clone = src_ids.clone();
                match tokio::task::spawn_blocking(move || {
                    measure_authoritative_rects(&proj_clone, page_id, size_id, &ids_clone, &BTreeMap::new())
                })
                .await
                {
                    Ok(Ok(rects)) => rects,
                    Ok(Err(err)) => return McpToolResult::err(err),
                    Err(err) => {
                        return McpToolResult::err(format!(
                            "Browser geometry measurement failed: {err}"
                        ));
                    }
                }
            } else {
                BTreeMap::new()
            };

            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            let commit = ws_state.locked().commit_mcp_mutation(
                &format!("MCP clipboard {action}"),
                auth,
                |curr| {
                    if want_linked {
                        if !same_project {
                            return Err("Linked paste requires the copied layers to belong to the active project.".into());
                        }
                        if src_ids.is_empty() {
                            return Err("No copied source layers available for linked paste.".into());
                        }
                        let before_ids: BTreeSet<Uuid> = curr
                            .page(page_id)
                            .ok()
                            .and_then(|p| p.size(size_id))
                            .and_then(|s| s.document_source())
                            .and_then(|c| c.layer_index().ok())
                            .map(|idx| idx.document_order().iter().copied().collect())
                            .unwrap_or_default();
                        let next = curr
                            .apply(
                                curr.revision,
                                Command::PasteDocumentLinked {
                                    page_id,
                                    size_id,
                                    source_ids: src_ids.clone(),
                                    offset: [dx, dy],
                                    rects: linked_rects.clone(),
                                },
                            )
                            .map_err(|e| e.to_string())?;
                        let created: Vec<Uuid> = next
                            .page(page_id)
                            .ok()
                            .and_then(|p| p.size(size_id))
                            .and_then(|s| s.document_source())
                            .and_then(|c| c.layer_index().ok())
                            .map(|idx| {
                                idx.document_order()
                                    .iter()
                                    .copied()
                                    .filter(|id| !before_ids.contains(id))
                                    .collect()
                            })
                            .unwrap_or_default();
                        return Ok((
                            next,
                            json!({
                                "ok": true,
                                "action": action,
                                "linked": true,
                                "pageId": page_id,
                                "sizeId": size_id,
                                "createdIds": created,
                                "consumedCut": false,
                            }),
                        ));
                    }

                    let mut commands = Vec::new();
                    let mut base = curr.clone();
                    let mut consumed_cut = false;
                    if is_cut && same_project && !src_ids.is_empty() {
                        let (src_p, src_s) = src_layout.unwrap_or((page_id, size_id));
                        ensure_unlocked(&base, src_p, src_s, &src_ids, "completing cut")?;
                        if same_layout && base.authored_clipboard_is_document_only(&bundle) {
                            let next = base
                                .apply(
                                    base.revision,
                                    Command::MoveDocumentClipboard {
                                        bundle: bundle.clone(),
                                        page_id,
                                        size_id,
                                        parent_id,
                                        offset: dx,
                                        offset_xy: Some([dx, dy]),
                                    },
                                )
                                .map_err(|e| e.to_string())?;
                            let selected = Project::authored_clipboard_selection(&bundle);
                            return Ok((
                                next,
                                json!({
                                    "ok": true,
                                    "action": action,
                                    "linked": false,
                                    "pageId": page_id,
                                    "sizeId": size_id,
                                    "createdIds": selected,
                                    "consumedCut": true,
                                }),
                            ));
                        }
                        let del = Command::RemoveDocumentLayers {
                            page_id: src_p,
                            size_id: src_s,
                            ids: src_ids.clone(),
                        };
                        base = base
                            .apply(base.revision, del.clone())
                            .map_err(|e| e.to_string())?;
                        commands.push(del);
                        consumed_cut = true;
                    }
                    let (paste_cmds, created_ids) = if consumed_cut {
                        base.plan_authored_cut_paste_at(&bundle, page_id, size_id, parent_id, [dx, dy])
                            .map_err(|e| e.to_string())?
                    } else {
                        base.plan_authored_paste_at(&bundle, page_id, size_id, parent_id, [dx, dy])
                            .map_err(|e| e.to_string())?
                    };
                    commands.extend(paste_cmds);
                    let next = if commands.len() == 1 {
                        curr.apply(curr.revision, commands.into_iter().next().unwrap())
                            .map_err(|e| e.to_string())?
                    } else {
                        curr.apply(
                            curr.revision,
                            Command::EditBatch {
                                commands,
                                nudge: false,
                            },
                        )
                        .map_err(|e| e.to_string())?
                    };
                    Ok((
                        next,
                        json!({
                            "ok": true,
                            "action": action,
                            "linked": false,
                            "pageId": page_id,
                            "sizeId": size_id,
                            "createdIds": created_ids,
                            "consumedCut": consumed_cut,
                        }),
                    ))
                },
            );
            match commit {
                Ok((rev, pid, mut payload)) => {
                    if let Some(clip) = app.try_state::<Mutex<McpClipboardState>>() {
                        let mut guard = clip.locked();
                        guard.paste_count = guard.paste_count.saturating_add(1);
                        if payload["consumedCut"] == true {
                            guard.is_cut = false;
                        }
                    }
                    if let Some(chosen) = remember_choice {
                        let ws_save = app.state::<Mutex<crate::workspace::Workspace>>();
                        if let Err(err) = crate::project_location::set_paste_mode(ws_save, chosen) {
                            return McpToolResult::err(err.message);
                        }
                        let chosen_label = match chosen {
                            crate::project_location::PasteMode::Linked => "linked",
                            crate::project_location::PasteMode::Unlinked => "unlinked",
                        };
                        app.push_ui_event("app-settings-updated", json!({ "pasteMode": chosen_label }));
                        payload["rememberedPasteMode"] = json!(chosen_label);
                    }
                    payload["revision"] = json!(rev);
                    app.push_ui_event("workspace-updated", json!({ "projectId": pid }));
                    McpToolResult::ok_json(payload)
                }
                Err(err) => McpToolResult::err(err.to_string()),
            }
        }
        "copy_style" => {
            let id = match parse_uuid(args, "elementId")
                .transpose()
                .or_else(|| resolve_ids(args).ok().and_then(|v| v.first().copied()).map(Ok))
            {
                Some(Ok(id)) => id,
                Some(Err(err)) => return McpToolResult::err(err),
                None => return McpToolResult::err("'elementId' is required for copy_style."),
            };
            let style_map = match capture_element_style_map(&project_snapshot, page_id, size_id, id) {
                Ok(m) => m,
                Err(err) => return McpToolResult::err(err),
            };
            if let Some(clip) = app.try_state::<Mutex<McpClipboardState>>() {
                clip.locked().style_clipboard = Some(style_map.clone());
            }
            McpToolResult::ok_json(json!({
                "ok": true,
                "action": action,
                "elementId": id,
                "properties": style_map,
            }))
        }
        "paste_style" => {
            if let Err(err) = ensure_no_active_inline_run(app, project_snapshot.id) {
                return McpToolResult::err(err);
            }
            let ids = match resolve_ids(args) {
                Ok(v) if !v.is_empty() => v,
                Ok(_) => return McpToolResult::err("'elementIds' or 'elementId' is required for paste_style."),
                Err(err) => return McpToolResult::err(err),
            };
            let style_map = {
                let Some(clip) = app.try_state::<Mutex<McpClipboardState>>() else {
                    return McpToolResult::err("Clipboard state is not initialized.");
                };
                match clip.locked().style_clipboard.clone() {
                    Some(m) if !m.is_empty() => m,
                    _ => return McpToolResult::err("No copied style in MCP clipboard. Call clipboard_action(copy_style) first."),
                }
            };
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            let commit = ws_state.locked().commit_mcp_mutation(
                "MCP paste style",
                auth,
                |curr| {
                    ensure_unlocked(curr, page_id, size_id, &ids, "pasting style")?;
                    let decls: BTreeMap<String, Option<String>> = style_map
                        .iter()
                        .map(|(k, v)| (k.clone(), Some(v.clone())))
                        .collect();
                    let commands: Vec<Command> = ids
                        .iter()
                        .map(|&id| Command::PatchLayoutCss {
                            page_id,
                            size_id,
                            selector_id: id.to_string(),
                            breakpoint_max_width: None,
                            declarations: decls.clone(),
                        })
                        .collect();
                    let next = if commands.len() == 1 {
                        curr.apply(curr.revision, commands.into_iter().next().unwrap())
                            .map_err(|e| e.to_string())?
                    } else {
                        curr.apply(
                            curr.revision,
                            Command::EditBatch {
                                commands,
                                nudge: false,
                            },
                        )
                        .map_err(|e| e.to_string())?
                    };
                    Ok((
                        next,
                        json!({
                            "ok": true,
                            "action": action,
                            "updatedIds": ids,
                            "appliedProperties": style_map.keys().collect::<Vec<_>>(),
                        }),
                    ))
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
        "copy_as_css" => {
            let id = match parse_uuid(args, "elementId")
                .transpose()
                .or_else(|| resolve_ids(args).ok().and_then(|v| v.first().copied()).map(Ok))
            {
                Some(Ok(id)) => id,
                Some(Err(err)) => return McpToolResult::err(err),
                None => return McpToolResult::err("'elementId' is required for copy_as_css."),
            };
            match desegnos_core::element_css_snippet(&project_snapshot, page_id, size_id, id) {
                Ok(css) => McpToolResult::ok_json(json!({
                    "ok": true,
                    "action": action,
                    "elementId": id,
                    "css": css,
                })),
                Err(err) => McpToolResult::err(err.to_string()),
            }
        }
        "copy_as_svg" => {
            let id = match parse_uuid(args, "elementId")
                .transpose()
                .or_else(|| resolve_ids(args).ok().and_then(|v| v.first().copied()).map(Ok))
            {
                Some(Ok(id)) => id,
                Some(Err(err)) => return McpToolResult::err(err),
                None => return McpToolResult::err("'elementId' is required for copy_as_svg."),
            };
            let proj = project_snapshot.clone();
            let res = tokio::task::spawn_blocking(move || {
                crate::canvas_capture::document_selection_svg(&proj, page_id, size_id, id, 2)
                    .map(|(bytes, raster)| {
                        (String::from_utf8_lossy(&bytes).into_owned(), raster)
                    })
                    .or_else(|_| {
                        desegnos_core::element_svg(&proj, page_id, size_id, id)
                            .map(|svg| (svg, false))
                            .map_err(|e| e.to_string())
                    })
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
            match res {
                Ok((svg, raster_fallback)) => McpToolResult::ok_json(json!({
                    "ok": true,
                    "action": action,
                    "elementId": id,
                    "svg": svg,
                    "rasterFallback": raster_fallback,
                })),
                Err(err) => McpToolResult::err(err),
            }
        }
        "copy_as_png" => {
            let id = match parse_uuid(args, "elementId")
                .transpose()
                .or_else(|| resolve_ids(args).ok().and_then(|v| v.first().copied()).map(Ok))
            {
                Some(Ok(id)) => id,
                Some(Err(err)) => return McpToolResult::err(err),
                None => return McpToolResult::err("'elementId' is required for copy_as_png."),
            };
            let proj = project_snapshot.clone();
            let res = tokio::task::spawn_blocking(move || {
                crate::canvas_capture::document_selection_png(&proj, page_id, size_id, id, 2)
                    .or_else(|_| {
                        desegnos_core::element_png(&proj, page_id, size_id, id, 2)
                            .map_err(|e| e.to_string())
                    })
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
            match res {
                Ok(png) => McpToolResult::ok_with_image(
                    json!({
                        "ok": true,
                        "action": action,
                        "elementId": id,
                        "bytes": png.len(),
                    }),
                    &png,
                ),
                Err(err) => McpToolResult::err(err),
            }
        }
        "paste_content" => {
            if let Err(err) = ensure_no_active_inline_run(app, project_snapshot.id) {
                return McpToolResult::err(err);
            }
            let kind = match args["kind"].as_str() {
                Some(k) if matches!(k, "text" | "image" | "svg" | "bundle") => k,
                _ => return McpToolResult::err("'kind' must be text, image, svg, or bundle."),
            };
            let parent_id = match parse_uuid(args, "parentId") {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err),
            };
            let x = args["x"].as_f64().unwrap_or(40.);
            let y = args["y"].as_f64().unwrap_or(40.);
            let width = args["width"].as_f64().unwrap_or(240.);
            let height = args["height"].as_f64().unwrap_or(80.);
            let as_ref = args["asReference"] == true;

            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            let commit = ws_state.locked().commit_mcp_mutation(
                &format!("MCP paste {kind}"),
                auth,
                |curr| match kind {
                    "bundle" => {
                        let bundle = args.get("bundle").filter(|v| v.is_object()).cloned()
                            .ok_or("'bundle' object is required when kind is 'bundle'.")?;
                        let dx = args["offsetX"].as_f64().unwrap_or(0.);
                        let dy = args["offsetY"].as_f64().unwrap_or(0.);
                        let (commands, created_ids) = curr
                            .plan_authored_paste_at(&bundle, page_id, size_id, parent_id, [dx, dy])
                            .map_err(|e| e.to_string())?;
                        let next = if commands.len() == 1 {
                            curr.apply(curr.revision, commands.into_iter().next().unwrap())
                                .map_err(|e| e.to_string())?
                        } else {
                            curr.apply(
                                curr.revision,
                                Command::EditBatch { commands, nudge: false },
                            )
                            .map_err(|e| e.to_string())?
                        };
                        Ok((
                            next,
                            json!({ "ok": true, "action": action, "kind": kind, "createdIds": created_ids }),
                        ))
                    }
                    "text" => {
                        let text = args["content"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .ok_or("'content' text is required.")?
                            .to_owned();
                        if as_ref {
                            let id = Uuid::new_v4();
                            let item = ReferenceItem {
                                id,
                                rect: Rect { x, y, width, height },
                                kind: ReferenceKind::Note { text },
                            };
                            let next = curr
                                .apply(
                                    curr.revision,
                                    Command::AddReferenceItem {
                                        item,
                                        picture_data_uri: None,
                                    },
                                )
                                .map_err(|e| e.to_string())?;
                            return Ok((
                                next,
                                json!({ "ok": true, "action": action, "kind": kind, "referenceId": id }),
                            ));
                        }
                        let el_id = Uuid::new_v4();
                        let next = curr
                            .apply(
                                curr.revision,
                                Command::InsertLayoutCodeElement {
                                    page_id,
                                    size_id,
                                    parent_id: parent_id.map(|id| id.to_string()),
                                    element_id: el_id.to_string(),
                                    tag: "p".into(),
                                    text,
                                    rect: Rect { x, y, width, height },
                                },
                            )
                            .map_err(|e| e.to_string())?;
                        Ok((
                            next,
                            json!({ "ok": true, "action": action, "kind": kind, "elementId": el_id }),
                        ))
                    }
                    "image" | "svg" => {
                        let raw = args["content"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or("'content' (data URI or SVG markup) is required.")?;
                        let (mime, bytes) = if kind == "svg" && raw.starts_with('<') {
                            ("image/svg+xml".to_owned(), raw.as_bytes().to_vec())
                        } else {
                            let (m, b) = desegnos_core::limits::decode_image_data_uri(raw)
                                .map_err(|e| e.to_string())?;
                            (m.to_owned(), b)
                        };
                        let pic = PictureData::from_bytes(mime.as_str(), bytes)
                            .map_err(|e| e.to_string())?;
                        let pic_id = pic.content_id();
                        let uri = desegnos_core::limits::image_data_uri(pic.mime(), pic.bytes());
                        if as_ref {
                            let ref_id = Uuid::new_v4();
                            let item = ReferenceItem {
                                id: ref_id,
                                rect: Rect { x, y, width, height },
                                kind: ReferenceKind::Image {
                                    picture: pic_id,
                                    name: "Pasted image".into(),
                                    artwork: None,
                                },
                            };
                            let next = curr
                                .apply(
                                    curr.revision,
                                    Command::AddReferenceItem {
                                        item,
                                        picture_data_uri: Some(uri),
                                    },
                                )
                                .map_err(|e| e.to_string())?;
                            return Ok((
                                next,
                                json!({
                                    "ok": true,
                                    "action": action,
                                    "kind": kind,
                                    "referenceId": ref_id,
                                    "pictureId": pic_id,
                                }),
                            ));
                        }
                        let mut next = curr.clone();
                        if !next.pictures.contains_key(&pic_id) {
                            next.pictures.insert(pic_id, pic.clone());
                            next.staged_picture_ids.insert(pic_id);
                        }
                        let el_id = Uuid::new_v4();
                        let ext = asset_extension(pic.mime());
                        let asset_path = format!("assets/{}.{ext}", pic_id.simple());
                        let mut code = next
                            .page(page_id)
                            .map_err(|e| e.to_string())?
                            .size(size_id)
                            .and_then(|s| s.code())
                            .ok_or("Layout has no page code.")?
                            .as_ref()
                            .clone();
                        let snippet = format!(
                            "<img data-d=\"{el_id}\" src=\"{asset_path}\" alt=\"Pasted image\" />"
                        );
                        if let Some(pos) = code.html.rfind("</main>") {
                            code.html.insert_str(pos, &format!("\n{snippet}\n"));
                        } else if let Some(pos) = code.html.rfind("</body>") {
                            code.html.insert_str(pos, &format!("\n{snippet}\n"));
                        } else {
                            code.html.push_str(&format!("\n{snippet}\n"));
                        }
                        code.css.push_str(&format!(
                            "\n[data-d=\"{el_id}\"] {{\n  position: absolute;\n  left: {x}px;\n  top: {y}px;\n  width: {width}px;\n  height: {height}px;\n}}\n"
                        ));
                        next = next
                            .apply(
                                next.revision,
                                Command::SetLayoutCode {
                                    page_id,
                                    size_id,
                                    code,
                                },
                            )
                            .map_err(|e| e.to_string())?;
                        Ok((
                            next,
                            json!({
                                "ok": true,
                                "action": action,
                                "kind": kind,
                                "elementId": el_id,
                                "pictureId": pic_id,
                                "assetPath": asset_path,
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
        other => McpToolResult::err(format!("Unsupported clipboard_action '{other}'.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn setup_test_app() -> (AppHandle, std::path::PathBuf, Uuid, Uuid, Uuid, Uuid) {
        let dir = std::env::temp_dir().join(format!("desegnos-mcp-374-375-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let app = AppHandle::new();
        app.manage(crate::data_location::DataDirectory::for_test(dir.clone()));
        let mut project = Project::new(
            "DES-374-375 Test".into(),
            desegnos_core::Viewport { width: 1200, height: 800 },
            desegnos_core::Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let id_a = Uuid::new_v4();
        let id_b = Uuid::new_v4();
        let code = desegnos_core::PageCode {
            html: format!(
                "<main class=\"desegnos-page\" data-desegnos-id=\"{page_id}\"><div data-d=\"{id_a}\" data-desegnos-name=\"Box A\">Alpha</div><div data-d=\"{id_b}\" data-desegnos-name=\"Box B\">Beta</div></main>"
            ),
            css: format!(
                "[data-d=\"{id_a}\"] {{ position: absolute; left: 20px; top: 20px; width: 120px; height: 60px; background-color: #2563eb; color: #ffffff; border-radius: 8px; }}\n[data-d=\"{id_b}\"] {{ position: absolute; left: 200px; top: 20px; width: 120px; height: 60px; background-color: #ef4444; color: #ffffff; }}\n"
            ),
            js: String::new(),
            ..Default::default()
        };
        project = project
            .apply(
                project.revision,
                Command::SetLayoutCode { page_id, size_id, code },
            )
            .unwrap();
        let project_path = dir.join("test.desegnos");
        let db = desegnos_storage::ProjectDatabase::create(&project_path, &project, 0).unwrap();
        drop(db);
        let ws = crate::workspace::Workspace::initialize(&app, dir.clone()).unwrap();
        app.manage(Mutex::new(ws));
        app.manage(Mutex::new(crate::inline_edit::InlineEditState::default()));
        app.manage(Mutex::new(McpClipboardState::default()));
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
        (app, dir, page_id, size_id, id_a, id_b)
    }

    #[test]
    fn des374_manage_structure_logical_group_zero_dom_diff_stack_linked_lock_and_zorder() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id, id_a, id_b) = setup_test_app().await;

            let grp = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "group_logical",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_a, id_b],
                }),
                None,
            )
            .await;
            assert!(!grp.is_error, "{}", grp.text);
            let grp_json: Value = serde_json::from_str(&grp.text).unwrap();
            assert_eq!(grp_json["domCssUnchanged"], true);
            let group_id = grp_json["groupId"].as_str().unwrap().to_owned();

            let ungrp = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "ungroup_logical",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "groupId": group_id,
                }),
                None,
            )
            .await;
            assert!(!ungrp.is_error, "{}", ungrp.text);
            let ungrp_json: Value = serde_json::from_str(&ungrp.text).unwrap();
            assert_eq!(ungrp_json["domCssUnchanged"], true);

            let z = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "z_order",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_a],
                    "direction": "front",
                }),
                None,
            )
            .await;
            assert!(!z.is_error, "{}", z.text);
            let z_json: Value = serde_json::from_str(&z.text).unwrap();
            assert_eq!(z_json["changed"], true);

            let lock = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "set_locked",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_a],
                    "locked": true,
                }),
                None,
            )
            .await;
            assert!(!lock.is_error, "{}", lock.text);
            let rev_locked = app
                .state::<Mutex<crate::workspace::Workspace>>()
                .locked()
                .project()
                .unwrap()
                .revision;
            let refused = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "delete",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_a],
                }),
                None,
            )
            .await;
            assert!(refused.is_error);
            let rev_after_refusal = app
                .state::<Mutex<crate::workspace::Workspace>>()
                .locked()
                .project()
                .unwrap()
                .revision;
            assert_eq!(rev_after_refusal, rev_locked);

            let unlock = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "set_locked",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_a],
                    "locked": false,
                }),
                None,
            )
            .await;
            assert!(!unlock.is_error, "{}", unlock.text);

            let dup = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "duplicate",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_b],
                    "offsetX": 30.0,
                    "offsetY": 10.0,
                }),
                None,
            )
            .await;
            assert!(!dup.is_error, "{}", dup.text);
            let dup_json: Value = serde_json::from_str(&dup.text).unwrap();
            assert_eq!(dup_json["createdIds"].as_array().map(Vec::len), Some(1));

            let linked = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "link_layers",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_a],
                    "rects": { id_a.to_string(): { "x": 20.0, "y": 20.0, "width": 120.0, "height": 60.0 } }
                }),
                None,
            )
            .await;
            assert!(!linked.is_error, "{}", linked.text);
            let linked_json: Value = serde_json::from_str(&linked.text).unwrap();
            let def_id = linked_json["definitionId"].as_str().unwrap().to_owned();

            let renamed_link = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({ "action": "rename_linked", "definitionId": def_id, "name": "Primary Card" }),
                None,
            )
            .await;
            assert!(!renamed_link.is_error, "{}", renamed_link.text);

            let unlinked = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "unlink_layers",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_a],
                }),
                None,
            )
            .await;
            assert!(!unlinked.is_error, "{}", unlinked.text);

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des375_clipboard_copy_cut_paste_cross_layout_style_css_and_content() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id, id_a, id_b) = setup_test_app().await;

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

            let cp = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "copy", "pageId": page_id, "sizeId": size_id, "elementIds": [id_a] }),
                None,
            )
            .await;
            assert!(!cp.is_error, "{}", cp.text);

            let p1 = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "paste", "pageId": page_id, "sizeId": size_id }),
                None,
            )
            .await;
            assert!(!p1.is_error, "{}", p1.text);
            let p1_json: Value = serde_json::from_str(&p1.text).unwrap();
            assert_eq!(p1_json["createdIds"].as_array().map(Vec::len), Some(1));

            let p_phone = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "paste", "pageId": page_id, "sizeId": phone_id }),
                None,
            )
            .await;
            assert!(!p_phone.is_error, "{}", p_phone.text);
            let p_phone_json: Value = serde_json::from_str(&p_phone.text).unwrap();
            assert_eq!(p_phone_json["createdIds"].as_array().map(Vec::len), Some(1));

            let cs = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "copy_style", "pageId": page_id, "sizeId": size_id, "elementId": id_a }),
                None,
            )
            .await;
            assert!(!cs.is_error, "{}", cs.text);
            let ps = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "paste_style", "pageId": page_id, "sizeId": size_id, "elementIds": [id_b] }),
                None,
            )
            .await;
            assert!(!ps.is_error, "{}", ps.text);

            let css = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "copy_as_css", "pageId": page_id, "sizeId": size_id, "elementId": id_a }),
                None,
            )
            .await;
            assert!(!css.is_error, "{}", css.text);
            let css_json: Value = serde_json::from_str(&css.text).unwrap();
            assert!(css_json["css"].as_str().is_some_and(|s| s.contains("#2563eb")));

            let pasted_svg = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({
                    "action": "paste_content",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "kind": "svg",
                    "content": "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\"><rect width=\"24\" height=\"24\" fill=\"#22c55e\"/></svg>",
                    "x": 50.0,
                    "y": 140.0,
                    "width": 48.0,
                    "height": 48.0
                }),
                None,
            )
            .await;
            assert!(!pasted_svg.is_error, "{}", pasted_svg.text);
            let pasted_svg_json: Value = serde_json::from_str(&pasted_svg.text).unwrap();
            assert!(pasted_svg_json["assetPath"].as_str().is_some_and(|s| s.starts_with("assets/")));

            let cut = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "cut", "pageId": page_id, "sizeId": size_id, "elementIds": [id_b] }),
                None,
            )
            .await;
            assert!(!cut.is_error, "{}", cut.text);
            let cut_paste = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "paste", "pageId": page_id, "sizeId": size_id, "offsetX": 40.0, "offsetY": 10.0 }),
                None,
            )
            .await;
            assert!(!cut_paste.is_error, "{}", cut_paste.text);
            let cut_paste_json: Value = serde_json::from_str(&cut_paste.text).unwrap();
            assert_eq!(cut_paste_json["consumedCut"], true);

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des374_wrap_in_stack_without_caller_rects_uses_real_cef_geometry_and_refuses_missing() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id, id_a, id_b) = setup_test_app().await;

            let moved_a = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "edit",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": id_a,
                    "properties": {
                        "left": "100px",
                        "top": "120px",
                        "width": "160px",
                        "height": "80px"
                    }
                }),
                None,
            )
            .await;
            assert!(!moved_a.is_error, "{}", moved_a.text);
            let moved_b = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "edit",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": id_b,
                    "properties": {
                        "left": "300px",
                        "top": "120px",
                        "width": "160px",
                        "height": "80px"
                    }
                }),
                None,
            )
            .await;
            assert!(!moved_b.is_error, "{}", moved_b.text);

            let stacked = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "wrap_in_stack",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_a, id_b]
                }),
                None,
            )
            .await;
            assert!(!stacked.is_error, "{}", stacked.text);
            let stack_id: Uuid = serde_json::from_str::<Value>(&stacked.text).unwrap()["stackId"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap();

            let proj = app
                .state::<Mutex<crate::workspace::Workspace>>()
                .locked()
                .project()
                .unwrap()
                .clone();
            let (_, geom) = crate::canvas_capture::capture_layout_screenshot_and_geometry(
                &proj, page_id, size_id, None,
            )
            .unwrap();
            let measured = extract_measured_layers_map(&geom);
            let stack_rect = measured.get(&stack_id).expect("stack must have measured rect");
            let rect_a = measured.get(&id_a).expect("child A must have measured rect");
            let rect_b = measured.get(&id_b).expect("child B must have measured rect");
            assert!(
                (stack_rect.x - 100.0).abs() <= 4.0 && (stack_rect.y - 120.0).abs() <= 4.0,
                "stack collapsed away from (100,120): {stack_rect:?}"
            );
            assert!(
                (rect_a.x - 100.0).abs() <= 4.0
                    && (rect_a.y - 120.0).abs() <= 4.0
                    && (rect_a.width - 160.0).abs() <= 2.0
                    && (rect_a.height - 80.0).abs() <= 2.0,
                "child A shifted or resized unexpectedly: {rect_a:?}"
            );
            assert!(
                (rect_b.x - 100.0).abs() <= 4.0
                    && rect_b.y >= rect_a.y + rect_a.height - 1.0
                    && (rect_b.width - 160.0).abs() <= 2.0
                    && (rect_b.height - 80.0).abs() <= 2.0,
                "child B overlapped or resized unexpectedly: a={rect_a:?}, b={rect_b:?}"
            );

            let rev_before_missing = proj.revision;
            let missing_id = Uuid::new_v4();
            let missing_res = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "wrap_in_stack",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [missing_id]
                }),
                None,
            )
            .await;
            assert!(missing_res.is_error, "missing layer must fail atomically");
            let rev_after_missing = app
                .state::<Mutex<crate::workspace::Workspace>>()
                .locked()
                .project()
                .unwrap()
                .revision;
            assert_eq!(rev_before_missing, rev_after_missing);

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des375_paste_honors_shared_app_settings_preference_and_emits_ui_refresh() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id, id_a, _) = setup_test_app().await;
            let (tx, rx) = std::sync::mpsc::channel();
            app.set_event_sink(tx, std::sync::Arc::new(|| {}));

            let cp = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "copy", "pageId": page_id, "sizeId": size_id, "elementIds": [id_a] }),
                None,
            )
            .await;
            assert!(!cp.is_error, "{}", cp.text);

            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            crate::project_location::set_paste_mode(
                ws_state.clone(),
                crate::project_location::PasteMode::Linked,
            )
            .unwrap_or_else(|e| panic!("{}", e.message));

            let p_linked = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "paste", "pageId": page_id, "sizeId": size_id }),
                None,
            )
            .await;
            assert!(!p_linked.is_error, "{}", p_linked.text);
            let p_linked_json: Value = serde_json::from_str(&p_linked.text).unwrap();
            assert_eq!(p_linked_json["linked"], json!(true));

            crate::project_location::set_paste_mode(
                ws_state.clone(),
                crate::project_location::PasteMode::Unlinked,
            )
            .unwrap_or_else(|e| panic!("{}", e.message));

            let p_unlinked = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "paste", "pageId": page_id, "sizeId": size_id }),
                None,
            )
            .await;
            assert!(!p_unlinked.is_error, "{}", p_unlinked.text);
            let p_unlinked_json: Value = serde_json::from_str(&p_unlinked.text).unwrap();
            assert_eq!(p_unlinked_json["linked"], json!(false));

            let set_def = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "set_paste_default", "mode": "linked" }),
                None,
            )
            .await;
            assert!(!set_def.is_error, "{}", set_def.text);
            let settings = crate::project_location::get_app_settings(ws_state.clone())
                .unwrap_or_else(|e| panic!("{}", e.message));
            assert_eq!(
                settings.paste_mode(),
                Some(crate::project_location::PasteMode::Linked)
            );
            let events: Vec<(String, Value)> = rx.try_iter().collect();
            assert!(
                events.iter().any(|(name, _)| name == "app-settings-updated"),
                "set_paste_default must emit app-settings-updated for GPUI Settings refresh"
            );

            let choice_prompt = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "paste_choice", "pageId": page_id, "sizeId": size_id }),
                None,
            )
            .await;
            assert!(!choice_prompt.is_error, "{}", choice_prompt.text);
            let choice_prompt_json: Value = serde_json::from_str(&choice_prompt.text).unwrap();
            assert_eq!(choice_prompt_json["requiresChoice"], json!(true));

            let choice_exec = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "paste_choice", "pageId": page_id, "sizeId": size_id, "choice": "unlinked", "remember": true }),
                None,
            )
            .await;
            assert!(!choice_exec.is_error, "{}", choice_exec.text);
            let choice_exec_json: Value = serde_json::from_str(&choice_exec.text).unwrap();
            assert_eq!(choice_exec_json["linked"], json!(false));
            assert_eq!(
                crate::project_location::get_app_settings(ws_state)
                    .unwrap_or_else(|e| panic!("{}", e.message))
                    .paste_mode(),
                Some(crate::project_location::PasteMode::Unlinked)
            );

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des374_v3_wrap_in_stack_and_ungroup_stack_with_unrelated_siblings_and_cef_geometry() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id, id_a, id_b) = setup_test_app().await;

            let id_c = serde_json::from_str::<Value>(
                &crate::mcp_tools::execute_mcp_tool(
                    &app,
                    "create_and_transform",
                    &json!({
                        "action": "insert_element",
                        "pageId": page_id,
                        "sizeId": size_id,
                        "kind": "box",
                        "text": "Unrelated Sibling C",
                        "x": 520.0,
                        "y": 40.0,
                        "width": 160.0,
                        "height": 80.0
                    }),
                    None,
                )
                .await
                .text,
            )
            .unwrap()["elementId"]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap();

            let wrap = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "wrap_in_stack",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_a, id_b],
                    "direction": "row",
                    "gap": 16.0
                }),
                None,
            )
            .await;
            assert!(!wrap.is_error, "wrap_in_stack failed: {}", wrap.text);
            let wrap_json: Value = serde_json::from_str(&wrap.text).unwrap();
            let group_id = wrap_json["stackId"].as_str().unwrap().parse::<Uuid>().unwrap();

            let ungroup = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "ungroup_stack",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "groupId": group_id
                }),
                None,
            )
            .await;
            assert!(!ungroup.is_error, "ungroup_stack failed: {}", ungroup.text);

            let project_after = app
                .state::<Mutex<crate::workspace::Workspace>>()
                .locked()
                .project()
                .unwrap()
                .clone();
            let layout = project_after.page(page_id).unwrap().size(size_id).unwrap();
            let index = layout.document_source().unwrap().layer_index().unwrap();
            assert!(index.get(group_id).is_none(), "stack wrapper must be removed after ungroup_stack");
            assert!(index.get(id_a).is_some() && index.get(id_b).is_some() && index.get(id_c).is_some());

            let undo = crate::mcp_tools::execute_mcp_tool(&app, "undo", &json!({}), None).await;
            assert!(!undo.is_error, "undo failed: {}", undo.text);
            let redo = crate::mcp_tools::execute_mcp_tool(&app, "redo", &json!({}), None).await;
            assert!(!redo.is_error, "redo failed: {}", redo.text);

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des375_v3_cross_layout_paste_choice_advertises_unlinked_only_and_refused_linked_preserves_preference() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id, id_a, _) = setup_test_app().await;
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();

            crate::project_location::set_paste_mode(
                ws_state.clone(),
                crate::project_location::PasteMode::Unlinked,
            )
            .unwrap_or_else(|e| panic!("{}", e.message));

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

            let cp = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "copy", "pageId": page_id, "sizeId": size_id, "elementIds": [id_a] }),
                None,
            )
            .await;
            assert!(!cp.is_error, "{}", cp.text);

            let query = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({ "action": "paste_choice", "pageId": page_id, "sizeId": phone_id }),
                None,
            )
            .await;
            assert!(!query.is_error, "{}", query.text);
            let query_json: Value = serde_json::from_str(&query.text).unwrap();
            assert_eq!(query_json["canLink"], json!(false));
            assert_eq!(query_json["choices"], json!(["unlinked"]));
            assert!(query_json["cannotLinkReason"].as_str().is_some_and(|s| !s.is_empty()));

            let rev_before = ws_state.locked().project().unwrap().revision;
            let failed_linked = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({
                    "action": "paste_choice",
                    "pageId": page_id,
                    "sizeId": phone_id,
                    "choice": "linked",
                    "remember": true
                }),
                None,
            )
            .await;
            assert!(failed_linked.is_error, "cross-layout linked paste must fail");
            assert_eq!(ws_state.locked().project().unwrap().revision, rev_before);
            assert_eq!(
                crate::project_location::get_app_settings(ws_state)
                    .unwrap_or_else(|e| panic!("{}", e.message))
                    .paste_mode(),
                Some(crate::project_location::PasteMode::Unlinked),
                "failed linked paste with remember:true must NOT mutate saved pasteMode"
            );

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des390_mcp_unlinked_paste_into_flow_container_keeps_zero_translate_offset() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id, _, _) = setup_test_app().await;
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();

            let nav_id = Uuid::new_v4();
            let link_id = Uuid::new_v4();
            let abs_id = Uuid::new_v4();
            let patched = crate::mcp_tools::execute_mcp_tool(
                &app,
                "patch_code",
                &json!({
                    "pageId": page_id,
                    "sizeId": size_id,
                    "html": format!(
                        "<main class=\"desegnos-page\" data-desegnos-id=\"{page_id}\">\
                         <nav data-d=\"{nav_id}\" class=\"site-nav\"><a data-d=\"{link_id}\" class=\"nav-link\" href=\"#menu\">Menu</a></nav>\
                         <div data-d=\"{abs_id}\" class=\"floating-badge\">New</div>\
                         </main>"
                    ),
                    "css": format!(
                        ".site-nav {{ display: flex; gap: 16px; align-items: center; }}\n\
                         .nav-link {{ color: #111827; text-decoration: none; }}\n\
                         [data-d=\"{abs_id}\"] {{ position: absolute; left: 40px; top: 40px; }}"
                    )
                }),
                None,
            )
            .await;
            assert!(!patched.is_error, "{}", patched.text);

            let copy_flow = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({
                    "action": "copy",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [link_id]
                }),
                None,
            )
            .await;
            assert!(!copy_flow.is_error, "{}", copy_flow.text);

            for _ in 0..2 {
                let pasted = crate::mcp_tools::execute_mcp_tool(
                    &app,
                    "clipboard_action",
                    &json!({
                        "action": "paste_unlinked",
                        "pageId": page_id,
                        "sizeId": size_id,
                        "parentId": nav_id
                    }),
                    None,
                )
                .await;
                assert!(!pasted.is_error, "{}", pasted.text);
                let new_link_id = serde_json::from_str::<Value>(&pasted.text).unwrap()["createdIds"][0]
                    .as_str()
                    .unwrap()
                    .parse::<Uuid>()
                    .unwrap();
                let ws = ws_state.locked();
                let proj = ws.project().unwrap();
                let code = proj
                    .page(page_id)
                    .unwrap()
                    .size(size_id)
                    .unwrap()
                    .document_source()
                    .unwrap();
                assert!(
                    !code.css.contains(&format!("[data-d=\"{new_link_id}\"]"))
                        || !code.css.contains("translate:"),
                    "pasting flow nav item without offsetX/offsetY must not inject translate CSS: {}",
                    code.css
                );
                let idx = code.layer_index().unwrap();
                assert_eq!(
                    idx.get(new_link_id).and_then(|n| n.parent),
                    Some(nav_id),
                    "pasted flow link must land inside target parentId"
                );
            }

            // Freeform position: absolute layer still gets the +24/+24 paste offset by default.
            let copy_abs = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({
                    "action": "copy",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [abs_id]
                }),
                None,
            )
            .await;
            assert!(!copy_abs.is_error, "{}", copy_abs.text);
            let pasted_abs = crate::mcp_tools::execute_mcp_tool(
                &app,
                "clipboard_action",
                &json!({
                    "action": "paste_unlinked",
                    "pageId": page_id,
                    "sizeId": size_id
                }),
                None,
            )
            .await;
            assert!(!pasted_abs.is_error, "{}", pasted_abs.text);
            let new_abs_id = serde_json::from_str::<Value>(&pasted_abs.text).unwrap()["createdIds"][0]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap();
            {
                let ws = ws_state.locked();
                let proj = ws.project().unwrap();
                let code = proj
                    .page(page_id)
                    .unwrap()
                    .size(size_id)
                    .unwrap()
                    .document_source()
                    .unwrap();
                assert!(
                    code.css.contains(&new_abs_id.to_string()),
                    "freeform absolute paste must still receive an offset rule: {}",
                    code.css
                );
            }

            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
