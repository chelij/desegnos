use super::*;
use gpui_component::{
    input::{Input, InputEvent},
    select::{Select, SelectEvent},
};

/// How long ago a version was saved, in the words History has always used.
fn edited_ago(created_at: i64, now: i64) -> String {
    let elapsed = now - created_at;
    if elapsed < 0 {
        return "just now".into();
    }
    let minutes = elapsed / 60_000;
    if minutes < 1 {
        return "just now".into();
    }
    if minutes < 60 {
        return format!("{minutes} min ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours} hr ago");
    }
    let days = hours / 24;
    if days < 7 {
        return format!("{days} day{} ago", if days == 1 { "" } else { "s" });
    }
    chrono::DateTime::from_timestamp_millis(created_at)
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%b %-d")
                .to_string()
        })
        .unwrap_or_else(|| "just now".into())
}

impl AppView {
    pub(super) fn history_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        const HISTORY_COMMANDS: [&str; 7] = [
            "get_project_history",
            "restore_version",
            "switch_alternative",
            "create_alternative",
            "rename_alternative",
            "delete_alternative",
            "compact_history",
        ];
        let history = self
            .cache
            .get("get_project_history")
            .cloned()
            .unwrap_or(Value::Null);
        let busy = self
            .pending
            .iter()
            .any(|pending| HISTORY_COMMANDS.contains(&pending.command.as_str()))
            || self
                .native_queue
                .iter()
                .any(|(name, _, _)| HISTORY_COMMANDS.contains(&name.as_str()));
        let mode = self
            .cache
            .get("history-mode")
            .cloned()
            .unwrap_or_else(|| json!({"kind": "idle"}));
        let branches = history["branches"].as_array().cloned().unwrap_or_default();
        let current = history["branch"].as_str().unwrap_or_default().to_owned();
        let items = branches
            .iter()
            .map(|branch| {
                let name = branch["name"].as_str().unwrap_or_default().to_owned();
                let label = if branch["primary"] == true {
                    format!("{name} (main)")
                } else {
                    name.clone()
                };
                crate::widgets::ChoiceOption {
                    label,
                    value: name,
                }
            })
            .collect::<Vec<_>>();
        let (state, fresh) = self
            .fields
            .labelled_choice("history-branch", items, &current, window, cx);
        if fresh {
            let current = current.clone();
            cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                if let SelectEvent::Confirm(Some(branch)) = event
                    && *branch != current
                {
                    s.invoke("switch_alternative", json!({ "branch": branch }), cx);
                }
            })
            .detach();
        }
        content = content.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .child("Alternative")
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Select::new(&state).w_full()),
                ),
        );
        if !self.fields.contains("history-name") {
            let input = self.fields.state(
                "history-name",
                "",
                FieldMode::Single,
                window,
                cx,
            );
            input.update(cx, |input, cx| {
                input.set_placeholder("Alternative name", window, cx)
            });
            cx.subscribe_in(&input, window, |s, input, event, _, cx| {
                if !matches!(event, InputEvent::PressEnter { secondary: false }) {
                    return;
                }
                let name = input.read(cx).value().trim().to_owned();
                if name.is_empty() {
                    return;
                }
                let mode = s
                    .cache
                    .get("history-mode")
                    .cloned()
                    .unwrap_or_else(|| json!({"kind": "idle"}));
                match mode["kind"].as_str() {
                    Some("creating") => {
                        s.invoke("create_alternative", json!({ "name": name }), cx)
                    }
                    Some("renaming") => s.invoke(
                        "rename_alternative",
                        json!({ "from": mode["branch"], "to": name }),
                        cx,
                    ),
                    _ => return,
                }
                s.cache.remove("history-mode");
                s.fields.reset("history-name");
                cx.notify();
            })
            .detach();
        }
        let draft = self.fields.value("history-name", cx);
        let draft_ok = !busy && !draft.trim().is_empty();
        let creating = mode["kind"] == "creating";
        if creating {
            let mut create = Button::new("history-create")
                .small()
                .primary()
                .label("Create");
            if !draft_ok {
                create = create.disabled(true);
            } else {
                create = create.on_click(cx.listener(|s, _, _, cx| {
                    let name = s.fields.value("history-name", cx).trim().to_owned();
                    s.invoke("create_alternative", json!({ "name": name }), cx);
                    s.cache.remove("history-mode");
                    s.fields.reset("history-name");
                    cx.notify();
                }));
            }
            content = content.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.))
                            .child(
                                Input::new(&self.fields.state(
                                    "history-name",
                                    "",
                                    FieldMode::Single,
                                    window,
                                    cx,
                                ))

                            ),
                    )
                    .child(create)
                    .child(Button::new("history-create-cancel").small().ghost().label("Cancel").on_click(
                        cx.listener(|s, _, _, cx| {
                            s.cache.remove("history-mode");
                            s.fields.reset("history-name");
                            cx.notify();
                        }),
                    )),
            );
        } else {
            let mut create = Button::new("history-new-alternative")
                .small()
                .ghost()
                .label("New alternative");
            if busy || history.is_null() {
                create = create.disabled(true);
            } else {
                create = create.on_click(cx.listener(|s, _, _, cx| {
                    s.cache.insert("history-mode".into(), json!({"kind": "creating"}));
                    s.fields.reset("history-name");
                    cx.notify();
                }));
            }
            content = content.child(create);
        }
        let mut compact = Button::new("history-compact")
            .small()
            .ghost()
            .label("Compact history");
        if busy || history.is_null() {
            compact = compact.disabled(true);
        } else {
            compact = compact.on_click(cx.listener(|s, _, _, cx| {
                s.invoke("compact_history", json!({}), cx);
            }));
        }
        content = content.child(compact);
        let alternatives = branches
            .iter()
            .filter(|branch| branch["primary"] != true)
            .cloned()
            .collect::<Vec<_>>();
        if !alternatives.is_empty() {
            let mut list = div().flex().flex_col().gap_1().w_full();
            for branch in alternatives {
                let name = branch["name"].as_str().unwrap_or_default().to_owned();
                let row = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .w_full()
                    .border_1()
                    .border_color(chrome_color(0xd4d4d4, cx))
                    .rounded_md();
                let row = if mode["kind"] == "renaming" && mode["branch"] == json!(name) {
                    let rename = name.clone();
                    let mut rename_button = Button::new("history-rename-apply")
                        .small()
                        .primary()
                        .label("Rename");
                    if !draft_ok {
                        rename_button = rename_button.disabled(true);
                    } else {
                        rename_button = rename_button.on_click(cx.listener(move |s, _, _, cx| {
                            let to = s.fields.value("history-name", cx).trim().to_owned();
                            s.invoke(
                                "rename_alternative",
                                json!({ "from": rename, "to": to }),
                                cx,
                            );
                            s.cache.remove("history-mode");
                            s.fields.reset("history-name");
                            cx.notify();
                        }));
                    }
                    row.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(
                                Input::new(&self.fields.state(
                                    "history-name",
                                    "",
                                    FieldMode::Single,
                                    window,
                                    cx,
                                ))

                            )
                            .child(rename_button)
                            .child(Button::new("history-rename-cancel").small().ghost().label("Cancel").on_click(
                                cx.listener(|s, _, _, cx| {
                                    s.cache.remove("history-mode");
                                    s.fields.reset("history-name");
                                    cx.notify();
                                }),
                            )),
                    )
                } else if mode["kind"] == "deleting" && mode["branch"] == json!(name) {
                    let mut delete = Button::new("history-delete-apply")
                        .small()
                        .danger()
                        .label("Delete");
                    if busy {
                        delete = delete.disabled(true);
                    } else {
                        let branch = name.clone();
                        delete = delete.on_click(cx.listener(move |s, _, _, cx| {
                            s.invoke(
                                "delete_alternative",
                                json!({ "name": branch }),
                                cx,
                            );
                            s.cache.remove("history-mode");
                            cx.notify();
                        }));
                    }
                    row.child(
                        div()
                            .text_xs()
                            .text_color(chrome_color(0x666666, cx))
                            .child(format!("Delete “{name}” and its versions?")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(delete)
                            .child(Button::new("history-delete-cancel").small().ghost().label("Cancel").on_click(
                                cx.listener(|s, _, _, cx| {
                                    s.cache.remove("history-mode");
                                    cx.notify();
                                }),
                            )),
                    )
                } else {
                    let rename = name.clone();
                    let remove = name.clone();
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.))
                                    .child(name.clone()),
                            )
                            .child({
                                let mut button = Button::new("history-rename")
                                    .small()
                                    .ghost()
                                    .label("Rename");
                                if busy {
                                    button = button.disabled(true);
                                } else {
                                    button = button.on_click(cx.listener(move |s, _, _, cx| {
                                        s.cache.insert(
                                            "history-mode".into(),
                                            json!({"kind": "renaming", "branch": rename}),
                                        );
                                        s.fields.reset("history-name");
                                        cx.notify();
                                    }));
                                }
                                button
                            })
                            .child({
                                let mut button = Button::new("history-delete")
                                    .small()
                                    .ghost()
                                    .label("Delete");
                                if busy {
                                    button = button.disabled(true);
                                } else {
                                    button = button.on_click(cx.listener(move |s, _, _, cx| {
                                        s.cache.insert(
                                            "history-mode".into(),
                                            json!({"kind": "deleting", "branch": remove}),
                                        );
                                        cx.notify();
                                    }));
                                }
                                button
                            }),
                    )
                };
                list = list.child(row);
            }
            content = content.child(list);
        }
        let versions = history["versions"].as_array().cloned().unwrap_or_default();
        if versions.is_empty() {
            content = content.child(
                div()
                    .text_size(px(12.))
                    .text_color(chrome_color(0x666666, cx))
                    .child("Saving the project adds the first version here."),
            );
        } else {
            let now = chrono::Local::now().timestamp_millis();
            let mut list = div().flex().flex_col().gap_1().w_full();
            for version in versions {
                let head = version["head"] == true;
                let label = version["label"]
                    .as_str()
                    .filter(|label| !label.is_empty())
                    .unwrap_or("Saved")
                    .to_owned();
                let time = format!(
                    "{}{}",
                    edited_ago(version["createdAt"].as_i64().unwrap_or_default(), now),
                    if head { " · Current" } else { "" }
                );
                let mut row = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_2()
                    .w_full()
                    .border_1()
                    .border_color(chrome_color(if head { 0x0d99ff } else { 0xd4d4d4 }, cx))
                    .rounded_md()
                    .bg(chrome_color(0xffffff, cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(chrome_color(0x666666, cx))
                                    .child(time),
                            ),
                    );
                if !head {
                    let id = version["id"].clone();
                    let mut restore = Button::new("history-restore")
                        .small()
                        .ghost()
                        .label("Restore");
                    if busy {
                        restore = restore.disabled(true);
                    } else {
                        restore = restore.on_click(cx.listener(move |s, _, _, cx| {
                            s.invoke("restore_version", json!({ "version": id }), cx);
                        }));
                    }
                    row = row.child(restore);
                }
                list = list.child(row);
            }
            content = content.child(list);
        }
        content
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

#[cfg(test)]
mod tests {
    use super::edited_ago;

    #[test]
    fn versions_read_as_relative_times() {
        let now = 1_700_000_000_000;
        assert_eq!(edited_ago(now + 5_000, now), "just now");
        assert_eq!(edited_ago(now - 30_000, now), "just now");
        assert_eq!(edited_ago(now - 60_000 * 5, now), "5 min ago");
        assert_eq!(edited_ago(now - 60_000 * 60 * 2, now), "2 hr ago");
        assert_eq!(edited_ago(now - 60_000 * 60 * 24, now), "1 day ago");
        assert_eq!(edited_ago(now - 60_000 * 60 * 24 * 3, now), "3 days ago");
        assert!(!edited_ago(now - 60_000 * 60 * 24 * 40, now).is_empty());
    }
}
