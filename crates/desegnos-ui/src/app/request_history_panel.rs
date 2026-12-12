use super::*;
use crate::app::panel_text::selectable_text;

const SELECTION: &str = "request-history-selection";
const DETAIL: &str = "get_request_history_entry";
const REPLY: &str = "reply_to_request_history_entry";
const LIMIT: &str = "request-history-limit";
const PAGE_SIZE: u64 = 40;

pub(in crate::app) fn request_status(status: &str) -> &'static str {
    match status {
        "working" | "prepared" | "generating" => "Running",
        "applying" => "Applying",
        "ready" => "Ready to review",
        "applied" => "Applied",
        "message" => "Answered",
        "review" => "Needs review",
        "failed" => "Failed",
        "blocked" => "Needs attention",
        "cancelled" => "Cancelled",
        "discarded" => "Discarded",
        "interrupted" => "Interrupted",
        _ => "Outcome unknown",
    }
}

fn title(job: &Value) -> &str {
    for key in ["firstRequest", "summary"] {
        if let Some(text) = job[key].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return text.lines().next().unwrap_or(text);
        }
    }
    "Untitled request"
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let project_id = json!(self.session.project().id);
        if let Some(args) = self.cache.get(SELECTION).cloned() {
            content = content.child(self.button(
                "request-history-back",
                "Back to requests",
                |s, _, cx| {
                    s.clear_request_history_selection();
                    cx.notify();
                },
                cx,
            ));
            let Some(entry) = self.cache.get(DETAIL).cloned() else {
                let status = self
                    .cache
                    .get("get_request_history_entry-error")
                    .and_then(Value::as_str);
                return content.child(match status {
                    Some(error) => selectable_text("request-detail-load-error", error, window, cx)
                        .text_sm()
                        .text_color(t.danger),
                    None => div()
                        .text_sm()
                        .text_color(t.muted)
                        .child("Loading request…"),
                });
            };
            let status = entry["status"].as_str().unwrap_or_default();
            let label = time(&entry).map_or_else(
                || request_status(status).to_owned(),
                |time| format!("{} · {time}", request_status(status)),
            );
            let request_id = args["requestId"].as_str().unwrap_or_default();
            content = content.child(
                selectable_text(
                    SharedString::from(format!("request-detail-status:{request_id}")),
                    &label,
                    window,
                    cx,
                )
                .text_xs()
                .text_color(t.muted),
            );
            for (index, turn) in entry["history"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                if let Some(text) = turn["text"].as_str() {
                    let label = if turn["role"] == "user" { "You" } else { "AI" };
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
                                    text,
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
            if matches!(status, "working" | "prepared" | "generating" | "applying") {
                return content;
            }
            if entry["source"] == "generation" && entry["pageId"].is_null()
                || !entry["history"]
                    .as_array()
                    .is_some_and(|turns| turns.iter().any(|turn| turn["role"] == "user"))
            {
                return content.child(
                    div()
                        .text_sm()
                        .text_color(t.muted)
                        .child("This older request doesn’t have enough saved context for a reply."),
                );
            }
            if let Some(error) = self
                .cache
                .get("reply_to_request_history_entry-error")
                .and_then(Value::as_str)
            {
                content = content.child(
                    selectable_text("request-reply-error", error, window, cx)
                        .text_sm()
                        .text_color(t.danger),
                );
            }
            let field = format!(
                "request-history-reply:{}",
                args["requestId"].as_str().unwrap_or_default()
            );
            let busy = self.inline_request_busy();
            return content
                .child(self.fields.input(
                    &field,
                    "Reply to this request",
                    "",
                    FieldMode::Multiline,
                    window,
                    cx,
                ))
                .child(self.panel_button(
                    "request-history-send",
                    if busy {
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
                        s.invoke(REPLY, reply, cx);
                    },
                    cx,
                ));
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
            return if self.pending.iter().any(|p| p.command == "list_generations") {
                content.child(
                    div()
                        .text_sm()
                        .text_color(t.muted)
                        .child("Loading requests…"),
                )
            } else {
                self.generation_review(content, window, cx)
            };
        };
        if jobs.is_empty() {
            return if self.session.project().latest_generation.is_some() {
                self.generation_review(content, window, cx)
            } else {
                content.child(
                    div()
                        .text_sm()
                        .text_color(t.muted)
                        .child("No requests for this project yet."),
                )
            };
        }
        let limit = self
            .cache
            .get(LIMIT)
            .and_then(Value::as_u64)
            .unwrap_or(PAGE_SIZE);
        let mut rows = div().flex().flex_col().gap_1();
        for job in jobs.iter().take(limit as usize) {
            let request_id = job["jobId"].as_str().unwrap_or_default();
            let selection =
                json!({"projectId":project_id,"requestId":request_id,"source":job["source"]});
            let status = request_status(job["status"].as_str().unwrap_or_default());
            let meta =
                time(job).map_or_else(|| status.to_owned(), |time| format!("{status} · {time}"));
            let color = if matches!(status, "Failed" | "Interrupted") {
                t.danger
            } else {
                t.muted
            };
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
                            .child(div().text_sm().truncate().child(title(job).to_owned()))
                            .child(div().text_xs().text_color(color).child(meta)),
                    )
                    .child(crate::icons::icon("chevron-right", 14., t.muted)),
            );
        }
        content = content.child(rows);
        if jobs.len() as u64 > limit {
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
        content
    }
}
