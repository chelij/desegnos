use super::*;
use desegnos_core::{PendingRequest, RequestTarget};
use gpui_component::input::{Input, InputEvent};

const REQUEST_EDITOR_WIDTH: f64 = 280.;
const REQUEST_EDITOR_HEIGHT: f64 = 84.;

impl AppView {
    fn attach_files(&mut self, cx: &mut Context<Self>) {
        let project = self.session.project().id;
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach context".into()),
        });
        cx.spawn(async move |app, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    use std::io::Read;
                    let mut attachments = vec![];
                    for path in paths.into_iter().take(32) {
                        let mut bytes = vec![];
                        std::fs::File::open(&path)?
                            .take(desegnos_core::limits::MAX_REQUEST_FILE_BYTES as u64 + 1)
                            .read_to_end(&mut bytes)?;
                        anyhow::ensure!(
                            bytes.len() <= desegnos_core::limits::MAX_REQUEST_FILE_BYTES,
                            "That attachment is too large."
                        );
                        let name = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .chars()
                            .take(120)
                            .collect::<String>();
                        let id = Uuid::new_v4().simple().to_string()[..12].to_owned();
                        let attachment = if let Ok(format) = image::guess_format(&bytes) {
                            desegnos_core::RequestAttachment {
                                id,
                                name,
                                kind: desegnos_core::AttachmentKind::Image,
                                data_uri: Some(Arc::from(desegnos_core::limits::image_data_uri(
                                    format.to_mime_type(),
                                    &bytes,
                                ))),
                                text: None,
                                url: None,
                            }
                        } else {
                            desegnos_core::RequestAttachment {
                                id,
                                name,
                                kind: desegnos_core::AttachmentKind::Text,
                                data_uri: None,
                                text: Some(String::from_utf8(bytes)?),
                                url: None,
                            }
                        };
                        attachment
                            .validate()
                            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
                        attachments.push(attachment);
                    }
                    Ok::<_, anyhow::Error>(attachments)
                })
                .await;
            let _ = app.update(cx, |s, cx| {
                if s.session.project().id != project {
                    return;
                }
                match result {
                    Ok(attachments) => {
                        let mut all = s
                            .cache
                            .get("request-attachments")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                        all.extend(
                            attachments
                                .into_iter()
                                .filter_map(|a| serde_json::to_value(a).ok()),
                        );
                        s.cache.insert("request-attachments".into(), json!(all));
                    }
                    Err(error) => s.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn edit_request(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(request) = self
            .session
            .project()
            .requests
            .iter()
            .find(|r| r.id == id)
            .cloned()
        else {
            return;
        };
        self.fields.reset("request-text");
        self.cache
            .insert("request-area".into(), json!(request.area));
        self.cache
            .insert("request-targets".into(), json!(request.targets));
        self.cache
            .insert("request-attachments".into(), json!(request.attachments));
        self.cache.insert("editing-request".into(), json!(request));
        self.show_panel("request", cx);
    }
    /// Queue a request from the text the user wrote, then close the inline draft.
    pub(super) fn queue_request(&mut self, text: String, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            self.error = Some("Write a request first.".into());
            cx.notify();
            return;
        }
        let existing = self
            .cache
            .get("editing-request")
            .cloned()
            .and_then(|v| serde_json::from_value::<PendingRequest>(v).ok());
        // An open draft is exactly what its outlines show, so it decides the scope: the targets a
        // shift-click added must survive the queue even when the cache is behind.
        let draft = self.request_draft.clone().filter(|_| existing.is_none());
        let mut targets = match &draft {
            Some(draft) => draft.targets.clone(),
            None => self
                .selection()
                .iter()
                .map(|h| RequestTarget::Element {
                    page: h.page,
                    size: Some(h.size),
                    id: h.element.id,
                })
                .collect::<Vec<_>>(),
        };
        if targets.is_empty()
            && let Some(covered) = self
                .cache
                .get("request-targets")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<RequestTarget>>(v).ok())
        {
            targets = covered;
        }
        if targets.is_empty()
            && let Some((page, size)) = self.boundary
        {
            targets.push(RequestTarget::Boundary {
                page,
                size: Some(size),
            });
        }
        let area = match &draft {
            Some(draft) => draft.area.clone(),
            None => self
                .cache
                .get("request-area")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok()),
        };
        let attachments = self
            .cache
            .get("request-attachments")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let request = PendingRequest {
            id: existing.as_ref().map(|r| r.id).unwrap_or_else(Uuid::new_v4),
            text: text.clone(),
            attachments,
            targets,
            area,
            requested_at: existing
                .as_ref()
                .map(|r| r.requested_at.clone())
                .unwrap_or_else(|| {
                    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                }),
            boundary_retry_order: existing
                .as_ref()
                .map(|r| r.boundary_retry_order.clone())
                .unwrap_or_default(),
        };
        let request_id = request.id;
        self.cache.insert(
            "submitted-request".into(),
            json!({"id":request.id,"text":text}),
        );
        self.execute(
            if existing.is_some() {
                Command::UpdateRequest { request }
            } else {
                Command::AddRequest { request }
            },
            cx,
        );
        // The queued request becomes the selection, so Properties shows its own view.
        self.selected_items.clear();
        self.selected = None;
        self.additional.clear();
        self.select_item(CanvasItem::Request(request_id), false);
        cx.notify();
        self.request_draft = None;
    }
    /// Start the request tool's inline draft for the current selection or boundary.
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
        if targets.is_empty() {
            return;
        }
        self.request_draft = Some(RequestDraft {
            targets: targets.clone(),
            area: None,
        });
        // Queueing reads the cache, so the draft's own scope is kept there from the start.
        self.cache.insert("request-targets".into(), json!(targets));
        self.cache.remove("request-area");
        self.fields.reset("request-draft");
        cx.notify();
    }
    /// Shift-click with the request tool: add or remove one target on the open draft, keeping
    /// the text typed so far and the keyboard focus in its field.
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
        // A shift-click with no draft open starts one on that target, as the reference does.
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
            // The last target went: the draft has nothing left to ask about.
            self.request_draft = None;
            self.cache.remove("request-targets");
            self.cache.remove("request-area");
            self.fields.reset("request-draft");
            window.focus(&self.focus);
            cx.notify();
            return;
        }
        if opened {
            // A fresh draft asks about new work, never about a request opened for editing.
            self.cache.remove("editing-request");
            self.cache.remove("request-area");
            self.fields.reset("request-draft");
        }
        self.request_draft = Some(RequestDraft {
            targets: targets.clone(),
            area,
        });
        self.cache.insert("request-targets".into(), json!(targets));
        // Queueing reads this cache, and the field keeps the text the user already typed.
        if self.fields.contains("request-draft") {
            let input = self
                .fields
                .state("request-draft", "", FieldMode::Multiline, window, cx);
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }
    /// Queue the inline draft's text, then close the box and hand the keyboard back to
    /// the canvas; an empty draft saves nothing.
    fn save_request_draft(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.request_draft.is_none() || text.trim().is_empty() {
            return;
        }
        self.queue_request(text, cx);
        if self.request_draft.is_none() {
            self.fields.reset("request-draft");
            window.focus(&self.focus);
        }
        cx.notify();
    }
    /// The draft's multi-line text box beside its targets, as the reference draws it.
    pub(super) fn request_draft_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let draft = self.request_draft.clone()?;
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
                Some(Rect {
                    x: size.x,
                    y: size.y,
                    width: size.width as f64,
                    height: size.height as f64,
                })
            })?;
        let key = "request-draft";
        let fresh = !self.fields.contains(key);
        let input = self.fields.state(key, "", FieldMode::Multiline, window, cx);
        if fresh {
            input.update(cx, |input, cx| {
                input.set_placeholder("What should happen here?", window, cx)
            });
            cx.subscribe_in(&input, window, |s, input, event, window, cx| {
                if s.request_draft.is_none() {
                    return;
                }
                // Focus moving to the canvas keeps the draft open: a shift-click extends it.
                match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => {
                        // The multi-line field typed the line break Enter saves without.
                        super::inline_text::drop_entered_newline(input, window, cx);
                        s.save_request_draft(input.read(cx).value().to_string(), window, cx);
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
        // Prefer the right side so the box never covers the layers it targets or the next click.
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
        let save = crate::ui::primary_button("request-draft-save", "Save", cx);
        let save = if text.trim().is_empty() {
            crate::ui::disabled(save)
        } else {
            let save_input = input.clone();
            save.on_click(cx.listener(move |s, _, window, cx| {
                let text = save_input.read(cx).value().to_string();
                s.save_request_draft(text, window, cx);
            }))
        };
        let shift_input = input.clone();
        Some(
            div()
                .absolute()
                .left(px(left as f32))
                .top(px(top as f32))
                .w(px(width as f32))
                .min_h(px(REQUEST_EDITOR_HEIGHT as f32))
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_1))
                .bg(chrome_color(0xffffff, cx))
                .border_1()
                .border_color(rgb(0x8366cc))
                .rounded(px(4.))
                .p(px(4.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                    // Shift+Enter types a newline, as the reference's textarea does.
                    if s.request_draft.is_none()
                        || event.keystroke.key != "enter"
                        || !event.keystroke.modifiers.shift
                    {
                        return;
                    }
                    shift_input.update(cx, |input, cx| input.insert("\n", window, cx));
                    cx.stop_propagation();
                }))
                .child(Input::new(&input).appearance(false).w_full().h(px(44.)))
                .child(div().flex().justify_end().child(save)),
        )
    }
    pub(super) fn request_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut shapes = div().flex().flex_wrap().gap_1();
        for (kind, label) in [
            ("rect", "Draw rectangle"),
            ("ellipse", "Draw ellipse"),
            ("polygon", "Draw polygon"),
            ("freehand", "Draw freehand"),
        ] {
            shapes = shapes.child(self.button(
                &format!("request-shape-{kind}"),
                label,
                move |s, _, cx| {
                    s.request_shape = kind;
                    s.tool = "request";
                    s.polygon_points.clear();
                    s.panel = None;
                    cx.notify();
                },
                cx,
            ));
        }
        content = content.child(shapes);
        let count = self.selection().len();
        content = content
            .child(if count > 0 {
                format!("Request for {count} selected layers")
            } else if self.boundary.is_some() {
                "Request for selected boundary".into()
            } else {
                "Project request".into()
            })
            .child(
                self.fields.surface_input(
                    "request-text",
                    "Request",
                    self.cache
                        .get("editing-request")
                        .and_then(|r| r["text"].as_str())
                        .unwrap_or_default()
                        .to_owned(),
                    FieldMode::Multiline,
                    window,
                    cx,
                ),
            )
            .child(self.button(
                "add-request",
                "Queue request",
                |s, _, cx| {
                    let text = s.fields.value("request-text", cx);
                    s.queue_request(text, cx);
                },
                cx,
            ))
            .child(self.button(
                "generate-requests",
                "Generate queued requests",
                |s, _, cx| s.prepare_generation(cx),
                cx,
            ));
        content = content
            .child(self.button(
                "request-attach-files",
                "Attach files…",
                |s, _, cx| s.attach_files(cx),
                cx,
            ))
            .child(self.fields.surface_input(
                "request-link",
                "Context link",
                "",
                FieldMode::Single,
                window,
                cx,
            ))
            .child(self.button(
                "request-attach-link",
                "Attach link",
                |s, _, cx| {
                    let url = s.fields.value("request-link", cx);
                    let attachment = desegnos_core::RequestAttachment {
                        id: Uuid::new_v4().simple().to_string()[..12].into(),
                        name: "Website".into(),
                        kind: desegnos_core::AttachmentKind::Link,
                        data_uri: None,
                        text: None,
                        url: Some(url),
                    };
                    if let Err(error) = attachment.validate() {
                        s.error = Some(error.to_string());
                        cx.notify();
                        return;
                    }
                    let mut attachments = s
                        .cache
                        .get("request-attachments")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    attachments.push(json!(attachment));
                    s.cache
                        .insert("request-attachments".into(), json!(attachments));
                    s.fields.reset("request-link");
                    cx.notify();
                },
                cx,
            ));
        for attachment in self
            .cache
            .get("request-attachments")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let id = attachment["id"].clone();
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        attachment["name"]
                            .as_str()
                            .unwrap_or("Attachment")
                            .to_owned(),
                    )
                    .child(self.button(
                        &format!("remove-attachment-{id}"),
                        "Remove",
                        move |s, _, cx| {
                            if let Some(attachments) = s
                                .cache
                                .get_mut("request-attachments")
                                .and_then(Value::as_array_mut)
                            {
                                attachments.retain(|a| a["id"] != id);
                            }
                            cx.notify();
                        },
                        cx,
                    )),
            );
        }
        if !self.selection().is_empty() {
            content = content.child(self.button(
                "save-layer-context",
                "Save attachments as layer context",
                |s, _, cx| {
                    let context: Vec<desegnos_core::RequestAttachment> = serde_json::from_value(
                        s.cache
                            .get("request-attachments")
                            .cloned()
                            .unwrap_or(json!([])),
                    )
                    .unwrap_or_default();
                    for hit in s.selection() {
                        s.execute(
                            Command::UpdateElementContext {
                                element_id: hit.element.id,
                                context: context.clone(),
                            },
                            cx,
                        );
                    }
                },
                cx,
            ));
        }
        let requests = self.session.project().requests.clone();
        for request in requests {
            let id = request.id;
            content = content.child(
                div()
                    .border_t_1()
                    .border_color(chrome_color(0xe6e6e6, cx))
                    .pt_3()
                    .child(request.text)
                    .child(format!(
                        "{} targets · {} attachments",
                        request.targets.len(),
                        request.attachments.len()
                    ))
                    .child(self.button(
                        &format!("edit-request-{id}"),
                        "Edit",
                        move |s, _, cx| s.edit_request(id, cx),
                        cx,
                    ))
                    .child(self.button(
                        &format!("remove-request-{id}"),
                        "Remove",
                        move |s, _, cx| s.execute(Command::RemoveRequests { ids: vec![id] }, cx),
                        cx,
                    )),
            );
        }
        content
    }
}
