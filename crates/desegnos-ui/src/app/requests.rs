use super::*;
use super::panel_text::selectable_text;
use desegnos_core::RequestTarget;
use gpui_component::input::{Input, InputEvent};

const REQUEST_EDITOR_WIDTH: f64 = 348.;
const REQUEST_EDITOR_MULTIPLE_WIDTH: f64 = 432.;
const REQUEST_EDITOR_HEIGHT: f64 = 156.;
const REQUEST_EDITOR_INPUT_HEIGHT: f32 = 82.;
const VARIATION_FRAME_GAP: f64 = 48.;
const VARIATION_HEADER_HEIGHT: f64 = 32.;
const VARIATION_CARD_MIN_WIDTH: f64 = 224.;
const VARIATION_CARD_MIN_HEIGHT: f64 = 120.;
const VARIATION_SCREEN_MIN_GAP: f64 = 12.;
const BATCH_REQUEST_PREFIX: &str = "Make each of these requests on its specified element.\n";

#[derive(Clone, Debug)]
pub(super) enum DraftAttachmentPayload {
    Text(String),
    Picture {
        uri: String,
        width: u32,
        height: u32,
        source_path: String,
    },
}

#[derive(Clone, Debug)]
pub(super) struct DraftComposerAttachment {
    pub(super) name: String,
    pub(super) payload: DraftAttachmentPayload,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct RequestDraftOwner {
    pub(super) project: Uuid,
    path: Option<String>,
    pub(super) alternative: Option<String>,
}

impl RequestDraftOwner {
    pub(super) fn new(project: Uuid, workspace: &Value) -> Self {
        Self {
            project,
            path: workspace["path"].as_str().map(str::to_owned),
            alternative: workspace["activeAlternative"].as_str().map(str::to_owned),
        }
    }
}

pub(super) struct SuspendedRequest {
    draft: RequestDraft,
    input: Option<crate::widgets::Field>,
    position: Option<Value>,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ElementRequestDraft {
    text: String,
    size: Uuid,
    offset: Option<[f64; 2]>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, serde::Deserialize, serde::Serialize)]
#[serde(try_from = "String", into = "String")]
pub(super) struct ElementDraftKey {
    pub(super) size: Uuid,
    pub(super) id: Uuid,
}
impl ElementDraftKey {
    pub(super) fn new(size: Uuid, id: Uuid) -> Self { Self { size, id } }
}
impl std::fmt::Display for ElementDraftKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.size, self.id)
    }
}
impl From<ElementDraftKey> for String {
    fn from(key: ElementDraftKey) -> Self { key.to_string() }
}
impl TryFrom<String> for ElementDraftKey {
    type Error = String;
    fn try_from(value: String) -> Result<Self, String> {
        let (size, id) = value.split_once('/').ok_or("Missing layout identity")?;
        Ok(Self {
            size: Uuid::parse_str(size).map_err(|e| e.to_string())?,
            id: Uuid::parse_str(id).map_err(|e| e.to_string())?,
        })
    }
}

fn element_draft_field(id: ElementDraftKey) -> String {
    format!("request-element:{id}")
}

fn inline_area_rect(
    draft: &RequestDraft,
    project: &Project,
    page_id: Option<Uuid>,
    size_id: Option<Uuid>,
) -> Option<Rect> {
    page_local_request_rect(draft.area.as_ref()?.shape.bounds(), project, page_id?, size_id)
}

fn page_local_request_rect(
    bounds: Rect,
    project: &Project,
    page_id: Uuid,
    size_id: Option<Uuid>,
) -> Option<Rect> {
    let page = project.page(page_id).ok()?;
    let size = match size_id {
        Some(id) => page.size(id)?,
        None => page.base_size(),
    };
    Some(Rect {
        x: bounds.x - size.x,
        y: bounds.y - size.y,
        ..bounds
    })
}

type RequestLayout = (Uuid, Option<Uuid>);

fn request_layer_in_layout(project: &Project, page: Uuid, size: Uuid, id: Uuid) -> bool {
    let Some(layout) = project.page(page).ok().and_then(|page| page.size(size)) else {
        return false;
    };
    if let Some(code) = layout.document_source() {
        return code.layer_index().is_ok_and(|index| index.get(id).is_some())
            || code.has_dormant_hook(id);
    }
    project.element_with_size(id).is_some_and(|(owner, layout, _)| {
        owner.id == page && layout.id == size
    })
}

fn request_layer_layout(project: &Project, id: Uuid, preferred_size: Option<Uuid>) -> Option<(Uuid, Uuid)> {
    let mut owners = project.pages.iter().flat_map(|page| {
        page.sizes.iter().map(move |size| (page.id, size.id))
    }).filter(|(page, size)| {
        preferred_size.is_none_or(|preferred| preferred == *size)
            && request_layer_in_layout(project, *page, *size, id)
    });
    let owner = owners.next()?;
    owners.next().is_none().then_some(owner)
}

fn target_layout(target: &RequestTarget) -> Option<RequestLayout> {
    match target {
        RequestTarget::Element { page, size, .. } | RequestTarget::Boundary { page, size } => Some((*page, *size)),
        _ => None,
    }
}

fn pointer_layout_of(pointer: &desegnos_core::Pointer) -> Option<RequestLayout> {
    match &pointer.from {
        desegnos_core::PointerSource::Element { page_id, size_id, .. }
        | desegnos_core::PointerSource::Boundary { page_id, size_id } => Some((*page_id, *size_id)),
    }
    .or_else(|| match &pointer.to {
        desegnos_core::PointerTarget::Element { page_id, size_id, .. }
        | desegnos_core::PointerTarget::Boundary { page_id, size_id } => Some((*page_id, *size_id)),
        _ => None,
    })
}

fn pointer_layout(project: &Project, id: Uuid) -> Option<RequestLayout> {
    let pointer = project.pointers.iter().find(|p| p.id == id)?;
    pointer_layout_of(pointer)
}

fn target_layout_in_project(project: &Project, target: &RequestTarget) -> Option<RequestLayout> {
    match target {
        RequestTarget::Pointer { id } => pointer_layout(project, *id),
        other => target_layout(other),
    }
}

fn collect_pointer_element_ids(
    project: &Project,
    pointer_id: Uuid,
    page_id: Option<Uuid>,
    size_id: Option<Uuid>,
    element_ids: &mut Vec<Uuid>,
) {
    let Some(pointer) = project.pointers.iter().find(|p| p.id == pointer_id) else {
        return;
    };
    let mut push_if_in_scope = |page: Uuid, size: Option<Uuid>, id: Uuid| {
        if Some(page) == page_id
            && size.is_none_or(|s| Some(s) == size_id)
            && !element_ids.contains(&id)
        {
            element_ids.push(id);
        }
    };
    if let desegnos_core::PointerSource::Element {
        page_id: p,
        element_id,
        size_id: s,
    } = pointer.from
    {
        push_if_in_scope(p, s, element_id);
    }
    if pointer.kind == desegnos_core::PointerKind::Change
        && let desegnos_core::PointerTarget::Element {
            page_id: p,
            element_id,
            size_id: s,
        } = pointer.to
    {
        push_if_in_scope(p, s, element_id);
    }
}

fn draft_layout(project: &Project, draft: &RequestDraft) -> Option<RequestLayout> {
    draft
        .area
        .as_ref()
        .and_then(|area| Some((area.page?, area.size)))
        .or_else(|| {
            draft
                .targets
                .iter()
                .find_map(|target| target_layout_in_project(project, target))
        })
}

impl AppView {
    pub(in crate::app) fn request_enter_sends(&self) -> bool {
        self.cache
            .get("get_app_settings")
            .is_none_or(|v| v["requestEnterSends"] != false)
    }

    pub(super) fn request_owner_id(&self) -> Option<Uuid> {
        self.workspace["requestOwner"].as_str().and_then(|id| Uuid::parse_str(id).ok())
    }

    pub(super) fn clear_request_owner_view(&mut self) {
        if let Some(owner) = self.request_owner_id() {
            self.saved_request_drafts.remove(&owner);
            self.request_drafts_loaded.remove(&owner);
        }
        self.input_router.overlays.close_element_request();
        self.request_draft_attachments.clear();
        self.fields.reset_prefix("request-element:");
        self.fields.reset_prefix("request-history-reply:");
        self.fields.reset("inline-followup");
        self.clear_request_history_selection();
        if self
            .input_router
            .request_card_drag()
            .is_some_and(|drag| drag.request_element.is_some())
        {
            self.input_router.take_gesture();
        }
        self.cache.retain(|key, _| {
            !matches!(
                key.as_str(),
                "inline-edit" | "list_generations" | "inline-started-from-history"
            )
                && !key.starts_with("request-draft-pos:")
                && !key.starts_with("request-draft-default:")
        });
    }

    pub(super) fn forget_closed_request_drafts(&mut self, project: Uuid) {
        let project = json!(project);
        self.cache.retain(|key, run| {
            !key.starts_with("sent-element-requests:") || run["projectId"] != project
        });
    }

    pub(super) fn suspend_request_draft(&mut self, owner: RequestDraftOwner) {
        let input = self.fields.take_field("request-draft");
        let position = self.cache.remove("request-draft-pos");
        if self.input_router.request_card_drag().is_some() {
            self.input_router.take_gesture();
        }
        self.cache.remove("request-targets");
        self.cache.remove("request-area");
        if let Some(draft) = self.request_draft.take() {
            self.suspended_requests.insert(owner, SuspendedRequest { draft, input, position });
        }
    }

    pub(super) fn restore_request_draft(&mut self, owner: &RequestDraftOwner) {
        let Some(SuspendedRequest { draft, input, position }) =
            self.suspended_requests.remove(owner)
        else {
            return;
        };
        if let Some(input) = input {
            self.fields.restore_field("request-draft", input);
        }
        if let Some(position) = position {
            self.cache.insert("request-draft-pos".into(), position);
        }
        self.cache.insert("request-targets".into(), json!(draft.targets));
        if let Some(area) = &draft.area {
            self.cache.insert("request-area".into(), json!(area));
        }
        self.request_draft = Some(draft);
    }

    fn draft_request_scope(&self, draft: &RequestDraft) -> (Option<Uuid>, Option<Uuid>) {
        let (page, size) = draft_layout(self.session.project(), draft)
            .map_or((None, None), |(page, size)| (Some(page), size));
        self.request_scope(page, size)
    }

    fn request_layout_label(&self, page: Option<Uuid>, size: Option<Uuid>) -> Option<String> {
        let page = self.session.project().page(page?).ok()?;
        let size = size.and_then(|id| page.size(id)).unwrap_or_else(|| page.base_size());
        Some(format!("{} · {}", page.name, size.label))
    }

    fn request_scope(
        &self,
        page_id: Option<Uuid>,
        size_id: Option<Uuid>,
    ) -> (Option<Uuid>, Option<Uuid>) {
        let project = self.session.project();
        let active = self.active_layout_in(project);
        let Some(page) = page_id else {
            return active.map_or((None, None), |(page, layout)| (Some(page.id), Some(layout.id)));
        };
        let size = size_id
            .or_else(|| active.filter(|(p, _)| p.id == page).map(|(_, layout)| layout.id))
            .or_else(|| project.page(page).ok().map(|p| p.base_size_id()));
        (Some(page), size)
    }

    pub(super) fn request_composer_has_focus(&self, window: &Window, cx: &App) -> bool {
        if self.request_draft.is_some()
            && self.fields.existing_state("request-draft")
                .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window))
        {
            return true;
        }
        self.request_owner_id()
            .and_then(|owner| self.saved_request_drafts.get(&owner))
            .is_some_and(|drafts| drafts.keys().any(|id| {
                self.fields.existing_state(&element_draft_field(*id))
                    .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window))
            }))
    }

    pub(super) fn open_element_request(
        &mut self,
        page: Uuid,
        element: Uuid,
        size: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !request_layer_in_layout(self.session.project(), page, size, element) {
            self.set_notice("This layer is no longer in the selected layout.", false, cx);
            return;
        }
        let Some(owner) = self.request_owner_id() else {
            return;
        };
        let key = ElementDraftKey::new(size, element);
        self.cache.remove(&format!("request-draft-pos:{key}"));
        self.cache.insert(format!("request-draft-default:{key}"),json!(true));
        self.request_draft = None;
        self.fields.reset("request-draft");
        let drafts = self
            .saved_request_drafts
            .entry(owner)
            .or_default();
        drafts
            .entry(key)
            .or_insert(ElementRequestDraft {
                text: String::new(),
                size,
                offset: None,
            })
            .size = size;
        self.input_router
            .overlays
            .push(super::input_router::OverlaySurface::ElementRequest(key));
        if let Some(input) = self.fields.existing_state(&element_draft_field(key)) {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn open_new_pointer_request(
        &mut self,
        pointer: &desegnos_core::Pointer,
        cx: &mut Context<Self>,
    ) {
        let Some((page, size)) = pointer_layout_of(pointer) else {
            return;
        };
        let (_, Some(size)) = self.request_scope(Some(page), size) else {
            return;
        };
        let Some(owner) = self.request_owner_id() else {
            return;
        };
        self.request_draft = None;
        self.fields.reset("request-draft");
        let drafts = self.saved_request_drafts.entry(owner).or_default();
        let key = ElementDraftKey::new(size, pointer.id);
        let entry = drafts.entry(key).or_insert(ElementRequestDraft {
            text: String::new(),
            size,
            offset: None,
        });
        entry.size = size;
        self.input_router
            .overlays
            .push(super::input_router::OverlaySurface::ElementRequest(key));
        cx.notify();
    }

    pub(super) fn open_pointer_request(
        &mut self,
        pointer_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project = self.session.project();
        let Some(pointer) = project
            .pointers
            .iter()
            .find(|p| p.id == pointer_id && !p.has_builtin_web_action() && !p.is_broken(project))
            .cloned()
        else {
            return;
        };
        let Some((page, size)) = pointer_layout(project, pointer_id) else {
            return;
        };
        let (_, Some(size)) = self.request_scope(Some(page), size) else {
            return;
        };
        let Some(owner) = self.request_owner_id() else {
            return;
        };
        self.pointer = Some(pointer_id);
        self.selected = None;
        self.additional.clear();
        self.request_draft = None;
        self.fields.reset("request-draft");
        let comment = pointer.comment.trim().to_owned();
        let drafts = self.saved_request_drafts.entry(owner).or_default();
        let key = ElementDraftKey::new(size, pointer_id);
        let entry = drafts.entry(key).or_insert(ElementRequestDraft {
            text: comment.clone(),
            size,
            offset: None,
        });
        entry.size = size;
        let seeded = if entry.text.trim().is_empty() && !comment.is_empty() {
            entry.text = comment;
            self.fields.reset(&element_draft_field(key));
            true
        } else {
            false
        };
        if seeded {
            self.persist_element_request(key, cx);
        }
        self.input_router
            .overlays
            .push(super::input_router::OverlaySurface::ElementRequest(key));
        if let Some(input) = self.fields.existing_state(&element_draft_field(key)) {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn element_request_target(&self, key: ElementDraftKey) -> Option<RequestTarget> {
        let project = self.session.project();
        if let Some((page, size)) = request_layer_layout(project, key.id, Some(key.size)) {
            return Some(RequestTarget::Element { page, size: Some(size), id: key.id });
        }
        project.pointers.iter()
            .find(|p| p.id == key.id && !p.has_builtin_web_action() && !p.is_broken(project))
            .filter(|p| pointer_layout(project, p.id).is_some_and(|(page, size)| {
                size.is_none_or(|size| size == key.size) && project.page(page).ok().is_some_and(|p| p.size(key.size).is_some())
            }))
            .map(|_| RequestTarget::Pointer { id: key.id })
    }

    pub(super) fn receive_element_request_drafts(&mut self, args: &Value, value: Value) {
        let Ok(owner) = serde_json::from_value::<Uuid>(args["ownerId"].clone()) else {
            return;
        };
        if Some(owner) != self.request_owner_id() { return; }
        let Ok(mut stored) = serde_json::from_value::<BTreeMap<ElementDraftKey, ElementRequestDraft>>(value)
        else {
            return;
        };
        if let Some(mut opened) = self.saved_request_drafts.remove(&owner) {
            opened.retain(|id, draft| {
                if stored.contains_key(id) && draft.text.is_empty() && draft.offset.is_none() {
                    self.fields.reset(&element_draft_field(*id));
                    false
                } else {
                    true
                }
            });
            stored.append(&mut opened);
        }
        self.saved_request_drafts.insert(owner, stored);
        self.request_drafts_loaded.insert(owner);
    }

    pub(super) fn saving_element_requests(&self) -> bool {
        self.pending.iter().any(|pending| pending.command == "set_element_request_draft")
            || self.native_queue.iter().any(|(command, _, _)| command == "set_element_request_draft")
    }

    fn persist_element_request(&mut self, id: ElementDraftKey, cx: &mut Context<Self>) {
        let Some(owner) = self.request_owner_id() else { return; };
        let Some(draft) = self
            .saved_request_drafts
            .get(&owner)
            .and_then(|drafts| drafts.get(&id))
        else {
            return;
        };
        self.invoke(
            "set_element_request_draft",
            json!({
                "projectId": self.session.project().id, "ownerId": owner, "elementId": id.id, "value": draft,
            }),
            cx,
        );
    }

    pub(super) fn finish_request_draft_drag(
        &mut self,
        drag: &super::input_router::RequestCardDrag,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = drag.request_element else {
            return;
        };
        let Some(position) = self.cache.remove(&drag.key) else {
            return;
        };
        let (Some(left), Some(top), Some((x, y))) =
            (position[0].as_f64(), position[1].as_f64(), drag.anchor)
        else {
            return;
        };
        let Some(owner) = self.request_owner_id() else {
            return;
        };
        if drag.request_owner != Some(owner) {
            return;
        }
        if let Some(draft) = self
            .saved_request_drafts
            .get_mut(&owner)
            .and_then(|drafts| drafts.get_mut(&id))
        {
            draft.offset = Some([left - x, top - y]);
            self.cache.remove(&format!("request-draft-default:{id}"));
            self.persist_element_request(id, cx);
        }
    }

    pub(super) fn inline_request_busy(&self) -> bool {
        let project_id = self.session.project().id;
        let project = json!(project_id);
        self.code.has_pending_after_apply(project_id)
            || self.pending
                .iter()
                .any(|p| matches!(p.command.as_str(), "start_inline_edit" | "reply_to_request_history_entry" | "apply_inline_proposed_code")
                    && p.args["projectId"] == project)
            || self.native_queue.iter().any(|(name, args, _)| {
                matches!(name.as_str(), "start_inline_edit" | "reply_to_request_history_entry" | "apply_inline_proposed_code")
                    && args["projectId"] == project
            })
            || self
                .cache
                .get("inline-edit")
                .is_some_and(|run| run["projectId"] == project && run["status"] == "working")
    }

    pub(super) fn any_inline_request_busy(&self) -> bool {
        self.inline_request_busy()
            || self.pending.iter().any(|p| {
                matches!(
                    p.command.as_str(),
                    "start_inline_edit" | "reply_to_request_history_entry"
                )
            })
            || self.native_queue.iter().any(|(name, _, _)| {
                matches!(
                    name.as_str(),
                    "start_inline_edit" | "reply_to_request_history_entry"
                )
            })
            || self.cache.iter().any(|(key, value)| {
                ((key == "inline-edit" || key.starts_with("inline-edit:"))
                    && value["status"] == "working")
                    || (key.starts_with("inline-working:") && *value == json!(true))
            })
    }

    pub(super) fn any_export_busy(&self) -> bool {
        self.pending.iter().any(|p| p.command == "start_export")
            || self.cache.iter().any(|(key, value)| {
                (key == "export" || key.starts_with("export:"))
                    && matches!(value["status"].as_str(), Some("sending" | "generating"))
            })
    }

    pub(super) fn request_locks_page(&self, page_id: Uuid) -> bool {
        self.cache.get("inline-edit").is_some_and(|run| {
            run["status"] == "working" && run["projectId"] == json!(self.session.project().id)
                && (run["lockedPageIds"].as_array().is_some_and(|ids| ids.contains(&json!(page_id)))
                    || (run["generationMode"] == "page" && run["pageId"] == json!(page_id)))
        })
    }

    pub(super) fn request_locks_any_on_page(&self, page_id: Uuid) -> bool {
        if self.request_locks_page(page_id) {
            return true;
        }
        self.cache.get("inline-edit").is_some_and(|run| {
            if run["status"] != "working" || run["projectId"] != json!(self.session.project().id) {
                return false;
            }
            if let Some(targets) = run["lockedElementTargets"].as_array() {
                return targets.iter().any(|target| target["pageId"] == json!(page_id));
            }
            run["pageId"] == json!(page_id)
                && run["lockedElementIds"]
                    .as_array()
                    .is_some_and(|ids| !ids.is_empty())
        })
    }

    pub(super) fn request_locks_layer(&self, page: Uuid, size: Uuid, id: Uuid) -> bool {
        if self.request_locks_page(page) { return true; }
        self.cache.get("inline-edit").is_some_and(|run| {
            if run["status"] != "working" || run["projectId"] != json!(self.session.project().id) {
                return false;
            }
            if let Some(targets) = run["lockedElementTargets"].as_array() {
                return targets.iter().any(|target| {
                    target["pageId"] == json!(page) && target["sizeId"] == json!(size)
                        && target["elementId"] == json!(id)
                });
            }
            run["pageId"] == json!(page) && run["sizeId"] == json!(size)
                && run["lockedElementIds"].as_array().is_some_and(|ids| ids.contains(&json!(id)))
        })
    }

    pub(super) fn request_locks_selection(&self) -> bool {
        self.selected.iter().chain(self.additional.iter())
            .any(|(page, id, size)| self.request_locks_layer(*page, *size, *id))
    }

    fn element_request_scope_in_project(project: &Project, key: ElementDraftKey, target: &RequestTarget) -> Option<RequestLayout> {
        let (page, size) = target_layout_in_project(project, target)?;
        if size.is_some_and(|size| size != key.size) || project.page(page).ok()?.size(key.size).is_none() {
            return None;
        }
        Some((page, Some(key.size)))
    }

    fn send_element_requests(
        &mut self,
        selected_id: ElementDraftKey,
        all_here: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.inline_request_busy() || self.request_draft_scope_changing() {
            return;
        }
        let Some(owner) = self.request_owner_id() else { return; };
        let project_ref = self.session.project();
        let Some(scope) = self
            .element_request_target(selected_id)
            .as_ref()
            .and_then(|target| Self::element_request_scope_in_project(project_ref, selected_id, target))
        else {
            return;
        };
        let project = project_ref.id;
        let live_texts: Vec<_> = self.saved_request_drafts.get(&owner).into_iter()
            .flat_map(|drafts| drafts.iter())
            .filter(|(key, _)| all_here || **key == selected_id)
            .filter_map(|(&key, draft)| {
                let target = self.element_request_target(key)?;
                if Self::element_request_scope_in_project(project_ref, key, &target)? != scope {
                    return None;
                }
                let input = self.fields.existing_state(&element_draft_field(key))?;
                let value = input.read(cx).value().to_string();
                (value != draft.text).then_some((key, value))
            }).collect();
        for (key, text) in live_texts {
            if let Some(saved) = self.saved_request_drafts.get_mut(&owner).and_then(|drafts| drafts.get_mut(&key)) {
                saved.text = text;
                self.persist_element_request(key, cx);
            }
        }
        let project_ref = self.session.project();
        let Some(drafts) = self.saved_request_drafts.get(&owner) else {
            return;
        };
        let requests: Vec<_> = drafts
            .iter()
            .filter_map(|(&id, draft)| {
                if (!all_here && selected_id != id) || draft.text.trim().is_empty() {
                    return None;
                }
                let target = self.element_request_target(id)?;
                let (page, size) = Self::element_request_scope_in_project(project_ref, id, &target)?;
                ((page, size) == scope).then(|| (id, target, page, size, draft.text.clone()))
            })
            .collect();
        if requests.is_empty() {
            let attachments_present = self
                .request_draft_attachments
                .get(&element_draft_field(selected_id))
                .is_some_and(|list| !list.is_empty());
            if !attachments_present {
                return;
            }
        }
        let fallback_entry = self
            .element_request_target(selected_id)
            .and_then(|target| {
                let (page, size) =
                    Self::element_request_scope_in_project(project_ref, selected_id, &target)?;
                ((page, size) == scope).then_some((selected_id, target, page, size, String::new()))
            });
        let requests = if requests.is_empty() {
            fallback_entry.into_iter().collect()
        } else {
            requests
        };
        let Some((first, first_target, page, size, text)) = requests.first() else {
            return;
        };
        let page = *page;
        let size = *size;
        let mut ids = Vec::new();
        let mut pointer_ids = Vec::new();
        for (id, target, _, _, _) in &requests {
            match target {
                RequestTarget::Pointer { .. } => {
                    if !pointer_ids.contains(&id.id) {
                        pointer_ids.push(id.id);
                    }
                    collect_pointer_element_ids(project_ref, id.id, Some(page), size, &mut ids);
                }
                _ => {
                    if !ids.contains(&id.id) {
                        ids.push(id.id);
                    }
                }
            }
        }
        let base_prompt = if requests.len() == 1 {
            text.trim().to_owned()
        } else {
            let items: Vec<_> = requests.iter().map(|(id, target, page, size, text)| {
                match target {
                    RequestTarget::Pointer { .. } => {
                        let mut linked = Vec::new();
                        collect_pointer_element_ids(project_ref, id.id, Some(*page), *size, &mut linked);
                        json!({"pointerId": id.id, "elementIds": linked, "pageId": page, "sizeId": size, "request": text.trim()})
                    }
                    _ => json!({"elementId": id.id, "pageId": page, "sizeId": size, "request": text.trim()}),
                }
            }).collect();
            format!("{BATCH_REQUEST_PREFIX}{}", json!(items))
        };
        let area_rect = (requests.len() == 1 && !matches!(first_target, RequestTarget::Pointer { .. }))
            .then(|| self.element_request_target(*first))
            .flatten()
            .and_then(|target| {
                let RequestTarget::Element { page, size: Some(size), id } = target else { return None; };
                let visible = self.hits.iter().any(|hit| hit.page == page && hit.size == size
                    && hit.element.id == id && hit.painted)
                    && !self.cef_canvas.is_hidden_in_dom((page,size),id)
                    && !self.cef_canvas.is_invisible_in_dom((page,size),id);
                visible.then(|| self.request_target_rect(&RequestTarget::Element {page,size:Some(size),id})).flatten()
            })
            .and_then(|bounds| page_local_request_rect(bounds, project_ref, page, size));
        let generation_mode = project_ref.generation_mode;
        let prompt = self.consume_composer_attachments_into_prompt(
            &element_draft_field(selected_id),
            base_prompt,
            cx,
        );
        if prompt.chars().count() > desegnos_core::limits::MAX_PROMPT_CHARS {
            self.set_notice("Shorten the drafts or send them separately.", true, cx);
            return;
        }
        let sent: BTreeMap<_, _> = requests
            .into_iter()
            .map(|(id, _, _, _, text)| (id, text))
            .collect();
        let mut request_args = json!({
            "projectId": project, "pageId": page, "sizeId": size, "elementIds": ids,
            "areaRect": area_rect, "prompt": prompt, "history": null, "elementDraftTexts": sent,
            "expectedOwner": owner,
            "generationMode": generation_mode,
            "variations": self.effective_request_variations(),
        });
        if !pointer_ids.is_empty() {
            request_args["pointerIds"] = json!(pointer_ids);
        }
        let pending = super::code_drawer::PendingAfterCodeApply {
            project,
            request_args,
            notice: None,
            clear_request_draft: false,
            clear_inline_followup: false,
            clear_open_element_request: true,
        };
        self.run_request_after_code_drafts(size.map(|s| (page, s)), pending, window, cx);
    }

    pub(super) fn settle_element_requests(
        &mut self,
        name: &str,
        args: &Value,
        run: &Value,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.request_owner_id() else { return; };
        let Some(run_owner) = run["owner"].as_str() else { return; };
        let key = format!("sent-element-requests:{run_owner}");
        if name == "start_inline_edit" && args["elementDraftTexts"].is_object() {
            self.cache.insert(
                key.clone(),
                json!({"projectId":run["projectId"], "runId": run["runId"], "texts": args["elementDraftTexts"]}),
            );
        }
        if run["projectId"] != json!(self.session.project().id) || run["owner"] != json!(owner) {
            return;
        }
        let Some(sent) = self
            .cache
            .get(&key)
            .filter(|sent| sent["runId"] == run["runId"])
        else {
            return;
        };
        if !matches!(
            run["status"].as_str(),
            Some("applied" | "variations" | "message" | "review" | "failed" | "cancelled")
        ) {
            return;
        }
        let texts = serde_json::from_value::<BTreeMap<ElementDraftKey, String>>(sent["texts"].clone())
            .unwrap_or_default();
        self.cache.remove(&key);
        let succeeded = (run["status"] == "applied" && run["changed"] == true)
            || run["status"] == "variations";
        if !succeeded {
            return;
        }
        for (id, text) in texts {
            if let Some(draft) = self
                .saved_request_drafts
                .get_mut(&owner)
                .and_then(|drafts| drafts.get_mut(&id))
                && draft.text == text
            {
                draft.text.clear();
                self.cache.remove(&format!("request-draft-default:{id}"));
                self.fields.reset(&element_draft_field(id));
                self.persist_element_request(id, cx);
            }
        }
    }

    pub(super) fn request_draft_editors(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        if self.panel == Some("generation") {
            return Vec::new();
        }
        let owner = self.request_owner_id();
        if let Some(owner) = owner && !self.request_drafts_loaded.contains(&owner) {
            self.invoke(
                "get_element_request_drafts",
                json!({"projectId": self.session.project().id, "ownerId": owner}),
                cx,
            );
        }
        if let Some(id) = self.input_router.overlays.open_element_request()
            && self.selected.is_none_or(|(_, selected, size)| selected != id.id || size != id.size)
            && self.pointer != Some(id.id)
            && self
                .fields
                .existing_state(&element_draft_field(id))
                .is_some_and(|input| !input.read(cx).focus_handle(cx).is_focused(window))
            && !self
                .fields
                .segment_has_focus(&format!("request-ctrl:{}:", element_draft_field(id)), window)
        {
            self.input_router.overlays.close_element_request();
        }
        let in_flight_submitted: BTreeMap<ElementDraftKey, String> = owner
            .and_then(|owner_id| {
                let run = self.cache.get("inline-edit")?;
                if run["projectId"] != json!(self.session.project().id)
                    || run["owner"] != json!(owner_id)
                    || run["status"] != "working"
                {
                    return None;
                }
                let sent = self
                    .cache
                    .get(&format!("sent-element-requests:{owner_id}"))
                    .filter(|sent| {
                        sent["projectId"] == run["projectId"] && sent["runId"] == run["runId"]
                    })?;
                serde_json::from_value::<BTreeMap<ElementDraftKey, String>>(sent["texts"].clone())
                    .ok()
            })
            .unwrap_or_default();
        let mut drafts: Vec<_> = owner
            .and_then(|owner| self.saved_request_drafts.get(&owner))
            .into_iter()
            .flatten()
            .filter_map(|(&id, saved)| {
                let open = self.input_router.overlays.open_element_request() == Some(id);
                if !open && saved.text.trim().is_empty() {
                    return None;
                }
                if !open && in_flight_submitted.get(&id).is_some_and(|sent| sent == &saved.text) {
                    return None;
                }
                let target = self.element_request_target(id)?;
                let active = open
                    || self.selected.is_some_and(|(_, selected, size)| selected == id.id && size == id.size)
                    || self.pointer == Some(id.id)
                    || self
                        .fields
                        .existing_state(&element_draft_field(id))
                        .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window));
                Some((active, id, saved.clone(), target))
            })
            .collect();
        let mut draft_counts = BTreeMap::new();
        for (_, id, draft, target) in &drafts {
            if !draft.text.trim().is_empty()
                && let Some(scope) = Self::element_request_scope_in_project(self.session.project(), *id, target)
            {
                *draft_counts.entry(scope).or_insert(0usize) += 1;
            }
        }
        drafts.sort_by_key(|(active, _, _, _)| *active);
        let mut editors: Vec<_> = drafts
            .into_iter()
            .filter_map(|(_, id, saved, target)| {
                let multiple = Self::element_request_scope_in_project(self.session.project(), id, &target)
                    .and_then(|scope| draft_counts.get(&scope))
                    .is_some_and(|count| *count > 1);
                self.request_draft_editor(
                    RequestDraft {
                        targets: vec![target],
                        area: None,
                    },
                    Some((id, saved)),
                    multiple,
                    window,
                    cx,
                )
            })
            .collect();
        if let Some(draft) = self.request_draft.clone()
            && let Some(editor) = self.request_draft_editor(draft, None, false, window, cx)
        {
            editors.push(editor);
        }
        editors
    }
}

impl AppView {
    pub(super) fn begin_request_on_selection(&mut self, cx: &mut Context<Self>) {
        let mut targets = self
            .selection()
            .iter()
            .map(|h| RequestTarget::Element {
                page: h.page,
                size: Some(h.size),
                id: h.element.id,
            })
            .collect::<Vec<_>>();
        if let Some(scope) = targets.first().and_then(target_layout)
            && targets.iter().any(|target| target_layout(target) != Some(scope))
        {
            self.set_notice("Select layers in one layout per request.", false, cx);
            return;
        }
        if targets.is_empty()
            && let Some(id) = self.pointer
            && self
                .session
                .project()
                .pointers
                .iter()
                .any(|p| p.id == id && !p.is_broken(self.session.project()))
        {
            targets.push(RequestTarget::Pointer { id });
        }
        if targets.is_empty()
            && let Some((page, size)) = self.boundary
        {
            targets.push(RequestTarget::Boundary {
                page,
                size: Some(size),
            });
        }
        if targets.is_empty()
            && let Some(page) = self.session.project().pages.first()
        {
            targets.push(RequestTarget::Boundary {
                page: page.id,
                size: Some(page.base_size_id()),
            });
        }
        if targets.is_empty() {
            return;
        }
        self.request_draft = Some(RequestDraft {
            targets: targets.clone(),
            area: None,
        });
        self.cache.insert("request-targets".into(), json!(targets));
        self.cache.remove("request-area");
        self.fields.reset("request-draft");
        cx.notify();
    }
    pub(super) fn request_pointer(
        &mut self,
        pointer_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let send_now = self
            .session
            .project()
            .pointers
            .iter()
            .find(|p| p.id == pointer_id)
            .is_some_and(|p| !p.comment.trim().is_empty());
        self.open_pointer_request(pointer_id, window, cx);
        if send_now
            && let Some(key) = self.input_router.overlays.open_element_request().filter(|key| key.id == pointer_id)
        {
            self.send_element_requests(key, false, window, cx);
        }
    }

    pub(super) fn toggle_request_draft_target(
        &mut self,
        target: RequestTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut targets = self
            .request_draft
            .as_ref()
            .map(|draft| draft.targets.clone())
            .unwrap_or_default();
        let opened = self.request_draft.is_none();
        let area = self
            .request_draft
            .as_ref()
            .and_then(|draft| draft.area.clone());
        match targets.iter().position(|existing| *existing == target) {
            Some(index) => {
                targets.remove(index);
            }
            None => {
                let project = self.session.project();
                let existing = area
                    .as_ref()
                    .and_then(|area| Some((area.page?, area.size)))
                    .or_else(|| {
                        targets
                            .iter()
                            .find_map(|item| target_layout_in_project(project, item))
                    });
                if let (Some(existing), Some(next)) =
                    (existing, target_layout_in_project(project, &target))
                    && existing != next
                {
                    self.set_notice("Finish this request before targeting another layout.", false, cx);
                    return;
                }
                targets.push(target);
            }
        }
        if targets.is_empty() && area.is_none() {
            self.request_draft = None;
            self.cache.remove("request-targets");
            self.cache.remove("request-area");
            self.fields.reset("request-draft");
            window.focus(&self.focus);
            cx.notify();
            return;
        }
        if opened {
            self.cache.remove("editing-request");
            self.cache.remove("request-area");
            self.fields.reset("request-draft");
        }
        self.request_draft = Some(RequestDraft {
            targets: targets.clone(),
            area,
        });
        self.cache.insert("request-targets".into(), json!(targets));
        if self.fields.contains("request-draft") {
            let input = self
                .fields
                .state("request-draft", "", FieldMode::Multiline, window, cx);
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }
    fn save_request_draft(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.inline_request_busy() || self.request_draft_scope_changing() {
            return;
        }
        let Ok(session_id) = serde_json::from_value::<Uuid>(self.workspace["history"]["sessionId"].clone()) else {
            return;
        };
        let Some(draft) = self.request_draft.take() else {
            return;
        };
        let has_attachments = self
            .request_draft_attachments
            .get("request-draft")
            .is_some_and(|list| !list.is_empty());
        if text.trim().is_empty() && !has_attachments {
            self.request_draft = Some(draft);
            return;
        }
        let final_prompt = self.consume_composer_attachments_into_prompt("request-draft", text, cx);
        if final_prompt.chars().count() > desegnos_core::limits::MAX_PROMPT_CHARS {
            self.request_draft = Some(draft);
            self.set_notice("Shorten the request or remove attached files before sending.", true, cx);
            return;
        }
        let project = self.session.project();
        let (page_id, size_id) = self.draft_request_scope(&draft);
        let project_id = project.id;
        let mut element_ids = Vec::new();
        let mut pointer_ids = Vec::new();
        for target in &draft.targets {
            match target {
                RequestTarget::Element { page, size, id }
                    if Some(*page) == page_id
                        && size.is_none_or(|size| Some(size) == size_id)
                        && !element_ids.contains(id) =>
                {
                    element_ids.push(*id);
                }
                RequestTarget::Pointer { id } => {
                    if !pointer_ids.contains(id) {
                        pointer_ids.push(*id);
                    }
                    collect_pointer_element_ids(project, *id, page_id, size_id, &mut element_ids);
                }
                _ => {}
            }
        }
        let area_rect = inline_area_rect(&draft, project, page_id, size_id).or_else(|| {
            let [target @ RequestTarget::Element { page, size, .. }] = draft.targets.as_slice() else {
                return None;
            };
            page_local_request_rect(self.request_target_rect(target)?, project, *page, *size)
        });
        let mut request_args = json!({
            "projectId": project_id,
            "pageId": page_id,
            "sizeId": size_id,
            "elementIds": element_ids,
            "areaRect": area_rect,
            "prompt": final_prompt.trim(),
            "history": null,
            "expectedOwner": self.workspace["requestOwner"],
            "expectedScope": [session_id, self.workspace["activeAlternative"]],
            "generationMode": project.generation_mode,
            "variations": self.effective_request_variations(),
        });
        if !pointer_ids.is_empty() {
            request_args["pointerIds"] = json!(pointer_ids);
        }
        let pending = super::code_drawer::PendingAfterCodeApply {
            project: project_id,
            request_args,
            notice: None,
            clear_request_draft: true,
            clear_inline_followup: true,
            clear_open_element_request: false,
        };
        self.request_draft = Some(draft);
        self.run_request_after_code_drafts(page_id.zip(size_id), pending, window, cx);
    }

    fn render_inline_conflicts(
        &self,
        conflicts: &[Value],
        open_key: String,
        open: bool,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = crate::theme::tokens(cx);
        let label = if open { format!("Hide conflicts ({})", conflicts.len()) }
            else { format!("Review conflicts ({})", conflicts.len()) };
        let mut header = div().flex().items_center().justify_between().gap_2().child(
            self.button("inline-conflicts-toggle", &label, move |s, _, cx| {
                s.cache.insert(open_key.clone(), json!(!open));
                cx.notify();
            }, cx)
        );
        if !open {
            return div().child(header);
        }

        let mut copy = String::new();
        let mut list = div().id("inline-conflicts-list").max_h(px(height)).overflow_y_scroll()
            .flex().flex_col().gap_2();
        for (index, conflict) in conflicts.iter().enumerate() {
            let target = conflict["target"].as_str().unwrap_or_default();
            let summary = conflict["summary"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let property = match conflict["property"].as_str().unwrap_or_default() {
                "text" => "Text",
                "name" => "Name",
                "rect.x" => "X position",
                "rect.y" => "Y position",
                "rect.width" => "Width",
                "rect.height" => "Height",
                "style.fill" => "Fill",
                "style.opacity" => "Opacity",
                "style.textStyle.color" => "Text colour",
                "style.textStyle.size" => "Font size",
                "layerTypeAndImage" => "Layer type and image",
                property => property,
            };
            let heading = if property.is_empty() {
                target.to_owned()
            } else {
                format!("{target} - {property}")
            };
            let heading_row = div()
                .flex()
                .items_baseline()
                .gap(px(crate::theme::SPACE_2))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child(target.to_owned()),
                )
                .when(!property.is_empty(), |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(t.muted)
                            .child(property.to_owned()),
                    )
                });
            let has_diff = !conflict["current"].is_null() || !conflict["proposed"].is_null();
            let mut item = div()
                .border_t_1()
                .border_color(t.border)
                .pt_2()
                .flex()
                .flex_col()
                .gap_1()
                .child(heading_row);
            if let Some(summary_text) = summary {
                copy.push_str(&format!("{heading}\n{summary_text}\n\n"));
                item = item.child(
                    selectable_text(("inline-conflict-summary", index), summary_text, window, cx)
                        .text_sm()
                        .text_color(t.muted),
                );
            }
            if has_diff {
                let current = conflict_value(&conflict["current"]);
                let proposal = conflict_value(&conflict["proposed"]);
                copy.push_str(&format!("{heading}\nYour version\n{current}\nRequest proposal\n{proposal}\n\n"));
                let excerpt = |text: &str| {
                    let mut chars = text.chars();
                    let mut excerpt: String = chars.by_ref().take(1400).collect();
                    if chars.next().is_some() { excerpt.push('…'); }
                    excerpt
                };
                item = item
                    .child(div().text_xs().text_color(t.muted).child("Your version"))
                    .child(
                        selectable_text(("inline-conflict-current", index), &excerpt(&current), window, cx)
                            .text_sm()
                            .text_color(t.text),
                    )
                    .child(div().text_xs().text_color(t.muted).child("Request proposal"))
                    .child(
                        selectable_text(("inline-conflict-proposal", index), &excerpt(&proposal), window, cx)
                            .text_sm()
                            .text_color(t.text),
                    );
            }
            list = list.child(item);

        }
        let copied_label = if self
            .cache
            .get("inline-conflicts-copied")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            "Copied"
        } else {
            "Copy changes"
        };
        header = header.child(self.button(
            "inline-conflicts-copy",
            copied_label,
            move |s, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                s.cache.insert("inline-conflicts-copied".into(), json!(true));
                cx.spawn(async move |view, cx| {
                    Timer::after(Duration::from_millis(1600)).await;
                    let _ = view.update(cx, |s, cx| {
                        s.cache.remove("inline-conflicts-copied");
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            },
            cx,
        ));
        div().flex().flex_col().gap_2().child(header).child(list)
    }

    pub(super) fn render_proposed_layouts(
        &self,
        layouts: &[Value],
        id_prefix: &str,
        open_key: String,
        open: bool,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = crate::theme::tokens(cx);
        let toggle_id = format!("{id_prefix}-toggle");
        let copy_id = format!("{id_prefix}-copy");
        let copied_key = format!("{id_prefix}-copied");
        let list_id = format!("{id_prefix}-list");
        let label = if open {
            "Hide proposed code".to_owned()
        } else if layouts.len() == 1 {
            "View proposed code".to_owned()
        } else {
            format!("View proposed code ({})", layouts.len())
        };
        let mut header = div().flex().items_center().justify_between().gap_2().child(
            self.button(
                &toggle_id,
                &label,
                move |s, _, cx| {
                    s.cache.insert(open_key.clone(), json!(!open));
                    cx.notify();
                },
                cx,
            ),
        );
        if !open {
            return div().child(header);
        }
        let mut copy = String::new();
        let mut list = div()
            .id(SharedString::from(list_id))
            .max_h(px(height))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2();
        let excerpt = |text: &str| {
            let mut chars = text.chars();
            let mut out: String = chars.by_ref().take(1200).collect();
            if chars.next().is_some() {
                out.push('…');
            }
            out
        };
        for (index, layout) in layouts.iter().enumerate() {
            let page_name = layout["pageName"].as_str().unwrap_or("Page");
            let size_name = layout["sizeName"].as_str().unwrap_or("Layout");
            let heading = format!("{page_name} - {size_name}");
            let html = layout["html"].as_str().unwrap_or_default();
            let css = layout["css"].as_str().unwrap_or_default();
            let js = layout["js"].as_str().unwrap_or_default();
            copy.push_str(&format!("=== {heading} ===\n"));
            let mut item = div()
                .border_t_1()
                .border_color(t.border)
                .pt_2()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(crate::theme::SPACE_2))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text)
                                .child(page_name.to_owned()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(t.muted)
                                .child(size_name.to_owned()),
                        ),
                );
            for (part, text) in [("HTML", html), ("CSS", css), ("JS", js)] {
                if text.trim().is_empty() {
                    continue;
                }
                copy.push_str(&format!("--- {part} ---\n{text}\n"));
                item = item
                    .child(div().text_xs().text_color(t.muted).child(part))
                    .child(
                        selectable_text(
                            SharedString::from(format!("{id_prefix}-{part}-{index}")),
                            &excerpt(text),
                            window,
                            cx,
                        )
                        .text_xs()
                        .text_color(t.text),
                    );
            }
            list = list.child(item);
        }
        let copied_label = if self
            .cache
            .get(&copied_key)
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            "Copied"
        } else {
            "Copy code"
        };
        let copied_key_click = copied_key.clone();
        header = header.child(self.button(
            &copy_id,
            copied_label,
            move |s, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                s.cache.insert(copied_key_click.clone(), json!(true));
                let reset_key = copied_key_click.clone();
                cx.spawn(async move |view, cx| {
                    Timer::after(Duration::from_millis(1600)).await;
                    let _ = view.update(cx, |s, cx| {
                        s.cache.remove(&reset_key);
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
            },
            cx,
        ));
        div().flex().flex_col().gap_2().child(header).child(list)
    }

    fn active_request_live_rect(&self, state: &Value) -> Option<Rect> {
        let project = self.session.project();
        resolve_active_request_rect(project, state, |page, size, id| {
            self.request_target_rect(&RequestTarget::Element { page, size, id })
        })
    }

    pub(super) fn render_request_outline(&self, cx: &mut Context<Self>) -> Option<Div> {
        let shape = self.request_draft.as_ref().and_then(|draft| draft.area.as_ref())
            .map(|area| area.shape.clone())
            .or_else(|| {
                let state = self.cache.get("inline-edit")?;
                let project = self.session.project();
                if state["projectId"] != json!(project.id)
                    || matches!(state["status"].as_str(), None | Some("idle" | "cancelled"))
                {
                    return None;
                }
                self.active_request_live_rect(state)
                    .map(|rect| desegnos_core::RequestShape::Rect { rect })
            })?;
        let [x, y, zoom] = self.camera;
        let color = crate::theme::tokens(cx).accent;
        Some(div().absolute().size_full().child(gpui::canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                use desegnos_core::RequestShape;
                let mut path = PathBuilder::stroke(px(1.5)).dash_array(&[px(5.), px(4.)]);
                let to_screen = |a: f64, b: f64| point(px((x + a * zoom) as f32), px((y + b * zoom) as f32));
                match shape {
                    RequestShape::Rect { rect } => {
                        path.move_to(to_screen(rect.x, rect.y));
                        path.line_to(to_screen(rect.x + rect.width, rect.y));
                        path.line_to(to_screen(rect.x + rect.width, rect.y + rect.height));
                        path.line_to(to_screen(rect.x, rect.y + rect.height));
                    }
                    RequestShape::Ellipse { rect } => {
                        for step in 0..48 {
                            let angle = std::f64::consts::TAU * step as f64 / 48.;
                            let p = to_screen(rect.x + rect.width * (1. + angle.cos()) / 2.,
                                rect.y + rect.height * (1. + angle.sin()) / 2.);
                            if step == 0 { path.move_to(p); } else { path.line_to(p); }
                        }
                    }
                    RequestShape::Polygon { points } | RequestShape::Freehand { points } => {
                        let Some((first, rest)) = points.split_first() else { return; };
                        path.move_to(to_screen(first.x, first.y));
                        for p in rest { path.line_to(to_screen(p.x, p.y)); }
                    }
                }
                path.close();
                if let Ok(path) = path.build() { window.paint_path(path, color); }
            },
        ).size_full()))
    }

    pub(super) fn render_inline_edit_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if self.panel == Some("generation") {
            return None;
        }
        let state = self.cache.get("inline-edit")?.clone();
        if state["projectId"] != json!(self.session.project().id) {
            return None;
        }
        let status = state["status"].as_str().unwrap_or_default();
        if matches!(status, "" | "idle" | "cancelled") {
            return None;
        }
        let t = crate::theme::tokens(cx);
        let target_element_ids: Vec<Uuid> = state["elementIds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
            .collect();
        let item_selected = self
            .selected
            .is_some_and(|(_, id, _)| target_element_ids.contains(&id));
        let focused = self.cache.get("inline-bar-focused") == Some(&json!(true))
            || item_selected;
        let (item_page_id, item_size_id) = request_run_scope(&state);
        let anchor_bounds = self
            .active_request_live_rect(&state)
            .or_else(|| {
                let page_id = state["pageId"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s).ok())?;
                let size_id = state["sizeId"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s).ok());
                self.request_target_rect(&RequestTarget::Boundary {
                    page: page_id,
                    size: size_id,
                })
            })
            .or_else(|| {
                let (page, size) = self.boundary?;
                let page = self.session.project().page(page).ok()?;
                let size = page.sizes.iter().find(|s| s.id == size)?;
                Some(size.rect())
            });
        let [to_x, to_y, zoom] = self.camera;
        let view_width =
            (f64::from(window.viewport_size().width) - LEFT - self.right_inset(f64::from(window.viewport_size().width))).max(200.);
        let view_height = (f64::from(window.viewport_size().height) - TOP - 24.).max(160.);
        let card_width = 400.0_f64.min((view_width - 16.).max(220.));
        let conflicts = state["conflicts"].as_array().map(Vec::as_slice).unwrap_or_default();
        let proposed_layouts = state["proposedLayouts"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let run_id = state["runId"].as_str().unwrap_or_default();
        let conflict_key = format!("inline-conflicts-open:{run_id}");
        let conflicts_open = !conflicts.is_empty() && self.cache.get(&conflict_key) != Some(&json!(false));
        let proposed_key = format!("inline-proposed-open:{run_id}");
        let proposed_open = !proposed_layouts.is_empty()
            && state["changed"] != true
            && self.cache.get(&proposed_key).and_then(Value::as_bool).unwrap_or(false);
        let history = state["history"].as_array().map(Vec::as_slice).unwrap_or_default();
        let chat_height = (view_height * 0.34).clamp(54., 210.);
        let conflict_height = (view_height * 0.24).clamp(48., 160.);
        let proposed_height = (view_height * 0.22).clamp(48., 150.);
        let est_height = (if status == "working" { 86. } else { 147. })
            + chat_height.min(52. * history.len() as f64)
            + if conflicts_open { conflict_height + 28. }
                else if !conflicts.is_empty() { 40. }
                else { 0. }
            + if proposed_open { proposed_height + 28. }
                else if !proposed_layouts.is_empty() && state["changed"] != true { 40. }
                else { 0. };
        let min_left = if self.panels_hidden {
            8.
        } else {
            f64::from(super::tool_flyout_left(self.show_rulers))
        };
        let min_top = if self.show_rulers { 28. } else { 8. };
        let max_left = (view_width - card_width - 8.).max(min_left);
        let max_top = (view_height - est_height - 8.).max(min_top);
        let (left, top) = if let Some(pos) = self.cache.get("inline-bar-pos").and_then(Value::as_array)
            && pos.len() == 2
            && let (Some(px_x), Some(px_y)) = (pos[0].as_f64(), pos[1].as_f64())
        {
            (px_x.clamp(min_left, max_left), px_y.clamp(min_top, max_top))
        } else if let Some(bounds) = anchor_bounds {
            let target_left = to_x - LEFT + bounds.x * zoom;
            let target_right = target_left + bounds.width * zoom;
            let target_top = to_y - TOP + bounds.y * zoom;
            let target_bottom = target_top + bounds.height * zoom;
            let below = target_bottom + 12.;
            let above = target_top - est_height - 12.;
            let right = target_right + 12.;
            let left_side = target_left - card_width - 12.;
            if below + est_height <= view_height - 8. {
                (target_left.clamp(min_left, max_left), below.max(min_top))
            } else if above >= min_top {
                (target_left.clamp(min_left, max_left), above)
            } else if right + card_width <= view_width - 8. {
                (right.max(min_left), target_top.clamp(min_top, max_top))
            } else if left_side >= min_left {
                (left_side, target_top.clamp(min_top, max_top))
            } else {
                (min_left, max_top)
            }
        } else {
            (((view_width - card_width) / 2.).max(min_left), max_top)
        };
        let mut card = div()
            .occlude()
            .cursor(CursorStyle::Arrow)
            .flex()
            .flex_col()
            .gap_2()
            .w(px(card_width as f32))
            .p_3()
            .rounded_md()
            .bg(t.surface)
            .border_1()
            .border_color(t.accent)
            .shadow_lg()
            .opacity(if focused || !conflicts.is_empty() { 1.0 } else { 0.72 })
            .max_h(px((view_height - 16.) as f32))
            .overflow_hidden()
            .child(
                gpui::canvas(
                    {
                        let registry = self.open_request_composer_bounds.clone();
                        move |painted: Bounds<Pixels>, _, _| {
                            registry
                                .borrow_mut()
                                .push(("inline-followup".into(), painted));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_0(),
            )
            .on_drop::<ExternalPaths>(cx.listener(|s, paths: &ExternalPaths, _, cx| {
                s.drop_files_on_request_composer("inline-followup".into(), paths.paths().to_vec(), cx);
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| {
                if s.cache.insert("inline-bar-focused".into(), json!(true)) != Some(json!(true)) {
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        let mut header = div()
            .flex().items_center().gap_2().flex_none()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    s.cache.insert("inline-bar-focused".into(), json!(true));
                    let prev_cached_pos = s.cache.get("inline-bar-pos").cloned();
                    s.start_gesture(
                        MouseButton::Left,
                        super::input_router::GestureKind::RequestCard(
                            super::input_router::RequestCardDrag {
                                key: "inline-bar-pos".into(),
                                request_element: None,
                                request_owner: None,
                                anchor: None,
                                start: (f64::from(e.position.x), f64::from(e.position.y)),
                                orig: (left, top),
                                bounds: (8.0, max_left, 8.0, max_top),
                                prev_cached_pos,
                            },
                        ),
                    );
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child("Request"));
        if let Some(label) = state["destinationLabel"].as_str().map(str::to_owned)
            .or_else(|| self.request_layout_label(item_page_id, item_size_id))
        {
            header = header.child(div().min_w_0().truncate().text_xs().text_color(t.muted).child(label));
        }
        card = card.child(header);

        let tail = Uuid::parse_str(run_id).ok().map(|id| (id, history.len()));
        if self.inline_chat_scroll.1 != tail {
            self.inline_chat_scroll.0.scroll_to_bottom();
            self.inline_chat_scroll.1 = tail;
        }
        if !history.is_empty() {
            let mut transcript = div()
                .id("live-request-conversation")
                .max_h(px(chat_height as f32))
                .min_h(px(0.))
                .overflow_y_scroll()
                .track_scroll(&self.inline_chat_scroll.0)
                .flex().flex_col().gap_2()
                .border_t_1().border_color(t.border_soft).pt_2().pr_1();
            for (index, turn) in history.iter().enumerate() {
                let role = turn["role"].as_str().unwrap_or_default();
                if role == "divider" {
                    transcript = transcript.child(
                        div().w_full().h(px(1.)).bg(t.border_soft).my_1(),
                    );
                    continue;
                }
                let Some(text) = turn["text"].as_str() else { continue; };
                let label = if role == "user" { "You" } else { "AI" };
                let display = format_request_turn_for_display(self.session.project(), role, text);
                transcript = transcript.child(
                    div().flex().flex_col().flex_none().min_w_0().gap_1()
                        .child(div().text_xs().text_color(t.muted).child(label))
                        .child(selectable_text(
                            SharedString::from(format!("live-request-turn:{run_id}:{index}")),
                            &display, window, cx,
                        ).text_sm().text_color(t.text)),
                );
            }
            card = card.child(transcript);
        }

        if status == "working" {
            let step = state["step"].as_str().unwrap_or("Working…").to_owned();
            let project_id = self.session.project().id;
            let cancel_run_id = (!run_id.is_empty()).then(|| run_id.to_owned());
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().text_sm().text_color(t.text).child(step))
                    .child(self.button(
                        "inline-edit-cancel",
                        "Cancel",
                        move |s, _, cx| {
                            s.invoke("cancel_inline_edit", json!({"projectId": project_id, "runId": cancel_run_id}), cx);
                            s.cache.remove("inline-edit");
                            s.cache.remove("inline-bar-pos");
                            if s.input_router.request_card_drag().is_some() {
                                s.input_router.take_gesture();
                            }
                            cx.notify();
                        },
                        cx,
                    )),
            );
        } else {
            if status == "message" && state["changed"] != true {
                card = card.child(div().text_sm().font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text).child("No changes made"));
            }
            if let Some(error) = state["error"].as_str() {
                card = card.child(selectable_text(
                    SharedString::from(format!("inline-result-error:{run_id}")),
                    error, window, cx,
                ).text_sm().text_color(t.danger));
            }
            if !conflicts.is_empty() {
                card = card.child(self.render_inline_conflicts(
                    conflicts, conflict_key, conflicts_open, conflict_height as f32, window, cx,
                ));
            }
            if !proposed_layouts.is_empty() && state["changed"] != true {
                card = card.child(self.render_proposed_layouts(
                    proposed_layouts,
                    "inline-proposed-code",
                    proposed_key,
                    proposed_open,
                    proposed_height as f32,
                    window,
                    cx,
                ));
            }
            let mut actions = div().flex().flex_wrap().items_center().gap_2().flex_none();
            let busy = self.inline_request_busy();
            let mut action_ring_handles: Vec<FocusHandle> = Vec::new();
            if !proposed_layouts.is_empty() && state["changed"] != true {
                let override_state = state.clone();
                actions = actions.child(self.focusable_panel_button(
                    "inline-edit-override",
                    "Apply anyway",
                    false,
                    busy,
                    move |s, window, cx| {
                        s.apply_inline_proposed_code_action(&override_state, window, cx);
                    },
                    cx,
                ));
                if !busy
                    && let Some(h) = self.panel_button_focus_handle("inline-edit-override")
                {
                    action_ring_handles.push(h);
                }
            }
            if Self::inline_request_has_error(&state)
                && Self::extract_retry_request_payload(&state).is_some()
            {
                let retry_state = state.clone();
                actions = actions.child(self.focusable_panel_button(
                    "inline-edit-retry",
                    "Retry",
                    false,
                    busy,
                    move |s, window, cx| {
                        s.cache
                            .insert("pending-retry-focus".into(), json!("inline-edit-retry"));
                        s.retry_inline_request(&retry_state, window, cx);
                    },
                    cx,
                ));
                self.restore_pending_retry_focus("inline-edit-retry", busy, window);
                if !busy
                    && let Some(h) = self.panel_button_focus_handle("inline-edit-retry")
                {
                    action_ring_handles.push(h);
                }
            }
            if status == "variations" {
                let project_id = self.session.project().id;
                let discard_run_id = run_id.to_owned();
                let applying = state["applyingVariation"].is_u64()
                    || self.pending.iter().any(|p| {
                        matches!(
                            p.command.as_str(),
                            "apply_inline_variation" | "discard_inline_variations"
                        ) && p.args["runId"] == state["runId"]
                    });
                let discard_all = crate::ui::button("inline-variations-discard-all", "Discard all", cx);
                actions = actions.child(if applying {
                    crate::ui::disabled(discard_all)
                } else {
                    discard_all.on_click(cx.listener(move |s, _, _, cx| {
                        s.invoke(
                            "discard_inline_variations",
                            json!({
                                "projectId": project_id,
                                "runId": discard_run_id,
                                "variationIndex": null,
                            }),
                            cx,
                        );
                        cx.notify();
                    }))
                });
            } else {
                actions = actions.child(self.button(
                    "inline-edit-keep",
                    if conflicts.is_empty() && state["changed"] == true { "Keep" } else { "Done" },
                    |s, _, cx| {
                        if let Some(run) = s.cache.get("inline-edit") {
                            let dismissed_key = format!("inline-dismissed:{}", s.session.project().id);
                            s.cache.insert(dismissed_key, run["runId"].clone());
                        }
                        s.cache.remove("inline-edit");
                        s.cache.remove("inline-bar-focused");
                        s.cache.remove("inline-bar-pos");
                        if s.input_router.request_card_drag().is_some() {
                            s.input_router.take_gesture();
                        }
                        s.fields.reset("inline-followup");
                        cx.notify();
                    },
                    cx,
                ));
            }
            if let Some(revision) = state["appliedRevision"].as_u64()
                && revision == self.session.project().revision && self.workspace["canUndo"] == true
            {
                actions = actions.child(self.button(
                    "inline-edit-reject",
                    "Reject",
                    move |s, _, cx| {
                        s.cache.remove("inline-edit");
                        s.cache.remove("inline-bar-focused");
                        s.cache.remove("inline-bar-pos");
                        if s.input_router.request_card_drag().is_some() {
                            s.input_router.take_gesture();
                        }
                        s.fields.reset("inline-followup");
                        s.invoke("undo_project", json!({
                            "projectId": s.session.project().id,
                            "revision": revision,
                        }), cx);
                        cx.notify();
                    },
                    cx,
                ));
            }
            let key = "inline-followup";
            let fresh = !self.fields.contains(key);
            let input = self.fields.state(key, "", FieldMode::Multiline, window, cx);
            if fresh {
                input.update(cx, |input, cx| {
                    input.set_placeholder("Reply…", window, cx)
                });
                cx.subscribe_in(&input, window, |s, input, event, window, cx| {
                    if let InputEvent::PressEnter { secondary } = event
                        && should_send_on_enter(s.request_enter_sends(), *secondary)
                    {
                        super::inline_text::drop_entered_newline(input, window, cx);
                        let prompt = input.read(cx).value().trim().to_owned();
                        let has_att = s
                            .request_draft_attachments
                            .get("inline-followup")
                            .is_some_and(|l| !l.is_empty());
                        if !prompt.is_empty() || has_att {
                            if s.composer_prompt_exceeds_limit("inline-followup", &prompt) {
                                s.set_notice(
                                    "Shorten the reply or attach smaller files.",
                                    true,
                                    cx,
                                );
                                cx.stop_propagation();
                                return;
                            }
                            let merged = s.consume_composer_attachments_into_prompt(
                                "inline-followup",
                                prompt,
                                cx,
                            );
                            s.send_inline_followup(merged, window, cx);
                        }
                        cx.stop_propagation();
                    }
                })
                .detach();
            }
            let send_input = input.clone();
            let (scope_picker, scope_handles) =
                self.request_scope_picker("inline-followup-scope", busy, cx);
            let send_handle =
                self.fields.control_handle("inline-followup-send".into(), !busy, cx);
            let mut ring = action_ring_handles;
            ring.push(input.read(cx).focus_handle(cx));
            ring.extend(scope_handles);
            if !busy {
                ring.push(send_handle.clone());
            }
            self.fields.push_composer_ring(ring);
            let followup_attachments = self.render_composer_attachment_chips("inline-followup", cx);
            let followup = div()
                .flex()
                .flex_col()
                .gap_2()
                .w_full()
                .flex_none()
                .child(
                    div()
                        .w_full()
                        .border_1()
                        .border_color(t.border)
                        .rounded(px(crate::theme::RADIUS_SM))
                        .bg(t.surface_raised)
                        .child(Input::new(&input).appearance(false).w_full().h(px(72.))),
                )
                .when_some(followup_attachments, |d, chips| d.child(chips))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(scope_picker)
                        .child(
                            self.panel_button(
                                "inline-edit-followup-send",
                                if busy { "Request running…" } else { "Send reply" },
                                true,
                                busy,
                                move |s, window, cx| {
                                    let prompt = send_input.read(cx).value().trim().to_owned();
                                    let has_att = s
                                        .request_draft_attachments
                                        .get("inline-followup")
                                        .is_some_and(|l| !l.is_empty());
                                    if !prompt.is_empty() || has_att {
                                        if s.composer_prompt_exceeds_limit("inline-followup", &prompt) {
                                            s.set_notice(
                                                "Shorten the reply or attach smaller files.",
                                                true,
                                                cx,
                                            );
                                            return;
                                        }
                                        let merged = s.consume_composer_attachments_into_prompt(
                                            "inline-followup",
                                            prompt,
                                            cx,
                                        );
                                        s.send_inline_followup(merged, window, cx);
                                    }
                                },
                                cx,
                            )
                            .track_focus(&send_handle)
                            .focus(move |s| s.border_color(t.text)),
                        ),
                );
            card = card.child(actions).child(followup);
        }

        Some(div()
                .absolute()
                .left(px(left as f32))
                .top(px(top as f32))
                .child(card))
    }

    pub(super) fn inline_request_has_error(state: &Value) -> bool {
        state["status"] == "failed"
            || (state["status"] == "review" && state["changed"] != true)
            || state["error"]
                .as_str()
                .is_some_and(|err| !err.trim().is_empty())
            || (state["status"] == "variations"
                && state["variations"].as_array().is_some_and(|vars| {
                    vars.iter().any(|variation| {
                        variation["status"] == "failed"
                            || variation["error"]
                                .as_str()
                                .is_some_and(|err| !err.trim().is_empty())
                    })
                }))
    }

    pub(super) fn extract_retry_request_payload(state: &Value) -> Option<(String, Vec<Value>)> {
        let history = state["history"].as_array()?;
        let idx = history.iter().rposition(|turn| {
            turn["role"] == "user"
                && turn["text"]
                    .as_str()
                    .map(str::trim)
                    .is_some_and(|text| !text.is_empty())
        })?;
        let prompt = history[idx]["text"].as_str()?.trim().to_owned();
        let mut prior = history[..idx].to_vec();
        while prior.last().is_some_and(|turn| turn["role"] == "divider") {
            prior.pop();
        }
        Some((prompt, prior))
    }

    pub(super) fn retry_inline_request(
        &mut self,
        state: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.inline_request_busy() {
            return;
        }
        let Some((prompt, prior_history)) = Self::extract_retry_request_payload(state) else {
            return;
        };
        let project_id = self.session.project().id;
        let page_id = state["pageId"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok());
        let size_id = state["sizeId"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok());
        let expected_owner = if state["owner"].is_null() {
            json!(self.request_owner_id())
        } else {
            state["owner"].clone()
        };
        let generation_mode = if state["generationMode"].is_null() {
            json!(self.session.project().generation_mode)
        } else {
            state["generationMode"].clone()
        };
        let requested_variations = state["variationCount"]
            .as_u64()
            .and_then(|v| u8::try_from(v).ok())
            .filter(|v| matches!(v, 1 | 3))
            .or_else(|| {
                (state["variations"].as_array().is_some_and(|v| v.len() == 3)
                    || state["variationFinishReasons"]
                        .as_array()
                        .is_some_and(|v| v.len() == 3))
                .then_some(3)
            })
            .unwrap_or(1);
        let variations = if generation_mode == json!("global") {
            1u8
        } else {
            requested_variations
        };
        let retry_thread_id = state["threadId"]
            .as_str()
            .or_else(|| state["requestId"].as_str())
            .and_then(|s| Uuid::parse_str(s).ok());
        let mut request_args = json!({
            "projectId": project_id,
            "pageId": state["pageId"],
            "sizeId": state["sizeId"],
            "areaRect": state["areaRect"],
            "elementIds": state["elementIds"],
            "prompt": prompt,
            "history": if prior_history.is_empty() {
                Value::Null
            } else {
                Value::Array(prior_history)
            },
            "retryThreadId": retry_thread_id,
            "expectedOwner": expected_owner,
            "generationMode": generation_mode,
            "variations": variations,
        });
        if state["pointerIds"]
            .as_array()
            .is_some_and(|ids| !ids.is_empty())
        {
            request_args["pointerIds"] = state["pointerIds"].clone();
        }
        self.cache
            .remove(&format!("inline-dismissed:{project_id}"));
        let pending = super::code_drawer::PendingAfterCodeApply {
            project: project_id,
            request_args,
            notice: None,
            clear_request_draft: false,
            clear_inline_followup: false,
            clear_open_element_request: false,
        };
        self.run_request_after_code_drafts(page_id.zip(size_id), pending, window, cx);
    }

    pub(super) fn apply_inline_proposed_code_action(
        &mut self,
        state: &Value,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.inline_request_busy() {
            return;
        }
        let Some(layouts) = state["proposedLayouts"].as_array().filter(|l| !l.is_empty()) else {
            return;
        };
        let project_id = self.session.project().id;
        let expected_owner = if state["owner"].is_null() {
            json!(self.request_owner_id())
        } else {
            state["owner"].clone()
        };
        let thread_id = state["threadId"]
            .as_str()
            .or_else(|| state["requestId"].as_str())
            .and_then(|s| Uuid::parse_str(s).ok());
        self.invoke(
            "apply_inline_proposed_code",
            json!({
                "projectId": project_id,
                "expectedOwner": expected_owner,
                "threadId": thread_id,
                "layouts": layouts,
            }),
            cx,
        );
    }

    fn send_inline_followup(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.inline_request_busy() {
            return;
        }
        let Some(state) = self.cache.get("inline-edit").cloned() else {
            return;
        };
        let project_id = self.session.project().id;
        let generation_mode = self.session.project().generation_mode;
        let pending = super::code_drawer::PendingAfterCodeApply {
            project: project_id,
            request_args: json!({
                "projectId": project_id,
                "continueRunId": state["runId"],
                "prompt": prompt,
                "expectedOwner": state["owner"],
                "generationMode": generation_mode,
                "variations": 1,
            }),
            notice: None,
            clear_request_draft: false,
            clear_inline_followup: true,
            clear_open_element_request: false,
        };
        self.run_request_after_code_drafts(None, pending, window, cx);
    }
    fn effective_request_variations(&self) -> u8 {
        if self.session.project().generation_mode == desegnos_core::GenerationMode::Global {
            1
        } else if self.request_variations == 3 {
            3
        } else {
            1
        }
    }

    pub(super) fn request_variation_picker(
        &mut self,
        prefix: &str,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> (Div, Vec<FocusHandle>) {
        let t = crate::theme::tokens(cx);
        let is_global =
            self.session.project().generation_mode == desegnos_core::GenerationMode::Global;
        let current = self.effective_request_variations();
        let specs = [
            ("1x", "1×", 1u8, "Apply one edit in place"),
            (
                "3x",
                "3×",
                3u8,
                "Generate 3 side-by-side variations on the canvas",
            ),
        ];
        let mut enabled_handles = Vec::new();
        let mut enabled_values = Vec::new();
        let all_handles: Vec<(FocusHandle, bool)> = specs
            .iter()
            .map(|(slug, _, value, _)| {
                let option_disabled = busy || (*value == 3 && is_global);
                let handle =
                    self.fields
                        .control_handle(format!("{prefix}-{slug}"), !option_disabled, cx);
                if !option_disabled {
                    enabled_handles.push(handle.clone());
                    enabled_values.push(*value);
                }
                (handle, option_disabled)
            })
            .collect();
        let roving_handles = Rc::new(enabled_handles.clone());
        let roving_values = Rc::new(enabled_values);
        let mut enabled_pos = 0usize;
        let picker = div()
            .flex()
            .items_center()
            .flex_none()
            .p(px(2.))
            .rounded(px(crate::theme::RADIUS_SM))
            .bg(t.surface_muted)
            .border_1()
            .border_color(t.border)
            .children(specs.into_iter().zip(all_handles).map(
                |((slug, label, value, tip), (handle, option_disabled))| {
                    let active = current == value;
                    let tip = if value == 3 && is_global {
                        "3× variations require Element or Page scope"
                    } else {
                        tip
                    };
                    let cur_enabled_idx = if !option_disabled {
                        let i = enabled_pos;
                        enabled_pos += 1;
                        Some(i)
                    } else {
                        None
                    };
                    let r_handles = roving_handles.clone();
                    let r_values = roving_values.clone();
                    div()
                        .id(SharedString::from(format!("{prefix}-{slug}")))
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(crate::theme::RADIUS_SM - 1.))
                        .border_1()
                        .border_color(rgba(0x00000000))
                        .text_size(px(crate::theme::TEXT_XS))
                        .track_focus(&handle)
                        .focus(move |s| s.border_color(t.accent))
                        .tooltip(crate::ui::tip(tip))
                        .when(active, |d| {
                            d.bg(t.surface_raised)
                                .text_color(t.text)
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .when(!active && !option_disabled, |d| {
                            d.text_color(t.muted).hover(move |s| s.text_color(t.text))
                        })
                        .when(option_disabled, |d| {
                            d.text_color(t.muted).opacity(0.4).cursor_default()
                        })
                        .when(!option_disabled, |d| d.cursor_pointer())
                        .child(label)
                        .when(!option_disabled, |d| {
                            d.on_click(cx.listener(move |s, _, _, cx| {
                                if s.request_variations != value {
                                    s.request_variations = value;
                                    if value == 3 && !s.cache.contains_key("get_ai_settings") {
                                        s.invoke(
                                            "get_ai_settings",
                                            json!({"refreshModels": false}),
                                            cx,
                                        );
                                    }
                                    cx.notify();
                                }
                            }))
                            .on_key_down(cx.listener(
                                move |s, event: &KeyDownEvent, window, cx| {
                                    let mods = event.keystroke.modifiers;
                                    if mods.control || mods.alt || mods.platform {
                                        return;
                                    }
                                    if matches!(event.keystroke.key.as_str(), "left" | "right")
                                        && let Some(idx) = cur_enabled_idx
                                        && r_handles.len() > 1
                                    {
                                        cx.stop_propagation();
                                        let next = if event.keystroke.key == "right" {
                                            (idx + 1) % r_handles.len()
                                        } else {
                                            (idx + r_handles.len() - 1) % r_handles.len()
                                        };
                                        window.focus(&r_handles[next]);
                                        let next_val = r_values[next];
                                        if s.request_variations != next_val {
                                            s.request_variations = next_val;
                                            if next_val == 3
                                                && !s.cache.contains_key("get_ai_settings")
                                            {
                                                s.invoke(
                                                    "get_ai_settings",
                                                    json!({"refreshModels": false}),
                                                    cx,
                                                );
                                            }
                                        }
                                        cx.notify();
                                    }
                                },
                            ))
                        })
                },
            ));
        (picker, enabled_handles)
    }

    fn variation_estimate_label(
        &self,
        prompt: &str,
        page_id: Option<Uuid>,
        size_id: Option<Uuid>,
    ) -> (String, bool) {
        let layout_bytes = page_id
            .and_then(|pid| self.session.project().page(pid).ok())
            .and_then(|page| {
                let size = size_id
                    .and_then(|sid| page.size(sid))
                    .unwrap_or_else(|| page.base_size());
                size.document_source()
                    .map(|code| code.html.len() + code.css.len() + code.js.len())
            })
            .unwrap_or(0);
        format_variation_estimate(
            self.cache.get("get_ai_settings"),
            prompt.len(),
            layout_bytes,
            3,
        )
    }

    pub(super) fn render_inline_variation_frames(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let Some(state) = self.cache.get("inline-edit").cloned() else {
            return Vec::new();
        };
        if state["projectId"] != json!(self.session.project().id) {
            return Vec::new();
        }
        let status = state["status"].as_str().unwrap_or_default();
        if !matches!(status, "working" | "variations") {
            return Vec::new();
        }
        let Some(variations) = state["variations"].as_array() else {
            return Vec::new();
        };
        if variations.is_empty() {
            return Vec::new();
        }
        let (page_id, size_id) = request_run_scope(&state);
        let boundary = page_id
            .and_then(|pid| self.session.project().page(pid).ok())
            .and_then(|page| {
                size_id
                    .and_then(|sid| page.size(sid))
                    .or_else(|| Some(page.base_size()))
            })
            .map(|size| size.rect())
            .or_else(|| {
                let (p, s) = self.boundary?;
                let page = self.session.project().page(p).ok()?;
                page.size(s).map(|size| size.rect())
            });
        let Some(boundary) = boundary else {
            return Vec::new();
        };
        let viewport = window.viewport_size();
        let t = crate::theme::tokens(cx);
        let project_id = self.session.project().id;
        let run_id = state["runId"].as_str().unwrap_or_default().to_owned();
        let can_act = status == "variations";
        let applying = state["applyingVariation"].is_u64()
            || self.pending.iter().any(|p| {
                matches!(
                    p.command.as_str(),
                    "apply_inline_variation" | "discard_inline_variations"
                ) && p.args["runId"] == state["runId"]
            });
        let zoom = self.camera[2];
        let strip_origin = self
            .cache
            .get("variation-strip-origin")
            .filter(|v| v["runId"].as_str() == Some(run_id.as_str()))
            .and_then(|v| Some((v["x"].as_f64()?, v["y"].as_f64()?)))
            .filter(|origin| {
                variation_strip_is_free_for_zoom(
                    self.session.project(),
                    boundary,
                    *origin,
                    variations.len(),
                    zoom,
                )
            })
            .unwrap_or_else(|| {
                let origin = variation_strip_origin_for_zoom(
                    self.session.project(),
                    boundary,
                    variations.len(),
                    zoom,
                );
                self.cache.insert(
                    "variation-strip-origin".into(),
                    json!({ "runId": run_id, "x": origin.0, "y": origin.1 }),
                );
                origin
            });
        let screen_rects = variation_frame_screen_rects(
            strip_origin,
            boundary,
            self.camera,
            variations.len(),
        );
        let mut frames = Vec::new();

        for variation in variations {
            let var_status = variation["status"].as_str().unwrap_or("pending");
            if var_status == "discarded" {
                continue;
            }
            let index = variation["index"].as_u64().unwrap_or(0) as usize;
            let label = variation["label"]
                .as_str()
                .unwrap_or("Option")
                .to_owned();
            let pinned = variation["pinned"] == true;
            let screen_rect = screen_rects.get(index).copied().unwrap_or_else(|| {
                let single = variation_frame_screen_rects(
                    strip_origin,
                    boundary,
                    self.camera,
                    index + 1,
                );
                single[index]
            });
            let screen_left = screen_rect.x;
            let screen_top = screen_rect.y;
            let screen_w = screen_rect.width;
            let screen_h = screen_rect.height;
            let header_h = VARIATION_HEADER_HEIGHT;
            if screen_left >= f64::from(viewport.width)
                || screen_top - header_h >= f64::from(viewport.height)
                || screen_left + screen_w <= 0.
                || screen_top + screen_h <= 0.
            {
                continue;
            }

            let preview_image = variation["previewPath"].as_str().and_then(|path| {
                self.variation_previews
                    .entry(path.to_owned())
                    .or_insert_with(|| {
                        let bytes = std::fs::read(path).ok()?;
                        Some(Arc::new(Image::from_bytes(ImageFormat::Png, bytes)))
                    })
                    .clone()
            });

            let mut header = div()
                .h(px(header_h as f32))
                .px(px(6.))
                .flex()
                .items_center()
                .justify_between()
                .gap_1()
                .bg(t.surface)
                .border_b_1()
                .border_color(t.border)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text)
                                .whitespace_nowrap()
                                .child(label.clone()),
                        )
                        .when(var_status != "ready", |d| {
                            let status_text = match var_status {
                                "working" => "Generating…".to_owned(),
                                "pending" => "Queued".to_owned(),
                                "stopped" => "Stopped".to_owned(),
                                "failed" => "Failed".to_owned(),
                                "conflict" => "Conflict".to_owned(),
                                "no_change" => "No changes".to_owned(),
                                other => other.to_owned(),
                            };
                            let status_color = if matches!(var_status, "conflict" | "failed") {
                                t.danger
                            } else {
                                t.muted
                            };
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(status_color)
                                    .whitespace_nowrap()
                                    .child(status_text),
                            )
                        }),
                );

            if var_status == "ready" && can_act {
                let apply_run = run_id.clone();
                let pin_run = run_id.clone();
                let discard_run = run_id.clone();
                let mut controls = div().flex().items_center().gap_1().flex_none();
                let apply_btn = crate::ui::primary_button(
                    SharedString::from(format!("variation-apply-{index}")),
                    "Apply",
                    cx,
                )
                .h(px(22.))
                .min_h(px(22.))
                .px(px(6.))
                .text_xs();
                controls = controls.child(if applying {
                    crate::ui::disabled(apply_btn)
                } else {
                    apply_btn.on_click(cx.listener(move |s, _, _, cx| {
                        s.invoke(
                            "apply_inline_variation",
                            json!({
                                "projectId": project_id,
                                "runId": apply_run,
                                "variationIndex": index,
                            }),
                            cx,
                        );
                    }))
                });
            let variations_len = variations.len();
            let pin_btn = crate::ui::button(
                SharedString::from(format!("variation-pin-{index}")),
                if pinned { "Pinned" } else { "Pin" },
                cx,
            )
            .h(px(22.))
            .min_h(px(22.))
            .px(px(6.))
            .text_xs();
            controls = controls.child(if pinned || applying {
                crate::ui::disabled(pin_btn)
            } else {
                pin_btn.on_click(cx.listener(move |s, _, _, cx| {
                    let pin_rect = variation_pin_world_rect_outside_strip(
                        s.session.project(),
                        boundary,
                        strip_origin,
                        index,
                        variations_len,
                        zoom,
                    );
                    s.invoke(
                        "pin_inline_variation",
                        json!({
                            "projectId": project_id,
                            "runId": pin_run,
                            "variationIndex": index,
                            "rect": pin_rect,
                        }),
                        cx,
                    );
                }))
            });
                let discard_btn = crate::ui::button(
                    SharedString::from(format!("variation-discard-{index}")),
                    "Discard",
                    cx,
                )
                .h(px(22.))
                .min_h(px(22.))
                .px(px(6.))
                .text_xs();
                controls = controls.child(if applying {
                    crate::ui::disabled(discard_btn)
                } else {
                    discard_btn.on_click(cx.listener(move |s, _, _, cx| {
                        s.invoke(
                            "discard_inline_variations",
                            json!({
                                "projectId": project_id,
                                "runId": discard_run,
                                "variationIndex": index,
                            }),
                            cx,
                        );
                    }))
                });
                header = header.child(controls);
            } else if var_status == "conflict" && can_act {
                let discard_run = run_id.clone();
                let discard_btn = crate::ui::button(
                    SharedString::from(format!("variation-discard-{index}")),
                    "Discard",
                    cx,
                )
                .h(px(22.))
                .min_h(px(22.))
                .px(px(6.))
                .text_xs();
                header = header.child(div().flex().items_center().gap_1().flex_none().child(
                    if applying {
                        crate::ui::disabled(discard_btn)
                    } else {
                        discard_btn.on_click(cx.listener(move |s, _, _, cx| {
                            s.invoke(
                                "discard_inline_variations",
                                json!({
                                    "projectId": project_id,
                                    "runId": discard_run,
                                    "variationIndex": index,
                                }),
                                cx,
                            );
                        }))
                    },
                ));
            }

            let body = if var_status != "conflict"
                && let Some(image) = preview_image
            {
                div()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.))
                    .bg(rgb(0xffffff))
                    .child(img(image).size_full().object_fit(ObjectFit::Contain))
            } else {
                let message = variation["error"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| {
                        (var_status == "no_change")
                            .then(|| variation["summary"].as_str().map(str::to_owned))
                            .flatten()
                    })
                    .unwrap_or_else(|| match var_status {
                        "working" => "Rendering variation…".into(),
                        "pending" => "Waiting for previous variation…".into(),
                        "stopped" => "Stopped by spending limit.".into(),
                        "conflict" => "This option conflicted with your edits.".into(),
                        "no_change" => "No changes made.".into(),
                        _ => "No preview available.".into(),
                    });
                let is_err = matches!(var_status, "failed" | "stopped" | "conflict");
                div()
                    .flex_1()
                    .w_full()
                    .min_w_0()
                    .p_3()
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .bg(t.surface_muted)
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .text_center()
                            .overflow_hidden()
                            .text_xs()
                            .text_color(if is_err { t.danger } else { t.muted })
                            .child(message),
                    )
            };

            let frame = div()
                .id(SharedString::from(format!("inline-variation-frame-{index}")))
                .occlude()
                .cursor(CursorStyle::Arrow)
                .absolute()
                .left(px(screen_left as f32))
                .top(px((screen_top - header_h) as f32))
                .w(px(screen_w as f32))
                .h(px((screen_h + header_h) as f32))
                .flex()
                .flex_col()
                .overflow_hidden()
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(match var_status {
                    "ready" => t.accent,
                    "conflict" | "failed" => t.danger,
                    _ => t.border,
                })
                .bg(t.surface)
                .shadow_md()
                .child(header)
                .child(body);
            frames.push(frame);
        }
        frames
    }

    pub(super) fn request_scope_picker(
        &mut self,
        prefix: &str,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> (Div, Vec<FocusHandle>) {
        let t = crate::theme::tokens(cx);
        let mode = self.session.project().generation_mode;
        let specs = [
            (
                "global",
                "Global",
                desegnos_core::GenerationMode::Global,
                "Edit anywhere in this project file",
            ),
            (
                "page",
                "Page",
                desegnos_core::GenerationMode::Page,
                "Edit anywhere inside this boundary/layout",
            ),
            (
                "element",
                "Element",
                desegnos_core::GenerationMode::Element,
                "Edit only the targeted element",
            ),
        ];
        let handles: Vec<FocusHandle> = specs
            .iter()
            .map(|(slug, _, _, _)| {
                self.fields
                    .control_handle(format!("{prefix}-{slug}"), !busy, cx)
            })
            .collect();
        let enabled_handles = if busy { Vec::new() } else { handles.clone() };
        let roving_handles = Rc::new(handles.clone());
        let roving_modes = Rc::new(specs.map(|(_, _, value, _)| value));
        let picker = div()
            .flex()
            .items_center()
            .flex_none()
            .p(px(2.))
            .rounded(px(crate::theme::RADIUS_SM))
            .bg(t.surface_muted)
            .border_1()
            .border_color(t.border)
            .children(
                specs
                    .into_iter()
                    .zip(handles)
                    .enumerate()
                    .map(|(idx, ((slug, label, value, tip), handle))| {
                        let active = mode == value;
                        let r_handles = roving_handles.clone();
                        let r_modes = roving_modes.clone();
                        div()
                            .id(SharedString::from(format!("{prefix}-{slug}")))
                            .px(px(7.))
                            .py(px(2.))
                            .rounded(px(crate::theme::RADIUS_SM - 1.))
                            .border_1()
                            .border_color(rgba(0x00000000))
                            .text_size(px(crate::theme::TEXT_XS))
                            .track_focus(&handle)
                            .focus(move |s| s.border_color(t.accent))
                            .tooltip(crate::ui::tip(tip))
                            .when(active, |d| {
                                d.bg(t.surface_raised)
                                    .text_color(t.text)
                                    .font_weight(FontWeight::MEDIUM)
                            })
                            .when(!active && !busy, |d| {
                                d.text_color(t.muted).hover(move |s| s.text_color(t.text))
                            })
                            .when(busy, |d| {
                                d.text_color(t.muted).opacity(0.4).cursor_default()
                            })
                            .when(!busy, |d| d.cursor_pointer())
                            .child(label)
                            .when(!busy, |d| {
                                d.on_click(cx.listener(move |s, _, _, cx| {
                                    if value == desegnos_core::GenerationMode::Global {
                                        s.request_variations = 1;
                                    }
                                    if s.session.project().generation_mode != value {
                                        s.execute(Command::SetGenerationMode { mode: value }, cx);
                                    }
                                }))
                                .on_key_down(cx.listener(
                                    move |s, event: &KeyDownEvent, window, cx| {
                                        let mods = event.keystroke.modifiers;
                                        if mods.control || mods.alt || mods.platform {
                                            return;
                                        }
                                        if matches!(event.keystroke.key.as_str(), "left" | "right")
                                            && !r_handles.is_empty()
                                        {
                                            cx.stop_propagation();
                                            let next = if event.keystroke.key == "right" {
                                                (idx + 1) % r_handles.len()
                                            } else {
                                                (idx + r_handles.len() - 1) % r_handles.len()
                                            };
                                            window.focus(&r_handles[next]);
                                            let next_mode = r_modes[next];
                                            if next_mode == desegnos_core::GenerationMode::Global {
                                                s.request_variations = 1;
                                            }
                                            if s.session.project().generation_mode != next_mode {
                                                s.execute(
                                                    Command::SetGenerationMode { mode: next_mode },
                                                    cx,
                                                );
                                            }
                                        }
                                    },
                                ))
                            })
                    }),
            );
        (picker, enabled_handles)
    }

    fn request_card_target_rect(&self,target:&RequestTarget)->Option<Rect>{
        let RequestTarget::Element{page,size,id}=target else{
            return self.request_target_rect(target);
        };
        let matches=|hit:&Hit|hit.page==*page&&hit.element.id==*id&&size.is_none_or(|s|s==hit.size);
        let selected=self.selected.is_some_and(|(p,i,s)|p==*page&&i==*id&&size.is_none_or(|target|target==s))
            ||self.additional.iter().any(|(p,i,s)|*p==*page&&*i==*id&&size.is_none_or(|target|target==*s));
        let hit=if selected{self.selection().into_iter().find(matches)}else{None}
            .or_else(||self.hits.iter().find(|h|matches(h)).cloned())?;
        let artboard=(hit.page,hit.size);
        let quad=if let Some(group)=self.auto_fit_group_quad(&hit){group}else{
            if self.is_dormant_hit(&hit)||self.cef_canvas.is_hidden_in_dom(artboard,*id)||!hit.painted{return None;}
            self.scene_quad_for(&hit)
        };
        let rect=quad.aabb();
        ([rect.x,rect.y,rect.width,rect.height].iter().all(|n|n.is_finite())
            &&rect.width>0.&&rect.height>0.).then_some(rect)
    }

    fn request_draft_editor(
        &mut self,
        draft: RequestDraft,
        element: Option<(ElementDraftKey, ElementRequestDraft)>,
        multiple: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let id = element.as_ref().map(|(id, _)| *id);
        let overlay_action=id.filter(|key|draft.targets.iter().any(|target|matches!(target,RequestTarget::Pointer{id}if *id==key.id)))
            .filter(|key|self.session.project().pointers.iter().find(|p|p.id==key.id)
                .is_some_and(|p|self.pointer_overlay_can_add(p)));
        let scroll_action=id.filter(|key|draft.targets.iter().any(|target|matches!(target,RequestTarget::Pointer{id}if *id==key.id)))
            .filter(|key|self.session.project().pointers.iter().find(|p|p.id==key.id)
                .is_some_and(|p|self.pointer_scroll_can_add(p)));
        let project = self.session.project().id;
        let owner = self.request_owner_id();
        let key = id.map(element_draft_field).unwrap_or_else(|| "request-draft".into());
        let position_key = id.map_or_else(|| "request-draft-pos".to_owned(), |id| format!("request-draft-pos:{id}"));
        let focus_on_open = id.is_none() || self.input_router.overlays.open_element_request() == id;
        let initial_text = element.as_ref().map(|(_, draft)| draft.text.as_str()).unwrap_or_default();
        let has_attachments = self
            .request_draft_attachments
            .get(&key)
            .is_some_and(|list| !list.is_empty());
        let draft_empty = (!self.fields.contains(&key)
            || self.fields.value(&key, cx).trim().is_empty())
            && !has_attachments;
        let target_selected = request_draft_target_selected(
            &draft, self.selected, &self.additional, self.boundary, self.reference, self.pointer,
        );
        if id.is_none()
            && should_dismiss_empty_request_draft(&draft, draft_empty, self.tool, target_selected)
        {
            self.request_draft = None;
            self.cache.remove("request-targets");
            self.cache.remove("request-area");
            self.fields.reset(&key);
            return None;
        }
        let anchor = draft
            .targets
            .iter()
            .find_map(|target| self.request_card_target_rect(target));
        let bounds = draft
            .area
            .as_ref()
            .map(|area| area.shape.bounds())
            .or(anchor)
            .or_else(|| draft.targets.iter().find_map(|target| {
                target_layout_in_project(self.session.project(), target)
                    .and_then(|(page, size)| self.canvas_target_rect(self.session.project(), page, size, None))
            }))
            .or_else(|| {
                let (page, size) = self.boundary?;
                let page = self.session.project().page(page).ok()?;
                let size = page.sizes.iter().find(|s| s.id == size)?;
                Some(size.rect())
            })?;
        let fresh = !self.fields.contains(&key);
        let input = self.fields.state(&key, initial_text.to_owned(), FieldMode::Multiline, window, cx);
        if fresh {
            if id.is_none() {
                self.cache.remove(&position_key);
            }
            input.update(cx, |input, cx| {
                input.set_placeholder("What should happen here?", window, cx)
            });
            let mut was_empty = initial_text.trim().is_empty();
            let input_key = key.clone();
            cx.subscribe_in(&input, window, move |s, input, event, window, cx| {
                if s.session.project().id != project
                    || s.fields.existing_state(&input_key).as_ref() != Some(input)
                    || (id.is_none() && s.request_draft.is_none())
                    || (id.is_some() && s.request_owner_id() != owner)
                {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        let value = input.read(cx).value();
                        let empty = value.trim().is_empty();
                        if let Some(id) = id
                            && let Some(owner) = owner
                            && let Some(saved) = s.saved_request_drafts.get_mut(&owner).and_then(|drafts| drafts.get_mut(&id))
                            && saved.text != value.as_str()
                        {
                            saved.text = value.to_string();
                            s.persist_element_request(id, cx);
                        }
                        if empty != was_empty {
                            was_empty = empty;
                            cx.notify();
                        }
                    }
                    InputEvent::PressEnter { secondary } => {
                        if should_send_on_enter(s.request_enter_sends(), *secondary) {
                            super::inline_text::drop_entered_newline(input, window, cx);
                            if let Some(id) = id {
                                s.send_element_requests(id, false, window, cx);
                            } else {
                                s.save_request_draft(
                                    input.read(cx).value().to_string(),
                                    window,
                                    cx,
                                );
                            }
                            cx.stop_propagation();
                        }
                    }
                    _ => {}
                }
            })
            .detach();
            if focus_on_open {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
        }
        let [to_x, to_y, zoom] = self.camera;
        let view_width =
            (f64::from(window.viewport_size().width) - LEFT - self.right_inset(f64::from(window.viewport_size().width))).max(0.);
        let view_height = (f64::from(window.viewport_size().height) - TOP - 24.).max(0.);
        let base_width = if multiple {
            REQUEST_EDITOR_MULTIPLE_WIDTH
        } else {
            REQUEST_EDITOR_WIDTH
        };
        let element_request = draft.area.is_none()
            && matches!(draft.targets.as_slice(), [RequestTarget::Element { .. }]);
        let ruler = if self.show_rulers { f64::from(super::view::RULER) } else { 0. };
        let min_left = if element_request && !self.panels_hidden {
            (20. + f64::from(crate::theme::SPACE_4) + 44. + f64::from(crate::theme::SPACE_3))
                .max(ruler + 8.)
        } else if element_request { ruler + 8. } else { 8. };
        let min_top = if element_request {
            (ruler + 8.).max(if self.panels_hidden { 48. } else { 8. })
        } else { 8. };
        let width = if element_request {
            base_width.min((view_width - min_left - 8.).max(1.))
        } else {
            base_width.min((view_width - 16.).max(180.))
        };
        let compact = element_request && width < base_width;
        let show_variation_estimate = self.effective_request_variations() == 3;
        let height = REQUEST_EDITOR_HEIGHT
            + if has_attachments { 30. } else { 0. }
            + if show_variation_estimate { 22. } else { 0. }
            + if overlay_action.is_some() || scroll_action.is_some() { 32. } else { 0. }
            + if compact {
                if width < 160. { 100. } else if width < 220. { 64. } else { 32. }
            } else { 0. };
        let max_left = (view_width - width - 8.).max(min_left);
        let max_top = (view_height - height - 8.).max(min_top);
        let limits = (min_left, max_left, min_top, max_top);
        let screen_rect = |bounds: Rect| Rect {
            x: to_x - LEFT + bounds.x * zoom,
            y: to_y - TOP + bounds.y * zoom,
            width: bounds.width * zoom,
            height: bounds.height * zoom,
        };
        let target = screen_rect(bounds);
        let element_anchor = anchor.is_some() && element_request;
        let initial = if element_anchor {
            request_card_inside_bounds(target, (width, height), limits)
        } else {
            let right = target.x + target.width + 10.;
            let above = target.y - height - 6.;
            let left = if right <= max_left {
                right
            } else if target.x - width - 10. >= 8. {
                target.x - width - 10.
            } else {
                target.x
            };
            let top=if above>=8.{above}else{target.y+target.height+6.};
            (left,top)
        };
        let default_requested=element_anchor&&id.is_some_and(|id|
            self.cache.get(&format!("request-draft-default:{id}")).and_then(Value::as_bool)==Some(true));
        let (left,top)=self.cache.get(&position_key)
            .and_then(|pos|Some((pos[0].as_f64()?,pos[1].as_f64()?)))
            .or_else(|| {
                if default_requested {return None;}
                element.as_ref().and_then(|(_,draft)|draft.offset).map(|[x,y]|(target.x+x,target.y+y))
            })
            .unwrap_or(initial);
        let (left, top) = (left.clamp(min_left, max_left), top.clamp(min_top, max_top));
        let (left, top) = if element_request && self.minimap_visible(window) {
            let map = self.minimap_screen_rect(window);
            request_card_clear_minimap(
                (left, top), (width, height), limits,
                Rect { x: map.x - LEFT, y: map.y - TOP, ..map },
            )
        } else { (left, top) };
        let text = input.read(cx).value().to_string();
        let ctrl_prefix = format!("request-ctrl:{key}:");
        let t = crate::theme::tokens(cx);
        let save = crate::ui::primary_button(SharedString::from(format!("{ctrl_prefix}save")), "Send", cx);
        let busy = self.inline_request_busy() || self.request_draft_scope_changing();
        let send_enabled = (!text.trim().is_empty() || has_attachments) && !busy;
        let send_handle = self
            .fields
            .control_handle(format!("{ctrl_prefix}save"), send_enabled, cx);
        let save = if !send_enabled {
            crate::ui::disabled(save).track_focus(&send_handle)
        } else {
            let save_input = input.clone();
            save.track_focus(&send_handle)
                .focus(move |s| s.border_color(t.text))
                .on_click(cx.listener(move |s, _, window, cx| {
                    if let Some(id) = id {
                        s.send_element_requests(id, false, window, cx);
                    } else if s.fields.existing_state("request-draft").as_ref() == Some(&save_input) {
                        let text = save_input.read(cx).value().to_string();
                        s.save_request_draft(text, window, cx);
                    }
                }))
        };
        let (draft_page_id, draft_size_id) = id.and_then(|key| draft.targets.first()
            .and_then(|target| Self::element_request_scope_in_project(self.session.project(), key, target))
            .map(|(page,size)| (Some(page),size)))
            .unwrap_or_else(|| self.draft_request_scope(&draft));
        let layout_label = self.request_layout_label(draft_page_id, draft_size_id);
        let (mode_picker, scope_handles) =
            self.request_scope_picker(&format!("{ctrl_prefix}scope"), busy, cx);
        let mode_picker = mode_picker.when(compact, |d| d.w_full().flex_wrap());
        let (variation_picker, var_handles) =
            self.request_variation_picker(&format!("{ctrl_prefix}variations"), busy, cx);
        let controls = div()
            .flex()
            .items_center()
            .gap_1()
            .when(compact, |d| d.flex_wrap().w_full())
            .child(mode_picker)
            .child(variation_picker);
        let variation_estimate = show_variation_estimate
            .then(|| self.variation_estimate_label(&text, draft_page_id, draft_size_id));
        let footer = div().flex().items_center().justify_between().gap_2()
            .when(compact, |d| d.flex_col().items_start().w_full());
        let mut send = div().flex().items_center().gap_2()
            .when(compact, |d| d.flex_wrap().w_full());
        let mut send_all_enabled_handle = None;
        if multiple && let Some(id) = id {
            let all_handle = self
                .fields
                .control_handle(format!("{ctrl_prefix}send-all"), !busy, cx);
            let all = crate::ui::primary_button(
                SharedString::from(format!("{ctrl_prefix}send-all")),
                if compact { "Send all" } else { "Send all requests" },
                cx,
            )
            .tooltip(crate::ui::tip("Send all requests on this boundary"));
            send = send.child(if busy {
                crate::ui::disabled(all).track_focus(&all_handle)
            } else {
                send_all_enabled_handle = Some(all_handle.clone());
                all.track_focus(&all_handle)
                    .focus(move |s| s.border_color(t.text))
                    .on_click(cx.listener(move |s, _, window, cx| s.send_element_requests(id, true, window, cx)))
            });
        }
        let footer = footer.child(controls).child(send.child(save));
        let overlay_handle = overlay_action.map(|_| {
            self.fields
                .control_handle(format!("{ctrl_prefix}open-overlay"), !busy, cx)
        });
        let scroll_handle = scroll_action.map(|_| {
            self.fields
                .control_handle(format!("{ctrl_prefix}scroll-to-section"), !busy, cx)
        });
        let shift_input = input.clone();
        let tool = if id.is_some() { "select" } else { self.tool };
        let card_focused = input.read(cx).focus_handle(cx).is_focused(window)
            || self.fields.segment_has_focus(&ctrl_prefix, window);
        let active = !should_dim_filled_request_draft(
            &draft,
            tool,
            card_focused,
            target_selected,
        );
        if active {
            let mut ring = vec![input.read(cx).focus_handle(cx)];
            ring.extend(scope_handles);
            ring.extend(var_handles);
            if let Some(h) = send_all_enabled_handle {
                ring.push(h);
            }
            if send_enabled {
                ring.push(send_handle);
            }
            if !busy
                && let Some(h) = &overlay_handle
            {
                ring.push(h.clone());
            }
            if !busy
                && let Some(h) = &scroll_handle
            {
                ring.push(h.clone());
            }
            self.fields.push_composer_ring(ring);
        }
        let connector = (anchor.is_some() || draft.area.is_some()).then(|| request_draft_connector(
            Rect {
                x: left,
                y: top,
                width,
                height,
            },
            anchor.map(screen_rect).unwrap_or(target),
        )).flatten()
        .map(|((x1, y1), (x2, y2))| {
            let color = if active { t.accent } else { t.muted };
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let mut path = PathBuilder::stroke(px(1.5)).dash_array(&[px(5.), px(4.)]);
                    path.move_to(bounds.origin + point(px(x1 as f32), px(y1 as f32)));
                    path.line_to(bounds.origin + point(px(x2 as f32), px(y2 as f32)));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color);
                    }
                },
            )
            .absolute()
            .size_full()
        });
        let element_selection = id.and_then(|key| match draft.targets.first() {
            Some(RequestTarget::Element { page, size: Some(size), .. }) => Some((*page, *size, key.id)),
            _ => None,
        });
        let pointer_selection = id.and_then(|key| match draft.targets.first() {
            Some(RequestTarget::Pointer { .. }) => Some(key.id),
            _ => None,
        });
        let activate = move |s: &mut AppView, window: &mut Window, cx: &mut Context<Self>| {
            if let Some((page, size, element)) = element_selection {
                s.select_element(page, size, element, false, window, cx);
                s.input_router
                    .overlays
                    .push(super::input_router::OverlaySurface::ElementRequest(id.expect("element draft")));
            } else if let Some(pointer) = pointer_selection {
                s.select_item(CanvasItem::Pointer(pointer), false);
                s.input_router
                    .overlays
                    .push(super::input_router::OverlaySurface::ElementRequest(id.expect("pointer draft")));
            }
        };
        let drag_input = input.clone();
        let handle = div()
            .id("request-draft-move")
            .h(px(16.))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(t.muted)
                .child(layout_label.unwrap_or_default()))
            .child(crate::icons::icon("tool-pan", 14., t.muted))
            .cursor_grab()
            .tooltip(crate::ui::tip("Move request"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                    activate(s, window, cx);
                    drag_input.update(cx, |input, cx| input.focus(window, cx));
                    let prev_cached_pos = s.cache.get(&position_key).cloned();
                    s.start_gesture(
                        MouseButton::Left,
                        super::input_router::GestureKind::RequestCard(
                            super::input_router::RequestCardDrag {
                                key: position_key.clone(),
                                request_element: id,
                                request_owner: owner,
                                anchor: Some((target.x, target.y)),
                                start: (f64::from(e.position.x), f64::from(e.position.y)),
                                orig: (left, top),
                                bounds: limits,
                                prev_cached_pos,
                            },
                        ),
                    );
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let attachment_chips = self.render_composer_attachment_chips(&key, cx);
        let drop_key = key.clone();
        let bounds_key = key.clone();
        let bounds_registry = self.open_request_composer_bounds.clone();
        let card = div()
            .occlude()
            .cursor(CursorStyle::Arrow)
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .bg(t.surface)
            .border_1()
            .border_color(if active { t.accent } else { t.border })
            .rounded(px(crate::theme::RADIUS_MD))
            .shadow_lg()
            .opacity(if active { 1.0 } else { 0.55 })
            .p(px(crate::theme::POPUP_PADDING))
            .child(
                gpui::canvas(
                    move |painted: Bounds<Pixels>, _, _| {
                        bounds_registry
                            .borrow_mut()
                            .push((bounds_key.clone(), painted));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .on_drop::<ExternalPaths>(cx.listener(move |s, paths: &ExternalPaths, _, cx| {
                s.drop_files_on_request_composer(drop_key.clone(), paths.paths().to_vec(), cx);
                cx.stop_propagation();
            }))
            .child(handle)
            .when(active, |card| {
                let ctrl_prefix_key = ctrl_prefix.clone();
                card.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                        let norm = super::actions::normalized(&event.keystroke.key);
                        if s.fields.segment_has_focus(&ctrl_prefix_key, window)
                            && matches!(norm.as_str(), "enter" | "return" | "space")
                        {
                            cx.stop_propagation();
                            return;
                        }
                        if (id.is_none() && s.request_draft.is_none())
                            || norm != "enter"
                            || !event.keystroke.modifiers.shift
                        {
                            return;
                        }
                        shift_input.update(cx, |input, cx| input.insert("\n", window, cx));
                        cx.stop_propagation();
                    }))
                    .child(
                        Input::new(&input)
                            .appearance(false)
                            .w_full()
                            .h(px(REQUEST_EDITOR_INPUT_HEIGHT)),
                    )
                    .when_some(attachment_chips, |card, chips| card.child(chips))
                    .when_some(variation_estimate, |card, (label, over_limit)| {
                        card.child(
                            div()
                                .id("request-variation-estimate")
                                .w_full()
                                .truncate()
                                .text_xs()
                                .text_color(if over_limit { t.danger } else { t.muted })
                                .child(label),
                        )
                    })
                    .child(footer)
                    .when(overlay_action.is_some() || scroll_action.is_some(), |card| {
                        let mut actions_row = div()
                            .w_full()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(crate::theme::SPACE_2));
                        if let Some((key, ov_handle)) = overlay_action.zip(overlay_handle) {
                            actions_row = actions_row.child(
                                crate::ui::dock_action(
                                    SharedString::from(format!("{ctrl_prefix}open-overlay")),
                                    "Open overlay",
                                    cx,
                                )
                                .track_focus(&ov_handle)
                                .tooltip(crate::ui::tip(
                                    "Use a built-in overlay action instead of an AI request",
                                ))
                                .when(!busy, |btn| {
                                    btn.on_click(cx.listener(move |s, _, window, cx| {
                                        if s.session.project().id != project
                                            || s.request_owner_id() != owner
                                        {
                                            return;
                                        }
                                        if s.session
                                            .project()
                                            .pointers
                                            .iter()
                                            .find(|p| p.id == key.id)
                                            .is_some_and(|p| s.pointer_overlay_can_add(p))
                                        {
                                            s.set_overlay_on_pointer(key.id, cx);
                                            s.input_router.overlays.close_element_request();
                                            window.focus(&s.focus);
                                            cx.notify();
                                        }
                                    }))
                                }),
                            );
                        }
                        if let Some((key, sc_handle)) = scroll_action.zip(scroll_handle) {
                            actions_row = actions_row.child(
                                crate::ui::dock_action(
                                    SharedString::from(format!("{ctrl_prefix}scroll-to-section")),
                                    "Scroll to section",
                                    cx,
                                )
                                .track_focus(&sc_handle)
                                .tooltip(crate::ui::tip(
                                    "Use a built-in scroll action instead of an AI request",
                                ))
                                .when(!busy, |btn| {
                                    btn.on_click(cx.listener(move |s, _, window, cx| {
                                        if s.session.project().id != project
                                            || s.request_owner_id() != owner
                                        {
                                            return;
                                        }
                                        if s.session
                                            .project()
                                            .pointers
                                            .iter()
                                            .find(|p| p.id == key.id)
                                            .is_some_and(|p| s.pointer_scroll_can_add(p))
                                        {
                                            s.set_scroll_on_pointer(key.id, cx);
                                            s.input_router.overlays.close_element_request();
                                            window.focus(&s.focus);
                                            cx.notify();
                                        }
                                    }))
                                }),
                            );
                        }
                        card.child(actions_row)
                    })
            })
            .when(!active, |card| {
                card.cursor_pointer()
                    .on_mouse_down(MouseButton::Left, cx.listener(move |s, _, window, cx| {
                        activate(s, window, cx);
                        input.update(cx, |input, cx| input.focus(window, cx));
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(
                    div()
                        .overflow_hidden()
                        .whitespace_normal()
                        .text_sm()
                        .text_color(t.text)
                        .child(text),
                )
            });
        let positioned = div()
            .absolute()
            .left(px(left as f32))
            .top(px(top as f32))
            .w(px(width as f32))
            .h(px(height as f32))
            .child(card.id(SharedString::from(key)));
        Some(div().absolute().size_full().children(connector)
            .child(positioned))
    }

    pub(super) fn request_composer_at_point(&self, point: Point<Pixels>) -> Option<String> {
        self.open_request_composer_bounds
            .borrow()
            .iter()
            .rev()
            .find(|(_, bounds)| bounds.contains(&point))
            .map(|(key, _)| key.clone())
    }

    pub(super) fn drop_files_on_request_composer(
        &mut self,
        composer_key: String,
        paths: Vec<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if self.cache.remove("file-drop-target").is_some() {
            cx.notify();
        }
        if paths.is_empty() {
            return;
        }
        let project = self.session.project().id;
        let session_id = self.workspace["history"]["sessionId"].clone();
        cx.spawn(async move |app, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut loaded = Vec::new();
                    for path in paths.into_iter().take(desegnos_core::limits::MAX_REQUEST_ATTACHMENTS + 1) {
                        let file_name = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        let meta = std::fs::metadata(&path)
                            .map_err(|_| anyhow::anyhow!("Could not read {file_name}."))?;
                        anyhow::ensure!(
                            meta.len() <= desegnos_core::limits::MAX_REQUEST_FILE_BYTES as u64,
                            "{file_name} exceeds the request attachment size limit."
                        );
                        let bytes = std::fs::read(&path)
                            .map_err(|_| anyhow::anyhow!("Could not read {file_name}."))?;
                        if image::guess_format(&bytes).is_ok()
                            || path.extension().is_some_and(|s| s.eq_ignore_ascii_case("svg"))
                        {
                            let (uri, width, height) = super::files::read_picture(&path)?;
                            let source_path = path.to_string_lossy().into_owned();
                            loaded.push(DraftComposerAttachment {
                                name: file_name,
                                payload: DraftAttachmentPayload::Picture {
                                    uri,
                                    width,
                                    height,
                                    source_path,
                                },
                            });
                        } else {
                            let text = String::from_utf8(bytes).map_err(|_| {
                                anyhow::anyhow!(
                                    "{file_name} is not a supported image or plain text file."
                                )
                            })?;
                            anyhow::ensure!(
                                !text.trim().is_empty(),
                                "{file_name} is empty."
                            );
                            anyhow::ensure!(
                                text.chars().count() <= desegnos_core::limits::MAX_PROMPT_CHARS,
                                "{file_name} is too long to attach to a request."
                            );
                            loaded.push(DraftComposerAttachment {
                                name: file_name,
                                payload: DraftAttachmentPayload::Text(text),
                            });
                        }
                    }
                    Ok::<_, anyhow::Error>(loaded)
                })
                .await;
            let _ = app.update(cx, |s, cx| {
                if s.session.project().id != project
                    || s.workspace["history"]["sessionId"] != session_id
                {
                    return;
                }
                match result {
                    Ok(items) => {
                        let list = s
                            .request_draft_attachments
                            .entry(composer_key)
                            .or_default();
                        for item in items {
                            if list.len() >= desegnos_core::limits::MAX_REQUEST_ATTACHMENTS {
                                s.set_notice(
                                    "A request holds at most 8 context attachments.",
                                    true,
                                    cx,
                                );
                                break;
                            }
                            list.push(item);
                        }
                        cx.notify();
                    }
                    Err(e) => {
                        s.set_notice(&format!("Couldn't attach file: {e}"), true, cx);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn render_composer_attachment_chips(
        &self,
        composer_key: &str,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let items = self.request_draft_attachments.get(composer_key)?;
        if items.is_empty() {
            return None;
        }
        let t = crate::theme::tokens(cx);
        let mut row = div()
            .w_full()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(4.));
        for (idx, item) in items.iter().enumerate() {
            let icon_name = match item.payload {
                DraftAttachmentPayload::Picture { .. } => "image",
                DraftAttachmentPayload::Text(_) => "tool-note",
            };
            let key_owned = composer_key.to_owned();
            let chip = div()
                .id(SharedString::from(format!(
                    "request-attachment-chip-{composer_key}-{idx}"
                )))
                .max_w(px(172.))
                .h(px(22.))
                .px(px(6.))
                .rounded(px(crate::theme::RADIUS_SM))
                .bg(t.surface_muted)
                .border_1()
                .border_color(t.border)
                .flex()
                .items_center()
                .gap(px(4.))
                .child(crate::icons::icon(icon_name, 11., t.muted))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(t.text)
                        .child(item.name.clone()),
                )
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "request-attachment-remove-{composer_key}-{idx}"
                        )))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(t.muted)
                        .hover(move |d| d.text_color(t.text))
                        .child("×")
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(list) = s.request_draft_attachments.get_mut(&key_owned) {
                                if idx < list.len() {
                                    list.remove(idx);
                                }
                                if list.is_empty() {
                                    s.request_draft_attachments.remove(&key_owned);
                                }
                            }
                            cx.notify();
                        })),
                );
            row = row.child(chip);
        }
        Some(row)
    }

    pub(super) fn composer_prompt_exceeds_limit(
        &self,
        composer_key: &str,
        base_prompt: &str,
    ) -> bool {
        let mut count = base_prompt.trim().chars().count();
        if let Some(attachments) = self.request_draft_attachments.get(composer_key)
            && !attachments.is_empty()
        {
            if count == 0 {
                count = "Use the attached context to update this design.".chars().count();
            }
            for att in attachments {
                match &att.payload {
                    DraftAttachmentPayload::Text(text) => {
                        count += 40 + att.name.chars().count() + text.trim().chars().count();
                    }
                    DraftAttachmentPayload::Picture { .. } => {
                        count += 48 + att.name.chars().count();
                    }
                }
            }
        }
        count > desegnos_core::limits::MAX_PROMPT_CHARS
    }

    pub(super) fn consume_composer_attachments_into_prompt(
        &mut self,
        composer_key: &str,
        base_prompt: String,
        cx: &mut Context<Self>,
    ) -> String {
        let Some(attachments) = self.request_draft_attachments.remove(composer_key) else {
            return base_prompt;
        };
        if attachments.is_empty() {
            return base_prompt;
        }
        let mut out = base_prompt.trim().to_owned();
        if out.is_empty() {
            out.push_str("Use the attached context to update this design.");
        }
        let max_right = self
            .session
            .project()
            .pages
            .iter()
            .flat_map(|p| &p.sizes)
            .map(|s| s.x + f64::from(s.width))
            .chain(
                self.session
                    .project()
                    .reference
                    .iter()
                    .map(|r| r.rect.x + r.rect.width),
            )
            .fold(0.0_f64, f64::max);
        let mut ref_y = 0.0_f64;
        for att in attachments {
            match att.payload {
                DraftAttachmentPayload::Text(text) => {
                    out.push_str(&format!(
                        "\n\n<attached-file name=\"{}\">\n{}\n</attached-file>",
                        att.name,
                        text.trim()
                    ));
                }
                DraftAttachmentPayload::Picture {
                    uri,
                    width,
                    height,
                    source_path,
                } => {
                    let scale = (480. / width.max(1) as f64).min(1.);
                    let w = width.max(1) as f64 * scale;
                    let h = height.max(1) as f64 * scale;
                    let ref_id = Uuid::new_v4();
                    let label = if att.name.trim().is_empty() {
                        source_path
                    } else {
                        att.name.clone()
                    };
                    self.execute(
                        Command::AddReferenceItem {
                            item: desegnos_core::ReferenceItem {
                                id: ref_id,
                                rect: Rect {
                                    x: max_right + 48.0,
                                    y: ref_y,
                                    width: w,
                                    height: h,
                                },
                                kind: desegnos_core::ReferenceKind::Image {
                                    artwork: None,
                                    picture: Uuid::nil(),
                                    name: label.clone(),
                                },
                            },
                            picture_data_uri: Some(uri),
                        },
                        cx,
                    );
                    ref_y += h + 24.0;
                    if let Some(draft) = &mut self.request_draft {
                        let target = RequestTarget::Reference { id: ref_id };
                        if !draft.targets.contains(&target) {
                            draft.targets.push(target);
                        }
                    }
                    out.push_str(&format!(
                        "\n\n[Attached reference image: \"{}\" (reference item {})]",
                        label, ref_id
                    ));
                }
            }
        }
        out
    }
}

fn short_pointer_source_label(project: &Project, source: &desegnos_core::PointerSource) -> Option<String> {
    match source {
        desegnos_core::PointerSource::Element { page_id, size_id, element_id } =>
            desegnos_core::editor_layer_description(project, Some(*page_id), *size_id, *element_id)
                .map(|(_, _, label)| label),
        desegnos_core::PointerSource::Boundary { page_id, .. } => {
            project.page(*page_id).ok().map(|p| p.name.clone())
        }
    }
}

fn short_pointer_target_label(project: &Project, target: &desegnos_core::PointerTarget) -> Option<String> {
    match target {
        desegnos_core::PointerTarget::Element { page_id, size_id, element_id } =>
            desegnos_core::editor_layer_description(project, Some(*page_id), *size_id, *element_id)
                .map(|(_, _, label)| label),
        desegnos_core::PointerTarget::Boundary { page_id, .. } => {
            project.page(*page_id).ok().map(|p| p.name.clone())
        }
        desegnos_core::PointerTarget::Reference { .. } => Some("Reference".into()),
        desegnos_core::PointerTarget::Url { url } => Some(url.clone()),
    }
}

pub(in crate::app) fn format_request_turn_for_display(
    project: &Project,
    role: &str,
    text: &str,
) -> String {
    if role != "user" {
        return text.to_owned();
    }
    let Some(raw_json) = text.strip_prefix(BATCH_REQUEST_PREFIX) else {
        return text.to_owned();
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw_json) else {
        return text.to_owned();
    };
    if items.is_empty() {
        return text.to_owned();
    }
    let mut lines = Vec::with_capacity(items.len());
    for item in &items {
        let Some(request) = item.get("request").and_then(Value::as_str).map(str::trim) else {
            return text.to_owned();
        };
        let target_label = if let Some(pointer_id) = item
            .get("pointerId")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            project
                .pointers
                .iter()
                .find(|p| p.id == pointer_id)
                .and_then(|pointer| {
                    let from = short_pointer_source_label(project, &pointer.from)?;
                    let to = short_pointer_target_label(project, &pointer.to)?;
                    Some(format!("{from} → {to}"))
                })
        } else if let Some(element_id) = item
            .get("elementId")
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
        {
            let id = |key| item.get(key).and_then(Value::as_str).and_then(|text| Uuid::parse_str(text).ok());
            desegnos_core::editor_layer_description(project, id("pageId"), id("sizeId"), element_id)
                .map(|(_, _, label)| label)
        } else {
            None
        };
        if let Some(label) = target_label.filter(|l| !l.trim().is_empty()) {
            lines.push(format!("{label}: {request}"));
        } else {
            lines.push(request.to_owned());
        }
    }
    lines.join("\n")
}

pub(in crate::app) fn should_send_on_enter(enter_sends: bool, secondary: bool) -> bool {
    secondary || enter_sends
}

fn rects_intersect(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width
        && a.x + a.width > b.x
        && a.y < b.y + b.height
        && a.y + a.height > b.y
}

fn occupied_world_rects(project: &Project) -> Vec<Rect> {
    project
        .pages
        .iter()
        .flat_map(|page| page.sizes.iter().map(|size| size.rect()))
        .chain(project.reference.iter().map(|item| item.rect))
        .collect()
}

fn variation_strip_projected_metrics(boundary: Rect, count: usize, zoom: f64) -> (f64, f64, f64, f64) {
    let zoom_safe = zoom.max(0.05);
    let eff_w = boundary.width.max(VARIATION_CARD_MIN_WIDTH / zoom_safe);
    let eff_h = boundary.height.max(VARIATION_CARD_MIN_HEIGHT / zoom_safe);
    let eff_gap = VARIATION_FRAME_GAP.max(VARIATION_SCREEN_MIN_GAP / zoom_safe);
    let eff_header_h = (VARIATION_HEADER_HEIGHT + 8.0) / zoom_safe;
    let n = count.max(1) as f64;
    let strip_w = n * eff_w + (n - 1.0) * eff_gap;
    (strip_w, eff_h, eff_gap, eff_header_h)
}

pub(in crate::app) fn variation_strip_world_bounds(
    boundary: Rect,
    origin: (f64, f64),
    count: usize,
    zoom: f64,
) -> Rect {
    let (strip_w, eff_h, _eff_gap, eff_header_h) =
        variation_strip_projected_metrics(boundary, count, zoom);
    Rect {
        x: origin.0,
        y: origin.1 - eff_header_h,
        width: strip_w,
        height: eff_h + eff_header_h,
    }
}

pub(in crate::app) fn variation_card_projected_world_rect(
    strip_origin: (f64, f64),
    boundary: Rect,
    index: usize,
    zoom: f64,
) -> Rect {
    let zoom_safe = zoom.max(0.05);
    let eff_w = boundary.width.max(VARIATION_CARD_MIN_WIDTH / zoom_safe);
    let eff_h = boundary.height.max(VARIATION_CARD_MIN_HEIGHT / zoom_safe);
    let eff_gap = VARIATION_FRAME_GAP.max(VARIATION_SCREEN_MIN_GAP / zoom_safe);
    Rect {
        x: strip_origin.0 + (index as f64) * (eff_w + eff_gap),
        y: strip_origin.1,
        width: eff_w,
        height: eff_h,
    }
}

pub(in crate::app) fn variation_strip_is_free_for_zoom(
    project: &Project,
    boundary: Rect,
    origin: (f64, f64),
    count: usize,
    zoom: f64,
) -> bool {
    let candidate = variation_strip_world_bounds(boundary, origin, count, zoom);
    !occupied_world_rects(project)
        .into_iter()
        .any(|r| rects_intersect(candidate, r))
}

pub(in crate::app) fn variation_strip_origin_for_zoom(
    project: &Project,
    boundary: Rect,
    count: usize,
    zoom: f64,
) -> (f64, f64) {
    let (strip_w, eff_h, eff_gap, eff_header_h) =
        variation_strip_projected_metrics(boundary, count, zoom);
    let occupied = occupied_world_rects(project);
    let strip_bounds = |ox: f64, oy: f64| Rect {
        x: ox,
        y: oy - eff_header_h,
        width: strip_w,
        height: eff_h + eff_header_h,
    };
    let is_free = |ox: f64, oy: f64| {
        let candidate = strip_bounds(ox, oy);
        !occupied.iter().any(|r| rects_intersect(candidate, *r))
    };

    let direct_x = boundary.x + boundary.width + eff_gap;
    if is_free(direct_x, boundary.y) {
        return (direct_x, boundary.y);
    }

    let band_top = boundary.y - eff_header_h;
    let band_bottom = boundary.y + eff_h;
    let max_band_right = occupied
        .iter()
        .filter(|r| r.y < band_bottom && r.y + r.height > band_top)
        .map(|r| r.x + r.width)
        .fold(boundary.x + boundary.width, f64::max);
    let band_x = max_band_right + eff_gap;
    if is_free(band_x, boundary.y) {
        return (band_x, boundary.y);
    }

    let max_col_bottom = occupied
        .iter()
        .filter(|r| r.x < boundary.x + strip_w && r.x + r.width > boundary.x)
        .map(|r| r.y + r.height)
        .fold(boundary.y + eff_h, f64::max);
    let below_y = max_col_bottom + eff_gap + eff_header_h;
    if is_free(boundary.x, below_y) {
        return (boundary.x, below_y);
    }

    let global_max_right = occupied
        .iter()
        .map(|r| r.x + r.width)
        .fold(boundary.x + boundary.width, f64::max);
    (global_max_right + eff_gap, boundary.y)
}

#[cfg(test)]
pub(in crate::app) fn variation_strip_origin(
    project: &Project,
    boundary: Rect,
    count: usize,
) -> (f64, f64) {
    variation_strip_origin_for_zoom(project, boundary, count, 1.0)
}

#[cfg(test)]
pub(in crate::app) fn variation_candidate_world_rect_in_project(
    project: &Project,
    boundary: Rect,
    index: usize,
) -> Rect {
    let (ox, oy) = variation_strip_origin(project, boundary, (index + 1).max(3));
    Rect {
        x: ox + (index as f64) * (boundary.width + VARIATION_FRAME_GAP),
        y: oy,
        width: boundary.width,
        height: boundary.height,
    }
}

#[cfg(test)]
pub(in crate::app) fn variation_pin_world_rect(project: &Project, preferred: Rect) -> Rect {
    let occupied = occupied_world_rects(project);
    let mut rect = preferred;
    while let Some(max_right) = occupied
        .iter()
        .filter(|other| rects_intersect(rect, **other))
        .map(|other| other.x + other.width)
        .reduce(f64::max)
    {
        rect.x = max_right + VARIATION_FRAME_GAP;
    }
    rect
}

pub(in crate::app) fn variation_pin_world_rect_outside_strip(
    project: &Project,
    boundary: Rect,
    strip_origin: (f64, f64),
    index: usize,
    count: usize,
    zoom: f64,
) -> Rect {
    let zoom_floor = zoom.max(0.05).min(0.20);
    let reserved_strip = variation_strip_world_bounds(boundary, strip_origin, count, zoom_floor);
    let active_strip = variation_strip_world_bounds(boundary, strip_origin, count, zoom);
    let strip_bottom = (reserved_strip.y + reserved_strip.height)
        .max(active_strip.y + active_strip.height);
    let card_world = variation_card_projected_world_rect(strip_origin, boundary, index, zoom);
    let mut occupied = occupied_world_rects(project);
    occupied.push(reserved_strip);
    occupied.push(active_strip);
    let mut rect = Rect {
        x: card_world.x,
        y: strip_bottom + VARIATION_FRAME_GAP,
        width: boundary.width,
        height: boundary.height,
    };
    while let Some(max_right) = occupied
        .iter()
        .filter(|other| rects_intersect(rect, **other))
        .map(|other| other.x + other.width)
        .reduce(f64::max)
    {
        rect.x = max_right + VARIATION_FRAME_GAP;
    }
    rect
}

pub(in crate::app) fn variation_frame_screen_rects(
    strip_origin: (f64, f64),
    boundary: Rect,
    camera: [f64; 3],
    count: usize,
) -> Vec<Rect> {
    let [cam_x, cam_y, zoom] = camera;
    (0..count)
        .map(|i| {
            let world = variation_card_projected_world_rect(strip_origin, boundary, i, zoom);
            Rect {
                x: cam_x + world.x * zoom - LEFT,
                y: cam_y + world.y * zoom - TOP,
                width: world.width * zoom,
                height: world.height * zoom,
            }
        })
        .collect()
}

fn format_usd(amount: f64) -> String {
    if !amount.is_finite() || amount <= 0.0 {
        "$0.00".into()
    } else if amount >= 0.01 {
        format!("${amount:.2}")
    } else if amount >= 0.0001 {
        format!("${amount:.4}")
    } else {
        format!("${amount:.6}")
    }
}

pub(in crate::app) fn format_variation_estimate(
    ai_settings: Option<&Value>,
    prompt_bytes: usize,
    layout_code_bytes: usize,
    count: u8,
) -> (String, bool) {
    let mult = u64::from(count.max(1));
    let settings = ai_settings.and_then(|v| v.get("settings"));
    let max_output = settings
        .and_then(|s| s["maxOutputTokens"].as_u64())
        .unwrap_or(4096)
        .clamp(256, 32_768);
    let est_input = (((prompt_bytes + layout_code_bytes) / 4) as u64).max(1200);
    let total_tokens = mult.saturating_mul(est_input.saturating_add(max_output));
    let tokens_label = if total_tokens >= 1000 {
        format!("~{:.1}k tokens", total_tokens as f64 / 1000.0)
    } else {
        format!("~{total_tokens} tokens")
    };

    let model_id = settings.and_then(|s| s["model"].as_str()).unwrap_or_default();
    let explicit_pricing = settings
        .and_then(|s| s.get("pricing"))
        .filter(|p| p.is_object() && p["model"].as_str() == Some(model_id));
    let catalogue_model = ai_settings
        .and_then(|v| v["catalogue"].as_array())
        .and_then(|models| models.iter().find(|m| m["id"].as_str() == Some(model_id)));

    let pricing = explicit_pricing
        .or_else(|| catalogue_model.and_then(|m| m.get("defaultPricing")).filter(|p| p.is_object()));
    let rates = if let Some(p) = pricing {
        Some((
            p["inputUsdPerMillion"].as_f64().unwrap_or(0.0),
            p["outputUsdPerMillion"].as_f64().unwrap_or(0.0),
            p["requestUsd"].as_f64().unwrap_or(0.0),
        ))
    } else if let Some(m) = catalogue_model {
        let in_rate = m["longContextInputUsdPerMillion"]
            .as_f64()
            .unwrap_or(0.0)
            .max(m["inputUsdPerMillion"].as_f64().unwrap_or(0.0));
        let out_rate = m["longContextOutputUsdPerMillion"]
            .as_f64()
            .unwrap_or(0.0)
            .max(m["outputUsdPerMillion"].as_f64().unwrap_or(0.0));
        Some((in_rate, out_rate, 0.0))
    } else {
        None
    };

    let spending_limit = settings
        .and_then(|s| s["spendingLimitUsd"].as_f64())
        .filter(|v| v.is_finite() && *v > 0.0);

    if let Some((in_rate, out_rate, req_rate)) = rates {
        let est_usd = (mult as f64)
            * ((est_input as f64 * in_rate + max_output as f64 * out_rate) / 1_000_000.0
                + req_rate);
        if est_usd <= 0.0 {
            return (
                format!("{count}× est. {tokens_label} · $0.00 (local/included)"),
                false,
            );
        }
        let cost_label = format!("~{}", format_usd(est_usd));
        if let Some(limit) = spending_limit {
            let limit_label = format_usd(limit);
            let over = est_usd > limit;
            if over {
                return (
                    format!(
                        "{count}× est. {tokens_label} · {cost_label} (limit {limit_label}; stops before next call)"
                    ),
                    true,
                );
            }
            return (
                format!("{count}× est. {tokens_label} · {cost_label} (limit {limit_label})"),
                false,
            );
        }
        return (format!("{count}× est. {tokens_label} · {cost_label}"), false);
    }

    if let Some(limit) = spending_limit {
        let limit_label = format_usd(limit);
        (
            format!("{count}× est. {tokens_label} (limit {limit_label})"),
            false,
        )
    } else {
        (format!("{count}× est. {tokens_label}"), false)
    }
}

fn request_run_scope(state: &Value) -> (Option<Uuid>, Option<Uuid>) {
    let id = |key| state[key].as_str().and_then(|text| Uuid::parse_str(text).ok());
    (id("pageId"), id("sizeId"))
}

fn active_request_world_rect(project: &Project, state: &Value) -> Option<Rect> {
    let (page, size) = request_run_scope(state);
    let page = project.page(page?).ok()?;
    let size = page.size(size?)?;
    let local: Rect = serde_json::from_value(state.get("areaRect")?.clone()).ok()?;
    Some(Rect { x: size.x + local.x, y: size.y + local.y, ..local })
}

fn resolve_active_request_rect(
    project: &Project,
    state: &Value,
    mut resolve_element: impl FnMut(Uuid, Option<Uuid>, Uuid) -> Option<Rect>,
) -> Option<Rect> {
    let (page_id, size_id) = request_run_scope(state);
    let target_ids: Vec<Uuid> = state["elementIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
        .collect();
    if !target_ids.is_empty() {
        let mut union: Option<Rect> = None;
        for id in &target_ids {
            let target_page = page_id.or_else(|| desegnos_core::editor_layer_description(project, None, size_id, *id)
                .map(|(page, _, _)| page));
            let Some(page) = target_page else { continue };
            let Some(rect) = resolve_element(page, size_id, *id) else {
                continue;
            };
            union = Some(match union {
                None => rect,
                Some(acc) => {
                    let min_x = acc.x.min(rect.x);
                    let min_y = acc.y.min(rect.y);
                    let max_x = (acc.x + acc.width).max(rect.x + rect.width);
                    let max_y = (acc.y + acc.height).max(rect.y + rect.height);
                    Rect {
                        x: min_x,
                        y: min_y,
                        width: max_x - min_x,
                        height: max_y - min_y,
                    }
                }
            });
        }
        if union.is_some() {
            return union;
        }
    }
    active_request_world_rect(project, state)
}

fn conflict_value(value: &Value) -> String {
    match value {
        Value::Null => "Removed".into(),
        Value::String(text) if text.is_empty() => "(empty)".into(),
        Value::String(text) => text.clone(),
        _ => serde_json::to_string_pretty(value).unwrap_or_default(),
    }
}

fn request_card_inside_bounds(
    target: Rect, card: (f64,f64), limits:(f64,f64,f64,f64),
)->(f64,f64){
    fn axis(start:f64,length:f64,extent:f64,min:f64,max:f64)->f64 {
        if !start.is_finite()||!length.is_finite(){return min;}
        let end=start+length.max(0.);
        let fit_min=start.max(min);
        let fit_max=(end-extent).min(max);
        if fit_min<=fit_max {
            return ((start+end-extent)/2.).clamp(fit_min,fit_max);
        }
        let visible_start=start.max(min);
        let visible_end=end.min(max+extent);
        let center=if visible_start<=visible_end{(visible_start+visible_end)/2.}
            else{((start+end)/2.).clamp(min,max+extent)};
        (center-extent/2.).clamp(min,max)
    }
    (axis(target.x,target.width,card.0,limits.0,limits.1),
        axis(target.y,target.height,card.1,limits.2,limits.3))
}

fn request_card_clear_minimap(
    position: (f64, f64),
    card: (f64, f64),
    limits: (f64, f64, f64, f64),
    minimap: Rect,
) -> (f64, f64) {
    let (x, y) = position;
    let (w, h) = card;
    let map_x = minimap.x - 6.;
    let map_y = minimap.y - 6.;
    if x + w <= map_x || y + h <= map_y
        || x >= minimap.x + minimap.width || y >= minimap.y + minimap.height {
        return position;
    }
    let left = (map_x - w >= limits.0).then_some((map_x - w, y));
    let above = (map_y - h >= limits.2).then_some((x, map_y - h));
    match (left, above) {
        (Some(a), Some(b)) => if x - a.0 <= y - b.1 { a } else { b },
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => position,
    }
}

fn request_draft_connector(card: Rect, target: Rect) -> Option<((f64, f64), (f64, f64))> {
    fn endpoints(a: f64, a_end: f64, b: f64, b_end: f64) -> (f64, f64) {
        if a_end < b {
            (a_end, b)
        } else if b_end < a {
            (a, b_end)
        } else {
            let middle = (a.max(b) + a_end.min(b_end)) / 2.;
            (middle, middle)
        }
    }
    let (x1, x2) = endpoints(card.x, card.x + card.width, target.x, target.x + target.width);
    let (y1, y2) = endpoints(card.y, card.y + card.height, target.y, target.y + target.height);
    ((x1, y1) != (x2, y2)).then_some(((x1, y1), (x2, y2)))
}

fn request_draft_target_selected(
    draft: &RequestDraft,
    selected: Option<(Uuid, Uuid, Uuid)>,
    additional: &BTreeSet<(Uuid, Uuid, Uuid)>,
    boundary: Option<(Uuid, Uuid)>,
    reference: Option<Uuid>,
    pointer: Option<Uuid>,
) -> bool {
    draft.targets.iter().any(|target| match target {
        RequestTarget::Element { page, id, size } => {
            selected.is_some_and(|(p, sel_id, s)| p == *page && sel_id == *id && size.is_none_or(|wanted| wanted == s))
                || additional.iter().any(|(p, sel_id, s)| p == page && sel_id == id && size.is_none_or(|wanted| wanted == *s))
        }
        RequestTarget::Boundary { page, size } => boundary.is_some_and(|(p, s)| {
            p == *page && size.is_none_or(|target_size| target_size == s)
        }),
        RequestTarget::Reference { id } => reference == Some(*id),
        RequestTarget::Pointer { id } => pointer == Some(*id),
    })
}

fn should_dismiss_empty_request_draft(
    draft: &RequestDraft,
    draft_empty: bool,
    tool: &str,
    target_selected: bool,
) -> bool {
    draft_empty && draft.area.is_none() && tool != "request" && !draft.targets.is_empty()
        && !target_selected
}

fn should_dim_filled_request_draft(
    draft: &RequestDraft,
    tool: &str,
    input_focused: bool,
    target_selected: bool,
) -> bool {
    should_dismiss_empty_request_draft(draft, !input_focused, tool, target_selected)
}

#[cfg(test)]
mod tests {
    use super::{
        inline_area_rect, request_draft_connector, should_dim_filled_request_draft,
        should_dismiss_empty_request_draft,
    };
    use crate::app::RequestDraft;
    use desegnos_core::{
        Appearance, Project, Rect, RequestArea, RequestPoint, RequestShape, RequestTarget, Viewport,
    };
    use std::collections::{BTreeMap,BTreeSet};
    use uuid::Uuid;

    #[test]
    fn element_request_card_stays_on_live_selection_and_visible_canvas() {
        let limits=(8.,704.,8.,444.);
        let size=(296.,156.);
        let target=Rect{x:100.,y:100.,width:440.,height:240.};
        let initial=super::request_card_inside_bounds(target,size,limits);
        assert_eq!(initial,(172.,142.));
        let moved=Rect{x:550.,y:10.,width:420.,height:240.};
        let next=super::request_card_inside_bounds(moved,size,limits);
        assert!(next.0>=moved.x&&next.0+size.0<=moved.x+moved.width);
        assert!(next.1>=moved.y&&next.1+size.1<=moved.y+moved.height);
        assert_ne!(initial,next);
        let small=Rect{x:380.,y:350.,width:34.,height:18.};
        let p=super::request_card_inside_bounds(small,size,limits);
        assert_eq!(p,(249.,281.));
        let edge=Rect{x:980.,y:580.,width:42.,height:33.};
        let p=super::request_card_inside_bounds(edge,size,limits);
        assert_eq!(p,(704.,444.));
        assert!(p.0+size.0>edge.x&&p.1+size.1>edge.y);
        let offscreen=Rect{x:-200.,y:-130.,width:30.,height:20.};
        assert_eq!(super::request_card_inside_bounds(offscreen,size,limits),(8.,8.));
    }

    #[test]
    fn request_card_clears_overview_map_at_nearest_feasible_edge() {
        use super::request_card_clear_minimap;
        let limits = (78., 696., 36., 444.);
        let card = (296., 156.);
        let map = Rect { x: 808., y: 468., width: 180., height: 120. };
        assert_eq!(request_card_clear_minimap((200., 200.), card, limits, map), (200., 200.));
        assert_eq!(request_card_clear_minimap((690., 420.), card, limits, map), (690., 306.));
        assert_eq!(request_card_clear_minimap((520., 440.), card, limits, map), (506., 440.));
        let narrow = (78., 78., 36., 420.);
        let narrow_map = Rect { x: 8., ..map };
        assert_eq!(request_card_clear_minimap((78., 400.), (112., 256.), narrow, narrow_map), (78., 206.));
    }

    #[test]
    fn same_document_hook_keeps_draft_fields_and_selection_layout_local() {
        let page = Uuid::new_v4(); let id = Uuid::new_v4();
        let desktop = Uuid::new_v4(); let phone = Uuid::new_v4();
        let a = super::ElementDraftKey::new(desktop,id);
        let b = super::ElementDraftKey::new(phone,id);
        assert_ne!(a,b);
        assert_ne!(super::element_draft_field(a),super::element_draft_field(b));
        let stored = BTreeMap::from([(a,"Desktop"),(b,"Phone")]);
        let value = serde_json::to_value(stored).unwrap();
        let decoded: BTreeMap<super::ElementDraftKey,String> = serde_json::from_value(value).unwrap();
        assert_eq!(decoded[&a], "Desktop");
        assert_eq!(decoded[&b], "Phone");
        let draft = RequestDraft { targets:vec![RequestTarget::Element{page,size:Some(desktop),id}], area:None };
        assert!(super::request_draft_target_selected(&draft,Some((page,id,desktop)),&BTreeSet::new(),None,None,None));
        assert!(!super::request_draft_target_selected(&draft,Some((page,id,phone)),&BTreeSet::new(),None,None,None));
    }

    #[test]
    fn drawn_area_selects_one_layout_and_round_trips_through_followup_coordinates() {
        let mut project = Project::new(
            "Request layout".into(), Viewport { width: 800, height: 600 }, Appearance::Light,
        ).unwrap();
        let page = &mut project.pages[0];
        let page_id = page.id;
        let desktop_id = page.base_size_id();
        let mut mobile = page.base_size().clone();
        mobile.id = Uuid::new_v4();
        mobile.x = -500.;
        mobile.y = 80.;
        let mobile_id = mobile.id;
        page.sizes.push(mobile);
        let world = Rect { x: -475., y: 115., width: 190., height: 80. };
        let draft = RequestDraft {
            targets: vec![RequestTarget::Boundary { page: page_id, size: Some(desktop_id) }],
            area: Some(RequestArea { page: Some(page_id), size: Some(mobile_id),
                shape: RequestShape::Rect { rect: world } }),
        };
        assert_eq!(super::draft_layout(&project, &draft), Some((page_id, Some(mobile_id))));
        let local = inline_area_rect(&draft, &project, Some(page_id), Some(mobile_id)).unwrap();
        assert_eq!(local, Rect { x: 25., y: 35., ..world });
        let state = serde_json::json!({"pageId":page_id,"sizeId":mobile_id,"areaRect":local});
        assert_eq!(super::active_request_world_rect(&project, &state), Some(world));

        let el_id = Uuid::new_v4();
        let moved_world = Rect { x: -320., y: 240., width: 210., height: 95. };
        let state_with_el = serde_json::json!({
            "pageId": page_id,
            "sizeId": mobile_id,
            "elementIds": [el_id],
            "areaRect": local,
        });
        assert_eq!(
            super::resolve_active_request_rect(&project, &state_with_el, |p, s, id| {
                (p == page_id && s == Some(mobile_id) && id == el_id).then_some(moved_world)
            }),
            Some(moved_world)
        );
        assert_eq!(
            super::resolve_active_request_rect(&project, &state, |_, _, _| None),
            Some(world)
        );
    }

    #[test]
    fn drawn_request_bounds_use_the_submitted_artboard_origin() {
        let mut project = Project::new(
            "Area request".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let page = &mut project.pages[0];
        let page_id = page.id;
        let mut alternate = page.base_size().clone();
        alternate.id = Uuid::new_v4();
        alternate.x = -480.;
        alternate.y = 675.;
        let size_id = alternate.id;
        page.sizes.push(alternate);

        let world = Rect {
            x: -439.,
            y: 724.,
            width: 125.,
            height: 85.,
        };
        let points = vec![
            RequestPoint { x: -314., y: 747. },
            RequestPoint { x: -389., y: 724. },
            RequestPoint { x: -439., y: 809. },
        ];
        for shape in [
            RequestShape::Rect { rect: world },
            RequestShape::Ellipse { rect: world },
            RequestShape::Polygon {
                points: points.clone(),
            },
            RequestShape::Freehand { points },
        ] {
            let draft = RequestDraft {
                targets: vec![],
                area: Some(RequestArea {
                    page: Some(page_id),
                    size: Some(size_id),
                    shape,
                }),
            };
            assert_eq!(
                inline_area_rect(&draft, &project, Some(page_id), Some(size_id)),
                Some(Rect {
                    x: 41.,
                    y: 49.,
                    width: 125.,
                    height: 85.,
                })
            );
        }
    }

    #[test]
    fn request_connector_spans_only_the_gap_to_its_target() {
        let target = Rect {
            x: 10.,
            y: 20.,
            width: 30.,
            height: 20.,
        };
        let card = Rect {
            x: 40.,
            y: 25.,
            width: 60.,
            height: 10.,
        };
        assert_eq!(request_draft_connector(card, target), None);
        assert_eq!(request_draft_connector(Rect { x: 30., ..card }, target), None);
        assert_eq!(
            request_draft_connector(Rect { x: 50., ..card }, target),
            Some(((50., 30.), (40., 30.))),
        );
        assert_eq!(
            request_draft_connector(Rect { x: 50., y: 5., ..card }, target),
            Some(((50., 15.), (40., 20.))),
        );
    }

    #[test]
    fn empty_element_request_draft_dismisses_only_when_unselected_and_empty() {
        let page = Uuid::new_v4();
        let elem = Uuid::new_v4();
        let size = Uuid::new_v4();
        let other = Uuid::new_v4();
        let draft = RequestDraft {
            targets: vec![RequestTarget::Element {
                page,
                id: elem,
                size: Some(size),
            }],
            area: None,
        };
        let empty_set = BTreeSet::new();
        let selected = |id: Option<Uuid>| super::request_draft_target_selected(
            &draft, id.map(|id| (page, id, size)), &empty_set, None, None, None,
        );

        assert!(
            !should_dismiss_empty_request_draft(
                &draft,
                true,
                "select",
                selected(Some(elem)),
            ),
            "still selected: keep open"
        );
        assert!(
            should_dismiss_empty_request_draft(
                &draft,
                true,
                "select",
                selected(None),
            ),
            "unselected and empty: dismiss"
        );
        assert!(
            should_dismiss_empty_request_draft(
                &draft,
                true,
                "select",
                selected(Some(other)),
            ),
            "different element selected and empty: dismiss"
        );
        assert!(
            !should_dismiss_empty_request_draft(
                &draft,
                false,
                "select",
                selected(None),
            ),
            "unselected but user typed text: keep open"
        );
        assert!(
            !should_dismiss_empty_request_draft(
                &draft,
                true,
                "request",
                selected(None),
            ),
            "request tool active: keep open"
        );

        assert!(
            should_dim_filled_request_draft(
                &draft,
                "select",
                false,
                selected(None),
            ),
            "filled draft dims when target unselected and input unfocused"
        );
        assert!(
            !should_dim_filled_request_draft(
                &draft,
                "select",
                true,
                selected(None),
            ),
            "filled draft stays bright while user is typing in it"
        );
        assert!(
            !should_dim_filled_request_draft(
                &draft,
                "select",
                false,
                selected(Some(elem)),
            ),
            "filled draft stays bright when its target is selected"
        );
    }

    #[test]
    fn pointer_request_respects_reference_and_change_permissions() {
        let mut project = Project::new(
            "Pointer request".into(),
            Viewport { width: 1440, height: 900 },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let ref_pointer_id = Uuid::new_v4();
        let change_pointer_id = Uuid::new_v4();
        project.pointers.push(desegnos_core::Pointer {
            id: ref_pointer_id,
            from: desegnos_core::PointerSource::Element {
                page_id,
                element_id: first,
                size_id: Some(size_id),
            },
            to: desegnos_core::PointerTarget::Element {
                page_id,
                element_id: second,
                size_id: Some(size_id),
            },
            comment: "Read panel style".into(),
            kind: desegnos_core::PointerKind::Reference,
            wiring: None,
            play: None,
            play_comment: String::new(),
        });
        project.pointers.push(desegnos_core::Pointer {
            id: change_pointer_id,
            from: desegnos_core::PointerSource::Element {
                page_id,
                element_id: first,
                size_id: Some(size_id),
            },
            to: desegnos_core::PointerTarget::Element {
                page_id,
                element_id: second,
                size_id: Some(size_id),
            },
            comment: "Toggle panel on click".into(),
            kind: desegnos_core::PointerKind::Change,
            wiring: None,
            play: None,
            play_comment: String::new(),
        });
        let draft = RequestDraft {
            targets: vec![RequestTarget::Pointer { id: ref_pointer_id }],
            area: None,
        };
        assert_eq!(
            super::draft_layout(&project, &draft),
            Some((page_id, Some(size_id)))
        );
        let mut ref_ids = Vec::new();
        super::collect_pointer_element_ids(
            &project,
            ref_pointer_id,
            Some(page_id),
            Some(size_id),
            &mut ref_ids,
        );
        assert_eq!(
            ref_ids,
            vec![first],
            "Reference pointer must not add its read-only target to writable elementIds"
        );
        let mut change_ids = Vec::new();
        super::collect_pointer_element_ids(
            &project,
            change_pointer_id,
            Some(page_id),
            Some(size_id),
            &mut change_ids,
        );
        assert_eq!(
            change_ids,
            vec![first, second],
            "Change pointer includes both endpoints in writable elementIds"
        );
    }

    #[test]
    fn batched_request_display_hides_json_and_ids_for_mixed_pointer_and_element_batch() {
        let mut project = Project::new(
            "Batch display".into(),
            Viewport { width: 1440, height: 900 },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let mut button = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box,
            Rect { x: 10., y: 10., width: 100., height: 40. },
        );
        button.name = Some("Toggle Button".into());
        let mut panel = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box,
            Rect { x: 140., y: 10., width: 200., height: 120. },
        );
        panel.name = Some("Details Panel".into());
        let mut heading = desegnos_core::empty_element(
            desegnos_core::ElementKind::Text,
            Rect { x: 10., y: 80., width: 200., height: 32. },
        );
        heading.name = Some("Hero Title".into());
        let button_id = button.id;
        let panel_id = panel.id;
        let heading_id = heading.id;
        project.pages[0].sizes[0].replace_legacy_elements(vec![button, panel, heading].into());
        let pointer_id = Uuid::new_v4();
        project.pointers.push(desegnos_core::Pointer {
            id: pointer_id,
            from: desegnos_core::PointerSource::Element {
                page_id,
                element_id: button_id,
                size_id: Some(size_id),
            },
            to: desegnos_core::PointerTarget::Element {
                page_id,
                element_id: panel_id,
                size_id: Some(size_id),
            },
            comment: String::new(),
            kind: desegnos_core::PointerKind::Reference,
            wiring: None,
            play: None,
            play_comment: String::new(),
        });

        let batch = format!(
            "{}{}",
            super::BATCH_REQUEST_PREFIX,
            serde_json::json!([
                {"pointerId": pointer_id, "elementIds": [button_id], "pageId": page_id, "sizeId": size_id, "request": "Clicking this toggles the panel"},
                {"elementId": heading_id, "pageId": page_id, "sizeId": size_id, "request": "Make the headline larger"}
            ])
        );
        let displayed = super::format_request_turn_for_display(&project, "user", &batch);
        assert_eq!(
            displayed,
            "Toggle Button → Details Panel: Clicking this toggles the panel\nHero Title: Make the headline larger"
        );
        assert!(!displayed.contains(&pointer_id.to_string()));
        assert!(!displayed.contains(&heading_id.to_string()));
        assert!(!displayed.contains(&page_id.to_string()));
        assert!(!displayed.contains("Make each of these requests"));

        let source = desegnos_core::prepare_document_open(&project).expect("convert editable native source");
        assert_eq!(super::format_request_turn_for_display(&source, "user", &batch), displayed);
        assert!(source.pages[0].size(size_id).unwrap().elements().is_empty());

        assert_eq!(
            super::format_request_turn_for_display(&project, "user", "Make the button blue"),
            "Make the button blue"
        );
    }

    #[test]
    fn selection_request_resolves_document_layers_in_the_saved_layout() {
        let mut project = Project::new(
            "Request owner".into(),
            Viewport { width: 1440, height: 900 },
            Appearance::Light,
        ).unwrap();
        let page = project.home_page_id;
        let size = project.pages[0].base_size_id();
        let element = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box,
            Rect { x: 10., y: 10., width: 100., height: 40. },
        );
        let id = element.id;
        project.pages[0].sizes[0].replace_legacy_elements(vec![element].into());
        let source = desegnos_core::prepare_document_open(&project).expect("canonical document");
        assert!(source.element(id).is_none());
        assert!(super::request_layer_in_layout(&source, page, size, id));
        assert_eq!(super::request_layer_layout(&source, id, Some(size)), Some((page, size)));
        assert_eq!(super::request_layer_layout(&source, id, Some(Uuid::new_v4())), None);
        assert_eq!(super::request_layer_layout(&source, Uuid::new_v4(), Some(size)), None);
    }

    #[test]
    fn request_enter_sends_policy_controls_plain_enter_while_ctrl_enter_always_sends() {
        assert!(super::should_send_on_enter(true, false));
        assert!(super::should_send_on_enter(true, true));
        assert!(!super::should_send_on_enter(false, false));
        assert!(super::should_send_on_enter(false, true));
    }

    #[test]
    fn variation_estimate_reports_3x_cost_tokens_and_spending_limit_warning() {
        use serde_json::json;
        let paid = json!({
            "settings": {
                "model": "gpt-test",
                "maxOutputTokens": 4000,
                "spendingLimitUsd": 0.10,
                "pricing": {
                    "model": "gpt-test",
                    "inputUsdPerMillion": 5.0,
                    "outputUsdPerMillion": 15.0,
                    "requestUsd": 0.0
                }
            }
        });
        let (label, over) = super::format_variation_estimate(Some(&paid), 400, 3600, 3);
        assert!(label.starts_with("3× est."), "got: {label}");
        assert!(label.contains("tokens"), "got: {label}");
        assert!(label.contains("$0.20") || label.contains("$0.19"), "got: {label}");
        assert!(over, "expected over_limit warning when 3x estimate exceeds $0.10: {label}");
        assert!(label.contains("stops before next call"), "got: {label}");

        let under_limit = json!({
            "settings": {
                "model": "gpt-test",
                "maxOutputTokens": 1000,
                "spendingLimitUsd": 2.0,
                "pricing": {
                    "model": "gpt-test",
                    "inputUsdPerMillion": 1.0,
                    "outputUsdPerMillion": 2.0,
                    "requestUsd": 0.0
                }
            }
        });
        let (ok_label, ok_over) = super::format_variation_estimate(Some(&under_limit), 200, 1000, 3);
        assert!(!ok_over, "got: {ok_label}");
        assert!(ok_label.contains("limit $2.00"), "got: {ok_label}");

        let local = json!({
            "settings": {
                "model": "local-model",
                "maxOutputTokens": 2000,
                "spendingLimitUsd": 0.0,
                "pricing": {
                    "model": "local-model",
                    "inputUsdPerMillion": 0.0,
                    "outputUsdPerMillion": 0.0,
                    "requestUsd": 0.0
                }
            }
        });
        let (local_label, local_over) = super::format_variation_estimate(Some(&local), 100, 100, 3);
        assert!(!local_over);
        assert!(local_label.contains("$0.00"), "got: {local_label}");

        let sub_cent = json!({
            "settings": {
                "model": "gpt-test",
                "maxOutputTokens": 500,
                "spendingLimitUsd": 0.0025,
                "pricing": {
                    "model": "gpt-test",
                    "inputUsdPerMillion": 0.5,
                    "outputUsdPerMillion": 1.0,
                    "requestUsd": 0.0
                }
            }
        });
        let (sub_label, sub_over) = super::format_variation_estimate(Some(&sub_cent), 100, 400, 3);
        assert!(sub_over, "got: {sub_label}");
        assert!(
            sub_label.contains("$0.0025") && !sub_label.contains("limit $0.00;") && !sub_label.contains("limit $0.00)"),
            "sub-cent limit must not round to $0.00, got: {sub_label}"
        );
    }

    #[test]
    fn variation_strip_origin_avoids_neighboring_artboards_and_references() {
        let mut project = Project::new(
            "Multi Artboard".into(),
            desegnos_core::Viewport { width: 1440, height: 900 },
            desegnos_core::Appearance::Light,
        )
        .unwrap();
        let desktop = project.pages[0].sizes[0].rect();
        let tablet_x = desktop.x + desktop.width + 80.;
        let phone_x = tablet_x + 768. + 80.;
        let mut tablet = project.pages[0].sizes[0].clone();
        tablet.id = Uuid::new_v4();
        tablet.label = "Tablet".into();
        tablet.width = 768;
        tablet.height = 1024;
        tablet.x = tablet_x;
        tablet.y = desktop.y;
        let mut phone = project.pages[0].sizes[0].clone();
        phone.id = Uuid::new_v4();
        phone.label = "Phone".into();
        phone.width = 390;
        phone.height = 844;
        phone.x = phone_x;
        phone.y = desktop.y;
        let tablet_rect = tablet.rect();
        let phone_rect = phone.rect();
        project.pages[0].sizes.push(tablet);
        project.pages[0].sizes.push(phone);
        let ref_rect = Rect {
            x: phone_rect.x + phone_rect.width + 60.,
            y: desktop.y,
            width: 400.,
            height: 300.,
        };
        project.reference.push(desegnos_core::ReferenceItem {
            id: Uuid::new_v4(),
            rect: ref_rect,
            kind: desegnos_core::ReferenceKind::Note {
                text: "Existing reference".into(),
            },
        });

        let r0 = super::variation_candidate_world_rect_in_project(&project, desktop, 0);
        let r1 = super::variation_candidate_world_rect_in_project(&project, desktop, 1);
        let r2 = super::variation_candidate_world_rect_in_project(&project, desktop, 2);
        for r in [r0, r1, r2] {
            assert!(!super::rects_intersect(r, desktop));
            assert!(!super::rects_intersect(r, tablet_rect));
            assert!(!super::rects_intersect(r, phone_rect));
            assert!(!super::rects_intersect(r, ref_rect));
        }
        assert!(r0.x >= ref_rect.x + ref_rect.width + 48.);
        assert!(r1.x >= r0.x + r0.width + 48.);
        assert!(r2.x >= r1.x + r1.width + 48.);

        let pin1 = super::variation_pin_world_rect(&project, tablet_rect);
        assert!(!super::rects_intersect(pin1, tablet_rect));
        assert!(!super::rects_intersect(pin1, phone_rect));
        assert!(!super::rects_intersect(pin1, ref_rect));
    }

    #[test]
    fn variation_frame_screen_rects_never_overlap_for_narrow_artboard_at_low_zoom() {
        let phone = Rect { x: 0., y: 0., width: 390., height: 844. };
        let origin = (phone.x + phone.width + 48., phone.y);
        for zoom in [0.20, 0.29, 1.0] {
            let rects = super::variation_frame_screen_rects(origin, phone, [120., 80., zoom], 3);
            assert_eq!(rects.len(), 3);
            for r in &rects {
                assert!(
                    r.width >= 224.0,
                    "zoom {zoom}: width {} < 224.0",
                    r.width
                );
                assert!(r.height >= 120.0);
            }
            assert!(
                rects[1].x >= rects[0].x + rects[0].width + 12.0,
                "zoom {zoom}: frame 0 ({:?}) overlaps frame 1 ({:?})",
                rects[0],
                rects[1]
            );
            assert!(
                rects[2].x >= rects[1].x + rects[1].width + 12.0,
                "zoom {zoom}: frame 1 ({:?}) overlaps frame 2 ({:?})",
                rects[1],
                rects[2]
            );
        }
    }

    #[test]
    fn variation_strip_origin_for_zoom_avoids_coral_artboard_at_low_zoom() {
        let mut project = Project::new(
            "Phone and Coral".into(),
            desegnos_core::Viewport { width: 390, height: 844 },
            desegnos_core::Appearance::Light,
        )
        .unwrap();
        project.pages[0].sizes[0].x = 0.;
        project.pages[0].sizes[0].y = 0.;
        let phone = project.pages[0].sizes[0].rect();
        let mut coral = project.pages[0].sizes[0].clone();
        coral.id = Uuid::new_v4();
        coral.label = "Coral".into();
        coral.x = 1900.;
        coral.y = 0.;
        coral.width = 420;
        coral.height = 540;
        let coral_rect = coral.rect();
        project.pages[0].sizes.push(coral);

        let project_to_screen = |world: Rect, camera: [f64; 3]| Rect {
            x: camera[0] + world.x * camera[2] - super::LEFT,
            y: camera[1] + world.y * camera[2] - super::TOP,
            width: world.width * camera[2],
            height: world.height * camera[2],
        };

        for zoom in [0.41_f64, 0.37_f64] {
            let camera = [120., 80., zoom];
            let origin = super::variation_strip_origin_for_zoom(&project, phone, 3, zoom);
            let rects = super::variation_frame_screen_rects(origin, phone, camera, 3);
            let phone_screen = project_to_screen(phone, camera);
            let coral_screen = project_to_screen(coral_rect, camera);
            assert_eq!(rects.len(), 3);
            for (idx, r) in rects.iter().enumerate() {
                let with_header = Rect {
                    x: r.x,
                    y: r.y - super::VARIATION_HEADER_HEIGHT,
                    width: r.width,
                    height: r.height + super::VARIATION_HEADER_HEIGHT,
                };
                assert!(
                    !super::rects_intersect(with_header, phone_screen),
                    "zoom {zoom}: card {idx} ({with_header:?}) intersects target ({phone_screen:?})"
                );
                assert!(
                    !super::rects_intersect(with_header, coral_screen),
                    "zoom {zoom}: card {idx} ({with_header:?}) intersects Coral ({coral_screen:?})"
                );
            }
        }

        let origin_at_half = super::variation_strip_origin_for_zoom(&project, phone, 3, 0.50);
        assert!(super::variation_strip_is_free_for_zoom(&project, phone, origin_at_half, 3, 0.50));
        assert!(
            !super::variation_strip_is_free_for_zoom(&project, phone, origin_at_half, 3, 0.37),
            "origin {origin_at_half:?} must be invalidated when zooming out to 0.37"
        );

        let zoom = 0.37;
        let camera = [120., 80., zoom];
        let origin_before = super::variation_strip_origin_for_zoom(&project, phone, 3, zoom);
        let buttons_before = super::variation_frame_screen_rects(origin_before, phone, camera, 3);
        for idx in 0..3 {
            let pin_rect = super::variation_pin_world_rect_outside_strip(
                &project,
                phone,
                origin_before,
                idx,
                3,
                zoom,
            );
            assert!(!super::rects_intersect(pin_rect, phone));
            assert!(!super::rects_intersect(pin_rect, coral_rect));
            for existing in &project.reference {
                assert!(!super::rects_intersect(pin_rect, existing.rect));
            }
            project.reference.push(desegnos_core::ReferenceItem {
                id: Uuid::new_v4(),
                rect: pin_rect,
                kind: desegnos_core::ReferenceKind::Note {
                    text: format!("Option {} reference", idx + 1),
                },
            });
            assert!(
                super::variation_strip_is_free_for_zoom(&project, phone, origin_before, 3, zoom),
                "pinning option {idx} must not collide with or move active strip origin"
            );
            assert!(
                super::variation_strip_is_free_for_zoom(&project, phone, origin_before, 3, 0.20),
                "zooming out to 20% after pinning option {idx} must still not collide with pinned ref"
            );
            let buttons_after =
                super::variation_frame_screen_rects(origin_before, phone, camera, 3);
            assert_eq!(buttons_before, buttons_after);
        }
    }
}
