use super::*;
use super::panel_text::selectable_text;
use super::property_font::{field_column, field_input, field_label};
use crate::widgets::ChoiceOption;
use desegnos_core::Scope;
use gpui_component::{
    input::{Input, InputEvent},
    select::SelectEvent,
};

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

fn compact_version_label(label: &str) -> String {
    let label = label.trim();
    if label.split_once(", ").is_some() {
        return "Multiple edits".into();
    }
    match label {
        "" => "Saved",
        "Created the project" => "Created",
        "Renamed the project" => "Renamed",
        "Changed the grid" => "Grid",
        "Edited page code" => "Code edit",
        "AI inline edit" | "AI edit" => "Request",
        "Transformed items" => "Transform",
        "Undid a change" => "Undo",
        "Redid a change" => "Redo",
        "Imported a website" => "Website import",
        "Exported the project" => "Exported",
        _ => return label.split_whitespace().take(2).collect::<Vec<_>>().join(" "),
    }
    .into()
}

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

pub(super) fn decision_record(
    title: String,
    value: String,
    scope: String,
    fixed: Option<&'static str>,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(crate::theme::SPACE_1))
        .child(
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(crate::theme::SPACE_5))
                .child(crate::ui::h3(title, cx))
                .child(fixed.map_or_else(
                    || div().into_any_element(),
                    |label| crate::ui::badge(label, cx).into_any_element(),
                )),
        )
        .child(div().child(value))
        .child(
            div()
                .text_size(px(crate::theme::TEXT_SM))
                .text_color(chrome_color(0x666666, cx))
                .child(scope),
        )
}

fn brief_form_frame(cx: &App) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::SPACE_3))
        .mt(px(crate::theme::SPACE_4))
        .pt(px(crate::theme::SPACE_4))
        .border_t_1()
        .border_color(chrome_color(0xe6e6e6, cx))
}

impl AppView {
    fn end_history_mode(&mut self, reset_name: bool, cx: &mut Context<Self>) {
        self.cache.remove("history-mode");
        if reset_name {
            self.fields.reset("history-name");
        }
        cx.notify();
    }

    fn history_cancel(
        &self,
        id: &'static str,
        reset_name: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        crate::ui::dock_action(id, "Cancel", cx)
            .h(px(crate::theme::CONTROL_SM))
            .min_h(px(crate::theme::CONTROL_SM))
            .on_click(cx.listener(move |s, _, _, cx| s.end_history_mode(reset_name, cx)))
    }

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
            .unwrap_or(&Value::Null);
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
        let branches = history["branches"].as_array().map_or(&[][..], Vec::as_slice);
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
        if !busy
            && !current.is_empty()
            && state.read(cx).selected_value().map(String::as_str) != Some(current.as_str())
        {
            state.update(cx, |st, cx| st.set_selected_value(&current, window, cx));
        }
        if fresh {
            cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                if let SelectEvent::Confirm(Some(branch)) = event {
                    let live = s
                        .cache
                        .get("get_project_history")
                        .and_then(|h| h["branch"].as_str())
                        .unwrap_or_default();
                    if branch.as_str() != live {
                        s.invoke("switch_alternative", json!({ "branch": branch }), cx);
                    }
                }
            })
            .detach();
        }
        content = content.child(
            field_column()
                .items_center()
                .text_size(px(crate::theme::TEXT_SM))
                .font_weight(crate::theme::WEIGHT_MEDIUM)
                .text_color(t.text)
                .child("Alternative")
                .child(
                    div().w_full().min_w(px(0.)).child(
                        crate::ui::select(&state, None)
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
                s.end_history_mode(true, cx);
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
                    s.end_history_mode(true, cx);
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
                    .child(self.history_cancel("history-create-cancel", true, cx)),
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
        let mut alternatives = branches
            .iter()
            .filter(|branch| branch["primary"] != true)
            .peekable();
        if alternatives.peek().is_some() {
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
                            s.end_history_mode(true, cx);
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
                            .child(self.history_cancel("history-rename-cancel", true, cx)),
                    )
                } else if mode["kind"] == "deleting" && mode["branch"] == json!(name) {
                    let mut delete = crate::ui::danger_small("history-delete-apply", "Delete", cx);
                    if busy {
                        delete = crate::ui::disabled(delete);
                    } else {
                        let branch = name.clone();
                        delete = delete.on_click(cx.listener(move |s, _, _, cx| {
                            s.invoke("delete_alternative", json!({ "name": branch }), cx);
                            s.end_history_mode(false, cx);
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
                            .child(self.history_cancel("history-delete-cancel", false, cx)),
                    )
                } else {
                    let rename = name.clone();
                    let remove = name.clone();
                    let mut rename_button = crate::ui::dock_link_action(
                        history_branch_rename_id(&name),
                        "Rename",
                        cx,
                    );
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
                    let mut delete_button = crate::ui::dock_link_action(
                        history_branch_delete_id(&name),
                        "Delete",
                        cx,
                    );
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
        let versions = history["versions"].as_array().map_or(&[][..], Vec::as_slice);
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
                let full_label = version["label"]
                    .as_str()
                    .filter(|label| !label.trim().is_empty())
                    .unwrap_or("Saved");
                let label = compact_version_label(full_label);
                let details = (label != full_label).then(|| SharedString::from(full_label.to_owned()));
                let time = edited_ago(version["createdAt"].as_i64().unwrap_or_default(), now);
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
                                    .truncate()
                                    .id(SharedString::from(format!("history-label-{}", version["id"])))
                                    .when_some(details, |caption, details| {
                                        caption.tooltip(move |window, cx| {
                                            let details = details.clone();
                                            gpui_component::tooltip::Tooltip::element(move |_, _| {
                                                div()
                                                    .max_w(px(160.))
                                                    .whitespace_normal()
                                                    .child(details.clone())
                                            })
                                            .build(window, cx)
                                        })
                                    })
                                    .child(label),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(crate::theme::SPACE_3))
                                    .text_size(px(crate::theme::TEXT_XS))
                                    .child(div().text_color(t.muted).child(time))
                                    .when(head, |d| {
                                        d.child(
                                            div()
                                                .font_weight(crate::theme::WEIGHT_MEDIUM)
                                                .text_color(t.accent_ink)
                                                .child("Current"),
                                        )
                                    }),
                            ),
                    );
                if !head {
                    let id = version["id"].clone();
                    let mut restore = crate::ui::button(
                        history_version_restore_id(&id),
                        "Restore",
                        cx,
                    )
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

    pub(super) fn general_settings_panel(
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
        let saving_start = self
            .pending
            .iter()
            .any(|job| job.command == "set_show_start_page");
        let start_switch = crate::ui::switch("show-start-page", show, saving_start, cx);
        let start_switch = if saving_start {
            start_switch
        } else {
            start_switch.on_click(cx.listener(move |s, _, _, cx| {
                s.invoke("set_show_start_page", json!({"value": !show}), cx);
            }))
        };
        let t = crate::theme::tokens(cx);
        content = content
            .child(div().font_weight(FontWeight::BOLD).child("Startup"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(crate::theme::SPACE_4))
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_SM))
                            .text_color(t.text)
                            .child("Show start page at launch"),
                    )
                    .child(start_switch),
            )
            .child(div().mt_3().font_weight(FontWeight::BOLD).child("Default projects folder"))
            .child(
                selectable_text(
                    "settings-project-folder",
                    location["path"].as_str().unwrap_or("Loading project location…"),
                    window,
                    cx,
                )
                .text_sm()
                .text_color(t.muted),
            )
            .child(div().flex().flex_wrap().gap_2()
                .child(self.button(
                    "pick-project-location",
                    "Choose folder…",
                    |s, _, cx| s.invoke("pick_project_location", json!({}), cx),
                    cx,
                ))
                .child(self.panel_button(
                    "reset-project-location",
                    "Use default folder",
                    false,
                    location["customized"] != true,
                    |s, _, cx| s.invoke("set_project_location", json!({"path":null}), cx),
                    cx,
                )));
        let linked = self.pastes_linked_by_default();
        let saving_paste = self.pending.iter().any(|job| job.command == "set_paste_mode");
        let paste_choices = [("unlinked", "Independent copies", !linked), ("linked", "Linked copies", linked)];
        let paste_active = if linked { 1 } else { 0 };
        let (paste_handles, paste_disabled) = self.roving_handles(
            "settings-paste",
            &["unlinked", "linked"],
            paste_active,
            &[saving_paste, saving_paste],
            cx,
        );
        let mut paste_options = crate::ui::segmented_track(cx).w_full();
        for (idx, (value, label, selected)) in paste_choices.into_iter().enumerate() {
            let button = crate::ui::segmented_button(
                SharedString::from(format!("settings-paste-{value}")),
                label,
                selected,
                crate::theme::CONTROL_SM,
                cx,
            );
            let button = if saving_paste {
                crate::ui::disabled(button).track_focus(&paste_handles[idx])
            } else {
                Self::attach_roving_keys(
                    button.on_click(cx.listener(move |s, _, _, cx| {
                        s.invoke("set_paste_mode", json!({"value":value}), cx);
                    })),
                    idx,
                    paste_handles.clone(),
                    paste_disabled.clone(),
                    move |s, target, _, cx| {
                        let next = paste_choices[target].0;
                        s.invoke("set_paste_mode", json!({"value": next}), cx);
                    },
                    cx,
                )
            };
            paste_options = paste_options.child(button);
        }
        content = content
            .child(div().mt_3().font_weight(FontWeight::BOLD).child("Default paste behavior"))
            .child(paste_options);
        let enter_sends = self.request_enter_sends();
        let saving_enter = self
            .pending
            .iter()
            .any(|job| job.command == "set_request_enter_sends");
        let enter_choices = [
            (true, "Enter sends", enter_sends),
            (false, "Enter adds new line", !enter_sends),
        ];
        let enter_active = if enter_sends { 0 } else { 1 };
        let (enter_handles, enter_disabled) = self.roving_handles(
            "settings-request-enter",
            &["send", "newline"],
            enter_active,
            &[saving_enter, saving_enter],
            cx,
        );
        let mut enter_options = crate::ui::segmented_track(cx).w_full();
        for (idx, (value, label, selected)) in enter_choices.into_iter().enumerate() {
            let button = crate::ui::segmented_button(
                SharedString::from(format!(
                    "settings-request-enter-{}",
                    if value { "send" } else { "newline" }
                )),
                label,
                selected,
                crate::theme::CONTROL_SM,
                cx,
            );
            let button = if saving_enter {
                crate::ui::disabled(button).track_focus(&enter_handles[idx])
            } else {
                Self::attach_roving_keys(
                    button.on_click(cx.listener(move |s, _, _, cx| {
                        s.invoke("set_request_enter_sends", json!({"value": value}), cx);
                    })),
                    idx,
                    enter_handles.clone(),
                    enter_disabled.clone(),
                    move |s, target, _, cx| {
                        let next = enter_choices[target].0;
                        s.invoke("set_request_enter_sends", json!({"value": next}), cx);
                    },
                    cx,
                )
            };
            enter_options = enter_options.child(button);
        }
        content = content
            .child(div().mt_3().font_weight(FontWeight::BOLD).child("Requests"))
            .child(enter_options)
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child(format!("{} always sends.",super::actions::shortcut_label("sendRequest"))),
            );
        let diagnostics_opt_in = self
            .cache
            .get("get_app_settings")
            .and_then(|v| v["diagnosticsOptIn"].as_bool())
            .unwrap_or(false);
        let saving_diagnostics = self
            .pending
            .iter()
            .any(|job| job.command == "set_diagnostics_opt_in");
        let diagnostics_switch =
            crate::ui::switch("diagnostics-opt-in", diagnostics_opt_in, saving_diagnostics, cx);
        let diagnostics_switch = if saving_diagnostics {
            diagnostics_switch
        } else {
            diagnostics_switch.on_click(cx.listener(move |s, _, _, cx| {
                s.invoke(
                    "set_diagnostics_opt_in",
                    json!({"value": !diagnostics_opt_in}),
                    cx,
                );
            }))
        };
        content = content
            .child(div().mt_3().font_weight(FontWeight::BOLD).child("Diagnostics"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(crate::theme::SPACE_4))
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_SM))
                            .text_color(t.text)
                            .child("Crash and error reporting"),
                    )
                    .child(diagnostics_switch),
            )
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child("Off by default. Reports never include prompts, site content, keys, or file paths."),
            );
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
                .child(selectable_text(
                    "settings-crash-summary",
                    crash["summary"].as_str().unwrap_or("A previous session closed unexpectedly."),
                    window,
                    cx,
                ))
                .when_some(crash["body"].as_str().filter(|text| !text.is_empty()), |content, text| {
                    content.child(selectable_text("settings-crash-details", text, window, cx))
                })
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

    pub(super) fn appearance_settings_panel(
        &mut self,
        mut content: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let settings = self.cache.get("get_app_settings").cloned();
        let theme = settings
            .as_ref()
            .and_then(|v| v["editorTheme"].as_str())
            .unwrap_or("system")
            .to_owned();
        let saving = settings.is_none() || self.pending.iter().any(|job| job.command == "set_editor_theme");
        let theme_choices = [("system", "System"), ("light", "Light"), ("dark", "Dark")];
        let active_theme = theme_choices.iter().position(|(v, _)| theme == *v).unwrap_or(0);
        let (theme_handles, theme_disabled) = self.roving_handles(
            "settings-theme",
            &["system", "light", "dark"],
            active_theme,
            &[saving, saving, saving],
            cx,
        );
        let mut themes = crate::ui::segmented_track(cx).w_full();
        for (idx, (value, label)) in theme_choices.into_iter().enumerate() {
            let button = crate::ui::segmented_button(
                SharedString::from(format!("settings-theme-{value}")),
                label,
                theme == value,
                crate::theme::CONTROL_SM,
                cx,
            );
            let button = if saving {
                crate::ui::disabled(button).track_focus(&theme_handles[idx])
            } else {
                Self::attach_roving_keys(
                    button.on_click(cx.listener(move |s, _, _, cx| {
                        s.invoke("set_editor_theme", json!({"value":value}), cx);
                    })),
                    idx,
                    theme_handles.clone(),
                    theme_disabled.clone(),
                    move |s, target, _, cx| {
                        let next = theme_choices[target].0;
                        s.invoke("set_editor_theme", json!({"value": next}), cx);
                    },
                    cx,
                )
            };
            themes = themes.child(button);
        }
        content = content
            .child(div().font_weight(FontWeight::BOLD).child("Editor theme"))
            .child(themes);
        if crate::platform::supports_interface_size() {
            content = content.child(div().mt_3().font_weight(FontWeight::BOLD).child("Interface size"));
            content = self.interface_size_panel(content, cx);
        }
        content
    }

    pub(super) fn web_search_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        const OPTIONS: [(&str, &str); 4] = [
            ("automatic", "Automatic"),
            ("searxng", "My SearXNG"),
            ("firecrawl", "Firecrawl"),
            ("temporary", "Temporary SearXNG"),
        ];
        let t = crate::theme::tokens(cx);
        let pulling = self
            .pending
            .iter()
            .any(|job| job.command == "pull_temporary_web_search_image");
        let setting_up = self
            .pending
            .iter()
            .any(|job| job.command == "run_temporary_web_search_setup");
        let checking = self
            .pending
            .iter()
            .any(|job| job.command == "check_temporary_web_search");
        let saving_or_loading = self.pending.iter().any(|job| {
            matches!(
                job.command.as_str(),
                "get_web_search_settings" | "set_web_search_settings" | "remove_web_search_key"
            )
        });
        let temp_busy = pulling || setting_up || checking || saving_or_loading;
        content = content.child(div().min_w(px(0.)).text_sm().text_color(t.muted).child(
            "When a ready provider is configured, Requests (F / Ctrl+K) can search the web using queries issued by the AI model.",
        ));
        if let Some(error) = self.cache.get("web-search-settings-error").and_then(Value::as_str) {
            content = content.child(
                selectable_text("settings-search-error", error, window, cx)
                    .text_sm()
                    .text_color(t.danger),
            );
        }
        let Some(view) = self.cache.get("web-search-settings-view").cloned() else {
            return if saving_or_loading {
                content.child("Loading Web Search preferences…")
            } else {
                content.child(self.focusable_panel_button(
                    "web-search-reload",
                    "Try again",
                    false,
                    false,
                    |s, _, cx| {
                        s.invoke("get_web_search_settings", json!({}), cx);
                    },
                    cx,
                ))
            };
        };
        let saved = view["preferences"]["provider"].as_str().unwrap_or("automatic");
        let selected = self
            .cache
            .get("web-search-provider-draft")
            .and_then(Value::as_str)
            .unwrap_or(saved)
            .to_owned();
        let active_provider_idx = OPTIONS
            .iter()
            .position(|(id, _)| *id == selected)
            .unwrap_or(0);
        let provider_ids: Vec<&str> = OPTIONS.iter().map(|(id, _)| *id).collect();
        let provider_disabled = vec![saving_or_loading; OPTIONS.len()];
        let (provider_handles, provider_disabled_rc) = self.roving_handles(
            "web-search-provider",
            &provider_ids,
            active_provider_idx,
            &provider_disabled,
            cx,
        );
        let mut choices = div().flex().flex_wrap().gap_2();
        for (idx, (id, label)) in OPTIONS.into_iter().enumerate() {
            let select_provider = move |s: &mut Self, cx: &mut Context<Self>| {
                s.fields.reset("web-search-setting-key");
                s.cache.insert("web-search-provider-draft".into(), json!(id));
                s.cache.remove("web-search-settings-error");
                if id == "temporary" {
                    let has_status = s
                        .cache
                        .get("web-search-settings-view")
                        .and_then(|v| v.get("temporaryStatus"))
                        .is_some_and(|v| !v.is_null());
                    let already_working = s.pending.iter().any(|job| {
                        matches!(
                            job.command.as_str(),
                            "check_temporary_web_search"
                                | "pull_temporary_web_search_image"
                                | "run_temporary_web_search_setup"
                        )
                    });
                    if !has_status && !already_working {
                        s.invoke("check_temporary_web_search", json!({}), cx);
                    }
                }
                cx.notify();
            };
            let btn = self.panel_button(
                &format!("web-search-provider-{id}"),
                label,
                id == selected,
                saving_or_loading,
                move |s, _, cx| select_provider(s, cx),
                cx,
            );
            choices = choices.child(Self::attach_roving_keys(
                btn,
                idx,
                provider_handles.clone(),
                provider_disabled_rc.clone(),
                move |s, target, _, cx| {
                    let next_id = OPTIONS[target].0;
                    s.fields.reset("web-search-setting-key");
                    s.cache
                        .insert("web-search-provider-draft".into(), json!(next_id));
                    s.cache.remove("web-search-settings-error");
                    if next_id == "temporary" {
                        let has_status = s
                            .cache
                            .get("web-search-settings-view")
                            .and_then(|v| v.get("temporaryStatus"))
                            .is_some_and(|v| !v.is_null());
                        let already_working = s.pending.iter().any(|job| {
                            matches!(
                                job.command.as_str(),
                                "check_temporary_web_search"
                                    | "pull_temporary_web_search_image"
                                    | "run_temporary_web_search_setup"
                            )
                        });
                        if !has_status && !already_working {
                            s.invoke("check_temporary_web_search", json!({}), cx);
                        }
                    }
                    cx.notify();
                },
                cx,
            ));
        }
        content = content.child(choices);
        let temp_status = view.get("temporaryStatus").filter(|v| !v.is_null());
        let temp_state = temp_status
            .and_then(|s| s.get("state"))
            .and_then(Value::as_str);
        let description = match selected.as_str() {
            "searxng" => "Enter your instance’s base URL and enable JSON results on that instance.",
            "firecrawl" => "The API key is stored in your system credential vault, not in project files. Searches may use Firecrawl credits.",
            "temporary" => "Runs a temporary local SearXNG container for each search, then stops and removes it. Container engines and images are never installed or downloaded automatically.",
            _ => match view["automaticProvider"].as_str() {
                Some("searxng") => "Uses your preconfigured SearXNG endpoint.",
                Some("firecrawl") => "Uses your preconfigured Firecrawl key.",
                _ if view["automaticError"].as_str().is_some() => "Preconfigured search settings are invalid. Web search is off until fixed or another provider is saved.",
                _ => "Web search is off until you choose a provider above and click Save.",
            },
        };
        content = content.child(div().min_w(px(0.)).text_sm().text_color(t.muted).child(description));
        if selected != "temporary" && (pulling || setting_up) {
            content = content.child(
                div()
                    .min_w(px(0.))
                    .text_xs()
                    .text_color(t.muted)
                    .child("Temporary SearXNG setup is running in the background. Switch back to Temporary SearXNG to view progress or cancel."),
            );
        }
        if selected == "automatic"
            && let Some(auto_err) = view["automaticError"].as_str()
        {
            content = content.child(
                selectable_text("settings-search-automatic-error", auto_err, window, cx)
                    .text_sm()
                    .text_color(t.danger),
            );
        }
        if selected == "temporary" {
            if checking {
                content = content.child(
                    div()
                        .min_w(px(0.))
                        .text_sm()
                        .text_color(t.muted)
                        .child("Checking local Docker and Podman availability…"),
                );
            } else if pulling {
                content = content.child(
                    div()
                        .min_w(px(0.))
                        .text_sm()
                        .text_color(t.muted)
                        .child("Downloading SearXNG container image…"),
                );
            } else if setting_up {
                let active_label = self
                    .cache
                    .get("web-search-temporary-active-label")
                    .and_then(Value::as_str)
                    .map(|l| format!("{l}…"))
                    .unwrap_or_else(|| "Running Temporary SearXNG setup…".to_owned());
                content = content.child(
                    div()
                        .min_w(px(0.))
                        .text_sm()
                        .text_color(t.muted)
                        .child(active_label),
                );
            } else {
                if let Some(notice) = self
                    .cache
                    .get("web-search-temporary-notice")
                    .and_then(Value::as_str)
                {
                    content = content.child(
                        selectable_text("settings-search-temporary-notice", notice, window, cx)
                            .text_sm()
                            .text_color(t.text),
                    );
                }
                if let Some(message) = temp_status
                    .and_then(|s| s.get("message"))
                    .and_then(Value::as_str)
                {
                    let color = if temp_state == Some("ready") {
                        t.muted
                    } else {
                        t.danger
                    };
                    content = content.child(
                        selectable_text("settings-search-temporary-status", message, window, cx)
                            .text_sm()
                            .text_color(color),
                    );
                }
            }

            if !checking
                && !pulling
                && !setting_up
                && let Some(setup) = temp_status
                    .and_then(|s| s.get("setup"))
                    .filter(|v| v.is_object())
            {
                let mut setup_block = div()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_3))
                    .pt(px(crate::theme::SPACE_2))
                    .border_t_1()
                    .border_color(t.border_soft);
                if let Some(summary) = setup["summary"].as_str() {
                    setup_block = setup_block.child(
                        div()
                            .min_w(px(0.))
                            .text_sm()
                            .font_weight(crate::theme::WEIGHT_MEDIUM)
                            .text_color(t.text)
                            .child(summary.to_owned()),
                    );
                }
                if let Some(options) = setup["options"].as_array() {
                    for (opt_idx, option) in options.iter().enumerate() {
                        let Some(action_id) = option["id"].as_str().map(str::to_owned) else {
                            continue;
                        };
                        let title = option["title"].as_str().unwrap_or_default().to_owned();
                        let action_label = option["actionLabel"]
                            .as_str()
                            .unwrap_or("Set up")
                            .to_owned();
                        let source = option["source"].as_str().unwrap_or_default().to_owned();
                        let requirements = option["requirements"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned();
                        let privilege_note = option["privilegeNote"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned();
                        let command_hint = option["commandHint"].as_str().map(str::to_owned);
                        let primary = option["primary"] == true;
                        let secondary_id = option["secondaryActionId"].as_str().map(str::to_owned);
                        let secondary_label =
                            option["secondaryActionLabel"].as_str().map(str::to_owned);

                        let mut opt_row = div()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(crate::theme::SPACE_1));
                        if opt_idx > 0 {
                            opt_row = opt_row
                                .pt(px(crate::theme::SPACE_3))
                                .border_t_1()
                                .border_color(t.border_soft);
                        }
                        if !title.is_empty() {
                            opt_row = opt_row.child(
                                div()
                                    .min_w(px(0.))
                                    .text_sm()
                                    .font_weight(crate::theme::WEIGHT_MEDIUM)
                                    .text_color(t.text)
                                    .child(title),
                            );
                        }
                        if !source.is_empty() {
                            opt_row = opt_row.child(
                                div()
                                    .min_w(px(0.))
                                    .text_xs()
                                    .text_color(t.muted)
                                    .child(format!("Source: {source}")),
                            );
                        }
                        if !requirements.is_empty() {
                            opt_row = opt_row.child(
                                div()
                                    .min_w(px(0.))
                                    .text_xs()
                                    .text_color(t.muted)
                                    .child(format!("Requirements: {requirements}")),
                            );
                        }
                        if !privilege_note.is_empty() {
                            opt_row = opt_row.child(
                                div()
                                    .min_w(px(0.))
                                    .text_xs()
                                    .text_color(t.muted)
                                    .child(format!("Permissions: {privilege_note}")),
                            );
                        }
                        if let Some(cmd) = command_hint {
                            opt_row = opt_row.child(
                                selectable_text(
                                    SharedString::from(format!("settings-search-cmd-{opt_idx}")),
                                    &cmd,
                                    window,
                                    cx,
                                )
                                .text_xs()
                                .text_color(t.text),
                            );
                        }
                        let run_id = action_id.clone();
                        let run_label = action_label.clone();
                        let mut opt_buttons = div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .pt(px(crate::theme::SPACE_1))
                            .child(self.focusable_panel_button(
                                &format!("web-search-temporary-setup-{action_id}"),
                                &action_label,
                                primary,
                                temp_busy,
                                move |s, _, cx| {
                                    if s.pending.iter().any(|job| {
                                        matches!(
                                            job.command.as_str(),
                                            "run_temporary_web_search_setup"
                                                | "pull_temporary_web_search_image"
                                        )
                                    }) {
                                        return;
                                    }
                                    s.cache.remove("web-search-settings-error");
                                    s.cache.remove("web-search-temporary-notice");
                                    s.cache.insert(
                                        "web-search-temporary-active-label".into(),
                                        json!(run_label),
                                    );
                                    s.invoke(
                                        "run_temporary_web_search_setup",
                                        json!({ "action": run_id }),
                                        cx,
                                    );
                                },
                                cx,
                            ));
                        if let (Some(sec_id), Some(sec_label)) = (secondary_id, secondary_label) {
                            let run_sec_id = sec_id.clone();
                            let run_sec_label = sec_label.clone();
                            opt_buttons = opt_buttons.child(self.focusable_panel_button(
                                &format!("web-search-temporary-setup-{sec_id}-{opt_idx}"),
                                &sec_label,
                                false,
                                temp_busy,
                                move |s, _, cx| {
                                    if s.pending.iter().any(|job| {
                                        matches!(
                                            job.command.as_str(),
                                            "run_temporary_web_search_setup"
                                                | "pull_temporary_web_search_image"
                                        )
                                    }) {
                                        return;
                                    }
                                    s.cache.remove("web-search-settings-error");
                                    s.cache.remove("web-search-temporary-notice");
                                    s.cache.insert(
                                        "web-search-temporary-active-label".into(),
                                        json!(run_sec_label),
                                    );
                                    s.invoke(
                                        "run_temporary_web_search_setup",
                                        json!({ "action": run_sec_id }),
                                        cx,
                                    );
                                },
                                cx,
                            ));
                        }
                        opt_row = opt_row.child(opt_buttons);
                        setup_block = setup_block.child(opt_row);
                    }
                }
                if let Some(guidance) = setup["guidance"].as_str() {
                    setup_block = setup_block.child(
                        selectable_text("settings-search-temporary-guidance", guidance, window, cx)
                            .text_xs()
                            .text_color(t.muted),
                    );
                }
                content = content.child(setup_block);
            }

            let mut setup_actions = div().flex().flex_wrap().gap_2();
            if pulling {
                setup_actions = setup_actions.child(self.focusable_panel_button(
                    "web-search-temporary-cancel-pull",
                    "Cancel download",
                    false,
                    false,
                    |s, _, cx| {
                        s.invoke("cancel_temporary_web_search_setup", json!({}), cx);
                    },
                    cx,
                ));
            } else if setting_up {
                setup_actions = setup_actions.child(self.focusable_panel_button(
                    "web-search-temporary-cancel-setup",
                    "Cancel setup",
                    false,
                    false,
                    |s, _, cx| {
                        s.invoke("cancel_temporary_web_search_setup", json!({}), cx);
                    },
                    cx,
                ));
            } else {
                if temp_state == Some("needsImage") {
                    setup_actions = setup_actions.child(self.focusable_panel_button(
                        "web-search-temporary-pull",
                        "Download SearXNG image",
                        true,
                        temp_busy,
                        |s, _, cx| {
                            if s.pending.iter().any(|job| {
                                matches!(
                                    job.command.as_str(),
                                    "run_temporary_web_search_setup"
                                        | "pull_temporary_web_search_image"
                                )
                            }) {
                                return;
                            }
                            s.cache.remove("web-search-settings-error");
                            s.cache.remove("web-search-temporary-notice");
                            s.invoke("pull_temporary_web_search_image", json!({}), cx);
                        },
                        cx,
                    ));
                }
                setup_actions = setup_actions.child(self.focusable_panel_button(
                    "web-search-temporary-check",
                    "Check again",
                    false,
                    temp_busy,
                    |s, _, cx| {
                        s.cache.remove("web-search-settings-error");
                        s.cache.remove("web-search-temporary-notice");
                        s.invoke("check_temporary_web_search", json!({}), cx);
                    },
                    cx,
                ));
            }
            content = content.child(setup_actions);
        }
        if selected == "searxng" {
            content = content.child(self.fields.surface_input(
                "web-search-setting-url",
                "SearXNG URL",
                view["preferences"]["searxngUrl"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                FieldMode::Single,
                window,
                cx,
            ));
        }
        if selected == "firecrawl" {
            let saved_key = view["keySaved"] == true;
            if let Some(error) = view["vaultError"].as_str() {
                content = content.child(
                    selectable_text("settings-search-vault-error", error, window, cx)
                        .text_sm()
                        .text_color(t.danger),
                );
            }
            if saved_key || view["environmentFirecrawlKey"] == true {
                content = content.child(if saved_key {
                    "A Firecrawl key is saved. Leave this blank to keep it."
                } else {
                    "A Firecrawl key is configured at launch. Enter a key here to override it."
                });
            }
            content = content.child(self.fields.surface_input(
                "web-search-setting-key",
                "Firecrawl API key",
                "",
                FieldMode::Password,
                window,
                cx,
            ));
        }
        let save_disabled =
            saving_or_loading || (selected == "temporary" && (checking || pulling || setting_up));
        let mut preferences = view["preferences"].clone();
        preferences["provider"] = json!(selected);
        let mut buttons = div().flex().flex_wrap().gap_2().child(self.focusable_panel_button(
            "web-search-save",
            if save_disabled { "Please wait…" } else { "Save" },
            true,
            save_disabled,
            move |s, _, cx| {
                let mut preferences = preferences.clone();
                if preferences["provider"] == "searxng" {
                    preferences["searxngUrl"] = json!(s.fields.value("web-search-setting-url", cx));
                }
                let key = if preferences["provider"] == "firecrawl" {
                    let value = s.fields.value("web-search-setting-key", cx);
                    (!value.trim().is_empty()).then(|| value.trim().to_owned())
                } else {
                    None
                };
                s.fields.reset("web-search-setting-key");
                s.cache.remove("web-search-settings-error");
                s.invoke(
                    "set_web_search_settings",
                    json!({"preferences":preferences,"key":key}),
                    cx,
                );
            },
            cx,
        ));
        if selected == "firecrawl" && view["keySaved"] == true {
            buttons = buttons.child(self.focusable_panel_button(
                "web-search-remove-key",
                "Remove saved key",
                false,
                saving_or_loading,
                |s, _, cx| s.invoke("remove_web_search_key", json!({}), cx),
                cx,
            ));
        }
        let active_label = match saved {
            "automatic" => match view["automaticProvider"].as_str() {
                Some("searxng") => "Automatic (SearXNG)".to_owned(),
                Some("firecrawl") => "Automatic (Firecrawl)".to_owned(),
                _ => "Automatic (off)".to_owned(),
            },
            "temporary" => match temp_state {
                Some("ready") => {
                    let engine = temp_status
                        .and_then(|s| s.get("engine"))
                        .and_then(Value::as_str)
                        .map(|e| if e == "docker" { "Docker" } else { "Podman" })
                        .unwrap_or("local container engine");
                    format!("Temporary SearXNG (ready via {engine})")
                }
                _ => "Temporary SearXNG (not ready for Requests until local engine and image are ready)".to_owned(),
            },
            "searxng" => "My SearXNG".to_owned(),
            "firecrawl" => "Firecrawl".to_owned(),
            _ => "Automatic".to_owned(),
        };
        content.child(buttons).child(
            div()
                .min_w(px(0.))
                .text_sm()
                .text_color(t.muted)
                .child(format!("Saved provider: {active_label}")),
        )
    }

    pub(super) fn interface_size_panel(
        &mut self,
        mut content: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let settings = self.cache.get("get_app_settings").cloned();
        let selected = settings.as_ref().and_then(|settings| settings["editorUiScale"].as_u64());
        let saving = self.pending.iter().any(|job| job.command == "set_editor_ui_scale");
        let override_set = std::env::var_os("GPUI_X11_SCALE_FACTOR").is_some_and(|value| !value.is_empty());
        let needs_restart = settings.is_some() && !override_set && selected != self.applied_interface_size;
        let size_choices = [
            (None, "System default"),
            (Some(90), "90%"),
            (Some(110), "110%"),
            (Some(125), "125%"),
            (Some(150), "150%"),
        ];
        let active_size = size_choices.iter().position(|(v, _)| *v == selected).unwrap_or(0);
        let all_disabled = settings.is_none() || saving || override_set;
        let (size_handles, size_disabled) = self.roving_handles(
            "interface-size",
            &["100", "90", "110", "125", "150"],
            active_size,
            &[all_disabled; 5],
            cx,
        );
        let mut sizes = crate::ui::segmented_track(cx).w_full();
        for (idx, (value, label)) in size_choices.into_iter().enumerate() {
            let id = format!("interface-size-{}", value.unwrap_or(100));
            let button = crate::ui::segmented_button(
                SharedString::from(id),
                label,
                settings.is_some() && selected == value,
                crate::theme::CONTROL_SM,
                cx,
            );
            let button = if all_disabled {
                crate::ui::disabled(button).track_focus(&size_handles[idx])
            } else {
                Self::attach_roving_keys(
                    button.on_click(cx.listener(move |s, _, _, cx| {
                        s.invoke("set_editor_ui_scale", json!({"value":value}), cx);
                    })),
                    idx,
                    size_handles.clone(),
                    size_disabled.clone(),
                    move |s, target, _, cx| {
                        let next = size_choices[target].0;
                        s.invoke("set_editor_ui_scale", json!({"value": next}), cx);
                    },
                    cx,
                )
            };
            sizes = sizes.child(button);
        }
        content = content.child("The size is relative to your desktop scale and takes effect after restart.")
            .child(sizes);
        if override_set {
            content = content.child("Interface size is overridden by a launch environment setting.");
        } else if settings.is_none() {
            content = content.child("Loading saved size…");
        } else if saving {
            content = content.child("Saving interface size…");
        } else if needs_restart {
            let label = selected.map_or_else(|| "System default".into(), |size| format!("{size}%"));
            content = content
                .child(format!("{label} saved. Restart to apply it."))
                .child(self.button("restart-interface-size", "Restart to apply", |s, _, cx| {
                    s.flush_properties(cx);
                    s.cache.insert("restart-interface".into(), json!(true));
                    s.cache.remove("identity-unavailable");
                    s.invoke("get_identity_analysis", json!({}), cx);
                    s.modal = Some(Modal::Quit);
                    cx.notify();
                }, cx));
        } else {
            content = content.child("The saved size is applied in this window.");
        }
        content
    }

    pub(super) fn export_destination(&self) -> String {
        self.export_folders
            .get(&self.session.project().id.to_string())
            .cloned()
            .or_else(default_export_path)
            .unwrap_or_default()
    }

    pub(super) fn remember_export_folder(&mut self, path: String, cx: &mut Context<Self>) {
        self.export_folders.insert(self.session.project().id.to_string(), path);
        self.invoke(
            "set_export_folders",
            json!({"value":self.export_folders}),
            cx,
        );
        cx.notify();
    }

    pub(super) fn load_export_folders(&mut self, value: &Value) {
        let Some(folders) = value.get("exportFolders").and_then(Value::as_object) else {
            return;
        };
        self.export_folders = folders
            .iter()
            .filter_map(|(id, path)| Some((id.clone(), path.as_str()?.to_owned())))
            .collect();
    }

    pub(super) fn export_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Stateful<Div>, AnyElement) {
        let project = self.session.project().clone();
        let job = self.cache.get("export").cloned().unwrap_or_default();
        let raw_status = job["status"].as_str().unwrap_or_default();
        let stale_prepared = raw_status == "prepared"
            && job["baseRevision"]
                .as_u64()
                .is_some_and(|rev| rev != project.revision);
        let status = if stale_prepared { "stale" } else { raw_status };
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
        if !job.is_null() {
            let writing = prepared && sending && !preview_busy;
            let mut headline = div()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_3))
                .child(
                    div().font_weight(FontWeight::BOLD).child(if writing {
                        "Writing behaviour…".to_owned()
                    } else {
                        export_status_label(status).to_owned()
                    }),
                );
            let estimate = job["estimateUsd"].as_f64().unwrap_or(0.);
            if prepared && estimate > 0. {
                headline = headline.child(
                    div()
                        .text_color(t.muted)
                        .child(format!("{} estimate", money(estimate))),
                );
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
            for (index, warning) in job["warnings"].as_array().into_iter().flatten().enumerate() {
                if let Some(text) = warning.as_str().filter(|text| !text.is_empty()) {
                    card = card.child(
                        selectable_text(("export-warning-text", index), text, window, cx)
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.warning),
                    );
                }
            }
            let status_message = if stale_prepared {
                Some("The design changed since this export was prepared. Prepare it again.")
            } else {
                job["message"].as_str().filter(|text| !text.is_empty())
            };
            if !writing && let Some(message) = status_message {
                card = card.child(
                    selectable_text("export-status-text", message, window, cx).text_color(t.muted),
                );
            }
            if job["kind"] == "code" {
                let pages = job["pages"].as_array().map_or(0, Vec::len);
                let sizes = job["sizeCount"].as_u64().unwrap_or(0);
                let pointers = job["pointerCount"].as_u64().unwrap_or(0);
                let reused = job["reusedBehaviourCount"].as_u64().unwrap_or(0);
                let mut metrics = div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(crate::theme::SPACE_4))
                    .gap_y(px(crate::theme::SPACE_1))
                    .text_color(t.muted)
                    .child(format!("Export {}", counted(pages as u64, "boundary", "boundaries")))
                    .child(counted(sizes, "size", "sizes"))
                    .child(counted(pointers, "behaviour", "behaviours"));
                if reused > 0 {
                    metrics = metrics.child(format!(
                        "{} reused",
                        counted(reused, "behaviour", "behaviours")
                    ));
                }
                card = card.child(metrics);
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
                    card = card.child(
                        selectable_text("export-ai-notes-text", summary, window, cx).text_color(t.muted),
                    );
                }
            }
            if job["usage"].is_object() {
                let input = job["usage"]["inputTokens"].as_u64().unwrap_or(0);
                let output = job["usage"]["outputTokens"].as_u64().unwrap_or(0);
                let attempts = job["attempts"].as_array().map_or(0, Vec::len);
                let mut metrics = div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(crate::theme::SPACE_4))
                    .gap_y(px(crate::theme::SPACE_1))
                    .text_color(t.muted)
                    .child(format!("{} in", thousands(input)))
                    .child(format!("{} out tokens", thousands(output)));
                if attempts > 1 {
                    metrics = metrics.child(format!("{attempts} attempts"));
                }
                card = card.child(metrics);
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
                    for (index, page) in pages.into_iter().enumerate() {
                        let name = page["name"].as_str().unwrap_or("Boundary");
                        let file = page["file"]
                            .as_str()
                            .filter(|file| !file.is_empty())
                            .unwrap_or_else(|| page["output"].as_str().unwrap_or_default());
                        files = files.child(
                            selectable_text(
                                ("export-file-text", index),
                                &format!("{name} → {file}"),
                                window,
                                cx,
                            )
                            .text_color(t.muted),
                        );
                    }
                    card = card.child(files);
                }
            }
            content = content.child(card);
        }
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
                            crate::ui::select(&state, Some(px(84.)))
                                .small()
                                .h(px(crate::theme::CONTROL_MD))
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
                    .child(field_label("Folder", cx))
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
                                field_input(Input::new(&folder), crate::theme::CONTROL_MD, cx)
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
                selectable_text("export-error-text", error, window, cx)
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(t.danger),
            );
        }
        let included_any = project.pages.iter().any(|page| page.included);
        let has_slides = project
            .pages
            .iter()
            .any(|page| page.included && page.output == desegnos_core::OutputType::Slide);
        let has_slide_notes = slides_have_presenter_notes(&project);
        if has_slides {
            let pdf_mode = self
                .cache
                .get("export-pdf-mode")
                .and_then(Value::as_str)
                .unwrap_or(if cfg!(target_os = "linux") {
                    "pixel"
                } else {
                    "text"
                })
                .to_owned();
            let mode_row = self.field_choice(
                "export-pdf-mode",
                "PDF",
                Some(pdf_mode.as_str()),
                &[
                    ("pixel", "Pixel"),
                    ("vector", "Vector"),
                    ("text", "Text"),
                ],
                |s, value, cx| {
                    s.cache
                        .insert("export-pdf-mode".into(), json!(value));
                    cx.notify();
                },
                cx,
            );
            content = content.child(mode_row);
            if has_slide_notes {
                let include_notes = export_include_presenter_notes(&self.cache, &project);
                content = content.child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(crate::theme::SPACE_2))
                        .child(
                            div()
                                .text_size(px(crate::theme::TEXT_XS))
                                .text_color(t.text)
                                .child("Include presenter notes"),
                        )
                        .child(
                            crate::ui::switch(
                                "export-presenter-notes",
                                include_notes,
                                false,
                                cx,
                            )
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.cache.insert(
                                    "export-include-presenter-notes".into(),
                                    json!(!include_notes),
                                );
                                cx.notify();
                            })),
                        ),
                );
            }
        }
        let mut actions = div()
            .w_full()
            .flex()
            .flex_wrap()
            .gap(px(crate::theme::SPACE_2));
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
            let folder = crate::ui::button("open-export-folder", "Open folder", cx).on_click(
                cx.listener(move |s, _, _, cx| {
                    s.invoke(
                        "open_export_folder",
                        json!({"projectId":s.session.project().id,"path":path}),
                        cx,
                    );
                }),
            );
            actions = actions.child(browser).child(folder);
        }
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
                    let destination = s.export_destination();
                    if destination.is_empty() {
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
            let retry_prepare = status == "stale";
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
                        s.open_settings(SettingsSection::Ai, cx);
                    } else if retry_prepare {
                        s.cache.remove("export");
                        s.prepare_export(cx);
                    } else {
                        s.send_export(cx);
                    }
                }))
            };
            actions = actions.child(retry);
        }
        (content, actions.into_any_element())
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

    pub(super) fn brief_tabs(&self, cx: &Context<Self>) -> Div {
        self.brief_tab_row(false, cx)
    }

    pub(super) fn brief_dock_tabs(&self, cx: &Context<Self>) -> Div {
        self.brief_tab_row(true, cx)
    }

    fn brief_tab_row(&self, compact: bool, cx: &Context<Self>) -> Div {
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
            .items_center()
            .gap(px(2.))
            .when(!compact, |nav| {
                nav.flex_wrap()
                    .pt(px(crate::theme::SPACE_4))
                    .px(px(crate::theme::SPACE_5))
            })
            .border_b_1()
            .border_color(t.border_soft);
        let sections = [
            ("overview", "Overview"),
            ("brief", "Brief"),
            ("decisions", "Rules"),
            ("exceptions", "Exceptions"),
        ];
        for (index, (id, label)) in sections.into_iter().enumerate() {
            let handle = self.brief_handles[index].clone().tab_stop(tab == id);
            let click_handle = handle.clone();
            nav = nav.child(
                crate::ui::tab(
                    SharedString::from(format!("brief-tab-{id}")),
                    label,
                    tab == id,
                    cx,
                )
                .when(compact, |tab| {
                    tab.flex_grow()
                        .px(px(2.))
                        .text_size(px(crate::theme::TEXT_XS))
                        .justify_center()
                })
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
        let muted = crate::theme::tokens(cx).muted;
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
                    let record = decision_record(
                        decision.topic.clone(),
                        decision.value.clone(),
                        scope_label(&project, &decision.scope),
                        decision.protected.then_some("Fixed"),
                        cx,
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
                let entry = brief_form_frame(cx)
                    .child(crate::ui::section_label("Add an exception", cx))
                    .child(self.fields.surface_input(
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
                                    selectable_text(
                                        SharedString::from(format!("project-brief-text:{label}")),
                                        &value,
                                        window,
                                        cx,
                                    )
                                    .text_size(px(crate::theme::TEXT_SM)),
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
                        .child(selectable_text("project-brand-summary", &identity.summary, window, cx))
                        .child(
                            selectable_text(
                                "project-brand-source",
                                &format!("From {}", identity.source_name),
                                window,
                                cx,
                            )
                            .text_size(px(crate::theme::TEXT_SM))
                            .line_height(px(17.))
                            .text_color(muted),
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
                overview = overview.child(
                    crate::ui::button("review-latest-generation", "Request history", cx)
                        .child(crate::icons::icon("chevron-right", 14., muted))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.clear_request_history_selection();
                            s.show_panel("generation", cx);
                        })),
                );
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
        let field = if multiline {
            self.fields.input(key, label, value, mode, window, cx)
        } else {
            self.fields.surface_input(key, label, value, mode, window, cx)
        };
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
        project_scope_choices(self.session.project())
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
            .child(crate::ui::select(&state, None).w_full().disabled(disabled))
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
        let mut form = brief_form_frame(cx)
            .child(crate::ui::section_label(
                if decision.is_some() {
                    "Edit rule"
                } else {
                    "Add a rule"
                },
                cx,
            ));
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
                .flex_wrap()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .when(has_draft, |actions| {
                    actions.child(self.panel_button(
                        "brief-rule-discard",
                        "Discard draft",
                        false,
                        false,
                        |s, _, cx| s.discard_brief_rule(cx),
                        cx,
                    ))
                })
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

    pub(super) fn panel_button_focus_handle(&self, id: &str) -> Option<FocusHandle> {
        self.fields
            .segment_focus
            .get(&format!("panel-btn:{id}"))
            .cloned()
    }

    pub(super) fn restore_pending_retry_focus(
        &mut self,
        id: &str,
        disabled: bool,
        window: &mut Window,
    ) {
        if disabled {
            return;
        }
        if self
            .cache
            .get("pending-retry-focus")
            .and_then(Value::as_str)
            == Some(id)
        {
            self.cache.remove("pending-retry-focus");
            if let Some(handle) = self.panel_button_focus_handle(id) {
                window.focus(&handle);
            }
        }
    }

    pub(super) fn focusable_panel_button(
        &mut self,
        id: &str,
        label: &str,
        primary: bool,
        disabled: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let handle = self
            .fields
            .segment_focus
            .entry(format!("panel-btn:{id}"))
            .or_insert_with(|| cx.focus_handle());
        *handle = handle.clone().tab_stop(!disabled);
        let handle = handle.clone();
        let button = if primary {
            crate::ui::primary_button(id.to_owned(), label.to_owned(), cx)
        } else {
            crate::ui::button(id.to_owned(), label.to_owned(), cx)
        };
        let tracked = button.track_focus(&handle).tab_stop(!disabled);
        if disabled {
            crate::ui::disabled(tracked)
        } else {
            let action = std::rc::Rc::new(action);
            let click_action = action.clone();
            let click_handle = handle.clone();
            tracked
                .on_click(cx.listener(move |s, _, window, cx| {
                    window.focus(&click_handle);
                    click_action(s, window, cx);
                }))
                .on_key_down(cx.listener(move |s, e: &KeyDownEvent, window, cx| {
                    let mods = e.keystroke.modifiers;
                    if mods.control || mods.alt || mods.platform || mods.shift {
                        return;
                    }
                    let key = super::actions::normalized(&e.keystroke.key);
                    if matches!(key.as_str(), "enter" | "return" | "space") {
                        cx.stop_propagation();
                        action(s, window, cx);
                    }
                }))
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

fn project_scope_choices(project: &Project) -> Vec<ChoiceOption> {
    fn collect(elements: &[Element], boundary: &str, items: &mut Vec<ChoiceOption>) {
        for element in elements {
            items.push(ChoiceOption {
                label:format!("{boundary} · {}",element.label()),
                value:format!("element:{}",element.id),
            });
            collect(&element.children,boundary,items);
        }
    }
    let mut items=vec![ChoiceOption { label:"Whole project".into(),value:"project".into() }];
    for page in &project.pages {
        items.push(ChoiceOption { label:format!("Boundary: {}",page.name),value:format!("page:{}",page.id) });
        for layout in &page.sizes {
            let boundary=super::layers::boundary_label(page,layout);
            desegnos_core::with_editor_layout_elements(project,page,layout.id,|layers|
                collect(layers,&boundary,&mut items));
        }
    }
    items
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
                for layout in &page.sizes {
                    let label=if layout.document_source().is_some() {
                        desegnos_core::document_layer_projection(project,page.id,layout.id,*id)
                            .ok().map(|element| element.label())
                    } else { find_element(&layout.elements(),*id).map(|element| element.label()) };
                    if let Some(label)=label {
                        return format!("{} · {label}",super::layers::boundary_label(page,layout));
                    }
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

fn history_branch_rename_id(branch: &str) -> String {
    format!("history-rename-{branch}")
}

fn history_branch_delete_id(branch: &str) -> String {
    format!("history-delete-{branch}")
}

fn history_version_restore_id(id: &Value) -> String {
    match id.as_str() {
        Some(text) => format!("history-restore-{text}"),
        None => format!("history-restore-{id}"),
    }
}

impl AppView {
    pub(super) fn slide_deck_section(
        &mut self,
        page_id: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let project = self.session.project();
        let is_slide = project
            .page(page_id)
            .is_ok_and(|page| page.output == OutputType::Slide);
        if !is_slide {
            return div();
        }
        let settings = project.styles.slide_deck.clone();
        let show_slide_numbers = settings.show_slide_numbers;
        let selected_master = settings
            .master_page_id
            .map(|id| id.to_string())
            .unwrap_or_default();
        let stored_note = settings
            .presenter_notes
            .get(&page_id)
            .cloned()
            .unwrap_or_default();
        let mut master_options = vec![ChoiceOption {
            label: "None".into(),
            value: String::new(),
        }];
        for page in &project.pages {
            if page.output == OutputType::Slide {
                master_options.push(ChoiceOption {
                    label: page.name.clone(),
                    value: page.id.to_string(),
                });
            }
        }

        let open = self
            .cache
            .get("slide-deck-open")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let t = crate::theme::tokens(cx);

        let mut section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_2))
            .pt(px(crate::theme::SPACE_3))
            .mt(px(crate::theme::SPACE_2))
            .border_t_1()
            .border_color(t.border_soft)
            .child(
                div()
                    .id("slide-deck-section-toggle")
                    .w_full()
                    .h(px(crate::theme::CONTROL_SM))
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_2))
                    .cursor_pointer()
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                    .text_color(t.muted)
                    .child(if open {
                        icon("chevron-down", 12., t.muted)
                    } else {
                        icon("chevron-right", 12., t.muted)
                    })
                    .child("Slide deck")
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.cache.insert("slide-deck-open".into(), json!(!open));
                        cx.notify();
                    })),
            );

        if !open {
            return section;
        }

        let (master_state, fresh_master) = self.fields.labelled_choice(
            "slide-deck-master",
            master_options,
            &selected_master,
            window,
            cx,
        );
        if fresh_master {
            cx.subscribe_in(&master_state, window, |s, _, event, _, cx| {
                if let SelectEvent::Confirm(Some(value)) = event {
                    let next_master = if value.is_empty() {
                        None
                    } else {
                        Uuid::parse_str(value).ok()
                    };
                    let mut next = s.session.project().styles.slide_deck.clone();
                    if next.master_page_id != next_master {
                        next.master_page_id = next_master;
                        s.execute(Command::UpdateSlideDeck { settings: next }, cx);
                    }
                }
            })
            .detach();
        }

        let notes_key = format!("slide-deck-notes-{page_id}");
        let sync_key = format!("slide-deck-notes-sync-{page_id}");
        if self.cache.get(&sync_key).and_then(Value::as_str) != Some(stored_note.as_str()) {
            self.fields.reset(&notes_key);
            self.cache.insert(sync_key, json!(stored_note.clone()));
        }
        let fresh_notes = !self.fields.contains(&notes_key);
        let notes_state = self.fields.state(
            &notes_key,
            stored_note,
            FieldMode::Multiline,
            window,
            cx,
        );
        if fresh_notes {
            notes_state.update(cx, |input, cx| {
                input.set_placeholder("Notes for this slide", window, cx);
            });
            cx.subscribe_in(&notes_state, window, move |s, input, event, _, cx| {
                if matches!(event, InputEvent::Blur) {
                    let text = input.read(cx).value().to_string();
                    let mut next = s.session.project().styles.slide_deck.clone();
                    if text.trim().is_empty() {
                        next.presenter_notes.remove(&page_id);
                    } else {
                        next.presenter_notes.insert(page_id, text.clone());
                    }
                    if next != s.session.project().styles.slide_deck {
                        s.cache.insert(
                            format!("slide-deck-notes-sync-{page_id}"),
                            json!(if text.trim().is_empty() {
                                String::new()
                            } else {
                                text
                            }),
                        );
                        s.execute(Command::UpdateSlideDeck { settings: next }, cx);
                    }
                }
            })
            .detach();
        }

        section = section
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(crate::theme::SPACE_2))
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.text)
                            .child("Slide numbers"),
                    )
                    .child(
                        crate::ui::switch("slide-deck-numbers", show_slide_numbers, false, cx)
                            .on_click(cx.listener(move |s, _, _, cx| {
                                let mut next = s.session.project().styles.slide_deck.clone();
                                next.show_slide_numbers = !show_slide_numbers;
                                s.execute(Command::UpdateSlideDeck { settings: next }, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_1))
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child("Master slide"),
                    )
                    .child(crate::ui::props_select(&master_state, None, cx).w_full()),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_1))
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child("Presenter notes"),
                    )
                    .child(Input::new(&notes_state).small().h(px(72.)).w_full()),
            );

        section
    }
}

fn slides_have_presenter_notes(project: &Project) -> bool {
    project.pages.iter().any(|page| {
        page.included
            && page.output == OutputType::Slide
            && project
                .styles
                .slide_deck
                .presenter_notes
                .get(&page.id)
                .is_some_and(|note| !note.trim().is_empty())
    })
}

pub(super) fn export_include_presenter_notes(cache: &BTreeMap<String, Value>, project: &Project) -> bool {
    if !slides_have_presenter_notes(project) {
        return false;
    }
    cache
        .get("export-include-presenter-notes")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

#[cfg(test)]
fn escape_html_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
fn find_notes_pdf_browser() -> Option<std::path::PathBuf> {
    if let Ok(explicit) = std::env::var("DESEGNOS_BROWSER") {
        let path = std::path::PathBuf::from(explicit.trim());
        if path.is_file() {
            return Some(path);
        }
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for candidate in [
            "chromium",
            "chromium-browser",
            "google-chrome",
            "google-chrome-stable",
            "microsoft-edge",
            "msedge",
            "chrome",
        ] {
            for dir in std::env::split_paths(&path_var) {
                let p = dir.join(candidate);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    for path in [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    ] {
        let p = std::path::PathBuf::from(path);
        if p.is_file() {
            return Some(p);
        }
    }
    #[cfg(target_os = "windows")]
    for path in [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ] {
        let p = std::path::PathBuf::from(path);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
fn presenter_notes_html(project: &Project, slides: &[&desegnos_core::Page]) -> String {
    let total = slides.len();
    let mut sections = String::new();
    for (index, page) in slides.iter().enumerate() {
        let note = project
            .styles
            .slide_deck
            .presenter_notes
            .get(&page.id)
            .map(|text| text.trim())
            .filter(|text| !text.is_empty())
            .unwrap_or("No presenter notes.");
        let heading = format!("Slide {} / {} - {}", index + 1, total, page.name);
        sections.push_str(&format!(
            "<section class=\"slide\"><h1>{}</h1><div class=\"note\">{}</div></section>\n",
            escape_html_text(&heading),
            escape_html_text(note),
        ));
    }
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>\
         @page {{ size: letter; margin: 18mm; }}\
         body {{ font-family: system-ui, -apple-system, \"Noto Sans\", \"Noto Sans CJK JP\", \"Noto Sans CJK SC\", \"DejaVu Sans\", sans-serif; font-size: 11pt; line-height: 1.5; color: #111; margin: 0; }}\
         .slide {{ break-before: page; page-break-before: always; }}\
         .slide:first-child {{ break-before: auto; page-break-before: auto; }}\
         h1 {{ font-size: 14pt; font-weight: 600; margin: 0 0 12pt; }}\
         .note {{ white-space: pre-wrap; overflow-wrap: anywhere; }}\
         </style></head><body>{sections}</body></html>"
    )
}

#[cfg(test)]
fn path_to_file_url(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|u| format!(r"\\{u}"))
        .or_else(|| raw.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or_else(|| raw.into_owned());
    let normalized = stripped.replace('\\', "/");
    let mut encoded = String::with_capacity(normalized.len() + 8);
    if normalized.starts_with('/') {
        encoded.push_str("file://");
    } else {
        encoded.push_str("file:///");
    }
    for byte in normalized.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                encoded.push(byte as char);
            }
            _ => {
                use std::fmt::Write as _;
                let _ = write!(&mut encoded, "%{byte:02X}");
            }
        }
    }
    encoded
}

#[cfg(test)]
fn render_presenter_notes_html_to_pdf(
    project: &Project,
    slides: &[&desegnos_core::Page],
    browser: &std::path::Path,
) -> std::result::Result<Vec<u8>, String> {
    let html = presenter_notes_html(project, slides);
    let temp_dir = std::env::temp_dir().join(format!("desegnos-notes-pdf-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&temp_dir)
        .map_err(|e| format!("Could not prepare presenter notes export folder: {e}"))?;
    let html_path = temp_dir.join("notes.html");
    let pdf_path = temp_dir.join("notes.pdf");
    let result = (|| -> std::result::Result<Vec<u8>, String> {
        std::fs::write(&html_path, html)
            .map_err(|e| format!("Could not stage presenter notes HTML: {e}"))?;
        let url = path_to_file_url(&html_path);
        let output = std::process::Command::new(browser)
            .args([
                "--headless=new",
                "--disable-gpu",
                "--no-first-run",
                "--no-default-browser-check",
                "--no-pdf-header-footer",
                &format!("--print-to-pdf={}", pdf_path.display()),
                &url,
            ])
            .output()
            .map_err(|e| format!("Could not run headless browser for presenter notes PDF: {e}"))?;
        if !output.status.success() || !pdf_path.is_file() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "Presenter notes PDF export failed: {}",
                stderr.trim()
            ));
        }
        std::fs::read(&pdf_path)
            .map_err(|e| format!("Could not read generated presenter notes PDF: {e}"))
    })();
    let _ = std::fs::remove_dir_all(&temp_dir);
    result
}

#[cfg(test)]
fn build_presenter_notes_pdf_with_browser(
    project: &Project,
    browser: Option<&std::path::Path>,
) -> std::result::Result<Option<Vec<u8>>, String> {
    if !slides_have_presenter_notes(project) {
        return Ok(None);
    }
    let slides: Vec<&desegnos_core::Page> = desegnos_core::slide_order(project)
        .into_iter()
        .filter(|page| page.included && page.output == OutputType::Slide)
        .collect();
    if slides.is_empty() {
        return Ok(None);
    }
    let Some(browser) = browser else {
        return Err(
            "Presenter notes PDF export requires Chromium, Chrome, or Edge on PATH (or DESEGNOS_BROWSER)."
                .into(),
        );
    };
    render_presenter_notes_html_to_pdf(project, &slides, browser).map(Some)
}

#[cfg(test)]
fn build_presenter_notes_pdf(project: &Project) -> std::result::Result<Option<Vec<u8>>, String> {
    let browser = find_notes_pdf_browser();
    build_presenter_notes_pdf_with_browser(project, browser.as_deref())
}

#[cfg(test)]
mod tests {
    use super::{
        compact_version_label, decode_scope, encode_scope, history_branch_delete_id,
        history_branch_rename_id, history_version_restore_id, is_folder_path,
    };
    use desegnos_core::Scope;
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn decisions_can_choose_and_display_named_children_of_document_layers() {
        use desegnos_core::{Appearance,CanvasTemplate,PageCode,Project};
        let mut project=Project::untitled("Scoped decisions".into(),Appearance::Light,CanvasTemplate::Website).unwrap();
        let parent=Uuid::new_v4();
        let child=Uuid::new_v4();
        let phone=Uuid::new_v4();
        project.pages[0].sizes[0].replace_file_code(Some(PageCode { html:format!(
            r#"<main><div data-d="{parent}" data-d-name="Details"><span data-d="{child}" data-d-name="Desktop caption">Caption</span></div></main>"#
        ),css:String::new(),js:String::new() }.into()));
        let second=project.pages[0].sizes.len()-1;
        project.pages[0].sizes[second].replace_file_code(Some(PageCode { html:format!(
            r#"<main><span data-d="{phone}" data-d-name="Phone caption">Caption</span></main>"#
        ),css:String::new(),js:String::new() }.into()));
        project.validate_scope(&Scope::Element(child)).unwrap();
        let items=super::project_scope_choices(&project);
        assert!(items.iter().any(|item| item.value==format!("element:{child}") && item.label.ends_with("Desktop caption")));
        assert!(items.iter().any(|item| item.value==format!("element:{phone}") && item.label.ends_with("Phone caption")));
        assert!(super::scope_label(&project,&Scope::Element(child)).ends_with("Desktop caption"));
        assert!(super::scope_label(&project,&Scope::Element(phone)).ends_with("Phone caption"));
    }

    #[test]
    fn version_history_captions_compact_combined_and_legacy_labels() {
        let cases = [
            (
                "Transformed items, Undid a change, Changed elements, Moved elements",
                "Multiple edits",
            ),
            ("AI inline edit", "Request"),
            ("AI edit", "Request"),
            ("   Undid a change   ", "Undo"),
            ("Unsaved changes", "Unsaved changes"),
            ("Client review with longer title", "Client review"),
            ("Révision　finale très longue", "Révision finale"),
            (" ", "Saved"),
        ];
        for (stored, visible) in cases {
            assert_eq!(compact_version_label(stored), visible);
        }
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
    fn version_history_row_action_ids_are_unique_per_branch_and_version() {
        assert_ne!(
            history_branch_rename_id("Main"),
            history_branch_rename_id("Exploration")
        );
        assert_ne!(
            history_branch_delete_id("Main"),
            history_branch_delete_id("Exploration")
        );
        assert_eq!(history_branch_rename_id("Main"), "history-rename-Main");
        assert_eq!(history_branch_delete_id("Main"), "history-delete-Main");

        let v1 = json!("ver-1");
        let v2 = json!("ver-2");
        let v3 = json!(42);
        assert_ne!(
            history_version_restore_id(&v1),
            history_version_restore_id(&v2)
        );
        assert_eq!(history_version_restore_id(&v1), "history-restore-ver-1");
        assert_eq!(history_version_restore_id(&v3), "history-restore-42");
    }

    #[test]
    fn presenter_notes_pdf_export_defaults_on_and_includes_slide_notes_only() {
        use super::{
            build_presenter_notes_pdf, export_include_presenter_notes, slides_have_presenter_notes,
        };
        use desegnos_core::{Appearance, CanvasTemplate, OutputType, Project};
        use std::collections::BTreeMap;

        let mut project =
            Project::untitled("Deck".into(), Appearance::Light, CanvasTemplate::SlideDeck).unwrap();
        let slide_one = project.pages[0].id;
        let slide_two = project.pages[1].id;
        let mut web_page = project.pages[0].clone();
        web_page.id = Uuid::new_v4();
        web_page.name = "Webpage".into();
        web_page.output = OutputType::Webpage;
        let web_id = web_page.id;
        project.pages.push(web_page);

        let mut cache = BTreeMap::new();
        assert!(!slides_have_presenter_notes(&project));
        assert!(!export_include_presenter_notes(&cache, &project));
        assert_eq!(build_presenter_notes_pdf(&project).unwrap(), None);

        project
            .styles
            .slide_deck
            .presenter_notes
            .insert(web_id, "Ignored web note".into());
        assert!(!slides_have_presenter_notes(&project));

        project
            .styles
            .slide_deck
            .presenter_notes
            .insert(slide_one, "Open with Q4 retention numbers (up 18%).".into());
        project
            .styles
            .slide_deck
            .presenter_notes
            .insert(slide_two, "Highlight roadmap milestones.".into());

        assert!(slides_have_presenter_notes(&project));
        assert!(export_include_presenter_notes(&cache, &project));

        cache.insert("export-include-presenter-notes".into(), json!(false));
        assert!(!export_include_presenter_notes(&cache, &project));

        let slides: Vec<&desegnos_core::Page> = desegnos_core::slide_order(&project)
            .into_iter()
            .filter(|page| page.included && page.output == desegnos_core::OutputType::Slide)
            .collect();
        let html = super::presenter_notes_html(&project, &slides);
        assert!(html.contains("Open with Q4 retention numbers (up 18%)."));
        assert!(html.contains("Highlight roadmap milestones."));
        assert!(!html.contains("Ignored web note"));

        if let Some(browser) = super::find_notes_pdf_browser() {
            let pdf = super::build_presenter_notes_pdf_with_browser(&project, Some(&browser))
                .expect("notes pdf result")
                .expect("notes pdf bytes");
            assert!(pdf.starts_with(b"%PDF-"));
            let raw = String::from_utf8_lossy(&pdf);
            assert!(raw.contains("%%EOF"));

            let temp_dir =
                std::env::temp_dir().join(format!("desegnos-notes-test-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&temp_dir).unwrap();
            let pdf_path = temp_dir.join("notes.pdf");
            std::fs::write(&pdf_path, &pdf).unwrap();
            if let Ok(out) = std::process::Command::new("pdftotext")
                .args([pdf_path.to_str().unwrap(), "-"])
                .output()
                && out.status.success()
            {
                let extracted = String::from_utf8_lossy(&out.stdout);
                assert!(
                    extracted.contains("Open with Q4 retention numbers (up 18%)."),
                    "{extracted}"
                );
                assert!(
                    extracted.contains("Highlight roadmap milestones."),
                    "{extracted}"
                );
                assert!(!extracted.contains("Ignored web note"), "{extracted}");
            }
            let _ = std::fs::remove_dir_all(&temp_dir);
        }
    }

    #[test]
    fn presenter_notes_pdf_preserves_unicode_and_paginates_long_notes() {
        use super::build_presenter_notes_pdf_with_browser;
        use desegnos_core::{Appearance, CanvasTemplate, Project};

        let mut project =
            Project::untitled("Deck".into(), Appearance::Light, CanvasTemplate::SlideDeck).unwrap();
        project.pages.truncate(1);
        let slide_id = project.pages[0].id;

        let mut note = String::from("Café 日本語");
        for i in 1..=42 {
            note.push_str(&format!("\nLine {i:02}"));
        }
        project
            .styles
            .slide_deck
            .presenter_notes
            .insert(slide_id, note);

        let missing_err = build_presenter_notes_pdf_with_browser(&project, None)
            .expect_err("missing browser must return an explicit error");
        assert!(missing_err.contains("Chromium"), "{missing_err}");

        let slides: Vec<&desegnos_core::Page> = project.pages.iter().collect();
        let html = super::presenter_notes_html(&project, &slides);
        assert!(html.contains("Café 日本語"));
        assert!(html.contains("Line 42"));
        assert!(html.contains("break-before: page"));

        let Some(browser) = super::find_notes_pdf_browser() else {
            return;
        };
        let pdf = build_presenter_notes_pdf_with_browser(&project, Some(&browser))
            .expect("notes pdf result")
            .expect("notes pdf bytes");
        assert!(pdf.starts_with(b"%PDF-"));

        let temp_dir = std::env::temp_dir().join(format!("desegnos-notes-uni-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let pdf_path = temp_dir.join("notes.pdf");
        std::fs::write(&pdf_path, &pdf).unwrap();

        if let Ok(out) = std::process::Command::new("pdftotext")
            .args([pdf_path.to_str().unwrap(), "-"])
            .output()
            && out.status.success()
        {
            let extracted = String::from_utf8_lossy(&out.stdout);
            assert!(
                extracted.contains("Café") && extracted.contains("日本語"),
                "pdftotext must preserve Unicode: {extracted}"
            );
            assert!(
                extracted.contains("Line 42"),
                "pdftotext must include final line 42: {extracted}"
            );
            if let Ok(fonts) = std::process::Command::new("pdffonts")
                .arg(&pdf_path)
                .output()
                && fonts.status.success()
            {
                let font_table = String::from_utf8_lossy(&fonts.stdout);
                let data_rows: Vec<&str> = font_table
                    .lines()
                    .skip(2)
                    .filter(|l| !l.trim().is_empty())
                    .collect();
                assert!(!data_rows.is_empty(), "expected embedded fonts in PDF:\n{font_table}");
                for row in &data_rows {
                    assert!(
                        row.contains(" yes "),
                        "every PDF font must be embedded for Poppler rendering:\n{font_table}"
                    );
                }
            }
            let prefix = temp_dir.join("page");
            if let Ok(render) = std::process::Command::new("pdftoppm")
                .args([
                    "-png",
                    "-r",
                    "120",
                    pdf_path.to_str().unwrap(),
                    prefix.to_str().unwrap(),
                ])
                .output()
                && render.status.success()
            {
                let pngs: Vec<_> = std::fs::read_dir(&temp_dir)
                    .unwrap()
                    .filter_map(|e| e.ok())
                    .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("png"))
                    .collect();
                assert!(
                    pngs.len() >= 2,
                    "43 lines must paginate across at least 2 rendered pages, got {}",
                    pngs.len()
                );
            }
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
