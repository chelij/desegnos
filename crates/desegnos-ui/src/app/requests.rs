use super::*;
use desegnos_core::RequestTarget;
use gpui_component::input::{Input, InputEvent};

const REQUEST_EDITOR_WIDTH: f64 = 280.;
const REQUEST_EDITOR_HEIGHT: f64 = 128.;
const REQUEST_EDITOR_INPUT_HEIGHT: f32 = 88.;
pub(super) const MAX_INLINE_HISTORY_TURNS: usize = 12;

pub(super) fn inline_history_key(
    project_id: Uuid,
    page_id: Option<Uuid>,
    element_ids: &[Uuid],
) -> String {
    if !element_ids.is_empty() {
        let mut sorted: Vec<String> = element_ids.iter().map(Uuid::to_string).collect();
        sorted.sort();
        sorted.dedup();
        format!("inline-history:{project_id}:el:{}", sorted.join(","))
    } else if let Some(page_id) = page_id {
        format!("inline-history:{project_id}:page:{page_id}")
    } else {
        format!("inline-history:{project_id}:project")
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
        if page_id.is_none() {
            if let Some((page, size)) = self.boundary {
                page_id = Some(page);
                size_id.get_or_insert(size);
            } else if let Some(page) = project.pages.first() {
                page_id = Some(page.id);
                size_id.get_or_insert(page.base_size_id());
            }
        }
        let history_key = inline_history_key(project.id, page_id, &element_ids);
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
                "prompt": text.trim(),
                "history": prior_history,
            }),
            cx,
        );
        cx.notify();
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
            (f64::from(window.viewport_size().width) - LEFT - self.right_inset()).max(200.);
        let view_height = (f64::from(window.viewport_size().height) - TOP - 24.).max(160.);
        let card_width = 400.0_f64.min((view_width - 16.).max(220.));
        let est_height = if self.cache.get("inline-history-open") == Some(&json!(true)) {
            280.0
        } else {
            110.0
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
            .opacity(if focused { 1.0 } else { 0.72 })
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    s.cache.insert("inline-bar-focused".into(), json!(true));
                    s.cache.insert(
                        "ai-card-drag".into(),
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
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if s.cache.remove("ai-card-drag").is_some() {
                        cx.notify();
                    }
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
                            s.cache.remove("ai-card-drag");
                            cx.notify();
                        },
                        cx,
                    )),
            );
        } else {
            let text = state["error"]
                .as_str()
                .or_else(|| state["summary"].as_str())
                .unwrap_or("Done.")
                .to_owned();
            let is_error = status == "failed";
            card = card.child(
                div()
                    .text_sm()
                    .text_color(if is_error { t.danger } else { t.text })
                    .child(text),
            );
            let history_open = self.cache.get("inline-history-open") == Some(&json!(true));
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
                for turn in &history_turns {
                    let role = if turn["role"].as_str() == Some("user") {
                        "You"
                    } else {
                        "AI"
                    };
                    let body = turn["text"].as_str().unwrap_or_default().to_owned();
                    list = list.child(
                        div()
                            .text_xs()
                            .text_color(if role == "You" { t.muted } else { t.text })
                            .child(format!("{role}: {body}")),
                    );
                }
                card = card.child(list);
            }
            let mut actions = div().flex().items_center().gap_2();
            actions = actions.child(self.button(
                "inline-edit-keep",
                "Keep",
                |s, _, cx| {
                    s.cache.remove("inline-edit");
                    s.cache.remove("inline-bar-focused");
                    s.cache.remove("inline-history-open");
                    s.cache.remove("inline-bar-pos");
                    s.cache.remove("ai-card-drag");
                    s.fields.reset("inline-followup");
                    cx.notify();
                },
                cx,
            ));
            let item_page_id = state["pageId"]
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok());
            let item_history_key =
                inline_history_key(self.session.project().id, item_page_id, &target_element_ids);
            if state["changed"] == true && self.workspace["canUndo"] == true {
                let reject_history_key = item_history_key.clone();
                actions = actions.child(self.button(
                    "inline-edit-reject",
                    "Reject",
                    move |s, _, cx| {
                        s.cache.remove("inline-edit");
                        s.cache.remove("inline-bar-focused");
                        s.cache.remove("inline-history-open");
                        s.cache.remove("inline-bar-pos");
                        s.cache.remove("ai-card-drag");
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
                        s.invoke("undo_project", json!({}), cx);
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
            actions = actions
                .child(
                    div()
                        .flex_1()
                        .min_w(px(120.))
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
            card = card.child(actions);
        }

        Some(
            div()
                .absolute()
                .left(px(left as f32))
                .top(px(top as f32))
                .child(card),
        )
    }

    fn send_inline_followup(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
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
                "prompt": prompt,
                "history": state["history"],
            }),
            cx,
        );
        cx.notify();
    }
    pub(super) fn request_draft_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let draft = self.request_draft.clone()?;
        let key = "request-draft";
        let draft_empty = !self.fields.contains(key)
            || self.fields.value(key, cx).trim().is_empty();
        if should_dismiss_empty_request_draft(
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
            self.fields.reset(key);
            return None;
        }
        let bounds = draft
            .area
            .as_ref()
            .map(|area| area.shape.bounds())
            .or_else(|| {
                draft
                    .targets
                    .iter()
                    .find_map(|target| self.request_target_rect(target))
            })
            .or_else(|| {
                let (page, size) = self.boundary?;
                let page = self.session.project().page(page).ok()?;
                let size = page.sizes.iter().find(|s| s.id == size)?;
                Some(size.rect())
            })?;
        let fresh = !self.fields.contains(key);
        let input = self.fields.state(key, "", FieldMode::Multiline, window, cx);
        if fresh {
            input.update(cx, |input, cx| {
                input.set_placeholder("What should happen here?", window, cx)
            });
            let mut was_empty = true;
            cx.subscribe_in(&input, window, move |s, input, event, window, cx| {
                if s.request_draft.is_none() {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        let empty = input.read(cx).value().trim().is_empty();
                        if empty != was_empty {
                            was_empty = empty;
                            cx.notify();
                        }
                    }
                    InputEvent::PressEnter { secondary: false } => {
                        super::inline_text::drop_entered_newline(input, window, cx);
                        s.save_request_draft(input.read(cx).value().to_string(), window, cx);
                        cx.stop_propagation();
                    }
                    InputEvent::PressEnter { secondary: true } => {
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            })
            .detach();
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let [to_x, to_y, zoom] = self.camera;
        let view_width =
            (f64::from(window.viewport_size().width) - LEFT - self.right_inset()).max(0.);
        let view_height = (f64::from(window.viewport_size().height) - TOP - 24.).max(0.);
        let target_left = to_x - LEFT + bounds.x * zoom;
        let target_top = to_y - TOP + bounds.y * zoom;
        let width = REQUEST_EDITOR_WIDTH.min((view_width - 16.).max(180.));
        let right = target_left + bounds.width * zoom + 10.;
        let left = if right + width <= view_width - 8. {
            right
        } else if target_left - width - 10. >= 8. {
            target_left - width - 10.
        } else {
            target_left.min(view_width - width - 8.).max(8.)
        };
        let above = target_top - REQUEST_EDITOR_HEIGHT - 6.;
        let top = if above >= 8. {
            above
        } else {
            (target_top + bounds.height * zoom + 6.).min(view_height - REQUEST_EDITOR_HEIGHT - 8.)
        };
        let top = top.max(8.);
        let text = input.read(cx).value().to_string();
        let save = crate::ui::primary_button("request-draft-save", "Send", cx);
        let save = if text.trim().is_empty() {
            crate::ui::disabled(save)
        } else {
            let save_input = input.clone();
            save.on_click(cx.listener(move |s, _, window, cx| {
                let text = save_input.read(cx).value().to_string();
                s.save_request_draft(text, window, cx);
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
        let draft_page_id = draft
            .area
            .as_ref()
            .and_then(|a| a.page)
            .or_else(|| {
                draft.targets.iter().find_map(|t| match t {
                    RequestTarget::Element { page, .. } | RequestTarget::Boundary { page, .. } => {
                        Some(*page)
                    }
                    _ => None,
                })
            })
            .or_else(|| self.boundary.map(|(p, _)| p))
            .or_else(|| self.session.project().pages.first().map(|p| p.id));
        let draft_history_key =
            inline_history_key(self.session.project().id, draft_page_id, &draft_element_ids);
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
        footer = footer.child(save);
        let t = crate::theme::tokens(cx);
        let shift_input = input.clone();
        let active = !should_dim_filled_request_draft(
            &draft,
            self.tool,
            input.read(cx).focus_handle(cx).is_focused(window),
            self.selected,
            &self.additional,
            self.boundary,
            self.reference,
            self.pointer,
        );
        Some(
            div()
                .absolute()
                .left(px(left as f32))
                .top(px(top as f32))
                .w(px(width as f32))
                .h(px(REQUEST_EDITOR_HEIGHT as f32))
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
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                    if s.request_draft.is_none()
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
                .child(footer),
        )
    }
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
    use super::{should_dim_filled_request_draft, should_dismiss_empty_request_draft};
    use crate::app::RequestDraft;
    use desegnos_core::RequestTarget;
    use std::collections::BTreeSet;
    use uuid::Uuid;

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
