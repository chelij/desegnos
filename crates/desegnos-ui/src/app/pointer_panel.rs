use super::*;
use desegnos_core::PointerTarget;

impl AppView {
    pub(super) fn pointer_endpoints(
        &mut self,
        mut body: Stateful<Div>,
        pointer: &desegnos_core::Pointer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = pointer.id;
        let t = crate::theme::tokens(cx);
        let mut endpoints = div()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_1))
            .w_full();
        for (label, name) in [
            ("From", self.endpoint_name(&pointer.from)),
            ("To", self.endpoint_name(&pointer.to)),
        ] {
            endpoints = endpoints.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_3))
                    .min_w(px(0.))
                    .text_size(px(crate::theme::TEXT_SM))
                    .child(
                        div()
                            .flex_none()
                            .w(px(34.))
                            .text_color(t.muted)
                            .child(label),
                    )
                    .child(div().flex_1().min_w(px(0.)).truncate().child(name)),
            );
        }
        body = body.child(endpoints);
        if pointer.has_builtin_web_action() {
            return body;
        }
        body = body
            .child(self.fields.surface_input(
                &format!("pointer-url-{id}"),
                "Web address",
                match &pointer.to {
                    PointerTarget::Url { url } => url.clone(),
                    _ => String::new(),
                },
                FieldMode::Single,
                window,
                cx,
            ))
            .child(self.button(
                "pointer-link-url",
                "Link to address",
                move |s, _, cx| {
                    let url = s.fields.value(&format!("pointer-url-{id}"), cx);
                    s.execute(
                        Command::UpdatePointer {
                            pointer_id: id,
                            from: None,
                            to: Some(PointerTarget::Url { url }),
                            comment: None,
                            kind: None,
                        },
                        cx,
                    );
                },
                cx,
            ));
        let state = self.workspace["pointerStates"]
            .as_array()
            .and_then(|states| states.iter().find(|v| v["id"] == json!(id)))
            .cloned()
            .unwrap_or_default();
        if state["state"] == "broken" {
            body = body.child("Reconnect this pointer to an existing target.");
        }
        if state["state"] == "codeChanged" {
            body = body
                .child("The exported code changed.")
                .child(self.button(
                    "pointer-keep-code",
                    "Update comment from code…",
                    move |s, _, cx| {
                        s.invoke(
                            "keep_pointer_code",
                            json!({"projectId":s.session.project().id,"pointerId":id}),
                            cx,
                        )
                    },
                    cx,
                ))
                .child(self.button(
                    "pointer-keep-comment",
                    "Keep comment and rebuild",
                    move |s, _, cx| s.execute(Command::ForgetExportPointer { pointer_id: id }, cx),
                    cx,
                ));
        }
        if state["state"] == "contradicts" {
            let clashes = state["clashWith"].as_array().cloned().unwrap_or_default();
            let drop = serde_json::from_value::<Vec<Uuid>>(json!(clashes)).unwrap_or_default();
            body = body.child("These pointers give conflicting instructions:");
            for other in &drop {
                if let Some(p) = self
                    .session
                    .project()
                    .pointers
                    .iter()
                    .find(|p| p.id == *other)
                {
                    let summary = if p.comment.trim().is_empty() {
                        self.pointer_label(p)
                    } else {
                        p.comment.clone()
                    };
                    body = body.child(summary);
                }
            }
            let removed = drop.clone();
            let merge_key = format!("pointer-merge-{id}");
            let merge_empty = self
                .fields
                .existing_state(&merge_key)
                .map_or(pointer.comment.trim().is_empty(), |st| {
                    st.read(cx).value().trim().is_empty()
                });
            let merge_btn = crate::ui::button("pointer-merge", "Merge", cx);
            let merge_btn = if merge_empty {
                crate::ui::disabled(merge_btn)
            } else {
                let removed_merge = drop.clone();
                merge_btn.on_click(cx.listener(move |s, _, _, cx| {
                    let comment = s.fields.value(&format!("pointer-merge-{id}"), cx);
                    if comment.trim().is_empty() {
                        return;
                    }
                    s.execute(
                        Command::ResolvePointerClash {
                            keep: id,
                            drop: removed_merge.clone(),
                            merged_comment: Some(comment),
                        },
                        cx,
                    );
                }))
            };
            body = body
                .child(self.button(
                    "pointer-keep-one",
                    "Keep this pointer",
                    move |s, _, cx| {
                        s.execute(
                            Command::ResolvePointerClash {
                                keep: id,
                                drop: removed.clone(),
                                merged_comment: None,
                            },
                            cx,
                        )
                    },
                    cx,
                ))
                .child(self.fields.surface_input(
                    &merge_key,
                    "Merged instruction",
                    pointer.comment.clone(),
                    FieldMode::Multiline,
                    window,
                    cx,
                ))
                .child(merge_btn);
        }
        body
    }
}
