use super::*;

impl AppView {
    pub(super) fn render_activity(&self, cx: &Context<Self>) -> Div {
        let latest = [
            ("generation", self.cache.get("generation")),
            ("export", self.cache.get("export")),
        ]
        .into_iter()
        .filter_map(|(kind, job)| {
            let job = job?;
            let id = job["jobId"]
                .as_str()
                .and_then(|id| Uuid::parse_str(id).ok())?;
            let started = self.job_started.get(&id)?;
            Some((kind, job.clone(), id, *started))
        })
        .max_by_key(|(_, _, _, started)| *started);
        let Some((kind, job, id, started)) = latest else {
            return div();
        };
        let starting = self.pending.iter().any(|p| {
            p.args["jobId"] == json!(id)
                && matches!(
                    p.command.as_str(),
                    "start_generation" | "retry_generation" | "start_export"
                )
        });
        let status = job["status"].as_str().unwrap_or_default();
        let active = starting || matches!(status, "generating" | "applying" | "sending");
        let label = if active {
            format!(
                "{} · {}:{:02}",
                if kind == "generation" {
                    "Designing…"
                } else {
                    "Exporting…"
                },
                started.elapsed().as_secs() / 60,
                started.elapsed().as_secs() % 60
            )
        } else {
            match (kind, status) {
                ("generation", "applied") => "Design updated".into(),
                ("generation", "ready") => "Design ready to review".into(),
                ("export", "ready") => {
                    if job["kind"] == "comment" {
                        "Comment updated".into()
                    } else {
                        "Export ready".into()
                    }
                }
                (_, "failed" | "unknown" | "blocked" | "cancelled") => job["message"]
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
                move |s, _, cx| {
                    s.invoke(
                        if kind == "generation" {
                            "cancel_generation"
                        } else {
                            "cancel_export"
                        },
                        json!({"jobId":id}),
                        cx,
                    )
                },
                cx,
            ));
        } else {
            if matches!(status, "failed" | "unknown" | "blocked" | "cancelled") {
                pill = pill.child(self.button(
                    "activity-retry",
                    "Review retry",
                    move |s, _, cx| {
                        if kind == "generation" {
                            s.cache.insert("retry-generation".into(), json!(id));
                            s.modal = Some(Modal::GenerationReview);
                        } else {
                            s.modal = Some(Modal::ExportReview);
                        }
                        cx.notify();
                    },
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
            move |s, _, cx| s.show_panel(kind, cx),
            cx,
        ));
        div()
            .absolute()
            .left(px((LEFT + 12.) as f32))
            .right(px((self.right_inset() + 12.) as f32))
            .bottom(px(40.))
            .flex()
            .justify_center()
            .child(pill)
    }
}
