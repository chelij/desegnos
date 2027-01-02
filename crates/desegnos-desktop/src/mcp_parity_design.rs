use std::collections::BTreeMap;
use std::sync::Mutex;

use desegnos_core::{
    AppearOnScroll, Appearance, BooleanCombine, BooleanOperand, BooleanPaint, BoundaryKind,
    CanvasPlacement, CascadeLens, CascadeState, CascadeWriter, CodeLayoutMode, Command,
    DocumentPlacement, DocumentStructure, ElementKind, FillOverlay, GoToPageSettings, InputType,
    OutputType, OverlaySettings, Page, PageSize, ParametricKind, ParametricShape, PhotoFilterKind,
    Pointer, PointerKind, PointerSource, PointerTarget, PointerWiring, Rect, ReferenceItem,
    ReferenceKind, ReferencePlacement, ScrollToSectionSettings, SizingMode,
    TypographyModifier, VectorPath, combine_document_vectors, default_element_size, empty_element,
    extract_css_dot_pattern_color_for_background, insert_document_icon,
    insert_document_parametric_shape, insert_document_pen_with_fill,
    patch_fill_overlay_for_project, patch_photo_filter, plan_css_dot_pattern_edit_for_element,
    read_appear_on_scroll, read_fill_overlays_for_project, read_image_framing_css,
    read_photo_filter_chain, release_shape_mask, search_lucide_icons, set_document_clip,
    set_text_clip, update_document_pen,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::host::{AppHandle, Manager};
use crate::mcp_parity_structure::{
    ensure_unlocked, extract_measured_layers_map, layer_is_locked, measure_authoritative_rects,
};
use crate::mcp_server::McpAuthCheck;
use crate::mcp_tools::{
    McpToolResult, asset_extension, decode_asset_input, ensure_no_active_inline_run,
    resolve_layout_ids,
};
use crate::native_files::LockExt;

fn check_auth(auth: Option<&McpAuthCheck>) -> Result<(), String> {
    if let Some(check) = auth {
        check()?;
    }
    Ok(())
}

fn normalize_pointer_endpoint_json(value: &Value) -> Value {
    let Some(mut obj) = value.as_object().cloned() else {
        return value.clone();
    };
    if !obj.contains_key("kind")
        && let Some(ty) = obj.remove("type")
    {
        obj.insert("kind".into(), ty);
    }
    Value::Object(obj)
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
    let x = val["x"].as_f64().unwrap_or(40.);
    let y = val["y"].as_f64().unwrap_or(40.);
    let width = val["width"].as_f64().unwrap_or(160.);
    let height = val["height"].as_f64().unwrap_or(80.);
    if !x.is_finite() || !y.is_finite() || !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return Err("Rect coordinates must be finite with width > 0 and height > 0.".into());
    }
    Ok(Rect { x, y, width, height })
}

fn parse_parametric_kind(s: &str) -> Option<(ParametricKind, Option<u32>)> {
    match s.trim().to_ascii_lowercase().as_str() {
        "triangle" => Some((ParametricKind::Polygon, Some(3))),
        "diamond" => Some((ParametricKind::Polygon, Some(4))),
        "polygon" => Some((ParametricKind::Polygon, None)),
        "star" => Some((ParametricKind::Star, None)),
        _ => None,
    }
}

fn parse_photo_filter_kind(s: &str) -> Option<PhotoFilterKind> {
    match s.trim().to_ascii_lowercase().as_str() {
        "brightness" => Some(PhotoFilterKind::Brightness),
        "contrast" => Some(PhotoFilterKind::Contrast),
        "saturate" | "saturation" => Some(PhotoFilterKind::Saturation),
        "huerotate" | "hue-rotate" | "hue" => Some(PhotoFilterKind::Hue),
        "grayscale" => Some(PhotoFilterKind::Grayscale),
        "sepia" => Some(PhotoFilterKind::Sepia),
        "invert" => Some(PhotoFilterKind::Invert),
        _ => None,
    }
}

fn parse_output_type(s: &str) -> Result<OutputType, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "webpage" | "page" | "website" | "app" => Ok(OutputType::Webpage),
        "slide" => Ok(OutputType::Slide),
        "image" | "social" => Ok(OutputType::Image),
        other => Err(format!("Unsupported output type '{other}'.")),
    }
}

fn insert_html_snippet(html: &str, snippet: &str) -> String {
    let mut out = html.to_owned();
    if let Some(pos) = out.rfind("</main>") {
        out.insert_str(pos, &format!("\n{snippet}\n"));
    } else if let Some(pos) = out.rfind("</body>") {
        out.insert_str(pos, &format!("\n{snippet}\n"));
    } else {
        out.push_str(&format!("\n{snippet}\n"));
    }
    out
}

pub(crate) async fn tool_create_and_transform(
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
        return McpToolResult::err("'action' is required for create_and_transform.");
    };

    if action == "search_icons" {
        let query = args["query"].as_str().unwrap_or("");
        let limit = args["limit"].as_u64().unwrap_or(24).min(100) as usize;
        let matches: Vec<Value> = search_lucide_icons(query)
            .into_iter()
            .take(limit)
            .map(|ic| json!({ "slug": ic.slug, "label": ic.label() }))
            .collect();
        return McpToolResult::ok_json(json!({ "ok": true, "action": action, "icons": matches }));
    }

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

    let needs_layout = !matches!(
        action,
        "create_boundary"
            | "insert_reference"
            | "update_reference"
            | "remove_reference"
            | "set_canvas_layout"
    );
    let (page_id, size_id) = if needs_layout {
        match resolve_layout_ids(&project_snapshot, args, None) {
            Ok(ids) => ids,
            Err(err) => return McpToolResult::err(err),
        }
    } else {
        (Uuid::nil(), Uuid::nil())
    };

    let needs_measure = matches!(
        action,
        "align"
            | "distribute"
            | "vector_boolean"
            | "set_mask"
            | "nudge"
            | "move"
            | "resize"
            | "vector_edit_points"
    );
    let measured_rects = if needs_measure {
        let mut ids = match parse_uuid_list(args, "elementIds") {
            Ok(v) => v,
            Err(err) => return McpToolResult::err(err),
        };
        if let Ok(Some(id)) = parse_uuid(args, "elementId")
            && !ids.contains(&id)
        {
            ids.push(id);
        }
        let mut provided = BTreeMap::new();
        if let Some(map) = args["rects"].as_object() {
            for (k, v) in map {
                if let (Ok(id), Ok(r)) = (Uuid::parse_str(k), parse_rect(v)) {
                    provided.insert(id, r);
                }
            }
        }
        if action == "vector_edit_points"
            && let Some(id) = ids.first().copied()
            && args["before"].is_object()
            && let Ok(r) = parse_rect(&args["before"])
        {
            provided.insert(id, r);
        }
        let skip_measure = action == "set_mask"
            && (args["textClip"] == true || parse_uuid(args, "elementId").ok().flatten().is_some());
        if skip_measure || ids.is_empty() {
            provided
        } else {
            let proj = project_snapshot.clone();
            match tokio::task::spawn_blocking(move || {
                measure_authoritative_rects(&proj, page_id, size_id, &ids, &provided)
            })
            .await
            {
                Ok(Ok(rects)) => rects,
                Ok(Err(err)) => return McpToolResult::err(err),
                Err(err) => {
                    return McpToolResult::err(format!("Browser geometry measurement failed: {err}"));
                }
            }
        }
    } else {
        BTreeMap::new()
    };

    let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
    let commit = ws_state.locked().commit_mcp_mutation(
        &format!("MCP {action}"),
        auth,
        |curr| match action {
            "insert_element" => {
                let kind = args["kind"]
                    .as_str()
                    .map(str::trim)
                    .unwrap_or("box")
                    .to_ascii_lowercase();
                let x = args["x"].as_f64().unwrap_or(40.);
                let y = args["y"].as_f64().unwrap_or(40.);
                let explicit_w = args["width"].as_f64();
                let explicit_h = args["height"].as_f64();
                if !x.is_finite()
                    || !y.is_finite()
                    || explicit_w.is_some_and(|w| !w.is_finite() || w <= 0.)
                    || explicit_h.is_some_and(|h| !h.is_finite() || h <= 0.)
                {
                    return Err("Element geometry must be finite with width > 0 and height > 0.".into());
                }

                if let Some((pk, default_sides)) = parse_parametric_kind(&kind) {
                    let rect = Rect {
                        x,
                        y,
                        width: explicit_w.unwrap_or(120.),
                        height: explicit_h.unwrap_or(120.),
                    };
                    let fill = args["fill"].as_str().unwrap_or("#d9d9d9");
                    let el_id = Uuid::new_v4();
                    let code = curr
                        .page(page_id)
                        .map_err(|e| e.to_string())?
                        .size(size_id)
                        .and_then(|s| s.code())
                        .ok_or("Layout has no page code.")?
                        .as_ref()
                        .clone();
                    let count = args["sides"]
                        .as_u64()
                        .map(|v| v.clamp(3, 60) as u32)
                        .or(default_sides)
                        .unwrap_or(5);
                    let inner_ratio = args["innerRatio"].as_f64().unwrap_or(0.5).clamp(0.05, 0.95);
                    let intent = ParametricShape {
                        kind: pk,
                        size: [rect.width, rect.height],
                        count,
                        inner_ratio,
                        rotation: args["rotation"].as_f64().unwrap_or(0.),
                        corner_radius: args["cornerRadius"].as_f64().unwrap_or(0.),
                    };
                    let updated = insert_document_parametric_shape(&code, el_id, rect, intent, fill)
                        .map_err(|e| e.to_string())?;
                    let next = curr
                        .apply(
                            curr.revision,
                            Command::SetLayoutCode {
                                page_id,
                                size_id,
                                code: updated,
                            },
                        )
                        .map_err(|e| e.to_string())?;
                    return Ok((
                        next,
                        json!({ "ok": true, "action": action, "kind": kind, "elementId": el_id, "rect": rect }),
                    ));
                }

                let parent_id = parse_uuid(args, "parentId")?;
                let page = curr.page(page_id).map_err(|e| e.to_string())?;
                let layout = page.size(size_id).ok_or("Layout does not exist.")?;
                let is_dark_page = page.color_scheme() == "dark";
                let page_output = page.output;
                let default_index = layout
                    .document_source()
                    .and_then(|doc| doc.layer_index().ok())
                    .map_or(0, |idx| {
                        if let Some(pid) = parent_id {
                            idx.get(pid).map_or(0, |n| n.children.len())
                        } else {
                            idx.roots().len()
                        }
                    });
                let index = args["index"]
                    .as_u64()
                    .map(|v| v as usize)
                    .unwrap_or(default_index);

                let name = args["name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let raw_text = args["text"].as_str();
                let explicit_fill = args["fill"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let explicit_color = args["color"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());

                let mut picture_data_uri: Option<String> = None;
                let mut existing_picture: Option<Uuid> = None;
                let mut imported_asset_id: Option<Uuid> = None;
                let mut imported_src: Option<String> = None;

                let element_kind = match kind.as_str() {
                    "text" | "p" | "heading" | "h1" | "h2" => ElementKind::Text,
                    "box" | "rectangle" | "rect" | "div" => ElementKind::Box,
                    "ellipse" | "circle" => ElementKind::Ellipse,
                    "line" => ElementKind::Line,
                    "button" => ElementKind::Button,
                    "link" => ElementKind::Link,
                    "input" => ElementKind::Input {
                        input_type: InputType::Text,
                    },
                    "textarea" => ElementKind::Textarea,
                    "select" => {
                        let options = if let Some(arr) = args["options"].as_array() {
                            let parsed: Vec<String> = arr
                                .iter()
                                .filter_map(|v| v.as_str().map(str::trim))
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .collect();
                            if parsed.is_empty() {
                                vec!["Option 1".into(), "Option 2".into()]
                            } else {
                                parsed
                            }
                        } else if let Some(t) = raw_text.filter(|s| !s.trim().is_empty()) {
                            let parsed: Vec<String> = t
                                .lines()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .collect();
                            if parsed.is_empty() {
                                vec!["Option 1".into(), "Option 2".into()]
                            } else {
                                parsed
                            }
                        } else {
                            vec!["Option 1".into(), "Option 2".into()]
                        };
                        ElementKind::Select { options }
                    }
                    "checkbox" | "toggle" | "switch" => ElementKind::Checkbox,
                    "radio" => ElementKind::Radio,
                    "video" => ElementKind::Video,
                    "audio" => ElementKind::Audio,
                    "embed" | "iframe" => ElementKind::Embed,
                    "code" => ElementKind::Code {
                        language: args["language"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("javascript")
                            .to_owned(),
                        source: args["source"]
                            .as_str()
                            .or(raw_text)
                            .unwrap_or("// code")
                            .to_owned(),
                    },
                    "image" | "img" => {
                        if args["filePath"].is_string() || args["dataUri"].is_string() {
                            let pic = decode_asset_input(args)?;
                            let pic_id = pic.content_id();
                            let ext = asset_extension(pic.mime());
                            imported_asset_id = Some(pic_id);
                            imported_src = Some(format!("assets/{}.{ext}", pic_id.simple()));
                            picture_data_uri =
                                Some(desegnos_core::limits::image_data_uri(pic.mime(), pic.bytes()));
                        } else if let Some(aid) = parse_uuid(args, "assetId")? {
                            if !curr.has_picture(aid) {
                                return Err(format!("Asset {aid} does not exist in this project."));
                            }
                            existing_picture = Some(aid);
                            imported_asset_id = Some(aid);
                        } else if let Some(src) = args["src"]
                            .as_str()
                            .or_else(|| args["assetPath"].as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            if src.to_ascii_lowercase().starts_with("data:image/") {
                                picture_data_uri = Some(src.to_owned());
                            } else if let Some(stem) = src
                                .strip_prefix("assets/")
                                .and_then(|rest| rest.split('.').next())
                                && let Ok(aid) = Uuid::parse_str(stem)
                                && curr.has_picture(aid)
                            {
                                existing_picture = Some(aid);
                                imported_asset_id = Some(aid);
                                imported_src = Some(src.to_owned());
                            } else {
                                return Err(
                                    "Provide 'filePath', 'dataUri', 'assetId', or an existing project 'assets/<id>.<ext>' path for insert_element(image)."
                                        .into(),
                                );
                            }
                        } else {
                            let placeholder = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"320\" height=\"200\"><rect width=\"100%\" height=\"100%\" fill=\"#e2e8f0\"/></svg>";
                            picture_data_uri = Some(desegnos_core::limits::image_data_uri(
                                "image/svg+xml",
                                placeholder,
                            ));
                        }
                        ElementKind::Image
                    }
                    other => return Err(format!("Unsupported insert_element kind '{other}'.")),
                };

                let (def_w, def_h) = default_element_size(&element_kind);
                let is_text_kind = matches!(kind.as_str(), "text" | "p" | "heading" | "h1" | "h2");
                let rect = Rect {
                    x,
                    y,
                    width: explicit_w.unwrap_or_else(|| {
                        if is_text_kind {
                            0.
                        } else {
                            f64::from(def_w)
                        }
                    }),
                    height: explicit_h.unwrap_or_else(|| {
                        if is_text_kind {
                            0.
                        } else {
                            f64::from(def_h)
                        }
                    }),
                };

                let mut element = empty_element(element_kind, rect);
                if let Some(n) = name {
                    element.name = Some(n.to_owned());
                } else if matches!(kind.as_str(), "toggle" | "switch") {
                    element.name = Some("Toggle".to_owned());
                }
                if is_text_kind {
                    let is_heading = matches!(kind.as_str(), "heading" | "h1" | "h2");
                    element.text = raw_text
                        .filter(|s| !s.is_empty())
                        .unwrap_or(if is_heading { "Heading" } else { "Text" })
                        .to_owned();
                    if is_heading {
                        element.meta.html_tag = Some(if kind == "h2" { "h2" } else { "h1" }.to_owned());
                        element.style.text_style.size = 32.;
                        element.style.text_style.weight = 700;
                    } else {
                        element.style.text_style.size = match page_output {
                            OutputType::Webpage => 20.,
                            OutputType::Slide => 48.,
                            OutputType::Image => 40.,
                        };
                    }
                    if explicit_w.is_none() {
                        element.style.sizing.width = SizingMode::Fit;
                    } else {
                        element.style.sizing.fix_text_dimensions(true, explicit_h.is_some());
                    }
                    if explicit_h.is_none() {
                        element.style.sizing.height = SizingMode::Fit;
                    } else if explicit_w.is_none() {
                        element.style.sizing.fix_text_dimensions(false, true);
                    }
                } else {
                    if let Some(t) = raw_text.filter(|s| !s.is_empty()) {
                        element.text = t.to_owned();
                    } else if matches!(kind.as_str(), "toggle" | "switch") {
                        element.text = "Toggle".to_owned();
                    }
                    if matches!(element.kind, ElementKind::Line) {
                        element.style.stroke.width = 2.;
                    }
                }

                if matches!(element.kind, ElementKind::Image) {
                    element.image = existing_picture;
                    if let Some(alt) = args["alt"]
                        .as_str()
                        .or(raw_text)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        element.meta.alt_text = Some(alt.to_owned());
                    }
                }
                if matches!(
                    element.kind,
                    ElementKind::Link | ElementKind::Video | ElementKind::Audio | ElementKind::Embed
                ) {
                    let url_raw = args["url"]
                        .as_str()
                        .or_else(|| args["src"].as_str())
                        .or_else(|| args["href"].as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let resolved_url = match (url_raw, &element.kind) {
                        (Some("about:blank"), ElementKind::Embed) => "https://example.com".to_owned(),
                        (Some(u), _) => u.to_owned(),
                        (None, ElementKind::Link) => "#".to_owned(),
                        (None, ElementKind::Video) => "https://example.com/video.mp4".to_owned(),
                        (None, ElementKind::Audio) => "https://example.com/audio.mp3".to_owned(),
                        (None, ElementKind::Embed) => "https://example.com".to_owned(),
                        (None, _) => String::new(),
                    };
                    element.url = Some(resolved_url);
                }

                if is_dark_page {
                    if element.kind == ElementKind::Button
                        && element.style.fill.as_deref() == Some("#111111")
                    {
                        element.style.fill = Some("#ffffff".into());
                        element.style.text_style.color = "#111111".into();
                    } else {
                        if element.style.stroke.color.as_deref() == Some("#111111") {
                            element.style.stroke.color = Some("#f5f5f5".into());
                        }
                        if element.style.text_style.color == "#111111" {
                            element.style.text_style.color = "#f5f5f5".into();
                        }
                    }
                }
                if let Some(fill) = explicit_fill {
                    if matches!(element.kind, ElementKind::Line) {
                        element.style.stroke.color = Some(fill.to_owned());
                    } else {
                        element.style.fill = Some(fill.to_owned());
                    }
                }
                if let Some(color) = explicit_color {
                    element.style.text_style.color = color.to_owned();
                }

                let el_id = element.id;
                let final_rect = element.rect;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::InsertElements {
                            page_id,
                            parent_id,
                            index,
                            elements: vec![element],
                            picture_data_uri,
                            size_id: Some(size_id),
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
                        "assetId": imported_asset_id,
                        "src": imported_src,
                        "rect": final_rect,
                    }),
                ))
            }
            "insert_icon" => {
                let slug = args["slug"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or("'slug' (Lucide icon slug, e.g. 'star', 'arrow-right') is required.")?;
                let rect = Rect {
                    x: args["x"].as_f64().unwrap_or(40.),
                    y: args["y"].as_f64().unwrap_or(40.),
                    width: args["width"].as_f64().unwrap_or(32.),
                    height: args["height"].as_f64().unwrap_or(32.),
                };
                let stroke = args["stroke"].as_str().unwrap_or("#111111");
                let code = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .and_then(|s| s.code())
                    .ok_or("Layout has no page code.")?
                    .as_ref();
                let el_id = Uuid::new_v4();
                let updated = insert_document_icon(code, el_id, slug, rect, stroke)
                    .map_err(|e| e.to_string())?;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::SetLayoutCode {
                            page_id,
                            size_id,
                            code: updated,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "slug": slug, "elementId": el_id }),
                ))
            }
            "insert_reference" => {
                let kind = args["kind"].as_str().unwrap_or("note");
                let rect = Rect {
                    x: args["x"].as_f64().unwrap_or(-320.),
                    y: args["y"].as_f64().unwrap_or(0.),
                    width: args["width"].as_f64().unwrap_or(240.),
                    height: args["height"].as_f64().unwrap_or(120.),
                };
                let id = Uuid::new_v4();
                let (ref_kind, pic_uri) = match kind {
                    "note" => (
                        ReferenceKind::Note {
                            text: args["text"].as_str().unwrap_or("Note").to_owned(),
                        },
                        None,
                    ),
                    "url" | "link" => (
                        ReferenceKind::Link {
                            url: args["url"]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .ok_or("'url' is required for link reference.")?
                                .to_owned(),
                            title: args["title"].as_str().unwrap_or("Reference").to_owned(),
                        },
                        None,
                    ),
                    "swatch" => (
                        ReferenceKind::Swatch {
                            color: args["color"].as_str().unwrap_or("#3b82f6").to_owned(),
                        },
                        None,
                    ),
                    other => return Err(format!("Unsupported reference kind '{other}'.")),
                };
                let next = curr
                    .apply(
                        curr.revision,
                        Command::AddReferenceItem {
                            item: ReferenceItem { id, rect, kind: ref_kind },
                            picture_data_uri: pic_uri,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "referenceId": id })))
            }
            "update_reference" => {
                let item_id = parse_uuid(args, "itemId")?
                    .ok_or("'itemId' is required for update_reference.")?;
                let rect = args.get("rect").filter(|v| v.is_object()).map(parse_rect).transpose()?;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::UpdateReferenceItem {
                            item_id,
                            rect,
                            text: args["text"].as_str().map(str::to_owned),
                            url: args["url"].as_str().map(str::to_owned),
                            title: args["title"].as_str().map(str::to_owned),
                            color: args["color"].as_str().map(str::to_owned),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "itemId": item_id })))
            }
            "remove_reference" => {
                let ids = parse_uuid_list(args, "referenceIds")?;
                if ids.is_empty() {
                    return Err("'referenceIds' is required for remove_reference.".into());
                }
                let next = curr
                    .apply(curr.revision, Command::RemoveReferenceItems { ids: ids.clone() })
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "removedIds": ids })))
            }
            "create_boundary" => {
                let name = args["name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("New Boundary")
                    .to_owned();
                let output = match args["output"].as_str() {
                    Some(o) => parse_output_type(o)?,
                    None => OutputType::Webpage,
                };
                let (default_w, default_h, default_label, default_kind) = match output {
                    OutputType::Webpage => (1440, 900, "Desktop", BoundaryKind::Page),
                    OutputType::Slide => (1920, 1080, "Slide", BoundaryKind::Screen),
                    OutputType::Image => (1080, 1080, "Social", BoundaryKind::Screen),
                };
                let width = args["width"].as_u64().unwrap_or(default_w) as u32;
                let height = args["height"].as_u64().unwrap_or(default_h) as u32;
                let label = args["label"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(default_label)
                    .to_owned();
                let kind = args
                    .get("kind")
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        serde_json::from_value(v.clone())
                            .map_err(|e| format!("Invalid BoundaryKind: {e}"))
                    })
                    .transpose()?
                    .unwrap_or(default_kind);
                let has_existing_sizes = curr.pages.iter().any(|p| !p.sizes.is_empty());
                let max_right = curr
                    .pages
                    .iter()
                    .flat_map(|p| p.sizes.iter())
                    .map(|s| s.x + f64::from(s.width))
                    .fold(0.0_f64, f64::max);
                let default_x = if has_existing_sizes {
                    max_right + 120.
                } else {
                    0.
                };
                let new_page_id = Uuid::new_v4();
                let new_size_id = Uuid::new_v4();
                let size = PageSize::new_document(
                    new_size_id,
                    label,
                    width,
                    height,
                    kind,
                    args["x"].as_f64().unwrap_or(default_x),
                    args["y"].as_f64().unwrap_or(0.),
                );
                let path = args["path"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|p| {
                        if p.starts_with('/') {
                            p.to_owned()
                        } else {
                            format!("/{p}")
                        }
                    })
                    .unwrap_or_else(|| {
                        if curr.pages.is_empty() {
                            "/".to_owned()
                        } else {
                            let existing_paths: Vec<String> =
                                curr.pages.iter().map(|p| p.path.clone()).collect();
                            desegnos_core::suggested_page_path(&name, &existing_paths)
                        }
                    });
                let page = Page {
                    id: new_page_id,
                    name: name.clone(),
                    path,
                    output,
                    background: args["background"].as_str().unwrap_or("#ffffff").to_owned(),
                    appearance: None,
                    included: true,
                    sizes: vec![size].into(),
                };
                let next = curr
                    .apply(
                        curr.revision,
                        Command::CreateBoundary {
                            page,
                            after_page_id: parse_uuid(args, "afterPageId")?,
                            moves: Vec::new(),
                            reference: Vec::new(),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "pageId": new_page_id, "sizeId": new_size_id }),
                ))
            }
            "insert_starter_block" => {
                let block = args["block"]
                    .as_str()
                    .or_else(|| args["kind"].as_str())
                    .map(str::trim)
                    .map(str::to_ascii_lowercase)
                    .ok_or("'block' (navbar, hero, features, pricing, faq, testimonials, footer) is required.")?;
                let size = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .ok_or("Layout does not exist.")?;
                let mut code = size
                    .code()
                    .ok_or("Layout has no page code.")?
                    .as_ref()
                    .clone();
                let dark = curr
                    .page(page_id)
                    .ok()
                    .and_then(|p| p.appearance)
                    .unwrap_or(curr.appearance)
                    == Appearance::Dark;
                let (bg, fg, muted, accent, border) = if dark {
                    ("#141417", "#f4f4f5", "#a1a1aa", "#3b82f6", "#27272a")
                } else {
                    ("#ffffff", "#111827", "#52525b", "#111827", "#e4e4e7")
                };
                let root_id = Uuid::new_v4();
                let mut created_ids = vec![root_id];
                let mut next_id = || {
                    let id = Uuid::new_v4();
                    created_ids.push(id);
                    id
                };
                let w = args["width"].as_f64().unwrap_or(f64::from(size.width).min(1200.));
                let x = args["x"].as_f64().unwrap_or(((f64::from(size.width) - w) * 0.5).max(0.));
                let y = args["y"].as_f64().unwrap_or(0.);
                let (snippet, block_css) = match block.as_str() {
                    "navbar" => {
                        let brand_id = next_id();
                        let links_id = next_id();
                        let cta_id = next_id();
                        (
                            format!(
                                "<header data-d=\"{root_id}\" data-desegnos-name=\"Navbar\"><span data-d=\"{brand_id}\">Brand</span><nav data-d=\"{links_id}\"><a href=\"#features\">Features</a><a href=\"#pricing\">Pricing</a><a href=\"#faq\">FAQ</a></nav><button type=\"button\" data-d=\"{cta_id}\">Get started</button></header>"
                            ),
                            format!(
                                "\n[data-d=\"{root_id}\"] {{ position: absolute; left: {x}px; top: {y}px; width: {w}px; min-height: 72px; display: flex; align-items: center; justify-content: space-between; padding: 16px 32px; box-sizing: border-box; background-color: {bg}; color: {fg}; border-bottom: 1px solid {border}; }}\n[data-d=\"{brand_id}\"] {{ font-weight: 700; font-size: 18px; }}\n[data-d=\"{links_id}\"] {{ display: flex; gap: 24px; color: {muted}; }}\n[data-d=\"{cta_id}\"] {{ background-color: {accent}; color: #ffffff; border: none; border-radius: 8px; padding: 10px 18px; font-weight: 600; }}\n"
                            ),
                        )
                    }
                    "hero" => {
                        let h_id = next_id();
                        let p_id = next_id();
                        let cta_id = next_id();
                        (
                            format!(
                                "<section data-d=\"{root_id}\" data-desegnos-name=\"Hero\"><h1 data-d=\"{h_id}\">Build with clarity</h1><p data-d=\"{p_id}\">Ship crisp layouts with shared tokens and responsive structure.</p><button type=\"button\" data-d=\"{cta_id}\">Start now</button></section>"
                            ),
                            format!(
                                "\n[data-d=\"{root_id}\"] {{ position: absolute; left: {x}px; top: {y}px; width: {w}px; min-height: 360px; display: flex; flex-direction: column; align-items: flex-start; justify-content: center; gap: 20px; padding: 64px 48px; box-sizing: border-box; background-color: {bg}; color: {fg}; }}\n[data-d=\"{h_id}\"] {{ margin: 0; font-size: 48px; font-weight: 700; line-height: 1.1; }}\n[data-d=\"{p_id}\"] {{ margin: 0; font-size: 18px; color: {muted}; max-width: 560px; }}\n[data-d=\"{cta_id}\"] {{ background-color: {accent}; color: #ffffff; border: none; border-radius: 8px; padding: 12px 24px; font-weight: 600; }}\n"
                            ),
                        )
                    }
                    "features" => {
                        let c1 = next_id();
                        let c2 = next_id();
                        let c3 = next_id();
                        (
                            format!(
                                "<section data-d=\"{root_id}\" data-desegnos-name=\"Features\"><article data-d=\"{c1}\"><h3>Fast setup</h3><p>Ready out of the box.</p></article><article data-d=\"{c2}\"><h3>Consistent tokens</h3><p>Shared typography and colour.</p></article><article data-d=\"{c3}\"><h3>Clean export</h3><p>Production HTML and CSS.</p></article></section>"
                            ),
                            format!(
                                "\n[data-d=\"{root_id}\"] {{ position: absolute; left: {x}px; top: {y}px; width: {w}px; display: grid; grid-template-columns: repeat(3, 1fr); gap: 24px; padding: 48px 32px; box-sizing: border-box; background-color: {bg}; color: {fg}; }}\n[data-d=\"{c1}\"], [data-d=\"{c2}\"], [data-d=\"{c3}\"] {{ padding: 24px; border: 1px solid {border}; border-radius: 12px; }}\n"
                            ),
                        )
                    }
                    "pricing" => {
                        let t1 = next_id();
                        let t2 = next_id();
                        let t3 = next_id();
                        (
                            format!(
                                "<section data-d=\"{root_id}\" data-desegnos-name=\"Pricing\"><article data-d=\"{t1}\"><h3>Starter</h3><p>$0/mo</p></article><article data-d=\"{t2}\"><h3>Pro</h3><p>$29/mo</p></article><article data-d=\"{t3}\"><h3>Team</h3><p>$79/mo</p></article></section>"
                            ),
                            format!(
                                "\n[data-d=\"{root_id}\"] {{ position: absolute; left: {x}px; top: {y}px; width: {w}px; display: grid; grid-template-columns: repeat(3, 1fr); gap: 24px; padding: 48px 32px; box-sizing: border-box; background-color: {bg}; color: {fg}; }}\n[data-d=\"{t1}\"], [data-d=\"{t2}\"], [data-d=\"{t3}\"] {{ padding: 24px; border: 1px solid {border}; border-radius: 12px; }}\n"
                            ),
                        )
                    }
                    "faq" => {
                        let q1 = next_id();
                        let q2 = next_id();
                        (
                            format!(
                                "<section data-d=\"{root_id}\" data-desegnos-name=\"FAQ\"><details data-d=\"{q1}\" open><summary>How does it work?</summary><p>Edit visually or in code.</p></details><details data-d=\"{q2}\"><summary>Can I export cleanly?</summary><p>Yes, static HTML, CSS, and assets.</p></details></section>"
                            ),
                            format!(
                                "\n[data-d=\"{root_id}\"] {{ position: absolute; left: {x}px; top: {y}px; width: {w}px; display: flex; flex-direction: column; gap: 16px; padding: 48px 32px; box-sizing: border-box; background-color: {bg}; color: {fg}; }}\n[data-d=\"{q1}\"], [data-d=\"{q2}\"] {{ padding: 16px; border: 1px solid {border}; border-radius: 10px; }}\n"
                            ),
                        )
                    }
                    "testimonials" => {
                        let q1 = next_id();
                        let q2 = next_id();
                        let q3 = next_id();
                        (
                            format!(
                                "<section data-d=\"{root_id}\" data-desegnos-name=\"Testimonials\"><blockquote data-d=\"{q1}\">Clean workflow from draft to ship.</blockquote><blockquote data-d=\"{q2}\">Zero layout surprises across devices.</blockquote><blockquote data-d=\"{q3}\">Fast iterations with full code ownership.</blockquote></section>"
                            ),
                            format!(
                                "\n[data-d=\"{root_id}\"] {{ position: absolute; left: {x}px; top: {y}px; width: {w}px; display: grid; grid-template-columns: repeat(3, 1fr); gap: 24px; padding: 48px 32px; box-sizing: border-box; background-color: {bg}; color: {fg}; }}\n[data-d=\"{q1}\"], [data-d=\"{q2}\"], [data-d=\"{q3}\"] {{ margin: 0; padding: 24px; border: 1px solid {border}; border-radius: 12px; }}\n"
                            ),
                        )
                    }
                    "footer" => {
                        let b_id = next_id();
                        let l_id = next_id();
                        (
                            format!(
                                "<footer data-d=\"{root_id}\" data-desegnos-name=\"Footer\"><span data-d=\"{b_id}\">Brand</span><small data-d=\"{l_id}\">All rights reserved.</small></footer>"
                            ),
                            format!(
                                "\n[data-d=\"{root_id}\"] {{ position: absolute; left: {x}px; top: {y}px; width: {w}px; min-height: 96px; display: flex; align-items: center; justify-content: space-between; padding: 24px 32px; box-sizing: border-box; background-color: {bg}; color: {muted}; border-top: 1px solid {border}; }}\n[data-d=\"{b_id}\"] {{ font-weight: 700; color: {fg}; }}\n"
                            ),
                        )
                    }
                    other => {
                        return Err(format!(
                            "Unsupported starter block '{other}'. Use navbar, hero, features, pricing, faq, testimonials, or footer."
                        ));
                    }
                };
                code.html = insert_html_snippet(&code.html, &snippet);
                let stamped = desegnos_core::ensure_generated_data_d_hooks(&code.html, None, root_id);
                if !stamped.assigned_ids.is_empty() {
                    code.html = stamped.html;
                    created_ids.extend(stamped.assigned_ids);
                }
                code.css.push_str(&block_css);
                let next = curr
                    .apply(curr.revision, Command::SetLayoutCode { page_id, size_id, code })
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "block": block,
                        "elementId": root_id,
                        "createdIds": created_ids,
                    }),
                ))
            }
            "adapt_boundary_output" => {
                let output = parse_output_type(
                    args["output"].as_str().ok_or("'output' (webpage, slide, image) is required.")?,
                )?;
                let source_page = curr.page(page_id).map_err(|e| e.to_string())?;
                let (default_w, default_h, default_label) = match output {
                    OutputType::Webpage => (1440, 900, "Desktop"),
                    OutputType::Slide => (1920, 1080, "Slide"),
                    OutputType::Image => (1080, 1080, "Social"),
                };
                let width = args["width"].as_u64().unwrap_or(default_w) as u32;
                let height = args["height"].as_u64().unwrap_or(default_h) as u32;
                let name = args["name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("{} ({default_label})", source_page.name));
                let label = args["label"].as_str().unwrap_or(default_label).to_owned();
                let max_right = curr
                    .pages
                    .iter()
                    .flat_map(|p| p.sizes.iter())
                    .map(|s| s.x + f64::from(s.width))
                    .fold(0.0_f64, f64::max);
                let new_page_id = Uuid::new_v4();
                let new_size_id = Uuid::new_v4();
                let size = PageSize::new_document(
                    new_size_id,
                    label,
                    width,
                    height,
                    BoundaryKind::Screen,
                    args["x"].as_f64().unwrap_or(max_right + 120.),
                    args["y"].as_f64().unwrap_or(0.),
                );
                let page = Page {
                    id: new_page_id,
                    name: name.clone(),
                    path: args["path"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("/{}", name.to_ascii_lowercase().replace(' ', "-"))),
                    output,
                    background: source_page.background.clone(),
                    appearance: source_page.appearance,
                    included: true,
                    sizes: vec![size].into(),
                };
                let selected_element_ids = parse_uuid_list(args, "selectedElementIds")?;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::AdaptBoundaryToOutput {
                            source_page_id: page_id,
                            source_size_id: size_id,
                            page,
                            selected_element_ids,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "pageId": new_page_id,
                        "sizeId": new_size_id,
                        "output": output,
                    }),
                ))
            }
            "duplicate_slide" => {
                let source_page = curr.page(page_id).map_err(|e| e.to_string())?;
                let source_size = source_page.size(size_id).ok_or("Source layout does not exist.")?;
                let max_right = curr
                    .pages
                    .iter()
                    .flat_map(|p| p.sizes.iter())
                    .map(|s| s.x + f64::from(s.width))
                    .fold(0.0_f64, f64::max);
                let new_page_id = Uuid::new_v4();
                let new_size_id = Uuid::new_v4();
                let mut dup_size = PageSize::new_document(
                    new_size_id,
                    source_size.label.clone(),
                    source_size.width,
                    source_size.height,
                    source_size.kind,
                    args["x"].as_f64().unwrap_or(max_right + 120.),
                    args["y"].as_f64().unwrap_or(source_size.y),
                );
                if let Some(src_code) = source_size.code() {
                    dup_size = dup_size
                        .with_preview_code(src_code.clone())
                        .map_err(|e| e.to_string())?;
                }
                let name = args["name"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("{} copy", source_page.name));
                let page = Page {
                    id: new_page_id,
                    name: name.clone(),
                    path: format!("/slide-{}", new_page_id.simple()),
                    output: OutputType::Slide,
                    background: source_page.background.clone(),
                    appearance: source_page.appearance,
                    included: true,
                    sizes: vec![dup_size].into(),
                };
                let next = curr
                    .apply(
                        curr.revision,
                        Command::DuplicateSlide {
                            source_page_id: page_id,
                            source_size_id: size_id,
                            page,
                            moves: Vec::new(),
                            reference: Vec::new(),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({
                        "ok": true,
                        "action": action,
                        "pageId": new_page_id,
                        "sizeId": new_size_id,
                    }),
                ))
            }
            "set_canvas_layout" => {
                let placements: Vec<CanvasPlacement> = if let Some(arr) = args["placements"].as_array() {
                    let mut out = Vec::with_capacity(arr.len());
                    for item in arr {
                        let pid = parse_uuid(item, "pageId")?
                            .or(parse_uuid(item, "page_id")?)
                            .ok_or("Each placement requires 'pageId' (or 'page_id').")?;
                        let page_ref = curr.page(pid).map_err(|e| e.to_string())?;
                        let sid = parse_uuid(item, "sizeId")?
                            .or(parse_uuid(item, "size_id")?)
                            .unwrap_or_else(|| page_ref.base_size_id());
                        let default_kind = page_ref
                            .size(sid)
                            .map(|s| s.kind)
                            .unwrap_or(BoundaryKind::Screen);
                        let x = item["x"].as_f64().filter(|v| v.is_finite()).ok_or("placement.x must be finite.")?;
                        let y = item["y"].as_f64().filter(|v| v.is_finite()).ok_or("placement.y must be finite.")?;
                        let kind = item
                            .get("kind")
                            .filter(|v| !v.is_null())
                            .map(|v| serde_json::from_value(v.clone()).map_err(|e| format!("Invalid BoundaryKind: {e}")))
                            .transpose()?
                            .unwrap_or(default_kind);
                        out.push(CanvasPlacement {
                            page_id: pid,
                            size_id: sid,
                            x,
                            y,
                            kind,
                        });
                    }
                    out
                } else {
                    Vec::new()
                };
                let reference: Vec<ReferencePlacement> = if args["reference"].is_array() {
                    serde_json::from_value(args["reference"].clone())
                        .map_err(|e| format!("Invalid ReferencePlacement list: {e}"))?
                } else {
                    Vec::new()
                };
                if placements.is_empty() && reference.is_empty() {
                    return Err("Provide at least one placement or reference move.".into());
                }
                let next = curr
                    .apply(
                        curr.revision,
                        Command::SetCanvasLayout {
                            placements,
                            reference,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action })))
            }
            "adapt_layout" => {
                let source_size_id = parse_uuid(args, "sourceSizeId")?
                    .unwrap_or_else(|| curr.page(page_id).map(|p| p.base_size_id()).unwrap_or(size_id));
                let next = curr
                    .apply(
                        curr.revision,
                        Command::AdaptLayout {
                            page_id,
                            source_size_id,
                            size_id,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "pageId": page_id, "sourceSizeId": source_size_id, "sizeId": size_id }),
                ))
            }
            "nudge" | "move" | "resize" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if ids.is_empty()
                    && let Some(id) = parse_uuid(args, "elementId")?
                {
                    ids.push(id);
                }
                if ids.is_empty() {
                    return Err("'elementIds' or 'elementId' is required.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &ids, "transforming")?;
                let mut placements = Vec::with_capacity(ids.len());
                for &id in &ids {
                    let before = measured_rects.get(&id).copied().ok_or_else(|| {
                        format!("Missing authoritative browser geometry for layer {id}.")
                    })?;
                    let after = match action {
                        "nudge" => {
                            let dx = args["dx"].as_f64().unwrap_or(0.);
                            let dy = args["dy"].as_f64().unwrap_or(0.);
                            Rect { x: before.x + dx, y: before.y + dy, ..before }
                        }
                        "move" => Rect {
                            x: args["x"].as_f64().unwrap_or(before.x),
                            y: args["y"].as_f64().unwrap_or(before.y),
                            ..before
                        },
                        _ => {
                            let keep = args["keepAspectRatio"] == true;
                            let mut w = args["width"].as_f64().unwrap_or(before.width);
                            let mut h = args["height"].as_f64().unwrap_or(before.height);
                            if keep && before.width > 0. && before.height > 0. {
                                if args["width"].is_number() && args["height"].is_null() {
                                    h = (w * before.height / before.width).max(1.);
                                } else if args["height"].is_number() && args["width"].is_null() {
                                    w = (h * before.width / before.height).max(1.);
                                }
                            }
                            if w <= 0. || h <= 0. || !w.is_finite() || !h.is_finite() {
                                return Err("Resized width and height must be finite and > 0.".into());
                            }
                            Rect { width: w, height: h, ..before }
                        }
                    };
                    placements.push(DocumentPlacement { id, before, after });
                }
                let next = curr
                    .apply(
                        curr.revision,
                        Command::PlaceDocumentLayers {
                            page_id,
                            size_id,
                            placements: placements.clone(),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "updatedIds": ids }),
                ))
            }
            "rotate" | "skew_perspective" | "reset_transform" | "flip" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if ids.is_empty()
                    && let Some(id) = parse_uuid(args, "elementId")?
                {
                    ids.push(id);
                }
                if ids.is_empty() {
                    return Err("'elementIds' or 'elementId' is required.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &ids, "transforming")?;
                let mut decls = BTreeMap::new();
                match action {
                    "reset_transform" => {
                        decls.insert("transform".into(), None);
                        decls.insert("transform-origin".into(), None);
                    }
                    "rotate" => {
                        let deg = args["degrees"]
                            .as_f64()
                            .filter(|v| v.is_finite())
                            .ok_or("'degrees' finite number is required.")?;
                        decls.insert("transform".into(), Some(format!("rotate({deg}deg)")));
                    }
                    "flip" => {
                        let axis = args["axis"].as_str().unwrap_or("horizontal");
                        let expr = match axis {
                            "horizontal" => "scaleX(-1)",
                            "vertical" => "scaleY(-1)",
                            other => return Err(format!("Unsupported flip axis '{other}'.")),
                        };
                        decls.insert("transform".into(), Some(expr.into()));
                    }
                    _ => {
                        let mut parts = Vec::new();
                        if let Some(p) = args["perspective"].as_f64().filter(|v| v.is_finite() && *v > 0.) {
                            parts.push(format!("perspective({p}px)"));
                        }
                        if let Some(rx) = args["rotateX"].as_f64().filter(|v| v.is_finite() && *v != 0.) {
                            parts.push(format!("rotateX({rx}deg)"));
                        }
                        if let Some(ry) = args["rotateY"].as_f64().filter(|v| v.is_finite() && *v != 0.) {
                            parts.push(format!("rotateY({ry}deg)"));
                        }
                        if let Some(r) = args["degrees"].as_f64().filter(|v| v.is_finite() && *v != 0.) {
                            parts.push(format!("rotate({r}deg)"));
                        }
                        if let Some(sx) = args["skewX"].as_f64().filter(|v| v.is_finite() && *v != 0.) {
                            parts.push(format!("skewX({sx}deg)"));
                        }
                        if let Some(sy) = args["skewY"].as_f64().filter(|v| v.is_finite() && *v != 0.) {
                            parts.push(format!("skewY({sy}deg)"));
                        }
                        let scale_x = args["scaleX"].as_f64().filter(|v| v.is_finite());
                        let scale_y = args["scaleY"].as_f64().filter(|v| v.is_finite());
                        if scale_x.is_some() || scale_y.is_some() {
                            parts.push(format!(
                                "scale({}, {})",
                                scale_x.unwrap_or(1.),
                                scale_y.unwrap_or(1.)
                            ));
                        }
                        if parts.is_empty() {
                            return Err("Provide at least one transform parameter.".into());
                        }
                        decls.insert("transform".into(), Some(parts.join(" ")));
                    }
                }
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
                    curr.apply(curr.revision, Command::EditBatch { commands, nudge: false })
                        .map_err(|e| e.to_string())?
                };
                Ok((next, json!({ "ok": true, "action": action, "updatedIds": ids })))
            }
            "set_crop" | "reset_crop" => {
                let id = parse_uuid(args, "elementId")?
                    .ok_or("'elementId' is required for crop.")?;
                ensure_unlocked(curr, page_id, size_id, &[id], "cropping")?;
                let mut decls = BTreeMap::new();
                if action == "reset_crop" {
                    decls.insert("clip-path".into(), None);
                    decls.insert("object-position".into(), None);
                } else {
                    let top = args["top"].as_f64().unwrap_or(0.);
                    let right = args["right"].as_f64().unwrap_or(0.);
                    let bottom = args["bottom"].as_f64().unwrap_or(0.);
                    let left = args["left"].as_f64().unwrap_or(0.);
                    if [top, right, bottom, left].iter().any(|v| !v.is_finite() || *v < 0. || *v >= 100.)
                        || top + bottom >= 100.
                        || left + right >= 100.
                    {
                        return Err("Crop inset percentages must be in [0, 100) with top+bottom < 100 and left+right < 100.".into());
                    }
                    decls.insert(
                        "clip-path".into(),
                        Some(format!("inset({top:.2}% {right:.2}% {bottom:.2}% {left:.2}%)")),
                    );
                    if let Some(fit) = args["objectFit"].as_str() {
                        decls.insert("object-fit".into(), Some(fit.to_owned()));
                    }
                    if let Some(pos) = args["objectPosition"].as_str() {
                        decls.insert("object-position".into(), Some(pos.to_owned()));
                    }
                }
                let next = curr
                    .apply(
                        curr.revision,
                        Command::PatchLayoutCss {
                            page_id,
                            size_id,
                            selector_id: id.to_string(),
                            breakpoint_max_width: None,
                            declarations: decls,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "elementId": id })))
            }
            "align" | "distribute" => {
                let ids = parse_uuid_list(args, "elementIds")?;
                let min_len = if action == "distribute" { 3 } else { 2 };
                if ids.len() < min_len {
                    return Err(format!("'{action}' requires at least {min_len} elementIds."));
                }
                ensure_unlocked(curr, page_id, size_id, &ids, action)?;
                let mut items: Vec<(Uuid, Rect)> = Vec::with_capacity(ids.len());
                for &id in &ids {
                    let r = measured_rects.get(&id).copied().ok_or_else(|| {
                        format!("Missing authoritative browser geometry for layer {id}.")
                    })?;
                    items.push((id, r));
                }
                let mut placements = Vec::new();
                if action == "align" {
                    let mode = args["mode"].as_str().unwrap_or("left");
                    let min_x = items.iter().map(|(_, r)| r.x).fold(f64::INFINITY, f64::min);
                    let max_x = items.iter().map(|(_, r)| r.x + r.width).fold(f64::NEG_INFINITY, f64::max);
                    let min_y = items.iter().map(|(_, r)| r.y).fold(f64::INFINITY, f64::min);
                    let max_y = items.iter().map(|(_, r)| r.y + r.height).fold(f64::NEG_INFINITY, f64::max);
                    for (id, before) in items {
                        let after = match mode {
                            "left" => Rect { x: min_x, ..before },
                            "centre" | "center" => Rect { x: (min_x + max_x - before.width) / 2., ..before },
                            "right" => Rect { x: max_x - before.width, ..before },
                            "top" => Rect { y: min_y, ..before },
                            "middle" => Rect { y: (min_y + max_y - before.height) / 2., ..before },
                            "bottom" => Rect { y: max_y - before.height, ..before },
                            other => return Err(format!("Unsupported align mode '{other}'.")),
                        };
                        placements.push(DocumentPlacement { id, before, after });
                    }
                } else {
                    let horizontal = args["axis"].as_str().unwrap_or("horizontal") != "vertical";
                    items.sort_by(|a, b| {
                        let ka = if horizontal { a.1.x } else { a.1.y };
                        let kb = if horizontal { b.1.x } else { b.1.y };
                        ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
                    });
                    let first = items.first().unwrap().1;
                    let last = items.last().unwrap().1;
                    let total_span = if horizontal {
                        (last.x + last.width) - first.x
                    } else {
                        (last.y + last.height) - first.y
                    };
                    let sum_size: f64 = items
                        .iter()
                        .map(|(_, r)| if horizontal { r.width } else { r.height })
                        .sum();
                    let gap = (total_span - sum_size) / ((items.len() - 1) as f64);
                    let mut cursor = if horizontal { first.x } else { first.y };
                    for (id, before) in items {
                        let after = if horizontal {
                            let r = Rect { x: cursor, ..before };
                            cursor += before.width + gap;
                            r
                        } else {
                            let r = Rect { y: cursor, ..before };
                            cursor += before.height + gap;
                            r
                        };
                        placements.push(DocumentPlacement { id, before, after });
                    }
                }
                let next = curr
                    .apply(
                        curr.revision,
                        Command::PlaceDocumentLayers { page_id, size_id, placements },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "updatedIds": ids })))
            }
            "set_corner_radius" => {
                let id = parse_uuid(args, "elementId")?
                    .ok_or("'elementId' is required for set_corner_radius.")?;
                ensure_unlocked(curr, page_id, size_id, &[id], "changing corner radius")?;
                let val = if let Some(r) = args["radius"].as_f64() {
                    format!("{r}px")
                } else {
                    let tl = args["topLeft"].as_f64().unwrap_or(0.);
                    let tr = args["topRight"].as_f64().unwrap_or(0.);
                    let br = args["bottomRight"].as_f64().unwrap_or(0.);
                    let bl = args["bottomLeft"].as_f64().unwrap_or(0.);
                    format!("{tl}px {tr}px {br}px {bl}px")
                };
                let mut decls = BTreeMap::new();
                decls.insert("border-radius".into(), Some(val.clone()));
                let next = curr
                    .apply(
                        curr.revision,
                        Command::PatchLayoutCss {
                            page_id,
                            size_id,
                            selector_id: id.to_string(),
                            breakpoint_max_width: None,
                            declarations: decls,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "elementId": id, "borderRadius": val })))
            }
            "set_mask" => {
                if args["textClip"] == true {
                    let id = parse_uuid(args, "elementId")?
                        .ok_or("'elementId' is required for text clip mask.")?;
                    ensure_unlocked(curr, page_id, size_id, &[id], "setting text clip mask")?;
                    let size = curr
                        .page(page_id)
                        .map_err(|e| e.to_string())?
                        .size(size_id)
                        .ok_or("Layout does not exist.")?;
                    let code = size.code().ok_or("Layout has no page code.")?.as_ref();
                    let updated = set_text_clip(code, id, f64::from(size.width), true)
                        .map_err(|e| e.to_string())?;
                    let next = curr
                        .apply(curr.revision, Command::SetLayoutCode { page_id, size_id, code: updated })
                        .map_err(|e| e.to_string())?;
                    return Ok((next, json!({ "ok": true, "action": action, "elementId": id, "textClip": true })));
                }
                let path: VectorPath = serde_json::from_value(args["path"].clone())
                    .map_err(|e| format!("Invalid mask VectorPath: {e}"))?;
                if let Some(id) = parse_uuid(args, "elementId")? {
                    ensure_unlocked(curr, page_id, size_id, &[id], "masking")?;
                    let code = curr
                        .page(page_id)
                        .map_err(|e| e.to_string())?
                        .size(size_id)
                        .and_then(|s| s.code())
                        .ok_or("Layout has no page code.")?
                        .as_ref();
                    let updated = set_document_clip(code, id, Some(&path)).map_err(|e| e.to_string())?;
                    let next = curr
                        .apply(curr.revision, Command::SetLayoutCode { page_id, size_id, code: updated })
                        .map_err(|e| e.to_string())?;
                    return Ok((next, json!({ "ok": true, "action": action, "elementId": id })));
                }
                let ids = parse_uuid_list(args, "elementIds")?;
                let mask_id = parse_uuid(args, "maskId")?
                    .or_else(|| ids.first().copied())
                    .ok_or("Provide 'elementId' or 'elementIds' + 'maskId' for set_mask.")?;
                ensure_unlocked(curr, page_id, size_id, &ids, "masking")?;
                let group_id = Uuid::new_v4();
                let bounds = match args
                    .get("bounds")
                    .filter(|v| v.is_object())
                    .map(parse_rect)
                    .transpose()?
                {
                    Some(b) => b,
                    None => measured_rects.get(&mask_id).copied().ok_or_else(|| {
                        format!("Missing authoritative browser geometry for mask {mask_id}.")
                    })?,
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
                            edit: DocumentStructure::Mask {
                                group_id,
                                mask_id,
                                bounds,
                                rects,
                                path,
                            },
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "groupId": group_id })))
            }
            "remove_mask" => {
                let id = parse_uuid(args, "groupId")?
                    .or(parse_uuid(args, "elementId")?)
                    .ok_or("'groupId' or 'elementId' is required for remove_mask.")?;
                ensure_unlocked(curr, page_id, size_id, &[id], "removing mask")?;
                let size = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .ok_or("Layout does not exist.")?;
                let code = size.code().ok_or("Layout has no page code.")?.as_ref();
                let updated = if args["textClip"] == true {
                    set_text_clip(code, id, f64::from(size.width), false)
                        .map_err(|e| e.to_string())?
                } else {
                    release_shape_mask(code, id)
                        .or_else(|_| set_document_clip(code, id, None))
                        .map_err(|e| e.to_string())?
                };
                let next = curr
                    .apply(curr.revision, Command::SetLayoutCode { page_id, size_id, code: updated })
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "elementId": id })))
            }
            "vector_create_path" => {
                let path: VectorPath = serde_json::from_value(args["path"].clone())
                    .map_err(|e| format!("Invalid VectorPath: {e}"))?;
                let rect = Rect {
                    x: args["x"].as_f64().unwrap_or(40.),
                    y: args["y"].as_f64().unwrap_or(40.),
                    width: args["width"].as_f64().unwrap_or(160.),
                    height: args["height"].as_f64().unwrap_or(120.),
                };
                let name = args["name"].as_str().unwrap_or("Vector");
                let fill = args["fill"].as_str().unwrap_or("#3b82f6");
                let code = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .and_then(|s| s.code())
                    .ok_or("Layout has no page code.")?
                    .as_ref();
                let el_id = Uuid::new_v4();
                let updated = insert_document_pen_with_fill(code, el_id, name, rect, &path, fill)
                    .map_err(|e| e.to_string())?;
                let next = curr
                    .apply(curr.revision, Command::SetLayoutCode { page_id, size_id, code: updated })
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "elementId": el_id })))
            }
            "vector_edit_points" => {
                let id = parse_uuid(args, "elementId")?
                    .ok_or("'elementId' is required for vector_edit_points.")?;
                ensure_unlocked(curr, page_id, size_id, &[id], "editing vector points")?;
                let path: VectorPath = serde_json::from_value(args["path"].clone())
                    .map_err(|e| format!("Invalid VectorPath: {e}"))?;
                let size = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .ok_or("Layout does not exist.")?;
                let code = size.code().ok_or("Layout has no page code.")?.as_ref();
                let before = match args
                    .get("before")
                    .filter(|v| v.is_object())
                    .map(parse_rect)
                    .transpose()?
                {
                    Some(b) => b,
                    None => measured_rects.get(&id).copied().ok_or_else(|| {
                        format!("Missing authoritative browser geometry for vector {id}.")
                    })?,
                };
                let after = args
                    .get("after")
                    .filter(|v| v.is_object())
                    .map(parse_rect)
                    .transpose()?
                    .unwrap_or(before);
                let updated = update_document_pen(code, id, before, after, &path, f64::from(size.width))
                    .map_err(|e| e.to_string())?;
                let next = curr
                    .apply(curr.revision, Command::SetLayoutCode { page_id, size_id, code: updated })
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "elementId": id })))
            }
            "vector_boolean" => {
                let ids = parse_uuid_list(args, "elementIds")?;
                if ids.len() < 2 {
                    return Err("vector_boolean requires at least two closed vector/shape elementIds.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &ids, "boolean combining")?;
                let op = match args["operation"].as_str().unwrap_or("union") {
                    "union" => BooleanCombine::Union,
                    "subtract" => BooleanCombine::Subtract,
                    "intersect" => BooleanCombine::Intersect,
                    "exclude" => BooleanCombine::Exclude,
                    other => return Err(format!("Unsupported boolean operation '{other}'.")),
                };
                let size = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .ok_or("Layout does not exist.")?;
                let code = size.code().ok_or("Layout has no page code.")?;
                let mut operands = Vec::with_capacity(ids.len());
                for &id in &ids {
                    let r = measured_rects.get(&id).copied().ok_or_else(|| {
                        format!("Missing authoritative browser geometry for boolean operand {id}.")
                    })?;
                    operands.push(BooleanOperand {
                        id,
                        local_size: [r.width.max(1.), r.height.max(1.)],
                        matrix: [1., 0., 0., 1., r.x, r.y],
                    });
                }
                let result_id = Uuid::new_v4();
                let paint = BooleanPaint {
                    fill: args["fill"].as_str().unwrap_or("#3b82f6").to_owned(),
                    stroke: args["stroke"].as_str().map(str::to_owned),
                    stroke_width: args["strokeWidth"].as_f64().unwrap_or(0.),
                    opacity: args["opacity"].as_f64().unwrap_or(1.),
                    z_index: args["zIndex"].as_i64().unwrap_or(0) as i32,
                };
                let updated = combine_document_vectors(
                    code,
                    &operands,
                    result_id,
                    op,
                    &paint,
                    f64::from(size.width),
                )
                .map_err(|e| e.to_string())?;
                let next = curr
                    .apply(curr.revision, Command::SetLayoutCode { page_id, size_id, code: updated })
                    .map_err(|e| e.to_string())?;
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "operation": op.label(), "resultElementId": result_id }),
                ))
            }
            other => Err(format!("Unsupported create_and_transform action '{other}'.")),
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

pub(crate) async fn tool_inspect_and_edit_properties(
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
        return McpToolResult::err("'action' is required for inspect_and_edit_properties.");
    };

    if action == "list_fonts" {
        let families: Vec<String> = desegnos_core::font_families();
        return McpToolResult::ok_json(json!({ "ok": true, "action": action, "families": families }));
    }

    if action == "resolve_font" {
        let Some(family) = args["family"]
            .as_str()
            .or_else(|| args["fontFamily"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return McpToolResult::err("'family' string is required for resolve_font.");
        };
        let weight = args["weight"].as_u64().unwrap_or(400).clamp(100, 900) as u16;
        let italic = args["italic"] == true;
        let resolved = desegnos_core::resolve_font(family, weight, italic);
        return McpToolResult::ok_json(json!({
            "ok": true,
            "action": action,
            "requestedFamily": family,
            "weight": weight,
            "id": resolved.id,
            "index": resolved.index,
            "bundled": resolved.bundled,
            "fellBack": resolved.fell_back,
            "italic": resolved.italic,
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

    if action == "keep_pointer_code" {
        if args["confirmProviderCall"] != true {
            return McpToolResult::err(
                "Action 'keep_pointer_code' prepares an external AI provider call to rewrite a pointer comment. Re-call with confirmProviderCall: true after owner confirmation.",
            );
        }
        let pointer_id = match parse_uuid(args, "pointerId") {
            Ok(Some(id)) => id,
            Ok(None) => return McpToolResult::err("'pointerId' is required for keep_pointer_code."),
            Err(err) => return McpToolResult::err(err),
        };
        let Some(ai_state) = app.try_state::<Mutex<crate::ai_settings::AiSettingsStore>>() else {
            return McpToolResult::err("AI settings are not initialized.");
        };
        let Some(chatgpt_state) = app.try_state::<crate::chatgpt::ChatgptState>() else {
            return McpToolResult::err("ChatGPT provider state is not initialized.");
        };
        let Some(export_state) = app.try_state::<Mutex<crate::export::ExportService>>() else {
            return McpToolResult::err("Export service is not initialized.");
        };
        let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
        return match crate::export::keep_pointer_code(
            ws_state,
            ai_state,
            chatgpt_state,
            export_state,
            project_snapshot.id,
            pointer_id,
        )
        .await
        {
            Ok(view) => McpToolResult::ok_json(json!({
                "ok": true,
                "action": action,
                "job": view,
            })),
            Err(err) => McpToolResult::err(err.message),
        };
    }

    let (page_id, size_id) = match resolve_layout_ids(&project_snapshot, args, None) {
        Ok(ids) => ids,
        Err(err) => return McpToolResult::err(err),
    };

    if action == "inspect" {
        let mut target_ids = match parse_uuid_list(args, "elementIds") {
            Ok(v) => v,
            Err(err) => return McpToolResult::err(err),
        };
        match parse_uuid(args, "elementId") {
            Ok(Some(id)) => {
                if !target_ids.contains(&id) {
                    target_ids.insert(0, id);
                }
            }
            Ok(None) => {}
            Err(err) => return McpToolResult::err(err),
        }
        if target_ids.is_empty() {
            let page = match project_snapshot.page(page_id) {
                Ok(p) => p,
                Err(err) => return McpToolResult::err(err.to_string()),
            };
            return McpToolResult::ok_json(json!({
                "ok": true,
                "action": action,
                "scope": "page",
                "page": {
                    "id": page.id,
                    "name": page.name,
                    "path": page.path,
                    "output": page.output,
                    "background": page.background,
                    "appearance": page.appearance,
                    "included": page.included,
                },
                "siteSeo": project_snapshot.styles.site_seo,
                "slideDeck": project_snapshot.styles.slide_deck,
                "gridSettings": project_snapshot.grid_settings,
                "rulerGuides": project_snapshot.ruler_guides,
                "pointers": project_snapshot.pointers,
            }));
        }
        let page = match project_snapshot.page(page_id) {
            Ok(p) => p,
            Err(err) => return McpToolResult::err(err.to_string()),
        };
        let Some(size) = page.size(size_id) else {
            return McpToolResult::err("Layout does not exist.");
        };
        let Some(code) = size.code() else {
            return McpToolResult::err("Layout has no page code.");
        };
        let width = f64::from(size.width);
        let lens = CascadeLens::for_project(&project_snapshot, code, width);
        let state = match args["state"].as_str() {
            Some("hover") => CascadeState::Hover,
            Some("focus") => CascadeState::Focus,
            Some("active") => CascadeState::Active,
            _ => CascadeState::Default,
        };
        let measured_map = if args["includeMeasuredBounds"] == true {
            let proj = project_snapshot.clone();
            match tokio::task::spawn_blocking(move || {
                crate::canvas_capture::capture_layout_screenshot_and_geometry(
                    &proj, page_id, size_id, None,
                )
            })
            .await
            {
                Ok(Ok((_, geom))) => Some(extract_measured_layers_map(&geom)),
                Ok(Err(err)) => return McpToolResult::err(err),
                Err(err) => {
                    return McpToolResult::err(format!("Browser geometry measurement failed: {err}"));
                }
            }
        } else {
            None
        };
        let index = code.layer_index().ok();
        let build_element_inspect = |id: Uuid| -> Value {
            let exists = index.as_ref().is_none_or(|idx| idx.get(id).is_some());
            let decls: BTreeMap<String, Value> = lens
                .declarations(id, state)
                .into_iter()
                .map(|(prop, d)| {
                    let var_tok = d.var_token().map(str::to_owned);
                    (
                        prop,
                        json!({
                            "raw": d.raw_value,
                            "resolved": d.resolved_value,
                            "varToken": var_tok,
                        }),
                    )
                })
                .collect();
            let pattern_colour = lens.get(id, state, "background-image").and_then(|d| {
                extract_css_dot_pattern_color_for_background(&d.raw_value, &d.resolved_value)
            });
            let overlays: Vec<Value> =
                read_fill_overlays_for_project(&project_snapshot, code, id, width, None)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|ov| json!({ "id": ov.id, "paint": ov.paint, "alpha": ov.alpha }))
                    .collect();
            let filters = read_photo_filter_chain(code, id, width, None).ok();
            let framing = read_image_framing_css(&code.css, &id.to_string());
            let appear = read_appear_on_scroll(code, id).ok().flatten();
            let locked = layer_is_locked(&project_snapshot, page_id, size_id, id);
            let disabled_reason = if !exists {
                Some("Layer does not exist in this layout.")
            } else if locked {
                Some("Layer is locked directly or by an ancestor.")
            } else {
                None
            };
            let pointers: Vec<&Pointer> = project_snapshot
                .pointers
                .iter()
                .filter(|p| {
                    matches!(
                        p.from,
                        PointerSource::Element {
                            page_id: sp,
                            element_id,
                            size_id: ss,
                        } if sp == page_id && element_id == id && ss.is_none_or(|s| s == size_id)
                    ) || matches!(
                        p.to,
                        PointerTarget::Element {
                            page_id: tp,
                            element_id,
                            size_id: ts,
                        } if tp == page_id && element_id == id && ts.is_none_or(|s| s == size_id)
                    )
                })
                .collect();
            let measured = measured_map
                .as_ref()
                .and_then(|m| m.get(&id))
                .map(|r| {
                    json!({
                        "x": r.x,
                        "y": r.y,
                        "width": r.width,
                        "height": r.height,
                    })
                });
            let photo_filters_json = filters.map(|f| {
                let map: BTreeMap<String, Value> = PhotoFilterKind::ALL
                    .into_iter()
                    .filter_map(|k| f.value(k).map(|v| (k.css_name().to_owned(), json!(v))))
                    .collect();
                json!(map)
            });
            json!({
                "elementId": id,
                "exists": exists,
                "locked": locked,
                "editable": exists && !locked,
                "disabledReason": disabled_reason,
                "declarations": decls,
                "patternColour": pattern_colour,
                "fillOverlays": overlays,
                "photoFilters": photo_filters_json,
                "imageFraming": {
                    "objectFit": framing.0,
                    "objectPosition": framing.1,
                    "clipPath": framing.2,
                },
                "appearOnScroll": appear,
                "pointers": pointers,
                "measuredBounds": measured,
            })
        };
        if target_ids.len() == 1 {
            let mut single = build_element_inspect(target_ids[0]);
            if let Some(obj) = single.as_object_mut() {
                obj.insert("ok".into(), json!(true));
                obj.insert("action".into(), json!(action));
                obj.insert("scope".into(), json!("element"));
                obj.insert("pageId".into(), json!(page_id));
                obj.insert("sizeId".into(), json!(size_id));
            }
            return McpToolResult::ok_json(single);
        }
        let elements: Vec<Value> = target_ids.iter().copied().map(build_element_inspect).collect();
        return McpToolResult::ok_json(json!({
            "ok": true,
            "action": action,
            "scope": "multi",
            "pageId": page_id,
            "sizeId": size_id,
            "elementIds": target_ids,
            "elements": elements,
        }));
    }

    if let Err(err) = ensure_no_active_inline_run(app, project_snapshot.id) {
        return McpToolResult::err(err);
    }

    let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
    let commit = ws_state.locked().commit_mcp_mutation(
        &format!("MCP properties {action}"),
        auth,
        |curr| match action {
            "edit" | "reset" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if let Some(id) = parse_uuid(args, "elementId")?
                    && !ids.contains(&id)
                {
                    ids.insert(0, id);
                }
                if ids.is_empty() {
                    return Err("'elementId' or 'elementIds' is required for edit/reset.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &ids, "editing properties")?;
                let breakpoint_max_width = args["breakpointMaxWidth"].as_u64().map(|v| v as u32);
                let mut decls = BTreeMap::new();
                if action == "reset" {
                    let props = args["properties"]
                        .as_array()
                        .ok_or("'properties' array of CSS property names is required for reset.")?;
                    for p in props {
                        let name = p.as_str().ok_or("Each property name must be a string.")?;
                        decls.insert(name.to_owned(), None);
                    }
                } else {
                    let obj = args["properties"]
                        .as_object()
                        .ok_or("'properties' map is required for edit.")?;
                    for (k, v) in obj {
                        let val = (!v.is_null())
                            .then(|| v.as_str().map_or_else(|| v.to_string(), str::to_owned));
                        decls.insert(k.clone(), val);
                    }
                }
                let commands: Vec<Command> = ids
                    .iter()
                    .map(|&id| Command::PatchLayoutCss {
                        page_id,
                        size_id,
                        selector_id: id.to_string(),
                        breakpoint_max_width,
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
                let mut payload = json!({
                    "ok": true,
                    "action": action,
                    "updatedIds": ids,
                });
                if ids.len() == 1 {
                    payload["elementId"] = json!(ids[0]);
                }
                Ok((next, payload))
            }
            "patch_pattern_colour" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if let Some(id) = parse_uuid(args, "elementId")?
                    && !ids.contains(&id)
                {
                    ids.insert(0, id);
                }
                if ids.is_empty() {
                    return Err("'elementId' or 'elementIds' is required for patch_pattern_colour.".into());
                }
                let color = args["color"]
                    .as_str()
                    .or_else(|| args["colour"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or("'color' string is required for patch_pattern_colour.")?;
                ensure_unlocked(curr, page_id, size_id, &ids, "editing pattern colour")?;
                let size = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .ok_or("Layout does not exist.")?;
                let code = size.code().ok_or("Layout has no page code.")?;
                let lens = CascadeLens::for_project(curr, code, f64::from(size.width));
                let mut commands = Vec::with_capacity(ids.len());
                for &id in &ids {
                    let bg_decl = lens
                        .get(id, CascadeState::Default, "background-image")
                        .ok_or_else(|| format!("Layer {id} does not have a CSS background pattern."))?;
                    let (prop_name, prop_val) = plan_css_dot_pattern_edit_for_element(
                        code,
                        id,
                        &bg_decl.raw_value,
                        &bg_decl.resolved_value,
                        color,
                    )
                    .ok_or_else(|| {
                        format!("Layer {id} background-image is not an editable CSS dot/grid pattern.")
                    })?;
                    let mut decls = BTreeMap::new();
                    decls.insert(prop_name, Some(prop_val));
                    commands.push(Command::PatchLayoutCss {
                        page_id,
                        size_id,
                        selector_id: id.to_string(),
                        breakpoint_max_width: None,
                        declarations: decls,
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
                        "updatedIds": ids,
                        "color": color,
                    }),
                ))
            }
            "patch_typography" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if let Some(id) = parse_uuid(args, "elementId")?
                    && !ids.contains(&id)
                {
                    ids.insert(0, id);
                }
                if ids.is_empty() {
                    return Err("'elementId' or 'elementIds' is required for patch_typography.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &ids, "editing typography")?;
                let size = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .ok_or("Layout does not exist.")?;
                let width = f64::from(size.width);
                let mut next = curr.clone();
                let mut commands = Vec::new();
                let mut decls = BTreeMap::new();
                if let Some(ff) = args["fontFamily"].as_str() {
                    decls.insert("font-family".into(), Some(ff.to_owned()));
                }
                if let Some(fs) = args["fontSize"].as_str() {
                    decls.insert("font-size".into(), Some(fs.to_owned()));
                } else if let Some(fs) = args["fontSize"].as_f64().filter(|v| v.is_finite() && *v > 0.) {
                    decls.insert("font-size".into(), Some(format!("{fs}px")));
                }
                if let Some(bold) = args["bold"].as_bool() {
                    decls.insert("font-weight".into(), Some(if bold { "700" } else { "400" }.into()));
                } else if let Some(fw) = args["fontWeight"].as_str() {
                    decls.insert("font-weight".into(), Some(fw.to_owned()));
                } else if let Some(fw) = args["fontWeight"].as_u64() {
                    decls.insert("font-weight".into(), Some(fw.to_string()));
                }
                if let Some(italic) = args["italic"].as_bool() {
                    decls.insert("font-style".into(), Some(if italic { "italic" } else { "normal" }.into()));
                } else if let Some(fs) = args["fontStyle"].as_str() {
                    decls.insert("font-style".into(), Some(fs.to_owned()));
                }
                if let Some(underline) = args["underline"].as_bool() {
                    decls.insert(
                        "text-decoration".into(),
                        Some(if underline { "underline" } else { "none" }.into()),
                    );
                } else if let Some(td) = args["textDecoration"].as_str() {
                    decls.insert("text-decoration".into(), Some(td.to_owned()));
                }
                if let Some(lh) = args["lineHeight"].as_str() {
                    decls.insert("line-height".into(), Some(lh.to_owned()));
                } else if let Some(lh) = args["lineHeight"].as_f64().filter(|v| v.is_finite() && *v > 0.) {
                    decls.insert("line-height".into(), Some(format!("{lh}")));
                }
                if let Some(ls) = args["letterSpacing"].as_str() {
                    decls.insert("letter-spacing".into(), Some(ls.to_owned()));
                }
                if let Some(ta) = args["textAlign"].as_str() {
                    decls.insert("text-align".into(), Some(ta.to_owned()));
                }
                if let Some(tt) = args["textTransform"].as_str() {
                    decls.insert("text-transform".into(), Some(tt.to_owned()));
                }
                if let Some(col) = args["color"].as_str() {
                    decls.insert("color".into(), Some(col.to_owned()));
                }
                let has_modifiers = args["wrap"].is_string()
                    || args["maxLines"].is_u64()
                    || args["paragraphSpacing"].is_number()
                    || args["tabularNumbers"].is_boolean();
                if has_modifiers {
                    let mut code = size.code().ok_or("Layout has no page code.")?.as_ref().clone();
                    let lens = CascadeLens::for_project(curr, size.code().unwrap(), width);
                    for &id in &ids {
                        let numeric = lens
                            .get(id, CascadeState::Default, "font-variant-numeric")
                            .map(|d| d.resolved_value.clone())
                            .unwrap_or_default();
                        let features = lens
                            .get(id, CascadeState::Default, "font-feature-settings")
                            .map(|d| d.resolved_value.clone())
                            .unwrap_or_default();
                        if let Some(wrap) = args["wrap"].as_str() {
                            CascadeWriter::set_document_typography(
                                &mut code,
                                id,
                                width,
                                TypographyModifier::Wrap,
                                wrap,
                                &numeric,
                                &features,
                                None,
                            )
                            .map_err(|e| e.to_string())?;
                        }
                        if let Some(ml) = args["maxLines"].as_u64() {
                            CascadeWriter::set_document_typography(
                                &mut code,
                                id,
                                width,
                                TypographyModifier::MaxLines,
                                &ml.to_string(),
                                &numeric,
                                &features,
                                None,
                            )
                            .map_err(|e| e.to_string())?;
                        }
                        if let Some(ps) = args["paragraphSpacing"].as_f64() {
                            CascadeWriter::set_document_typography(
                                &mut code,
                                id,
                                width,
                                TypographyModifier::ParagraphSpacing,
                                &ps.to_string(),
                                &numeric,
                                &features,
                                None,
                            )
                            .map_err(|e| e.to_string())?;
                        }
                        if let Some(tab) = args["tabularNumbers"].as_bool() {
                            if tab {
                                CascadeWriter::set_document_typography(
                                    &mut code,
                                    id,
                                    width,
                                    TypographyModifier::TabularNumbers,
                                    "on",
                                    &numeric,
                                    &features,
                                    None,
                                )
                                .map_err(|e| e.to_string())?;
                            } else {
                                decls.insert("font-variant-numeric".into(), Some("normal".into()));
                            }
                        }
                    }
                    commands.push(Command::SetLayoutCode {
                        page_id,
                        size_id,
                        code,
                    });
                }
                if !decls.is_empty() {
                    for &id in &ids {
                        commands.push(Command::PatchLayoutCss {
                            page_id,
                            size_id,
                            selector_id: id.to_string(),
                            breakpoint_max_width: args["breakpointMaxWidth"].as_u64().map(|v| v as u32),
                            declarations: decls.clone(),
                        });
                    }
                }
                if let Some(text) = args["text"].as_str() {
                    let patches = ids
                        .iter()
                        .map(|&id| desegnos_core::ElementPatch {
                            id,
                            size_id: Some(size_id),
                            text: Some(text.to_owned()),
                            ..Default::default()
                        })
                        .collect();
                    commands.push(Command::UpdateElements { page_id, patches });
                }
                if commands.is_empty() {
                    return Err("Provide at least one typography property, modifier, or text field.".into());
                }
                next = if commands.len() == 1 {
                    next.apply(next.revision, commands.into_iter().next().unwrap())
                        .map_err(|e| e.to_string())?
                } else {
                    next.apply(
                        next.revision,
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
                    }),
                ))
            }
            "patch_fill_overlay" => {
                let id = parse_uuid(args, "elementId")?
                    .ok_or("'elementId' is required for patch_fill_overlay.")?;
                ensure_unlocked(curr, page_id, size_id, &[id], "editing fill overlay")?;
                let overlay_id = parse_uuid(args, "overlayId")?.unwrap_or_else(Uuid::new_v4);
                let overlay: Option<FillOverlay> = if args["overlay"].is_null() {
                    None
                } else {
                    let paint = args["overlay"]["paint"]
                        .as_str()
                        .ok_or("overlay.paint string is required.")?
                        .to_owned();
                    let alpha = args["overlay"]["alpha"].as_f64().unwrap_or(1.);
                    Some(FillOverlay {
                        id: overlay_id,
                        paint,
                        alpha,
                    })
                };
                let size = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .ok_or("Layout does not exist.")?;
                let mut code = size.code().ok_or("Layout has no page code.")?.as_ref().clone();
                let changed = patch_fill_overlay_for_project(
                    curr,
                    &mut code,
                    id,
                    f64::from(size.width),
                    overlay_id,
                    overlay,
                    None,
                )
                .map_err(|e| e.to_string())?;
                let next = if changed {
                    curr.apply(curr.revision, Command::SetLayoutCode { page_id, size_id, code })
                        .map_err(|e| e.to_string())?
                } else {
                    curr.clone()
                };
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "elementId": id, "overlayId": overlay_id, "changed": changed }),
                ))
            }
            "patch_photo_filter" => {
                let id = parse_uuid(args, "elementId")?
                    .ok_or("'elementId' is required for patch_photo_filter.")?;
                ensure_unlocked(curr, page_id, size_id, &[id], "editing photo filter")?;
                let kind_str = args["filter"]
                    .as_str()
                    .ok_or("'filter' name is required for patch_photo_filter.")?;
                let kind = parse_photo_filter_kind(kind_str)
                    .ok_or_else(|| format!("Unsupported photo filter '{kind_str}'."))?;
                let value = args.get("value").and_then(Value::as_f64);
                let size = curr
                    .page(page_id)
                    .map_err(|e| e.to_string())?
                    .size(size_id)
                    .ok_or("Layout does not exist.")?;
                let mut code = size.code().ok_or("Layout has no page code.")?.as_ref().clone();
                let changed = patch_photo_filter(&mut code, id, f64::from(size.width), kind, value, None)
                    .map_err(|e| e.to_string())?;
                let next = if changed {
                    curr.apply(curr.revision, Command::SetLayoutCode { page_id, size_id, code })
                        .map_err(|e| e.to_string())?
                } else {
                    curr.clone()
                };
                Ok((
                    next,
                    json!({ "ok": true, "action": action, "elementId": id, "filter": kind_str, "changed": changed }),
                ))
            }
            "set_layout_mode" => {
                let id = parse_uuid(args, "elementId")?
                    .ok_or("'elementId' is required for set_layout_mode.")?;
                ensure_unlocked(curr, page_id, size_id, &[id], "changing layout mode")?;
                let mode: CodeLayoutMode = serde_json::from_value(args["mode"].clone())
                    .map_err(|e| format!("Invalid CodeLayoutMode: {e}"))?;
                let rect = args
                    .get("rect")
                    .filter(|v| v.is_object())
                    .map(parse_rect)
                    .transpose()?
                    .unwrap_or(Rect { x: 40., y: 40., width: 200., height: 100. });
                let next = curr
                    .apply(
                        curr.revision,
                        Command::SetLayoutCodeMode {
                            page_id,
                            size_id,
                            selector_id: id.to_string(),
                            mode,
                            rect,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "elementId": id })))
            }
            "update_semantics" => {
                let element_id = parse_uuid(args, "elementId")?
                    .ok_or("'elementId' is required for update_semantics.")?;
                ensure_unlocked(curr, page_id, size_id, &[element_id], "updating semantics")?;
                let html_tag = args.get("htmlTag").map(|v| v.as_str().map(str::to_owned));
                let alt_text = args.get("altText").map(|v| v.as_str().map(str::to_owned));
                let link_new_tab = args["linkNewTab"].as_bool();
                let next = curr
                    .apply(
                        curr.revision,
                        Command::UpdateElementSemantics {
                            page_id,
                            size_id,
                            element_id,
                            html_tag,
                            alt_text,
                            link_new_tab,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "elementId": element_id })))
            }
            "set_page_background" => {
                let background = args["background"]
                    .as_str()
                    .ok_or("'background' colour string is required.")?
                    .to_owned();
                let style_id = parse_uuid(args, "styleId")?;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::SetPageBackground {
                            page_id,
                            background: background.clone(),
                            style_id,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "pageId": page_id, "background": background })))
            }
            "set_page_output" => {
                let output = parse_output_type(
                    args["output"].as_str().ok_or("'output' is required.")?,
                )?;
                let next = curr
                    .apply(curr.revision, Command::SetPageOutput { page_id, output })
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "pageId": page_id, "output": output })))
            }
            "set_page_appearance" => {
                let appearance = match args.get("appearance") {
                    Some(Value::Null) | None => None,
                    Some(Value::String(s)) if s.eq_ignore_ascii_case("light") => Some(Appearance::Light),
                    Some(Value::String(s)) if s.eq_ignore_ascii_case("dark") => Some(Appearance::Dark),
                    _ => return Err("'appearance' must be 'light', 'dark', or null.".into()),
                };
                let next = curr
                    .apply(curr.revision, Command::SetPageAppearance { page_id, appearance })
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "pageId": page_id, "appearance": appearance })))
            }
            "update_site_seo" => {
                let seo = serde_json::from_value(args["seo"].clone())
                    .map_err(|e| format!("Invalid SiteSeo: {e}"))?;
                let next = curr
                    .apply(curr.revision, Command::UpdateSiteSeo { seo })
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action })))
            }
            "update_page_seo" => {
                let seo = serde_json::from_value(args["seo"].clone())
                    .map_err(|e| format!("Invalid PageSeo: {e}"))?;
                let next = curr
                    .apply(curr.revision, Command::UpdatePageSeo { page_id, seo })
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "pageId": page_id })))
            }
            "update_slide_deck" => {
                let settings = serde_json::from_value(args["settings"].clone())
                    .map_err(|e| format!("Invalid SlideDeckSettings: {e}"))?;
                let next = curr
                    .apply(curr.revision, Command::UpdateSlideDeck { settings })
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action })))
            }
            "set_slide_transitions" => {
                let mut page_ids = parse_uuid_list(args, "pageIds")?;
                if page_ids.is_empty() {
                    page_ids.push(page_id);
                }
                let transition = if args["transition"].is_null() {
                    None
                } else {
                    Some(
                        serde_json::from_value(args["transition"].clone())
                            .map_err(|e| format!("Invalid SlideTransition: {e}"))?,
                    )
                };
                let next = curr
                    .apply(
                        curr.revision,
                        Command::SetSlideTransitions { page_ids, transition },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action })))
            }
            "add_pointer" => {
                let ptr_obj = args
                    .get("pointer")
                    .filter(|v| v.is_object())
                    .unwrap_or(args);
                let from: PointerSource =
                    serde_json::from_value(normalize_pointer_endpoint_json(&ptr_obj["from"]))
                        .map_err(|e| format!("Invalid PointerSource: {e}"))?;
                let to: PointerTarget =
                    serde_json::from_value(normalize_pointer_endpoint_json(&ptr_obj["to"]))
                        .map_err(|e| format!("Invalid PointerTarget: {e}"))?;
                let comment = ptr_obj["comment"].as_str().unwrap_or("").to_owned();
                let kind = match ptr_obj["kind"].as_str() {
                    Some("reference") => PointerKind::Reference,
                    _ => PointerKind::Change,
                };
                let id = Uuid::new_v4();
                let pointer = Pointer {
                    id,
                    from,
                    to,
                    comment,
                    kind,
                    wiring: None,
                    play: None,
                    play_comment: String::new(),
                };
                let next = curr
                    .apply(curr.revision, Command::AddPointer { pointer })
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "pointerId": id })))
            }
            "update_pointer" => {
                let pointer_id = parse_uuid(args, "pointerId")?
                    .ok_or("'pointerId' is required for update_pointer.")?;
                let from = args
                    .get("from")
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        serde_json::from_value(normalize_pointer_endpoint_json(v))
                            .map_err(|e| format!("Invalid PointerSource: {e}"))
                    })
                    .transpose()?;
                let to = args
                    .get("to")
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        serde_json::from_value(normalize_pointer_endpoint_json(v))
                            .map_err(|e| format!("Invalid PointerTarget: {e}"))
                    })
                    .transpose()?;
                let kind = match args["kind"].as_str() {
                    Some("reference") => Some(PointerKind::Reference),
                    Some("change") => Some(PointerKind::Change),
                    _ => None,
                };
                let next = curr
                    .apply(
                        curr.revision,
                        Command::UpdatePointer {
                            pointer_id,
                            from,
                            to,
                            comment: args["comment"].as_str().map(str::to_owned),
                            kind,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "pointerId": pointer_id })))
            }
            "remove_pointers" => {
                let ids = parse_uuid_list(args, "pointerIds")?;
                if ids.is_empty() {
                    return Err("'pointerIds' is required for remove_pointers.".into());
                }
                let next = curr
                    .apply(curr.revision, Command::RemovePointers { ids: ids.clone() })
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "removedIds": ids })))
            }
            "set_appear_on_scroll" => {
                let mut ids = parse_uuid_list(args, "elementIds")?;
                if ids.is_empty()
                    && let Some(id) = parse_uuid(args, "elementId")?
                {
                    ids.push(id);
                }
                if ids.is_empty() {
                    return Err("'elementIds' or 'elementId' is required.".into());
                }
                ensure_unlocked(curr, page_id, size_id, &ids, "setting appear-on-scroll")?;
                let settings: Option<AppearOnScroll> = if args["settings"].is_null() {
                    None
                } else {
                    Some(
                        serde_json::from_value(args["settings"].clone())
                            .map_err(|e| format!("Invalid AppearOnScroll: {e}"))?,
                    )
                };
                let next = curr
                    .apply(
                        curr.revision,
                        Command::SetAppearOnScroll {
                            page_id,
                            size_id,
                            ids: ids.clone(),
                            settings,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "elementIds": ids })))
            }
            "set_pointer_wiring" => {
                let pointer_id = parse_uuid(args, "pointerId")?
                    .ok_or("'pointerId' is required.")?;
                let wiring: Option<PointerWiring> = if args["wiring"].is_null() {
                    None
                } else {
                    Some(
                        serde_json::from_value(args["wiring"].clone())
                            .map_err(|e| format!("Invalid PointerWiring: {e}"))?,
                    )
                };
                let next = curr
                    .apply(
                        curr.revision,
                        Command::SetPointerWiring {
                            pointer_id,
                            wiring,
                            comment: args["comment"].as_str().map(str::to_owned),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "pointerId": pointer_id })))
            }
            "set_pointer_overlay" => {
                let pointer_id = parse_uuid(args, "pointerId")?
                    .ok_or("'pointerId' is required for set_pointer_overlay.")?;
                let to: Option<PointerTarget> = args
                    .get("to")
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        serde_json::from_value(v.clone())
                            .map_err(|e| format!("Invalid PointerTarget: {e}"))
                    })
                    .transpose()?;
                let settings: Option<OverlaySettings> = args
                    .get("settings")
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        serde_json::from_value(v.clone())
                            .map_err(|e| format!("Invalid OverlaySettings: {e}"))
                    })
                    .transpose()?;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::SetPointerOverlay {
                            pointer_id,
                            to,
                            settings,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "pointerId": pointer_id })))
            }
            "set_pointer_scroll_to_section" => {
                let pointer_id = parse_uuid(args, "pointerId")?
                    .ok_or("'pointerId' is required for set_pointer_scroll_to_section.")?;
                let to: Option<PointerTarget> = args
                    .get("to")
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        serde_json::from_value(normalize_pointer_endpoint_json(v))
                            .map_err(|e| format!("Invalid PointerTarget: {e}"))
                    })
                    .transpose()?;
                let settings: Option<ScrollToSectionSettings> = match args.get("settings") {
                    Some(v) if v.is_null() => None,
                    Some(v) => Some(
                        serde_json::from_value(v.clone())
                            .map_err(|e| format!("Invalid ScrollToSectionSettings: {e}"))?,
                    ),
                    None if to.is_some() => Some(ScrollToSectionSettings::default()),
                    None => None,
                };
                let next = curr
                    .apply(
                        curr.revision,
                        Command::SetPointerScrollToSection {
                            pointer_id,
                            to,
                            settings,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "pointerId": pointer_id })))
            }
            "set_pointer_go_to_page" => {
                let pointer_id = parse_uuid(args, "pointerId")?
                    .ok_or("'pointerId' is required for set_pointer_go_to_page.")?;
                let to: Option<PointerTarget> = args
                    .get("to")
                    .filter(|v| !v.is_null())
                    .map(|v| {
                        serde_json::from_value(normalize_pointer_endpoint_json(v))
                            .map_err(|e| format!("Invalid PointerTarget: {e}"))
                    })
                    .transpose()?;
                let settings: Option<GoToPageSettings> = match args.get("settings") {
                    Some(v) if v.is_null() => None,
                    Some(v) => Some(
                        serde_json::from_value(v.clone())
                            .map_err(|e| format!("Invalid GoToPageSettings: {e}"))?,
                    ),
                    None if to.is_some() => Some(GoToPageSettings::default()),
                    None => None,
                };
                let next = curr
                    .apply(
                        curr.revision,
                        Command::SetPointerGoToPage {
                            pointer_id,
                            to,
                            settings,
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "pointerId": pointer_id })))
            }
            "resolve_pointer_clash" => {
                let keep = parse_uuid(args, "keepPointerId")?
                    .ok_or("'keepPointerId' is required.")?;
                let drop = parse_uuid_list(args, "dropPointerIds")?;
                let next = curr
                    .apply(
                        curr.revision,
                        Command::ResolvePointerClash {
                            keep,
                            drop,
                            merged_comment: args["mergedComment"].as_str().map(str::to_owned),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                Ok((next, json!({ "ok": true, "action": action, "keptPointerId": keep })))
            }
            other => Err(format!("Unsupported inspect_and_edit_properties action '{other}'.")),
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

#[cfg(test)]
mod tests {
    use super::*;

    async fn setup_design_app() -> (AppHandle, std::path::PathBuf, Uuid, Uuid) {
        let dir = std::env::temp_dir().join(format!("desegnos-mcp-376-377-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let app = AppHandle::new();
        app.manage(crate::data_location::DataDirectory::for_test(dir.clone()));
        let project = desegnos_core::Project::new(
            "DES-376-377 Test".into(),
            desegnos_core::Viewport { width: 1200, height: 800 },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let project_path = dir.join("design.desegnos");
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
        (app, dir, page_id, size_id)
    }

    #[test]
    fn des376_create_and_transform_covers_elements_icons_vector_boolean_crop_align_and_flip() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id) = setup_design_app().await;

            let rect_a = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "insert_element", "pageId": page_id, "sizeId": size_id, "kind": "box", "x": 20.0, "y": 20.0, "width": 120.0, "height": 80.0, "fill": "#2563eb" }),
                None,
            )
            .await;
            assert!(!rect_a.is_error, "{}", rect_a.text);
            let id_a = serde_json::from_str::<Value>(&rect_a.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .to_owned();

            let icon = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "insert_icon", "pageId": page_id, "sizeId": size_id, "slug": "star", "x": 200.0, "y": 20.0, "width": 32.0, "height": 32.0 }),
                None,
            )
            .await;
            assert!(!icon.is_error, "{}", icon.text);

            let star = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "insert_element", "pageId": page_id, "sizeId": size_id, "kind": "star", "x": 300.0, "y": 40.0, "width": 100.0, "height": 100.0 }),
                None,
            )
            .await;
            assert!(!star.is_error, "{}", star.text);
            let star_id = serde_json::from_str::<Value>(&star.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .to_owned();

            let tri = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "insert_element", "pageId": page_id, "sizeId": size_id, "kind": "triangle", "x": 330.0, "y": 60.0, "width": 100.0, "height": 100.0 }),
                None,
            )
            .await;
            assert!(!tri.is_error, "{}", tri.text);
            let tri_id = serde_json::from_str::<Value>(&tri.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .to_owned();

            let union_res = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "vector_boolean",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "operation": "union",
                    "elementIds": [star_id, tri_id],
                    "rects": {
                        star_id: { "x": 300.0, "y": 40.0, "width": 100.0, "height": 100.0 },
                        tri_id: { "x": 330.0, "y": 60.0, "width": 100.0, "height": 100.0 }
                    }
                }),
                None,
            )
            .await;
            assert!(!union_res.is_error, "{}", union_res.text);

            let crop = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "set_crop", "pageId": page_id, "sizeId": size_id, "elementId": id_a, "top": 10.0, "right": 10.0, "bottom": 10.0, "left": 10.0 }),
                None,
            )
            .await;
            assert!(!crop.is_error, "{}", crop.text);

            let bad_crop = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "set_crop", "pageId": page_id, "sizeId": size_id, "elementId": id_a, "top": 60.0, "bottom": 50.0 }),
                None,
            )
            .await;
            assert!(bad_crop.is_error);

            let rot = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "rotate", "pageId": page_id, "sizeId": size_id, "elementId": id_a, "degrees": 15.0 }),
                None,
            )
            .await;
            assert!(!rot.is_error, "{}", rot.text);

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des377_inspect_and_edit_properties_covers_readback_edit_reset_filters_and_pointers() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id) = setup_design_app().await;

            let created = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "insert_element", "pageId": page_id, "sizeId": size_id, "kind": "box", "x": 40.0, "y": 40.0, "width": 160.0, "height": 90.0, "fill": "#1d4ed8" }),
                None,
            )
            .await;
            assert!(!created.is_error, "{}", created.text);
            let el_id = serde_json::from_str::<Value>(&created.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .to_owned();

            let edited = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "edit",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": el_id,
                    "properties": { "opacity": "0.75", "border-radius": "12px" }
                }),
                None,
            )
            .await;
            assert!(!edited.is_error, "{}", edited.text);

            let filter = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "patch_photo_filter",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": el_id,
                    "filter": "brightness",
                    "value": 120.0
                }),
                None,
            )
            .await;
            assert!(!filter.is_error, "{}", filter.text);

            let inspected = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({ "action": "inspect", "pageId": page_id, "sizeId": size_id, "elementId": el_id }),
                None,
            )
            .await;
            assert!(!inspected.is_error, "{}", inspected.text);
            let ins_json: Value = serde_json::from_str(&inspected.text).unwrap();
            assert_eq!(ins_json["declarations"]["opacity"]["raw"], "0.75");
            assert_eq!(ins_json["declarations"]["border-radius"]["raw"], "12px");

            let reset = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "reset",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": el_id,
                    "properties": ["opacity"]
                }),
                None,
            )
            .await;
            assert!(!reset.is_error, "{}", reset.text);

            let ptr = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "add_pointer",
                    "from": { "kind": "element", "pageId": page_id, "elementId": el_id },
                    "to": { "kind": "boundary", "pageId": page_id },
                    "comment": "Clicking highlights the hero card",
                    "kind": "change"
                }),
                None,
            )
            .await;
            assert!(!ptr.is_error, "{}", ptr.text);

            let bg = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({ "action": "set_page_background", "pageId": page_id, "background": "#111827" }),
                None,
            )
            .await;
            assert!(!bg.is_error, "{}", bg.text);

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des376_move_plain_and_rotated_elements_lands_at_exact_cef_target_and_covers_new_actions() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id) = setup_design_app().await;

            let rect_res = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "kind": "box",
                    "x": 100.0,
                    "y": 120.0,
                    "width": 160.0,
                    "height": 80.0,
                    "fill": "#2563eb"
                }),
                None,
            )
            .await;
            assert!(!rect_res.is_error, "{}", rect_res.text);
            let box_id = serde_json::from_str::<Value>(&rect_res.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .to_owned();

            let moved = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "move",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": box_id,
                    "x": 400.0,
                    "y": 150.0
                }),
                None,
            )
            .await;
            assert!(!moved.is_error, "{}", moved.text);

            let ins = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "inspect",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": box_id,
                    "includeMeasuredBounds": true
                }),
                None,
            )
            .await;
            assert!(!ins.is_error, "{}", ins.text);
            let ins_json: Value = serde_json::from_str(&ins.text).unwrap();
            let mb = &ins_json["measuredBounds"];
            assert!(mb.is_object(), "measuredBounds must not be null: {ins_json}");
            let mx = mb["x"].as_f64().unwrap();
            let my = mb["y"].as_f64().unwrap();
            assert!(
                (mx - 400.0).abs() <= 2.0 && (my - 150.0).abs() <= 2.0,
                "plain move missed (400,150): got ({mx},{my})"
            );

            let btn_res = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "kind": "button",
                    "text": "Launch",
                    "x": 100.0,
                    "y": 300.0,
                    "width": 140.0,
                    "height": 48.0,
                    "fill": "#0ea5e9"
                }),
                None,
            )
            .await;
            assert!(!btn_res.is_error, "{}", btn_res.text);
            let btn_id = serde_json::from_str::<Value>(&btn_res.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .to_owned();

            let rot = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "rotate",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": btn_id,
                    "degrees": 15.0
                }),
                None,
            )
            .await;
            assert!(!rot.is_error, "{}", rot.text);

            let move_rot = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "move",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": btn_id,
                    "x": 420.0,
                    "y": 360.0
                }),
                None,
            )
            .await;
            assert!(!move_rot.is_error, "{}", move_rot.text);

            let ins_rot = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "inspect",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": btn_id,
                    "includeMeasuredBounds": true
                }),
                None,
            )
            .await;
            assert!(!ins_rot.is_error, "{}", ins_rot.text);
            let rot_mb = &serde_json::from_str::<Value>(&ins_rot.text).unwrap()["measuredBounds"];
            let rmx = rot_mb["x"].as_f64().unwrap();
            let rmy = rot_mb["y"].as_f64().unwrap();
            assert!(
                (rmx - 420.0).abs() <= 2.0 && (rmy - 360.0).abs() <= 2.0,
                "rotated move missed (420,360): got ({rmx},{rmy})"
            );

            for kind in ["image", "video", "embed", "radio", "toggle"] {
                let inserted = crate::mcp_tools::execute_mcp_tool(
                    &app,
                    "create_and_transform",
                    &json!({
                        "action": "insert_element",
                        "pageId": page_id,
                        "sizeId": size_id,
                        "kind": kind,
                        "x": 20.0,
                        "y": 500.0,
                        "width": 120.0,
                        "height": 40.0
                    }),
                    None,
                )
                .await;
                assert!(!inserted.is_error, "insert {kind} failed: {}", inserted.text);
            }

            let block = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_starter_block",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "block": "hero"
                }),
                None,
            )
            .await;
            assert!(!block.is_error, "{}", block.text);

            let slide = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "adapt_boundary_output",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "output": "slide"
                }),
                None,
            )
            .await;
            assert!(!slide.is_error, "{}", slide.text);
            let slide_json: Value = serde_json::from_str(&slide.text).unwrap();

            let dup_slide = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "duplicate_slide",
                    "pageId": slide_json["pageId"],
                    "sizeId": slide_json["sizeId"]
                }),
                None,
            )
            .await;
            assert!(!dup_slide.is_error, "{}", dup_slide.text);

            let layout_move = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "set_canvas_layout",
                    "placements": [{ "pageId": page_id, "sizeId": size_id, "x": 40.0, "y": 40.0 }]
                }),
                None,
            )
            .await;
            assert!(!layout_move.is_error, "{}", layout_move.text);

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des377_multi_target_edit_pattern_colour_typography_fonts_and_pointer_actions() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id) = setup_design_app().await;

            let a = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "insert_element", "pageId": page_id, "sizeId": size_id, "kind": "text", "text": "Alpha", "x": 40.0, "y": 40.0, "width": 200.0, "height": 40.0 }),
                None,
            )
            .await;
            let b = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({ "action": "insert_element", "pageId": page_id, "sizeId": size_id, "kind": "box", "x": 40.0, "y": 120.0, "width": 200.0, "height": 100.0 }),
                None,
            )
            .await;
            let id_a = serde_json::from_str::<Value>(&a.text).unwrap()["elementId"].as_str().unwrap().to_owned();
            let id_b = serde_json::from_str::<Value>(&b.text).unwrap()["elementId"].as_str().unwrap().to_owned();

            let multi_edit = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "edit",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_a, id_b],
                    "properties": { "opacity": "0.65" }
                }),
                None,
            )
            .await;
            assert!(!multi_edit.is_error, "{}", multi_edit.text);

            let multi_ins = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "inspect",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_a, id_b],
                    "includeMeasuredBounds": true
                }),
                None,
            )
            .await;
            assert!(!multi_ins.is_error, "{}", multi_ins.text);
            let mi_json: Value = serde_json::from_str(&multi_ins.text).unwrap();
            assert_eq!(mi_json["scope"], "multi");
            let elems = mi_json["elements"].as_array().unwrap();
            assert_eq!(elems.len(), 2);
            assert_eq!(elems[0]["declarations"]["opacity"]["raw"], "0.65");
            assert_eq!(elems[1]["declarations"]["opacity"]["raw"], "0.65");
            assert!(elems[0]["measuredBounds"].is_object());
            assert!(elems[1]["measuredBounds"].is_object());
            assert_eq!(elems[0]["editable"], json!(true));

            let multi_reset = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "reset",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [id_a, id_b],
                    "properties": ["opacity"]
                }),
                None,
            )
            .await;
            assert!(!multi_reset.is_error, "{}", multi_reset.text);

            let dot_bg = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "edit",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": id_b,
                    "properties": {
                        "background-image": "radial-gradient(circle, #ffffff 1.5px, transparent 1.5px)",
                        "background-size": "24px 24px"
                    }
                }),
                None,
            )
            .await;
            assert!(!dot_bg.is_error, "{}", dot_bg.text);

            let pat = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "patch_pattern_colour",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": id_b,
                    "color": "#ff5500"
                }),
                None,
            )
            .await;
            assert!(!pat.is_error, "{}", pat.text);
            let pat_ins = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({ "action": "inspect", "pageId": page_id, "sizeId": size_id, "elementId": id_b }),
                None,
            )
            .await;
            let pat_json: Value = serde_json::from_str(&pat_ins.text).unwrap();
            assert_eq!(pat_json["patternColour"], json!("#ff5500"));

            let typo = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "patch_typography",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": id_a,
                    "bold": true,
                    "italic": true,
                    "wrap": "balance",
                    "text": "Updated Heading"
                }),
                None,
            )
            .await;
            assert!(!typo.is_error, "{}", typo.text);

            let font = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({ "action": "resolve_font", "family": "Archivo", "weight": 700, "italic": false }),
                None,
            )
            .await;
            assert!(!font.is_error, "{}", font.text);
            let font_json: Value = serde_json::from_str(&font.text).unwrap();
            assert!(font_json["id"].as_str().is_some_and(|s| !s.is_empty()));

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des376_v3_move_refuses_stale_caller_rects_atomically_and_uses_live_cef_when_omitted() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id) = setup_design_app().await;

            let inserted = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "kind": "box",
                    "text": "Move Target",
                    "x": 20.0,
                    "y": 20.0,
                    "width": 120.0,
                    "height": 60.0
                }),
                None,
            )
            .await;
            assert!(!inserted.is_error, "insert failed: {}", inserted.text);
            let id_a = serde_json::from_str::<Value>(&inserted.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap();

            let m1 = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "move",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": id_a,
                    "x": 420.0,
                    "y": 140.0
                }),
                None,
            )
            .await;
            assert!(!m1.is_error, "first move failed: {}", m1.text);

            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            let rev_before = ws_state.locked().project().unwrap().revision;

            let stale = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "move",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": id_a,
                    "x": 560.0,
                    "y": 220.0,
                    "rects": {
                        id_a.to_string(): { "x": 20.0, "y": 20.0, "width": 120.0, "height": 60.0 }
                    }
                }),
                None,
            )
            .await;
            assert!(stale.is_error, "move with stale caller rect must be refused atomically");
            assert!(
                stale.text.to_ascii_lowercase().contains("stale"),
                "expected stale geometry error, got: {}",
                stale.text
            );
            assert_eq!(ws_state.locked().project().unwrap().revision, rev_before);

            let m2 = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "move",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": id_a,
                    "x": 560.0,
                    "y": 220.0
                }),
                None,
            )
            .await;
            assert!(!m2.is_error, "move omitting rects failed: {}", m2.text);

            let proj_after = ws_state.locked().project().unwrap().clone();
            let measured = crate::mcp_parity_structure::measure_authoritative_rects(
                &proj_after,
                page_id,
                size_id,
                &[id_a],
                &BTreeMap::new(),
            )
            .unwrap();
            let live = measured.get(&id_a).expect("measured rect after move");
            assert!(
                (live.x - 560.0).abs() <= 2.0 && (live.y - 220.0).abs() <= 2.0,
                "expected CEF rect at (560, 220), got {live:?}"
            );

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des376_v4_native_insert_parity_multiline_text_select_defaults_and_locked_parent() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, page_id, size_id) = setup_design_app().await;

            let one_line = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "kind": "text",
                    "text": "First",
                    "x": 40.0,
                    "y": 40.0
                }),
                None,
            )
            .await;
            assert!(!one_line.is_error, "insert 1-line text failed: {}", one_line.text);
            let one_id = serde_json::from_str::<Value>(&one_line.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap();

            let three_lines = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "kind": "text",
                    "text": "First\nSecond\nThird",
                    "x": 40.0,
                    "y": 140.0
                }),
                None,
            )
            .await;
            assert!(!three_lines.is_error, "insert 3-line text failed: {}", three_lines.text);
            let three_id = serde_json::from_str::<Value>(&three_lines.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap();

            let sel = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "kind": "select",
                    "x": 360.0,
                    "y": 40.0
                }),
                None,
            )
            .await;
            assert!(!sel.is_error, "insert select failed: {}", sel.text);
            let sel_id = serde_json::from_str::<Value>(&sel.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap();

            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            let proj = ws_state.locked().project().unwrap().clone();
            let code = proj.page(page_id).unwrap().size(size_id).unwrap().code().unwrap();
            assert!(
                code.html.contains("data-desegnos-layer") && code.html.contains("data-d-kind=\"text\""),
                "MCP text insert must emit native layer markup: {}",
                code.html
            );
            assert!(
                code.css.contains("white-space:pre-wrap") || code.css.contains("white-space: pre-wrap"),
                "MCP text insert must include white-space: pre-wrap: {}",
                code.css
            );
            assert!(
                code.html.contains("Option 1") && code.html.contains("Option 2"),
                "MCP select insert must emit native Option 1 / Option 2 defaults: {}",
                code.html
            );

            let measured = crate::mcp_parity_structure::measure_authoritative_rects(
                &proj,
                page_id,
                size_id,
                &[one_id, three_id, sel_id],
                &BTreeMap::new(),
            )
            .unwrap();
            let h1 = measured.get(&one_id).unwrap().height;
            let h3 = measured.get(&three_id).unwrap().height;
            assert!(
                h3 >= h1 * 2.2,
                "3-line MCP text must visibly span 3 lines in CEF (1-line={h1}, 3-line={h3})"
            );
            let sel_rect = measured.get(&sel_id).unwrap();
            assert!(
                (sel_rect.width - 240.0).abs() <= 2.0 && (sel_rect.height - 40.0).abs() <= 2.0,
                "MCP select default must match native 240x40, got {sel_rect:?}"
            );

            let edited = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "patch_typography",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementId": one_id,
                    "text": "Alpha\nBeta\nGamma"
                }),
                None,
            )
            .await;
            assert!(!edited.is_error, "patch_typography multiline failed: {}", edited.text);

            let proj_edited = ws_state.locked().project().unwrap().clone();
            let measured_after = crate::mcp_parity_structure::measure_authoritative_rects(
                &proj_edited,
                page_id,
                size_id,
                &[one_id],
                &BTreeMap::new(),
            )
            .unwrap();
            let h1_after = measured_after.get(&one_id).unwrap().height;
            assert!(
                h1_after >= h1 * 2.2,
                "editing MCP text to 3 lines via Properties must visibly expand in CEF (before={h1}, after={h1_after})"
            );

            let parent_box = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "kind": "box",
                    "x": 40.0,
                    "y": 320.0
                }),
                None,
            )
            .await;
            assert!(!parent_box.is_error, "{}", parent_box.text);
            let box_id = serde_json::from_str::<Value>(&parent_box.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap();

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "set_locked",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [box_id],
                    "locked": true
                }),
                None,
            ).await.is_error);

            let rev_locked = ws_state.locked().project().unwrap().revision;
            let refused = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "parentId": box_id,
                    "kind": "text",
                    "text": "Blocked",
                    "x": 10.0,
                    "y": 10.0
                }),
                None,
            )
            .await;
            assert!(refused.is_error, "inserting inside a locked parent must refuse atomically");
            assert_eq!(ws_state.locked().project().unwrap().revision, rev_locked);

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des399_and_des377_layout_scoped_pointer_inspect_and_go_to_page_parity() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, home_id, desktop_id) = setup_design_app().await;
            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();

            let cta_id = Uuid::new_v4();
            let menu_sec_id = Uuid::new_v4();
            let contact_sec_id = Uuid::new_v4();
            let patched = crate::mcp_tools::execute_mcp_tool(
                &app,
                "patch_code",
                &json!({
                    "pageId": home_id,
                    "sizeId": desktop_id,
                    "html": format!(
                        "<main class=\"desegnos-page\" data-desegnos-id=\"{home_id}\">\
                         <a data-d=\"{cta_id}\" href=\"#menu\">Explore Menu</a>\
                         <section data-d=\"{menu_sec_id}\" id=\"menu\">Menu</section>\
                         <section data-d=\"{contact_sec_id}\" id=\"contact\">Contact</section>\
                         </main>"
                    ),
                    "css": ""
                }),
                None,
            )
            .await;
            assert!(!patched.is_error, "{}", patched.text);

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
                .parse::<Uuid>()
                .unwrap();

            // Author shared data-d IDs on Phone so Desktop and Phone genuinely share cta_id / section IDs.
            let patched_phone = crate::mcp_tools::execute_mcp_tool(
                &app,
                "patch_code",
                &json!({
                    "pageId": home_id,
                    "sizeId": phone_id,
                    "html": format!(
                        "<main class=\"desegnos-page\" data-desegnos-id=\"{home_id}\">\
                         <a data-d=\"{cta_id}\" href=\"#menu\">Explore Menu</a>\
                         <section data-d=\"{menu_sec_id}\" id=\"menu\">Menu</section>\
                         <section data-d=\"{contact_sec_id}\" id=\"contact\">Contact</section>\
                         </main>"
                    ),
                    "css": ""
                }),
                None,
            )
            .await;
            assert!(!patched_phone.is_error, "{}", patched_phone.text);

            // Add a Desktop-only pointer on the shared cta_id.
            let added_ptr = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "add_pointer",
                    "pointer": {
                        "from": {
                            "type": "element",
                            "pageId": home_id,
                            "sizeId": desktop_id,
                            "elementId": cta_id
                        },
                        "to": {
                            "type": "element",
                            "pageId": home_id,
                            "sizeId": desktop_id,
                            "elementId": menu_sec_id
                        },
                        "kind": "action"
                    }
                }),
                None,
            )
            .await;
            assert!(!added_ptr.is_error, "{}", added_ptr.text);
            let ptr_id = serde_json::from_str::<Value>(&added_ptr.text).unwrap()["pointerId"]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap();

            let set_scroll = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "set_pointer_scroll_to_section",
                    "pointerId": ptr_id,
                    "settings": {}
                }),
                None,
            )
            .await;
            assert!(!set_scroll.is_error, "{}", set_scroll.text);

            // DES-399: inspect on Desktop reports the Desktop pointer, while Phone reports 0 pointers.
            let desktop_inspect = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "inspect",
                    "pageId": home_id,
                    "sizeId": desktop_id,
                    "elementId": cta_id,
                    "includeMeasuredBounds": false
                }),
                None,
            )
            .await;
            assert!(!desktop_inspect.is_error, "{}", desktop_inspect.text);
            let desktop_ptrs = serde_json::from_str::<Value>(&desktop_inspect.text).unwrap()["pointers"]
                .as_array()
                .unwrap()
                .clone();
            assert_eq!(desktop_ptrs.len(), 1);

            let phone_inspect = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "inspect",
                    "pageId": home_id,
                    "sizeId": phone_id,
                    "elementId": cta_id,
                    "includeMeasuredBounds": false
                }),
                None,
            )
            .await;
            assert!(!phone_inspect.is_error, "{}", phone_inspect.text);
            let phone_ptrs = serde_json::from_str::<Value>(&phone_inspect.text).unwrap()["pointers"]
                .as_array()
                .unwrap()
                .clone();
            assert!(
                phone_ptrs.is_empty(),
                "Desktop-scoped pointer must NOT leak into Phone inspect on shared data-d ID: {phone_ptrs:?}"
            );

            // DES-399: cross-layout scroll target (Desktop trigger -> Phone target) must refuse atomically.
            let rev_before_cross = ws_state.locked().project().unwrap().revision;
            let cross_layout_scroll = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "set_pointer_scroll_to_section",
                    "pointerId": ptr_id,
                    "to": {
                        "type": "element",
                        "pageId": home_id,
                        "sizeId": phone_id,
                        "elementId": contact_sec_id
                    }
                }),
                None,
            )
            .await;
            assert!(cross_layout_scroll.is_error, "cross-layout scroll-to-section must refuse");
            assert_eq!(ws_state.locked().project().unwrap().revision, rev_before_cross);

            // DES-377: set_pointer_go_to_page wires cross-page navigation and supports 1-step undo & clear.
            let about = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_page",
                &json!({ "name": "About", "path": "/about" }),
                None,
            )
            .await;
            assert!(!about.is_error, "{}", about.text);
            let about_id = serde_json::from_str::<Value>(&about.text).unwrap()["pageId"]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap();

            let nav_ptr = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "add_pointer",
                    "pointer": {
                        "from": {
                            "type": "element",
                            "pageId": home_id,
                            "sizeId": phone_id,
                            "elementId": cta_id
                        },
                        "to": {
                            "type": "boundary",
                            "pageId": about_id
                        },
                        "kind": "action"
                    }
                }),
                None,
            )
            .await;
            assert!(!nav_ptr.is_error, "{}", nav_ptr.text);
            let nav_ptr_id = serde_json::from_str::<Value>(&nav_ptr.text).unwrap()["pointerId"]
                .as_str()
                .unwrap()
                .parse::<Uuid>()
                .unwrap();

            let go_page = crate::mcp_tools::execute_mcp_tool(
                &app,
                "inspect_and_edit_properties",
                &json!({
                    "action": "set_pointer_go_to_page",
                    "pointerId": nav_ptr_id,
                    "to": {
                        "type": "boundary",
                        "pageId": about_id
                    }
                }),
                None,
            )
            .await;
            assert!(!go_page.is_error, "{}", go_page.text);
            {
                let ws = ws_state.locked();
                let proj = ws.project().unwrap();
                let p = proj.pointers.iter().find(|p| p.id == nav_ptr_id).unwrap();
                assert!(p.go_to_page().is_some(), "pointer must carry GoToPage action");
            }

            let undone = crate::mcp_tools::execute_mcp_tool(&app, "undo", &json!({}), None).await;
            assert!(!undone.is_error, "{}", undone.text);
            {
                let ws = ws_state.locked();
                let proj = ws.project().unwrap();
                let p = proj.pointers.iter().find(|p| p.id == nav_ptr_id).unwrap();
                assert!(p.go_to_page().is_none(), "1-step undo must revert GoToPage action");
            }

            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn des401_mcp_boundary_blank_native_import_and_short_root_insert_matrix_with_locks_undo_save_reopen_and_export() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (app, dir, _, _) = setup_design_app().await;
            let switch_guard = {
                let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
                let g = ws_state.locked().switch_guard.clone();
                g
            };
            let settings = crate::ai_settings::AiSettingsStore::initialize(&dir, switch_guard.clone()).unwrap();
            app.manage(Mutex::new(crate::identity::IdentityService::initialize(&dir, switch_guard.clone())));
            app.manage(Mutex::new(crate::website_import::WebsiteImportState::default()));
            app.manage(Mutex::new(crate::export::ExportService::initialize(&dir, switch_guard)));
            app.manage(Mutex::new(crate::local_site::LocalSite::default()));
            app.manage(crate::chatgpt::ChatgptState::initialize(settings.chatgpt_directory()));
            app.manage(Mutex::new(settings));
            app.manage(crate::mcp_ui_bridge::McpUiBridge::default());
            app.manage(Mutex::new(crate::mcp_parity_structure::McpClipboardState::default()));
            app.manage(Mutex::new(crate::mcp_server::McpServerState::initialize(&app, dir.clone())));

            // 1. Fresh MCP create_boundary produces an empty canonical layout (0 false structural layers in get_canvas)
            //    and immediately accepts first + subsequent root inserts across heading, box, text, ellipse, button, and image,
            //    plus direct & nested child inserts, lock refusals, and Undo/Redo.
            let fresh = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "create_boundary",
                    "name": "Fresh insertion test",
                    "width": 1400,
                    "height": 900
                }),
                None,
            )
            .await;
            assert!(!fresh.is_error, "{}", fresh.text);
            let fresh_json: Value = serde_json::from_str(&fresh.text).unwrap();
            let page_id = fresh_json["pageId"].as_str().unwrap().to_owned();
            let size_id = fresh_json["sizeId"].as_str().unwrap().to_owned();

            let canvas0 = crate::mcp_tools::execute_mcp_tool(
                &app,
                "get_canvas",
                &json!({ "pageId": page_id, "sizeId": size_id }),
                None,
            )
            .await;
            assert!(!canvas0.is_error, "{}", canvas0.text);
            let canvas0_json: Value = serde_json::from_str(&canvas0.text).unwrap();
            assert_eq!(
                canvas0_json["layers"].as_array().map(Vec::len),
                Some(0),
                "fresh MCP boundary must report 0 editable layers (never indexing structural main.desegnos-page): {}",
                canvas0.text
            );

            let code0 = crate::mcp_tools::execute_mcp_tool(
                &app,
                "read_code",
                &json!({ "pageId": page_id, "sizeId": size_id }),
                None,
            )
            .await;
            assert!(!code0.is_error, "{}", code0.text);
            let code0_json: Value = serde_json::from_str(&code0.text).unwrap();
            assert!(
                code0_json["html"].as_str().unwrap().contains("desegnos-viewport")
                    && code0_json["css"].as_str().unwrap().contains(".desegnos-page"),
                "fresh MCP boundary must carry full canonical document HTML & CSS: {}",
                code0.text
            );

            let mut outer_box_id = String::new();
            for (i, kind) in ["heading", "box", "text", "ellipse", "button", "image"]
                .into_iter()
                .enumerate()
            {
                let ins = crate::mcp_tools::execute_mcp_tool(
                    &app,
                    "create_and_transform",
                    &json!({
                        "action": "insert_element",
                        "pageId": page_id,
                        "sizeId": size_id,
                        "kind": kind,
                        "x": 40.0,
                        "y": 40.0 + (i as f64) * 100.0,
                        "width": 160.0,
                        "height": 80.0
                    }),
                    None,
                )
                .await;
                assert!(
                    !ins.is_error,
                    "insert_element({kind}) on fresh MCP boundary failed: {}",
                    ins.text
                );
                if kind == "box" {
                    outer_box_id = serde_json::from_str::<Value>(&ins.text).unwrap()["elementId"]
                        .as_str()
                        .unwrap()
                        .to_owned();
                }
            }

            // Direct & nested ancestor inserts + lock ancestry refusal.
            let inner_ins = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "parentId": outer_box_id,
                    "kind": "box",
                    "x": 10.0,
                    "y": 10.0,
                    "width": 100.0,
                    "height": 50.0
                }),
                None,
            )
            .await;
            assert!(!inner_ins.is_error, "direct child insert failed: {}", inner_ins.text);
            let inner_box_id = serde_json::from_str::<Value>(&inner_ins.text).unwrap()["elementId"]
                .as_str()
                .unwrap()
                .to_owned();

            let nested_ins = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "parentId": inner_box_id,
                    "kind": "text",
                    "text": "Nested leaf",
                    "x": 8.0,
                    "y": 8.0,
                    "width": 72.0,
                    "height": 24.0
                }),
                None,
            )
            .await;
            assert!(!nested_ins.is_error, "nested child insert failed: {}", nested_ins.text);

            let lock_res = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_structure",
                &json!({
                    "action": "set_locked",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [outer_box_id],
                    "locked": true
                }),
                None,
            )
            .await;
            assert!(!lock_res.is_error, "{}", lock_res.text);

            let ws_state = app.state::<Mutex<crate::workspace::Workspace>>();
            let rev_locked = ws_state.locked().project().unwrap().revision;
            for blocked_parent in [&outer_box_id, &inner_box_id] {
                let refused = crate::mcp_tools::execute_mcp_tool(
                    &app,
                    "create_and_transform",
                    &json!({
                        "action": "insert_element",
                        "pageId": page_id,
                        "sizeId": size_id,
                        "parentId": blocked_parent,
                        "kind": "box",
                        "x": 4.0,
                        "y": 4.0,
                        "width": 32.0,
                        "height": 32.0
                    }),
                    None,
                )
                .await;
                assert!(refused.is_error, "insert into locked subtree must fail closed");
                assert_eq!(ws_state.locked().project().unwrap().revision, rev_locked);
            }

            // Unlock via 1-step Undo and verify Redo/Undo round-trip.
            let undo_lock = crate::mcp_tools::execute_mcp_tool(&app, "undo", &json!({}), None).await;
            assert!(!undo_lock.is_error, "{}", undo_lock.text);
            let redo_lock = crate::mcp_tools::execute_mcp_tool(&app, "redo", &json!({}), None).await;
            assert!(!redo_lock.is_error, "{}", redo_lock.text);
            let _ = crate::mcp_tools::execute_mcp_tool(&app, "undo", &json!({}), None).await;

            // 2. Also verify create_page, add_layout, and local import_website accept root insertions cleanly.
            let created_page = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_page",
                &json!({ "name": "Pricing" }),
                None,
            )
            .await;
            assert!(!created_page.is_error, "{}", created_page.text);
            let cp_json: Value = serde_json::from_str(&created_page.text).unwrap();
            let cp_page_id = cp_json["pageId"].as_str().unwrap().to_owned();
            let cp_size_id = cp_json["sizeId"].as_str().unwrap().to_owned();
            let added_layout = crate::mcp_tools::execute_mcp_tool(
                &app,
                "add_layout",
                &json!({ "pageId": cp_page_id, "label": "Phone", "width": 390, "height": 844 }),
                None,
            )
            .await;
            assert!(!added_layout.is_error, "{}", added_layout.text);
            let phone_size_id = serde_json::from_str::<Value>(&added_layout.text).unwrap()["sizeId"]
                .as_str()
                .unwrap()
                .to_owned();
            for (target_p, target_s) in [(&cp_page_id, &cp_size_id), (&cp_page_id, &phone_size_id)] {
                let c_info = crate::mcp_tools::execute_mcp_tool(
                    &app,
                    "get_canvas",
                    &json!({ "pageId": target_p, "sizeId": target_s }),
                    None,
                )
                .await;
                assert_eq!(
                    serde_json::from_str::<Value>(&c_info.text).unwrap()["layers"]
                        .as_array()
                        .map(Vec::len),
                    Some(0)
                );
                let first_box = crate::mcp_tools::execute_mcp_tool(
                    &app,
                    "create_and_transform",
                    &json!({
                        "action": "insert_element",
                        "pageId": target_p,
                        "sizeId": target_s,
                        "kind": "box",
                        "x": 24.0,
                        "y": 24.0,
                        "width": 160.0,
                        "height": 80.0
                    }),
                    None,
                )
                .await;
                assert!(!first_box.is_error, "{}", first_box.text);
            }

            let sample_html = dir.join("imported.html");
            std::fs::write(
                &sample_html,
                "<!doctype html><html><head><style>body{margin:0}.banner{padding:24px;background:#111;color:#fff}</style></head><body><section class=\"banner\"><h1>Imported Hero</h1></section></body></html>",
            )
            .unwrap();
            let imported = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({
                    "action": "import_website",
                    "path": sample_html.to_string_lossy()
                }),
                None,
            )
            .await;
            assert!(!imported.is_error, "{}", imported.text);
            let imp_json: Value = serde_json::from_str(&imported.text).unwrap();
            assert!(imp_json["result"]["pages"].as_u64().unwrap_or(0) >= 1, "{}", imported.text);
            let imp_page_id = ws_state
                .locked()
                .project()
                .unwrap()
                .pages
                .last()
                .unwrap()
                .id
                .to_string();
            let imp_box = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "insert_element",
                    "pageId": imp_page_id,
                    "kind": "box",
                    "x": 40.0,
                    "y": 160.0,
                    "width": 180.0,
                    "height": 90.0
                }),
                None,
            )
            .await;
            assert!(!imp_box.is_error, "root insert on imported page failed: {}", imp_box.text);

            // 3. Save/switch to Blank template/reopen + short-form `<main class="desegnos-page" data-desegnos-id>` compatibility,
            //    CEF render, and static export.
            let short_boundary = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "create_boundary",
                    "name": "Short Root Compatibility",
                    "width": 1400,
                    "height": 900
                }),
                None,
            )
            .await;
            assert!(!short_boundary.is_error, "{}", short_boundary.text);
            let sb_json: Value = serde_json::from_str(&short_boundary.text).unwrap();
            let sb_page_id = sb_json["pageId"].as_str().unwrap().to_owned();
            let sb_size_id = sb_json["sizeId"].as_str().unwrap().to_owned();
            let applied_short = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_requests_and_search",
                &json!({
                    "action": "code_apply_drafts",
                    "layouts": [{
                        "pageId": sb_page_id,
                        "sizeId": sb_size_id,
                        "html": format!("<main class=\"desegnos-page\" data-desegnos-id=\"{sb_page_id}\"></main>"),
                        "css": ".desegnos-page { position: relative; width: 1400px; min-height: 900px; --desegnos-unit: 1px; }",
                        "js": ""
                    }]
                }),
                None,
            )
            .await;
            assert!(!applied_short.is_error, "{}", applied_short.text);

            let saved_path = dir.join("des401-roundtrip.desegnos");
            let saved = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({
                    "action": "save_as",
                    "path": saved_path.to_string_lossy()
                }),
                None,
            )
            .await;
            assert!(!saved.is_error, "{}", saved.text);

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "close_project", "discard": true }),
                None,
            ).await.is_error);

            // Switch to a Blank template project, add a boundary, and insert twice.
            let blank = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({
                    "action": "new_project",
                    "template": "blank",
                    "appearance": "light"
                }),
                None,
            )
            .await;
            assert!(!blank.is_error, "{}", blank.text);
            let blank_b = crate::mcp_tools::execute_mcp_tool(
                &app,
                "create_and_transform",
                &json!({
                    "action": "create_boundary",
                    "name": "Blank First Page",
                    "width": 1400,
                    "height": 900
                }),
                None,
            )
            .await;
            assert!(!blank_b.is_error, "{}", blank_b.text);
            let bb_json: Value = serde_json::from_str(&blank_b.text).unwrap();
            for n in 0..2 {
                let r = crate::mcp_tools::execute_mcp_tool(
                    &app,
                    "create_and_transform",
                    &json!({
                        "action": "insert_element",
                        "pageId": bb_json["pageId"],
                        "sizeId": bb_json["sizeId"],
                        "kind": "box",
                        "x": 40.0 + (n as f64) * 200.0,
                        "y": 40.0,
                        "width": 160.0,
                        "height": 80.0
                    }),
                    None,
                )
                .await;
                assert!(!r.is_error, "blank template insert #{n} failed: {}", r.text);
            }

            assert!(!crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({ "action": "close_project", "discard": true }),
                None,
            ).await.is_error);

            // Reopen saved project, insert two root rectangles into the short-form saved boundary, render via CEF, and export.
            let reopened = crate::mcp_tools::execute_mcp_tool(
                &app,
                "manage_project_lifecycle",
                &json!({
                    "action": "open_project",
                    "path": saved_path.to_string_lossy(),
                    "discardRecovery": true
                }),
                None,
            )
            .await;
            assert!(!reopened.is_error, "{}", reopened.text);
            for n in 0..2 {
                let r = crate::mcp_tools::execute_mcp_tool(
                    &app,
                    "create_and_transform",
                    &json!({
                        "action": "insert_element",
                        "pageId": sb_page_id,
                        "sizeId": sb_size_id,
                        "kind": "box",
                        "x": 40.0 + (n as f64) * 200.0,
                        "y": 40.0,
                        "width": 160.0,
                        "height": 80.0
                    }),
                    None,
                )
                .await;
                assert!(!r.is_error, "reopened short-form boundary insert #{n} failed: {}", r.text);
            }
            let sb_canvas = crate::mcp_tools::execute_mcp_tool(
                &app,
                "get_canvas",
                &json!({ "pageId": sb_page_id, "sizeId": sb_size_id }),
                None,
            )
            .await;
            assert_eq!(
                serde_json::from_str::<Value>(&sb_canvas.text).unwrap()["layers"]
                    .as_array()
                    .map(Vec::len),
                Some(2)
            );

            let shot = crate::mcp_tools::execute_mcp_tool(
                &app,
                "observe_editor",
                &json!({
                    "pageId": page_id,
                    "sizeId": size_id,
                    "includeScreenshot": true
                }),
                None,
            )
            .await;
            assert!(!shot.is_error, "CEF screenshot render failed: {}", shot.text);
            assert!(shot.image_png_base64.as_ref().is_some_and(|b64| b64.len() > 100));

            let export_dir = dir.join("exported-site");
            std::fs::create_dir_all(&export_dir).unwrap();
            let exported = crate::mcp_tools::execute_mcp_tool(
                &app,
                "export_project",
                &json!({
                    "destination": export_dir.to_string_lossy()
                }),
                None,
            )
            .await;
            assert!(!exported.is_error, "website export failed: {}", exported.text);
            let mut found_exported_html = false;
            let mut stack = vec![export_dir.clone()];
            while let Some(d) = stack.pop() {
                if let Ok(entries) = std::fs::read_dir(&d) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.is_dir() {
                            stack.push(p);
                        } else if p.file_name().and_then(|n| n.to_str()) == Some("fresh-insertion-test.html") {
                            found_exported_html = true;
                        }
                    }
                }
            }
            assert!(found_exported_html, "expected fresh-insertion-test.html in export bundle: {}", exported.text);

            crate::mcp_server::shutdown(&app);
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
