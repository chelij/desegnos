use super::*;
use crate::widgets::ChoiceOption;
use desegnos_core::Scope;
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

/// React's `<details>`/`<summary>`: a title with a caret that opens and closes its section.
/// Both start collapsed, as they do in the reference panel.
fn export_summary(id: &'static str, title: &'static str, open: bool, cx: &App) -> Stateful<Div> {
    let t = crate::theme::tokens(cx);
    div()
        .id(id)
        .w_full()
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .child(if open {
            icon("chevron-down", 12., t.muted)
        } else {
            icon("chevron-right", 12., t.muted)
        })
        .child(title)
}

fn export_open(view: &AppView, key: &str) -> bool {
    view.cache.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn toggle_export_section(view: &mut AppView, key: &str) {
    let open = export_open(view, key);
    view.cache.insert(key.to_owned(), json!(!open));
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
        let t = crate::theme::tokens(cx);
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
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(crate::theme::SPACE_3))
                .text_size(px(crate::theme::TEXT_SM))
                .font_weight(crate::theme::WEIGHT_MEDIUM)
                .text_color(t.text)
                .child("Alternative")
                .child(
                    div().w_full().min_w(px(0.)).child(
                        Select::new(&state)
                            .small()
                            .h(px(crate::theme::CONTROL_MD))
                            .w_full()
                            .rounded(px(crate::theme::RADIUS_SM))
                            .border_color(t.border)
                            .bg(t.surface_raised)
                            .text_size(px(crate::theme::TEXT_SM)),
                    ),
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
        let history_name = self
            .fields
            .state("history-name", "", FieldMode::Single, window, cx);
        let name_input = || {
            Input::new(&history_name)
                .small()
                .h(px(crate::theme::CONTROL_SM))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_color(t.border)
                .bg(t.surface_raised)
                .text_size(px(crate::theme::TEXT_SM))
        };
        let draft = self.fields.value("history-name", cx);
        let draft_ok = !busy && !draft.trim().is_empty();
        let creating = mode["kind"] == "creating";
        if creating {
            let mut create = crate::ui::primary_small("history-create", "Create", cx);
            if !draft_ok {
                create = crate::ui::disabled(create);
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
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(crate::theme::SPACE_2))
                    .child(div().flex_1().min_w(px(120.)).child(name_input()))
                    .child(create)
                    .child(
                        crate::ui::dock_action("history-create-cancel", "Cancel", cx)
                            .h(px(crate::theme::CONTROL_SM))
                            .min_h(px(crate::theme::CONTROL_SM))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.cache.remove("history-mode");
                                s.fields.reset("history-name");
                                cx.notify();
                            })),
                    ),
            );
        } else {
            let mut create =
                crate::ui::dock_link_action("history-new-alternative", "New alternative", cx);
            if busy || history.is_null() {
                create = crate::ui::disabled(create);
            } else {
                create = create.on_click(cx.listener(|s, _, _, cx| {
                    s.cache.insert("history-mode".into(), json!({"kind": "creating"}));
                    s.fields.reset("history-name");
                    cx.notify();
                }));
            }
            content = content.child(create);
        }
        let mut compact = crate::ui::dock_link_action("history-compact", "Compact history", cx);
        if busy || history.is_null() {
            compact = crate::ui::disabled(compact);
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
            let mut list = div()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_1))
                .w_full();
            for branch in alternatives {
                let name = branch["name"].as_str().unwrap_or_default().to_owned();
                let row = div()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_2))
                    .px(px(crate::theme::SPACE_3))
                    .py(px(crate::theme::SPACE_2))
                    .w_full()
                    .border_1()
                    .border_color(t.border_soft)
                    .rounded(px(crate::theme::RADIUS_MD));
                let row = if mode["kind"] == "renaming" && mode["branch"] == json!(name) {
                    let rename = name.clone();
                    let mut rename_button =
                        crate::ui::primary_small("history-rename-apply", "Rename", cx);
                    if !draft_ok {
                        rename_button = crate::ui::disabled(rename_button);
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
                            .gap(px(crate::theme::SPACE_2))
                            .child(div().flex_1().min_w(px(120.)).child(name_input()))
                            .child(rename_button)
                            .child(
                                crate::ui::dock_action("history-rename-cancel", "Cancel", cx)
                                    .h(px(crate::theme::CONTROL_SM))
                                    .min_h(px(crate::theme::CONTROL_SM))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.cache.remove("history-mode");
                                        s.fields.reset("history-name");
                                        cx.notify();
                                    })),
                            ),
                    )
                } else if mode["kind"] == "deleting" && mode["branch"] == json!(name) {
                    let mut delete = crate::ui::danger_small("history-delete-apply", "Delete", cx);
                    if busy {
                        delete = crate::ui::disabled(delete);
                    } else {
                        let branch = name.clone();
                        delete = delete.on_click(cx.listener(move |s, _, _, cx| {
                            s.invoke("delete_alternative", json!({ "name": branch }), cx);
                            s.cache.remove("history-mode");
                            cx.notify();
                        }));
                    }
                    row.child(
                        div()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child(format!("Delete “{name}” and its versions?")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(crate::theme::SPACE_2))
                            .child(delete)
                            .child(
                                crate::ui::dock_action("history-delete-cancel", "Cancel", cx)
                                    .h(px(crate::theme::CONTROL_SM))
                                    .min_h(px(crate::theme::CONTROL_SM))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.cache.remove("history-mode");
                                        cx.notify();
                                    })),
                            ),
                    )
                } else {
                    let rename = name.clone();
                    let remove = name.clone();
                    let mut rename_button =
                        crate::ui::dock_link_action("history-rename", "Rename", cx);
                    if busy {
                        rename_button = crate::ui::disabled(rename_button);
                    } else {
                        rename_button = rename_button.on_click(cx.listener(move |s, _, _, cx| {
                            s.cache.insert(
                                "history-mode".into(),
                                json!({"kind": "renaming", "branch": rename}),
                            );
                            s.fields.reset("history-name");
                            cx.notify();
                        }));
                    }
                    let mut delete_button =
                        crate::ui::dock_link_action("history-delete", "Delete", cx);
                    if busy {
                        delete_button = crate::ui::disabled(delete_button);
                    } else {
                        delete_button = delete_button.on_click(cx.listener(move |s, _, _, cx| {
                            s.cache.insert(
                                "history-mode".into(),
                                json!({"kind": "deleting", "branch": remove}),
                            );
                            cx.notify();
                        }));
                    }
                    row.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(crate::theme::SPACE_2))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(crate::theme::TEXT_SM))
                                    .text_color(t.text)
                                    .child(name.clone()),
                            )
                            .child(rename_button)
                            .child(delete_button),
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
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(t.muted)
                    .child("Saving the project adds the first version here."),
            );
        } else {
            let now = chrono::Local::now().timestamp_millis();
            let mut list = div()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_2))
                .w_full();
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
                    .gap(px(crate::theme::SPACE_3))
                    .px(px(crate::theme::SPACE_3))
                    .py(px(crate::theme::SPACE_3))
                    .w_full()
                    .border_1()
                    .border_color(if head { t.accent } else { t.border_soft })
                    .rounded(px(crate::theme::RADIUS_MD))
                    .bg(t.surface)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_size(px(crate::theme::TEXT_SM))
                                    .font_weight(crate::theme::WEIGHT_MEDIUM)
                                    .text_color(t.text)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_size(px(crate::theme::TEXT_XS))
                                    .text_color(t.muted)
                                    .child(time),
                            ),
                    );
                if !head {
                    let id = version["id"].clone();
                    let mut restore = crate::ui::button("history-restore", "Restore", cx)
                        .h(px(crate::theme::CONTROL_SM))
                        .min_h(px(crate::theme::CONTROL_SM))
                        .px(px(crate::theme::SPACE_4))
                        .text_size(px(crate::theme::TEXT_XS));
                    if busy {
                        restore = crate::ui::disabled(restore);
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

    /// The export folder for the current project: the one chosen for it, or the
    /// Documents/Desegnos default when it has none, as React's `desegnos.export-folders`.
    pub(super) fn export_destination(&self) -> String {
        self.export_folders
            .get(&self.session.project().id.to_string())
            .cloned()
            .or_else(default_export_path)
            .unwrap_or_default()
    }

    /// Keep the chosen folder for the current project and save it with the app settings.
    pub(super) fn remember_export_folder(&mut self, path: String, cx: &mut Context<Self>) {
        self.export_folders.insert(self.session.project().id.to_string(), path);
        self.invoke(
            "set_export_folders",
            json!({"value":self.export_folders}),
            cx,
        );
        cx.notify();
    }

    /// The host settings keep one export folder per project, as React keeps them in its
    /// `desegnos.export-folders` preference.
    pub(super) fn load_export_folders(&mut self, value: &Value) {
        let Some(folders) = value.get("exportFolders").and_then(Value::as_object) else {
            return;
        };
        self.export_folders = folders
            .iter()
            .filter_map(|(id, path)| Some((id.clone(), path.as_str()?.to_owned())))
            .collect();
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
        let destination = self.export_destination();
        let t = crate::theme::tokens(cx);
        let mut rows = div().flex().flex_col().gap(px(2.)).w_full();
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
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .py(px(2.))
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
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(
                            div()
                                .id(SharedString::from(format!("export-name-{page_id}")))
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .truncate()
                                .text_size(px(crate::theme::TEXT_SM))
                                .text_color(crate::theme::tokens(cx).text)
                                .cursor_pointer()
                                .child(name.clone())
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if let Some(size) = size {
                                        s.boundary = Some((page_id, size));
                                    }
                                    s.selected = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .w(px(84.))
                        .flex_none()
                        .child(
                            Select::new(&state)
                                .small()
                                .h(px(crate::theme::CONTROL_MD))
                                .w_full()
                                .rounded(px(crate::theme::RADIUS_SM))
                                .border_color(crate::theme::tokens(cx).border)
                                .bg(crate::theme::tokens(cx).surface_raised)
                                .disabled(exporting),
                        ),
                );
            if output == desegnos_core::OutputType::Webpage
                && let Some(size) = size
            {
                let mut preview =
                    crate::ui::button(format!("export-preview-{page_id}"), "Preview", cx);
                preview = if exporting {
                    crate::ui::disabled(preview)
                } else {
                    preview.on_click(cx.listener(move |s, _, window, cx| {
                        s.boundary = Some((page_id, size));
                        s.selected = None;
                        s.additional.clear();
                        s.selected_items.clear();
                        s.preview(window, cx);
                    }))
                };
                row = row.child(preview);
            }
            rows = rows.child(row);
        }
        content = content.child(rows);
        let _ = self.fields.surface_input(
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
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_3))
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_XS))
                            .font_weight(crate::theme::WEIGHT_REGULAR)
                            .text_color(t.muted)
                            .child("Folder"),
                    )
                    .child(
                        div()
                            .capture_key_down(cx.listener(
                                |s, event: &KeyDownEvent, window, cx| {
                                    if event.keystroke.key == "escape" {
                                        let destination = s.export_destination();
                                        let folder = s.fields.state(
                                            "export-folder",
                                            destination.clone(),
                                            FieldMode::Single,
                                            window,
                                            cx,
                                        );
                                        folder.update(cx, |input, cx| {
                                            input.set_value(destination, window, cx)
                                        });
                                        cx.notify();
                                    }
                                },
                            ))
                            .child(
                                Input::new(&folder)
                                    .small()
                                    .h(px(crate::theme::CONTROL_MD))
                                    .w_full()
                                    .rounded(px(crate::theme::RADIUS_SM))
                                    .border_color(t.border)
                                    .bg(t.surface_raised)
                                    .text_size(px(crate::theme::TEXT_SM))
                                    .disabled(exporting),
                            ),
                    ),
            )
            .child(div().flex().child(if exporting {
                crate::ui::disabled(crate::ui::button(
                    "export-pick-folder",
                    "Choose folder…",
                    cx,
                ))
            } else {
                crate::ui::button("export-pick-folder", "Choose folder…", cx).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.invoke("pick_export_destination", json!({}), cx)
                    }),
                )
            }));
        if let Some(error) = self.cache.get("export-error").and_then(Value::as_str)
            && !job["providerError"].is_object()
        {
            content = content.child(
                div()
                    .w_full()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(t.text)
                    .child(error.to_owned()),
            );
        }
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
                .gap(px(2.))
                .p(px(crate::theme::SPACE_2))
                .w_full()
                .border_1()
                .border_color(t.border_soft)
                .rounded(px(crate::theme::RADIUS_SM))
                .text_size(px(crate::theme::TEXT_SM))
                .child(headline);
            if !writing {
                card = card.child(
                    div()
                        .text_color(t.muted)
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
                card = card.child(div().text_color(t.muted).child(line));
            }
            if let Some(summary) = job["summary"].as_str().filter(|text| !text.is_empty()) {
                let open = export_open(self, "export-notes-open");
                card = card.child(export_summary("export-notes", "AI notes", open, cx).on_click(
                    cx.listener(|s, _, _, cx| {
                        toggle_export_section(s, "export-notes-open");
                        cx.notify();
                    }),
                ));
                if open {
                    card = card.child(div().text_color(t.muted).child(summary.to_owned()));
                }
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
                card = card.child(div().text_color(t.muted).child(line));
            }
            let pages = job["pages"].as_array().cloned().unwrap_or_default();
            if !pages.is_empty() {
                let open = export_open(self, "export-files-open");
                card = card.child(export_summary("export-files", "Files", open, cx).on_click(
                    cx.listener(|s, _, _, cx| {
                        toggle_export_section(s, "export-files-open");
                        cx.notify();
                    }),
                ));
                if open {
                    let mut files = div().flex().flex_col().gap_1();
                    for page in pages {
                        let name = page["name"].as_str().unwrap_or("Boundary");
                        let file = page["file"]
                            .as_str()
                            .filter(|file| !file.is_empty())
                            .unwrap_or_else(|| page["output"].as_str().unwrap_or_default());
                        files = files.child(
                            div()
                                .text_color(t.muted)
                                .child(format!("{name} → {file}")),
                        );
                    }
                    card = card.child(files);
                }
            }
            for warning in job["warnings"].as_array().cloned().unwrap_or_default() {
                if let Some(text) = warning.as_str() {
                    card = card.child(
                        div()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.warning)
                            .child(text.to_owned()),
                    );
                }
            }
            if job["result"].is_object() {
                let path = job["result"]["path"].clone();
                let browser = crate::ui::button("export-in-browser", "Open in browser", cx);
                let browser = if exporting {
                    crate::ui::disabled(browser)
                } else {
                    browser.on_click(cx.listener(|s, _, _, cx| {
                        s.invoke(
                            "open_in_browser",
                            json!({"projectId":s.session.project().id}),
                            cx,
                        );
                    }))
                };
                card = card.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(crate::theme::SPACE_2))
                        .child(
                            crate::ui::button("open-export-folder", "Open folder", cx).on_click(
                                cx.listener(move |s, _, _, cx| {
                                    s.invoke(
                                        "open_export_folder",
                                        json!({"projectId":s.session.project().id,"path":path}),
                                        cx,
                                    )
                                }),
                            ),
                        )
                        .child(browser),
                );
            }
            content = content.child(card);
        }
        let included_any = project.pages.iter().any(|page| page.included);
        let mut actions = div()
            .w_full()
            .flex()
            .flex_wrap()
            .gap(px(crate::theme::SPACE_2));
        if !sending {
            let label = if prepared {
                "Start a new export"
            } else {
                "Export"
            };
            let start = if prepared {
                crate::ui::button("export-start", label, cx)
            } else {
                crate::ui::primary_button("export-start", label, cx)
            };
            let start = if exporting || destination.is_empty() || !included_any {
                crate::ui::disabled(start)
            } else {
                start.on_click(cx.listener(|s, _, _, cx| {
                    s.cache.remove("export");
                    s.modal = None;
                    if s.export_destination().is_empty() {
                        s.invoke("pick_export_destination", json!({}), cx);
                    } else {
                        s.prepare_export(cx);
                    }
                }))
            };
            actions = actions.child(start);
        }
        if prepared {
            let send = crate::ui::primary_button(
                "export-send",
                if sending {
                    "Sending…"
                } else if job["kind"] == "comment" {
                    "Send to rewrite the comment"
                } else {
                    "Generate behaviour"
                },
                cx,
            );
            let send = if exporting {
                crate::ui::disabled(send)
            } else {
                send.on_click(cx.listener(|s, _, _, cx| s.send_export(cx)))
            };
            actions = actions.child(send);
        }
        if prepared || sending {
            // React keeps Cancel usable while an export is sending so it can stop the job;
            // it only goes inert while a project edit is queued or a preview is running.
            let busy = self.pending.iter().any(|pending| {
                matches!(pending.command.as_str(), "edit_project" | "__page")
            }) || self
                .native_queue
                .iter()
                .any(|(name, _, _)| matches!(name.as_str(), "edit_project" | "__page"));
            let cancel = crate::ui::button("export-cancel", "Cancel", cx);
            let cancel = if busy || preview_busy {
                crate::ui::disabled(cancel)
            } else {
                cancel.on_click(cx.listener(|s, _, _, cx| s.cancel_export(cx)))
            };
            actions = actions.child(cancel);
        }
        if matches!(status, "failed" | "cancelled" | "stale") {
            let settings =
                needs_ai_settings(job["providerError"]["kind"].as_str().unwrap_or_default());
            let retry = crate::ui::button(
                "export-retry",
                if settings { "AI settings" } else { "Try again" },
                cx,
            );
            let retry = if exporting {
                crate::ui::disabled(retry)
            } else {
                retry.on_click(cx.listener(move |s, _, _, cx| {
                    if settings {
                        s.show_panel("ai", cx);
                    } else {
                        s.send_export(cx);
                    }
                }))
            };
            actions = actions.child(retry);
        }
        // React pins this row to the panel bottom (`.export-panel-actions`) so it stays
        // reachable while the export details scroll; keep it outside the scrolling content.
        div()
            .id("export-panel")
            .w_full()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(content)
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .px(px(crate::theme::SPACE_5))
                    .py(px(crate::theme::SPACE_3))
                    .border_t_1()
                    .border_color(t.border_soft)
                    .bg(t.surface)
                    .child(actions),
            )
    }

    fn commit_export_folder(&mut self, cx: &mut Context<Self>) {
        let typed = self.fields.value("export-folder", cx);
        let value = typed.trim();
        let current = self.export_destination();
        if value.is_empty() || value == current {
            return;
        }
        if !is_folder_path(value) {
            self.cache
                .insert("export-error".into(), json!("Enter the full path of the folder."));
            cx.notify();
            return;
        }
        let trimmed = value.trim_end_matches(['/', '\\']);
        let folder = if trimmed.is_empty() { value } else { trimmed };
        self.cache.remove("export-error");
        self.remember_export_folder(folder.to_owned(), cx);
    }

    fn send_export(&mut self, cx: &mut Context<Self>) {
        let job = self.cache.get("export").cloned().unwrap_or_default();
        let Some(id) = job["jobId"].as_str() else {
            return;
        };
        let id = id.to_owned();
        self.cache.remove("export-error");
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
    /// `.dossier-navigation`: the four brief tabs above the notes.
    pub(super) fn brief_tabs(&self, cx: &Context<Self>) -> Div {
        let t = crate::theme::tokens(cx);
        let tab = self
            .cache
            .get("brief-tab")
            .and_then(Value::as_str)
            .unwrap_or("overview")
            .to_owned();
        let mut nav = div()
            .flex_none()
            .w_full()
            .flex()
            .flex_wrap()
            .gap(px(2.))
            .pt(px(crate::theme::SPACE_4))
            .px(px(crate::theme::SPACE_5))
            .border_b_1()
            .border_color(t.border_soft);
        let sections = [
            ("overview", "Overview"),
            ("brief", "Brief"),
            ("decisions", "Rules"),
            ("exceptions", "Exceptions"),
        ];
        for (index, (id, label)) in sections.into_iter().enumerate() {
            // Roving focus: only the selected tab is a tab stop, as React's tabIndex does.
            let handle = self.brief_handles[index].clone().tab_stop(tab == id);
            let click_handle = handle.clone();
            nav = nav.child(
                crate::ui::tab(
                    SharedString::from(format!("brief-tab-{id}")),
                    label,
                    tab == id,
                    cx,
                )
                .track_focus(&handle)
                .on_click(cx.listener(move |s, _, window, cx| {
                    s.cache.insert("brief-tab".into(), json!(id));
                    window.focus(&click_handle);
                    cx.notify();
                }))
                .on_key_down(cx.listener(move |s, e: &KeyDownEvent, window, cx| {
                    let next = match e.keystroke.key.as_str() {
                        "home" => 0,
                        "end" => sections.len() - 1,
                        "left" | "arrowleft" => (index + sections.len() - 1) % sections.len(),
                        "right" | "arrowright" => (index + 1) % sections.len(),
                        _ => return,
                    };
                    s.cache
                        .insert("brief-tab".into(), json!(sections[next].0));
                    window.focus(&s.brief_handles[next]);
                    cx.notify();
                    cx.stop_propagation();
                })),
            );
        }
        nav
    }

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
                                .child(scope_label(&project, &decision.scope)),
                        );
                    let mut actions = div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(crate::theme::SPACE_4));
                    if !is_editing {
                        actions = actions.child(self.panel_button(
                            &format!("brief-rule-edit-{id}"),
                            "Edit rule",
                            false,
                            false,
                            move |s, _, cx| s.edit_brief_rule(id, cx),
                            cx,
                        ));
                    }
                    actions = actions.child(
                        crate::ui::ghost_button(
                            format!("brief-rule-remove-{id}"),
                            "Remove rule",
                            cx,
                        )
                        .border_color(rgba(0x00000000))
                        .bg(rgba(0x00000000))
                        .text_color(crate::theme::tokens(cx).danger)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if s.cache.get("brief-rule-edit") == Some(&json!(id.to_string())) {
                                s.discard_brief_rule(cx);
                            }
                            s.execute(Command::RemoveDecision { decision_id: id }, cx);
                        })),
                    );
                    list = list.child(crate::ui::card(record.child(actions), cx));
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
                    list = list.child(crate::ui::card(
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
                                    .child(scope_label(&project, &exception.scope)),
                            )
                            .child(
                                crate::ui::ghost_button(
                                    format!("brief-exception-remove-{id}"),
                                    "Remove exception",
                                    cx,
                                )
                                .border_color(rgba(0x00000000))
                                .bg(rgba(0x00000000))
                                .text_color(crate::theme::tokens(cx).danger)
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.execute(
                                        Command::RemoveException { exception_id: id },
                                        cx,
                                    )
                                })),
                            ),
                        cx,
                    ));
                }
                let entry = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_5))
                    .mt(px(crate::theme::SPACE_6))
                    .pt(px(crate::theme::SPACE_6))
                    .border_t_1()
                    .border_color(chrome_color(0xe6e6e6, cx))
                    .child(crate::ui::section_label("Add an exception", cx))
                    .child(self.fields.surface_input(
                        "brief-exception-rule",
                        "Which rule?",
                        "",
                        FieldMode::Single,
                        window,
                        cx,
                    ))
                    .child(self.fields.surface_input(
                        "brief-exception-reason",
                        "Why make an exception?",
                        "",
                        FieldMode::Multiline,
                        window,
                        cx,
                    ))
                    .child(self.scope_field(
                        "brief-exception-scope",
                        Scope::Project,
                        false,
                        window,
                        cx,
                    ));
                content = content.child(list).child(entry.child(self.panel_button(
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
                )));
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
                        .gap(px(crate::theme::SPACE_3))
                        .child(crate::ui::section_label("Project brief", cx));
                    for (label, value) in brief {
                        summary = summary.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(crate::theme::SPACE_1))
                                .child(
                                    div()
                                        .text_size(px(crate::theme::TEXT_XS))
                                        .font_weight(crate::theme::WEIGHT_MEDIUM)
                                        .text_color(muted)
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .text_size(px(crate::theme::TEXT_SM))
                                        .child(value),
                                ),
                        );
                    }
                    overview = overview.child(summary);
                }
                if let Some(identity) = &project.imported_identity {
                    let mut section = div()
                        .flex()
                        .flex_col()
                        .gap(px(crate::theme::SPACE_1))
                        .child(crate::ui::section_label("Imported brand", cx))
                        .child(div().child(identity.summary.clone()))
                        .child(
                            div()
                                .text_size(px(crate::theme::TEXT_SM))
                                .line_height(px(17.))
                                .text_color(muted)
                                .child(format!("From {}", identity.source_name)),
                        );
                    if !identity.assets.is_empty() {
                        let mut logos = div().flex().flex_wrap().gap(px(crate::theme::SPACE_5));
                        for asset in &identity.assets {
                            let mut picture = div()
                                .h(px(96.))
                                .w_full()
                                .p(px(crate::theme::SPACE_5))
                                .bg(chrome_color(0xf0f0f0, cx))
                                .rounded(px(crate::theme::RADIUS_MD));
                            if let Some(image) =
                                self.overview_logo(&asset.id.to_string(), &asset.data_uri)
                            {
                                picture = picture.child(
                                    img(image).size_full().object_fit(ObjectFit::Contain),
                                );
                            }
                            logos = logos.child(
                                div()
                                    .flex_1()
                                    .min_w(px(120.))
                                    .max_w(px(180.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(crate::theme::SPACE_3))
                                    .child(picture)
                                    .child(
                                        div()
                                            .text_size(px(crate::theme::TEXT_SM))
                                            .child(asset.name.clone()),
                                    ),
                            );
                        }
                        section = section.child(logos);
                    }
                    overview = overview.child(section);
                }
                if project.latest_generation.is_some() {
                    overview = overview.child(
                        crate::ui::button(
                            "review-latest-generation",
                            "Latest generation · AI conversation",
                            cx,
                        )
                        .child(crate::icons::icon("chevron-right", 14., muted))
                        .on_click(cx.listener(|s, _, _, cx| s.show_panel("generation", cx))),
                    );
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

    fn overview_logo(&mut self, id: &str, uri: &str) -> Option<Arc<Image>> {
        let key = format!("dossier-logo-{id}");
        if !self.import_images.contains_key(&key) {
            let (mime, bytes) = desegnos_core::limits::decode_image_data_uri(uri).ok()?;
            let format = ImageFormat::from_mime_type(mime)?;
            self.import_images
                .insert(key.clone(), Arc::new(Image::from_bytes(format, bytes)));
        }
        self.import_images.get(&key).cloned()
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
        let field = self.fields.surface_input(key, label, value, mode, window, cx);
        let flag = format!("{key}-watch");
        if let std::collections::btree_map::Entry::Vacant(entry) = self.cache.entry(flag) {
            entry.insert(json!(true));
            let state = self.fields.state(key, "", FieldMode::Single, window, cx);
            cx.subscribe_in(&state, window, |s, _, event, _, cx| {
                if matches!(event, InputEvent::Change | InputEvent::Blur) {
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
        let mut form = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_5))
            .mt(px(crate::theme::SPACE_6))
            .pt(px(crate::theme::SPACE_6))
            .border_t_1()
            .border_color(chrome_color(0xe6e6e6, cx))
            .child(crate::ui::section_label(
                if decision.is_some() {
                    "Edit rule"
                } else {
                    "Add a rule"
                },
                cx,
            ));
        // A rule is identified by its topic, so an edited rule keeps its own.
        form = match &decision {
            Some(decision) => form
                .child(
                    div()
                        .text_size(px(crate::theme::TEXT_XS))
                        .font_weight(crate::theme::WEIGHT_MEDIUM)
                        .text_color(chrome_color(0x666666, cx))
                        .child("Topic"),
                )
                .child(
                    div()
                        .text_size(px(crate::theme::TEXT_SM))
                        .child(decision.topic.clone()),
                ),
            None => form.child(self.fields.surface_input(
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
                self.fields.surface_input(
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
                .flex_wrap()
                .items_center()
                .gap(px(crate::theme::SPACE_4))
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
            .flex_shrink_0()
            .child(crate::ui::checkbox(checked, cx));
        if !disabled {
            box_ = box_
                .cursor_pointer()
                .on_click(cx.listener(move |s, _, window, cx| action(s, window, cx)));
        }
        box_
    }

    /// A panel button that can read as the surface's main action.
    pub(super) fn panel_button(
        &self,
        id: &str,
        label: &str,
        primary: bool,
        disabled: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let button = if primary {
            crate::ui::primary_button(id.to_owned(), label.to_owned(), cx)
        } else {
            crate::ui::button(id.to_owned(), label.to_owned(), cx)
        };
        if disabled {
            crate::ui::disabled(button)
        } else {
            button.on_click(cx.listener(move |s, _, window, cx| action(s, window, cx)))
        }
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
        counted, decode_scope, edited_ago, encode_scope, is_folder_path, money, needs_ai_settings,
        thousands,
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
