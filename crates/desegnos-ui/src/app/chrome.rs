use super::*;
use super::actions::normalized;
use crate::{
    icons::icon,
    theme,
    ui,
};

const MENU_PADDING: f32 = 4.;
const MENU_BORDER: f32 = 1.;
const MENU_EDGE: f32 = 8.;
const MENU_GAP: f32 = 2.;
const MENU_MIN_WIDTH: f32 = 220.;
const MENU_MAX_WIDTH: f32 = 340.;
const MENU_ROW_INSET: f32 = MENU_PADDING + 2. * MENU_BORDER;

impl AppView {
    pub(super) fn choosing_file(&self) -> bool {
        fn picker(name: &str, args: &Value) -> bool {
            match name {
                "open_project" => !args["path"].is_string(),
                "save_project_copy"
                | "pick_project_save_path"
                | "pick_export_destination"
                | "pick_website_import_source"
                | "pick_project_location" => true,
                _ => false,
            }
        }
        self.pending.iter().any(|p| {
            picker(&p.command, &p.args)
                || p.command == "save_project_checked" && p.args["saveAs"] == true
        }) || self.native_queue.iter().any(|(name, args, _)| {
            picker(name, args) || name == "save_project_checked" && args["saveAs"] == true
        })
    }
    pub(super) fn show_panel(&mut self, panel: &'static str, cx: &mut Context<Self>) {
        self.dismiss_transient_overlays(cx);
        self.input_router.overlays.close_palette();
        if panel == "grid" && self.panel != Some(panel) {
            self.reset_grid_draft();
        }
        if panel=="assets" && self.panel!=Some(panel){self.asset_scroll.set_offset(point(px(0.),px(0.)));}
        self.panel = Some(panel);
        match panel {
            "history" => self.refresh_version_history(cx),
            "generation" => {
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

    pub(super) fn showing_settings(&self, section: SettingsSection) -> bool {
        self.panel == Some("settings") && self.settings_section == section
    }

    pub(super) fn open_settings(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.dismiss_transient_overlays(cx);
        self.input_router.overlays.close_palette();
        if self.showing_settings(section) {
            return;
        }
        self.clear_settings_credentials();
        self.panel = Some("settings");
        self.settings_section = section;
        match section {
            SettingsSection::General => {
                self.invoke("get_app_settings", json!({}), cx);
                self.invoke("get_project_location", json!({}), cx);
            }
            SettingsSection::Appearance => self.invoke("get_app_settings", json!({}), cx),
            SettingsSection::Ai => self.invoke("get_ai_settings", json!({"refreshModels":false}), cx),
            SettingsSection::WebSearch => {
                let temp_setup_running = self.pending.iter().any(|job| {
                    matches!(
                        job.command.as_str(),
                        "pull_temporary_web_search_image" | "run_temporary_web_search_setup"
                    )
                });
                self.cache.remove("web-search-settings-view");
                if temp_setup_running {
                    self.cache
                        .insert("web-search-provider-draft".into(), json!("temporary"));
                } else {
                    self.cache.remove("web-search-provider-draft");
                }
                self.cache.remove("web-search-settings-error");
                self.cache.remove("web-search-temporary-notice");
                self.fields.reset_prefix("web-search-setting-");
                self.invoke("get_web_search_settings", json!({}), cx);
            }
            SettingsSection::Mcp => {
                self.cache.remove("mcp-settings-error");
                self.invoke("get_mcp_settings", json!({}), cx);
            }
        }
        cx.notify();
    }

    pub(super) fn clear_settings_credentials(&mut self) {
        if self.showing_settings(SettingsSection::WebSearch) {
            self.fields.reset("web-search-setting-key");
        }
        if self.showing_settings(SettingsSection::Ai) {
            self.fields.reset("ai-key");
            self.fields.reset("image-key");
            self.cache.remove("ai-replacing-key");
        }
    }

    pub(super) fn close_tab(&mut self, id: String, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        self.invoke("__close_project", json!({"projectId":id}), cx);
    }

    pub(super) fn prepare_export(&mut self, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        self.cache.remove("export-error");
        let destination = self.export_destination();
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
        let project = self.session.project();
        let include_presenter_notes =
            super::project_panels::export_include_presenter_notes(&self.cache, project);
        self.invoke(
            "prepare_export",
            json!({
                "projectId": project.id,
                "revision": project.revision,
                "preview": false,
                "destination": destination,
                "pdfMode": pdf_mode,
                "includePresenterNotes": include_presenter_notes,
            }),
            cx,
        );
    }

    fn ai_connected(&self) -> bool {
        self.cache
            .get("ai")
            .is_some_and(|ai| ai["credential"]["configured"] == true)
    }

    pub(super) fn toggle_panel(&mut self, panel: &'static str, cx: &mut Context<Self>) {
        if self.panel == Some(panel) {
            self.on_close_request_history_panel();
            self.panel = None;
            cx.notify();
        } else {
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

    pub(super) fn render_header(&self, window: &Window, cx: &Context<Self>) -> Div {
        let t = theme::tokens(cx);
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
            .capture_any_mouse_down(cx.listener(|s, e: &MouseDownEvent, window, cx| {
                if e.button == MouseButton::Left && s.panel != Some("menu") {
                    s.capture_history_trigger_focus(window, cx);
                    if s.history_trigger_local { window.prevent_default(); }
                }
            }))
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, window, cx| {
                if s.panel == Some("menu") {
                    return;
                }
                let key = normalized(event.keystroke.key.as_str());
                if matches!(key.as_str(), "down" | "up") {
                    cx.stop_propagation();
                    s.capture_history_trigger_focus(window, cx);
                    window.focus(&s.menu_focus);
                    s.open_menu(key == "up", cx);
                }
            }));
        bar = bar.child(menu.on_click(cx.listener(|s, event: &ClickEvent, window, cx| {
            let keyboard = matches!(event, ClickEvent::Keyboard(_));
            if s.panel == Some("menu") {
                if keyboard {
                    s.activate_highlighted_menu_row(window, cx);
                } else {
                    s.close_menu(window, cx);
                }
            } else {
                if keyboard { s.capture_history_trigger_focus(window, cx); }
                if !s.history_trigger_local { window.focus(&s.menu_focus); }
                s.open_menu(false, cx);
            }
        })));
        if !open_projects.is_empty() {
            if let Some((active_idx, active_id)) = open_projects
                .iter()
                .enumerate()
                .find(|(_, tab)| tab["active"] == true)
                .and_then(|(idx, tab)| tab["id"].as_str().map(|id| (idx, id.to_owned())))
            {
                let win_w = f32::from(window.viewport_size().width).round() as i32;
                let bar_w = f32::from(self.project_tabs_scroll.bounds().size.width).round() as i32;
                let scroll_key = (active_id.clone(), open_projects.len(), win_w, bar_w);
                let mut last = self.last_scrolled_project_tab.borrow_mut();
                if last.as_ref() != Some(&scroll_key) {
                    *last = Some(scroll_key);
                    drop(last);
                    self.project_tabs_scroll.scroll_to_item(active_idx);
                    let view = cx.entity();
                    let target_id = active_id;
                    window.on_next_frame(move |window, cx| {
                        view.update(cx, |app, cx| {
                            let projects = app.workspace["openProjects"]
                                .as_array()
                                .cloned()
                                .unwrap_or_default();
                            let Some(idx) = projects.iter().position(|tab| {
                                tab["active"] == true && tab["id"].as_str() == Some(target_id.as_str())
                            }) else {
                                return;
                            };
                            let scroll = app.project_tabs_scroll.clone();
                            let viewport = scroll.bounds();
                            let new_win_w = f32::from(window.viewport_size().width).round() as i32;
                            let new_bar_w = f32::from(viewport.size.width).round() as i32;
                            *app.last_scrolled_project_tab.borrow_mut() =
                                Some((target_id, projects.len(), new_win_w, new_bar_w));
                            if let Some(item) = scroll.bounds_for_item(idx) {
                                let delta = if item.right() > viewport.right() {
                                    item.right() - viewport.right()
                                } else if item.left() < viewport.left() {
                                    item.left() - viewport.left()
                                } else {
                                    px(0.)
                                };
                                if delta != px(0.) {
                                    let offset = scroll.offset();
                                    let max_x = scroll.max_offset().width;
                                    let next_x = (offset.x - delta).clamp(-max_x, px(0.));
                                    scroll.set_offset(point(next_x, offset.y));
                                    cx.notify();
                                }
                            } else {
                                scroll.scroll_to_item(idx);
                                cx.notify();
                            }
                        });
                    });
                }
            }
            let mut tabs = div()
                .id("project-tabs")
                .flex()
                .items_center()
                .gap(px(2.))
                .flex_1()
                .min_w(px(0.))
                .overflow_x_scroll()
                .track_scroll(&self.project_tabs_scroll);
            for (index, tab) in open_projects.iter().enumerate() {
                let id = tab["id"].as_str().unwrap_or_default().to_owned();
                let name = tab["name"].as_str().unwrap_or("Untitled").to_owned();
                let active = tab["active"] == true;
                let dirty = tab["dirty"] == true || self.has_code_drafts_for(&tab["id"]);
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
                let label = div()
                    .id(SharedString::from(format!("tab-name-{id}")))
                    .h_full()
                    .min_w(px(0.))
                    .max_w(px(180.))
                    .flex()
                    .items_center()
                    .gap(px(theme::SPACE_2))
                    .pl(px(theme::SPACE_3))
                    .pr(px(theme::SPACE_2))
                    .rounded(px(theme::RADIUS_SM))
                    .border_1()
                    .border_color(rgba(0x00000000))
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(true)
                    .focus(move |s| s.border_color(t.accent))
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
                    )
                    .child(
                        div()
                            .w(px(6.))
                            .h(px(6.))
                            .flex_none()
                            .rounded_full()
                            .bg(if dirty { t.accent } else { rgba(0x00000000) }),
                    );
                row = row
                    .child(
                        label
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.flush_properties(cx);
                                s.paint_format = false;
                                s.home = false;
                                s.invoke("switch_project", json!({"projectId":switch}), cx);
                            })),
                    )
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
        } else {
            bar = bar.child(div().id("project-tabs-spacer").flex_1().min_w(px(0.)));
        }
        let mut actions = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(theme::SPACE_1))
            .ml_auto();
        let dark = gpui_component::Theme::global(cx).is_dark();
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
            let local_history = !self.input_router.has_active_gesture()
                && (self.fields.has_focused_text_input(window, cx) || self.code_has_focus(window, cx)
                    || self.preview_has_focus(window) || self.cef_inline_editing());
            let can_undo = local_history || self.can_undo_action();
            let can_redo = local_history || self.can_redo_action();
            let undo = ui::icon_button("bar-undo", "undo", cx).tooltip(ui::tip(format!(
                "{} · {}",
                if local_history { "Undo".into() } else { self.history_label(false) },
                super::actions::shortcut_label("undo")
            )));
            let undo = if can_undo { undo } else { ui::disabled(undo) };
            let undo = if can_undo {
                undo
                    .capture_any_mouse_down(cx.listener(|_, e: &MouseDownEvent, window, _| {
                        if e.button == MouseButton::Left {
                            window.prevent_default();
                        }
                    }))
                    .on_click(cx.listener(|s, _, window, cx| { s.route_history(false, false, window, cx); }))
            } else {
                undo
            };
            let redo = ui::icon_button("bar-redo", "redo", cx).tooltip(ui::tip(format!(
                "{} · {}",
                if local_history { "Redo".into() } else { self.history_label(true) },
                super::actions::shortcut_label("redo")
            )));
            let redo = if can_redo { redo } else { ui::disabled(redo) };
            let redo = if can_redo {
                redo
                    .capture_any_mouse_down(cx.listener(|_, e: &MouseDownEvent, window, _| {
                        if e.button == MouseButton::Left {
                            window.prevent_default();
                        }
                    }))
                    .on_click(cx.listener(|s, _, window, cx| { s.route_history(true, false, window, cx); }))
            } else {
                redo
            };
            let (pause_icon, pause_label, pause_tip) = if self.canvas_paused {
                ("play", "Resume", "Resume live canvas")
            } else {
                ("pause", "Pause", "Pause live canvas")
            };
            let pause = ui::labeled_icon("bar-pause", pause_icon, pause_label, compact, cx)
                .when(!compact, |d| d.min_w(px(78.)).justify_center())
                .tooltip(ui::tip(pause_tip));
            let pause = if self.canvas_paused {
                ui::active(pause, cx)
            } else {
                pause
            };
            actions = actions
                .child(undo)
                .child(redo)
                .child(pause.on_click(
                    cx.listener(|s, _, _, cx| s.toggle_canvas_pause(cx)),
                ));
            let preview_open = self.preview_open();
            let playing = self.play.is_some();
            let project = self.session.project();
            let browser_page = self.boundary_target(|project| {
                project.page(project.home_page_id).ok().or_else(|| project.pages.first())
            }).and_then(|(page, _)| project.page(page).ok())
                .is_some_and(|page| page.output == desegnos_core::OutputType::Webpage);
            let browser = preview_open || (!playing && browser_page);
            let (icon, label, action) = match (browser, playing || preview_open) {
                (true, true) => ("stop", "Close Preview", "preview"),
                (true, false) => ("monitor", "Preview", "preview"),
                (false, true) => ("stop", "Stop", "play"),
                (false, false) => ("play", "Play", "play"),
            };
            let present = ui::labeled_icon("bar-present", icon, label, compact, cx)
                .when(!compact, |d| d.min_w(px(112.)).justify_center())
                .tooltip(ui::tip(format!("{} · {}", label, super::actions::shortcut_label(action))));
            let present = if playing || preview_open { ui::active(present, cx) } else { present };
            actions = actions.child(present.on_click(cx.listener(move |s, _, w, cx| {
                if browser { s.preview(w, cx); } else { s.toggle_play(w, cx); }
            })));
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
            actions = actions
                .child(export.on_click(cx.listener(|s, _, _, cx| s.toggle_panel("export", cx))));
        }
        if !ai_connected && !self.showing_settings(SettingsSection::Ai) {
            let compact_ai = compact
                || (!on_start && project_open && f32::from(window.viewport_size().width) <= 1360.);
            actions = actions.child(
                ui::labeled_icon("bar-connect-ai", "tool-request", "Connect AI", compact_ai, cx)
                    .border_color(rgba(0x00000000))
                    .tooltip(ui::tip("Connect AI to generate"))
                    .on_click(cx.listener(|s, _, _, cx| s.open_settings(SettingsSection::Ai, cx))),
            );
        }
        bar.child(actions)
    }

    pub(super) fn menu_entries(&self) -> Vec<MenuEntry> {
        let on_start = self.home || self.workspace["project"].is_null();
        let project = self.workspace["project"].is_object();
        let can_edit = project && !on_start;
        let recovery = self.recoveries();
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
        items.push(menu_item("request-history", "Request history", MenuAction::RequestHistory, !can_edit));
        items.push(menu_item("version-history", "Version history", MenuAction::VersionHistory, !can_edit));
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
        let menu_history_label = |redo| {
            if self.history_trigger_local {
                (if redo { "Redo" } else { "Undo" }).to_owned()
            } else {
                self.history_label(redo)
            }
        };
        items.push(menu_item("undo", &menu_history_label(false), MenuAction::Undo, !self.can_undo_action()));
        items.push(menu_item("redo", &menu_history_label(true), MenuAction::Redo, !self.can_redo_action()));
        items.push(separator("history-divider"));
        items.push(separator("help-divider"));
        items.push(menu_item("settings", "Settings…", MenuAction::Settings(SettingsSection::General), false));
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
        items.push(menu_item(
            "send-feedback",
            "Send feedback…",
            MenuAction::SendFeedback,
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
        if !matches!(action, MenuAction::Undo | MenuAction::Redo) {
            self.history_trigger_focus = None;
            self.history_trigger_local = false;
        }
        match action {
            MenuAction::Undo => {
                self.restore_history_trigger_focus(window);
                self.route_history(false, false, window, cx);
            }
            MenuAction::Redo => {
                self.restore_history_trigger_focus(window);
                self.route_history(true, false, window, cx);
            }
            MenuAction::Home | MenuAction::New => {
                self.flush_properties(cx);
                self.close_preview_cef();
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
            MenuAction::Settings(section) => self.open_settings(section, cx),
            MenuAction::StyleGuide => self.show_panel("style", cx),
            MenuAction::ImportContext => self.show_panel("import", cx),
            MenuAction::ProjectBrief => self.show_panel("project", cx),
            MenuAction::RequestHistory => {
                self.clear_request_history_selection();
                self.show_panel("generation", cx);
            }
            MenuAction::VersionHistory => self.show_panel("history", cx),
            MenuAction::CheckUpdates => {
                self.invoke("check_for_updates", json!({}), cx);
                self.show_panel("updates", cx);
            }
            MenuAction::Help => self.show_panel("help", cx),
            MenuAction::SendFeedback => self.invoke("open_feedback", json!({}), cx),
        }
        cx.notify();
    }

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
        if let Some(focus) = self.history_trigger_focus.take() {
            window.focus(&focus);
        } else {
            window.focus(&self.menu_focus);
        }
        self.history_trigger_local = false;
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

    fn hover_menu_row(&mut self, entry: &MenuEntry, in_submenu: bool, cx: &mut Context<Self>) {
        if !in_submenu {
            self.menu_sub = (!entry.children.is_empty()).then(|| entry.id.clone());
        }
        self.menu_active = Some(entry.id.clone());
        self.menu_search.clear();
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
            if !matches!(action, MenuAction::Undo | MenuAction::Redo) {
                window.focus(&self.menu_focus);
            }
            self.run_menu(action, window, cx);
        }
    }

    fn activate_highlighted_menu_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.menu_entries();
        let (level, inline) = match self.menu_sub.as_deref()
            .and_then(|id| entries.iter().find(|entry| entry.id == id))
        {
            Some(entry) => (&entry.children[..], true),
            None => (&entries[..], false),
        };
        let rows = menu_rows(level, inline);
        if let Some(row) = rows.iter()
            .find(|row| self.menu_active.as_deref() == Some(row.id.as_str()))
            .or_else(|| rows.first())
        {
            let row = row.clone();
            self.menu_activate(&row, window, cx);
        }
    }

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
            .and_then(|id| entries.iter().find(|entry| entry.id == id))
        {
            Some(entry) => (entry.children.clone(), true),
            None => (entries, false),
        };
        let rows = menu_rows(&level, inline);
        let active = rows
            .iter()
            .position(|row| self.menu_active.as_deref() == Some(row.id.as_str()));
        let key = normalized(key);
        if rows.is_empty() && matches!(key.as_str(), "down" | "up") {
            return true;
        }
        if rows.is_empty() && matches!(key.as_str(), "home" | "end") {
            self.menu_active = None;
            self.menu_search.clear();
            cx.notify();
            return true;
        }
        if let Some(next) = Self::menu_move(rows.len(), active, &key) {
            self.menu_active = Some(rows[next].id.clone());
            self.menu_search.clear();
            cx.notify();
            return true;
        }
        match key.as_str() {
            "right" => {
                if inline {
                    return false;
                }
                match rows.get(active.unwrap_or(0)) {
                    Some(row) if !row.children.is_empty() => {
                        let entry = row.clone();
                        self.open_submenu(&entry, cx);
                        true
                    }
                    _ => true,
                }
            }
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
            "enter" | "space" if !event.keystroke.modifiers.modified() => {
                if !self.menu_focus.is_focused(window) {
                    self.activate_highlighted_menu_row(window, cx);
                }
                true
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
                let start = active.map_or(0, |i| i + 1);
                for offset in 0..rows.len() {
                    let row = &rows[(start + offset) % rows.len()];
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

    pub(super) fn render_menu_dropdown(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let bounds = self.menu_bounds.get();
        let viewport = window.viewport_size();
        let left = (bounds.left() - px(12.)).clamp(
            px(MENU_EDGE),
            (viewport.width - px(MENU_EDGE + MENU_MIN_WIDTH)).max(px(MENU_EDGE)),
        );
        let top = bounds.bottom() + px(4.);
        let scrim = div()
            .id("menu-scrim")
            .absolute()
            .top(px(TOP as f32))
            .left_0()
            .w_full()
            .h((viewport.height - px(TOP as f32)).max(px(0.)))
            .occlude()
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.panel = None;
                    s.menu_sub = None;
                    s.menu_active = None;
                    s.menu_search.clear();
                    cx.notify();
                }),
            )
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        let entries = self.menu_entries();
        div()
            .id("menu-layer")
            .absolute()
            .inset_0()
            .size_full()
            .child(scrim)
            .child(
                self.menu_level(&entries, None, cx)
                    .absolute()
                    .left(left)
                    .top(top)
                    .max_w(
                        (viewport.width - left - px(MENU_EDGE))
                            .clamp(px(MENU_MIN_WIDTH), px(MENU_MAX_WIDTH)),
                    )
                    .max_h((viewport.height - top - px(MENU_EDGE)).max(px(32.)))
                    .on_mouse_down_out(cx.listener(|s, e: &MouseDownEvent, _, cx| {
                        if !s.menu_bounds.get().contains(&e.position) && s.panel == Some("menu") {
                            s.panel = None;
                            s.menu_sub = None;
                            s.menu_active = None;
                            s.menu_search.clear();
                            cx.notify();
                        }
                    })),
            )
    }

    fn menu_level(
        &self,
        entries: &[MenuEntry],
        submenu_of: Option<&str>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let id = match submenu_of {
            Some(id) => SharedString::from(format!("editor-menu-{id}")),
            None => SharedString::from("editor-menu"),
        };
        let mut panel = div()
            .id(id)
            .min_w(px(MENU_MIN_WIDTH))
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(MENU_PADDING))
            .overflow_y_scroll()
            .rounded(px(crate::theme::RADIUS_LG))
            .border_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .text_color(t.text)
            .shadow(t.shadow_2())
            .occlude()
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        for entry in entries.iter() {
            if entry.separator {
                panel = panel.child(
                    div()
                        .my(px(crate::theme::SPACE_2))
                        .mx(px(6.))
                        .h(px(1.))
                        .bg(t.border_soft),
                );
                continue;
            }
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
                                .bg(t.border_soft),
                        );
                    } else {
                        panel = panel.child(self.menu_row(child, true, cx));
                    }
                }
                continue;
            }
            let mut row = self.menu_row(entry, submenu_of.is_some(), cx);
            if submenu_of.is_none()
                && !entry.disabled
                && !entry.children.is_empty()
                && self.menu_sub.as_deref() == Some(entry.id.as_str())
            {
                let flyout = self.menu_level(&entry.children, Some(&entry.id), cx);
                row = row.child(menu_flyout(flyout));
            }
            panel = panel.child(row);
        }
        panel
    }

    fn menu_row(
        &self,
        entry: &MenuEntry,
        in_submenu: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let row_id = SharedString::from(format!("menu-row-{}", entry.id));
        let active = self.menu_active.as_deref() == Some(entry.id.as_str())
            || self.menu_sub.as_deref() == Some(entry.id.as_str());
        let mut row = div()
            .id(row_id)
            .h(px(crate::theme::CONTROL_MD))
            .min_h(px(crate::theme::CONTROL_MD))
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
                    .truncate()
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
        let hover_entry = entry.clone();
        row = row.cursor_pointer().on_hover(cx.listener(move |s, hovered, _, cx| {
            if *hovered {
                s.hover_menu_row(&hover_entry, in_submenu, cx);
            }
        }));
        if !entry.children.is_empty() {
            let submenu = entry.clone();
            return row.on_click(cx.listener(move |s, _, _, cx| s.open_submenu(&submenu, cx)));
        }
        if let Some(action) = entry.action.clone() {
            row = row
                .active(move |d| d.bg(t.accent_tint))
                .on_click(cx.listener(move |s, _, w, cx| {
                    if !matches!(action, MenuAction::Undo | MenuAction::Redo) {
                        w.focus(&s.menu_focus);
                    }
                    s.run_menu(action.clone(), w, cx);
                }));
        }
        row
    }
}

#[derive(Clone)]
pub(super) enum MenuAction {
    Undo,
    Redo,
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
    Settings(SettingsSection),
    StyleGuide,
    ImportContext,
    ProjectBrief,
    RequestHistory,
    VersionHistory,
    CheckUpdates,
    Help,
    SendFeedback,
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
fn menu_flyout(flyout: Stateful<Div>) -> impl IntoElement {
    gpui::canvas(
        move |trigger: Bounds<Pixels>, window, cx| {
            if !window.content_mask().bounds.intersects(&trigger) {
                return;
            }
            let viewport = window.viewport_size();
            let inset = px(MENU_ROW_INSET + MENU_GAP + MENU_EDGE);
            let left_space = trigger.left() - inset;
            let right_space = viewport.width - trigger.right() - inset;
            let mut flyout = flyout
                .max_w(left_space.max(right_space).clamp(px(MENU_MIN_WIDTH), px(MENU_MAX_WIDTH)))
                .max_h((viewport.height - px(2. * MENU_EDGE)).max(px(32.)))
                .into_any_element();
            let size = flyout.layout_as_root(
                size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                window,
                cx,
            );
            window.defer_draw(flyout, flyout_origin(trigger, size, viewport), 1);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn flyout_origin(
    trigger: Bounds<Pixels>,
    flyout: Size<Pixels>,
    viewport: Size<Pixels>,
) -> Point<Pixels> {
    let inset = px(MENU_ROW_INSET + MENU_GAP);
    let right = trigger.right() + inset;
    let left = trigger.left() - inset - flyout.width;
    let margin = px(MENU_EDGE);
    let last_x = (viewport.width - margin - flyout.width).max(margin);
    let x = if right <= last_x {
        right
    } else if left >= margin || trigger.left() > viewport.width - trigger.right() {
        left
    } else {
        right
    };
    let top = trigger.top() - px(MENU_ROW_INSET);
    point(
        x.clamp(margin, last_x),
        top.clamp(margin, (viewport.height - margin - flyout.height).max(margin)),
    )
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

#[cfg(test)]
mod menu_layout_tests {
    use super::flyout_origin;
    use gpui::{Bounds, Pixels, point, px, size};

    fn trigger(x: f32, y: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(208.), px(26.)),
        }
    }

    #[test]
    fn flyout_lines_up_with_trigger_content_on_the_right() {
        assert_eq!(
            flyout_origin(trigger(744., 382.), size(px(220.), px(68.)), size(px(1380.), px(900.))),
            point(px(960.), px(376.)),
        );
    }

    #[test]
    fn flyout_flips_to_the_left_without_covering_its_trigger() {
        assert_eq!(
            flyout_origin(trigger(744., 382.), size(px(220.), px(68.)), size(px(1000.), px(900.))),
            point(px(516.), px(376.)),
        );
    }

    #[test]
    fn flyout_shifts_up_to_remain_visible_near_the_bottom_edge() {
        assert_eq!(
            flyout_origin(trigger(500., 530.), size(px(220.), px(190.)), size(px(1000.), px(600.))),
            point(px(716.), px(402.)),
        );
    }
}
