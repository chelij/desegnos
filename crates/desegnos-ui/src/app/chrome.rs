use super::*;
use crate::{
    icons::icon,
    theme,
    ui,
};

impl AppView {
    pub(super) fn choosing_file(&self) -> bool {
        fn picker(name: &str) -> bool {
            matches!(
                name,
                "open_project"
                    | "save_project_copy"
                    | "pick_project_save_path"
                    | "pick_export_destination"
                    | "pick_website_import_source"
                    | "pick_project_location"
            )
        }
        self.pending.iter().any(|p| {
            picker(&p.command) || p.command == "save_project_checked" && p.args["saveAs"] == true
        }) || self.native_queue.iter().any(|(name, args, _)| {
            picker(name) || name == "save_project_checked" && args["saveAs"] == true
        })
    }
    pub(super) fn show_panel(&mut self, panel: &'static str, cx: &mut Context<Self>) {
        self.panel = Some(panel);
        match panel {
            "history" => self.invoke("get_project_history", json!({}), cx),
            "ai" => self.invoke("get_ai_settings", json!({"refreshModels":false}), cx),
            "settings" => {
                self.invoke("get_app_settings", json!({}), cx);
                self.invoke("get_project_location", json!({}), cx);
            }
            "generation" => {
                self.invoke(
                    "get_generation",
                    json!({"projectId":self.session.project().id}),
                    cx,
                );
                self.invoke(
                    "list_generations",
                    json!({"projectId":self.session.project().id}),
                    cx,
                );
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn close_tab(&mut self, id: String, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        self.invoke("__close_project", json!({"projectId":id}), cx);
    }

    pub(super) fn prepare_generation(&mut self, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        let project = self.session.project();
        let elements = self
            .selection()
            .iter()
            .map(|h| h.element.id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        self.invoke("prepare_generation",json!({"projectId":project.id,"revision":project.revision,"elementIds":if elements.is_empty(){None}else{Some(elements)}}),cx);
    }

    pub(super) fn prepare_export(&mut self, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        let project = self.session.project();
        let destination = self
            .cache
            .get("export-path")
            .cloned()
            .unwrap_or(Value::Null);
        self.invoke("prepare_export", json!({"projectId":project.id,"revision":project.revision,"preview":false,"destination":destination}), cx);
    }

    fn ai_connected(&self) -> bool {
        self.cache
            .get("ai")
            .is_some_and(|ai| ai["credential"]["configured"] == true)
    }

    fn preview_available(&self) -> bool {
        self.session
            .project()
            .pages
            .iter()
            .any(|page| page.output == desegnos_core::OutputType::Webpage)
    }

    fn generation_job(&self) -> Value {
        self.cache.get("generation").cloned().unwrap_or(Value::Null)
    }

    fn generation_can_stop(&self) -> bool {
        matches!(
            self.generation_job()["status"].as_str(),
            Some("prepared" | "generating" | "ready" | "applying")
        ) || self.pending.iter().any(|p| {
            matches!(
                p.command.as_str(),
                "prepare_generation" | "start_generation" | "retry_generation"
            )
        })
    }

    fn nothing_to_generate(&self) -> bool {
        !(self.workspace["canGenerateFromBrief"] == true
            || self
                .session
                .project()
                .requests
                .iter()
                .any(|r| !r.text.trim().is_empty()))
    }

    fn toggle_panel(&mut self, panel: &'static str, cx: &mut Context<Self>) {
        if self.panel == Some(panel) {
            self.panel = None;
            cx.notify();
        } else {
            if matches!(panel, "history" | "export") {
                self.panels_hidden = false;
            }
            self.show_panel(panel, cx);
        }
    }

    fn wordmark(&self, cx: &Context<Self>) -> Div {
        let t = theme::tokens(cx);
        let dark = gpui_component::Theme::global(cx).is_dark();
        div()
            .flex_none()
            .px(px(theme::SPACE_1))
            .flex()
            .items_center()
            .child(
                svg()
                    .path(if dark {
                        "icons/desegnos-wordmark-dark.svg"
                    } else {
                        "icons/desegnos-wordmark-light.svg"
                    })
                    .w(px(108.4))
                    .h(px(22.))
                    .text_color(t.text),
            )
    }

    /// The single 44px app bar from `src/AppBar.tsx`.
    pub(super) fn render_header(&self, cx: &Context<Self>) -> Div {
        let t = theme::tokens(cx);
        let on_start = self.home || self.workspace["project"].is_null();
        let project_open = self.workspace["project"].is_object();
        let open_projects = self.workspace["openProjects"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut bar = div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(theme::APP_BAR_HEIGHT))
            .flex()
            .items_center()
            .gap(px(theme::SPACE_5))
            .px(px(theme::SPACE_5))
            .overflow_hidden()
            .bg(t.surface)
            .border_b_1()
            .border_color(t.border_soft)
            .font_family(theme::FONT_UI)
            .text_size(px(theme::TEXT_SM))
            .text_color(t.text)
            .child(self.wordmark(cx));
        if !open_projects.is_empty() {
            let mut tabs = div()
                .id("project-tabs")
                .flex()
                .items_center()
                .gap(px(2.))
                .flex_1()
                .min_w(px(0.))
                .overflow_x_scroll();
            for (index, tab) in open_projects.iter().enumerate() {
                let id = tab["id"].as_str().unwrap_or_default().to_owned();
                let name = tab["name"].as_str().unwrap_or("Untitled").to_owned();
                let active = tab["active"] == true;
                let dirty = tab["dirty"] == true;
                let group = SharedString::from(format!("project-tab-{id}"));
                let switch = id.clone();
                let close = id.clone();
                let mut row = div()
                    .id(SharedString::from(format!("tab-{id}")))
                    .group(group.clone())
                    .h(px(theme::CONTROL_MD))
                    .flex_none()
                    .min_w(px(0.))
                    .flex()
                    .items_center()
                    .rounded(px(theme::RADIUS_SM))
                    .border_1()
                    .border_color(if active { t.border } else { rgba(0x00000000) })
                    .bg(if active { t.surface_raised } else { rgba(0x00000000) })
                    .hover(move |d| {
                        d.bg(if active {
                            t.surface_raised
                        } else {
                            t.surface_muted
                        })
                    })
                    .active(move |d| d.bg(t.surface_sunken));
                let mut label = div()
                    .id(SharedString::from(format!("tab-name-{id}")))
                    .h_full()
                    .min_w(px(0.))
                    .max_w(px(180.))
                    .flex()
                    .items_center()
                    .gap(px(theme::SPACE_2))
                    .pl(px(theme::SPACE_3))
                    .pr(px(theme::SPACE_2))
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(8.))
                            .h(px(8.))
                            .flex_none()
                            .rounded_full()
                            .bg(theme::project_colour(index)),
                    )
                    .child(
                        div()
                            .min_w(px(0.))
                            .truncate()
                            .child(name.clone()),
                    );
                if dirty {
                    label = label.child(
                        div()
                            .w(px(6.))
                            .h(px(6.))
                            .flex_none()
                            .rounded_full()
                            .bg(t.accent),
                    );
                }
                row = row
                    .child(label.on_click(cx.listener(move |s, _, _, cx| {
                        s.flush_properties(cx);
                        s.home = false;
                        s.invoke("switch_project", json!({"projectId":switch}), cx);
                    })))
                    .child(
                        ui::icon_button_sm(
                            SharedString::from(format!("close-tab-{id}")),
                            "close",
                            cx,
                        )
                        .group_hover(group, |d| d.opacity(1.))
                        .opacity(if active { 1. } else { 0.65 })
                        .on_click(cx.listener(move |s, _, _, cx| s.close_tab(close.clone(), cx))),
                    );
                tabs = tabs.child(row);
            }
            bar = bar.child(tabs);
        }
        let menu = ui::button("bar-menu", "Menu", cx)
            .child(icon("chevron-down", 12., t.muted))
            .tooltip(ui::tip("Editor menu"));
        let menu = if self.panel == Some("menu") {
            ui::active(menu, cx)
        } else {
            menu
        };
        bar = bar.child(menu.on_click(cx.listener(|s, _, _, cx| s.toggle_panel("menu", cx))));
        let mut actions = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(theme::SPACE_1))
            .ml_auto();
        let dark = gpui_component::Theme::global(cx).is_dark();
        if on_start || !project_open {
            actions = actions.child(
                ui::tinted_icon_button(
                    "bar-theme",
                    if dark { "sun" } else { "moon" },
                    t.muted,
                    cx,
                )
                    .tooltip(ui::tip(if dark { "Light mode" } else { "Dark mode" }))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.invoke(
                            "set_editor_theme",
                            json!({"value":if dark {"light"} else {"dark"}}),
                            cx,
                        );
                    })),
            );
        }
        let ai_connected = self.ai_connected();
        if project_open {
            let import = ui::labeled_icon("bar-import", "folder", "Import", cx);
            let import = if self.panel == Some("import") {
                ui::active(import, cx)
            } else {
                import
            };
            actions = actions.child(
                import
                    .tooltip(ui::tip("Import"))
                    .on_click(cx.listener(|s, _, _, cx| s.toggle_panel("import", cx))),
            );
        }
        if !on_start && project_open {
            let can_undo = self.workspace["canUndo"] == true && !self.native_busy;
            let can_redo = self.workspace["canRedo"] == true && !self.native_busy;
            let undo = ui::icon_button("bar-undo", "undo", cx).tooltip(ui::tip("Undo"));
            let undo = if can_undo { undo } else { ui::disabled(undo) };
            let undo = if can_undo {
                undo.on_click(cx.listener(|s, _, _, cx| s.undo(cx)))
            } else {
                undo
            };
            let redo = ui::icon_button("bar-redo", "redo", cx).tooltip(ui::tip("Redo"));
            let redo = if can_redo { redo } else { ui::disabled(redo) };
            let redo = if can_redo {
                redo.on_click(cx.listener(|s, _, _, cx| s.redo(cx)))
            } else {
                redo
            };
            let history = ui::icon_button("bar-history", "history", cx)
                .tooltip(ui::tip("History and alternatives"));
            let history = if self.panel == Some("history") {
                ui::active(history, cx)
            } else {
                history
            };
            actions = actions
                .child(undo)
                .child(redo)
                .child(history.on_click(
                    cx.listener(|s, _, _, cx| s.toggle_panel("history", cx)),
                ));
            let playing = self.play.is_some() || self.cache.contains_key("playing-preview");
            let play = ui::labeled_icon(
                "bar-play",
                if playing { "stop" } else { "play" },
                if playing { "Stop" } else { "Play" },
                cx,
            )
            .tooltip(ui::tip(if playing { "Stop Play" } else { "Play" }));
            let play = if playing {
                ui::active(play, cx)
            } else {
                play
            };
            actions = actions
                .child(play.on_click(cx.listener(|s, _, w, cx| s.toggle_play(w, cx))));
        }
        if !on_start && project_open && self.preview_available() {
            let preview = ui::labeled_icon("bar-preview", "monitor", "Preview", cx)
                .tooltip(ui::tip("Preview export"));
            let preview = if self.preview_open() {
                ui::active(preview, cx)
            } else {
                preview
            };
            actions = actions
                .child(preview.on_click(cx.listener(|s, _, w, cx| s.preview(w, cx))));
        }
        if !on_start && project_open {
            let export = ui::labeled_icon("bar-export", "download", "Export", cx)
                .tooltip(ui::tip("Export"));
            let export = if self.panel == Some("export") {
                ui::active(export, cx)
            } else {
                export
            };
            actions =
                actions.child(export.on_click(cx.listener(|s, _, _, cx| s.show_panel("export", cx))));
        }
        if !ai_connected {
            actions = actions.child(
                ui::ghost_button("bar-connect-ai", "Connect AI", cx)
                    .px(px(theme::SPACE_6))
                    .tooltip(ui::tip("Connect AI to generate"))
                    .on_click(cx.listener(|s, _, _, cx| s.show_panel("ai", cx))),
            );
        }
        let job = self.generation_job();
        if (!job.is_null() || self.working())
            && self.panel != Some("generation")
            && !on_start
            && project_open
        {
            actions = actions.child(
                ui::icon_button("bar-ai-log", "note", cx)
                    .tooltip(ui::tip("AI conversation"))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.show_panel("generation", cx)
                    })),
            );
        }
        if !on_start && project_open {
            if self.generation_can_stop() {
                let stop = ui::button("bar-stop", "Stop", cx)
                    .tooltip(ui::tip("Stop generation (Esc)"));
                actions = actions.child(stop.on_click(cx.listener(|s, _, _, cx| {
                    let id = s.generation_job()["jobId"].clone();
                    if id.is_null() {
                        s.panel = None;
                        cx.notify();
                    } else {
                        s.invoke("cancel_generation", json!({"jobId":id}), cx);
                    }
                })));
            } else {
                let disabled = self.nothing_to_generate() || self.working();
                let tooltip = if self.nothing_to_generate() {
                    "Describe at least one request first."
                } else if self.working() {
                    "Wait for the current generation to finish."
                } else if !ai_connected {
                    "Connect AI to generate"
                } else {
                    "Generate the described changes"
                };
                let generate = ui::primary_button("bar-generate", "Generate", cx)
                    .tooltip(ui::tip(tooltip));
                actions = actions.child(if disabled {
                    ui::disabled(generate)
                } else if !ai_connected {
                    generate.on_click(cx.listener(|s, _, _, cx| s.show_panel("ai", cx)))
                } else {
                    generate.on_click(cx.listener(|s, _, _, cx| s.prepare_generation(cx)))
                });
            }
        }
        bar.child(actions)
    }

    pub(super) fn menu_entries(&self) -> Vec<MenuEntry> {
        let on_start = self.home || self.workspace["project"].is_null();
        let project = self.workspace["project"].is_object();
        let can_edit = project && !on_start;
        let recovery = self.recoveries();
        let working = self.working();
        let recent = self
            .cache
            .get("get_recent_projects")
            .and_then(|value| value["projects"].as_array())
            .cloned()
            .unwrap_or_default();
        let mut items = vec![];
        if !on_start {
            items.push(menu_item("home", "Home", MenuAction::Home, false));
        }
        if on_start && project {
            items.push(menu_item(
                "back-to-canvas",
                "Back to canvas",
                MenuAction::BackToCanvas,
                false,
            ));
        }
        items.push(menu_item(
            "new",
            "New project",
            MenuAction::New,
            false,
        ));
        items.push(menu_item(
            "open",
            "Open project…",
            MenuAction::Open,
            false,
        ));
        if !recent.is_empty() {
            let mut children = recent
                .iter()
                .filter_map(|entry| {
                    let path = entry["path"].as_str()?.to_owned();
                    Some(menu_item(
                        &format!("open-recent-{path}"),
                        entry["name"].as_str().unwrap_or("Untitled"),
                        MenuAction::OpenRecent(path),
                        false,
                    ))
                })
                .collect::<Vec<_>>();
            children.push(separator("open-recent-separator"));
            let mut forget = recent
                .iter()
                .filter_map(|entry| {
                    let path = entry["path"].as_str()?.to_owned();
                    Some(menu_item(
                        &format!("forget-recent-{path}"),
                        entry["name"].as_str().unwrap_or("Untitled"),
                        MenuAction::ForgetRecent(path),
                        false,
                    ))
                })
                .collect::<Vec<_>>();
            let mut forget_group = menu_item("forget-recent", "Forget recent project", MenuAction::Home, false);
            forget_group.action = None;
            forget_group.children = std::mem::take(&mut forget);
            children.push(forget_group);
            let mut group = menu_item("open-recent", "Open recent", MenuAction::Home, false);
            group.action = None;
            group.children = children;
            items.push(group);
        }
        items.push(menu_item(
            "open-folder",
            "Open project folder…",
            MenuAction::OpenFolder,
            false,
        ));
        items.push(menu_item(
            "save",
            "Save",
            MenuAction::Save,
            !can_edit,
        ));
        items.push(menu_item(
            "close-project",
            "Close project",
            MenuAction::CloseProject,
            !can_edit,
        ));
        items.push(menu_item(
            "save-as",
            "Save as",
            MenuAction::SaveAs,
            !can_edit,
        ));
        items.push(menu_item(
            "save-copy",
            "Save a copy without history…",
            MenuAction::SaveCopy,
            !can_edit || self.native_busy || !self.pending.is_empty(),
        ));
        items.push(menu_item(
            "rename-project",
            "Rename project…",
            MenuAction::RenameProject,
            !can_edit,
        ));
        if !recovery.is_empty() {
            items.push(menu_item(
                "recover-unsaved",
                "Recover unsaved projects",
                MenuAction::RecoverUnsaved,
                false,
            ));
        }
        items.push(separator("file-divider"));
        items.push(menu_item(
            "export",
            "Export…",
            MenuAction::Export,
            !can_edit,
        ));
        if can_edit && self.session.project().last_export.is_some() {
            items.push(menu_item(
                "open-in-browser",
                "Open in browser",
                MenuAction::OpenInBrowser,
                false,
            ));
        }
        items.push(separator("ai-divider"));
        items.push(menu_item(
            "ai-settings",
            "AI settings",
            MenuAction::AiSettings,
            false,
        ));
        let mode = self.session.project().generation_mode;
        let mut style = menu_item("ai-style", "AI style", MenuAction::Home, !can_edit || working);
        style.action = None;
        style.children = vec![
            checked_menu_item(
                "generation-mode-fuzzy",
                "Flexible",
                MenuAction::SetMode(desegnos_core::GenerationMode::Fuzzy),
                !can_edit || working,
                mode == desegnos_core::GenerationMode::Fuzzy,
            ),
            checked_menu_item(
                "generation-mode-strict",
                "Precise",
                MenuAction::SetMode(desegnos_core::GenerationMode::Strict),
                !can_edit || working,
                mode == desegnos_core::GenerationMode::Strict,
            ),
        ];
        items.push(style);
        items.push(menu_item(
            "style-guide",
            "Style guide",
            MenuAction::StyleGuide,
            !can_edit,
        ));
        items.push(menu_item(
            "import-context",
            "Import…",
            MenuAction::ImportContext,
            !can_edit,
        ));
        items.push(menu_item(
            "project-brief",
            "Project brief",
            MenuAction::ProjectBrief,
            !can_edit,
        ));
        items.push(separator("help-divider"));
        let show_start = self
            .cache
            .get("get_app_settings")
            .is_none_or(|settings| settings["showStartPage"] != false);
        let theme = self
            .cache
            .get("get_app_settings")
            .and_then(|settings| settings["editorTheme"].as_str())
            .unwrap_or("system");
        let mut preferences = menu_item("preferences", "Preferences", MenuAction::Home, false);
        preferences.action = None;
        preferences.children = vec![
            checked_menu_item(
                "show-start-page",
                "Show start page on launch",
                MenuAction::ShowStartPage(!show_start),
                false,
                show_start,
            ),
            separator("preferences-divider"),
            {
                let mut appearance =
                    menu_item("appearance", "Editor theme", MenuAction::Home, false);
                appearance.action = None;
                appearance.children = [("system", "System"), ("light", "Light"), ("dark", "Dark")]
                    .into_iter()
                    .map(|(value, label)| {
                        checked_menu_item(
                            &format!("theme-{value}"),
                            label,
                            MenuAction::Theme(value),
                            false,
                            theme == value,
                        )
                    })
                    .collect();
                appearance
            },
            menu_item(
                "project-location",
                "Default project location",
                MenuAction::ProjectLocation,
                false,
            ),
        ];
        items.push(preferences);
        items.push(menu_item(
            "check-updates",
            "Check for updates…",
            MenuAction::CheckUpdates,
            self.pending.iter().any(|pending| pending.command == "check_for_updates"),
        ));
        items.push(menu_item(
            "help",
            "Keyboard shortcuts",
            MenuAction::Help,
            false,
        ));
        items
    }

    pub(super) fn run_menu(
        &mut self,
        action: MenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.panel = None;
        match action {
            MenuAction::Home => {
                self.flush_properties(cx);
                self.web = None;
                self.preview_url = None;
                self.play = None;
                self.hold_pan = false;
                self.hold_zoom = false;
                self.cache.remove("playing-preview");
                self.home = true;
            }
            MenuAction::BackToCanvas => {
                self.home = false;
                window.focus(&self.focus);
            }
            MenuAction::New => {
                self.flush_properties(cx);
                self.web = None;
                self.preview_url = None;
                self.play = None;
                self.hold_pan = false;
                self.hold_zoom = false;
                self.cache.remove("playing-preview");
                self.home = true;
            }
            MenuAction::Open => self.open(window, cx),
            MenuAction::OpenFolder => {
                self.flush_properties(cx);
                self.invoke("open_project", json!({"folder":true}), cx);
            }
            MenuAction::Save => self.save(cx),
            MenuAction::SaveAs => self.save_as(cx),
            MenuAction::SaveCopy => {
                self.flush_properties(cx);
                self.invoke("save_project_copy", json!({}), cx);
            }
            MenuAction::CloseProject => self.close_tab(self.session.project().id.to_string(), cx),
            MenuAction::RenameProject => {
                self.fields.reset("rename-project");
                self.modal = Some(Modal::RenameProject);
            }
            MenuAction::OpenRecent(path) => {
                self.invoke("open_recent_project", json!({"path":path}), cx)
            }
            MenuAction::ForgetRecent(path) => {
                self.invoke("forget_recent_project", json!({"path":path}), cx)
            }
            MenuAction::RecoverUnsaved => self.home = true,
            MenuAction::Export => self.show_panel("export", cx),
            MenuAction::OpenInBrowser => {
                self.invoke("open_in_browser", json!({"projectId":self.session.project().id}), cx)
            }
            MenuAction::AiSettings => self.show_panel("ai", cx),
            MenuAction::SetMode(mode) => self.execute(Command::SetGenerationMode { mode }, cx),
            MenuAction::StyleGuide => self.show_panel("style", cx),
            MenuAction::ImportContext => self.show_panel("import", cx),
            MenuAction::ProjectBrief => self.show_panel("project", cx),
            MenuAction::ShowStartPage(value) => {
                self.invoke("set_show_start_page", json!({"value":value}), cx)
            }
            MenuAction::Theme(value) => {
                self.invoke("set_editor_theme", json!({"value":value}), cx)
            }
            MenuAction::ProjectLocation => self.show_panel("settings", cx),
            MenuAction::CheckUpdates => {
                self.invoke("check_for_updates", json!({}), cx);
                self.show_panel("updates", cx);
            }
            MenuAction::Help => self.show_panel("help", cx),
        }
        cx.notify();
    }

    pub(super) fn menu_panel(
        &self,
        content: Stateful<Div>,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        self.render_menu_entries(self.menu_entries(), 0, content, window, cx)
    }
    fn render_menu_entries(
        &self,
        entries: Vec<MenuEntry>,
        depth: usize,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        for entry in entries {
            if entry.separator {
                content = content.child(
                    div()
                        .my_1()
                        .h(px(1.))
                        .w_full()
                        .bg(chrome_color(0xe6e6e6, cx)),
                );
                continue;
            }
            if !entry.children.is_empty() {
                content = content.child(
                    div()
                        .mt_2()
                        .font_weight(FontWeight::BOLD)
                        .child(entry.label.clone()),
                );
                content =
                    self.render_menu_entries(entry.children, depth + 1, content, window, cx);
                continue;
            }
            let label = format!(
                "{}{}{}",
                "  ".repeat(depth),
                if entry.checked { "✓ " } else { "" },
                entry.label
            );
            let label = if entry.shortcut.is_empty() {
                label
            } else {
                format!("{label}    {}", entry.shortcut)
            };
            let action = entry.action.clone();
            if entry.disabled {
                if action.is_some() {
                    content = content.child(
                        Button::new(SharedString::from(entry.id.clone()))
                            .disabled(true)
                            .label(label)
                            .ghost()
                            .small()
                            .tooltip("This command is unavailable right now."),
                    );
                }
            } else if let Some(action) = action {
                content = content.child(self.button(
                    &entry.id,
                    &label,
                    move |s, w, cx| s.run_menu(action.clone(), w, cx),
                    cx,
                ));
            }
        }
        let _ = window;
        content
    }
}

#[derive(Clone)]
pub(super) enum MenuAction {
    Home,
    BackToCanvas,
    New,
    Open,
    OpenFolder,
    Save,
    SaveAs,
    SaveCopy,
    CloseProject,
    RenameProject,
    OpenRecent(String),
    ForgetRecent(String),
    RecoverUnsaved,
    Export,
    OpenInBrowser,
    AiSettings,
    SetMode(desegnos_core::GenerationMode),
    StyleGuide,
    ImportContext,
    ProjectBrief,
    ShowStartPage(bool),
    Theme(&'static str),
    ProjectLocation,
    CheckUpdates,
    Help,
}
#[derive(Clone)]
pub(super) struct MenuEntry {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) shortcut: String,
    pub(super) action: Option<MenuAction>,
    pub(super) disabled: bool,
    pub(super) checked: bool,
    pub(super) separator: bool,
    pub(super) children: Vec<MenuEntry>,
}
fn menu_item(id: &str, label: &str, action: MenuAction, disabled: bool) -> MenuEntry {
    let shortcut = match &action {
        MenuAction::New => super::actions::shortcut_label("new"),
        MenuAction::Open => super::actions::shortcut_label("open"),
        MenuAction::Save => super::actions::shortcut_label("save"),
        MenuAction::SaveAs => super::actions::shortcut_label("saveAs"),
        MenuAction::CloseProject => super::actions::shortcut_label("closeProject"),
        MenuAction::Export => super::actions::shortcut_label("export"),
        MenuAction::Help => super::actions::shortcut_label("help"),
        _ => String::new(),
    };
    MenuEntry {
        id: id.into(),
        label: label.into(),
        shortcut,
        action: Some(action),
        disabled,
        checked: false,
        separator: false,
        children: vec![],
    }
}
fn checked_menu_item(
    id: &str,
    label: &str,
    action: MenuAction,
    disabled: bool,
    checked: bool,
) -> MenuEntry {
    MenuEntry {
        checked,
        ..menu_item(id, label, action, disabled)
    }
}
fn separator(id: &str) -> MenuEntry {
    MenuEntry {
        id: id.into(),
        label: String::new(),
        shortcut: String::new(),
        action: None,
        disabled: false,
        checked: false,
        separator: true,
        children: vec![],
    }
}
