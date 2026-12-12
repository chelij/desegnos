use super::*;
use super::panel_text::selectable_text;
use desegnos_core::RequestTarget;
use gpui_component::input::{Input, InputEvent};

const REQUEST_EDITOR_WIDTH: f64 = 280.;
const REQUEST_EDITOR_HEIGHT: f64 = 146.;
const REQUEST_EDITOR_INPUT_HEIGHT: f32 = 88.;
pub(super) const MAX_INLINE_HISTORY_TURNS: usize = 12;

pub(super) fn inline_history_key(
    project_id: Uuid,
    page_id: Option<Uuid>,
    size_id: Option<Uuid>,
    element_ids: &[Uuid],
) -> String {
    if !element_ids.is_empty() {
        let mut sorted: Vec<String> = element_ids.iter().map(Uuid::to_string).collect();
        sorted.sort();
        sorted.dedup();
        format!("inline-history:{project_id}:el:{}", sorted.join(","))
    } else if let Some(page_id) = page_id {
        match size_id {
            Some(size) => format!("inline-history:{project_id}:page:{page_id}:layout:{size}"),
            None => format!("inline-history:{project_id}:page:{page_id}"),
        }
    } else {
        format!("inline-history:{project_id}:project")
    }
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
    let bounds = draft.area.as_ref()?.shape.bounds();
    let page = project.page(page_id?).ok()?;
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

impl AppView {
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
        self.request_draft = None;
        self.fields.reset("request-draft");
        let drafts = self
            .saved_request_drafts
            .entry(self.session.project().id)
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

    fn element_request_target(
        &self,
        id: Uuid,
        draft: &ElementRequestDraft,
    ) -> Option<RequestTarget> {
        let project = self.session.project();
        let (page, owner, _) = project.element_with_size(id)?;
        let size = if project.independent_layouts() {
            owner.id
        } else {
            page.size(draft.size).map_or_else(|| owner.id, |size| size.id)
        };
        Some(RequestTarget::Element {
            page: page.id,
            size: Some(size),
            id,
        })
    }

    pub(super) fn receive_element_request_drafts(&mut self, args: &Value, value: Value) {
        let Ok(project) = serde_json::from_value::<Uuid>(args["projectId"].clone()) else {
            return;
        };
        let Ok(mut stored) = serde_json::from_value::<BTreeMap<Uuid, ElementRequestDraft>>(value)
        else {
            return;
        };
        if let Some(mut opened) = self.saved_request_drafts.remove(&project) {
            opened.retain(|id, draft| {
                if stored.contains_key(id) && draft.text.is_empty() && draft.offset.is_none() {
                    if project == self.session.project().id {
                        self.fields.reset(&element_draft_field(*id));
                    }
                    false
                } else {
                    true
                }
            });
            stored.append(&mut opened);
        }
        self.saved_request_drafts.insert(project, stored);
        self.request_drafts_loaded.insert(project);
    }

    pub(super) fn saving_element_requests(&self) -> bool {
        self.pending.iter().any(|pending| pending.command == "set_element_request_draft")
            || self.native_queue.iter().any(|(command, _, _)| command == "set_element_request_draft")
    }

    fn persist_element_request(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let project = self.session.project().id;
        let Some(draft) = self
            .saved_request_drafts
            .get(&project)
            .and_then(|drafts| drafts.get(&id))
        else {
            return;
        };
        self.invoke(
            "set_element_request_draft",
            json!({
                "projectId": project, "elementId": id, "value": draft,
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
        let project = self.session.project().id;
        if let Some(draft) = self
            .saved_request_drafts
            .get_mut(&project)
            .and_then(|drafts| drafts.get_mut(&id))
        {
            draft.offset = Some([left - x, top - y]);
            self.persist_element_request(id, cx);
        }
    }

    pub(super) fn inline_request_busy(&self) -> bool {
        let project = json!(self.session.project().id);
        self.pending
            .iter()
            .any(|p| matches!(p.command.as_str(), "start_inline_edit" | "reply_to_request_history_entry")
                && p.args["projectId"] == project)
            || self
                .cache
                .get("inline-edit")
                .is_some_and(|run| run["projectId"] == project && run["status"] == "working")
    }

    fn send_element_requests(
        &mut self,
        only: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.inline_request_busy() {
            return;
        }
        let project = self.session.project().id;
        let Some(drafts) = self.saved_request_drafts.get(&project) else {
            return;
        };
        let requests: Vec<_> = drafts
            .iter()
            .filter_map(|(&id, draft)| {
                if only.is_some_and(|target| target != id) || draft.text.trim().is_empty() {
                    return None;
                }
                let RequestTarget::Element { page, size, .. } =
                    self.element_request_target(id, draft)?
                else {
                    return None;
                };
                Some((id, page, size, draft.text.clone()))
            })
            .collect();
        let Some((first, page, size, text)) = requests.first() else {
            return;
        };
        let ids: Vec<_> = requests.iter().map(|(id, _, _, _)| *id).collect();
        let prompt = if requests.len() == 1 {
            text.trim().to_owned()
        } else {
            let items: Vec<_> = requests.iter().map(|(id, page, size, text)| {
                json!({"elementId": id, "pageId": page, "sizeId": size, "request": text.trim()})
            }).collect();
            format!(
                "Make each of these requests on its specified element.\n{}",
                json!(items)
            )
        };
        if prompt.chars().count() > desegnos_core::limits::MAX_PROMPT_CHARS {
            self.set_notice("Shorten the drafts or send them separately.", true, cx);
            return;
        }
        let history = if requests.len() == 1 {
            self.cache
                .get(&inline_history_key(project, Some(*page), *size, &[*first]))
                .cloned()
        } else {
            None
        };
        let page = *page;
        let size = *size;
        let sent: BTreeMap<_, _> = requests
            .into_iter()
            .map(|(id, _, _, text)| (id, text))
            .collect();
        self.open_element_request = None;
        window.focus(&self.focus);
        self.invoke(
            "start_inline_edit",
            json!({
                "projectId": project, "pageId": page, "sizeId": size, "elementIds": ids,
                "prompt": prompt, "history": history, "elementDraftTexts": sent,
            }),
            cx,
        );
        cx.notify();
    }

    pub(super) fn settle_element_requests(
        &mut self,
        name: &str,
        args: &Value,
        run: &Value,
        cx: &mut Context<Self>,
    ) {
        let key = format!(
            "sent-element-requests:{}",
            run["projectId"].as_str().unwrap_or_default()
        );
        if name == "start_inline_edit" && args["elementDraftTexts"].is_object() {
            self.cache.insert(
                key.clone(),
                json!({"runId": run["runId"], "texts": args["elementDraftTexts"]}),
            );
        }
        if run["projectId"] != json!(self.session.project().id) {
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
        if !matches!(run["status"].as_str(), Some("applied" | "message")) {
            return;
        }
        for (id, text) in texts {
            if let Some(draft) = self
                .saved_request_drafts
                .get_mut(&self.session.project().id)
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
        let project = self.session.project().id;
        if !self.request_drafts_loaded.contains(&project) {
            self.invoke(
                "get_element_request_drafts",
                json!({"projectId": project}),
                cx,
            );
        }
        if let Some(id) = self.open_element_request
            && self.selected.is_none_or(|(_, selected, _)| selected != id)
            && self
                .fields
                .existing_state(&element_draft_field(id))
                .is_some_and(|input| !input.read(cx).focus_handle(cx).is_focused(window))
        {
            self.open_element_request = None;
        }
        let mut drafts: Vec<_> = self
            .saved_request_drafts
            .get(&project)
            .into_iter()
            .flatten()
            .filter_map(|(&id, saved)| {
                let open = self.open_element_request == Some(id);
                if !open && saved.text.trim().is_empty() {
                    return None;
                }
                let target = self.element_request_target(id, saved)?;
                self.request_target_rect(&target)?;
                let active = open
                    || self.selected.is_some_and(|(_, selected, _)| selected == id)
                    || self
                        .fields
                        .existing_state(&element_draft_field(id))
                        .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window));
                Some((active, id, saved.clone(), target))
            })
            .collect();
        let multiple = drafts
            .iter()
            .filter(|(_, _, draft, _)| !draft.text.trim().is_empty())
            .count()
            > 1;
        drafts.sort_by_key(|(active, _, _, _)| *active);
        let mut editors: Vec<_> = drafts
            .into_iter()
            .filter_map(|(_, id, saved, target)| {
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
            None => targets.push(target),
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
        if self.inline_request_busy() {
            return;
        }
        let Some(draft) = self.request_draft.take() else {
            return;
        };
        if text.trim().is_empty() {
            self.request_draft = Some(draft);
            return;
        }
        let project = self.session.project();
        let mut element_ids: Vec<Uuid> = Vec::new();
        let mut page_id = draft.area.as_ref().and_then(|a| a.page);
        let mut size_id = draft.area.as_ref().and_then(|a| a.size);
        for target in &draft.targets {
            match target {
                RequestTarget::Element { page, size, id } => {
                    page_id.get_or_insert(*page);
                    if size_id.is_none() {
                        size_id = *size;
                    }
                    if !element_ids.contains(id) {
                        element_ids.push(*id);
                    }
                }
                RequestTarget::Boundary { page, size } => {
                    page_id.get_or_insert(*page);
                    if size_id.is_none() {
                        size_id = *size;
                    }
                }
                _ => {}
            }
        }
        let (page_id, size_id) = self.request_scope(page_id, size_id);
        let area_rect = inline_area_rect(&draft, project, page_id, size_id);
        let history_key = inline_history_key(project.id, page_id, size_id, &element_ids);
        let prior_history = self
            .cache
            .get(&history_key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        self.fields.reset("request-draft");
        self.fields.reset("inline-followup");
        window.focus(&self.focus);
        self.invoke(
            "start_inline_edit",
            json!({
                "projectId": project.id,
                "pageId": page_id,
                "sizeId": size_id,
                "elementIds": element_ids,
                "areaRect": area_rect,
                "prompt": text.trim(),
                "history": prior_history,
            }),
            cx,
        );
        cx.notify();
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
            || self.cache.get("inline-history-open") == Some(&json!(true))
            || item_selected;
        let anchor_bounds = target_element_ids
            .iter()
            .find_map(|id| {
                let page_id = state["pageId"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s).ok())
                    .or_else(|| self.session.project().element(*id).map(|(p, _)| p.id))?;
                let size_id = state["sizeId"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s).ok());
                self.request_target_rect(&RequestTarget::Element {
                    page: page_id,
                    size: size_id,
                    id: *id,
                })
            })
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
        let conflict_height = (view_height - 200.).clamp(72., 220.);
        let history_open = self.cache.get("inline-history-open") == Some(&json!(true));
        let est_height = if status == "working" {
            56.
        } else {
            145. + if history_open { 188. } else { 0. }
                + if conflicts_open { conflict_height + 28. }
                    else if !conflicts.is_empty() { 40. }
                    else { 0. }
        };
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
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());

        if status == "working" {
            let step = state["step"].as_str().unwrap_or("Working…").to_owned();
            let project_id = self.session.project().id;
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
                            s.invoke("cancel_inline_edit", json!({"projectId": project_id}), cx);
                            s.cache.remove("inline-edit");
                            s.cache.remove("inline-bar-pos");
                            s.cache.remove("request-card-drag");
                            cx.notify();
                        },
                        cx,
                    )),
            );
        } else {
            let text = state["error"]
                .as_str()
                .or_else(|| state["summary"].as_str())
                .unwrap_or("Done.");
            let is_error = status == "failed";
            card = card.child(
                selectable_text(
                    SharedString::from(format!("inline-result-text:{run_id}")),
                    text,
                    window,
                    cx,
                )
                .text_sm()
                .text_color(if is_error { t.danger } else { t.text })
                .on_mouse_down(MouseButton::Left, cx.listener(|s, _, _, cx| {
                    s.cache.insert("inline-bar-focused".into(), json!(true));
                    cx.notify();
                })),
            );
            if !conflicts.is_empty() {
                card = card.child(self.render_inline_conflicts(
                    conflicts, conflict_key, conflicts_open, conflict_height as f32, window, cx,
                ));
            }
            let history_turns = state["history"].as_array().cloned().unwrap_or_default();
            if history_open && !history_turns.is_empty() {
                let mut list = div()
                    .id("inline-history-list")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(t.border);
                for (index, turn) in history_turns.iter().enumerate() {
                    let role = if turn["role"].as_str() == Some("user") {
                        "You"
                    } else {
                        "AI"
                    };
                    let body = turn["text"].as_str().unwrap_or_default().to_owned();
                    list = list.child(
                        selectable_text(
                            SharedString::from(format!("inline-history-turn:{run_id}:{index}")),
                            &format!("{role}: {body}"),
                            window,
                            cx,
                        )
                        .text_xs()
                        .text_color(if role == "You" { t.muted } else { t.text }),
                    );
                }
                card = card.child(list);
            }
            let mut actions = div().flex().flex_wrap().items_center().gap_2();
            actions = actions.child(self.button(
                "inline-edit-keep",
                if conflicts.is_empty() { "Keep" } else { "Done" },
                |s, _, cx| {
                    if let Some(run) = s.cache.get("inline-edit") {
                        let dismissed_key = format!("inline-dismissed:{}", s.session.project().id);
                        s.cache.insert(dismissed_key, run["runId"].clone());
                    }
                    s.cache.remove("inline-edit");
                    s.cache.remove("inline-bar-focused");
                    s.cache.remove("inline-history-open");
                    s.cache.remove("inline-bar-pos");
                    s.cache.remove("request-card-drag");
                    s.fields.reset("inline-followup");
                    cx.notify();
                },
                cx,
            ));
            let item_page_id = state["pageId"]
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok());
            let item_size_id = state["sizeId"].as_str().and_then(|s| Uuid::parse_str(s).ok());
            let item_history_key = inline_history_key(
                self.session.project().id, item_page_id, item_size_id, &target_element_ids,
            );
            if let Some(revision) = state["appliedRevision"].as_u64()
                && revision == self.session.project().revision && self.workspace["canUndo"] == true
            {
                let reject_history_key = item_history_key.clone();
                actions = actions.child(self.button(
                    "inline-edit-reject",
                    "Reject",
                    move |s, _, cx| {
                        s.cache.remove("inline-edit");
                        s.cache.remove("inline-bar-focused");
                        s.cache.remove("inline-history-open");
                        s.cache.remove("inline-bar-pos");
                        s.cache.remove("request-card-drag");
                        if let Some(turns) = s
                            .cache
                            .get_mut(&reject_history_key)
                            .and_then(Value::as_array_mut)
                        {
                            if turns.last().is_some_and(|t| t["role"] == "assistant") {
                                turns.pop();
                            }
                            if turns.last().is_some_and(|t| t["role"] == "user") {
                                turns.pop();
                            }
                            if turns.is_empty() {
                                s.cache.remove(&reject_history_key);
                            }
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
            if !history_turns.is_empty() {
                actions = actions.child(self.button(
                    "inline-edit-history",
                    if history_open { "Hide" } else { "History" },
                    |s, _, cx| {
                        let next = s.cache.get("inline-history-open") != Some(&json!(true));
                        s.cache.insert("inline-history-open".into(), json!(next));
                        s.cache.insert("inline-bar-focused".into(), json!(true));
                        cx.notify();
                    },
                    cx,
                ));
                if history_open {
                    let clear_key = item_history_key.clone();
                    actions = actions.child(self.button(
                        "inline-edit-clear-history",
                        "Clear",
                        move |s, _, cx| {
                            s.cache.remove(&clear_key);
                            s.cache.remove("inline-history-open");
                            if let Some(entry) = s.cache.get_mut("inline-edit") {
                                entry["history"] = json!([]);
                            }
                            cx.notify();
                        },
                        cx,
                    ));
                }
            }
            let key = "inline-followup";
            let fresh = !self.fields.contains(key);
            let input = self.fields.state(key, "", FieldMode::Single, window, cx);
            if fresh {
                input.update(cx, |input, cx| {
                    input.set_placeholder("Follow up…", window, cx)
                });
                cx.subscribe_in(&input, window, |s, input, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { secondary: false }) {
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
            let followup = div().flex().items_center().gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .border_1()
                        .border_color(t.border)
                        .rounded(px(crate::theme::RADIUS_SM))
                        .bg(t.surface_raised)
                        .child(Input::new(&input).small().appearance(false).w_full()),
                )
                .child(self.button(
                    "inline-edit-followup-send",
                    "Send",
                    move |s, window, cx| {
                        let prompt = send_input.read(cx).value().trim().to_owned();
                        if !prompt.is_empty() {
                            s.send_inline_followup(prompt, window, cx);
                        }
                    },
                    cx,
                ));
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
        let project = self.session.project();
        self.fields.reset("inline-followup");
        window.focus(&self.focus);
        self.invoke(
            "start_inline_edit",
            json!({
                "projectId": project.id,
                "pageId": state["pageId"],
                "sizeId": state["sizeId"],
                "elementIds": state["elementIds"],
                "areaRect": state["areaRect"],
                "prompt": prompt,
                "history": state["history"],
            }),
            cx,
        );
        cx.notify();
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
        let key = id.map(element_draft_field).unwrap_or_else(|| "request-draft".into());
        let position_key = id.map_or_else(|| "request-draft-pos".to_owned(), |id| format!("request-draft-pos:{id}"));
        let focus_on_open = id.is_none() || self.open_element_request == id;
        let initial_text = element.as_ref().map(|(_, draft)| draft.text.as_str()).unwrap_or_default();
        let draft_empty = !self.fields.contains(&key)
            || self.fields.value(&key, cx).trim().is_empty();
        if id.is_none() && should_dismiss_empty_request_draft(
            &draft,
            draft_empty,
            self.tool,
            self.selected,
            &self.additional,
            self.boundary,
            self.reference,
            self.pointer,
        ) {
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
            cx.subscribe_in(&input, window, move |s, input, event, window, cx| {
                if s.session.project().id != project || (id.is_none() && s.request_draft.is_none()) {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        let value = input.read(cx).value();
                        let empty = value.trim().is_empty();
                        if let Some(id) = id
                            && let Some(saved) = s.saved_request_drafts.get_mut(&project).and_then(|drafts| drafts.get_mut(&id))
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
                    InputEvent::PressEnter { secondary: false } => {
                        super::inline_text::drop_entered_newline(input, window, cx);
                        if id.is_some() {
                            s.send_element_requests(id, window, cx);
                        } else {
                            s.save_request_draft(input.read(cx).value().to_string(), window, cx);
                        }
                        cx.stop_propagation();
                    }
                    InputEvent::PressEnter { secondary: true } => {
                        cx.stop_propagation();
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
        let width = REQUEST_EDITOR_WIDTH.min((view_width - 16.).max(180.));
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
        let busy = self.inline_request_busy();
        let save = if text.trim().is_empty() || busy {
            crate::ui::disabled(save)
        } else {
            let save_input = input.clone();
            save.on_click(cx.listener(move |s, _, window, cx| {
                if id.is_some() {
                    s.send_element_requests(id, window, cx);
                } else {
                    let text = save_input.read(cx).value().to_string();
                    s.save_request_draft(text, window, cx);
                }
            }))
        };
        let draft_element_ids: Vec<Uuid> = draft
            .targets
            .iter()
            .filter_map(|t| match t {
                RequestTarget::Element { id, .. } => Some(*id),
                _ => None,
            })
            .collect();
        let first_target = draft.targets.iter().find_map(|target| match target {
            RequestTarget::Element { page, size, .. } | RequestTarget::Boundary { page, size } => {
                Some((*page, *size))
            }
            _ => None,
        });
        let (draft_page_id, draft_size_id) = self.request_scope(
            draft.area.as_ref().and_then(|area| area.page)
                .or(first_target.map(|(page, _)| page)),
            draft.area.as_ref().and_then(|area| area.size)
                .or(first_target.and_then(|(_, size)| size)),
        );
        let draft_history_key = inline_history_key(
            self.session.project().id, draft_page_id, draft_size_id, &draft_element_ids,
        );
        let prior_count = self
            .cache
            .get(&draft_history_key)
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let mut footer = div().flex().items_center().justify_between().gap_2();
        if prior_count > 0 {
            let clear_key = draft_history_key.clone();
            footer = footer.child(self.button(
                "request-draft-clear-history",
                "Clear history",
                move |s, _, cx| {
                    s.cache.remove(&clear_key);
                    cx.notify();
                },
                cx,
            ));
        } else {
            footer = footer.child(div());
        }
        let mut send = div().flex().items_center().gap_2();
        if multiple {
            let all = crate::ui::primary_button("request-draft-send-all", "Send all", cx);
            send = send.child(if busy {
                crate::ui::disabled(all)
            } else {
                all.on_click(cx.listener(|s, _, window, cx| s.send_element_requests(None, window, cx)))
            });
        }
        footer = footer.child(send.child(save));
        let t = crate::theme::tokens(cx);
        let shift_input = input.clone();
        let tool = if id.is_some() { "select" } else { self.tool };
        let active = !should_dim_filled_request_draft(
            &draft,
            tool,
            input.read(cx).focus_handle(cx).is_focused(window),
            self.selected,
            &self.additional,
            self.boundary,
            self.reference,
            self.pointer,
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
        let selection = id.and_then(|id| match draft.targets.first() {
            Some(RequestTarget::Element { page, size: Some(size), .. }) => Some((*page, *size, id)),
            _ => None,
        });
        let activate = move |s: &mut AppView, window: &mut Window, cx: &mut Context<Self>| {
            if let Some((page, size, element)) = selection {
                s.select_element(page, size, element, false, window, cx);
                s.open_element_request = Some(element);
            }
        };
        let drag_input = input.clone();
        let handle = div()
            .id("request-draft-move")
            .h(px(16.))
            .flex_none()
            .flex()
            .justify_end()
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
            .gap(px(crate::theme::SPACE_1))
            .bg(t.surface)
            .border_1()
            .border_color(if active { t.accent } else { t.border })
            .rounded(px(crate::theme::RADIUS_MD))
            .shadow_lg()
            .opacity(if active { 1.0 } else { 0.55 })
            .p(px(6.))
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
    selected: Option<(Uuid, Uuid, Uuid)>,
    additional: &BTreeSet<(Uuid, Uuid, Uuid)>,
    boundary: Option<(Uuid, Uuid)>,
    reference: Option<Uuid>,
    pointer: Option<Uuid>,
) -> bool {
    if !draft_empty || draft.area.is_some() || tool == "request" || draft.targets.is_empty() {
        return false;
    }
    !request_draft_target_selected(draft, selected, additional, boundary, reference, pointer)
}

#[allow(clippy::too_many_arguments)]
fn should_dim_filled_request_draft(
    draft: &RequestDraft,
    tool: &str,
    input_focused: bool,
    selected: Option<(Uuid, Uuid, Uuid)>,
    additional: &BTreeSet<(Uuid, Uuid, Uuid)>,
    boundary: Option<(Uuid, Uuid)>,
    reference: Option<Uuid>,
    pointer: Option<Uuid>,
) -> bool {
    if input_focused || draft.area.is_some() || tool == "request" || draft.targets.is_empty() {
        return false;
    }
    !request_draft_target_selected(draft, selected, additional, boundary, reference, pointer)
}

#[cfg(test)]
mod tests {
    use super::{
        inline_area_rect, inline_history_key, request_draft_connector, should_dim_filled_request_draft,
        should_dismiss_empty_request_draft,
    };
    use crate::app::RequestDraft;
    use desegnos_core::{
        Appearance, Project, Rect, RequestArea, RequestPoint, RequestShape, RequestTarget, Viewport,
    };
    use std::collections::BTreeSet;
    use uuid::Uuid;

    #[test]
    fn area_followups_do_not_reuse_sibling_layout_history() {
        let project = Uuid::from_u128(1);
        let page = Some(Uuid::from_u128(2));
        let desktop = Some(Uuid::from_u128(3));
        let mobile = Some(Uuid::from_u128(4));
        assert_ne!(
            inline_history_key(project, page, desktop, &[]),
            inline_history_key(project, page, mobile, &[]),
        );
        // Element UUIDs are already project-global and keep history after a deliberate move.
        let layer = [Uuid::from_u128(5)];
        assert_eq!(
            inline_history_key(project, page, desktop, &layer),
            inline_history_key(project, page, mobile, &layer),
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

        assert!(
            !should_dismiss_empty_request_draft(
                &draft,
                true,
                "select",
                Some((page, elem, size)),
                &empty_set,
                None,
                None,
                None,
            ),
            "still selected: keep open"
        );
        assert!(
            should_dismiss_empty_request_draft(
                &draft,
                true,
                "select",
                None,
                &empty_set,
                None,
                None,
                None,
            ),
            "unselected and empty: dismiss"
        );
        assert!(
            should_dismiss_empty_request_draft(
                &draft,
                true,
                "select",
                Some((page, other, size)),
                &empty_set,
                None,
                None,
                None,
            ),
            "different element selected and empty: dismiss"
        );
        assert!(
            !should_dismiss_empty_request_draft(
                &draft,
                false,
                "select",
                None,
                &empty_set,
                None,
                None,
                None,
            ),
            "unselected but user typed text: keep open"
        );
        assert!(
            !should_dismiss_empty_request_draft(
                &draft,
                true,
                "request",
                None,
                &empty_set,
                None,
                None,
                None,
            ),
            "request tool active: keep open"
        );

        assert!(
            should_dim_filled_request_draft(
                &draft,
                "select",
                false,
                None,
                &empty_set,
                None,
                None,
                None,
            ),
            "filled draft dims when target unselected and input unfocused"
        );
        assert!(
            !should_dim_filled_request_draft(
                &draft,
                "select",
                true,
                None,
                &empty_set,
                None,
                None,
                None,
            ),
            "filled draft stays bright while user is typing in it"
        );
        assert!(
            !should_dim_filled_request_draft(
                &draft,
                "select",
                false,
                Some((page, elem, size)),
                &empty_set,
                None,
                None,
                None,
            ),
            "filled draft stays bright when its target is selected"
        );
    }
}
