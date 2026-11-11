use super::*;
use desegnos_core::{PendingRequest, RequestTarget};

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
                self.fields.input(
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
                    if text.trim().is_empty() {
                        s.error = Some("Write a request first.".into());
                        cx.notify();
                        return;
                    }
                    let mut targets = s
                        .selection()
                        .iter()
                        .map(|h| RequestTarget::Element {
                            page: h.page,
                            size: Some(h.size),
                            id: h.element.id,
                        })
                        .collect::<Vec<_>>();
                    if let Some(covered) = s
                        .cache
                        .get("request-targets")
                        .cloned()
                        .and_then(|v| serde_json::from_value::<Vec<RequestTarget>>(v).ok())
                    {
                        targets = covered;
                    }
                    if targets.is_empty()
                        && let Some((page, size)) = s.boundary
                    {
                        targets.push(RequestTarget::Boundary {
                            page,
                            size: Some(size),
                        });
                    }
                    let attachments = s
                        .cache
                        .get("request-attachments")
                        .cloned()
                        .and_then(|v| serde_json::from_value(v).ok())
                        .unwrap_or_default();
                    let existing = s
                        .cache
                        .get("editing-request")
                        .cloned()
                        .and_then(|v| serde_json::from_value::<PendingRequest>(v).ok());
                    let request = PendingRequest {
                        id: existing.as_ref().map(|r| r.id).unwrap_or_else(Uuid::new_v4),
                        text: text.clone(),
                        attachments,
                        targets,
                        area: s
                            .cache
                            .get("request-area")
                            .cloned()
                            .and_then(|v| serde_json::from_value(v).ok()),
                        requested_at: existing
                            .as_ref()
                            .map(|r| r.requested_at.clone())
                            .unwrap_or_else(|| {
                                chrono::Utc::now()
                                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                            }),
                        boundary_retry_order: existing
                            .as_ref()
                            .map(|r| r.boundary_retry_order.clone())
                            .unwrap_or_default(),
                    };
                    s.cache.insert(
                        "submitted-request".into(),
                        json!({"id":request.id,"text":text}),
                    );
                    s.execute(
                        if existing.is_some() {
                            Command::UpdateRequest { request }
                        } else {
                            Command::AddRequest { request }
                        },
                        cx,
                    );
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
            .child(self.fields.input(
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
