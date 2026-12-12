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
        let Some(started) = self.job_started.get(&id).copied() else {
            return div();
        };
        let starting = self
            .pending
            .iter()
            .any(|p| p.args["jobId"] == json!(id) && p.command == "start_export");
        let status = job["status"].as_str().unwrap_or_default();
        let active = starting || matches!(status, "generating" | "applying" | "sending");
        let label = if active {
            format!(
                "Exporting… · {}:{:02}",
                started.elapsed().as_secs() / 60,
                started.elapsed().as_secs() % 60
            )
        } else {
            match status {
                "ready" => {
                    if job["kind"] == "comment" {
                        "Comment updated".into()
                    } else {
                        "Export ready".into()
                    }
                }
                "failed" | "unknown" | "blocked" | "cancelled" => job["message"]
                    .as_str()
                    .unwrap_or("The operation stopped. Your work is safe.")
                    .into(),
                _ => return div(),
            }
        };
        let mut pill = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(chrome_color(0xffffff, cx))
            .border_1()
            .border_color(chrome_color(0xd4d4d4, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().max_w(px(480.)).child(label));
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
        div()
            .absolute()
            .left(px((LEFT + 12.) as f32))
            .right(px((self.right_inset(window_width) + 12.) as f32))
            .bottom(px(40.))
            .flex()
            .justify_center()
            .child(pill)
    }
}
