use super::*;
use crate::widgets::ChoiceOption;
use desegnos_core::{PointerSource, PointerTarget};
use gpui_component::select::{Select, SelectEvent};

impl AppView {
    fn pointer_choices(&self, source: bool) -> Vec<ChoiceOption> {
        let mut items = vec![];
        for page in &self.session.project().pages {
            for size in &page.sizes {
                let value = if source {
                    json!(PointerSource::Boundary {
                        page_id: page.id,
                        size_id: Some(size.id)
                    })
                } else {
                    json!(PointerTarget::Boundary {
                        page_id: page.id,
                        size_id: Some(size.id)
                    })
                };
                items.push(ChoiceOption {
                    label: format!("{} · {}", page.name, size.label),
                    value: value.to_string(),
                });
                for hit in self
                    .hits
                    .iter()
                    .filter(|h| h.page == page.id && h.size == size.id)
                {
                    let label = format!(
                        "{} · {} / {}",
                        page.name,
                        size.label,
                        hit.element
                            .name
                            .clone()
                            .unwrap_or_else(|| hit.element.kind.label().into())
                    );
                    let value = if source {
                        json!(PointerSource::Element {
                            page_id: page.id,
                            element_id: hit.element.id,
                            size_id: Some(size.id)
                        })
                    } else {
                        json!(PointerTarget::Element {
                            page_id: page.id,
                            element_id: hit.element.id,
                            size_id: Some(size.id)
                        })
                    };
                    items.push(ChoiceOption {
                        label,
                        value: value.to_string(),
                    });
                }
            }
        }
        if !source {
            for item in &self.session.project().reference {
                let label = match &item.kind {
                    desegnos_core::ReferenceKind::Note { text } => {
                        text.lines().next().unwrap_or("Note").to_owned()
                    }
                    desegnos_core::ReferenceKind::Link { title, .. } => title.clone(),
                    desegnos_core::ReferenceKind::Image { name, .. } => name.clone(),
                    desegnos_core::ReferenceKind::Swatch { color } => color.clone(),
                    desegnos_core::ReferenceKind::Element { element, .. } => element
                        .name
                        .clone()
                        .unwrap_or_else(|| element.kind.label().into()),
                };
                items.push(ChoiceOption {
                    label: format!("Reference / {label}"),
                    value: json!(PointerTarget::Reference { item_id: item.id }).to_string(),
                });
            }
        }
        items
    }
    pub(super) fn pointer_endpoints(
        &mut self,
        mut body: Stateful<Div>,
        pointer: &desegnos_core::Pointer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = pointer.id;
        if self.cache.get("pointer-inspected") != Some(&json!(id)) {
            self.fields.reset_prefix("pointer-from-");
            self.fields.reset_prefix("pointer-to-");
            self.cache.insert("pointer-inspected".into(), json!(id));
        }
        for (source, label, key, value) in [
            (
                true,
                "From",
                format!("pointer-from-{id}"),
                json!(pointer.from),
            ),
            (false, "To", format!("pointer-to-{id}"), json!(pointer.to)),
        ] {
            let (state, fresh) = self.fields.labelled_choice(
                &key,
                self.pointer_choices(source),
                &value.to_string(),
                window,
                cx,
            );
            if fresh {
                cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                    if let SelectEvent::Confirm(Some(value)) = event {
                        let from = if source {
                            serde_json::from_str::<PointerSource>(value).ok()
                        } else {
                            None
                        };
                        let to = if source {
                            None
                        } else {
                            serde_json::from_str::<PointerTarget>(value).ok()
                        };
                        if from.is_some() || to.is_some() {
                            s.execute(
                                Command::UpdatePointer {
                                    pointer_id: id,
                                    from,
                                    to,
                                    comment: None,
                                    kind: None,
                                },
                                cx,
                            );
                        }
                    }
                })
                .detach();
            }
            body = body.child(label).child(
                Select::new(&state)
                    .placeholder("Choose a layer or boundary")
                    .w_full(),
            );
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
                    body = body.child(p.comment.clone());
                }
            }
            let removed = drop.clone();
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
                    &format!("pointer-merge-{id}"),
                    "Merged instruction",
                    pointer.comment.clone(),
                    FieldMode::Multiline,
                    window,
                    cx,
                ))
                .child(self.button(
                    "pointer-merge",
                    "Merge",
                    move |s, _, cx| {
                        let comment = s.fields.value(&format!("pointer-merge-{id}"), cx);
                        s.execute(
                            Command::ResolvePointerClash {
                                keep: id,
                                drop: drop.clone(),
                                merged_comment: Some(comment),
                            },
                            cx,
                        );
                    },
                    cx,
                ));
        }
        body
    }
}
