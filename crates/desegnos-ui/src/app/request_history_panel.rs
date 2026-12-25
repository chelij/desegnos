use super::*;
use crate::app::panel_text::selectable_text;
use gpui_component::input::Input;

const SELECTION: &str = "request-history-selection";
const DETAIL: &str = "get_request_history_entry";
const REPLY: &str = "reply_to_request_history_entry";
const LIMIT: &str = "request-history-limit";
const SCOPE_FILTER: &str = "request-history-scope-filter";
const PAGE_SIZE: u64 = 40;

/// Reserve enough vertical space for conversation above the pinned reply.
pub(super) fn compact_history(height: f64) -> bool {
    height < 340.
}

fn scope_label(project: &Project, job: &Value) -> String {
    let kind = job["scopeKind"].as_str().unwrap_or("project");
    let page_id = job["pageId"].as_str().and_then(|s| Uuid::parse_str(s).ok());
    let size_id = job["sizeId"].as_str().and_then(|s| Uuid::parse_str(s).ok());
    let layout_name = page_id.and_then(|pid| {
        let page = project.page(pid).ok()?;
        if page.sizes.len() > 1
            && let Some(sid) = size_id
            && let Some(size) = page.size(sid)
        {
            Some(format!("{} / {}", page.name, size.label))
        } else {
            Some(page.name.clone())
        }
    });
    match kind {
        "element" => {
            let names: Vec<String> = job["elementIds"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().and_then(|s| Uuid::parse_str(s).ok()))
                .filter_map(|id| desegnos_core::editor_layer_description(project, page_id, size_id, id)
                    .map(|(_, _, label)| label))
                .take(2)
                .collect();
            let target = if names.is_empty() {
                "Element".to_owned()
            } else {
                names.join(", ")
            };
            match layout_name {
                Some(layout) => format!("{target} · {layout}"),
                None => target,
            }
        }
        "page" => layout_name.unwrap_or_else(|| "Page".to_owned()),
        _ => "Project".to_owned(),
    }
}

pub(in crate::app) fn request_status(status: &str) -> &'static str {
    match status {
        "working" | "prepared" | "generating" => "Running",
        "applying" => "Applying",
        "ready" => "Ready to review",
        "applied" => "Applied",
        "message" => "No changes made",
        "review" => "Needs review",
        "failed" => "Failed",
        "blocked" => "Needs attention",
        "cancelled" => "Cancelled",
        "discarded" => "Discarded",
        "interrupted" => "Interrupted",
        _ => "Outcome unknown",
    }
}

fn title(project: &Project, job: &Value) -> String {
    for key in ["firstRequest", "summary"] {
        if let Some(text) = job[key].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            let formatted = if key == "firstRequest" {
                super::requests::format_request_turn_for_display(project, "user", text)
            } else {
                text.to_owned()
            };
            return formatted.lines().next().unwrap_or(&formatted).to_owned();
        }
    }
    "Untitled request".to_owned()
}

fn time(record: &Value) -> Option<String> {
    let timestamp = chrono::DateTime::parse_from_rfc3339(record["createdAt"].as_str()?).ok()?;
    Some(
        timestamp
            .with_timezone(&chrono::Local)
            .format("%b %-d, %H:%M")
            .to_string(),
    )
}

impl AppView {
    pub(in crate::app) fn clear_request_history_selection(&mut self) {
        for key in [
            SELECTION,
            DETAIL,
            "get_request_history_entry-error",
            "reply_to_request_history_entry-error",
        ] {
            self.cache.remove(key);
        }
    }

    pub(in crate::app) fn request_history_matches(&self, args: &Value) -> bool {
        self.cache.get(SELECTION).is_some_and(|selection| {
            ["projectId", "requestId", "source"]
                .iter()
                .all(|&key| selection[key] == args[key])
        })
    }

    pub(in crate::app) fn refresh_request_history(
        &mut self,
        source: &str,
        id: &Value,
        cx: &mut Context<Self>,
    ) {
        if self.panel != Some("generation") {
            return;
        }
        let project_id = self.session.project().id;
        self.invoke("list_generations", json!({"projectId":project_id}), cx);
        let args = json!({"projectId":project_id,"requestId":id,"source":source});
        if self.request_history_matches(&args) {
            self.invoke(DETAIL, args, cx);
        }
    }

    pub(in crate::app) fn select_request_history(&mut self, args: Value, cx: &mut Context<Self>) {
        self.clear_request_history_selection();
        self.cache.insert(SELECTION.into(), args.clone());
        self.invoke(DETAIL, args, cx);
        cx.notify();
    }

    pub(in crate::app) fn request_history_panel(
        &mut self,
        mut content: Stateful<Div>,
        rect: Rect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Stateful<Div>, Option<AnyElement>) {
        let t = crate::theme::tokens(cx);
        let compact = compact_history(rect.height);
        let narrow = rect.width < 400.;
        let project_id = json!(self.session.project().id);
        if let Some(args) = self.cache.get(SELECTION).cloned() {
            let back_btn = self.button(
                "request-history-back",
                "Back to requests",
                |s, _, cx| {
                    s.clear_request_history_selection();
                    cx.notify();
                },
                cx,
            );
            let Some(entry) = self.cache.get(DETAIL).cloned() else {
                let status = self
                    .cache
                    .get("get_request_history_entry-error")
                    .and_then(Value::as_str);
                let top_bar = div()
                    .w_full()
                    .flex()
                    .items_center()
                    .child(back_btn)
                    .into_any_element();
                return (
                    Some(top_bar),
                    content.child(match status {
                        Some(error) => selectable_text("request-detail-load-error", error, window, cx)
                            .text_sm()
                            .text_color(t.danger),
                        None => div()
                            .text_sm()
                            .text_color(t.muted)
                            .child("Loading request…"),
                    }),
                    None,
                );
            };
            let status = entry["status"].as_str().unwrap_or_default();
            let status_text = request_status(status);
            let time_text = time(&entry);
            let request_id = args["requestId"].as_str().unwrap_or_default();
            let mut status_slot = div()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_3))
                .child(
                    selectable_text(
                        SharedString::from(format!("request-detail-status:{request_id}")),
                        status_text,
                        window,
                        cx,
                    )
                    .text_xs()
                    .text_color(t.muted),
                );
            if let Some(when) = time_text.as_ref().filter(|_| !narrow) {
                status_slot = status_slot.child(
                    div()
                        .text_xs()
                        .text_color(t.faint)
                        .child(when.clone()),
                );
            }
            let top_bar = div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(back_btn)
                .child(status_slot)
                .into_any_element();
            let changes = &entry["changes"];
            if let Some(layers) = changes["layers"].as_array() {
                let mut details = div().flex().flex_col().gap_1().child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Changes"),
                );
                for (index, layer) in layers.iter().enumerate() {
                    let action = match layer["change"].as_str() {
                        Some("added") => "Added",
                        Some("removed") => "Removed",
                        _ => "Edited",
                    };
                    let Some(name) = layer["name"].as_str() else {
                        continue;
                    };
                    details = details.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                selectable_text(
                                    SharedString::from(format!(
                                        "request-detail-change:{request_id}:{index}"
                                    )),
                                    &format!("{action}: {name}"),
                                    window,
                                    cx,
                                )
                                .text_sm(),
                            )
                            .children(layer["layout"].as_str().map(|label| {
                                div().text_xs().text_color(t.muted).child(label.to_owned())
                            })),
                    );
                }
                let extra = changes["otherLayers"].as_u64().unwrap_or_default();
                if extra > 0 {
                    details = details.child(
                        div()
                            .text_xs()
                            .text_color(t.muted)
                            .child(format!("{extra} more layers changed")),
                    );
                }
                if changes["pageCode"] == true {
                    details = details.child(div().text_sm().child("Page code changed"));
                } else if layers.is_empty() {
                    details = details.child(
                        div()
                            .text_sm()
                            .text_color(t.muted)
                            .child("No layers changed"),
                    );
                }
                content = content.child(details);
            } else if status == "applied" {
                content = content.child(
                    div()
                        .text_xs()
                        .text_color(t.muted)
                        .child("Layer changes weren’t recorded for this request."),
                );
            }
            for (index, turn) in entry["history"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let role = turn["role"].as_str().unwrap_or_default();
                if role == "divider" {
                    content = content.child(
                        div().w_full().h(px(1.)).bg(t.border_soft).my_1(),
                    );
                    continue;
                }
                if let Some(text) = turn["text"].as_str() {
                    let label = if role == "user" { "You" } else { "AI" };
                    let display = super::requests::format_request_turn_for_display(
                        self.session.project(),
                        role,
                        text,
                    );
                    content = content.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(t.muted).child(label))
                            .child(
                                selectable_text(
                                    SharedString::from(format!(
                                        "request-detail-turn:{request_id}:{index}"
                                    )),
                                    &display,
                                    window,
                                    cx,
                                )
                                .text_sm(),
                            ),
                    );
                }
            }
            if let Some(error) = entry["error"].as_str().filter(|s| !s.is_empty()) {
                content = content.child(
                    selectable_text("request-detail-error", error, window, cx)
                        .text_sm()
                        .text_color(t.danger),
                );
            }
            if args["source"] == "generation"
                && self.generation_job()["jobId"] == args["requestId"]
                && matches!(status, "ready" | "blocked" | "unknown")
            {
                content = self.generation_review(content, window, cx);
            }
            // Keep metadata available without squeezing the Back and
            // status controls out of a narrow header.
            if let Some(when) = time_text.filter(|_| narrow) {
                content = content.child(div().text_xs().text_color(t.faint).child(when));
            }
            if matches!(status, "working" | "prepared" | "generating" | "applying") {
                return (Some(top_bar), content, None);
            }
            if entry["owner"].is_null() {
                let note = div()
                    .w_full()
                    .text_sm()
                    .text_color(t.muted)
                    .child("No saved alternative for this request.")
                    .into_any_element();
                return (Some(top_bar), content, Some(note));
            }
            if entry["source"] == "generation" && entry["pageId"].is_null()
                || !entry["history"]
                    .as_array()
                    .is_some_and(|turns| turns.iter().any(|turn| turn["role"] == "user"))
            {
                let note = div()
                    .w_full()
                    .text_sm()
                    .text_color(t.muted)
                    .child("Not enough saved context to reply.")
                    .into_any_element();
                return (Some(top_bar), content, Some(note));
            }
            let reply_error = self
                .cache
                .get("reply_to_request_history_entry-error")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let field = format!(
                "request-history-reply:{}",
                args["requestId"].as_str().unwrap_or_default()
            );
            let busy = self.inline_request_busy();
            let width = px((rect.width as f32
                - 2. * crate::theme::SPACE_6
                - 2.)
                .max(0.));
            let fresh = !self.fields.contains(&field);
            let state = self
                .fields
                .state(&field, "", FieldMode::Multiline, window, cx);
            if fresh {
                state.update(cx, |input, cx| {
                    input.set_placeholder("Reply to this request", window, cx)
                });
                let args_for_enter = args.clone();
                let field_for_enter = field.clone();
                cx.subscribe_in(&state, window, move |s, input, event, window, cx| {
                    if let gpui_component::input::InputEvent::PressEnter { secondary } = event
                        && super::requests::should_send_on_enter(
                            s.request_enter_sends(),
                            *secondary,
                        )
                    {
                        super::inline_text::drop_entered_newline(input, window, cx);
                        if s.inline_request_busy()
                            || s.cache.get(SELECTION) != Some(&args_for_enter)
                        {
                            cx.stop_propagation();
                            return;
                        }
                        let prompt = s.fields.value(&field_for_enter, cx);
                        if !prompt.trim().is_empty() {
                            s.cache.remove("reply_to_request_history_entry-error");
                            let mut reply = args_for_enter.clone();
                            reply["prompt"] = json!(prompt);
                            reply["generationMode"] = json!(s.session.project().generation_mode);
                            s.invoke(REPLY, reply, cx);
                        }
                        cx.stop_propagation();
                    }
                })
                .detach();
            }
            let mut reply_footer = div()
                .flex()
                .flex_col()
                .gap(px(if compact { crate::theme::SPACE_2 } else { crate::theme::SPACE_4 }))
                .w(width)
                .flex_none();
            if let Some(error) = reply_error {
                // Long errors must not consume the conversation's viewport.
                // Show a short visible status and retain the selectable full
                // error in scrollable content for compact panels.
                if compact {
                    content = content.child(
                        selectable_text("request-reply-error", &error, window, cx)
                            .text_sm().text_color(t.danger),
                    );
                    reply_footer = reply_footer.child(
                        div().id("request-reply-error-compact").text_xs()
                            .text_color(t.danger).child("Reply failed")
                            .tooltip(crate::ui::tip(error)),
                    );
                } else {
                    reply_footer = reply_footer.child(
                        div().id("request-reply-error-scroll").max_h(px(48.))
                            .overflow_y_scroll()
                            .child(selectable_text("request-reply-error", &error, window, cx)
                                .text_sm().text_color(t.danger)),
                    );
                }
            }
            reply_footer = reply_footer
                .when(!compact, |footer| footer.child(
                    div()
                        .text_xs()
                        .text_color(t.muted)
                        .child("Reply to this request"),
                ))
                .child(
                    div()
                        .w(width)
                        .flex_none()
                        .border_1()
                        .border_color(t.border)
                        .rounded(px(crate::theme::RADIUS_SM))
                        .bg(t.surface)
                        .child(
                            Input::new(&state)
                                .appearance(false)
                                .w(width - px(2.))
                                .h(px(if compact { 34. } else { 72. })),
                        ),
                )
                .child({
                    let t_focus = crate::theme::tokens(cx);
                    let (scope_picker, scope_handles) =
                        self.request_scope_picker("request-history-scope", busy, cx);
                    let send_handle =
                        self.fields.control_handle("request-history-send".into(), !busy, cx);
                    let mut ring = vec![state.read(cx).focus_handle(cx)];
                    ring.extend(scope_handles);
                    if !busy {
                        ring.push(send_handle.clone());
                    }
                    self.fields.push_composer_ring(ring);
                    div()
                        .w(width)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(scope_picker)
                        .child(
                            self.panel_button(
                                "request-history-send",
                                if busy && compact {
                                    "Running…"
                                } else if busy {
                                    "Request running…"
                                } else {
                                    "Send reply"
                                },
                                true,
                                busy,
                                move |s, _, cx| {
                                    if s.inline_request_busy() || s.cache.get(SELECTION) != Some(&args) {
                                    return;
                                }
                                let prompt = s.fields.value(&field, cx);
                                if prompt.trim().is_empty() {
                                    return;
                                }
                                s.cache.remove("reply_to_request_history_entry-error");
                                let mut reply = args.clone();
                                reply["prompt"] = json!(prompt);
                                reply["generationMode"] = json!(s.session.project().generation_mode);
                                s.invoke(REPLY, reply, cx);
                            },
                            cx,
                        )
                        .track_focus(&send_handle)
                        .focus(move |s| s.border_color(t_focus.text)),
                    )
                });
            return (Some(top_bar), content, Some(reply_footer.into_any_element()));
        }
        let listing = self.cache.get("list_generations");
        if let Some(error) = self
            .cache
            .get("list_generations-error")
            .and_then(Value::as_str)
        {
            content = content.child(
                selectable_text("request-history-list-error", error, window, cx)
                    .text_sm()
                    .text_color(t.danger),
            );
        }
        let Some(jobs) = listing.and_then(|v| v["jobs"].as_array()) else {
            return (
                None,
                if self.pending.iter().any(|p| p.command == "list_generations") {
                    content.child(
                        div()
                            .text_sm()
                            .text_color(t.muted)
                            .child("Loading requests…"),
                    )
                } else {
                    self.generation_review(content, window, cx)
                },
                None,
            );
        };
        if jobs.is_empty() {
            return (
                None,
                if self.session.project().latest_generation.is_some() {
                    self.generation_review(content, window, cx)
                } else {
                    content.child(
                        div()
                            .text_sm()
                            .text_color(t.muted)
                            .child("No requests for this project yet."),
                    )
                },
                None,
            );
        }
        let active_filter = self
            .cache
            .get(SCOPE_FILTER)
            .and_then(Value::as_str)
            .unwrap_or("all")
            .to_owned();
        let filter_bar = div()
            .w_full()
            .flex()
            .items_center()
            .p(px(2.))
            .rounded(px(crate::theme::RADIUS_SM))
            .bg(t.surface_muted)
            .border_1()
            .border_color(t.border)
            .children(
                [
                    ("all", "All"),
                    ("element", "Element"),
                    ("page", "Page"),
                    ("project", "Project"),
                ]
                .into_iter()
                .map(|(slug, label)| {
                    let active = active_filter == slug;
                    div()
                        .id(SharedString::from(format!("request-history-filter-{slug}")))
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .px(px(6.))
                        .py(px(3.))
                        .rounded(px(crate::theme::RADIUS_SM - 1.))
                        .text_size(px(crate::theme::TEXT_XS))
                        .cursor_pointer()
                        .when(active, |d| {
                            d.bg(t.surface_raised)
                                .text_color(t.text)
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .when(!active, |d| {
                            d.text_color(t.muted).hover(move |s| s.text_color(t.text))
                        })
                        .child(label)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.cache.insert(SCOPE_FILTER.into(), json!(slug));
                            cx.notify();
                        }))
                }),
            )
            .into_any_element();
        let filtered_jobs: Vec<&Value> = jobs
            .iter()
            .filter(|job| {
                active_filter == "all"
                    || job["scopeKind"].as_str().unwrap_or("project") == active_filter
            })
            .collect();
        let limit = self
            .cache
            .get(LIMIT)
            .and_then(Value::as_u64)
            .unwrap_or(PAGE_SIZE);
        let mut rows = div().flex().flex_col().gap_1();
        if filtered_jobs.is_empty() {
            rows = rows.child(
                div()
                    .text_sm()
                    .text_color(t.muted)
                    .child("No requests in this view."),
            );
        }
        for job in filtered_jobs.iter().take(limit as usize) {
            let request_id = job["jobId"].as_str().unwrap_or_default();
            let selection =
                json!({"projectId":project_id,"requestId":request_id,"source":job["source"]});
            let status = request_status(job["status"].as_str().unwrap_or_default());
            let when = time(job);
            let target_heading = scope_label(self.session.project(), job);
            let color = if matches!(status, "Failed" | "Interrupted") {
                t.danger
            } else {
                t.muted
            };
            let mut meta_row = div()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_3))
                .text_xs()
                .child(div().text_color(color).child(status));
            if let Some(when) = when {
                meta_row = meta_row.child(div().text_color(t.faint).child(when));
            }
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("request-history-{request_id}")))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px(px(crate::theme::SPACE_3))
                    .py(px(crate::theme::SPACE_2))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .cursor_pointer()
                    .hover(move |d| d.bg(t.surface_muted))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.select_request_history(selection.clone(), cx)
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w(px(0.))
                            .child(div().text_xs().font_weight(FontWeight::MEDIUM).text_color(t.muted).truncate().child(target_heading))
                            .child(div().text_sm().truncate().child(title(self.session.project(), job)))
                            .child(meta_row),
                    )
                    .child(crate::icons::icon("chevron-right", 14., t.muted)),
            );
        }
        content = content.child(rows);
        if filtered_jobs.len() as u64 > limit {
            content = content.child(self.button(
                "request-history-more",
                "Show older requests",
                move |s, _, cx| {
                    s.cache.insert(LIMIT.into(), json!(limit + PAGE_SIZE));
                    cx.notify();
                },
                cx,
            ));
        }
        if listing.is_some_and(|v| {
            v["skipped"].as_u64().unwrap_or_default() > 0 || v["truncated"] == true
        }) {
            content = content.child(
                div()
                    .text_xs()
                    .text_color(t.muted)
                    .child("Some older records couldn’t be shown."),
            );
        }
        (Some(filter_bar), content, None)
    }
}


#[cfg(test)]
mod tests {
    use super::{Project, Uuid, scope_label};

    #[test]
    fn request_history_scope_uses_the_saved_document_layout_label() {
        let mut project = Project::new("History layout".into(),
            desegnos_core::Viewport { width: 1440, height: 900 },
            desegnos_core::Appearance::Light).unwrap();
        let page = project.pages[0].id;
        let size = project.pages[0].base_size_id();
        let mut phone = project.pages[0].sizes[0].clone();
        phone.id = Uuid::new_v4();
        phone.label = "Phone".into();
        phone.width = 390;
        let phone_id = phone.id;
        project.pages[0].sizes.push(phone);
        let author_id = Uuid::new_v4();
        project.pages[0].sizes[0].replace_file_code(Some(desegnos_core::PageCode {
            html: format!(r#"<h1 data-d="{author_id}" data-d-name="Authored heading">Title</h1>"#),
            css: String::new(), js: String::new(),
        }.into()));
        let mut job = serde_json::json!({
            "scopeKind": "element", "pageId": page, "sizeId": size, "elementIds": [author_id],
        });
        assert!(scope_label(&project, &job).starts_with("Authored heading · "));
        job["sizeId"] = serde_json::json!(phone_id);
        assert!(scope_label(&project, &job).starts_with("Element · "));
    }
}
