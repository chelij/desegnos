use super::*;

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

    pub(super) fn render_header(&self, cx: &Context<Self>) -> Div {
        let on_start = self.home || self.workspace["project"].is_null();
        let mut tabs = div()
            .h(px(40.))
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .border_b_1()
            .border_color(chrome_color(0xe6e6e6, cx))
            .child(self.button(
                "home",
                "desegnos",
                |s, _, cx| {
                    s.flush_properties(cx);
                    s.hold_pan = false;
                    s.hold_zoom = false;
                    s.cache.remove("playing-preview");
                    s.play = None;
                    s.home = true;
                    s.web = None;
                    s.preview_url = None;
                    cx.notify();
                },
                cx,
            ));
        for tab in self.workspace["openProjects"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            let id = tab["id"].as_str().unwrap_or_default().to_owned();
            let switch = id.clone();
            let label = format!(
                "{}{}",
                tab["name"].as_str().unwrap_or("Untitled"),
                if tab["dirty"] == true { " •" } else { "" }
            );
            tabs = tabs.child(
                div()
                    .flex()
                    .items_center()
                    .rounded_sm()
                    .bg(chrome_color(
                        if tab["active"] == true {
                            0xe9e9e9
                        } else {
                            0xffffff
                        },
                        cx,
                    ))
                    .child(self.button(
                        &format!("tab-{id}"),
                        &label,
                        move |s, _, cx| {
                            s.flush_properties(cx);
                            s.home = false;
                            s.invoke("switch_project", json!({"projectId":switch}), cx);
                        },
                        cx,
                    ))
                    .child(self.button(
                        &format!("close-tab-{id}"),
                        "×",
                        move |s, _, cx| s.close_tab(id.clone(), cx),
                        cx,
                    )),
            );
        }
        tabs = tabs.child(self.button(
            "add-project",
            "+",
            |s, _, cx| {
                s.home = true;
                cx.notify();
            },
            cx,
        ));
        let dark = gpui_component::Theme::global(cx).is_dark();
        let mut commands = div()
            .h(px(44.))
            .flex()
            .items_center()
            .px_2()
            .gap_1()
            .child(self.button("menu", "Menu", |s, _, cx| s.show_panel("menu", cx), cx));
        if on_start {
            commands = commands.child(div().flex_1()).child(self.button(
                "theme-toggle",
                if dark { "Light mode" } else { "Dark mode" },
                move |s, _, cx| {
                    s.invoke(
                        "set_editor_theme",
                        json!({"value":if dark {"light"} else {"dark"}}),
                        cx,
                    )
                },
                cx,
            ));
            if self.workspace["project"].is_object() {
                commands = commands.child(self.button(
                    "home-import",
                    "Import",
                    |s, _, cx| s.show_panel("import", cx),
                    cx,
                ));
            }
        } else {
            commands = commands
                .child(self.button("save", "Save", |s, _, cx| s.save(cx), cx))
                .child(self.button(
                    "undo",
                    "Undo",
                    |s, _, cx| s.undo(cx),
                    cx,
                ))
                .child(self.button(
                    "redo",
                    "Redo",
                    |s, _, cx| s.redo(cx),
                    cx,
                ))
                .child(self.button(
                    "history",
                    "History",
                    |s, _, cx| s.show_panel("history", cx),
                    cx,
                ))
                .child(div().flex_1())
                .child(self.button("ai-settings", "AI", |s, _, cx| s.show_panel("ai", cx), cx))
                .child(self.button(
                    "generation",
                    "Generate",
                    |s, _, cx| s.prepare_generation(cx),
                    cx,
                ))
                .child(self.button(
                    "export",
                    "Export",
                    |s, _, cx| s.show_panel("export", cx),
                    cx,
                ))
                .child(self.button(
                    "play",
                    if self.play.is_some() || self.cache.contains_key("playing-preview") {
                        "Stop"
                    } else {
                        "Play"
                    },
                    |s, w, cx| s.toggle_play(w, cx),
                    cx,
                ))
                .child(self.button(
                    "preview",
                    if self.preview_open() {
                        "Close preview"
                    } else {
                        "Preview"
                    },
                    |s, w, cx| s.preview(w, cx),
                    cx,
                ));
        }
        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h(px(TOP as f32))
            .bg(chrome_color(0xffffff, cx))
            .border_b_1()
            .border_color(chrome_color(0xd4d4d4, cx))
            .flex()
            .flex_col()
            .child(tabs)
            .child(commands)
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
