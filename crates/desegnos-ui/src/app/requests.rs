use super::*;
use super::panel_text::selectable_text;
use desegnos_core::RequestTarget;
use gpui_component::input::{Input, InputEvent};

const REQUEST_EDITOR_WIDTH: f64 = 296.;
const REQUEST_EDITOR_MULTIPLE_WIDTH: f64 = 384.;
const REQUEST_EDITOR_HEIGHT: f64 = 156.;
const REQUEST_EDITOR_INPUT_HEIGHT: f32 = 82.;
const BATCH_REQUEST_PREFIX: &str = "Make each of these requests on its specified element.\n";

// Branches can share both the project ID and its revision. Session IDs are
// intentionally not the parked-draft key: switching back creates a new session.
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

/// Keep the same input (including unsent text and its undo state) while its
/// owner is out of view. This is not part of the saved project.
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

fn element_draft_field(id: Uuid) -> String {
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
    // The shape is stored in canvas-world coordinates; the agent sees the artboard's origin.
    Some(Rect {
        x: bounds.x - size.x,
        y: bounds.y - size.y,
        ..bounds
    })
}

type RequestLayout = (Uuid, Option<Uuid>);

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
        self.open_element_request = None;
        self.fields.reset_prefix("request-element:");
        self.fields.reset_prefix("request-history-reply:");
        self.fields.reset("inline-followup");
        self.clear_request_history_selection();
        self.cache.retain(|key, value| {
            !matches!(key.as_str(), "inline-edit" | "list_generations")
                && !key.starts_with("request-draft-pos:")
                && !(key == "request-card-drag" && value["requestElement"].is_string())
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
        self.cache.remove("request-card-drag");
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

    pub(super) fn open_element_request(
        &mut self,
        page: Uuid,
        element: Uuid,
        size: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .session
            .project()
            .element(element)
            .is_some_and(|(p, _)| p.id == page)
        {
            return;
        }
        let Some(owner) = self.request_owner_id() else {
            return;
        };
        self.request_draft = None;
        self.fields.reset("request-draft");
        let drafts = self
            .saved_request_drafts
            .entry(owner)
            .or_default();
        drafts
            .entry(element)
            .or_insert(ElementRequestDraft {
                text: String::new(),
                size,
                offset: None,
            })
            .size = size;
        self.open_element_request = Some(element);
        if let Some(input) = self.fields.existing_state(&element_draft_field(element)) {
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
        let entry = drafts.entry(pointer.id).or_insert(ElementRequestDraft {
            text: String::new(),
            size,
            offset: None,
        });
        entry.size = size;
        self.open_element_request = Some(pointer.id);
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
            .find(|p| p.id == pointer_id && !p.is_broken(project))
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
        let entry = drafts.entry(pointer_id).or_insert(ElementRequestDraft {
            text: comment.clone(),
            size,
            offset: None,
        });
        entry.size = size;
        let seeded = if entry.text.trim().is_empty() && !comment.is_empty() {
            entry.text = comment;
            self.fields.reset(&element_draft_field(pointer_id));
            true
        } else {
            false
        };
        if seeded {
            self.persist_element_request(pointer_id, cx);
        }
        self.open_element_request = Some(pointer_id);
        if let Some(input) = self.fields.existing_state(&element_draft_field(pointer_id)) {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn element_request_target(&self, id: Uuid) -> Option<RequestTarget> {
        let project = self.session.project();
        if let Some((page, layout, _)) = project.element_with_size(id) {
            return Some(RequestTarget::Element {
                page: page.id,
                size: Some(layout.id),
                id,
            });
        }
        project
            .pointers
            .iter()
            .find(|p| p.id == id && !p.is_broken(project))
            .map(|_| RequestTarget::Pointer { id })
    }

    pub(super) fn receive_element_request_drafts(&mut self, args: &Value, value: Value) {
        let Ok(owner) = serde_json::from_value::<Uuid>(args["ownerId"].clone()) else {
            return;
        };
        if Some(owner) != self.request_owner_id() { return; }
        let Ok(mut stored) = serde_json::from_value::<BTreeMap<Uuid, ElementRequestDraft>>(value)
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

    fn persist_element_request(&mut self, id: Uuid, cx: &mut Context<Self>) {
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
                "projectId": self.session.project().id, "ownerId": owner, "elementId": id, "value": draft,
            }),
            cx,
        );
    }

    pub(super) fn finish_request_draft_drag(&mut self, drag: &Value, cx: &mut Context<Self>) {
        let Some(id) = drag["requestElement"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
        else {
            return;
        };
        let Some(position) = drag["key"].as_str().and_then(|key| self.cache.remove(key))
        else {
            return;
        };
        let (Some(left), Some(top), Some(x), Some(y)) = (
            position[0].as_f64(), position[1].as_f64(),
            drag["anchorX"].as_f64(), drag["anchorY"].as_f64(),
        ) else {
            return;
        };
        let Some(owner) = self.request_owner_id() else { return; };
        if drag["requestOwner"] != json!(owner) { return; }
        if let Some(draft) = self
            .saved_request_drafts
            .get_mut(&owner)
            .and_then(|drafts| drafts.get_mut(&id))
        {
            draft.offset = Some([left - x, top - y]);
            self.persist_element_request(id, cx);
        }
    }

    pub(super) fn inline_request_busy(&self) -> bool {
        let project_id = self.session.project().id;
        let project = json!(project_id);
        self.code.has_pending_after_apply(project_id)
            || self.pending
                .iter()
                .any(|p| matches!(p.command.as_str(), "start_inline_edit" | "reply_to_request_history_entry")
                    && p.args["projectId"] == project)
            || self.native_queue.iter().any(|(name, args, _)| {
                name == "start_inline_edit" && args["projectId"] == project
            })
            || self
                .cache
                .get("inline-edit")
                .is_some_and(|run| run["projectId"] == project && run["status"] == "working")
    }

    pub(super) fn request_locks_layer(&self, id: Uuid) -> bool {
        self.cache.get("inline-edit").is_some_and(|run| {
            run["status"] == "working" && run["projectId"] == json!(self.session.project().id)
                && run["lockedElementIds"].as_array().is_some_and(|ids| ids.iter().any(|value| {
                    value.as_str().is_some_and(|value| Uuid::parse_str(value).ok() == Some(id))
                }))
        })
    }

    pub(super) fn request_locks_selection(&self) -> bool {
        self.selected.iter().chain(self.additional.iter()).any(|(_, id, _)| self.request_locks_layer(*id))
    }

    fn send_element_requests(
        &mut self,
        selected_id: Uuid,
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
            .and_then(|target| target_layout_in_project(project_ref, target))
        else {
            return;
        };
        let project = project_ref.id;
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
                let (page, size) = target_layout_in_project(project_ref, &target)?;
                ((page, size) == scope).then(|| (id, target, page, size, draft.text.clone()))
            })
            .collect();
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
                    if !pointer_ids.contains(id) {
                        pointer_ids.push(*id);
                    }
                    collect_pointer_element_ids(project_ref, *id, Some(page), size, &mut ids);
                }
                _ => {
                    if !ids.contains(id) {
                        ids.push(*id);
                    }
                }
            }
        }
        let prompt = if requests.len() == 1 {
            text.trim().to_owned()
        } else {
            let items: Vec<_> = requests.iter().map(|(id, target, page, size, text)| {
                match target {
                    RequestTarget::Pointer { .. } => {
                        let mut linked = Vec::new();
                        collect_pointer_element_ids(project_ref, *id, Some(*page), *size, &mut linked);
                        json!({"pointerId": id, "elementIds": linked, "pageId": page, "sizeId": size, "request": text.trim()})
                    }
                    _ => json!({"elementId": id, "pageId": page, "sizeId": size, "request": text.trim()}),
                }
            }).collect();
            format!("{BATCH_REQUEST_PREFIX}{}", json!(items))
        };
        if prompt.chars().count() > desegnos_core::limits::MAX_PROMPT_CHARS {
            self.set_notice("Shorten the drafts or send them separately.", true, cx);
            return;
        }
        let area_rect = (requests.len() == 1 && !matches!(first_target, RequestTarget::Pointer { .. }))
            .then(|| self.element_request_target(*first))
            .flatten()
            .and_then(|target| self.request_target_rect(&target))
            .and_then(|bounds| page_local_request_rect(bounds, project_ref, page, size));
        let sent: BTreeMap<_, _> = requests
            .into_iter()
            .map(|(id, _, _, _, text)| (id, text))
            .collect();
        let mut request_args = json!({
            "projectId": project, "pageId": page, "sizeId": size, "elementIds": ids,
            "areaRect": area_rect, "prompt": prompt, "history": null, "elementDraftTexts": sent,
            "expectedOwner": owner,
            "generationMode": project_ref.generation_mode,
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
            Some("applied" | "message" | "review" | "failed" | "cancelled")
        ) {
            return;
        }
        let texts = serde_json::from_value::<BTreeMap<Uuid, String>>(sent["texts"].clone())
            .unwrap_or_default();
        self.cache.remove(&key);
        // A reply or clarification can be useful, but it did not apply the
        // requested edit. Leave the draft available for another attempt.
        if run["status"] != "applied" || run["changed"] != true {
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
        let owner = self.request_owner_id();
        if let Some(owner) = owner && !self.request_drafts_loaded.contains(&owner) {
            self.invoke(
                "get_element_request_drafts",
                json!({"projectId": self.session.project().id, "ownerId": owner}),
                cx,
            );
        }
        if let Some(id) = self.open_element_request
            && self.selected.is_none_or(|(_, selected, _)| selected != id)
            && self.pointer != Some(id)
            && self
                .fields
                .existing_state(&element_draft_field(id))
                .is_some_and(|input| !input.read(cx).focus_handle(cx).is_focused(window))
        {
            self.open_element_request = None;
        }
        let mut drafts: Vec<_> = owner
            .and_then(|owner| self.saved_request_drafts.get(&owner))
            .into_iter()
            .flatten()
            .filter_map(|(&id, saved)| {
                let open = self.open_element_request == Some(id);
                if !open && saved.text.trim().is_empty() {
                    return None;
                }
                let target = self.element_request_target(id)?;
                self.request_target_rect(&target)?;
                let active = open
                    || self.selected.is_some_and(|(_, selected, _)| selected == id)
                    || self.pointer == Some(id)
                    || self
                        .fields
                        .existing_state(&element_draft_field(id))
                        .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window));
                Some((active, id, saved.clone(), target))
            })
            .collect();
        let mut draft_counts = BTreeMap::new();
        for (_, _, draft, target) in &drafts {
            if !draft.text.trim().is_empty()
                && let Some(scope) = target_layout_in_project(self.session.project(), target)
            {
                *draft_counts.entry(scope).or_insert(0usize) += 1;
            }
        }
        drafts.sort_by_key(|(active, _, _, _)| *active);
        let mut editors: Vec<_> = drafts
            .into_iter()
            .filter_map(|(_, id, saved, target)| {
                let multiple = target_layout_in_project(self.session.project(), &target)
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
    pub(super) fn receive_web_reference(
        &mut self, name: &str, args: &Value, value: Value, cx: &mut Context<Self>,
    ) {
        if self.panel != Some("request")
            || self.cache.get("web-reference-context") != args.get("context")
        {
            return;
        }
        if name == "search_web_reference" {
            if value["status"] == "needsImage" {
                let mut approved_args = args.clone();
                approved_args["allowImageDownload"] = json!(true);
                self.modal = Some(Modal::Confirm {
                    title: "Download the SearXNG container image? Desegnos caches it locally and only runs it during searches.".into(),
                    command: "search_web_reference".into(),
                    args: approved_args,
                });
            } else if value["status"] == "results" {
                self.cache.insert("web-reference-results".into(), value["results"].clone());
            }
        } else {
            let mut attachments: Vec<desegnos_core::RequestAttachment> = self.cache
                .get("request-attachments").cloned()
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default();
            if attachments.len() >= desegnos_core::limits::MAX_REQUEST_ATTACHMENTS {
                self.set_notice("Remove an attachment before adding a website reference.", false, cx);
                return;
            }
            let attachment = desegnos_core::RequestAttachment {
                id: Uuid::new_v4().simple().to_string()[..12].into(),
                name: value["title"].as_str().unwrap_or("Website reference").chars()
                    .take(desegnos_core::limits::MAX_NAME_CHARS).collect(),
                kind: desegnos_core::AttachmentKind::WebsiteReference,
                data_uri: None,
                text: value["summary"].as_str().map(str::to_owned),
                url: value["url"].as_str().map(str::to_owned),
            };
            if let Err(error) = attachment.validate() {
                self.cache.insert("web-reference-error".into(), json!(error.to_string()));
            } else {
                if !attachments.iter().any(|item| item.kind == attachment.kind && item.url == attachment.url) {
                    attachments.push(attachment);
                    self.cache.insert("request-attachments".into(), json!(attachments));
                }
                self.set_notice("Website reference attached. Save the request to include it in Generate.", false, cx);
            }
        }
        cx.notify();
    }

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
        if send_now {
            self.send_element_requests(pointer_id, false, window, cx);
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
        if text.trim().is_empty() {
            self.request_draft = Some(draft);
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
            "prompt": text.trim(),
            "history": null,
            "expectedOwner": self.workspace["requestOwner"],
            "expectedScope": [session_id, self.workspace["activeAlternative"]],
            "generationMode": project.generation_mode,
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
            let heading = format!("{target} · {property}");
            let current = conflict_value(&conflict["current"]);
            let proposal = conflict_value(&conflict["proposed"]);
            copy.push_str(&format!("{heading}\nYour version\n{current}\nRequest proposal\n{proposal}\n\n"));
            let excerpt = |text: &str| {
                let mut chars = text.chars();
                let mut excerpt: String = chars.by_ref().take(1400).collect();
                if chars.next().is_some() { excerpt.push('…'); }
                excerpt
            };
            list = list.child(div().border_t_1().border_color(t.border).pt_2()
                .flex().flex_col().gap_1()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(heading))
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
                ));

        }
        header = header.child(self.button("inline-conflicts-copy", "Copy changes", move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
        }, cx));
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
        let run_id = state["runId"].as_str().unwrap_or_default();
        let conflict_key = format!("inline-conflicts-open:{run_id}");
        let conflicts_open = !conflicts.is_empty() && self.cache.get(&conflict_key) != Some(&json!(false));
        let history = state["history"].as_array().map(Vec::as_slice).unwrap_or_default();
        let chat_height = (view_height * 0.34).clamp(54., 210.);
        let conflict_height = (view_height * 0.24).clamp(48., 160.);
        let est_height = (if status == "working" { 86. } else { 147. })
            + chat_height.min(52. * history.len() as f64)
            + if conflicts_open { conflict_height + 28. }
                else if !conflicts.is_empty() { 40. }
                else { 0. };
        let max_left = (view_width - card_width - 8.).max(8.);
        let max_top = (view_height - est_height - 8.).max(8.);
        let (left, top) = if let Some(pos) = self.cache.get("inline-bar-pos").and_then(Value::as_array)
            && pos.len() == 2
            && let (Some(px_x), Some(px_y)) = (pos[0].as_f64(), pos[1].as_f64())
        {
            (px_x.clamp(8., max_left), px_y.clamp(8., max_top))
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
                (target_left.clamp(8., max_left), below.max(8.))
            } else if above >= 8. {
                (target_left.clamp(8., max_left), above)
            } else if right + card_width <= view_width - 8. {
                (right, target_top.clamp(8., max_top))
            } else if left_side >= 8. {
                (left_side, target_top.clamp(8., max_top))
            } else {
                (12., max_top)
            }
        } else {
            (((view_width - card_width) / 2.).max(8.), max_top)
        };
        let mut card = div()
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
                    s.cache.insert(
                        "request-card-drag".into(),
                        json!({
                            "key": "inline-bar-pos",
                            "startX": f64::from(e.position.x),
                            "startY": f64::from(e.position.y),
                            "origX": left,
                            "origY": top,
                            "minX": 8.0,
                            "maxX": max_left,
                            "minY": 8.0,
                            "maxY": max_top,
                        }),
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
                            s.cache.remove("request-card-drag");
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
            let mut actions = div().flex().flex_wrap().items_center().gap_2().flex_none();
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
                    s.cache.remove("request-card-drag");
                    s.fields.reset("inline-followup");
                    cx.notify();
                },
                cx,
            ));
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
                        s.cache.remove("request-card-drag");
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
                        if !prompt.is_empty() {
                            s.send_inline_followup(prompt, window, cx);
                        }
                        cx.stop_propagation();
                    }
                })
                .detach();
            }
            let send_input = input.clone();
            let busy = self.inline_request_busy();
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
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(self.request_scope_picker("inline-followup-scope", busy, cx))
                        .child(self.panel_button(
                            "inline-edit-followup-send",
                            if busy { "Request running…" } else { "Send reply" },
                            true,
                            busy,
                            move |s, window, cx| {
                                let prompt = send_input.read(cx).value().trim().to_owned();
                                if !prompt.is_empty() {
                                    s.send_inline_followup(prompt, window, cx);
                                }
                            },
                            cx,
                        )),
                );
            card = card.child(actions).child(followup);
        }

        Some(div()
                .absolute()
                .left(px(left as f32))
                .top(px(top as f32))
                .child(card))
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
            }),
            notice: None,
            clear_request_draft: false,
            clear_inline_followup: true,
            clear_open_element_request: false,
        };
        self.run_request_after_code_drafts(None, pending, window, cx);
    }
    pub(super) fn request_scope_picker(
        &self,
        prefix: &str,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = crate::theme::tokens(cx);
        let mode = self.session.project().generation_mode;
        div()
            .flex()
            .items_center()
            .flex_none()
            .p(px(2.))
            .rounded(px(crate::theme::RADIUS_SM))
            .bg(t.surface_muted)
            .border_1()
            .border_color(t.border)
            .children(
                [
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
                ]
                .into_iter()
                .map(|(slug, label, value, tip)| {
                    let active = mode == value;
                    div()
                        .id(SharedString::from(format!("{prefix}-{slug}")))
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(crate::theme::RADIUS_SM - 1.))
                        .text_size(px(crate::theme::TEXT_XS))
                        .cursor_pointer()
                        .tooltip(crate::ui::tip(tip))
                        .when(active, |d| {
                            d.bg(t.surface_raised)
                                .text_color(t.text)
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .when(!active, |d| {
                            d.text_color(t.muted).hover(move |s| s.text_color(t.text))
                        })
                        .child(label)
                        .when(!busy, |d| {
                            d.on_click(cx.listener(move |s, _, _, cx| {
                                if s.session.project().generation_mode != value {
                                    s.execute(Command::SetGenerationMode { mode: value }, cx);
                                }
                            }))
                        })
                }),
            )
    }

    fn request_draft_editor(
        &mut self,
        draft: RequestDraft,
        element: Option<(Uuid, ElementRequestDraft)>,
        multiple: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let id = element.as_ref().map(|(id, _)| *id);
        let project = self.session.project().id;
        let owner = self.request_owner_id();
        let key = id.map(element_draft_field).unwrap_or_else(|| "request-draft".into());
        let position_key = id.map_or_else(|| "request-draft-pos".to_owned(), |id| format!("request-draft-pos:{id}"));
        let focus_on_open = id.is_none() || self.open_element_request == id;
        let initial_text = element.as_ref().map(|(_, draft)| draft.text.as_str()).unwrap_or_default();
        let draft_empty = !self.fields.contains(&key)
            || self.fields.value(&key, cx).trim().is_empty();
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
            .find_map(|target| self.request_target_rect(target));
        let bounds = draft
            .area
            .as_ref()
            .map(|area| area.shape.bounds())
            .or(anchor)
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
        let width = base_width.min((view_width - 16.).max(180.));
        let max_left = (view_width - width - 8.).max(8.);
        let max_top = (view_height - REQUEST_EDITOR_HEIGHT - 8.).max(8.);
        let screen_rect = |bounds: Rect| Rect {
            x: to_x - LEFT + bounds.x * zoom,
            y: to_y - TOP + bounds.y * zoom,
            width: bounds.width * zoom,
            height: bounds.height * zoom,
        };
        let target = screen_rect(bounds);
        let right = target.x + target.width + 10.;
        let above = target.y - REQUEST_EDITOR_HEIGHT - 6.;
        let left = if right <= max_left {
            right
        } else if target.x - width - 10. >= 8. {
            target.x - width - 10.
        } else {
            target.x
        };
        let top = if above >= 8. { above } else { target.y + target.height + 6. };
        let (left, top) = self
            .cache
            .get(&position_key)
            .and_then(|pos| Some((pos[0].as_f64()?, pos[1].as_f64()?)))
            .or_else(|| element.as_ref().and_then(|(_, draft)| draft.offset).map(|[x, y]| (target.x + x, target.y + y)))
            .unwrap_or((left, top));
        let (left, top) = (left.clamp(8., max_left), top.clamp(8., max_top));
        let text = input.read(cx).value().to_string();
        let save = crate::ui::primary_button("request-draft-save", "Send", cx);
        let busy = self.inline_request_busy() || self.request_draft_scope_changing();
        let save = if text.trim().is_empty() || busy {
            crate::ui::disabled(save)
        } else {
            let save_input = input.clone();
            save.on_click(cx.listener(move |s, _, window, cx| {
                if let Some(id) = id {
                    s.send_element_requests(id, false, window, cx);
                } else if s.fields.existing_state("request-draft").as_ref() == Some(&save_input) {
                    let text = save_input.read(cx).value().to_string();
                    s.save_request_draft(text, window, cx);
                }
            }))
        };
        let (draft_page_id, draft_size_id) = self.draft_request_scope(&draft);
        let layout_label = self.request_layout_label(draft_page_id, draft_size_id);
        let t = crate::theme::tokens(cx);
        let mode_picker = self.request_scope_picker("request-draft-scope", busy, cx);
        let footer = div().flex().items_center().justify_between().gap_2();
        let mut send = div().flex().items_center().gap_2();
        if multiple && let Some(id) = id {
            let all = crate::ui::primary_button("request-draft-send-all", "Send all requests", cx)
                .tooltip(crate::ui::tip("Send all requests on this boundary"));
            send = send.child(if busy {
                crate::ui::disabled(all)
            } else {
                all.on_click(cx.listener(move |s, _, window, cx| s.send_element_requests(id, true, window, cx)))
            });
        }
        let footer = footer.child(mode_picker).child(send.child(save));
        let shift_input = input.clone();
        let tool = if id.is_some() { "select" } else { self.tool };
        let active = !should_dim_filled_request_draft(
            &draft,
            tool,
            input.read(cx).focus_handle(cx).is_focused(window),
            target_selected,
        );
        let connector = request_draft_connector(
            Rect {
                x: left,
                y: top,
                width,
                height: REQUEST_EDITOR_HEIGHT,
            },
            anchor.map(screen_rect).unwrap_or(target),
        )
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
        let element_selection = id.and_then(|id| match draft.targets.first() {
            Some(RequestTarget::Element { page, size: Some(size), .. }) => Some((*page, *size, id)),
            _ => None,
        });
        let pointer_selection = id.and_then(|id| match draft.targets.first() {
            Some(RequestTarget::Pointer { .. }) => Some(id),
            _ => None,
        });
        let activate = move |s: &mut AppView, window: &mut Window, cx: &mut Context<Self>| {
            if let Some((page, size, element)) = element_selection {
                s.select_element(page, size, element, false, window, cx);
                s.open_element_request = Some(element);
            } else if let Some(pointer) = pointer_selection {
                s.select_item(CanvasItem::Pointer(pointer), false);
                s.open_element_request = Some(pointer);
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
                    s.cache.insert("request-card-drag".into(), json!({
                        "key": position_key,
                        "requestElement": id,
                        "requestOwner": owner,
                        "anchorX": target.x,
                        "anchorY": target.y,
                        "startX": f64::from(e.position.x),
                        "startY": f64::from(e.position.y),
                        "origX": left,
                        "origY": top,
                        "minX": 8.,
                        "maxX": max_left,
                        "minY": 8.,
                        "maxY": max_top,
                    }));
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        let card = div()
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
            .child(handle)
            .when(active, |card| {
                card.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                        if (id.is_none() && s.request_draft.is_none())
                            || event.keystroke.key != "enter"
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
                    .child(footer)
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
            .h(px(REQUEST_EDITOR_HEIGHT as f32))
            .child(card.id(SharedString::from(key)));
        Some(div().absolute().size_full().children(connector)
            .child(positioned))
    }
}

fn short_pointer_source_label(project: &Project, source: &desegnos_core::PointerSource) -> Option<String> {
    match source {
        desegnos_core::PointerSource::Element { element_id, .. } => {
            project.element(*element_id).map(|(_, e)| e.label())
        }
        desegnos_core::PointerSource::Boundary { page_id, .. } => {
            project.page(*page_id).ok().map(|p| p.name.clone())
        }
    }
}

fn short_pointer_target_label(project: &Project, target: &desegnos_core::PointerTarget) -> Option<String> {
    match target {
        desegnos_core::PointerTarget::Element { element_id, .. } => {
            project.element(*element_id).map(|(_, e)| e.label())
        }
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
            project.element(element_id).map(|(_, e)| e.label())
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
            let target_page = page_id.or_else(|| project.element(*id).map(|(p, _)| p.id));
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
        RequestTarget::Element { page, id, .. } => {
            selected.is_some_and(|(p, sel_id, _)| p == *page && sel_id == *id)
                || additional.iter().any(|(p, sel_id, _)| p == page && sel_id == id)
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
    use std::collections::BTreeSet;
    use uuid::Uuid;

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

        // When a running request targets an element whose current live position moved
        // since the original Request History snapshot, the outline uses the current position.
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
        // Pure area requests without element targets still use the drawn areaRect.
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
        project.pages[0].sizes[0].elements = vec![button, panel, heading].into();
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

        // Single request stays unchanged.
        assert_eq!(
            super::format_request_turn_for_display(&project, "user", "Make the button blue"),
            "Make the button blue"
        );
    }

    #[test]
    fn request_enter_sends_policy_controls_plain_enter_while_ctrl_enter_always_sends() {
        assert!(super::should_send_on_enter(true, false));
        assert!(super::should_send_on_enter(true, true));
        assert!(!super::should_send_on_enter(false, false));
        assert!(super::should_send_on_enter(false, true));
    }
}
