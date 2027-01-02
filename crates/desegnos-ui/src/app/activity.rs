use super::*;

impl AppView {
    pub(super) fn render_activity(&self, window_width: f64, cx: &Context<Self>) -> Div {
        let Some(job) = self.cache.get("export") else {
            return div();
        };
        let Some(id) = job["jobId"]
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
        else {
            return div();
        };
        let Some(started) = self.job_started.get(&id).map(|timing| timing.started) else {
            return div();
        };
        let starting = self
            .pending
            .iter()
            .any(|p| p.args["jobId"] == json!(id) && p.command == "start_export");
        let status = job["status"].as_str().unwrap_or_default();
        let active = starting || matches!(status, "generating" | "applying" | "sending");
        let t = crate::theme::tokens(cx);
        let elapsed_text = active.then(|| {
            let secs = started.elapsed().as_secs();
            format!("{}:{:02}", secs / 60, secs % 60)
        });
        let (label, border_color, label_color) = if active {
            ("Exporting…".to_owned(), t.border, t.text)
        } else {
            match status {
                "ready" => {
                    let first_warning = job["warnings"]
                        .as_array()
                        .and_then(|arr| arr.iter().find_map(Value::as_str))
                        .map(str::trim)
                        .filter(|text| !text.is_empty());
                    if let Some(warning) = first_warning {
                        (
                            format!("Export ready · {warning}"),
                            t.notice_warning_border,
                            t.warning,
                        )
                    } else {
                        (
                            if job["kind"] == "comment" {
                                "Comment updated".into()
                            } else {
                                "Export ready".into()
                            },
                            t.notice_success_border,
                            t.success,
                        )
                    }
                }
                "failed" | "blocked" => (
                    job["message"]
                        .as_str()
                        .filter(|m| !m.trim().is_empty())
                        .unwrap_or("The operation stopped. Your work is safe.")
                        .into(),
                    t.notice_error_border,
                    t.danger,
                ),
                "unknown" => (
                    job["message"]
                        .as_str()
                        .filter(|m| !m.trim().is_empty())
                        .unwrap_or("Outcome uncertain; this request may have been charged. Your work is safe.")
                        .into(),
                    t.notice_warning_border,
                    t.warning,
                ),
                "cancelled" => (
                    job["message"]
                        .as_str()
                        .filter(|m| !m.trim().is_empty())
                        .unwrap_or("Cancelled. Your work is safe.")
                        .into(),
                    t.notice_warning_border,
                    t.warning,
                ),
                _ => return div(),
            }
        };
        let mut pill = div()
            .id("activity-pill")
            .occlude()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_4))
            .px(px(crate::theme::SPACE_5))
            .py(px(crate::theme::SPACE_4))
            .rounded(px(crate::theme::RADIUS_LG))
            .bg(t.surface_raised)
            .border_1()
            .border_color(border_color)
            .shadow(t.shadow_2())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().max_w(px(480.)).text_color(label_color).child(label))
            .when_some(elapsed_text, |d, timer| {
                d.child(
                    div()
                        .flex_none()
                        .min_w(px(36.))
                        .text_right()
                        .font_family(crate::theme::FONT_MONO)
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.muted)
                        .child(timer),
                )
            });
        if active {
            pill = pill.child(self.button(
                "activity-stop",
                "Cancel",
                move |s, _, cx| s.invoke("cancel_export", json!({"jobId": id}), cx),
                cx,
            ));
        } else {
            if matches!(status, "failed" | "unknown" | "blocked" | "cancelled") {
                pill = pill.child(self.button(
                    "activity-retry",
                    "Try again",
                    move |s, _, cx| s.invoke("start_export", json!({"jobId": id}), cx),
                    cx,
                ));
            }
            pill = pill.child(self.button(
                "activity-dismiss",
                "Dismiss",
                move |s, _, cx| {
                    s.job_started.remove(&id);
                    cx.notify();
                },
                cx,
            ));
        }
        pill = pill.child(self.button(
            "activity-details",
            "Details",
            move |s, _, cx| s.show_panel("export", cx),
            cx,
        ));
        let minimap_clearance =
            if self.minimap_preference != "off" && !self.panels_hidden && self.play.is_none() {
                188.
            } else {
                12.
            };
        div()
            .absolute()
            .left(px((LEFT + 60.) as f32))
            .right(px((self.right_inset(window_width) + minimap_clearance) as f32))
            .bottom(px(40.))
            .flex()
            .justify_center()
            .child(pill)
    }
}
