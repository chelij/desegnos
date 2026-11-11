use super::*;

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

    pub(super) fn export_panel(
        &mut self,
        mut content: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let path = self
            .cache
            .get("export-path")
            .and_then(Value::as_str)
            .unwrap_or("Choose an export folder");
        content = content
            .child(path.to_owned())
            .child(self.button(
                "export-pick-folder",
                "Choose folder…",
                |s, _, cx| s.invoke("pick_export_destination", json!({}), cx),
                cx,
            ))
            .child(self.button(
                "prepare-export",
                "Export project",
                |s, _, cx| s.prepare_export(cx),
                cx,
            ));
        let job = self.cache.get("export").cloned().unwrap_or_default();
        if !job.is_null() {
            content = content.child(job["message"].as_str().unwrap_or_default().to_owned());
            for warning in job["warnings"].as_array().cloned().unwrap_or_default() {
                if let Some(text) = warning.as_str() {
                    content = content.child(text.to_owned());
                }
            }
            if job["status"] == "sending" {
                let id = job["jobId"].clone();
                content = content.child(self.button(
                    "cancel-export",
                    "Cancel export",
                    move |s, _, cx| s.invoke("cancel_export", json!({"jobId":id}), cx),
                    cx,
                ));
            }
            if job["status"] == "ready" {
                let id = job["projectId"].clone();
                content = content.child(self.button(
                    "verify-export",
                    "Check output",
                    move |s, _, cx| s.invoke("recheck_export", json!({"projectId":id}), cx),
                    cx,
                ));
                let path = job["result"]["path"].clone();
                if !path.is_null() {
                    content = content.child(self.button(
                        "open-export-folder",
                        "Open export folder",
                        move |s, _, cx| {
                            s.invoke(
                                "open_export_folder",
                                json!({"projectId":s.session.project().id,"path":path}),
                                cx,
                            )
                        },
                        cx,
                    ));
                }
            }
        }
        if self.session.project().last_export.is_some()
            && self
                .session
                .project()
                .pages
                .iter()
                .any(|p| p.output == desegnos_core::OutputType::Webpage)
        {
            content = content.child(self.button(
                "export-in-browser",
                "Open in browser",
                |s, _, cx| {
                    s.invoke(
                        "open_in_browser",
                        json!({"projectId":s.session.project().id}),
                        cx,
                    );
                },
                cx,
            ));
        }
        content
    }

    pub(super) fn project_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        content = content
            .child(self.fields.input(
                "project-name",
                "Project name",
                self.session.project().name.clone(),
                FieldMode::Single,
                window,
                cx,
            ))
            .child(self.button(
                "rename-project",
                "Rename project",
                |s, _, cx| {
                    let name = s.fields.value("project-name", cx);
                    s.execute(Command::RenameProject { name }, cx);
                },
                cx,
            ));
        content = content.child(self.button(
            "project-grid",
            "Grid…",
            |s, _, cx| s.show_panel("grid", cx),
            cx,
        ));
        for (mode, label) in [
            (desegnos_core::GenerationMode::Fuzzy, "Flexible generation"),
            (desegnos_core::GenerationMode::Strict, "Strict generation"),
        ] {
            let label = format!(
                "{}{label}",
                if self.session.project().generation_mode == mode {
                    "✓ "
                } else {
                    ""
                }
            );
            content = content.child(self.button(
                &format!("generation-mode-{mode:?}"),
                &label,
                move |s, _, cx| s.execute(Command::SetGenerationMode { mode }, cx),
                cx,
            ));
        }
        content = content.child(self.button(
            "project-rules",
            "Design rules…",
            |s, _, cx| s.show_panel("rules", cx),
            cx,
        ));
        let brief = self.session.project().brief.clone();
        for (key, label, value) in [
            ("brief-purpose", "Purpose", brief.purpose),
            ("brief-audience", "Audience", brief.audience),
            ("brief-brand", "Brand", brief.brand_name),
            ("brief-tone", "Tone", brief.tone),
        ] {
            content = content.child(self.fields.input(
                key,
                label,
                value,
                FieldMode::Multiline,
                window,
                cx,
            ));
        }
        content = content.child(self.button(
            "set-brief",
            "Save brief",
            |s, _, cx| {
                let brief = desegnos_core::Brief {
                    purpose: s.fields.value("brief-purpose", cx),
                    audience: s.fields.value("brief-audience", cx),
                    brand_name: s.fields.value("brief-brand", cx),
                    tone: s.fields.value("brief-tone", cx),
                };
                s.execute(Command::SetBrief { brief }, cx);
            },
            cx,
        ));
        content
    }
}
