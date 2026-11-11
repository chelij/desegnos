use super::*;
impl AppView {
    pub(super) fn render_home(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut body = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(chrome_color(0xf5f5f5, cx))
            .text_color(chrome_color(0x1e1e1e, cx))
            .text_size(px(13.))
            .font_family("Liberation Sans")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_key_up(cx.listener(Self::key_up));
        body = body.child(
            div()
                .h(px(56.))
                .px_6()
                .bg(chrome_color(0xffffff, cx))
                .border_b_1()
                .border_color(chrome_color(0xe6e6e6, cx))
                .flex()
                .items_center()
                .gap_4()
                .child(
                    div()
                        .text_size(px(20.))
                        .font_weight(FontWeight::BOLD)
                        .child("desegnos"),
                )
                .child(div().flex_1())
                .child(self.button(
                    "home-ai",
                    "AI settings",
                    |s, _, cx| {
                        s.panel = Some("ai");
                        cx.notify();
                    },
                    cx,
                ))
                .child(self.button(
                    "home-settings",
                    "Settings",
                    |s, _, cx| s.show_panel("settings", cx),
                    cx,
                ))
                .child(self.button("home-open", "Open project…", |s, w, cx| s.open(w, cx), cx)),
        );
        if self.workspace["project"].is_object() {
            body = body.child(self.button(
                "back-to-canvas",
                "Back to canvas",
                |s, w, cx| {
                    s.home = false;
                    w.focus(&s.focus);
                    cx.notify();
                },
                cx,
            ));
        }
        let mut content = div()
            .id("home-content")
            .flex_1()
            .overflow_y_scroll()
            .p_6()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .text_size(px(24.))
                    .font_weight(FontWeight::BOLD)
                    .child("New project"),
            );
        let mut templates = div().flex().gap_4();
        for (template, label) in [
            (CanvasTemplate::Website, "Website"),
            (CanvasTemplate::AppScreen, "App screen"),
            (CanvasTemplate::SlideDeck, "Slide deck"),
            (CanvasTemplate::SocialImage, "Social image"),
        ] {
            templates = templates.child(
                div()
                    .id(SharedString::from(format!("new-{label}")))
                    .w(px(190.))
                    .h(px(126.))
                    .p_4()
                    .bg(chrome_color(0xffffff, cx))
                    .border_1()
                    .border_color(chrome_color(0xd4d4d4, cx))
                    .rounded_md()
                    .flex()
                    .items_end()
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(0x0d99ff)))
                    .child(label)
                    .on_click(cx.listener(move |s, _, _, cx| s.new_project(template, cx))),
            );
        }
        content = content.child(templates).child(self.button(
            "new-blank",
            "Blank canvas",
            |s, _, cx| s.new_project(CanvasTemplate::Blank, cx),
            cx,
        ));
        let recoveries = self.workspace["recoveries"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for recovery in recoveries {
            let id = recovery["projectId"].clone();
            let discard_id = id.clone();
            let name = recovery["name"].as_str().unwrap_or("Untitled").to_owned();
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(format!("Recover {name}"))
                    .child(self.button(
                        &format!("dismiss-recovery-{discard_id}"),
                        "Discard",
                        move |s, _, cx| {
                            s.modal = Some(Modal::Confirm {
                                title: "Discard this recovered draft?".into(),
                                command: "dismiss_recovery".into(),
                                args: json!({"projectId":discard_id}),
                            });
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(self.button(
                        &format!("recover-{id}"),
                        "Recover",
                        move |s, _, cx| s.invoke("recover_project", json!({"projectId":id}), cx),
                        cx,
                    )),
            );
        }
        content = content.child(
            div()
                .text_size(px(18.))
                .font_weight(FontWeight::BOLD)
                .child("Recent projects"),
        );
        let recent = self
            .cache
            .get("get_recent_projects")
            .and_then(|v| v["projects"].as_array())
            .cloned()
            .unwrap_or_default();
        for project in recent {
            let path = project["path"].clone();
            let title = project["name"].as_str().unwrap_or("Untitled").to_owned();
            let pinned = project["pinned"].as_bool().unwrap_or(false);
            let pinpath = path.clone();
            let forget_path = path.clone();
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(self.button(
                        &format!("recent-{path}"),
                        &title,
                        move |s, _, cx| s.invoke("open_recent_project", json!({"path":path}), cx),
                        cx,
                    ))
                    .child(self.button(
                        &format!("forget-{forget_path}"),
                        "Forget",
                        move |s, _, cx| {
                            s.invoke("forget_recent_project", json!({"path":forget_path}), cx)
                        },
                        cx,
                    ))
                    .child(self.button(
                        &format!("pin-{pinpath}"),
                        if pinned { "Unpin" } else { "Pin" },
                        move |s, _, cx| {
                            s.invoke(
                                "set_recent_project_pin",
                                json!({"path":pinpath,"pinned":!pinned}),
                                cx,
                            )
                        },
                        cx,
                    )),
            );
        }
        body = body.child(content);
        self.render_overlay(body, window, cx)
    }
    pub(super) fn render_overlay(
        &mut self,
        root: Div,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut root = root;
        if let Some(error) = &self.error {
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(28.))
                    .left(px(60.))
                    .right(px(280.))
                    .p_3()
                    .bg(chrome_color(0xffeeee, cx))
                    .text_color(chrome_color(0x9a2424, cx))
                    .child(error.clone())
                    .child(self.button(
                        "dismiss-error",
                        "Dismiss",
                        |s, _, cx| {
                            s.error = None;
                            cx.notify();
                        },
                        cx,
                    )),
            );
        }
        if let Some(panel) = self.panel {
            root = root.child(self.render_panel(panel, window, cx));
        }
        if let Some(modal) = self.modal.clone() {
            let mut dialog = div()
                .w(px(520.))
                .max_h(px(720.))
                .p_5()
                .flex()
                .flex_col()
                .gap_4()
                .bg(chrome_color(0xffffff, cx))
                .border_1()
                .border_color(chrome_color(0xd4d4d4, cx))
                .rounded_md();
            match modal {
                Modal::Save => {
                    dialog = dialog
                        .child("Save project")
                        .child(self.fields.input(
                            "save-name",
                            "Name",
                            self.session.project().name.clone(),
                            FieldMode::Single,
                            window,
                            cx,
                        ))
                        .child(self.button(
                            "choose-save-location",
                            "Choose location…",
                            |s, _, cx| {
                                let name = s.fields.value("save-name", cx);
                                s.invoke("pick_project_save_path", json!({"name":name}), cx);
                            },
                            cx,
                        ))
                        .child(self.button("save-named", "Save", |s, _, cx| s.save_named(cx), cx));
                }
                Modal::SaveConflict(conflict) => {
                    dialog = dialog.child("The project file changed").child(
                        conflict["message"]
                            .as_str()
                            .unwrap_or("Choose how to save.")
                            .to_owned(),
                    );
                    let token = conflict["token"].clone();
                    dialog = dialog.child(self.button(
                        "save-conflict-copy",
                        "Save a copy",
                        move |s, _, cx| {
                            s.invoke(
                                "resolve_save_conflict",
                                json!({"token":token,"choice":"copy"}),
                                cx,
                            )
                        },
                        cx,
                    ));
                    if conflict["canReplace"] == true {
                        let token = conflict["token"].clone();
                        dialog = dialog.child(self.button(
                            "save-conflict-replace",
                            "Replace file",
                            move |s, _, cx| {
                                s.invoke(
                                    "resolve_save_conflict",
                                    json!({"token":token,"choice":"replace"}),
                                    cx,
                                )
                            },
                            cx,
                        ));
                    }
                }
                Modal::Quit => {
                    let updating = self.cache.contains_key("update-version");
                    let installing = self.pending.iter().any(|p| p.command == "install_update");
                    if installing {
                        let progress = self
                            .cache
                            .get("update-progress")
                            .cloned()
                            .unwrap_or_default();
                        dialog = dialog.child(if progress["installing"] == true {
                            "Installing update…".to_owned()
                        } else if let Some(percent) = progress["percent"].as_u64() {
                            format!("Downloading update… {percent}%")
                        } else {
                            "Downloading update…".to_owned()
                        });
                    } else {
                        dialog = dialog
                            .child(if updating {
                                "Install update and restart?"
                            } else {
                                "Close Desegnos?"
                            })
                            .child("Your open projects can be saved or kept for recovery.")
                            .child(self.button(
                                "save-all-close",
                                if updating {
                                    "Save all and install"
                                } else {
                                    "Save all and close"
                                },
                                |s, _, cx| {
                                    s.flush_properties(cx);
                                    s.cache.insert("quit-save-after-flush".into(), json!(true));
                                    s.invoke("get_workspace", json!({}), cx);
                                },
                                cx,
                            ))
                            .child(self.button(
                                "close-with-recovery",
                                if updating {
                                    "Install and keep recovery"
                                } else {
                                    "Close and keep recovery"
                                },
                                |s, _, cx| {
                                    s.flush_properties(cx);
                                    s.cache.insert("quit-after-flush".into(), json!(true));
                                    s.invoke("get_workspace", json!({}), cx);
                                },
                                cx,
                            ));
                    }
                }
                Modal::UpdateInstalled => {
                    dialog = dialog.child("Update installed").child(self.button(
                        "restart-updated-editor",
                        "Restart Desegnos",
                        |s, _, cx| s.restart_updated_editor(cx),
                        cx,
                    ));
                }
                Modal::CloseProject(id) => {
                    let save_id = id.clone();
                    dialog = dialog
                        .child("Save changes before closing?")
                        .child(self.button(
                            "save-close-project",
                            "Save and close",
                            move |s, _, cx| {
                                s.cache.insert("close-after-save".into(), json!(save_id));
                                if s.session.project().id.to_string() == save_id {
                                    s.save(cx);
                                } else {
                                    s.invoke("switch_project", json!({"projectId":save_id}), cx);
                                }
                            },
                            cx,
                        ))
                        .child(self.button(
                            "discard-project",
                            "Discard",
                            move |s, _, cx| {
                                s.invoke(
                                    "close_project",
                                    json!({"projectId":id,"discard":true}),
                                    cx,
                                )
                            },
                            cx,
                        ));
                }
                Modal::GenerationReview => {
                    let job = self.cache.get("generation").cloned().unwrap_or_default();
                    let id = job["jobId"].clone();
                    dialog = dialog
                        .child("Generate design")
                        .child(format!(
                            "Estimated cost: ${:.4}",
                            job["estimateUsd"].as_f64().unwrap_or(0.)
                        ))
                        .child(self.button(
                            "start-generation",
                            "Generate",
                            move |s, _, cx| {
                                if let Some(retry) = s.cache.remove("retry-generation") {
                                    s.invoke("retry_generation", json!({"jobId":retry}), cx);
                                } else {
                                    s.invoke("start_generation", json!({"jobId":id}), cx);
                                }
                            },
                            cx,
                        ));
                }
                Modal::ExportReview => {
                    let job = self.cache.get("export").cloned().unwrap_or_default();
                    let id = job["jobId"].clone();
                    dialog = dialog
                        .child(if job["kind"] == "comment" {
                            "Update comment from code"
                        } else {
                            "Build export"
                        })
                        .child(job["message"].as_str().unwrap_or("").to_owned())
                        .child(format!(
                            "Estimated cost: ${:.4}",
                            job["estimateUsd"].as_f64().unwrap_or(0.)
                        ))
                        .child(self.button(
                            "start-export",
                            "Continue",
                            move |s, _, cx| s.invoke("start_export", json!({"jobId":id}), cx),
                            cx,
                        ));
                }
                Modal::Confirm {
                    title,
                    command,
                    args,
                } => {
                    dialog = dialog.child(title).child(self.button(
                        "confirm-operation",
                        "Continue",
                        move |s, _, cx| {
                            s.modal = None;
                            s.invoke(&command, args.clone(), cx);
                        },
                        cx,
                    ));
                }
            }
            if !matches!(self.modal, Some(Modal::UpdateInstalled))
                && !self.pending.iter().any(|p| p.command == "install_update")
            {
                dialog = dialog.child(self.button(
                    "cancel-dialog",
                    "Cancel",
                    |s, _, cx| {
                        s.modal = None;
                        s.cache.remove("quit-save-queue");
                        s.cache.remove("quit-save-after-flush");
                        s.cache.remove("quit-after-flush");
                        s.cache.remove("update-version");
                        s.cache.remove("close-after-save");
                        s.cache.remove("retry-generation");
                        s.cache.remove("playing-preview");
                        cx.notify();
                    },
                    cx,
                ));
            }
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x00000055))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(dialog),
            );
        }
        if self.choosing_file() {
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x00000022))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            );
        }
        root
    }
    fn render_panel(
        &mut self,
        panel: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut body = div()
            .id("workspace-panel")
            .absolute()
            .right(px(12.))
            .top(px(52.))
            .bottom(px(36.))
            .w(px(520.))
            .bg(chrome_color(0xffffff, cx))
            .border_1()
            .border_color(chrome_color(0xd4d4d4, cx))
            .rounded_md()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .child(match panel {
                        "ai" => "AI settings",
                        "generation" => "Generations",
                        "history" => "History",
                        "menu" => "Menu",
                        "export" => "Export",
                        "request" => "Request",
                        "import" => "Import",
                        "project" => "Project",
                        "grid" => "Grid",
                        "rules" => "Design rules",
                        "settings" => "Settings",
                        "help" => "Keyboard shortcuts",
                        "updates" => "Updates",
                        "layout" => "Layout",
                        "styles" => "Styles",
                        "palette" => "Commands",
                        "edit" => "Edit and arrange",
                        "views" => "Saved views",
                        "insert" => "Insert",
                        "assets" => "Project pictures",
                        "paste" => "Paste",
                        _ => "Desegnos",
                    })
                    .child(div().flex_1())
                    .child(self.button(
                        "close-panel",
                        "Close",
                        |s, _, cx| {
                            s.panel = None;
                            cx.notify();
                        },
                        cx,
                    )),
            );
        let mut content = div()
            .id("panel-scroll")
            .flex_1()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3();
        match panel {
            "ai" => {
                content = self.ai_panel(content, window, cx);
            }
            "linked" => content = self.linked_panel(content, window, cx),
            "link" => content = self.link_panel(content, cx),
            "generation" => content = self.generation_panel(content, cx),
            "import" => content = self.import_panel(content, window, cx),
            "request" => content = self.request_panel(content, window, cx),
            "views" => content = self.views_panel(content, window, cx),
            "insert" => content = self.insert_panel(content, window, cx),
            "assets" => content = self.assets_panel(content, window, cx),
            "paste" => {
                content = content
                    .child(self.button(
                        "paste-linked",
                        "Paste linked copies",
                        |s, _, cx| s.paste_linked(cx),
                        cx,
                    ))
                    .child(self.button(
                        "paste-independent",
                        "Paste independent copies",
                        |s, _, cx| {
                            s.paste(false, cx);
                            s.panel = None;
                        },
                        cx,
                    ));
            }
            "layout" => content = self.layout_panel(content, window, cx),
            "styles" => content = self.styles_panel(content, window, cx),
            "grid" => content = self.grid_panel(content, window, cx),
            "rules" => content = self.rules_panel(content, window, cx),
            "palette" => content = self.palette_panel(content, window, cx),
            "edit" => content = self.edit_panel(content, cx),
            "menu" => content = self.menu_panel(content, cx),
            "history" => content = self.history_panel(content, window, cx),
            "settings" => content = self.settings_panel(content, window, cx),
            "project" => content = self.project_panel(content, window, cx),
            "export" => content = self.export_panel(content, cx),
            "help" => {
                for binding in self.available_bindings() {
                    content = content.child(format!(
                        "{}   {}",
                        binding["display"].as_str().unwrap_or_default(),
                        binding["label"].as_str().unwrap_or_default()
                    ));
                }
            }
            "updates" => {
                let update = self
                    .cache
                    .get("check_for_updates")
                    .cloned()
                    .unwrap_or_default();
                content = content.child(if update.is_null() {
                    "Checking for updates…".into()
                } else if update["newer"] == true {
                    format!(
                        "Version {} is available",
                        update["latest"]["version"].as_str().unwrap_or_default()
                    )
                } else {
                    format!(
                        "Desegnos {} is up to date",
                        update["current"].as_str().unwrap_or_default()
                    )
                });
                if update["newer"] == true
                    && let Some(url) = update["latest"]["url"].as_str()
                {
                    if update["installSupported"] == true
                        && let Some(version) = update["latest"]["version"].as_str()
                    {
                        let version = version.to_owned();
                        content = content.child(self.button(
                            "install-update",
                            "Install and restart",
                            move |s, _, cx| {
                                s.flush_properties(cx);
                                s.cache.insert("update-version".into(), json!(version));
                                s.modal = Some(Modal::Quit);
                                cx.notify();
                            },
                            cx,
                        ));
                    }
                    let url = url.to_owned();
                    content = content.child(self.button(
                        "download-update",
                        "Open release page",
                        move |s, _, cx| s.invoke("open_preview_link", json!({"url":url}), cx),
                        cx,
                    ));
                }
                if let Some(notes) = update["latest"]["notes"].as_str() {
                    content = content.child(notes.to_owned());
                }
            }
            _ => {}
        }
        body = body.child(content);
        body
    }
    fn ai_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ai = self.cache.get("ai").cloned().unwrap_or_default();
        let mut providers = div().flex().flex_wrap().gap_2();
        for provider in ai["providers"].as_array().cloned().unwrap_or_default() {
            let id = provider["id"].clone();
            let name = provider["name"].as_str().unwrap_or("Provider").to_owned();
            providers = providers.child(self.button(
                &format!("provider-{id}"),
                &name,
                move |s, _, cx| {
                    s.fields.reset_prefix("ai-");
                    s.invoke("set_ai_provider", json!({"provider":id}), cx);
                },
                cx,
            ));
        }
        content = content.child(providers);
        content = self.ai_accounts(content, window, cx);
        content = content
            .child(
                self.fields
                    .input("ai-key", "API key", "", FieldMode::Password, window, cx),
            )
            .child(self.button(
                "connect-key",
                "Connect key",
                |s, _, cx| {
                    let key = s.fields.value("ai-key", cx);
                    s.invoke("set_ai_key", json!({"key":key,"storage":"system"}), cx);
                    s.fields.reset("ai-key");
                },
                cx,
            ));
        content = content
            .child(self.fields.input(
                "ai-model",
                "Model",
                ai["settings"]["model"].as_str().unwrap_or("").to_owned(),
                FieldMode::Single,
                window,
                cx,
            ))
            .child(self.fields.input(
                "ai-budget",
                "Spending limit (USD)",
                ai["settings"]["spendingLimitUsd"].to_string(),
                FieldMode::Single,
                window,
                cx,
            ));
        if matches!(ai["provider"].as_str(), Some("local" | "custom")) {
            content = content.child(self.fields.input(
                "ai-endpoint",
                "Base URL",
                ai["settings"]["endpoint"].as_str().unwrap_or("").to_owned(),
                FieldMode::Single,
                window,
                cx,
            ));
            content = content.child(self.button(
                "connect-ai-endpoint",
                "Connect server",
                |s, _, cx| {
                    let mut settings = s
                        .cache
                        .get("ai")
                        .map(|v| v["settings"].clone())
                        .unwrap_or_default();
                    settings["endpoint"] = json!(s.fields.value("ai-endpoint", cx));
                    s.invoke(
                        "save_ai_settings",
                        json!({"settings":settings,"connectionOnly":true}),
                        cx,
                    );
                },
                cx,
            ));
            if ai["provider"] == "local" {
                let enabled = ai["settings"]["localAuthentication"] == true;
                content = content.child(self.button(
                    "local-authentication",
                    if enabled {
                        "✓ Server requires an API key"
                    } else {
                        "Server requires an API key"
                    },
                    move |s, _, cx| {
                        let mut settings = s
                            .cache
                            .get("ai")
                            .map(|v| v["settings"].clone())
                            .unwrap_or_default();
                        settings["localAuthentication"] = json!(!enabled);
                        s.invoke(
                            "save_ai_settings",
                            json!({"settings":settings,"connectionOnly":true}),
                            cx,
                        );
                    },
                    cx,
                ));
            }
        }
        content = self.ai_models(content, window, cx);
        content = content.child(self.button(
            "save-ai",
            "Save settings",
            |s, _, cx| {
                let mut settings = s
                    .cache
                    .get("ai")
                    .map(|v| v["settings"].clone())
                    .unwrap_or_default();
                settings["model"] = json!(s.fields.value("ai-model", cx));
                if let Ok(tokens) = s.fields.value("ai-max-tokens", cx).parse::<u32>() {
                    settings["maxOutputTokens"] = json!(tokens);
                }
                settings["reasoningEffort"] = json!(s.fields.value("ai-reasoning", cx));
                if s.cache
                    .get("ai")
                    .is_some_and(|v| matches!(v["provider"].as_str(), Some("local" | "custom")))
                {
                    let endpoint = s.fields.value("ai-endpoint", cx);
                    if endpoint != settings["endpoint"].as_str().unwrap_or("") {
                        s.error =
                            Some("Connect the server before saving its model settings.".into());
                        cx.notify();
                        return;
                    }
                }
                if let Ok(value) = s.fields.value("ai-budget", cx).parse::<f64>() {
                    settings["spendingLimitUsd"] = json!(value);
                }
                if !s.apply_ai_pricing(&mut settings, cx) {
                    return;
                }
                s.invoke("save_ai_settings", json!({"settings":settings}), cx);
            },
            cx,
        ));
        content
    }
}
