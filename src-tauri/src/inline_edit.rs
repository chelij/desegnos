#[path = "inline_merge.rs"]
pub(super) mod merge;

use crate::{
    ai_settings::AiSettingsStore,
    native_error::{NativeErrorKind, NativeFailure},
    native_files::{LockExt, NativeResult},
    native_rpc::notify_inline_edit,
    request_log::{self, RequestDetail},
    workspace::Workspace,
};
use desegnos_ai::{
    AuthenticationMethod, CancellationToken, ProviderId,
    inline_agent::{png_to_preview_data_uri, run_tool_turn},
    licensed_images::LicensedImageCatalog,
};
use desegnos_core::{
    Element, ElementKind, ElementLayout, ElementMeta, ElementShadow, ElementSizing, ElementStroke,
    ElementStyle, ElementTextStyle, LicensedImageCandidate, Project, Rect, StyleReferences,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Mutex,
};
use tauri::{AppHandle, Manager, State};
use uuid::Uuid;

const MAX_AGENT_STEPS: usize = 8;

type WorkspaceState<'a> = State<'a, Mutex<Workspace>>;
type SettingsState<'a> = State<'a, Mutex<AiSettingsStore>>;
type InlineState<'a> = State<'a, Mutex<InlineEditState>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineTurn {
    pub role: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InlineEditView {
    pub run_id: Uuid,
    pub project_id: Uuid,
    pub status: String,
    pub created_at: String,
    pub step: String,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub page_id: Option<Uuid>,
    pub size_id: Option<Uuid>,
    pub element_ids: Vec<Uuid>,
    pub changed: bool,
    pub applied_revision: Option<u64>,
    pub(crate) conflicts: std::sync::Arc<[merge::Conflict]>,
    pub history: Vec<InlineTurn>,
}

struct ActiveInlineEdit {
    view: InlineEditView,
    targets: Vec<Uuid>,
    cancel: CancellationToken,
}

#[derive(Default)]
pub struct InlineEditState {
    by_project: HashMap<Uuid, ActiveInlineEdit>,
}

impl InlineEditState {
    fn view(&self, project_id: Uuid) -> Option<InlineEditView> {
        self.by_project.get(&project_id).map(|entry| entry.view.clone())
    }

    pub(crate) fn history_record(&self, project_id: Uuid) -> Option<RequestDetail> {
        self.by_project.get(&project_id).map(|entry| RequestDetail::inline(&entry.view, &entry.targets))
    }
}

pub async fn start_inline_edit(
    app: AppHandle,
    workspace: WorkspaceState<'_>,
    settings: SettingsState<'_>,
    state: InlineState<'_>,
    project_id: Uuid,
    page_id: Option<Uuid>,
    size_id: Option<Uuid>,
    element_ids: Option<Vec<Uuid>>,
    prompt: String,
    history: Option<Vec<InlineTurn>>,
) -> Result<InlineEditView, NativeFailure> {
    NativeErrorKind::Command
        .run_async(async {
            let prompt = prompt.trim().to_owned();
            if prompt.is_empty() {
                return Err("Write what you want changed first.".into());
            }
            if prompt.chars().count() > desegnos_core::limits::MAX_PROMPT_CHARS {
                return Err("This request is too long. Shorten it and try again.".into());
            }
            let (original, scope) = {
                let ws = workspace.locked();
                let project = ws.project()?.clone();
                if project.id != project_id {
                    return Err("The active project changed.".into());
                }
                let scope = ws.inline_edit_scope()?;
                (project, scope)
            };

            let focus_elements = element_ids.unwrap_or_default();
            let anchor_page = page_id
                .or_else(|| {
                    focus_elements
                        .first()
                        .and_then(|id| original.element(*id).map(|(p, _)| p.id))
                })
                .or_else(|| original.pages.first().map(|p| p.id));
            let anchor_size = size_id.or_else(|| {
                anchor_page
                    .and_then(|pid| original.page(pid).ok())
                    .map(|p| p.base_size_id())
            });

            let mut turns = bounded_history(history.unwrap_or_default());
            turns.push(InlineTurn { role: "user".into(), text: prompt });
            let provider_access = {
                let ai = settings.locked();
                if ai.authentication != AuthenticationMethod::ApiKey {
                    Err("Inline edits need an API-key provider in Settings → AI.".to_owned())
                } else {
                    crate::ai_settings::provider_key(ai.provider, ai.settings.local_authentication, &ai.credentials)
                        .map(|key| (ai.provider, ai.settings.clone(), key))
                        .map_err(|_| "Connect an AI API key in Settings → AI first.".to_owned())
                }
            };
            let data = app.state::<crate::data_location::DataDirectory>();

            let cancel = CancellationToken::new();
            let mut initial_view = InlineEditView {
                run_id: Uuid::new_v4(),
                project_id,
                status: "working".into(),
                created_at: crate::native_files::now(),
                step: "Reading canvas…".into(),
                summary: None,
                error: None,
                page_id: anchor_page,
                size_id: anchor_size,
                element_ids: focus_elements.clone(),
                changed: false,
                applied_revision: None,
                conflicts: Default::default(),
                history: turns.clone(),
            };
            {
                let mut guard = state.locked();
                if guard.by_project.get(&project_id).is_some_and(|entry| entry.view.status == "working") {
                    return Err("Wait for the current request to finish, or cancel it first.".into());
                }
                if let Err(error) = &provider_access {
                    initial_view.status = "failed".into();
                    initial_view.step.clear();
                    initial_view.error = Some(error.clone());
                }
                request_log::save(data.path(), &RequestDetail::inline(&initial_view, &focus_elements))?;
                guard.by_project.insert(
                    project_id,
                    ActiveInlineEdit {
                        view: initial_view.clone(),
                        targets: focus_elements.clone(),
                        cancel: cancel.clone(),
                    },
                );
            }
            let Ok((provider, provider_settings, key)) = provider_access else {
                notify_inline_edit(project_id);
                return Ok(initial_view);
            };

            let app_clone = app.clone();
            let run_id = initial_view.run_id;
            tauri::async_runtime::spawn(async move {
                run_inline_agent_loop(
                    app_clone,
                    run_id,
                    original,
                    scope,
                    provider,
                    provider_settings,
                    key,
                    anchor_page,
                    anchor_size,
                    focus_elements,
                    turns,
                    cancel,
                )
                .await;
            });

            Ok(initial_view)
        })
        .await
}

pub fn get_inline_edit(
    state: InlineState<'_>,
    project_id: Uuid,
) -> Result<Option<InlineEditView>, NativeFailure> {
    NativeErrorKind::Command.run(|| -> NativeResult<Option<InlineEditView>> {
        Ok(state.locked().view(project_id))
    })
}

pub fn cancel_inline_edit(
    app: AppHandle,
    state: InlineState<'_>,
    project_id: Uuid,
) -> Result<Option<InlineEditView>, NativeFailure> {
    NativeErrorKind::Command.run(|| -> NativeResult<Option<InlineEditView>> {
        let mut guard = state.locked();
        if let Some(entry) = guard.by_project.get_mut(&project_id) {
            entry.cancel.cancel();
            if entry.view.status == "working" {
                entry.view.status = "cancelled".into();
                entry.view.step = "Cancelled.".into();
                save_result(&app, entry);
                notify_inline_edit(project_id);
            }
            return Ok(Some(entry.view.clone()));
        }
        Ok(None)
    })
}

fn save_result(app: &AppHandle, entry: &mut ActiveInlineEdit) {
    let data = app.state::<crate::data_location::DataDirectory>();
    if let Err(error) = request_log::save(data.path(), &RequestDetail::inline(&entry.view, &entry.targets))
    {
        let warning = format!("Request history could not be saved: {error}");
        let value = entry.view.error.get_or_insert_default();
        if !value.is_empty() { value.push(' '); }
        value.push_str(&warning);
    }
}

fn bounded_history(history: Vec<InlineTurn>) -> Vec<InlineTurn> {
    let mut remaining = 64 * 1024;
    let mut result = Vec::new();
    for turn in history.into_iter().rev().filter(|t| matches!(t.role.as_str(), "user" | "assistant")).take(12) {
        if turn.text.len() > remaining { break; }
        remaining -= turn.text.len();
        result.push(turn);
    }
    result.reverse();
    result
}

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "type": "function",
            "function": {
                "name": "get_canvas",
                "description": "Inspect current layer IDs, names, styles, geometry and content, and receive a preview of the staged page. For changes to page code, check the actual browser render before finishing.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "pageId": { "type": "string", "description": "Optional page UUID; defaults to the active page." }
                    }
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "search_images",
                "description": "Search the public-domain (CC0) image catalogue with a short query. Returns candidate IDs, metadata, and visual preview images so you can inspect the actual pixels before choosing one. Call again with a different query if results do not fit.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Short descriptive search phrase." }
                    },
                    "required": ["query"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "update_layer",
                "description": "Update an editable layer in place. Set kind=button to turn the target into an actual Button, preserving its ID and position. On a code-backed page this also converts simple matching HTML; use a targeted HTML edit for custom markup and patch_css for its styles.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "elementId": { "type": "string" },
                        "kind": { "type": "string", "enum": ["button"], "description": "Change the target into a Button. Omit for text or appearance changes alone." },
                        "name": { "type": "string" },
                        "x": { "type": "number" },
                        "y": { "type": "number" },
                        "width": { "type": "number" },
                        "height": { "type": "number" },
                        "opacity": { "type": "number", "description": "0.0 to 1.0" },
                        "colorFilter": { "type": "string", "enum": ["none", "grayscale", "sepia", "warm", "cool", "invert"], "description": "Optional color filter." },
                        "filterStrength": { "type": "number", "description": "0.0 to 1.0 (defaults to 1.0 when setting colorFilter)." },
                        "fill": { "type": "string", "description": "Hex color like #111111, or empty string to clear." },
                        "radius": { "type": "number", "description": "Corner radius in pixels." },
                        "text": { "type": "string" },
                        "textColor": { "type": "string" },
                        "fontSize": { "type": "number" },
                        "imageId": { "type": "string", "description": "UUID of a verified image from search_images or existing project pictures." },
                        "visible": { "type": "boolean" }
                    },
                    "required": ["elementId"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "add_layer",
                "description": "Add a new editable layer. Choose its real kind, such as button, not a text or box stand-in. Use only when the user asks to add a separate layer, or there is no selected layer. Use behind=true for a new background.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "pageId": { "type": "string" },
                        "kind": { "type": "string", "enum": ["box", "text", "image", "button", "ellipse"] },
                        "name": { "type": "string" },
                        "x": { "type": "number" },
                        "y": { "type": "number" },
                        "width": { "type": "number" },
                        "height": { "type": "number" },
                        "fill": { "type": "string" },
                        "radius": { "type": "number" },
                        "opacity": { "type": "number" },
                        "text": { "type": "string" },
                        "textColor": { "type": "string" },
                        "fontSize": { "type": "number" },
                        "imageId": { "type": "string" },
                        "behind": { "type": "boolean" }
                    },
                    "required": ["pageId", "kind", "x", "y", "width", "height"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "remove_layer",
                "description": "Remove an existing layer by elementId. Never remove unrelated layers (such as logos or headlines) unless explicitly asked.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "elementId": { "type": "string" }
                    },
                    "required": ["elementId"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "read_code",
                "description": "Read the active page's real HTML, CSS, JS, and indexed data-d element tree. Use this before editing animations, hover states, custom CSS, or scripts.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "pageId": { "type": "string", "description": "Optional page UUID; defaults to the active page." },
                        "kind": { "type": "string", "enum": ["all", "html", "css", "js"] }
                    }
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "patch_css",
                "description": "Edit the active page's real styles.css: patch a managed [data-d=\"<selectorId>\"] rule (base or @media breakpoint), append custom CSS such as @keyframes or :hover rules, or perform a targeted find/replace.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "pageId": { "type": "string" },
                        "selectorId": { "type": "string", "description": "Element data-d or UUID to patch in [data-d=\"<id>\"]." },
                        "breakpointMaxWidth": { "type": "integer", "description": "Optional @media (max-width: <N>px) breakpoint." },
                        "declarations": { "type": "object", "description": "CSS property -> value map (or null to remove a property)." },
                        "appendCss": { "type": "string", "description": "Optional layer-scoped CSS or @keyframes. Use the selected layer data-d selector for effects. Use declarations instead of raw CSS for an intentional fill change." },
                        "replace": {
                            "type": "object",
                            "properties": {
                                "find": { "type": "string" },
                                "replaceWith": { "type": "string" }
                            },
                            "required": ["find", "replaceWith"]
                        }
                    }
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "patch_html",
                "description": "Edit the active page's real index.html via targeted find/replace, inserting a new data-d element, or replacing the page HTML.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "pageId": { "type": "string" },
                        "replace": {
                            "type": "object",
                            "properties": {
                                "find": { "type": "string" },
                                "replaceWith": { "type": "string" }
                            },
                            "required": ["find", "replaceWith"]
                        },
                        "insertElement": {
                            "type": "object",
                            "properties": {
                                "parentId": { "type": "string" },
                                "elementId": { "type": "string" },
                                "tag": { "type": "string" },
                                "text": { "type": "string" },
                                "x": { "type": "number" },
                                "y": { "type": "number" },
                                "width": { "type": "number" },
                                "height": { "type": "number" }
                            },
                            "required": ["elementId", "tag"]
                        },
                        "html": { "type": "string" }
                    }
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "patch_js",
                "description": "Edit the active page's real script.js by appending, find/replace, or replacing the script.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "pageId": { "type": "string" },
                        "appendJs": { "type": "string" },
                        "replace": {
                            "type": "object",
                            "properties": {
                                "find": { "type": "string" },
                                "replaceWith": { "type": "string" }
                            },
                            "required": ["find", "replaceWith"]
                        },
                        "js": { "type": "string" }
                    }
                }
            }
        }),
    ]
}

fn find_element_mut<'a>(elements: &'a mut [Element], id: Uuid) -> Option<&'a mut Element> {
    for el in elements {
        if el.id == id {
            return Some(el);
        }
        if let Some(found) = find_element_mut(&mut el.children, id) {
            return Some(found);
        }
    }
    None
}

fn summarize_element(el: &Element) -> Value {
    json!({
        "id": el.id,
        "name": el.name,
        "kind": el.kind,
        "rect": el.rect,
        "visible": el.visible,
        "opacity": el.style.opacity,
        "fill": el.style.fill,
        "text": if el.text.is_empty() { Value::Null } else { json!(el.text) },
        "imageId": el.image,
        "children": el.children.iter().map(summarize_element).collect::<Vec<_>>(),
    })
}

fn canvas_summary_json(project: &Project, page_id: Option<Uuid>) -> Value {
    let pages: Vec<Value> = project
        .pages
        .iter()
        .filter(|p| page_id.is_none_or(|id| p.id == id))
        .map(|p| {
            let base = p.base_size();
            json!({
                "pageId": p.id,
                "name": p.name,
                "width": base.width,
                "height": base.height,
                "background": p.background,
                "hasPageCode": p.code.as_ref().is_some_and(|code| !code.html.trim().is_empty()),
                "layers": p.elements.iter().map(summarize_element).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({ "pages": pages })
}

fn inline_size(page: &desegnos_core::Page, anchor: Option<(Uuid, Uuid)>) -> Uuid {
    anchor.filter(|(id, _)| *id == page.id).map_or_else(|| page.base_size_id(), |(_, size)| size)
}

async fn inline_preview(
    app: &AppHandle,
    project: &Project,
    page_id: Uuid,
    anchor: Option<(Uuid, Uuid)>,
    parts: &mut Vec<Value>,
) -> bool {
    let Ok(page) = project.page(page_id) else { return false };
    let size = inline_size(page, anchor);
    let code_backed = page.code.is_some();
    let preview = if code_backed {
        #[cfg(target_os = "linux")]
        {
            crate::canvas_capture::preview(app.clone(), project.clone(), page_id, size).await.ok()
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = app;
            None
        }
    } else {
        desegnos_core::boundary_png(project, page, size).ok()
    }.and_then(|png| png_to_preview_data_uri(&png, 720));
    let label = match (&preview, code_backed) {
        (Some(_), true) => "Browser preview of the staged page. Editor guides and grids are excluded.",
        (Some(_), false) => "Native layer preview. Editor guides and grids are excluded.",
        (None, true) => "Browser preview unavailable. The rendered page code was not verified.",
        (None, false) => return false,
    };
    parts.push(json!({"type": "text", "text": label}));
    if let Some(preview) = preview {
        parts.push(json!({"type": "image_url", "image_url": {"url": preview, "detail": "low"}}));
        code_backed
    } else {
        false
    }
}

fn unchecked_code_page(
    staged: &Project,
    original: &Project,
    checked_at: &BTreeMap<Uuid, usize>,
    edit: usize,
) -> Option<Uuid> {
    staged.pages.iter()
        .find(|page| checked_at.get(&page.id) != Some(&edit)
            && original.page(page.id).is_ok_and(|before| before.code != page.code))
        .map(|page| page.id)
}

fn update_step(app: &AppHandle, project_id: Uuid, run_id: Uuid, step: impl Into<String>) {
    let state = app.state::<Mutex<InlineEditState>>();
    let mut guard = state.locked();
    if let Some(entry) = guard.by_project.get_mut(&project_id)
        && entry.view.status == "working" && entry.view.run_id == run_id
    {
        entry.view.step = step.into();
    }
    drop(guard);
    notify_inline_edit(project_id);
}

#[allow(clippy::too_many_arguments)]
async fn run_inline_agent_loop(
    app: AppHandle,
    run_id: Uuid,
    original: Project,
    scope: (Uuid, Option<String>),
    provider: ProviderId,
    settings: desegnos_ai::ProviderSettings,
    key: desegnos_ai::ApiKey,
    anchor_page: Option<Uuid>,
    anchor_size: Option<Uuid>,
    focus_elements: Vec<Uuid>,
    mut turns: Vec<InlineTurn>,
    cancel: CancellationToken,
) {
    let project_id = original.id;
    let mut staged = original.clone();
    let mut touched_elements: Vec<Uuid> = focus_elements.clone();
    let mut found_images: BTreeMap<Uuid, LicensedImageCandidate> = BTreeMap::new();
    let mut seen_image_ids: BTreeSet<Uuid> = BTreeSet::new();
    let tools = tool_definitions();

    let system = "You are an inline visual canvas editor inside Desegnos. \
The user invoked you directly on their design (like Cursor Cmd+K). \
Use the provided tools to inspect the canvas, search for public-domain images if needed, and make clean, direct edits to the layers. \
Rules:\n\
- Never invent image IDs or URLs; only use imageId values returned by search_images or already present in the project.\n\
- Never replace an image layer with a text box or placeholder prompt.\n\
- When search_images returns previews, inspect the actual pixels; if none fit well, call search_images again with a different, more specific query until you find a good match.\n\
- Preserve unrelated layers (such as logos, portraits, or headlines) unless the user asks to change them.\n\
- Return actual editable design elements matching the canvas. Use nearby elements as the style reference: match the palette, type, spacing, and existing components. Do not use loose text or a decorative box to stand in for a requested control.\n\
- When a layer is selected, edit it first. Preserve its ID, position, size, stacking order, and fill unless asked to change them. Apply effects to that layer, not the page or a substitute. A moving background pattern should use the existing layer without copying its fill into the effect CSS.\n\
- If the selected layer cannot support the request, replace it in place with the right editable type. Keep its ID and geometry. Convert a placeholder to a real Button with update_layer kind=button. If explicitly asked to add a separate layer, keep the original. Do not invent download URLs.\n\
- In HTML-backed areas, keep edits selectable, preserve the target data-d or data-desegnos-id, and use real semantic elements: a button for a visual control or an anchor with a destination for a link. Match existing controls with scoped CSS. Do not replace a working control with text during visual refinement.\n\
- Pages are backed by real HTML, CSS, and JS (`read_code`, `patch_css`, `patch_html`, `patch_js`). Use these code tools for CSS animations (`@keyframes` + `animation`), `:hover` transitions, custom styling, or interactive scripts.\n\
- After editing page code, use get_canvas to inspect the staged browser render. Check that you can see the requested result, not just that a patch succeeded. Fix CSS that overrides or hides the result. A still image cannot prove motion or interactions.\n\
- When finished, reply with one brief, plain-English sentence describing what you changed (or why you couldn't).";

    let mut messages: Vec<Value> = vec![json!({"role": "system", "content": system})];

    let canvas_json = canvas_summary_json(&staged, anchor_page);
    let context_note = format!(
        "Current canvas state:\n{}\nFocused page: {:?}\nSelected edit targets (layer IDs): {:?}",
        serde_json::to_string(&canvas_json).unwrap_or_default(),
        anchor_page,
        focus_elements
    );
    let (prior_turns, latest_turn) = if turns.len() > 1 {
        (&turns[..turns.len() - 1], turns.last())
    } else {
        (&[][..], turns.first())
    };
    for turn in prior_turns {
        messages.push(json!({"role": turn.role, "content": turn.text}));
    }
    let mut current_user_parts = vec![json!({"type": "text", "text": context_note})];
    let anchor = anchor_page.zip(anchor_size);
    if let Some(pid) = anchor_page {
        inline_preview(&app, &staged, pid, anchor, &mut current_user_parts).await;
    }
    if let Some(latest) = latest_turn {
        current_user_parts.push(json!({"type": "text", "text": format!("User request: {}", latest.text)}));
    }
    messages.push(json!({"role": "user", "content": current_user_parts}));

    let mut final_summary: Option<String> = None;
    let mut failure: Option<String> = None;
    let mut last_finish_reason: Option<String> = None;
    let mut trace_steps: Vec<Value> = Vec::new();
    let mut edit = 0;
    let mut checked_at = BTreeMap::new();

    for step_idx in 0..MAX_AGENT_STEPS {
        if cancel.is_cancelled() {
            return;
        }
        update_step(
            &app,
            project_id,
            run_id,
            if step_idx == 0 {
                "Thinking…"
            } else {
                "Refining design…"
            },
        );
        let turn = match run_tool_turn(provider, &settings, &key, &messages, &tools, &cancel).await
        {
            Ok(turn) => turn,
            Err(err) => {
                if cancel.is_cancelled() {
                    return;
                }
                trace_steps.push(json!({"step": step_idx, "error": err}));
                failure = Some(err);
                break;
            }
        };
        last_finish_reason = turn.finish_reason.clone();
        trace_steps.push(json!({
            "step": step_idx,
            "finishReason": turn.finish_reason,
            "content": turn.content,
            "toolCalls": turn.tool_calls.iter().map(|c| json!({"name": c.name, "arguments": c.arguments})).collect::<Vec<_>>(),
        }));

        if turn.tool_calls.is_empty() {
            if cfg!(target_os = "linux")
                && let Some(page) = unchecked_code_page(&staged, &original, &checked_at, edit)
            {
                update_step(&app, project_id, run_id, "Checking the result in Preview…");
                let mut previews = Vec::new();
                if !inline_preview(&app, &staged, page, anchor, &mut previews).await {
                    failure = Some("No changes applied. Desegnos couldn’t render the edited page to check it.".into());
                    break;
                }
                checked_at.insert(page, edit);
                if let Some(text) = turn.content {
                    messages.push(json!({"role": "assistant", "content": text}));
                }
                previews.push(json!({"type": "text", "text": "Check this actual browser preview against the request. If the requested result is not visible, correct the page code and check again. Otherwise finish."}));
                messages.push(json!({"role": "user", "content": previews}));
                continue;
            }
            final_summary = turn.content;
            break;
        }

        let assistant_tool_calls: Vec<Value> = turn
            .tool_calls
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "type": "function",
                    "function": {"name": c.name, "arguments": c.arguments}
                })
            })
            .collect();
        messages.push(json!({
            "role": "assistant",
            "content": turn.content,
            "tool_calls": assistant_tool_calls,
        }));

        let mut follow_up_previews: Vec<Value> = Vec::new();
        for call in &turn.tool_calls {
            if cancel.is_cancelled() {
                return;
            }
            let args: Value = serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));
            let tool_output = match call.name.as_str() {
                "get_canvas" => {
                    update_step(&app, project_id, run_id, "Inspecting canvas…");
                    let pid = args["pageId"]
                        .as_str()
                        .and_then(|s| Uuid::parse_str(s).ok())
                        .or(anchor_page);
                    if let Some(pid) = pid
                        && inline_preview(&app, &staged, pid, anchor, &mut follow_up_previews).await
                    {
                        checked_at.insert(pid, edit);
                    }
                    serde_json::to_string(&canvas_summary_json(&staged, pid)).unwrap_or_default()
                }
                "search_images" => {
                    let query = args["query"].as_str().unwrap_or_default().trim().to_owned();
                    update_step(&app, project_id, run_id, format!("Searching images: {query}…"));
                    let catalog = LicensedImageCatalog::new();
                    let found = catalog
                        .search_terms(std::slice::from_ref(&query), &seen_image_ids, &cancel)
                        .await;
                    let mut rows = Vec::new();
                    for item in found {
                        seen_image_ids.insert(item.id);
                        if let Ok(preview) = item.preview_data_uri() {
                            follow_up_previews.push(json!({
                                "type": "text",
                                "text": format!("Image candidate {} — \"{}\" ({})", item.id, item.title, item.creator)
                            }));
                            follow_up_previews.push(json!({
                                "type": "image_url",
                                "image_url": {"url": preview, "detail": "low"}
                            }));
                        }
                        rows.push(json!({
                            "imageId": item.id,
                            "title": item.title,
                            "creator": item.creator,
                            "license": item.license,
                        }));
                        found_images.insert(item.id, item);
                    }
                    json!({"query": query, "results": rows}).to_string()
                }
                "update_layer" => {
                    update_step(&app, project_id, run_id, "Updating layer…");
                    match layer_tool_args(args, &focus_elements, &touched_elements) {
                        Ok(args) => apply_update_layer(&mut staged, &args, anchor_page, &found_images, &mut touched_elements),
                        Err(error) => json!({"error": error}).to_string(),
                    }
                }
                "add_layer" => {
                    update_step(&app, project_id, run_id, "Adding layer…");
                    apply_add_layer(&mut staged, &args, anchor_page, &found_images, &mut touched_elements)
                }
                "remove_layer" => {
                    update_step(&app, project_id, run_id, "Removing layer…");
                    let id = layer_tool_args(args, &focus_elements, &touched_elements)
                        .and_then(|args| args["elementId"].as_str().and_then(|s| Uuid::parse_str(s).ok()).ok_or("Layer not found."));
                    match id {
                        Ok(id) if remove_element_from_project(&mut staged, id) => {
                            touched_elements.retain(|existing| *existing != id);
                            json!({"ok": true, "removed": id}).to_string()
                        }
                        Err(error) => json!({"error": error}).to_string(),
                        _ => json!({"error": "Layer not found."}).to_string(),
                    }
                }
                "read_code" => {
                    update_step(&app, project_id, run_id, "Reading page code…");
                    apply_read_code(&staged, &args, anchor_page)
                }
                "patch_css" => {
                    update_step(&app, project_id, run_id, "Patching CSS…");
                    apply_patch_css(&mut staged, &args, anchor_page, &focus_elements)
                }
                "patch_html" => {
                    update_step(&app, project_id, run_id, "Patching HTML…");
                    apply_patch_html(&mut staged, &args, anchor_page)
                }
                "patch_js" => {
                    update_step(&app, project_id, run_id, "Patching JS…");
                    apply_patch_js(&mut staged, &args, anchor_page)
                }
                other => json!({"error": format!("Unknown tool {other}")}).to_string(),
            };
            if matches!(call.name.as_str(), "update_layer" | "add_layer" | "remove_layer" | "patch_css" | "patch_html" | "patch_js")
                && serde_json::from_str::<Value>(&tool_output).is_ok_and(|value| value["ok"] == true)
            {
                edit += 1;
            }
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call.id,
                "content": tool_output,
            }));
        }
        if !follow_up_previews.is_empty() {
            messages.push(json!({"role": "user", "content": follow_up_previews}));
        }
    }

    if cancel.is_cancelled() {
        return;
    }

    let state = app.state::<Mutex<InlineEditState>>();
    let mut guard = state.locked();
    let Some(entry) = guard.by_project.get_mut(&project_id)
        .filter(|entry| entry.view.run_id == run_id && entry.view.status == "working")
    else {
        return;
    };

    let code_changed = staged.pages.iter().any(|page| {
        original.page(page.id).is_ok_and(|before| before.code != page.code)
    });
    if failure.is_none() && code_changed && cfg!(target_os = "linux")
        && final_summary.is_none()
    {
        failure = Some("No changes applied. The AI ran out of steps before confirming the rendered page.".into());
    }
    let staged_changes = staged != original;
    let result = if failure.is_none() && staged_changes {
        let ws = app.state::<Mutex<Workspace>>();
        ws.locked().commit_inline_edit(&original, &staged, &scope)
    } else {
        Ok(merge::Outcome { revision: None, conflicts: vec![] })
    };
    let (applied_revision, conflicts, commit_error) = match result {
        Ok(outcome) => (outcome.revision, outcome.conflicts, None),
        Err(error) => (None, vec![], Some(error)),
    };
    let changed = applied_revision.is_some();
    let final_error = failure.or(commit_error).or_else(|| {
        if !staged_changes && final_summary.is_none() {
            match last_finish_reason.as_deref() {
                Some("length") => Some(
                    "The AI ran out of output tokens before making an edit. Try raising Max output tokens in Settings → AI or simplifying the request."
                        .into(),
                ),
                Some(_) | None => Some("No changes were made.".into()),
            }
        } else {
            None
        }
    });
    let summary = if !conflicts.is_empty() {
        if changed {
            Some("Applied changes that could merge.".into())
        } else {
            Some("Review the conflicting changes.".into())
        }
    } else {
        final_summary.or_else(|| {
            if changed {
                Some(if code_changed {
                    "Page code updated. Check Preview to see the result."
                } else {
                    "Updated canvas."
                }.into())
            } else if staged_changes && final_error.is_none() {
                Some("The requested changes are already on the canvas.".into())
            } else {
                None
            }
        })
    };
    if let Ok(dir) = app.path().app_data_dir() {
        let trace_dir = dir.join("generation").join(project_id.to_string());
        let _ = std::fs::create_dir_all(&trace_dir);
        let trace = json!({
            "model": settings.model,
            "changed": changed,
            "stagedChanges": staged_changes,
            "conflicts": &conflicts,
            "summary": summary,
            "error": final_error,
            "finishReason": last_finish_reason,
            "steps": trace_steps,
        });
        if let Ok(bytes) = serde_json::to_vec_pretty(&trace) {
            let _ = std::fs::write(trace_dir.join("inline-last.json"), bytes);
        }
    }
    if let Some(ref text) = summary {
        turns.push(InlineTurn {
            role: "assistant".into(),
            text: text.clone(),
        });
    }

    entry.view.status = if final_error.is_some() {
        "failed".into()
    } else if changed {
        "applied".into()
    } else if !conflicts.is_empty() {
        "review".into()
    } else {
        "message".into()
    };
    entry.view.step = String::new();
    entry.view.summary = summary;
    entry.view.error = final_error;
    entry.view.changed = changed;
    entry.view.applied_revision = applied_revision;
    entry.view.conflicts = conflicts.into();
    entry.view.element_ids = touched_elements;
    entry.view.history = turns;
    save_result(&app, entry);
    drop(guard);
    notify_inline_edit(project_id);
}

fn ensure_image_in_project(
    project: &mut Project,
    image_id: Uuid,
    found_images: &BTreeMap<Uuid, LicensedImageCandidate>,
) -> Result<(), String> {
    if project.pictures.contains_key(&image_id) {
        return Ok(());
    }
    let Some(candidate) = found_images.get(&image_id) else {
        return Err(format!("Image {image_id} was not returned by search_images and is not in the project."));
    };
    project.pictures.insert(image_id, candidate.data_uri.clone().into());
    Ok(())
}

fn remove_element_from_list(elements: &mut Vec<Element>, id: Uuid) -> bool {
    if let Some(pos) = elements.iter().position(|e| e.id == id) {
        elements.remove(pos);
        return true;
    }
    for el in elements {
        if remove_element_from_list(&mut el.children, id) {
            return true;
        }
    }
    false
}

fn remove_element_from_project(project: &mut Project, id: Uuid) -> bool {
    project
        .pages
        .iter_mut()
        .any(|page| remove_element_from_list(&mut page.elements, id))
}

fn layer_tool_args(
    mut args: Value,
    selected: &[Uuid],
    touched: &[Uuid],
) -> Result<Value, &'static str> {
    if selected.is_empty() {
        return Ok(args);
    }
    let error = "Edit a selected layer by its elementId.";
    if args.get("elementId").is_none() && let [id] = selected {
        let Some(fields) = args.as_object_mut() else { return Err(error); };
        fields.insert("elementId".into(), json!(id));
    }
    let id = args["elementId"].as_str()
        .and_then(|text| Uuid::parse_str(text).ok()).ok_or(error)?;
    if !selected.contains(&id) && !touched.contains(&id) {
        return Err(error);
    }
    Ok(args)
}

fn apply_update_layer(
    project: &mut Project,
    args: &Value,
    anchor_page: Option<Uuid>,
    found_images: &BTreeMap<Uuid, LicensedImageCandidate>,
    touched: &mut Vec<Uuid>,
) -> String {
    let Some(id) = args["elementId"].as_str().and_then(|s| Uuid::parse_str(s).ok()) else {
        return json!({"error": "Missing or invalid elementId."}).to_string();
    };
    if let Some(kind) = args.get("kind") {
        if kind.as_str() != Some("button") || args.get("imageId").is_some() {
            return json!({"error": "Use kind=button without imageId to convert a layer."}).to_string();
        }
        let layer = project.element(id);
        if layer.as_ref().is_some_and(|(_, el)| {
            !matches!(el.kind, ElementKind::Box | ElementKind::Text | ElementKind::Button)
                || el.locked || el.link.is_some() || el.url.is_some() || !el.children.is_empty()
                || !el.layout.is_free()
                || el.overrides.values().any(|over| {
                    over.layout.as_ref().is_some_and(|layout| !layout.is_free())
                })
        }) {
            return json!({"error": "This layer cannot be converted directly. Keep its existing content and use a targeted edit."}).to_string();
        }
        let page_id = layer.as_ref().map(|(page, _)| page.id).or(anchor_page);
        let Some(page) = page_id.and_then(|page_id| project.pages.iter_mut().find(|p| p.id == page_id)) else {
            return json!({"error": "Layer not found."}).to_string();
        };
        if let Some(code) = page.code.as_mut().filter(|code| !code.html.trim().is_empty()) {
            match desegnos_core::code_button_replacement(code, page.output, &id.to_string(), args["text"].as_str()) {
                Ok(html) => code.html = html,
                Err(error) => return json!({"error": error.to_string()}).to_string(),
            }
            if find_element_mut(&mut page.elements, id).is_none() {
                if !touched.contains(&id) { touched.push(id); }
                return json!({"ok": true, "elementId": id, "kind": "button"}).to_string();
            }
        }
        let Some(el) = find_element_mut(&mut page.elements, id) else {
            return json!({"error": "Layer not found."}).to_string();
        };
        for over in el.overrides.values_mut() {
            over.layout = None;
        }
        el.kind = ElementKind::Button;
    }
    if let Some(image_str) = args["imageId"].as_str() {
        let Ok(image_id) = Uuid::parse_str(image_str) else {
            return json!({"error": "Invalid imageId UUID."}).to_string();
        };
        if let Err(err) = ensure_image_in_project(project, image_id, found_images) {
            return json!({"error": err}).to_string();
        }
    }
    let Some(el) = project
        .pages
        .iter_mut()
        .find_map(|page| find_element_mut(&mut page.elements, id))
    else {
        return json!({"error": "Layer not found."}).to_string();
    };
    let prior_style = args.get("kind").map(|_| el.style.clone());
    if let Some(name) = args["name"].as_str() {
        el.name = Some(name.chars().take(120).collect());
    }
    if let Some(x) = args["x"].as_f64() { el.rect.x = x; }
    if let Some(y) = args["y"].as_f64() { el.rect.y = y; }
    if let Some(w) = args["width"].as_f64() { el.rect.width = w.max(1.0); }
    if let Some(h) = args["height"].as_f64() { el.rect.height = h.max(1.0); }
    if let Some(opacity) = args["opacity"].as_f64() {
        el.style.opacity = opacity.clamp(0.0, 1.0);
    }
    if let Some(filter_str) = args["colorFilter"].as_str() {
        if filter_str.eq_ignore_ascii_case("none") || filter_str.trim().is_empty() {
            el.style.color_filter = None;
        } else if let Some(kind) = desegnos_core::ColorFilterKind::parse(filter_str) {
            let strength = args["filterStrength"]
                .as_f64()
                .map(|v| v.clamp(0.0, 1.0))
                .unwrap_or_else(|| {
                    el.style
                        .color_filter
                        .map_or(1.0, |existing| existing.strength)
                });
            el.style.color_filter = Some(desegnos_core::ColorFilter { kind, strength });
        }
    } else if let Some(strength) = args["filterStrength"].as_f64()
        && let Some(filter) = &mut el.style.color_filter
    {
        filter.strength = strength.clamp(0.0, 1.0);
    }
    if let Some(fill) = args["fill"].as_str() {
        el.style.fill = (!fill.trim().is_empty()).then(|| fill.trim().to_owned());
    }
    if let Some(radius) = args["radius"].as_f64() {
        el.style.radius = radius.max(0.0);
    }
    if let Some(text) = args["text"].as_str() {
        el.text = text.to_owned();
    }
    if let Some(color) = args["textColor"].as_str() {
        el.style.text_style.color = color.trim().to_owned();
    }
    if let Some(size) = args["fontSize"].as_f64() {
        el.style.text_style.size = size.clamp(6.0, 400.0);
    }
    if let Some(prior) = prior_style {
        for style in el.overrides.values_mut().filter(|over| over.automatic).filter_map(|over| over.style.as_mut()) {
            if style.fill == prior.fill { style.fill.clone_from(&el.style.fill); }
            if style.radius == prior.radius { style.radius = el.style.radius; }
            if style.text_style.color == prior.text_style.color {
                style.text_style.color.clone_from(&el.style.text_style.color);
            }
            if style.text_style.size == prior.text_style.size {
                style.text_style.size = el.style.text_style.size;
            }
        }
    }
    if let Some(visible) = args["visible"].as_bool() {
        el.visible = visible;
    }
    if let Some(image_str) = args["imageId"].as_str()
        && let Ok(image_id) = Uuid::parse_str(image_str)
    {
        el.image = Some(image_id);
        el.kind = ElementKind::Image;
    }
    if !touched.contains(&id) {
        touched.push(id);
    }
    json!({"ok": true, "elementId": id}).to_string()
}

fn apply_add_layer(
    project: &mut Project,
    args: &Value,
    anchor_page: Option<Uuid>,
    found_images: &BTreeMap<Uuid, LicensedImageCandidate>,
    touched: &mut Vec<Uuid>,
) -> String {
    let Some(page_id) = args["pageId"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .or(anchor_page)
    else {
        return json!({"error": "No target pageId."}).to_string();
    };
    let kind = match args["kind"].as_str().unwrap_or("box") {
        "text" => ElementKind::Text,
        "image" => ElementKind::Image,
        "button" => ElementKind::Button,
        "ellipse" => ElementKind::Ellipse,
        _ => ElementKind::Box,
    };
    let image = if let Some(image_str) = args["imageId"].as_str() {
        let Ok(image_id) = Uuid::parse_str(image_str) else {
            return json!({"error": "Invalid imageId UUID."}).to_string();
        };
        if let Err(err) = ensure_image_in_project(project, image_id, found_images) {
            return json!({"error": err}).to_string();
        }
        Some(image_id)
    } else {
        None
    };
    let rect = Rect {
        x: args["x"].as_f64().unwrap_or(0.0),
        y: args["y"].as_f64().unwrap_or(0.0),
        width: args["width"].as_f64().unwrap_or(200.0).max(1.0),
        height: args["height"].as_f64().unwrap_or(100.0).max(1.0),
    };
    let mut style = ElementStyle {
        artwork_transform: None,
        flip_x: false,
        flip_y: false,
        sizing: ElementSizing::default(),
        padding: None,
        references: StyleReferences::default(),
        fill: None,
        stroke: ElementStroke {
            color: None,
            width: 0.0,
        },
        radius: 0.0,
        opacity: 1.0,
        color_filter: None,
        shadow: ElementShadow {
            x: 0.0,
            y: 0.0,
            blur: 0.0,
            color: None,
        },
        text_style: ElementTextStyle::default(),
    };
    if let Some(fill) = args["fill"].as_str().filter(|s| !s.trim().is_empty()) {
        style.fill = Some(fill.trim().to_owned());
    }
    if let Some(radius) = args["radius"].as_f64() {
        style.radius = radius.max(0.0);
    }
    if let Some(opacity) = args["opacity"].as_f64() {
        style.opacity = opacity.clamp(0.0, 1.0);
    }
    if let Some(color) = args["textColor"].as_str().filter(|s| !s.trim().is_empty()) {
        style.text_style.color = color.trim().to_owned();
    }
    if let Some(size) = args["fontSize"].as_f64() {
        style.text_style.size = size.clamp(6.0, 400.0);
    }
    let id = Uuid::new_v4();
    let element = Element {
        id,
        kind,
        name: args["name"].as_str().map(|s| s.chars().take(120).collect()),
        link: None,
        rect,
        rotation: 0.0,
        visible: true,
        locked: false,
        style,
        text: args["text"].as_str().unwrap_or_default().to_owned(),
        image,
        url: None,
        layout: ElementLayout::Free,
        overrides: BTreeMap::new(),
        children: vec![],
        meta: ElementMeta::default(),
    };
    let behind = args["behind"].as_bool().unwrap_or(false);
    let Some(page) = project.pages.iter_mut().find(|p| p.id == page_id) else {
        return json!({"error": "Page not found."}).to_string();
    };
    if behind {
        page.elements.insert(0, element);
    } else {
        page.elements.push(element);
    }
    touched.push(id);
    json!({"ok": true, "elementId": id, "pageId": page_id}).to_string()
}

fn resolve_target_page_id(project: &Project, args: &Value, anchor_page: Option<Uuid>) -> Option<Uuid> {
    args["pageId"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .or(anchor_page)
        .or(Some(project.home_page_id))
        .filter(|id| project.pages.iter().any(|p| p.id == *id))
        .or_else(|| project.pages.first().map(|p| p.id))
}

fn ensure_page_code_mut(project: &mut Project, page_id: Uuid) -> Result<&mut desegnos_core::PageCode, String> {
    let needs_gen = project
        .pages
        .iter()
        .find(|p| p.id == page_id)
        .ok_or_else(|| "Page not found.".to_owned())?
        .code
        .is_none();
    if needs_gen {
        let generated = desegnos_core::generate_page_code(project, page_id)
            .map_err(|e| format!("Could not generate page code: {e}"))?;
        if let Some(page) = project.pages.iter_mut().find(|p| p.id == page_id) {
            page.code = Some(generated);
        }
    }
    project
        .pages
        .iter_mut()
        .find(|p| p.id == page_id)
        .and_then(|p| p.code.as_mut())
        .ok_or_else(|| "Page not found.".to_owned())
}

fn apply_read_code(project: &Project, args: &Value, anchor_page: Option<Uuid>) -> String {
    let Some(page_id) = resolve_target_page_id(project, args, anchor_page) else {
        return json!({"error": "No page available."}).to_string();
    };
    let output = match project.pages.iter().find(|p| p.id == page_id) {
        Some(p) => p.output,
        None => return json!({"error": "Page not found."}).to_string(),
    };
    let code = match project.page(page_id).ok().and_then(|page| page.code.clone()) {
        Some(code) => code,
        None => match desegnos_core::generate_page_code(project, page_id) {
            Ok(code) => code,
            Err(err) => return json!({"error": err.to_string()}).to_string(),
        },
    };
    let index = desegnos_core::index_page_code(&code, output);
    let kind = args["kind"].as_str().unwrap_or("all");
    match kind {
        "html" => json!({"pageId": page_id, "html": code.html, "index": index}).to_string(),
        "css" => json!({"pageId": page_id, "css": code.css, "breakpoints": index.breakpoints}).to_string(),
        "js" => json!({"pageId": page_id, "js": code.js}).to_string(),
        _ => json!({
            "pageId": page_id,
            "html": code.html,
            "css": code.css,
            "js": code.js,
            "index": index,
        })
        .to_string(),
    }
}

fn apply_text_replace(target: &mut String, replace: &Value, label: &str) -> Result<bool, String> {
    let Some(obj) = replace.as_object() else {
        return Ok(false);
    };
    let find = obj
        .get("find")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let replace_with = obj
        .get("replaceWith")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if find.is_empty() {
        return Err(format!("replace.find in {label} cannot be empty."));
    }
    if !target.contains(find) {
        return Err(format!("Target snippet not found in {label}."));
    }
    *target = target.replacen(find, replace_with, 1);
    Ok(true)
}

fn apply_patch_css(project: &mut Project, args: &Value, anchor_page: Option<Uuid>, selected: &[Uuid]) -> String {
    let Some(page_id) = resolve_target_page_id(project, args, anchor_page) else {
        return json!({"error": "No page available."}).to_string();
    };
    let Ok(page) = project.page(page_id) else {
        return json!({"error": "Page not found."}).to_string();
    };
    let mut code = match page.code.clone().map_or_else(
        || desegnos_core::generate_page_code(project, page_id),
        Ok,
    ) {
        Ok(code) => code,
        Err(error) => return json!({"error": error.to_string()}).to_string(),
    };
    let mut css = code.css.clone();
    let mut changed = false;
    if let Some(replace) = args.get("replace") {
        match apply_text_replace(&mut css, replace, "styles.css") {
            Ok(did) => changed |= did,
            Err(err) => return json!({"error": err}).to_string(),
        }
    }
    if let Some(append) = args["appendCss"].as_str()
        && !append.trim().is_empty()
    {
        if !css.is_empty() && !css.ends_with('\n') {
            css.push('\n');
        }
        css.push_str(append.trim());
        css.push('\n');
        changed = true;
    }
    if css != code.css
        && let Err(error) = desegnos_core::check_layer_css(&code.css, &css, selected)
    {
        return json!({"error": error.to_string()}).to_string();
    }
    if let Some(selector_id) = args["selectorId"].as_str().filter(|s| !s.is_empty())
        && let Some(map) = args["declarations"].as_object()
    {
        if !selected.is_empty() && !selected.iter().any(|id| selector_id == id.to_string()) {
            return json!({"error": "Use the selected layer ID as selectorId."}).to_string();
        }
        let mut decls = BTreeMap::new();
        for (prop, val) in map {
            if val.is_null() {
                decls.insert(prop.clone(), None);
            } else if let Some(s) = val.as_str() {
                decls.insert(prop.clone(), Some(s.to_owned()));
            } else {
                decls.insert(prop.clone(), Some(val.to_string()));
            }
        }
        let bp = args["breakpointMaxWidth"].as_u64().map(|v| v as u32);
        css = desegnos_core::patch_managed_css(&css, selector_id, bp, &decls);
        changed = true;
    }
    if !changed {
        return json!({"error": "Provide selectorId+declarations, appendCss, or replace."}).to_string();
    }
    let length = css.len();
    code.css = css;
    project.pages.iter_mut().find(|page| page.id == page_id).expect("page was checked").code = Some(code);
    json!({"ok": true, "pageId": page_id, "cssLength": length}).to_string()
}

fn apply_patch_html(project: &mut Project, args: &Value, anchor_page: Option<Uuid>) -> String {
    let Some(page_id) = resolve_target_page_id(project, args, anchor_page) else {
        return json!({"error": "No page available."}).to_string();
    };
    let output = match project.pages.iter().find(|p| p.id == page_id) {
        Some(p) => p.output,
        None => return json!({"error": "Page not found."}).to_string(),
    };
    let code = match ensure_page_code_mut(project, page_id) {
        Ok(code) => code,
        Err(err) => return json!({"error": err}).to_string(),
    };
    let mut changed = false;
    if let Some(full_html) = args["html"].as_str() {
        code.html = full_html.to_owned();
        changed = true;
    }
    if let Some(replace) = args.get("replace") {
        match apply_text_replace(&mut code.html, replace, "index.html") {
            Ok(did) => changed |= did,
            Err(err) => return json!({"error": err}).to_string(),
        }
    }
    if let Some(ins) = args.get("insertElement").and_then(Value::as_object) {
        let Some(element_id) = ins.get("elementId").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return json!({"error": "insertElement.elementId is required."}).to_string();
        };
        let tag = ins.get("tag").and_then(Value::as_str).unwrap_or("div");
        let text = ins.get("text").and_then(Value::as_str).unwrap_or_default();
        let parent_id = ins.get("parentId").and_then(Value::as_str);
        let rect = Rect {
            x: ins.get("x").and_then(Value::as_f64).unwrap_or(0.),
            y: ins.get("y").and_then(Value::as_f64).unwrap_or(0.),
            width: ins.get("width").and_then(Value::as_f64).unwrap_or(200.),
            height: ins.get("height").and_then(Value::as_f64).unwrap_or(48.),
        };
        if let Err(err) = desegnos_core::insert_code_element(code, output, parent_id, element_id, tag, text, rect) {
            return json!({"error": err.to_string()}).to_string();
        }
        changed = true;
    }
    if !changed {
        return json!({"error": "Provide replace, insertElement, or html."}).to_string();
    }
    json!({"ok": true, "pageId": page_id, "htmlLength": code.html.len()}).to_string()
}

fn apply_patch_js(project: &mut Project, args: &Value, anchor_page: Option<Uuid>) -> String {
    let Some(page_id) = resolve_target_page_id(project, args, anchor_page) else {
        return json!({"error": "No page available."}).to_string();
    };
    let code = match ensure_page_code_mut(project, page_id) {
        Ok(code) => code,
        Err(err) => return json!({"error": err}).to_string(),
    };
    let mut changed = false;
    if let Some(full_js) = args["js"].as_str() {
        code.js = full_js.to_owned();
        changed = true;
    }
    if let Some(replace) = args.get("replace") {
        match apply_text_replace(&mut code.js, replace, "script.js") {
            Ok(did) => changed |= did,
            Err(err) => return json!({"error": err}).to_string(),
        }
    }
    if let Some(append) = args["appendJs"].as_str()
        && !append.trim().is_empty()
    {
        if !code.js.is_empty() && !code.js.ends_with('\n') {
            code.js.push('\n');
        }
        code.js.push_str(append.trim());
        code.js.push('\n');
        changed = true;
    }
    if !changed {
        return json!({"error": "Provide appendJs, replace, or js."}).to_string();
    }
    json!({"ok": true, "pageId": page_id, "jsLength": code.js.len()}).to_string()
}

include!(concat!(env!("OUT_DIR"), "/gpui_rpc_inline_edit.rs"));

#[cfg(test)]
mod code_tool_tests {
    use super::*;
    use desegnos_core::{Appearance, ElementKind, Viewport, empty_element};

    #[test]
    fn button_conversion_keeps_the_layer_identity_and_uses_a_real_control_in_both_canvases() {
        let mut project = Project::new(
            "Control test".into(),
            Viewport { width: 1440, height: 900 },
            Appearance::Dark,
        ).unwrap();
        let page_id = project.home_page_id;
        let rect = Rect { x: 160., y: 180., width: 144., height: 44. };
        let mut target = empty_element(ElementKind::Box, rect);
        let id = target.id;
        let size = project.pages[0].base_size_id();
        let size_rect = Rect { width: 110., ..rect };
        target.overrides.insert(size, desegnos_core::ElementOverride {
            automatic: true,
            rect: Some(size_rect),
            layout: Some(ElementLayout::Free),
            style: Some(target.style.clone()),
            ..Default::default()
        });
        let mut sibling = empty_element(ElementKind::Text, rect);
        sibling.text = "Unrelated heading".into();
        project.pages[0].elements = vec![target, sibling.clone()].into();

        for code_backed in [false, true] {
            let mut updated = project.clone();
            let css = code_backed.then(|| {
                let code = desegnos_core::generate_page_code(&updated, page_id).unwrap();
                let css = code.css.clone();
                updated.pages[0].code = Some(code);
                css
            });
            let original = updated.clone();
            let rejected: Value = serde_json::from_str(&apply_update_layer(
                &mut updated, &json!({"elementId": id, "kind": "button", "imageId": Uuid::new_v4()}),
                Some(page_id), &BTreeMap::new(), &mut vec![],
            )).unwrap();
            assert!(rejected["error"].is_string());
            assert_eq!(updated, original);

            let mut touched = vec![];
            let outcome: Value = serde_json::from_str(&apply_update_layer(
                &mut updated, &json!({"elementId": id, "kind": "button", "text": "Download & save", "fill": "#2771c4", "radius": 8}),
                Some(page_id), &BTreeMap::new(), &mut touched,
            )).unwrap();
            assert_eq!(outcome["ok"], true);
            let layer = &updated.pages[0].elements[0];
            assert_eq!((layer.id, &layer.kind, layer.rect), (id, &ElementKind::Button, rect));
            assert_eq!(layer.overrides[&size].rect, Some(size_rect));
            assert!(layer.overrides[&size].layout.is_none());
            let style = layer.overrides[&size].style.as_ref().unwrap();
            assert_eq!(style.fill.as_deref(), Some("#2771c4"));
            assert_eq!(style.radius, 8.);
            assert_eq!(updated.pages[0].elements[1..], [sibling.clone()]);
            assert_eq!(touched, [id]);
            let (merged, conflicts) = merge::merge(&original, &original, &updated).unwrap();
            assert!(conflicts.is_empty());
            let mut session = desegnos_core::Session::new(original.clone()).unwrap();
            session.commit_external_edit(original.revision, merged, "Convert button").unwrap();
            let doc = desegnos_core::CanvasDocument::for_editor_page(session.project(), page_id).unwrap();
            assert!(doc.html.contains(&format!("data-desegnos-id=\"{id}\"")));
            assert!(doc.html.contains(">Download &amp; save</button>"));
            assert_eq!(doc.html.matches("<button").count(), 1);
            assert!(!doc.html.contains(" download="));
            assert!(doc.html.contains("Unrelated heading"));
            if let Some(css) = css { assert_eq!(session.project().pages[0].code.as_ref().unwrap().css, css); }
            session.undo().unwrap();
            assert_eq!(session.project().pages, original.pages);
        }
    }

    #[test]
    fn selected_layer_edit_rejects_substitutes_and_keeps_the_editable_background() {
        let mut project = Project::new(
            "Scoped design edit".into(),
            Viewport { width: 1440, height: 900 },
            Appearance::Dark,
        ).unwrap();
        let page_id = project.home_page_id;
        let mut target = empty_element(ElementKind::Box, Rect { x: 0., y: 0., width: 1440., height: 900. });
        target.style.fill = Some("#0b0908".into());
        let id = target.id;
        let other = empty_element(ElementKind::Text, Rect { x: 420., y: 220., width: 140., height: 40. });
        let other_id = other.id;
        project.pages[0].elements = vec![target.clone(), other.clone()].into();

        assert!(layer_tool_args(json!({"elementId": other_id}), &[id], &[id]).is_err());
        assert_eq!(layer_tool_args(json!({"fill": "#654321"}), &[id], &[id]).unwrap()["elementId"], json!(id));
        let before = project.clone();
        let wrong_rules = [
            "body { background: #0b0908; }".to_owned(),
            format!(".d-{} {{ background:#0b0908; }}", id.simple()),
            format!(r#"[data-d="{other_id}"]::before {{ content:''; }}"#),
            format!(r#"@media (min-width: 500px) {{ [data-d="{id}"] {{ background-color:#000; }} }}"#),
        ];
        for rules in wrong_rules {
            let result = apply_patch_css(&mut project, &json!({"appendCss": rules}), Some(page_id), &[id]);
            assert!(serde_json::from_str::<Value>(&result).unwrap()["error"].is_string());
            assert_eq!(project, before, "a rejected effect must not change even the page-code flag");
        }
        let result = apply_patch_css(
            &mut project,
            &json!({"appendCss": format!(r#"[data-d="{id}"]::before {{content:''; animation: drifts 1s linear infinite;}} @keyframes drifts {{to {{transform: translateY(-20px);}}}}"#)}),
            Some(page_id), &[id],
        );
        assert_eq!(serde_json::from_str::<Value>(&result).unwrap()["ok"], true);
        assert_eq!(project.pages[0].elements.as_ref(), [target, other]);
        assert_eq!(project.pages[0].background, before.pages[0].background);
        let code = &project.pages[0].code.as_ref().unwrap().css;
        let generated = desegnos_core::generate_page_code(&before, page_id).unwrap();
        assert!(code.starts_with(&generated.css));
        assert!(code.contains(&format!(r#"[data-d="{id}"]::before"#)));
        assert_eq!(code.matches("#0b0908").count(), generated.css.matches("#0b0908").count());
    }

    #[test]
    fn inline_code_tools_add_keyframes_animation_and_revert_atomically_on_undo() {
        let mut project = Project::new(
            "Inline Code Test".into(),
            Viewport {
                width: 1440,
                height: 900,
            },
            Appearance::Dark,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let mut arrow = empty_element(
            ElementKind::Text,
            Rect {
                x: 690.,
                y: 975.,
                width: 60.,
                height: 50.,
            },
        );
        arrow.text = "↓".into();
        let arrow_id = arrow.id.to_string();
        project.pages[0].elements.push(arrow);

        let mut session = desegnos_core::Session::new(project).unwrap();
        let original = session.project().clone();
        let mut staged = original.clone();

        // 1. patch_css adds @keyframes bounce + managed animation declaration on [data-d="<arrow_id>"]
        let css_res: Value = serde_json::from_str(&apply_patch_css(
            &mut staged,
            &json!({
                "selectorId": arrow_id,
                "declarations": { "animation": "desegnos-bounce 1.2s ease-in-out infinite" },
                "appendCss": "@keyframes desegnos-bounce { 0%, 100% { transform: translateY(0); } 50% { transform: translateY(-8px); } }"
            }),
            Some(page_id),
            &[],
        ))
        .unwrap();
        assert_eq!(css_res["ok"], json!(true));

        // 2. patch_js appends scroll handler
        let js_res: Value = serde_json::from_str(&apply_patch_js(
            &mut staged,
            &json!({ "appendJs": "console.log('bounce ready');" }),
            Some(page_id),
        ))
        .unwrap();
        assert_eq!(js_res["ok"], json!(true));

        // 3. read_code returns updated CSS, JS, and data-d index
        let read_res: Value = serde_json::from_str(&apply_read_code(
            &staged,
            &json!({ "kind": "all" }),
            Some(page_id),
        ))
        .unwrap();
        assert!(read_res["css"].as_str().unwrap().contains("@keyframes desegnos-bounce"));
        assert!(read_res["css"].as_str().unwrap().contains("desegnos-bounce 1.2s"));
        assert!(read_res["js"].as_str().unwrap().contains("bounce ready"));

        // 4. Commit atomically and verify Reject/undo reverts everything in one step
        let rev = session.project().revision;
        session
            .commit_external_edit(rev, staged, "Inline AI: bounce arrow")
            .unwrap();
        assert!(session.project().page(page_id).unwrap().code.is_some());

        session.undo().unwrap();
        assert_eq!(session.project().pages, original.pages);
        assert!(session.project().page(page_id).unwrap().code.is_none());
    }
}
