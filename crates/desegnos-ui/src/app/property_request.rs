//! The per-layer and per-boundary request box: one request that targets only this item.
use super::*;
use desegnos_core::{
    AttachmentKind, PendingRequest, RequestAttachment, RequestRecord, RequestTarget,
};
use gpui_component::input::Input;

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl AppView {
    /// The request selected on the canvas, when it is the only selected item.
    pub(super) fn selected_request(&self) -> Option<PendingRequest> {
        if self.selected_items.len() != 1 {
            return None;
        }
        let Some(CanvasItem::Request(id)) = self.selected_items.iter().next() else {
            return None;
        };
        self.session
            .project()
            .requests
            .iter()
            .find(|request| request.id == *id)
            .cloned()
    }

    /// The request that targets only this layer, if the design has one queued.
    pub(super) fn element_request(&self, element_id: Uuid) -> Option<PendingRequest> {
        self.session.project().requests.iter().find(|request| {
            request.targets.len() == 1
                && matches!(request.targets[0], RequestTarget::Element { id, .. } if id == element_id)
        }).cloned()
    }

    pub(super) fn boundary_request(&self, page_id: Uuid) -> Option<PendingRequest> {
        self.session.project().requests.iter().find(|request| {
            request.targets.len() == 1
                && matches!(request.targets[0], RequestTarget::Boundary { page, .. } if page == page_id)
        }).cloned()
    }

    pub(super) fn set_element_request(
        &mut self,
        element_id: Uuid,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let attachments = self
            .element_request(element_id)
            .map(|request| request.attachments)
            .unwrap_or_default();
        self.write_element_request(element_id, text, attachments, cx);
    }

    /// Saves a layer's request text and attachments together; an empty pair removes it.
    fn write_element_request(
        &mut self,
        element_id: Uuid,
        text: &str,
        attachments: Vec<RequestAttachment>,
        cx: &mut Context<Self>,
    ) {
        let existing = self.element_request(element_id);
        if text.trim().is_empty() && attachments.is_empty() {
            if let Some(request) = existing {
                self.execute(
                    desegnos_core::Command::RemoveRequests {
                        ids: vec![request.id],
                    },
                    cx,
                );
            }
            return;
        }
        if let Some(mut request) = existing {
            request.text = text.to_owned();
            request.attachments = attachments;
            self.execute(desegnos_core::Command::UpdateRequest { request }, cx);
            return;
        }
        let Some((page, _)) = self.session.project().element(element_id) else {
            return;
        };
        let (page_id, size) = (page.id, page.base_size_id());
        let request = PendingRequest {
            id: Uuid::new_v4(),
            text: text.to_owned(),
            attachments,
            targets: vec![RequestTarget::Element {
                page: page_id,
                size: Some(size),
                id: element_id,
            }],
            area: None,
            requested_at: now(),
            boundary_retry_order: vec![],
        };
        self.execute(desegnos_core::Command::AddRequest { request }, cx);
    }

    /// React's per-layer request area: the request box, past requests and its attachments.
    pub(super) fn element_request_area(
        &mut self,
        key: &str,
        element: &Element,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = element.id;
        let request = self.element_request(id);
        let text = request
            .as_ref()
            .map(|request| request.text.clone())
            .unwrap_or_default();
        let attachments = request
            .map(|request| request.attachments)
            .unwrap_or_default();
        let history = element.meta.requests.clone();
        let hint = element
            .image
            .map(|image| self.picture_name(image))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| super::properties::kind_label(element));
        let t = crate::theme::tokens(cx);
        let mut area = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .child(self.request_box(
                key,
                &text,
                move |s, text, cx| s.set_element_request(id, text, cx),
                window,
                cx,
            ));
        if let Some(history) = self.request_history(&history, cx) {
            area = area.child(history);
        }
        area.child(self.request_attachments(id, attachments, cx))
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child(hint),
            )
    }

    /// Past requests, newest first, collapsed to their first line like React's details rows.
    fn request_history(&self, records: &[RequestRecord], cx: &mut Context<Self>) -> Option<Div> {
        if records.is_empty() {
            return None;
        }
        let t = crate::theme::tokens(cx);
        let expanded: Vec<String> = self
            .cache
            .get("expanded-request-history")
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let mut list = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_2))
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child("Past requests"),
            );
        for record in records.iter().rev() {
            let id = record.id;
            let open = expanded.iter().any(|entry| *entry == id.to_string());
            let first = record
                .prompt
                .split('\n')
                .next()
                .unwrap_or_default()
                .to_owned();
            let summary = div()
                .id(SharedString::from(format!("request-history-{id}")))
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .cursor_pointer()
                .tooltip(crate::ui::tip(record.prompt.clone()))
                .on_click(cx.listener(move |s, _, _, cx| s.toggle_request_history(id, cx)))
                .child(icon(
                    if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    12.,
                    t.muted,
                ))
                .child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(crate::theme::TEXT_SM))
                        .text_color(t.text)
                        .child(first),
                );
            let mut entry = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_2))
                .child(summary);
            if open {
                entry = entry.child(
                    div()
                        .flex()
                        .flex_col()
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.muted)
                        .children(
                            record
                                .prompt
                                .split('\n')
                                .map(|line| div().child(line.to_owned())),
                        ),
                );
                if let Some(outcome) = &record.outcome {
                    entry = entry.child(
                        div()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child(outcome.clone()),
                    );
                }
                if !record.attachments.is_empty() {
                    entry = entry.child(
                        div()
                            .flex()
                            .flex_col()
                            .pl(px(crate::theme::SPACE_6))
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .children(
                                record
                                    .attachments
                                    .iter()
                                    .map(|attachment| div().child(attachment.name.clone())),
                            ),
                    );
                }
            }
            list = list.child(entry);
        }
        Some(list)
    }

    fn toggle_request_history(&mut self, record: Uuid, cx: &mut Context<Self>) {
        let mut expanded: Vec<String> = self
            .cache
            .get("expanded-request-history")
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let key = record.to_string();
        if let Some(index) = expanded.iter().position(|entry| *entry == key) {
            expanded.remove(index);
        } else {
            expanded.push(key);
        }
        self.cache
            .insert("expanded-request-history".into(), json!(expanded));
        cx.notify();
    }

    /// The dashed Attachments block: a file picker, drop target, and removable chips.
    fn request_attachments(
        &mut self,
        element_id: Uuid,
        attachments: Vec<RequestAttachment>,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = crate::theme::tokens(cx);
        let mut block = div()
            .id(SharedString::from(format!("request-context-{element_id}")))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_2))
            .p(px(crate::theme::SPACE_3))
            .border_1()
            .border_dashed()
            .border_color(t.border)
            .rounded(px(crate::theme::RADIUS_SM))
            .on_drop::<ExternalPaths>(cx.listener(move |s, paths: &ExternalPaths, _, cx| {
                s.add_element_request_files(element_id, paths.paths().to_vec(), cx)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(crate::theme::TEXT_SM))
                    .font_weight(crate::theme::WEIGHT_MEDIUM)
                    .text_color(t.text)
                    .child("Attachments")
                    .child(
                        crate::ui::icon_button_sm(
                            SharedString::from(format!("request-attach-{element_id}")),
                            "paperclip",
                            cx,
                        )
                        .tooltip(crate::ui::tip("Attach pictures or text files"))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.pick_element_request_files(element_id, cx)
                        })),
                    ),
            );
        if attachments.is_empty() {
            return block.child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child("Drop files or links here"),
            );
        }
        let mut chips = div()
            .w_full()
            .flex()
            .flex_wrap()
            .gap(px(crate::theme::SPACE_2));
        for attachment in attachments {
            let id = attachment.id.clone();
            let name = attachment.name.clone();
            let mut chip = div()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .min_w(px(0.))
                .max_w(relative(1.))
                .pl(px(crate::theme::SPACE_1))
                .pr(px(crate::theme::SPACE_2))
                .py(px(1.))
                .border_1()
                .border_color(t.border_soft)
                .rounded(px(crate::theme::RADIUS_MD))
                .bg(t.surface_muted)
                .text_size(px(crate::theme::TEXT_XS));
            chip = chip.child(match attachment.kind {
                AttachmentKind::Image => match self.attachment_thumbnail(&attachment) {
                    Some(image) => img(image)
                        .w(px(18.))
                        .h(px(18.))
                        .flex_none()
                        .rounded(px(crate::theme::RADIUS_XS))
                        .object_fit(ObjectFit::Cover)
                        .into_any_element(),
                    None => icon("text", 12., t.text).into_any_element(),
                },
                AttachmentKind::Link => icon("link", 12., t.text).into_any_element(),
                AttachmentKind::Text => icon("text", 12., t.text).into_any_element(),
            });
            chip = chip
                .child(div().min_w(px(0.)).truncate().child(name.clone()))
                .child(
                    crate::ui::icon_button_sm(
                        SharedString::from(format!("request-attachment-{id}")),
                        "close",
                        cx,
                    )
                    .w(px(20.))
                    .h(px(20.))
                    .min_h(px(20.))
                    .tooltip(crate::ui::tip(format!("Remove {name}")))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.remove_element_request_attachment(element_id, &id, cx)
                    })),
                );
            chips = chips.child(chip);
        }
        block = block.child(chips);
        block
    }

    /// A small cached thumbnail for an image attachment chip.
    fn attachment_thumbnail(&mut self, attachment: &RequestAttachment) -> Option<Arc<Image>> {
        if let Some(cached) = self.property_fields.attachment_images.get(&attachment.id) {
            return cached.clone();
        }
        let uri = attachment.data_uri.as_deref()?;
        let image = desegnos_core::limits::decode_image_data_uri(uri)
            .ok()
            .and_then(|(mime, bytes)| {
                Some(Arc::new(Image::from_bytes(
                    ImageFormat::from_mime_type(mime)?,
                    bytes,
                )))
            });
        self.property_fields
            .attachment_images
            .insert(attachment.id.clone(), image.clone());
        image
    }

    fn pick_element_request_files(&mut self, element_id: Uuid, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach to request".into()),
        });
        cx.spawn(async move |app, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            let _ = app.update(cx, |s, cx| {
                s.add_element_request_files(element_id, paths, cx)
            });
        })
        .detach();
    }

    fn add_element_request_files(
        &mut self,
        element_id: Uuid,
        paths: Vec<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let project = self.session.project().id;
        cx.spawn(async move |app, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { super::requests::read_attachments(paths) })
                .await;
            let _ = app.update(cx, |s, cx| {
                if s.session.project().id != project {
                    return;
                }
                match result {
                    Ok(added) => s.save_element_request_attachments(element_id, added, cx),
                    Err(error) => s.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_element_request_attachments(
        &mut self,
        element_id: Uuid,
        added: Vec<RequestAttachment>,
        cx: &mut Context<Self>,
    ) {
        let existing = self.element_request(element_id);
        let text = existing
            .as_ref()
            .map(|request| request.text.clone())
            .unwrap_or_default();
        let mut attachments = existing
            .map(|request| request.attachments)
            .unwrap_or_default();
        attachments.extend(added);
        self.write_element_request(element_id, &text, attachments, cx);
    }

    fn remove_element_request_attachment(
        &mut self,
        element_id: Uuid,
        attachment_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(request) = self.element_request(element_id) else {
            return;
        };
        let attachments = request
            .attachments
            .iter()
            .filter(|attachment| attachment.id != attachment_id)
            .cloned()
            .collect();
        self.property_fields.attachment_images.remove(attachment_id);
        self.write_element_request(element_id, &request.text, attachments, cx);
    }

    pub(super) fn set_boundary_request(
        &mut self,
        page_id: Uuid,
        size_id: Uuid,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let existing = self.boundary_request(page_id);
        if text.trim().is_empty() {
            if let Some(request) = existing {
                self.execute(
                    desegnos_core::Command::RemoveRequests {
                        ids: vec![request.id],
                    },
                    cx,
                );
            }
            return;
        }
        if let Some(mut request) = existing {
            request.text = text.to_owned();
            self.execute(desegnos_core::Command::UpdateRequest { request }, cx);
            return;
        }
        let request = PendingRequest {
            id: Uuid::new_v4(),
            text: text.to_owned(),
            attachments: vec![],
            targets: vec![RequestTarget::Boundary {
                page: page_id,
                size: Some(size_id),
            }],
            area: None,
            requested_at: now(),
            boundary_retry_order: vec![],
        };
        self.execute(desegnos_core::Command::AddRequest { request }, cx);
    }

    /// React's RequestArea: the Request box, its past requests, its attachments and the hint
    /// naming the picture or layer kind behind it.
    pub(super) fn element_request_area(
        &mut self,
        hit: &Hit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let element_id = hit.element.id;
        let request = self.element_request(element_id);
        let text = request
            .as_ref()
            .map(|request| request.text.clone())
            .unwrap_or_default();
        let attachments = request
            .as_ref()
            .map(|request| request.attachments.clone())
            .unwrap_or_default();
        let t = crate::theme::tokens(cx);
        let mut body = div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .child(self.request_box(
                "property-request",
                &text,
                move |s, text, cx| s.set_element_request(element_id, text, cx),
                window,
                cx,
            ));
        let records = &hit.element.meta.requests;
        if !records.is_empty() {
            let mut history = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_2))
                .child(
                    div()
                        .text_size(px(crate::theme::TEXT_XS))
                        .font_weight(crate::theme::WEIGHT_REGULAR)
                        .text_color(t.muted)
                        .child("Past requests"),
                );
            for record in records.iter().rev() {
                let key = format!("request-history-{}", record.id);
                let open = self.cache.get(&key) == Some(&json!(true));
                let toggle = key.clone();
                let summary = record.prompt.lines().next().unwrap_or_default().to_owned();
                let mut entry = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_2))
                    .child(
                        div()
                            .id(SharedString::from(key))
                            .w_full()
                            .truncate()
                            .cursor_pointer()
                            .text_size(px(crate::theme::TEXT_SM))
                            .text_color(t.text)
                            .child(summary)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                let open = s.cache.get(&toggle) == Some(&json!(true));
                                s.cache.insert(toggle.clone(), json!(!open));
                                cx.notify();
                            })),
                    );
                if open {
                    entry = entry.child(
                        div()
                            .w_full()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child(record.prompt.clone()),
                    );
                    if let Some(outcome) = &record.outcome {
                        entry = entry.child(
                            div()
                                .w_full()
                                .text_size(px(crate::theme::TEXT_XS))
                                .text_color(t.muted)
                                .child(outcome.clone()),
                        );
                    }
                    if !record.attachments.is_empty() {
                        let mut list = div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(crate::theme::SPACE_1));
                        for attachment in &record.attachments {
                            list = list.child(
                                div()
                                    .text_size(px(crate::theme::TEXT_XS))
                                    .text_color(t.muted)
                                    .child(attachment.name.clone()),
                            );
                        }
                        entry = entry.child(list);
                    }
                }
                history = history.child(entry);
            }
            body = body.child(history);
        }
        let mut context = div()
            .id(SharedString::from(format!("property-context-{element_id}")))
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_2))
            .p(px(crate::theme::SPACE_3))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_dashed()
            .border_color(t.border)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(crate::theme::TEXT_SM))
                    .font_weight(crate::theme::WEIGHT_MEDIUM)
                    .child("Attachments")
                    .child(
                        crate::ui::icon_button_sm(
                            format!("property-attach-{element_id}"),
                            "paperclip",
                            cx,
                        )
                        .tooltip(crate::ui::tip("Attach pictures or text files"))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.pick_element_attachments(element_id, cx)
                        })),
                    ),
            )
            .on_drop::<ExternalPaths>(cx.listener(move |s, paths: &ExternalPaths, _, cx| {
                s.add_element_attachments(element_id, paths.paths().to_vec(), cx);
            }));
        if attachments.is_empty() {
            context = context.child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child("Drop files or links here"),
            );
        } else {
            let mut list = div()
                .w_full()
                .flex()
                .flex_wrap()
                .gap(px(crate::theme::SPACE_2));
            for attachment in &attachments {
                let id = attachment.id.clone();
                let name = attachment.name.clone();
                let glyph = match attachment.kind {
                    AttachmentKind::Image => "image",
                    AttachmentKind::Link => "link",
                    AttachmentKind::Text => "text",
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::SPACE_2))
                        .min_w(px(0.))
                        .max_w(relative(1.))
                        .pl(px(crate::theme::SPACE_1))
                        .pr(px(crate::theme::SPACE_2))
                        .py(px(1.))
                        .border_1()
                        .border_color(t.border_soft)
                        .rounded(px(crate::theme::RADIUS_MD))
                        .bg(t.surface_muted)
                        .text_size(px(crate::theme::TEXT_XS))
                        .tooltip(crate::ui::tip(match (&attachment.kind, &attachment.url) {
                            (AttachmentKind::Link, Some(url)) => url.clone(),
                            _ => name.clone(),
                        }))
                        .child(icon(glyph, crate::theme::TEXT_SM, t.muted))
                        .child(
                            div()
                                .min_w(px(0.))
                                .truncate()
                                .child(attachment.name.clone()),
                        )
                        .child(
                            crate::ui::icon_button_sm(
                                format!("property-remove-attachment-{id}"),
                                "close",
                                cx,
                            )
                            .tooltip(crate::ui::tip(format!("Remove {name}")))
                            .on_click(cx.listener(
                                move |s, _, _, cx| s.remove_element_attachment(element_id, &id, cx),
                            )),
                        ),
                );
            }
            context = context.child(list);
        }
        body = body.child(context);
        let hint = match hit.element.image {
            Some(id) => self.picture_name(id),
            None => super::properties::kind_label(&hit.element),
        };
        body.child(
            div()
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(t.muted)
                .child(hint),
        )
    }

    /// The Request control: a small text area that saves the item's own request.
    pub(super) fn request_box(
        &mut self,
        key: &str,
        text: &str,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.property_state(
            key,
            text,
            "What should happen here?",
            FieldMode::Multiline,
            false,
            Rc::new(commit),
            None,
            window,
            cx,
        );
        let busy = self.properties_busy();
        let t = crate::theme::tokens(cx);
        div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .when(busy, |box| box.opacity(0.4).cursor_default())
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_REGULAR)
                    .text_color(t.muted)
                    .child("Request"),
            )
            .child(
                Input::new(&state)
                    .small()
                    .h(px(84.))
                    .w_full()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .text_size(px(crate::theme::TEXT_SM))
                    .disabled(busy),
            )
    }
}
