use super::*;
use crate::widgets::ChoiceOption;
use desegnos_core::Scope;
use gpui_component::{
    button::Button,
    input::{Input, InputEvent},
    select::{Select, SelectEvent},
};

impl AppView {
    pub(super) fn history_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let history = self
            .cache
            .get("get_project_history")
            .cloned()
            .unwrap_or_default();
        if history.is_null() {
            return content.child("Save this project to start version history.");
        }
        content = content.child(div().font_weight(FontWeight::BOLD).child("Alternatives"));
        for branch in history["branches"].as_array().cloned().unwrap_or_default() {
            let name = branch["name"].as_str().unwrap_or_default().to_owned();
            let select = name.clone();
            let remove = name.clone();
            let mut row = div().flex().gap_2().items_center().child(self.button(
                &format!("branch-{name}"),
                &format!(
                    "{name}{}",
                    if branch["current"] == true {
                        " ✓"
                    } else {
                        ""
                    }
                ),
                move |s, _, cx| s.invoke("switch_alternative", json!({"branch":select}), cx),
                cx,
            ));
            if branch["primary"] != true && branch["current"] != true {
                row = row.child(self.button(
                    &format!("delete-branch-{name}"),
                    "Delete",
                    move |s, _, cx| {
                        s.modal = Some(Modal::Confirm {
                            title: format!("Delete alternative {remove}?"),
                            command: "delete_alternative".into(),
                            args: json!({"name":remove}),
                        });
                        cx.notify();
                    },
                    cx,
                ));
            }
            content = content.child(row);
        }
        content = content
            .child(self.fields.input(
                "alternative-name",
                "Alternative name",
                "",
                FieldMode::Single,
                window,
                cx,
            ))
            .child(self.button(
                "create-alternative",
                "Create alternative",
                |s, _, cx| {
                    let name = s.fields.value("alternative-name", cx);
                    s.invoke("create_alternative", json!({"name":name}), cx);
                },
                cx,
            ));
        let from = history["branch"].clone();
        content = content
            .child(self.button(
                "rename-alternative",
                "Rename current alternative",
                move |s, _, cx| {
                    let to = s.fields.value("alternative-name", cx);
                    s.invoke("rename_alternative", json!({"from":from,"to":to}), cx);
                },
                cx,
            ))
            .child(
                div()
                    .mt_3()
                    .font_weight(FontWeight::BOLD)
                    .child("Saved versions"),
            );
        for version in history["versions"].as_array().cloned().unwrap_or_default() {
            let id = version["id"].clone();
            let mut row = div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().child(format!(
                    "{}{}",
                    version["label"].as_str().unwrap_or("Saved version"),
                    if version["head"] == true {
                        " · Current"
                    } else {
                        ""
                    }
                )));
            if version["head"] != true {
                row = row.child(self.button(
                    &format!("restore-{id}"),
                    "Restore",
                    move |s, _, cx| {
                        s.modal = Some(Modal::Confirm {
                            title: "Restore this version? Your current work is saved first.".into(),
                            command: "restore_version".into(),
                            args: json!({"version":id}),
                        });
                        cx.notify();
                    },
                    cx,
                ));
            }
            content = content.child(row);
        }
        content.child(self.button(
            "compact-history",
            "Compact old history",
            |s, _, cx| {
                s.modal = Some(Modal::Confirm {
                    title: "Compact old history? Recent versions and alternatives are kept.".into(),
                    command: "compact_history".into(),
                    args: json!({}),
                });
                cx.notify();
            },
            cx,
        ))
    }

    pub(super) fn settings_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let location = self
            .cache
            .get("get_project_location")
            .cloned()
            .unwrap_or_default();
        let show = self
            .cache
            .get("get_app_settings")
            .is_none_or(|v| v["showStartPage"] != false);
        content = content
            .child(div().font_weight(FontWeight::BOLD).child("Projects"))
            .child(
                location["path"]
                    .as_str()
                    .unwrap_or("Loading project location…")
                    .to_owned(),
            )
            .child(self.button(
                "pick-project-location",
                "Choose projects folder…",
                |s, _, cx| s.invoke("pick_project_location", json!({}), cx),
                cx,
            ))
            .child(self.button(
                "reset-project-location",
                "Use default folder",
                move |s, _, cx| s.invoke("set_project_location", json!({"path":null}), cx),
                cx,
            ))
            .child(self.button(
                "show-start-page",
                if show {
                    "✓ Show start page at launch"
                } else {
                    "Show start page at launch"
                },
                move |s, _, cx| s.invoke("set_show_start_page", json!({"value":!show}), cx),
                cx,
            ));
        content = content.child(
            div()
                .mt_3()
                .font_weight(FontWeight::BOLD)
                .child("Appearance"),
        );
        let theme = self
            .cache
            .get("get_app_settings")
            .and_then(|v| v["editorTheme"].as_str())
            .unwrap_or("system");
        for (value, label) in [("system", "System"), ("light", "Light"), ("dark", "Dark")] {
            let label = if theme == value {
                format!("✓ {label}")
            } else {
                label.into()
            };
            content = content.child(self.button(
                &format!("theme-{value}"),
                &label,
                move |s, _, cx| s.invoke("set_editor_theme", json!({"value":value}), cx),
                cx,
            ));
        }
        let _ = window;
        let crash = self
            .cache
            .get("pending_crash_report")
            .cloned()
            .unwrap_or_default();
        if !crash.is_null() {
            content = content
                .child(
                    div()
                        .mt_3()
                        .font_weight(FontWeight::BOLD)
                        .child("Previous crash"),
                )
                .child(
                    crash["summary"]
                        .as_str()
                        .unwrap_or("A previous session closed unexpectedly.")
                        .to_owned(),
                )
                .child(crash["body"].as_str().unwrap_or_default().to_owned())
                .child(self.button(
                    "report-crash",
                    "Review report on GitHub",
                    |s, _, cx| s.invoke("open_crash_report", json!({}), cx),
                    cx,
                ))
                .child(self.button(
                    "dismiss-crash",
                    "Dismiss report",
                    |s, _, cx| s.invoke("dismiss_crash_report", json!({}), cx),
                    cx,
                ));
        }
        content
    }

    /// The inline export panel: which boundaries ship, as what, and where.
    pub(super) fn export_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let project = self.session.project().clone();
        let job = self.cache.get("export").cloned().unwrap_or_default();
        let status = job["status"].as_str().unwrap_or_default();
        let prepared = status == "prepared";
        let sending = status == "sending";
        let preview_busy = self
            .pending
            .iter()
            .any(|p| p.command == "prepare_export" && p.args["preview"] == true);
        let exporting = sending
            || self.pending.iter().any(|p| {
                matches!(p.command.as_str(), "prepare_export" | "start_export")
                    && p.args["preview"] != true
            });
        let destination = self
            .cache
            .get("export-path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let mut rows = div().flex().flex_col().gap_1();
        for page in &project.pages {
            let page_id = page.id;
            let included = page.included;
            let output = page.output;
            let size = page.sizes.first().map(|size| size.id);
            let name = page.name.clone();
            let (state, fresh) = self.fields.labelled_choice(
                &format!("export-output-{page_id}"),
                vec![
                    ChoiceOption {
                        label: "HTML".into(),
                        value: "webpage".into(),
                    },
                    ChoiceOption {
                        label: "PDF".into(),
                        value: "slide".into(),
                    },
                    ChoiceOption {
                        label: "PNG".into(),
                        value: "image".into(),
                    },
                ],
                output_value(output),
                window,
                cx,
            );
            if fresh {
                cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                    if let SelectEvent::Confirm(Some(value)) = event {
                        s.execute(
                            Command::SetPageOutput {
                                page_id,
                                output: output_from(value),
                            },
                            cx,
                        );
                    }
                })
                .detach();
            }
            let mut row = div()
                .flex()
                .items_center()
                .gap_2()
                .child(self.check_box(
                    &format!("export-include-{page_id}"),
                    included,
                    exporting,
                    move |s, _, cx| {
                        s.invoke(
                            "__page",
                            json!({"pageId":page_id,"values":{"included":!included}}),
                            cx,
                        );
                    },
                    cx,
                ))
                .child(div().flex_1().min_w(px(0.)).child(self.panel_button(
                    &format!("export-name-{page_id}"),
                    &name,
                    false,
                    false,
                    move |s, _, cx| {
                        if let Some(size) = size {
                            s.boundary = Some((page_id, size));
                        }
                        s.selected = None;
                        cx.notify();
                    },
                    cx,
                )))
                .child(
                    div()
                        .w(px(84.))
                        .child(Select::new(&state).w_full().disabled(exporting)),
                );
            if output == desegnos_core::OutputType::Webpage
                && let Some(size) = size
            {
                row = row.child(self.panel_button(
                    &format!("export-preview-{page_id}"),
                    "Preview",
                    false,
                    exporting,
                    move |s, window, cx| {
                        s.boundary = Some((page_id, size));
                        s.selected = None;
                        s.additional.clear();
                        s.selected_items.clear();
                        s.preview(window, cx);
                    },
                    cx,
                ));
            }
            rows = rows.child(row);
        }
        content = content.child(rows);
        let _ = self.fields.input(
            "export-folder",
            "Folder",
            destination.clone(),
            FieldMode::Single,
            window,
            cx,
        );
        let folder = self.fields.state(
            "export-folder",
            destination.clone(),
            FieldMode::Single,
            window,
            cx,
        );
        if !self.cache.contains_key("export-folder-watch") {
            self.cache.insert("export-folder-watch".into(), json!(true));
            cx.subscribe_in(&folder, window, |s, _, event, _, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter { secondary: false } | InputEvent::Blur
                ) {
                    s.commit_export_folder(cx);
                }
            })
            .detach();
        }
        content = content
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(11.))
                            .text_color(chrome_color(0x666666, cx))
                            .child("Folder")
                            .child(if destination.is_empty() {
                                "Choose a folder"
                            } else {
                                ""
                            }),
                    )
                    .child(Input::new(&folder).w_full()),
            )
            .child(self.panel_button(
                "export-pick-folder",
                "Choose folder…",
                false,
                exporting,
                |s, _, cx| s.invoke("pick_export_destination", json!({}), cx),
                cx,
            ));
        if !job.is_null() {
            let writing = prepared && sending && !preview_busy;
            let mut headline = div().flex().items_center().gap_1().child(
                div().font_weight(FontWeight::BOLD).child(if writing {
                    "Writing behaviour…".to_owned()
                } else {
                    export_status_label(status).to_owned()
                }),
            );
            let estimate = job["estimateUsd"].as_f64().unwrap_or(0.);
            if prepared && estimate > 0. {
                headline = headline.child(format!("· {} estimate", money(estimate)));
            }
            let mut card = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .border_1()
                .border_color(chrome_color(0xe6e6e6, cx))
                .rounded_sm()
                .child(headline);
            if !writing {
                card = card.child(
                    div()
                        .text_color(chrome_color(0x666666, cx))
                        .child(job["message"].as_str().unwrap_or_default().to_owned()),
                );
            }
            if job["kind"] == "code" {
                let pages = job["pages"].as_array().map_or(0, Vec::len);
                let sizes = job["sizeCount"].as_u64().unwrap_or(0);
                let pointers = job["pointerCount"].as_u64().unwrap_or(0);
                let reused = job["reusedBehaviourCount"].as_u64().unwrap_or(0);
                let mut line = format!(
                    "Export {} · {} · {}",
                    counted(pages as u64, "boundary", "boundaries"),
                    counted(sizes, "size", "sizes"),
                    counted(pointers, "behaviour", "behaviours")
                );
                if reused > 0 {
                    line.push_str(&format!(
                        " · {} reused",
                        counted(reused, "behaviour", "behaviours")
                    ));
                }
                card = card.child(div().text_color(chrome_color(0x666666, cx)).child(line));
            }
            if let Some(summary) = job["summary"].as_str().filter(|text| !text.is_empty()) {
                card = card
                    .child(div().font_weight(FontWeight::BOLD).child("AI notes"))
                    .child(
                        div()
                            .text_color(chrome_color(0x666666, cx))
                            .child(summary.to_owned()),
                    );
            }
            if job["usage"].is_object() {
                let input = job["usage"]["inputTokens"].as_u64().unwrap_or(0);
                let output = job["usage"]["outputTokens"].as_u64().unwrap_or(0);
                let attempts = job["attempts"].as_array().map_or(0, Vec::len);
                let mut line =
                    format!("{} in · {} out tokens", thousands(input), thousands(output));
                if attempts > 1 {
                    line.push_str(&format!(" · {attempts} attempts"));
                }
                card = card.child(div().text_color(chrome_color(0x666666, cx)).child(line));
            }
            let pages = job["pages"].as_array().cloned().unwrap_or_default();
            if !pages.is_empty() {
                let mut files = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().font_weight(FontWeight::BOLD).child("Files"));
                for page in pages {
                    let name = page["name"].as_str().unwrap_or("Boundary");
                    let file = page["file"]
                        .as_str()
                        .filter(|file| !file.is_empty())
                        .unwrap_or_else(|| page["output"].as_str().unwrap_or_default());
                    files = files.child(
                        div()
                            .text_color(chrome_color(0x666666, cx))
                            .child(format!("{name} → {file}")),
                    );
                }
                card = card.child(files);
            }
            for warning in job["warnings"].as_array().cloned().unwrap_or_default() {
                if let Some(text) = warning.as_str() {
                    card = card.child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(0x9a6b00))
                            .child(text.to_owned()),
                    );
                }
            }
            if job["result"].is_object() {
                let path = job["result"]["path"].clone();
                card = card.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(self.panel_button(
                            "open-export-folder",
                            "Open folder",
                            false,
                            false,
                            move |s, _, cx| {
                                s.invoke(
                                    "open_export_folder",
                                    json!({"projectId":s.session.project().id,"path":path}),
                                    cx,
                                )
                            },
                            cx,
                        ))
                        .child(self.panel_button(
                            "export-in-browser",
                            "Open in browser",
                            false,
                            exporting,
                            |s, _, cx| {
                                s.invoke(
                                    "open_in_browser",
                                    json!({"projectId":s.session.project().id}),
                                    cx,
                                );
                            },
                            cx,
                        )),
                );
            }
            content = content.child(card);
        }
        let included_any = project.pages.iter().any(|page| page.included);
        let mut actions = div().flex().flex_wrap().gap_2();
        if !sending {
            let label = if prepared {
                "Start a new export"
            } else {
                "Export"
            };
            actions = actions.child(self.panel_button(
                "export-start",
                label,
                !prepared,
                exporting || destination.is_empty() || !included_any,
                |s, _, cx| {
                    s.cache.remove("export");
                    s.modal = None;
                    if s.cache
                        .get("export-path")
                        .and_then(Value::as_str)
                        .is_none_or(str::is_empty)
                    {
                        s.invoke("pick_export_destination", json!({}), cx);
                    } else {
                        s.prepare_export(cx);
                    }
                },
                cx,
            ));
        }
        if prepared {
            actions = actions.child(self.panel_button(
                "export-send",
                if sending {
                    "Sending…"
                } else if job["kind"] == "comment" {
                    "Send to rewrite the comment"
                } else {
                    "Generate behaviour"
                },
                true,
                exporting,
                |s, _, cx| s.send_export(cx),
                cx,
            ));
        }
        if prepared || sending {
            actions = actions.child(self.panel_button(
                "export-cancel",
                "Cancel",
                false,
                false,
                |s, _, cx| s.cancel_export(cx),
                cx,
            ));
        }
        if matches!(status, "failed" | "cancelled" | "stale") {
            let settings =
                needs_ai_settings(job["providerError"]["kind"].as_str().unwrap_or_default());
            actions = actions.child(self.panel_button(
                "export-retry",
                if settings { "AI settings" } else { "Try again" },
                false,
                exporting,
                move |s, _, cx| {
                    if settings {
                        s.show_panel("ai", cx);
                    } else {
                        s.send_export(cx);
                    }
                },
                cx,
            ));
        }
        content.child(actions)
    }

    fn commit_export_folder(&mut self, cx: &mut Context<Self>) {
        let typed = self.fields.value("export-folder", cx);
        let value = typed.trim();
        let current = self
            .cache
            .get("export-path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if value.is_empty() || value == current {
            return;
        }
        if !is_folder_path(value) {
            self.error = Some("Enter the full path of the folder.".into());
            cx.notify();
            return;
        }
        let trimmed = value.trim_end_matches(['/', '\\']);
        self.cache.insert(
            "export-path".into(),
            json!(if trimmed.is_empty() { value } else { trimmed }),
        );
        cx.notify();
    }

    fn send_export(&mut self, cx: &mut Context<Self>) {
        let job = self.cache.get("export").cloned().unwrap_or_default();
        let Some(id) = job["jobId"].as_str() else {
            return;
        };
        let id = id.to_owned();
        self.invoke("start_export", json!({"jobId":id}), cx);
    }

    fn cancel_export(&mut self, cx: &mut Context<Self>) {
        let job = self.cache.get("export").cloned().unwrap_or_default();
        let Some(id) = job["jobId"].as_str() else {
            return;
        };
        let id = id.to_owned();
        self.invoke("cancel_export", json!({"jobId":id}), cx);
    }

    /// The project brief: overview, editable brief, rules and exceptions.
    pub(super) fn project_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let tab = self
            .cache
            .get("brief-tab")
            .and_then(Value::as_str)
            .unwrap_or("overview")
            .to_owned();
        let mut nav = div()
            .flex()
            .gap_1()
            .border_b_1()
            .border_color(chrome_color(0xe6e6e6, cx));
        for (id, label) in [
            ("overview", "Overview"),
            ("brief", "Brief"),
            ("decisions", "Rules"),
            ("exceptions", "Exceptions"),
        ] {
            let selected = tab == id;
            nav = nav.child(
                div()
                    .id(SharedString::from(format!("brief-tab-{id}")))
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .border_b_2()
                    .border_color(if selected {
                        rgb(0x0d99ff)
                    } else {
                        rgba(0x00000000)
                    })
                    .text_color(if selected {
                        chrome_color(0x1e1e1e, cx)
                    } else {
                        chrome_color(0x666666, cx)
                    })
                    .child(label)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.cache.insert("brief-tab".into(), json!(id));
                        cx.notify();
                    })),
            );
        }
        content = content.child(nav);
        let project = self.session.project().clone();
        let muted = chrome_color(0x666666, cx);
        match tab.as_str() {
            "brief" => {
                let brief = project.brief.clone();
                content = content
                    .child(self.brief_field(
                        "brief-purpose",
                        "Purpose",
                        brief.purpose,
                        true,
                        window,
                        cx,
                    ))
                    .child(self.brief_field(
                        "brief-audience",
                        "Audience",
                        brief.audience,
                        true,
                        window,
                        cx,
                    ))
                    .child(self.brief_field(
                        "brief-brand",
                        "Brand name",
                        brief.brand_name,
                        false,
                        window,
                        cx,
                    ))
                    .child(self.brief_field(
                        "brief-tone",
                        "Voice and tone",
                        brief.tone,
                        true,
                        window,
                        cx,
                    ));
            }
            "decisions" => {
                let editing = self
                    .cache
                    .get("brief-rule-edit")
                    .cloned()
                    .unwrap_or_default();
                let mut list = div().flex().flex_col().gap_3();
                if project.decisions.is_empty() {
                    list = list.child(div().text_color(muted).child("No rules yet."));
                }
                for decision in &project.decisions {
                    let id = decision.id;
                    let is_editing = editing
                        .as_str()
                        .is_some_and(|value| value == id.to_string());
                    let mut record = div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .font_weight(FontWeight::BOLD)
                                        .child(decision.topic.clone()),
                                )
                                .child(if decision.protected {
                                    div()
                                        .px_1()
                                        .rounded_sm()
                                        .bg(chrome_color(0xe6e6e6, cx))
                                        .text_size(px(10.))
                                        .child("Fixed")
                                } else {
                                    div()
                                }),
                        )
                        .child(div().child(decision.value.clone()))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(muted)
                                .child(scope_label(&project, &decision.scope)),
                        );
                    if !is_editing {
                        record = record.child(self.panel_button(
                            &format!("brief-rule-edit-{id}"),
                            "Edit rule",
                            false,
                            false,
                            move |s, _, cx| s.edit_brief_rule(id, cx),
                            cx,
                        ));
                    }
                    record = record.child(self.panel_button(
                        &format!("brief-rule-remove-{id}"),
                        "Remove rule",
                        false,
                        false,
                        move |s, _, cx| {
                            if s.cache.get("brief-rule-edit") == Some(&json!(id.to_string())) {
                                s.discard_brief_rule(cx);
                            }
                            s.execute(Command::RemoveDecision { decision_id: id }, cx);
                        },
                        cx,
                    ));
                    list = list.child(record);
                }
                content = content.child(list).child(self.brief_rule_form(window, cx));
            }
            "exceptions" => {
                let mut list = div().flex().flex_col().gap_3();
                if project.exceptions.is_empty() {
                    list = list.child(div().text_color(muted).child("No exceptions yet."));
                }
                for exception in &project.exceptions {
                    let id = exception.id;
                    list = list.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .child(exception.rule.clone()),
                            )
                            .child(div().child(exception.reason.clone()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child(scope_label(&project, &exception.scope)),
                            )
                            .child(self.panel_button(
                                &format!("brief-exception-remove-{id}"),
                                "Remove exception",
                                false,
                                false,
                                move |s, _, cx| {
                                    s.execute(Command::RemoveException { exception_id: id }, cx)
                                },
                                cx,
                            )),
                    );
                }
                content = content
                    .child(list)
                    .child(self.fields.input(
                        "brief-exception-rule",
                        "Which rule?",
                        "",
                        FieldMode::Single,
                        window,
                        cx,
                    ))
                    .child(self.fields.input(
                        "brief-exception-reason",
                        "Why make an exception?",
                        "",
                        FieldMode::Multiline,
                        window,
                        cx,
                    ));
                content = content.child(self.scope_field(
                    "brief-exception-scope",
                    Scope::Project,
                    false,
                    window,
                    cx,
                ));
                content = content.child(self.panel_button(
                    "brief-exception-add",
                    "Add exception",
                    true,
                    false,
                    |s, _, cx| {
                        let rule = s.fields.value("brief-exception-rule", cx);
                        let reason = s.fields.value("brief-exception-reason", cx);
                        if rule.trim().is_empty() || reason.trim().is_empty() {
                            return;
                        }
                        let scope = s
                            .cache
                            .get("brief-exception-scope-value")
                            .cloned()
                            .and_then(|value| serde_json::from_value::<Scope>(value).ok())
                            .unwrap_or(Scope::Project);
                        s.fields.reset("brief-exception-rule");
                        s.fields.reset("brief-exception-reason");
                        s.execute(
                            Command::AddException {
                                rule: rule.trim().into(),
                                reason: reason.trim().into(),
                                scope,
                            },
                            cx,
                        );
                    },
                    cx,
                ));
            }
            _ => {
                let brief = [
                    ("Purpose", project.brief.purpose.clone()),
                    ("Audience", project.brief.audience.clone()),
                    ("Brand name", project.brief.brand_name.clone()),
                    ("Voice and tone", project.brief.tone.clone()),
                ]
                .into_iter()
                .filter(|(_, value)| !value.trim().is_empty())
                .collect::<Vec<_>>();
                let mut overview = div().flex().flex_col().gap_4();
                if !brief.is_empty() {
                    let mut summary = div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().font_weight(FontWeight::BOLD).child("Project brief"));
                    for (label, value) in brief {
                        summary = summary.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_size(px(11.)).text_color(muted).child(label))
                                .child(div().child(value)),
                        );
                    }
                    overview = overview.child(summary);
                }
                if let Some(identity) = &project.imported_identity {
                    overview = overview.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().font_weight(FontWeight::BOLD).child("Imported brand"))
                            .child(div().child(identity.summary.clone()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(muted)
                                    .child(format!("From {}", identity.source_name)),
                            ),
                    );
                }
                if project.latest_generation.is_some() {
                    overview = overview.child(self.panel_button(
                        "review-latest-generation",
                        "Latest generation · AI conversation ›",
                        false,
                        false,
                        |s, _, cx| s.show_panel("generation", cx),
                        cx,
                    ));
                }
                if project.latest_generation.is_none()
                    && project.imported_identity.is_none()
                    && project.brief.purpose.trim().is_empty()
                    && project.brief.audience.trim().is_empty()
                    && project.brief.brand_name.trim().is_empty()
                    && project.brief.tone.trim().is_empty()
                {
                    overview = overview.child(div().text_color(muted).child("No brief yet."));
                }
                content = content.child(overview);
            }
        }
        content
    }

    fn brief_field(
        &mut self,
        key: &str,
        label: &str,
        value: String,
        multiline: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mode = if multiline {
            FieldMode::Multiline
        } else {
            FieldMode::Single
        };
        let field = self.fields.input(key, label, value, mode, window, cx);
        let flag = format!("{key}-watch");
        if !self.cache.contains_key(&flag) {
            self.cache.insert(flag, json!(true));
            let state = self.fields.state(key, "", FieldMode::Single, window, cx);
            cx.subscribe_in(&state, window, |s, _, event, _, cx| {
                if matches!(event, InputEvent::Blur) {
                    s.commit_brief(cx);
                }
            })
            .detach();
        }
        field
    }

    fn commit_brief(&mut self, cx: &mut Context<Self>) {
        let brief = desegnos_core::Brief {
            purpose: self.fields.value("brief-purpose", cx),
            audience: self.fields.value("brief-audience", cx),
            brand_name: self.fields.value("brief-brand", cx),
            tone: self.fields.value("brief-tone", cx),
        };
        let saved = &self.session.project().brief;
        if saved == &brief {
            return;
        }
        self.execute(Command::SetBrief { brief }, cx);
    }

    fn scope_choices(&self) -> Vec<ChoiceOption> {
        let project = self.session.project();
        let mut items = vec![ChoiceOption {
            label: "Whole project".into(),
            value: "project".into(),
        }];
        for page in &project.pages {
            items.push(ChoiceOption {
                label: format!("Boundary: {}", page.name),
                value: format!("page:{}", page.id),
            });
            for element in &page.elements {
                items.push(ChoiceOption {
                    label: format!("{} · {}", page.name, element.label()),
                    value: format!("element:{}", element.id),
                });
            }
        }
        items
    }

    fn scope_field(
        &mut self,
        key: &str,
        scope: Scope,
        disabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let cache_key = format!("{key}-value");
        self.cache.entry(cache_key).or_insert_with(|| json!(scope));
        let (state, fresh) = self.fields.labelled_choice(
            key,
            self.scope_choices(),
            &encode_scope(&scope),
            window,
            cx,
        );
        if fresh {
            let cache_key = format!("{key}-value");
            cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                if let SelectEvent::Confirm(Some(value)) = event
                    && let Some(scope) = decode_scope(value.clone())
                {
                    s.cache.insert(cache_key.clone(), json!(scope));
                    cx.notify();
                }
            })
            .detach();
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(chrome_color(0x666666, cx))
                    .child("Applies to"),
            )
            .child(Select::new(&state).w_full().disabled(disabled))
    }

    fn edit_brief_rule(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(decision) = self
            .session
            .project()
            .decisions
            .iter()
            .find(|decision| decision.id == id)
            .cloned()
        else {
            return;
        };
        self.fields.reset_prefix("brief-rule-");
        self.cache
            .insert("brief-rule-edit".into(), json!(id.to_string()));
        self.cache
            .insert("brief-rule-scope-value".into(), json!(decision.scope));
        self.cache
            .insert("brief-rule-protected".into(), json!(decision.protected));
        cx.notify();
    }

    fn discard_brief_rule(&mut self, cx: &mut Context<Self>) {
        self.fields.reset_prefix("brief-rule-");
        self.cache.remove("brief-rule-edit");
        self.cache.remove("brief-rule-scope-value");
        self.cache.remove("brief-rule-protected");
        cx.notify();
    }

    fn brief_rule_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let editing = self
            .cache
            .get("brief-rule-edit")
            .cloned()
            .unwrap_or_default();
        let decision = editing.as_str().and_then(|id| {
            self.session
                .project()
                .decisions
                .iter()
                .find(|decision| decision.id.to_string() == id)
                .cloned()
        });
        let scope = decision
            .as_ref()
            .map(|decision| decision.scope.clone())
            .unwrap_or(Scope::Project);
        let protected = self
            .cache
            .get("brief-rule-protected")
            .and_then(Value::as_bool)
            .or_else(|| decision.as_ref().map(|decision| decision.protected))
            .unwrap_or(false);
        let mut form = div().flex().flex_col().gap_2().mt_3().child(
            div()
                .font_weight(FontWeight::BOLD)
                .child(if decision.is_some() {
                    "Edit rule"
                } else {
                    "Add a rule"
                }),
        );
        // A rule is identified by its topic, so an edited rule keeps its own.
        form = match &decision {
            Some(decision) => form
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(chrome_color(0x666666, cx))
                        .child("Topic"),
                )
                .child(div().child(decision.topic.clone())),
            None => form.child(self.fields.input(
                "brief-rule-topic",
                "Topic",
                "",
                FieldMode::Single,
                window,
                cx,
            )),
        };
        form = form
            .child(
                self.fields.input(
                    "brief-rule-value",
                    "Rule",
                    decision
                        .as_ref()
                        .map(|decision| decision.value.clone())
                        .unwrap_or_default(),
                    FieldMode::Multiline,
                    window,
                    cx,
                ),
            )
            .child(self.scope_field("brief-rule-scope", scope, decision.is_some(), window, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(self.check_box(
                        "brief-rule-protected",
                        protected,
                        false,
                        move |s, _, cx| {
                            s.cache
                                .insert("brief-rule-protected".into(), json!(!protected));
                            cx.notify();
                        },
                        cx,
                    ))
                    .child("Never change this rule"),
            );
        let has_draft = decision.is_some();
        let editing_id = editing.clone();
        form = form.child(
            div()
                .flex()
                .gap_2()
                .child(self.panel_button(
                    "brief-rule-discard",
                    "Discard draft",
                    false,
                    !has_draft,
                    |s, _, cx| s.discard_brief_rule(cx),
                    cx,
                ))
                .child(self.panel_button(
                    "brief-rule-save",
                    if has_draft { "Save rule" } else { "Add rule" },
                    true,
                    false,
                    move |s, _, cx| {
                        let topic = editing_id
                            .as_str()
                            .and_then(|id| {
                                s.session
                                    .project()
                                    .decisions
                                    .iter()
                                    .find(|decision| decision.id.to_string() == id)
                                    .map(|decision| decision.topic.clone())
                            })
                            .unwrap_or_else(|| s.fields.value("brief-rule-topic", cx));
                        let value = s.fields.value("brief-rule-value", cx);
                        if topic.trim().is_empty() || value.trim().is_empty() {
                            return;
                        }
                        let scope = s
                            .cache
                            .get("brief-rule-scope-value")
                            .cloned()
                            .and_then(|value| serde_json::from_value::<Scope>(value).ok())
                            .unwrap_or(Scope::Project);
                        let protected = s
                            .cache
                            .get("brief-rule-protected")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        s.execute(
                            Command::SetDecision {
                                topic: topic.trim().into(),
                                value: value.trim().into(),
                                scope,
                                protected,
                            },
                            cx,
                        );
                        s.discard_brief_rule(cx);
                    },
                    cx,
                )),
        );
        form
    }

    /// A small native checkbox; a disabled box ignores clicks.
    pub(super) fn check_box(
        &self,
        id: &str,
        checked: bool,
        disabled: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let mut box_ = div()
            .id(SharedString::from(id.to_owned()))
            .w(px(14.))
            .h(px(14.))
            .flex_shrink_0()
            .rounded_sm()
            .border_1()
            .border_color(if checked {
                rgb(0x0d99ff)
            } else {
                chrome_color(0x999999, cx)
            })
            .bg(if checked {
                rgb(0x0d99ff)
            } else {
                chrome_color(0xffffff, cx)
            })
            .text_color(rgb(0xffffff))
            .text_size(px(10.))
            .flex()
            .items_center()
            .justify_center()
            .child(if checked { "✓" } else { "" });
        if !disabled {
            box_ = box_
                .cursor_pointer()
                .on_click(cx.listener(move |s, _, window, cx| action(s, window, cx)));
        }
        box_
    }

    /// A dock button that can read as the panel's main action.
    pub(super) fn panel_button(
        &self,
        id: &str,
        label: &str,
        primary: bool,
        disabled: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Button {
        let button = Button::new(SharedString::from(id.to_owned()))
            .label(label.to_owned())
            .small()
            .disabled(disabled);
        let button = if primary {
            button.primary()
        } else {
            button.ghost()
        };
        button.on_click(cx.listener(move |s, _, window, cx| action(s, window, cx)))
    }
}

fn export_status_label(status: &str) -> &'static str {
    match status {
        "prepared" => "Ready",
        "sending" => "Exporting…",
        "ready" => "Exported",
        "failed" => "Could not export",
        "cancelled" => "Cancelled",
        "stale" => "Out of date",
        _ => "Export",
    }
}

fn output_value(output: desegnos_core::OutputType) -> &'static str {
    match output {
        desegnos_core::OutputType::Webpage => "webpage",
        desegnos_core::OutputType::Slide => "slide",
        desegnos_core::OutputType::Image => "image",
    }
}

fn output_from(value: &str) -> desegnos_core::OutputType {
    match value {
        "slide" => desegnos_core::OutputType::Slide,
        "image" => desegnos_core::OutputType::Image,
        _ => desegnos_core::OutputType::Webpage,
    }
}

fn encode_scope(scope: &Scope) -> String {
    match scope {
        Scope::Project => "project".into(),
        Scope::Page(id) => format!("page:{id}"),
        Scope::Element(id) => format!("element:{id}"),
    }
}

fn decode_scope(value: String) -> Option<Scope> {
    if value == "project" {
        return Some(Scope::Project);
    }
    let (kind, id) = value.split_once(':')?;
    let id = Uuid::parse_str(id).ok()?;
    match kind {
        "page" => Some(Scope::Page(id)),
        "element" => Some(Scope::Element(id)),
        _ => None,
    }
}

fn scope_label(project: &Project, scope: &Scope) -> String {
    match scope {
        Scope::Project => "Whole project".into(),
        Scope::Page(id) => project
            .page(*id)
            .map(|page| page.name.clone())
            .unwrap_or_else(|_| "Missing boundary".into()),
        Scope::Element(id) => {
            for page in &project.pages {
                if let Some(element) = find_element(&page.elements, *id) {
                    return format!("{} · {}", page.name, element.label());
                }
            }
            "Missing layer".into()
        }
    }
}

pub(super) fn find_element(elements: &[Element], id: Uuid) -> Option<&Element> {
    for element in elements {
        if element.id == id {
            return Some(element);
        }
        if let Some(found) = find_element(&element.children, id) {
            return Some(found);
        }
    }
    None
}

/// Prices read like the editor's: two decimals, up to four when they carry more.
fn money(value: f64) -> String {
    let text = format!("{value:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let mut fraction = fraction.to_owned();
    while fraction.len() < 2 {
        fraction.push('0');
    }
    let (sign, digits) = match whole.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", whole),
    };
    let mut grouped = String::new();
    for (index, digit) in digits.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!(
        "{sign}${}.{fraction}",
        grouped.chars().rev().collect::<String>()
    )
}

pub(super) fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped.chars().rev().collect()
}

pub(super) fn counted(count: u64, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The export panel accepts an absolute folder, the same shape the native host writes to.
fn is_folder_path(value: &str) -> bool {
    let value = value.trim();
    if value.starts_with('/') || value.starts_with("\\\\") {
        return true;
    }
    let mut chars = value.chars();
    matches!((chars.next(), chars.next(), chars.next()), (Some(letter), Some(':'), Some('/' | '\\')) if letter.is_ascii_alphabetic())
}

fn needs_ai_settings(kind: &str) -> bool {
    matches!(
        kind,
        "authentication"
            | "invalidCredential"
            | "missingCredential"
            | "quota"
            | "modelUnavailable"
            | "invalidSettings"
            | "vaultUnavailable"
            | "spendingLimit"
            | "chatgptUsageLimit"
            | "chatgptPermission"
            | "chatgptInvalidUser"
    )
}

#[cfg(test)]
mod tests {
    use super::{
        counted, decode_scope, encode_scope, is_folder_path, money, needs_ai_settings, thousands,
    };
    use desegnos_core::Scope;
    use uuid::Uuid;

    #[test]
    fn money_keeps_two_to_four_decimals() {
        assert_eq!(money(0.), "$0.00");
        assert_eq!(money(1.5), "$1.50");
        assert_eq!(money(1234.5), "$1,234.50");
        assert_eq!(money(0.0123), "$0.0123");
        assert_eq!(money(0.1), "$0.10");
    }

    #[test]
    fn thousands_groups_digits() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(12345), "12,345");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    #[test]
    fn counts_read_naturally() {
        assert_eq!(counted(1, "boundary", "boundaries"), "1 boundary");
        assert_eq!(counted(0, "size", "sizes"), "0 sizes");
        assert_eq!(counted(3, "behaviour", "behaviours"), "3 behaviours");
    }

    #[test]
    fn folder_paths_must_be_absolute() {
        assert!(is_folder_path("/home/cheli/Documents"));
        assert!(is_folder_path("C:\\Users\\cheli"));
        assert!(is_folder_path("\\\\server\\share"));
        assert!(!is_folder_path("Documents/Desegnos"));
        assert!(!is_folder_path(""));
    }

    #[test]
    fn provider_problems_that_need_settings() {
        assert!(needs_ai_settings("missingCredential"));
        assert!(needs_ai_settings("quota"));
        assert!(!needs_ai_settings("incomplete"));
        assert!(!needs_ai_settings(""));
    }

    #[test]
    fn scopes_round_trip() {
        let id = Uuid::new_v4();
        assert_eq!(
            decode_scope(encode_scope(&Scope::Project)),
            Some(Scope::Project)
        );
        assert_eq!(
            decode_scope(encode_scope(&Scope::Page(id))),
            Some(Scope::Page(id))
        );
        assert_eq!(
            decode_scope(encode_scope(&Scope::Element(id))),
            Some(Scope::Element(id))
        );
        assert_eq!(decode_scope("elsewhere:1".into()), None);
    }
}
