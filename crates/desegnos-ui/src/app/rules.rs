use super::*;
use desegnos_core::Scope;
use gpui_component::select::{Select, SelectEvent};

impl AppView {
    fn scope_name(&self, scope: &Scope) -> String {
        match scope {
            Scope::Project => "Project".into(),
            Scope::Page(id) => self
                .session
                .project()
                .page(*id)
                .map(|p| p.name.clone())
                .unwrap_or_else(|_| "Missing boundary".into()),
            Scope::Element(id) => self
                .hits
                .iter()
                .find(|h| h.element.id == *id)
                .map(|h| h.element.label())
                .unwrap_or_else(|| "Missing layer".into()),
        }
    }
    fn edit_rule(&mut self, kind: &str, id: Option<Uuid>, cx: &mut Context<Self>) {
        self.fields.reset_prefix("rule-input-");
        self.cache.remove("rule-scope");
        self.cache.remove("rule-protected");
        self.cache
            .insert("rule-edit".into(), json!({"kind":kind,"id":id}));
        cx.notify();
    }
    pub(super) fn rules_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.cache.contains_key("rule-edit") {
            return self.rule_editor(content, window, cx);
        }
        let muted = chrome_color(0x666666, cx);
        content = content.child(crate::ui::section_label("Rules", cx));
        for decision in self.session.project().decisions.clone() {
            let id = decision.id;
            let record = div()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_1))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .justify_between()
                        .gap(px(crate::theme::SPACE_5))
                        .child(crate::ui::h3(decision.topic.clone(), cx))
                        .child(if decision.protected {
                            crate::ui::badge("Fixed", cx).into_any_element()
                        } else {
                            div().into_any_element()
                        }),
                )
                .child(div().child(decision.value.clone()))
                .child(
                    div()
                        .text_size(px(crate::theme::TEXT_SM))
                        .text_color(muted)
                        .child(self.scope_name(&decision.scope)),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(crate::theme::SPACE_4))
                        .child(self.button(
                            &format!("rule-edit-{id}"),
                            "Edit rule",
                            move |s, _, cx| s.edit_rule("decision", Some(id), cx),
                            cx,
                        ))
                        .child(self.button(
                            &format!("rule-protect-{id}"),
                            if decision.protected {
                                "Allow changes"
                            } else {
                                "Never change this rule"
                            },
                            move |s, _, cx| {
                                s.execute(
                                    Command::SetDecision {
                                        topic: decision.topic.clone(),
                                        value: decision.value.clone(),
                                        scope: decision.scope.clone(),
                                        protected: !decision.protected,
                                    },
                                    cx,
                                )
                            },
                            cx,
                        ))
                        .child(
                            crate::ui::ghost_button(
                                format!("rule-remove-{id}"),
                                "Remove rule",
                                cx,
                            )
                            .border_color(rgba(0x00000000))
                            .bg(rgba(0x00000000))
                            .text_color(crate::theme::tokens(cx).danger)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.execute(Command::RemoveDecision { decision_id: id }, cx)
                            })),
                        ),
                );
            content = content.child(crate::ui::card(record, cx));
        }
        content = content.child(
            div().flex().justify_start().child(self.button(
                "add-rule",
                "Add rule",
                |s, _, cx| s.edit_rule("decision", None, cx),
                cx,
            )),
        );
        content = content.child(
            div()
                .mt(px(crate::theme::SPACE_6))
                .child(crate::ui::section_label("Exceptions", cx)),
        );
        for exception in self.session.project().exceptions.clone() {
            let id = exception.id;
            content = content.child(crate::ui::card(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_1))
                    .child(crate::ui::h3(exception.rule.clone(), cx))
                    .child(div().child(exception.reason.clone()))
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_SM))
                            .text_color(muted)
                            .child(self.scope_name(&exception.scope)),
                    )
                    .child(
                        crate::ui::ghost_button(
                            format!("exception-remove-{id}"),
                            "Remove exception",
                            cx,
                        )
                        .border_color(rgba(0x00000000))
                        .bg(rgba(0x00000000))
                        .text_color(crate::theme::tokens(cx).danger)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.execute(Command::RemoveException { exception_id: id }, cx)
                        })),
                    ),
                cx,
            ));
        }
        content.child(
            div().flex().justify_start().child(self.button(
                "add-exception",
                "Add exception",
                |s, _, cx| s.edit_rule("exception", None, cx),
                cx,
            )),
        )
    }
    fn rule_editor(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let edit = &self.cache["rule-edit"];
        let exception = edit["kind"] == "exception";
        let decision = self
            .session
            .project()
            .decisions
            .iter()
            .find(|d| json!(d.id) == edit["id"])
            .cloned();
        let topic = decision
            .as_ref()
            .map(|d| d.topic.clone())
            .unwrap_or_default();
        let value = decision
            .as_ref()
            .map(|d| d.value.clone())
            .unwrap_or_default();
        let original_scope = decision
            .as_ref()
            .map(|d| d.scope.clone())
            .unwrap_or(Scope::Project);
        let scope = self
            .cache
            .get("rule-scope")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| serde_json::to_string(&original_scope).unwrap());
        let mut options = vec![crate::widgets::ChoiceOption {
            label: "Project".into(),
            value: serde_json::to_string(&Scope::Project).unwrap(),
        }];
        for page in &self.session.project().pages {
            options.push(crate::widgets::ChoiceOption {
                label: page.name.clone(),
                value: serde_json::to_string(&Scope::Page(page.id)).unwrap(),
            });
        }
        let mut seen = BTreeSet::new();
        for hit in &self.hits {
            if seen.insert(hit.element.id) {
                options.push(crate::widgets::ChoiceOption {
                    label: format!("Layer / {}", hit.element.label()),
                    value: serde_json::to_string(&Scope::Element(hit.element.id)).unwrap(),
                });
            }
        }
        let (state, fresh) =
            self.fields
                .labelled_choice("rule-input-scope", options, &scope, window, cx);
        if fresh {
            cx.subscribe_in(&state, window, |s, _, event, _, cx| {
                if let SelectEvent::Confirm(Some(value)) = event {
                    s.cache.insert("rule-scope".into(), json!(value));
                    cx.notify();
                }
            })
            .detach();
        }
        content = content.child(self.button(
            "rule-back",
            "Back to rules",
            |s, _, cx| {
                s.cache.remove("rule-edit");
                cx.notify();
            },
            cx,
        ));
        if decision.is_some() {
            content = content
                .child(topic.clone())
                .child(self.scope_name(&original_scope));
        } else {
            content = content
                .child(self.fields.surface_input(
                    "rule-input-topic",
                    if exception { "Rule" } else { "Topic" },
                    topic,
                    FieldMode::Single,
                    window,
                    cx,
                ))
                .child("Applies to")
                .child(Select::new(&state).w_full());
        }
        content = content.child(self.fields.surface_input(
            "rule-input-value",
            if exception { "Reason" } else { "Value" },
            value,
            FieldMode::Multiline,
            window,
            cx,
        ));
        let existing_topic = decision.as_ref().map(|d| d.topic.clone());
        let protected = self
            .cache
            .get("rule-protected")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| decision.as_ref().is_some_and(|d| d.protected));
        if !exception {
            content = content.child(self.button(
                "rule-input-protected",
                if protected {
                    "✓ Protected"
                } else {
                    "Protect this rule"
                },
                move |s, _, cx| {
                    s.cache.insert("rule-protected".into(), json!(!protected));
                    cx.notify();
                },
                cx,
            ));
        }
        content.child(self.button(
            "rule-save",
            "Save",
            move |s, _, cx| {
                let topic = existing_topic
                    .clone()
                    .unwrap_or_else(|| s.fields.value("rule-input-topic", cx));
                let value = s.fields.value("rule-input-value", cx);
                let scope = s
                    .cache
                    .get("rule-scope")
                    .and_then(Value::as_str)
                    .and_then(|v| serde_json::from_str(v).ok())
                    .unwrap_or_else(|| original_scope.clone());
                if exception {
                    s.execute(
                        Command::AddException {
                            rule: topic,
                            reason: value,
                            scope,
                        },
                        cx,
                    );
                } else {
                    s.execute(
                        Command::SetDecision {
                            topic,
                            value,
                            scope,
                            protected,
                        },
                        cx,
                    );
                }
            },
            cx,
        ))
    }
}
