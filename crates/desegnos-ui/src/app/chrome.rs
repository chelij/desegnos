use super::*;
use super::actions::normalized;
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
        // The grid surface builds its draft from the project's settings every time it opens, so
        // a closed-without-saving draft is dropped and re-opening it while it is already up
        // keeps the draft, as a mounted form would.
        if panel == "grid" && self.panel != Some(panel) {
            self.reset_grid_draft();
        }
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
        self.cache.remove("export-error");
        let destination = self.export_destination();
        let project = self.session.project();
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

    fn generation_working(&self) -> bool {
        matches!(
            self.generation_job()["status"].as_str(),
            Some("generating" | "ready" | "applying")
        ) || self.pending.iter().any(|p| {
            matches!(
                p.command.as_str(),
                "prepare_generation"
                    | "start_generation"
                    | "retry_generation"
                    | "apply_generation"
                    | "discard_generation"
                    | "cancel_generation"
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
    pub(super) fn render_header(&self, window: &Window, cx: &Context<Self>) -> Div {
        let t = theme::tokens(cx);
        // `@media (max-width: 1100px)` in `src/shell.css`: the labelled actions square up.
        let compact = f32::from(window.viewport_size().width) <= 1100.;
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
            .gap(px(theme::SPACE_3))
            .px(px(theme::SPACE_4))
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
                    .tooltip(ui::tip(name.clone()))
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
                        .tooltip(ui::tip(format!("Close {name}")))
                        .on_click(cx.listener(move |s, _, _, cx| s.close_tab(close.clone(), cx))),
                    );
                tabs = tabs.child(row);
            }
            bar = bar.child(tabs);
        }
        let menu = ui::button("bar-menu", "Menu", cx)
            .relative()
            .child(icon("chevron-down", 12., t.muted))
            .child(
                gpui::canvas(
                    {
                        let bounds = self.menu_bounds.clone();
                        move |painted: Bounds<Pixels>, _, _| bounds.set(painted)
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .tooltip(ui::tip("Editor menu"))
            .track_focus(&self.menu_focus)
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, window, cx| {
                if s.panel == Some("menu") {
                    return;
                }
                let key = normalized(event.keystroke.key.as_str());
                if matches!(key.as_str(), "down" | "up" | "enter") {
                    cx.stop_propagation();
                    window.focus(&s.menu_focus);
                    s.open_menu(key == "up", cx);
                }
            }));
        bar = bar.child(menu.on_click(cx.listener(|s, _, window, cx| {
            if s.panel == Some("menu") {
                s.close_menu(window, cx);
            } else {
                window.focus(&s.menu_focus);
                s.open_menu(false, cx);
            }
        })));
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
            let import = ui::labeled_icon("bar-import", "folder", "Import", compact, cx);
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
            let undo = ui::icon_button("bar-undo", "undo", cx).tooltip(ui::tip(format!(
                "Undo · {}",
                super::actions::shortcut_label("undo")
            )));
            let undo = if can_undo { undo } else { ui::disabled(undo) };
            let undo = if can_undo {
                undo.on_click(cx.listener(|s, _, _, cx| s.undo(cx)))
            } else {
                undo
            };
            let redo = ui::icon_button("bar-redo", "redo", cx).tooltip(ui::tip(format!(
                "Redo · {}",
                super::actions::shortcut_label("redo")
            )));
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
                compact,
                cx,
            )
            .tooltip(ui::tip(format!(
                "{} · {}",
                if playing { "Stop Play" } else { "Play" },
                super::actions::shortcut_label("play")
            )));
            let play = if playing {
                ui::active(play, cx)
            } else {
                play
            };
            actions = actions
                .child(play.on_click(cx.listener(|s, _, w, cx| s.toggle_play(w, cx))));
        }
        if !on_start && project_open && self.preview_available() {
            let preview = ui::labeled_icon("bar-preview", "monitor", "Preview", compact, cx)
                .tooltip(ui::tip(format!(
                    "Preview export · {}",
                    super::actions::shortcut_label("preview")
                )));
            let preview = if self.preview_open() {
                ui::active(preview, cx)
            } else {
                preview
            };
            actions = actions
                .child(preview.on_click(cx.listener(|s, _, w, cx| s.preview(w, cx))));
        }
        if !on_start && project_open {
            let export = ui::labeled_icon("bar-export", "download", "Export", compact, cx)
                .tooltip(ui::tip(format!(
                    "Export · {}",
                    super::actions::shortcut_label("export")
                )));
            let export = if self.panel == Some("export") {
                ui::active(export, cx)
            } else {
                export
            };
            actions =
                actions.child(export.on_click(cx.listener(|s, _, _, cx| s.show_panel("export", cx))));
        }
        if !ai_connected && self.panel != Some("ai") {
            actions = actions.child(
                ui::button("bar-connect-ai", "Connect AI", cx)
                    .px(px(theme::SPACE_4))
                    .border_color(rgba(0x00000000))
                    .tooltip(ui::tip("Connect AI to generate"))
                    .on_click(cx.listener(|s, _, _, cx| s.show_panel("ai", cx))),
            );
        }
        let job = self.generation_job();
        if (!job.is_null() || self.generation_can_stop())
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
                let working = self.generation_working();
                let disabled = self.nothing_to_generate() || working;
                let tooltip = if self.nothing_to_generate() {
                    "Describe at least one request first."
                } else if working {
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
        // React disables AI style only while a generation is in flight, not for a local save.
        let working = self.generation_working();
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
        self.menu_sub = None;
        self.menu_active = None;
        self.menu_search.clear();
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
                self.show_panel("rename", cx);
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

    /// Opens the editor menu, highlighting its first or last row as ArrowDown/ArrowUp do.
    pub(super) fn open_menu(&mut self, last: bool, cx: &mut Context<Self>) {
        let rows = menu_rows(&self.menu_entries(), false);
        self.panel = Some("menu");
        self.menu_sub = None;
        self.menu_search.clear();
        self.menu_search_at = Instant::now();
        self.menu_active = if last {
            rows.last().map(|row| row.id.clone())
        } else {
            rows.first().map(|row| row.id.clone())
        };
        cx.notify();
    }

    fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panel = None;
        self.menu_sub = None;
        self.menu_active = None;
        self.menu_search.clear();
        window.focus(&self.menu_focus);
        cx.notify();
    }

    fn open_submenu(&mut self, entry: &MenuEntry, cx: &mut Context<Self>) {
        self.menu_sub = Some(entry.id.clone());
        self.menu_search.clear();
        self.menu_search_at = Instant::now();
        self.menu_active = menu_rows(&entry.children, true)
            .first()
            .map(|row| row.id.clone());
        cx.notify();
    }

    fn menu_back(&mut self, cx: &mut Context<Self>) {
        if let Some(sub) = self.menu_sub.take() {
            self.menu_active = Some(sub);
            self.menu_search.clear();
            self.menu_search_at = Instant::now();
            cx.notify();
        }
    }

    fn menu_activate(
        &mut self,
        entry: &MenuEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !entry.children.is_empty() {
            self.open_submenu(entry, cx);
            return;
        }
        if let Some(action) = entry.action.clone() {
            // React's close restores the trigger's focus before running the command.
            window.focus(&self.menu_focus);
            self.run_menu(action, window, cx);
        }
    }

    /// React's editor-menu keyboard: arrows, Home/End, submenu in and out, Tab and type-ahead.
    pub(super) fn menu_key(
        &mut self,
        key: &str,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let entries = self.menu_entries();
        let (level, inline) = match self
            .menu_sub
            .as_deref()
            .and_then(|id| find_submenu(&entries, id, 0.).map(|(entry, _)| entry))
        {
            Some(entry) => (entry.children, true),
            None => (entries, false),
        };
        let rows = menu_rows(&level, inline);
        let active = rows
            .iter()
            .position(|row| self.menu_active.as_deref() == Some(row.id.as_str()))
            .unwrap_or(0);
        let key = normalized(key);
        match key.as_str() {
            "down" | "up" => {
                if rows.is_empty() {
                    return true;
                }
                let next = if key == "down" {
                    (active + 1) % rows.len()
                } else {
                    (active + rows.len() - 1) % rows.len()
                };
                self.menu_active = Some(rows[next].id.clone());
                self.menu_search.clear();
                cx.notify();
                true
            }
            "home" | "end" => {
                let row = if key == "home" { rows.first() } else { rows.last() };
                self.menu_active = row.map(|row| row.id.clone());
                self.menu_search.clear();
                cx.notify();
                true
            }
            "right" => {
                if inline {
                    return false;
                }
                match rows.get(active) {
                    Some(row) if !row.children.is_empty() => {
                        let entry = row.clone();
                        self.open_submenu(&entry, cx);
                        true
                    }
                    _ => true,
                }
            }
            // A submenu goes back to the row that opened it; the root menu has nowhere to go.
            "left" => {
                if inline {
                    self.menu_back(cx);
                }
                true
            }
            "escape" => {
                if inline {
                    self.menu_back(cx);
                } else {
                    self.close_menu(window, cx);
                }
                true
            }
            "tab" => {
                self.close_menu(window, cx);
                true
            }
            "enter" => match rows.get(active) {
                Some(row) => {
                    let entry = row.clone();
                    self.menu_activate(&entry, window, cx);
                    true
                }
                None => true,
            },
            _ => {
                let modifiers = event.keystroke.modifiers;
                if key.chars().count() != 1
                    || key == " "
                    || modifiers.control
                    || modifiers.platform
                    || modifiers.alt
                    || rows.is_empty()
                {
                    return false;
                }
                let now = Instant::now();
                if now.duration_since(self.menu_search_at) > Duration::from_millis(700) {
                    self.menu_search.clear();
                }
                self.menu_search.push_str(&key.to_lowercase());
                self.menu_search_at = now;
                for offset in 0..rows.len() {
                    let row = &rows[(active + 1 + offset) % rows.len()];
                    if row.label.to_lowercase().starts_with(&self.menu_search) {
                        self.menu_active = Some(row.id.clone());
                        cx.notify();
                        return true;
                    }
                }
                false
            }
        }
    }

    /// `.editor-menu`: the dropdown under the Menu button, its submenus opening beside it.
    pub(super) fn render_menu_dropdown(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let bounds = self.menu_bounds.get();
        let height = f32::from(window.viewport_size().height);
        // The button's own 12px padding sits inside the captured box.
        let left = (f32::from(bounds.left()) - 12.).max(8.);
        let top = f32::from(bounds.bottom()) + 4.;
        let scrim = div()
            .id("menu-scrim")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.panel = None;
                    s.menu_sub = None;
                    s.menu_active = None;
                    s.menu_search.clear();
                    cx.notify();
                }),
            );
        let entries = self.menu_entries();
        let panel = self.menu_level(
            &entries,
            left,
            top,
            height,
            None,
            cx,
        );
        let mut root = scrim.child(panel);
        if let Some(sub) = self.menu_sub.as_deref()
            && let Some((entry, y)) = find_submenu(&entries, sub, top)
        {
            let sub_left = left + f32::from(self.menu_width.get()) + 2.;
            root = root.child(self.menu_level(
                &entry.children,
                sub_left,
                y,
                height,
                Some(entry.label.clone()),
                cx,
            ));
        }
        root
    }

    fn menu_level(
        &self,
        entries: &[MenuEntry],
        left: f32,
        top: f32,
        viewport: f32,
        submenu_of: Option<String>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let id = match &submenu_of {
            Some(label) => SharedString::from(format!("editor-menu-{label}")),
            None => SharedString::from("editor-menu"),
        };
        let mut panel = div()
            .id(id)
            .absolute()
            .left(px(left))
            .top(px(top))
            .min_w(px(220.))
            .max_h(px((viewport - 16.).max(80.)))
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(4.))
            .overflow_y_scroll()
            .rounded(px(crate::theme::RADIUS_LG))
            .border_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .text_color(t.text)
            .shadow(t.shadow_2())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                gpui::canvas(
                    {
                        let width = self.menu_width.clone();
                        move |painted: Bounds<Pixels>, _, _| width.set(painted.size.width)
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            );
        for entry in entries.iter() {
            if entry.separator {
                panel = panel.child(
                    div()
                        .my(px(crate::theme::SPACE_2))
                        .mx(px(6.))
                        .h(px(1.))
                        .w_full()
                        .bg(t.border_soft),
                );
                continue;
            }
            // A third level has no room for another flyout, so its rows open inline.
            if submenu_of.is_some() && !entry.children.is_empty() {
                panel = panel.child(
                    div()
                        .mt(px(crate::theme::SPACE_2))
                        .px(px(crate::theme::SPACE_4))
                        .py(px(crate::theme::SPACE_1))
                        .text_size(px(crate::theme::TEXT_XS))
                        .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                        .text_color(t.muted)
                        .child(entry.label.clone()),
                );
                for child in entry.children.iter() {
                    if child.separator {
                        panel = panel.child(
                            div()
                                .my(px(crate::theme::SPACE_2))
                                .mx(px(6.))
                                .h(px(1.))
                                .w_full()
                                .bg(t.border_soft),
                        );
                    } else {
                        panel = panel.child(self.menu_row(child, cx));
                    }
                }
                continue;
            }
            panel = panel.child(self.menu_row(entry, cx));
        }
        panel
    }

    fn menu_row(&self, entry: &MenuEntry, cx: &Context<Self>) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let row_id = SharedString::from(format!("menu-row-{}", entry.id));
        let active = self.menu_active.as_deref() == Some(entry.id.as_str());
        let mut row = div()
            .id(row_id)
            .h(px(crate::theme::CONTROL_MD))
            .min_h(px(crate::theme::CONTROL_MD))
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_3))
            .px(px(crate::theme::SPACE_4))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(rgba(0x00000000))
            .bg(if active {
                t.selected
            } else {
                rgba(0x00000000)
            })
            .text_size(px(crate::theme::TEXT_SM))
            .text_color(t.text)
            .child(
                div()
                    .w(px(16.))
                    .h(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if entry.checked {
                        icon("check", 14., t.accent).into_any_element()
                    } else {
                        div().into_any_element()
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(entry.label.clone()),
            );
        if !entry.shortcut.is_empty() {
            row = row.child(
                div()
                    .ml(px(crate::theme::SPACE_7))
                    .flex_none()
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .child(entry.shortcut.clone()),
            );
        }
        if !entry.children.is_empty() {
            row = row.child(icon("chevron-right", 14., t.muted));
        }
        if entry.disabled {
            return row.opacity(0.4);
        }
        if !entry.children.is_empty() {
            let opened = self.menu_sub.as_deref() == Some(entry.id.as_str());
            if opened {
                row = row.bg(t.selected);
            }
            let submenu = entry.clone();
            return row
                .cursor_pointer()
                .hover(move |d| d.bg(t.selected))
                .on_click(cx.listener(move |s, _, _, cx| s.open_submenu(&submenu, cx)));
        }
        if let Some(action) = entry.action.clone() {
            row = row
                .cursor_pointer()
                .hover(move |d| d.bg(t.selected))
                .active(move |d| d.bg(t.accent_tint))
                .on_click(cx.listener(move |s, _, w, cx| {
                    w.focus(&s.menu_focus);
                    s.run_menu(action.clone(), w, cx);
                }));
        }
        row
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
/// The rows a menu level can highlight with the keyboard, in render order. A submenu draws
/// its third level inline, so those child rows stand in for their header.
fn menu_rows(entries: &[MenuEntry], inline: bool) -> Vec<MenuEntry> {
    let mut rows = vec![];
    for entry in entries {
        if entry.separator || entry.disabled {
            continue;
        }
        if inline && !entry.children.is_empty() {
            rows.extend(
                entry
                    .children
                    .iter()
                    .filter(|child| !child.separator && !child.disabled)
                    .cloned(),
            );
        } else {
            rows.push(entry.clone());
        }
    }
    rows
}
/// The open submenu's entry and its row offset, so the flyout lines up with its parent.
fn find_submenu(entries: &[MenuEntry], id: &str, top: f32) -> Option<(MenuEntry, f32)> {
    let mut y = top + 4.;
    for entry in entries {
        if entry.separator {
            y += 18.;
            continue;
        }
        if entry.id == id {
            return Some((entry.clone(), y));
        }
        y += crate::theme::CONTROL_MD + 1.;
    }
    None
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
