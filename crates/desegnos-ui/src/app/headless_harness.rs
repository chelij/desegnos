use super::*;
use crate::backend::WorkspaceReply;
use core::prelude::v1::test;
use gpui::{
    Bounds, Modifiers, Pixels, Size, TestAppContext, VisualTestContext, WindowBounds,
    WindowOptions, point, px, size,
};
use gpui_component::Root;
use std::sync::Mutex;

pub(super) struct MockBackendState {
    pub(super) session: Option<Session>,
    pub(super) dirty: bool,
    pub(super) calls: Vec<(String, Value)>,
    pub(super) settings: Value,
    pub(super) mcp_enabled: bool,
    pub(super) mcp_error: Option<String>,
    pub(super) mcp_fail_next: Option<String>,
    pub(super) mcp_fail_rpc_next: Option<String>,
}

impl Default for MockBackendState {
    fn default() -> Self {
        Self {
            session: None,
            dirty: false,
            calls: Vec::new(),
            settings: json!({
                "showStartPage": true,
                "editorTheme": "light",
                "editorUiScale": null,
                "pasteMode": "unlinked",
                "requestEnterSends": true,
            }),
            mcp_enabled: true,
            mcp_error: None,
            mcp_fail_next: None,
            mcp_fail_rpc_next: None,
        }
    }
}

impl MockBackendState {
    pub(super) fn workspace_reply(&self) -> ReplyValue {
        match &self.session {
            Some(session) => {
                let project = session.project().clone();
                let history = session.history();
                let can_undo = history.position > history.start;
                let can_redo = history.position < history.end;
                let metadata = json!({
                    "project": Value::Null,
                    "path": null,
                    "dirty": self.dirty,
                    "untitled": true,
                    "canUndo": can_undo,
                    "canRedo": can_redo,
                    "history": {
                        "sessionId": history.session_id,
                        "start": history.start,
                        "position": history.position,
                        "end": history.end,
                        "version": history.version,
                        "canUndo": can_undo,
                        "canRedo": can_redo,
                    },
                    "recovery": null,
                    "recoveries": [],
                    "recoveryError": null,
                    "openProjects": [{
                        "id": project.id,
                        "name": project.name,
                        "active": true,
                        "dirty": self.dirty,
                    }],
                    "anyDirty": self.dirty,
                    "pointerStates": [],
                    "canGenerateFromBrief": false,
                });
                ReplyValue::Workspace(Box::new(WorkspaceReply {
                    project,
                    picture_ids: None,
                    metadata,
                }))
            }
            None => ReplyValue::Value(json!({
                "project": null,
                "path": null,
                "dirty": false,
                "untitled": true,
                "canUndo": false,
                "canRedo": false,
                "history": {"canUndo": false, "canRedo": false},
                "recovery": null,
                "recoveries": [],
                "recoveryError": null,
                "openProjects": [],
                "anyDirty": false,
                "pointerStates": [],
                "canGenerateFromBrief": false,
            })),
        }
    }

    fn handle(&mut self, command: &str, args: &Value) -> Reply {
        self.calls.push((command.to_owned(), args.clone()));
        match command {
            "get_workspace" => Ok(self.workspace_reply()),
            "get_app_settings" => Ok(ReplyValue::Value(self.settings.clone())),
            "set_editor_theme" => {
                if let Some(theme) = args.get("value").cloned() {
                    self.settings["editorTheme"] = theme;
                }
                Ok(ReplyValue::Value(self.settings.clone()))
            }
            "set_paste_mode" => {
                if let Some(mode) = args.get("value").cloned() {
                    self.settings["pasteMode"] = mode;
                }
                Ok(ReplyValue::Value(self.settings.clone()))
            }
            "set_request_enter_sends" => {
                if let Some(flag) = args.get("value").cloned() {
                    self.settings["requestEnterSends"] = flag;
                }
                Ok(ReplyValue::Value(self.settings.clone()))
            }
            "set_editor_ui_scale" => {
                if let Some(scale) = args.get("value").cloned() {
                    self.settings["editorUiScale"] = scale;
                }
                Ok(ReplyValue::Value(self.settings.clone()))
            }
            "get_recent_projects" => Ok(ReplyValue::Value(json!({"projects": []}))),
            "get_project_location" => {
                Ok(ReplyValue::Value(json!({"path": "/tmp/Desegnos", "customized": false})))
            }
            "get_ai_settings" => Ok(ReplyValue::Value(json!({
                "provider": "openai",
                "model": "gpt-5",
                "catalogue": [],
                "credential": {"configured": false},
                "chatgpt": {"signIn": {"status": "signedOut"}},
            }))),
            "get_web_search_settings" => Ok(ReplyValue::Value(json!({
                "preferences": { "provider": "automatic", "searxngUrl": null },
                "keySaved": false,
                "vaultError": null,
                "automaticProvider": null,
                "environmentFirecrawlKey": false,
            }))),
            "check_temporary_web_search" => Ok(ReplyValue::Value(json!({
                "preferences": { "provider": "automatic", "searxngUrl": null },
                "keySaved": false,
                "vaultError": null,
                "automaticProvider": null,
                "environmentFirecrawlKey": false,
                "temporaryStatus": {
                    "state": "missingEngine",
                    "imageCached": false,
                    "message": "No local container engine found. Install Docker Desktop or Podman (with a Linux machine) for optional Temporary SearXNG, or choose My SearXNG or Firecrawl.",
                    "setup": {
                        "summary": "Install a local Linux-container engine (optional).",
                        "options": [
                            {
                                "id": "installDockerDesktop",
                                "kind": "packageInstall",
                                "title": "Docker Desktop",
                                "actionLabel": "Install Docker Desktop",
                                "source": "Microsoft winget (Docker.DockerDesktop)",
                                "requirements": "Windows 10/11 with WSL 2 and hardware virtualization enabled.",
                                "privilegeNote": "Windows may request administrator permission and a restart.",
                                "secondaryActionId": "openDockerDownload",
                                "secondaryActionLabel": "Official download",
                                "primary": true,
                                "cancellable": true
                            },
                            {
                                "id": "installPodman",
                                "kind": "packageInstall",
                                "title": "Podman",
                                "actionLabel": "Install Podman",
                                "source": "Microsoft winget (RedHat.Podman)",
                                "requirements": "Windows 10/11 with WSL 2 and virtualization enabled.",
                                "privilegeNote": "Windows may request administrator permission.",
                                "primary": false,
                                "cancellable": true
                            }
                        ],
                        "guidance": "Desegnos never installs software without your explicit click."
                    }
                }
            }))),
            "run_temporary_web_search_setup" => Ok(ReplyValue::Value(json!({
                "preferences": { "provider": "automatic", "searxngUrl": null },
                "keySaved": false,
                "vaultError": null,
                "automaticProvider": null,
                "environmentFirecrawlKey": false,
                "temporaryStatus": {
                    "state": "needsImage",
                    "engine": "docker",
                    "imageCached": false,
                    "message": "Local Docker is running, but docker.io/searxng/searxng:latest is not downloaded yet."
                },
                "temporarySetupOutcome": {
                    "kind": "completed",
                    "message": "Docker Desktop is installed and running. Click Download SearXNG image when you are ready."
                }
            }))),
            "cancel_temporary_web_search_setup" => Ok(ReplyValue::Value(json!(null))),
            "new_untitled_project" => {
                let template = serde_json::from_value::<CanvasTemplate>(
                    args.get("template").cloned().unwrap_or_else(|| json!("blank")),
                )
                .unwrap_or(CanvasTemplate::Blank);
                let project =
                    Project::untitled_document("Untitled".into(), Appearance::Light, template)
                        .map_err(|e| json!({"kind": "command", "message": e.to_string()}))?;
                self.session = Some(
                    Session::new(project)
                        .map_err(|e| json!({"kind": "command", "message": e.to_string()}))?,
                );
                self.dirty = false;
                Ok(self.workspace_reply())
            }
            "open_project" => {
                let Some(path_str) = args["path"].as_str() else {
                    return Ok(ReplyValue::Value(json!(null)));
                };
                if path_str.ends_with("missing.desegnos") {
                    return Err(json!({"kind": "command", "message": "Project file does not exist."}));
                }
                let stem = std::path::Path::new(path_str)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Opened Project");
                let project = Project::untitled_document(
                    stem.into(),
                    Appearance::Light,
                    CanvasTemplate::Website,
                )
                .map_err(|e| json!({"kind": "command", "message": e.to_string()}))?;
                self.session = Some(
                    Session::new(project)
                        .map_err(|e| json!({"kind": "command", "message": e.to_string()}))?,
                );
                self.dirty = false;
                Ok(self.workspace_reply())
            }
            "edit_project" | "edit_project_delta" => {
                let Some(session) = self.session.as_mut() else {
                    return Err(json!({"kind": "command", "message": "No open project"}));
                };
                let cmd: Command = serde_json::from_value(args["command"].clone())
                    .map_err(|e| json!({"kind": "command", "message": e.to_string()}))?;
                let revision = args
                    .get("revision")
                    .and_then(Value::as_u64)
                    .unwrap_or_else(|| session.project().revision);
                session
                    .execute(revision, cmd)
                    .map_err(|e| json!({"kind": "command", "message": e.to_string()}))?;
                self.dirty = true;
                Ok(self.workspace_reply())
            }
            "undo_project" | "undo_project_delta" => {
                let Some(session) = self.session.as_mut() else {
                    return Err(json!({"kind": "command", "message": "No open project"}));
                };
                session
                    .undo()
                    .map_err(|e| json!({"kind": "command", "message": e.to_string()}))?;
                Ok(self.workspace_reply())
            }
            "redo_project" | "redo_project_delta" => {
                let Some(session) = self.session.as_mut() else {
                    return Err(json!({"kind": "command", "message": "No open project"}));
                };
                session
                    .redo()
                    .map_err(|e| json!({"kind": "command", "message": e.to_string()}))?;
                Ok(self.workspace_reply())
            }
            "save_project_checked" | "save_untitled_project" => {
                self.dirty = false;
                match self.workspace_reply() {
                    ReplyValue::Workspace(ws) => Ok(ReplyValue::Saved(ws)),
                    other => Ok(other),
                }
            }
            "get_mcp_settings" => Ok(ReplyValue::Value(json!({
                "enabled": self.mcp_enabled,
                "running": self.mcp_enabled,
                "url": if self.mcp_enabled { json!("http://127.0.0.1:41234/mcp") } else { Value::Null },
                "token": if self.mcp_enabled { json!("test-mcp-token-0123456789abcdef") } else { Value::Null },
                "stdioBinaryPath": "C:\\Users\\test\\desegnos-mcp.exe",
                "toolCount": 25,
                "error": self.mcp_error,
            }))),
            "set_mcp_enabled" => {
                if let Some(err) = self.mcp_fail_rpc_next.take() {
                    return Err(json!({ "kind": "command", "message": err }));
                }
                if let Some(err) = self.mcp_fail_next.take() {
                    self.mcp_enabled = false;
                    self.mcp_error = Some(err.clone());
                    return Ok(ReplyValue::Value(json!({
                        "enabled": false,
                        "running": false,
                        "url": Value::Null,
                        "token": Value::Null,
                        "stdioBinaryPath": "C:\\Users\\test\\desegnos-mcp.exe",
                        "toolCount": 25,
                        "error": err,
                    })));
                }
                let enabled = args["enabled"].as_bool().unwrap_or(true);
                self.mcp_enabled = enabled;
                self.mcp_error = None;
                Ok(ReplyValue::Value(json!({
                    "enabled": enabled,
                    "running": enabled,
                    "url": if enabled { json!("http://127.0.0.1:41234/mcp") } else { Value::Null },
                    "token": if enabled { json!("test-mcp-token-0123456789abcdef") } else { Value::Null },
                    "stdioBinaryPath": "C:\\Users\\test\\desegnos-mcp.exe",
                    "toolCount": 25,
                    "error": null,
                })))
            }
            "rotate_mcp_token" => Ok(ReplyValue::Value(json!({
                "enabled": true,
                "running": true,
                "url": "http://127.0.0.1:41234/mcp",
                "token": "rotated-mcp-token-fedcba9876543210",
                "stdioBinaryPath": "C:\\Users\\test\\desegnos-mcp.exe",
                "toolCount": 25,
                "error": null,
            }))),
            "apply_inline_proposed_code" => Ok(ReplyValue::Value(json!({
                "runId": args["threadId"],
                "threadId": args["threadId"],
                "projectId": args["projectId"],
                "owner": args["expectedOwner"],
                "status": "applied",
                "changed": true,
                "summary": "Applied AI code proposal.",
                "conflicts": [],
                "proposedLayouts": [],
                "history": [],
            }))),
            "start_inline_edit" => Ok(ReplyValue::Value(json!({
                "runId": Uuid::new_v4(),
                "threadId": Uuid::new_v4(),
                "projectId": args["projectId"],
                "owner": args["expectedOwner"],
                "status": "working",
                "step": "Thinking…",
                "pageId": args["pageId"],
                "sizeId": args["sizeId"],
                "elementIds": args["elementIds"],
                "generationMode": args["generationMode"],
                "history": [{"role": "user", "text": args["prompt"]}],
            }))),
            "pending_crash_report" => Ok(ReplyValue::Value(Value::Null)),
            "end_history_step"
            | "close_preview"
            | "save_dock_layout"
            | "set_panel_layout"
            | "set_dock_layout"
            | "get_update_status"
            | "list_canvas_fonts"
            | "get_project_history"
            | "get_project_assets"
            | "list_request_history"
            | "get_request_history"
            | "get_inline_edit"
            | "get_ai_usage"
            | "list_reference_items"
            | "get_element_request_draft" => Ok(ReplyValue::Value(json!({}))),
            other => Err(json!({
                "kind": "command",
                "message": format!("Unexpected mock backend command: {other}")
            })),
        }
    }
}

pub(super) struct HeadlessEditor {
    pub(super) visual: VisualTestContext,
    pub(super) view: Entity<AppView>,
    pub(super) state: Arc<Mutex<MockBackendState>>,
}

#[allow(dead_code)]
impl HeadlessEditor {
    pub(super) fn mount(
        cx: &mut TestAppContext,
        viewport: Size<Pixels>,
        initial_project: Option<Project>,
    ) -> Self {
        cx.set_assets(crate::assets::Assets);
        cx.update(|app| {
            gpui_component::init(app);
            super::code_drawer::bind_keys(app);
            crate::theme::load_fonts(app);
        });

        let mut mock_state = MockBackendState::default();
        if let Some(project) = initial_project {
            mock_state.session = Some(Session::new(project).expect("valid test project"));
        }
        let state = Arc::new(Mutex::new(mock_state));
        let handler_state = state.clone();
        let backend = Backend::mock(move |cmd, args| {
            handler_state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .handle(cmd, args)
        });

        let view_slot: Rc<RefCell<Option<Entity<AppView>>>> = Rc::default();
        let view_out = view_slot.clone();
        let window = cx.update(|app| {
            app.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        viewport,
                    ))),
                    ..Default::default()
                },
                move |window, app| {
                    let view = app.new(|cx| {
                        let mut view = AppView::new(backend, None, window, cx);
                        view.invoke("get_workspace", json!({}), cx);
                        view.invoke("get_app_settings", json!({}), cx);
                        view.invoke("get_mcp_settings", json!({}), cx);
                        view
                    });
                    *view_out.borrow_mut() = Some(view.clone());
                    app.new(|cx| Root::new(view, window, cx))
                },
            )
            .expect("headless test window")
        });

        let mut visual = VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let view = view_slot.borrow().clone().expect("mounted AppView");
        visual.update_window_entity(&view, |app, window, cx| {
            window.activate_window();
            if !app.workspace["project"].is_null() {
                app.home = false;
            }
            cx.notify();
            let _ = window.window_title();
        });
        visual.run_until_parked();
        let _ = visual.refresh();
        visual.run_until_parked();

        Self {
            visual,
            view,
            state,
        }
    }

    pub(super) fn settle(&mut self) {
        let _ = self.visual.refresh();
        self.visual.run_until_parked();
    }

    pub(super) fn bounds(&mut self, selector: &str) -> Option<Bounds<Pixels>> {
        self.visual.debug_bounds(selector)
    }

    pub(super) fn expect_bounds(&mut self, selector: &str) -> Bounds<Pixels> {
        self.bounds(selector)
            .unwrap_or_else(|| panic!("expected rendered debug_bounds for #{selector}"))
    }

    pub(super) fn click(&mut self, selector: &str) {
        let bounds = self.expect_bounds(selector);
        let center = point(
            bounds.origin.x + bounds.size.width * 0.5,
            bounds.origin.y + bounds.size.height * 0.5,
        );
        self.visual.simulate_click(center, Modifiers::none());
    }

    pub(super) fn calls(&self) -> Vec<(String, Value)> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .calls
            .clone()
    }

    pub(super) fn clear_calls(&self) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .calls
            .clear();
    }

    pub(super) fn revision(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .session
            .as_ref()
            .map_or(0, |s| s.project().revision)
    }
}

#[gpui::test]
fn headless_harness_mounts_canonical_project_and_records_id_debug_bounds(cx: &mut TestAppContext) {
    let project =
        Project::untitled_document("Harness check".into(), Appearance::Light, CanvasTemplate::Website)
            .expect("website template");
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));

    let menu = editor.expect_bounds("bar-menu");
    let dock = editor.expect_bounds("editor-dock");
    let zoom = editor.expect_bounds("status-zoom");
    let save = editor.expect_bounds("status-save");

    assert!(f32::from(menu.size.width) > 40.0);
    assert!(f32::from(dock.size.width) >= 200.0);
    assert!(f32::from(zoom.size.width) >= 52.0);
    assert!(f32::from(save.size.width) > 20.0);
}

fn canonical_two_layout_project() -> (Project, Uuid, Uuid, Uuid, Uuid, Uuid) {
    let mut project = Project::new(
        "Canonical UI Test".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("new project");
    let page_id = project.home_page_id;
    let desktop_size = project.pages[0].base_size_id();
    let phone_size = Uuid::from_u128(0x3290_0002);
    let desktop_box = Uuid::from_u128(0x3290_0011);
    let phone_box = Uuid::from_u128(0x3290_0012);

    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(r#"<main><div data-d="{desktop_box}" class="hero">Desktop</div></main>"#),
            css: format!(
                "/* desegnos-inspector */\n[data-d=\"{desktop_box}\"] {{\n  opacity: 0.8;\n}}\n"
            ),
            js: String::new(),
        }
        .into(),
    ));
    let mut phone = desegnos_core::PageSize::new_document(
        phone_size,
        "Phone".into(),
        390,
        844,
        desegnos_core::BoundaryKind::Screen,
        1400.,
        0.,
    );
    phone.replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(r#"<main><div data-d="{phone_box}" class="hero">Phone</div></main>"#),
            css: format!(
                "/* desegnos-inspector */\n[data-d=\"{phone_box}\"] {{\n  opacity: 0.9;\n}}\n"
            ),
            js: String::new(),
        }
        .into(),
    ));
    project.pages[0].sizes.push(phone);
    (project, page_id, desktop_size, phone_size, desktop_box, phone_box)
}

#[gpui::test]
fn des329_escape_and_invalid_blur_revert_property_input_with_zero_mutation(
    cx: &mut TestAppContext,
) {
    let (project, page_id, size_id, _, box_id, _) = canonical_two_layout_project();
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, box_id, size_id));
        app.boundary = Some((page_id, size_id));
        cx.notify();
    });
    editor.visual.run_until_parked();

    let rev_before = editor.revision();
    editor.clear_calls();

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let state = app
            .fields
            .inputs
            .get("property-opacity")
            .expect("property-opacity mounted")
            .state
            .clone();
        state.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_value("45".to_owned(), window, cx);
        });
    });
    editor.visual.run_until_parked();
    editor.visual.simulate_keystrokes("escape");
    editor.visual.run_until_parked();

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let text = app
            .fields
            .inputs
            .get("property-opacity")
            .unwrap()
            .state
            .read(cx)
            .value()
            .to_string();
        assert_eq!(text, "80", "Escape must revert PropertyInput draft to initial");
        assert_eq!(
            app.selected,
            Some((page_id, box_id, size_id)),
            "Escape inside PropertyInput must keep selection intact"
        );
        assert!(app.focus.is_focused(window), "Escape must restore canvas focus");
    });
    assert_eq!(editor.revision(), rev_before);
    assert!(
        !editor.calls().iter().any(|(cmd, _)| cmd.starts_with("edit_project")),
        "Escape must produce 0 backend edit calls"
    );

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let state = app
            .fields
            .inputs
            .get("property-opacity")
            .unwrap()
            .state
            .clone();
        state.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_value("not-a-number".to_owned(), window, cx);
        });
    });
    editor.visual.run_until_parked();
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        window.focus(&app.focus);
        cx.notify();
    });
    editor.visual.run_until_parked();

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        let text = app
            .fields
            .inputs
            .get("property-opacity")
            .unwrap()
            .state
            .read(cx)
            .value()
            .to_string();
        assert_eq!(text, "80", "Invalid Blur must revert PropertyInput to initial");
        assert!(
            app.fields.constraints.contains_key("property-opacity"),
            "Invalid Blur must surface constraint feedback"
        );
    });
    assert_eq!(editor.revision(), rev_before);
    assert!(!editor.calls().iter().any(|(cmd, _)| cmd.starts_with("edit_project")));
}

#[gpui::test]
fn des329_select_commits_use_fresh_closures_and_cross_layout_css_patches_do_not_leak(
    cx: &mut TestAppContext,
) {
    let (project, page_id, desktop_size, phone_size, desktop_box, phone_box) =
        canonical_two_layout_project();
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, desktop_box, desktop_size));
        app.boundary = Some((page_id, desktop_size));
        app.cache.insert(
            "properties-section-state".into(),
            json!({"layout": true, "effects": true}),
        );
        cx.notify();
    });
    editor.visual.run_until_parked();

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let commit = app
            .fields
            .select_commits
            .get("property-layout-position")
            .cloned()
            .expect("property-layout-position select_commits registered");
        commit(app, "sticky", window, cx);
    });
    editor.visual.run_until_parked();

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        let targets = app.selection();
        app.patch_managed_css_per_target(&targets, cx, |_, _, _| {
            BTreeMap::from([("cursor".to_owned(), Some("pointer".to_owned()))])
        });
    });
    editor.visual.run_until_parked();

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let commit = app
            .fields
            .select_commits
            .get("property-layout-position")
            .cloned()
            .expect("property-layout-position select_commits refreshed");
        commit(app, "fixed", window, cx);
    });
    editor.visual.run_until_parked();

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let desktop_css = &app.code_for_layout(page_id, desktop_size).css;
        assert!(
            desktop_css.contains("cursor: pointer"),
            "Second Select commit on unchanged selection must not clobber intermediate CSS edit: {desktop_css}"
        );
        assert!(
            desktop_css.contains("position: fixed"),
            "Second Select commit must apply updated position mode: {desktop_css}"
        );
    });

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, desktop_box, desktop_size));
        app.additional = BTreeSet::from([(page_id, phone_box, phone_size)]);
        let targets = app.selection();
        assert_eq!(targets.len(), 2);
        app.patch_managed_css_per_target(&targets, cx, |_, hit, _| {
            let val = if hit.size == desktop_size { "12px" } else { "6px" };
            BTreeMap::from([("outline-offset".to_owned(), Some(val.to_owned()))])
        });
    });
    editor.visual.run_until_parked();

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let desktop_css = app.code_for_layout(page_id, desktop_size).css;
        let phone_css = app.code_for_layout(page_id, phone_size).css;
        assert!(desktop_css.contains(&desktop_box.to_string()));
        assert!(desktop_css.contains("12px"));
        assert!(
            !desktop_css.contains(&phone_box.to_string()),
            "Desktop CSS must never contain Phone layer UUID: {desktop_css}"
        );
        assert!(phone_css.contains(&phone_box.to_string()));
        assert!(phone_css.contains("6px"));
        assert!(
            !phone_css.contains(&desktop_box.to_string()),
            "Phone CSS must never contain Desktop layer UUID: {phone_css}"
        );
    });
}

#[gpui::test]
fn locked_layer_zero_mutation_sweep(cx: &mut TestAppContext) {
    let parent_id = Uuid::from_u128(0x3290_0101);
    let child_id = Uuid::from_u128(0x3290_0102);
    let mut project = Project::new(
        "Locked ancestry".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("new project");
    let page_id = project.home_page_id;
    let size_id = project.pages[0].base_size_id();
    let original_code = desegnos_core::PageCode {
        html: format!(
            r#"<main><section data-d="{parent_id}" data-d-locked="true"><div data-d="{child_id}">Child inside locked ancestor</div></section></main>"#
        ),
        css: String::new(),
        js: String::new(),
    };
    project.pages[0].sizes[0].replace_file_code(Some(original_code.clone().into()));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, child_id, size_id));
        app.boundary = Some((page_id, size_id));
        cx.notify();
    });
    editor.visual.run_until_parked();

    let banner = editor.expect_bounds("property-locked-banner");
    assert!(f32::from(banner.size.height) >= 18.0);

    let rev_before = editor.revision();
    editor.clear_calls();

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        assert!(app.properties_busy(), "locked_by_ancestry child must mark properties_busy()");
        assert!(app.selection_has_locked());
        let targets = app.selection();
        app.patch_managed_css_per_target(&targets, cx, |_, _, _| {
            BTreeMap::from([("opacity".to_owned(), Some("0.2".to_owned()))])
        });
        app.patch_targets(&targets, cx, |_| ElementPatch {
            text: Some("Mutated".into()),
            ..Default::default()
        });
        app.commit_inspector_layout_code(
            page_id,
            size_id,
            desegnos_core::PageCode {
                html: "<main></main>".into(),
                css: "body{background:red}".into(),
                js: String::new(),
            },
            cx,
        );
    });
    editor.visual.run_until_parked();

    assert_eq!(editor.revision(), rev_before, "locked_by_ancestry must be zero-mutation");
    assert!(
        !editor.calls().iter().any(|(cmd, _)| cmd.starts_with("edit_project")),
        "locked_by_ancestry must emit 0 backend edit calls"
    );
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(app.code_for_layout(page_id, size_id), original_code);
    });
}

#[gpui::test]
fn zero_layout_shift_sweep(cx: &mut TestAppContext) {
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), None);
    let menu_empty = editor.expect_bounds("bar-menu");

    let (project, page_id, size_id, _, box_id, _) = canonical_two_layout_project();
    let project_id = project.id;
    {
        let mut guard = editor.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.session = Some(Session::new(project).expect("session"));
        guard.dirty = false;
    }
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.invoke("get_workspace", json!({}), cx);
    });
    editor.visual.run_until_parked();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.home = false;
        cx.notify();
    });
    editor.visual.run_until_parked();

    let menu_with_project = editor.expect_bounds("bar-menu");
    assert!(
        (f32::from(menu_empty.origin.x) - f32::from(menu_with_project.origin.x)).abs() <= 0.01
            && (f32::from(menu_empty.origin.y) - f32::from(menu_with_project.origin.y)).abs() <= 0.01
            && (f32::from(menu_empty.size.width) - f32::from(menu_with_project.size.width)).abs() <= 0.01,
        "bar-menu must not shift across 0 -> 1 open projects: before={:?}, after={:?}",
        menu_empty,
        menu_with_project
    );

    let tab_selector = format!("tab-{project_id}");
    let tab_clean = editor.expect_bounds(&tab_selector);
    let grid_snap_on = editor.expect_bounds("status-grid");
    let zoom_before = editor.expect_bounds("status-zoom");
    let save_clean = editor.expect_bounds("status-save");

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.boundary = Some((page_id, size_id));
        app.selected = Some((page_id, box_id, size_id));
        app.toggle_code_pane(window, cx);
    });
    editor.settle();

    let html_tab_clean = editor.expect_bounds("code-tab-html");
    let css_tab_clean = editor.expect_bounds("code-tab-css");
    if let Some(notice_card) = editor.bounds("top-notice-card") {
        assert!(
            notice_card.right() <= html_tab_clean.left(),
            "top-notice-card {:?} must center inside canvas viewport and never occlude Code drawer tabs {:?}",
            notice_card,
            html_tab_clean
        );
    }

    editor.click("code-tab-css");
    editor.settle();
    editor.click("code-tab-html");
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.code
            .set_tab_state_for_test(super::code_targets::Tab::Html, true, false);
        app.code
            .set_tab_state_for_test(super::code_targets::Tab::Css, true, true);
        cx.notify();
    });
    editor.settle();

    let tab_dirty = editor.expect_bounds(&tab_selector);
    let html_tab_dirty = editor.expect_bounds("code-tab-html");
    let css_tab_conflict = editor.expect_bounds("code-tab-css");
    let save_unsaved = editor.expect_bounds("status-save");
    let zoom_after = editor.expect_bounds("status-zoom");
    let _cross_conflict = editor.expect_bounds("code-cross-tab-conflict-banner");

    let assert_exact_bounds = |name: &str, a: Bounds<Pixels>, b: Bounds<Pixels>| {
        assert!(
            (f32::from(a.origin.x) - f32::from(b.origin.x)).abs() <= 0.01
                && (f32::from(a.origin.y) - f32::from(b.origin.y)).abs() <= 0.01
                && (f32::from(a.size.width) - f32::from(b.size.width)).abs() <= 0.01
                && (f32::from(a.size.height) - f32::from(b.size.height)).abs() <= 0.01,
            "{name} shifted (> 0.01px): before={a:?} vs after={b:?}"
        );
    };
    assert_exact_bounds("project tab clean->dirty", tab_clean, tab_dirty);
    assert_exact_bounds("HTML code tab clean->dirty", html_tab_clean, html_tab_dirty);
    assert_exact_bounds("CSS code tab clean->conflict", css_tab_clean, css_tab_conflict);
    assert_exact_bounds("status-save clean->unsaved", save_clean, save_unsaved);
    assert_exact_bounds("status-zoom neighbor across save toggle", zoom_before, zoom_after);

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        let mut settings = app.session.project().grid_settings.clone();
        settings.snap = !settings.snap;
        app.execute(Command::SetGridSettings { settings }, cx);
    });
    editor.visual.run_until_parked();
    let grid_snap_off = editor.expect_bounds("status-grid");
    assert_exact_bounds("status-grid snap on->off", grid_snap_on, grid_snap_off);
}

#[gpui::test]
fn interactive_wiring_and_keyboard_sweep(cx: &mut TestAppContext) {
    let box_a = Uuid::from_u128(0x3300_0001);
    let box_b = Uuid::from_u128(0x3300_0002);
    let mut project = Project::new(
        "Keyboard sweep".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let page_id = project.home_page_id;
    let size_id = project.pages[0].base_size_id();
    project.styles.colours.push(desegnos_core::ColourStyle {
        id: Uuid::from_u128(0x3300_0099),
        name: "Brand Blue".into(),
        value: "#2255dd".into(),
    });
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(
                r#"<main><div data-d="{box_a}" data-d-name="First Card">Alpha headline</div><div data-d="{box_b}" data-d-name="Second Card">Beta copy</div></main>"#
            ),
            css: String::new(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let text_matches =
            desegnos_core::project_find_matches(app.session.project(), "Alpha headline", "text", false);
        assert_eq!(text_matches.len(), 1);
        assert_eq!(text_matches[0].element_id, Some(box_a));
        let colour_matches =
            desegnos_core::project_find_matches(app.session.project(), "#2255dd", "colour", false);
        assert_eq!(colour_matches.len(), 1);
        assert_eq!(colour_matches[0].field, "colour");
    });

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.show_rulers = true;
        app.panels_hidden = true;
        cx.notify();
    });
    editor.visual.run_until_parked();
    let restore = editor.expect_bounds("restore-panels");
    assert!(
        f32::from(restore.origin.x) >= 28.0 && f32::from(restore.origin.y) >= (TOP as f32) + 28.0,
        "restore-panels must clear 20px rulers + 8px gap: {:?}",
        restore
    );
    editor.click("restore-panels");
    editor.visual.run_until_parked();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(!app.panels_hidden, "clicking Show panels must restore editor panels");
    });
    let _dock = editor.expect_bounds("editor-dock");

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.selected = Some((page_id, box_a, size_id));
        app.boundary = Some((page_id, size_id));
        window.focus(&app.menu_focus);
        cx.notify();
    });
    editor.visual.run_until_parked();
    let rev_before = editor.revision();
    editor.clear_calls();
    for key in ["r", "backspace", "left", "1"] {
        editor.visual.simulate_keystrokes(key);
        editor.visual.run_until_parked();
    }
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(app.tool, "select", "non-canvas focus must not switch canvas tool on `r`");
        assert_eq!(app.selected, Some((page_id, box_a, size_id)));
    });
    assert_eq!(editor.revision(), rev_before, "non-canvas focus must cause 0 project mutations");

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.selected = Some((page_id, box_a, size_id));
        app.layers_cursor = Some(box_a);
        app.boundary = Some((page_id, size_id));
        window.focus(&app.layers_focus);
        cx.notify();
    });
    editor.visual.run_until_parked();
    editor.visual.simulate_keystrokes("up");
    editor.visual.run_until_parked();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(
            app.selected,
            Some((page_id, box_b, size_id)),
            "Up arrow in focused Layers tree must select previous sibling layer even when a layer was already selected"
        );
    });
    editor.visual.simulate_keystrokes("down");
    editor.visual.run_until_parked();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(
            app.selected,
            Some((page_id, box_a, size_id)),
            "Down arrow in focused Layers tree must select next sibling layer even when a layer was already selected"
        );
    });
    assert_eq!(editor.revision(), rev_before, "Layers arrow navigation must not nudge artwork");
}

#[gpui::test]
fn narrow_viewport_and_min_dock_overflow_sweep(cx: &mut TestAppContext) {
    let (project, page_id, desktop_size, _, desktop_box, _) = canonical_two_layout_project();
    let mut editor = HeadlessEditor::mount(cx, size(px(900.), px(1400.)), Some(project));

    let dock = editor.expect_bounds("editor-dock");
    assert!(
        f32::from(dock.size.width) <= 306.0,
        "Dock width at 900px viewport must be responsively capped <= 306px, got {:?}",
        dock
    );

    editor.click("dock-collapse-properties");
    editor.visual.run_until_parked();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        assert!(app.dock_layout.properties_collapsed);
        app.selected = Some((page_id, desktop_box, desktop_size));
        app.boundary = Some((page_id, desktop_size));
        cx.notify();
    });
    editor.visual.run_until_parked();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        assert!(
            app.dock_layout.properties_collapsed,
            "Selection change must not override manual Properties collapse"
        );
        app.dock_layout.properties_collapsed = false;
        app.dock_layout.layers_collapsed = true;
        app.dock_layout.dock_width = 220.0;
        cx.notify();
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.cache
            .insert("property:export-selection-open".into(), json!(true));
        cx.notify();
    });
    editor.settle();

    let min_dock = editor.expect_bounds("editor-dock");
    assert!((f32::from(min_dock.size.width) - 220.0).abs() <= 1.0);
    let export_toggle = editor.expect_bounds("export-selection-toggle");
    let export_run = editor.expect_bounds("export-selection-run");
    assert!(
        export_toggle.right() <= min_dock.right() + px(1.),
        "Export selection toggle {:?} overflowed 220px min-dock {:?}",
        export_toggle,
        min_dock
    );
    assert!(
        export_run.right() <= min_dock.right() + px(1.),
        "Export selection button {:?} overflowed 220px min-dock {:?}",
        export_run,
        min_dock
    );
}

#[gpui::test]
fn des329_locked_code_field_reverts_and_blocks_mutations(cx: &mut TestAppContext) {
    let parent_id = Uuid::from_u128(0x3291_0001);
    let code_id = Uuid::from_u128(0x3291_0002);
    let mut project = Project::new(
        "Locked Code Field".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let page_id = project.home_page_id;
    let size_id = project.pages[0].base_size_id();
    let original_source = "const x = 1;";
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(
                r#"<main><section data-d="{parent_id}" data-d-locked="true"><pre data-d="{code_id}" data-d-kind="code"><code data-language="javascript">{original_source}</code></pre></section></main>"#
            ),
            css: String::new(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, code_id, size_id));
        app.boundary = Some((page_id, size_id));
        cx.notify();
    });
    editor.settle();

    let rev_before = editor.revision();
    editor.clear_calls();

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let key = "property-code:javascript";
        let state = app
            .fields
            .inputs
            .get(key)
            .expect("code_field input mounted")
            .state
            .clone();
        state.update(cx, |input, cx| {
            input.set_value("const hacked = 999;".to_owned(), window, cx);
        });
        window.focus(&app.focus);
        cx.notify();
    });
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        let key = "property-code:javascript";
        let text = app
            .fields
            .inputs
            .get(key)
            .unwrap()
            .state
            .read(cx)
            .value()
            .to_string();
        assert_eq!(
            text, original_source,
            "Locked code_field must revert dirty buffer to baseline"
        );
    });
    assert_eq!(editor.revision(), rev_before);
    assert!(!editor.calls().iter().any(|(cmd, _)| cmd.starts_with("edit_project")));
}

#[gpui::test]
fn des330_flyout_hit_areas_roving_tabs_and_lifo_cleanup_menu(cx: &mut TestAppContext) {
    let (project, page_id, size_id, _, box_id, _) = canonical_two_layout_project();
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, box_id, size_id));
        app.boundary = Some((page_id, size_id));
        cx.notify();
    });
    editor.settle();

    for (flyout_id, expected_group) in [
        ("tool-boundary-flyout", "boundary"),
        ("tool-request-flyout", "request"),
        ("tool-shape-flyout", "shape"),
    ] {
        let b = editor.expect_bounds(flyout_id);
        for hit_pt in [
            point(b.origin.x + b.size.width * 0.5, b.origin.y + b.size.height * 0.5),
            point(b.origin.x + b.size.width - px(1.), b.origin.y + b.size.height - px(1.)),
        ] {
            editor.visual.simulate_click(hit_pt, Modifiers::none());
            editor.settle();
            editor.visual.update_window_entity(&editor.view, |app, _, _| {
                assert_eq!(
                    app.input_router.overlays.tool_menu().map(|(g, _)| g),
                    Some(expected_group),
                    "clicking {flyout_id} at {hit_pt:?} must open {expected_group} menu"
                );
                assert_eq!(
                    app.tool, "select",
                    "opening {flyout_id} must NOT activate main or adjacent tool"
                );
                assert_eq!(
                    app.selected,
                    Some((page_id, box_id, size_id)),
                    "opening {flyout_id} must NOT clear active selection"
                );
            });
            editor.visual.simulate_keystrokes("escape");
            editor.settle();
            editor.visual.update_window_entity(&editor.view, |app, _, _| {
                assert!(
                    app.input_router.overlays.tool_menu().is_none(),
                    "first Escape must close {expected_group} tool menu"
                );
                assert_eq!(app.tool, "select");
                assert_eq!(app.selected, Some((page_id, box_id, size_id)));
            });
        }
    }

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.toggle_code_pane(window, cx);
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let html_handle = app
            .fields
            .segment_focus
            .get("roving:code-drawer-tabs:html")
            .cloned()
            .expect("code drawer HTML roving focus handle");
        window.focus(&html_handle);
        cx.notify();
    });
    editor.settle();
    editor.visual.simulate_keystrokes("right");
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(app.code.tab, super::code_targets::Tab::Css);
    });
    editor.visual.simulate_keystrokes("end");
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(app.code.tab, super::code_targets::Tab::Js);
    });
    editor.visual.simulate_keystrokes("right");
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(app.code.tab, super::code_targets::Tab::Html);
    });
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.input_router.overlays.open_code_cleanup_menu();
        app.input_router.overlays.push(super::input_router::OverlaySurface::ToolMenu {
            group: "shape",
            top: 100.,
        });
        window.focus(&app.focus);
        cx.notify();
    });
    editor.settle();
    editor.visual.simulate_keystrokes("escape");
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(app.input_router.overlays.tool_menu().is_none());
        assert!(
            app.input_router.overlays.has_code_cleanup_menu(),
            "CodeCleanupMenu underneath ToolMenu must remain open after 1st LIFO Escape"
        );
    });
    editor.visual.simulate_keystrokes("escape");
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(!app.input_router.overlays.has_code_cleanup_menu());
    });
}

#[gpui::test]
fn des333_narrow_auto_collapse_preserves_manual_dock_prefs(cx: &mut TestAppContext) {
    let (project, page_id, size_id, _, box_id, _) = canonical_two_layout_project();
    let mut editor = HeadlessEditor::mount(cx, size(px(760.), px(760.)), Some(project.clone()));
    let dock_760 = editor.expect_bounds("editor-dock");
    assert!(
        (f32::from(dock_760.size.width) - super::dock::COLLAPSED_DOCK_WIDTH as f32).abs() <= 0.01,
        "760px viewport must auto-collapse Dock to 46px icon strip, got {:?}",
        dock_760
    );
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(!app.dock_layout.properties_collapsed);
        assert!(!app.dock_layout.layers_collapsed);
    });
    editor.click("dock-show-properties");
    editor.settle();
    let dock_expanded = editor.expect_bounds("editor-dock");
    assert!(f32::from(dock_expanded.size.width) >= 220.0);

    let mut editor_1024 = HeadlessEditor::mount(cx, size(px(1024.), px(768.)), Some(project));
    editor_1024.visual.update_window_entity(&editor_1024.view, |app, window, cx| {
        app.boundary = Some((page_id, size_id));
        app.selected = Some((page_id, box_id, size_id));
        app.toggle_code_pane(window, cx);
    });
    editor_1024.settle();
    let dock_1024_code = editor_1024.expect_bounds("editor-dock");
    assert!(
        (f32::from(dock_1024_code.size.width) - super::dock::COLLAPSED_DOCK_WIDTH as f32).abs() <= 0.01,
        "1024px viewport with Code drawer open must auto-collapse Dock to 46px strip, got {:?}",
        dock_1024_code
    );
}

#[gpui::test]
fn des329_locked_multiline_text_and_options_fields_revert_and_block_mutations(cx: &mut TestAppContext) {
    let parent_id = Uuid::from_u128(0x3292_0001);
    let text_id = Uuid::from_u128(0x3292_0002);
    let select_id = Uuid::from_u128(0x3292_0003);
    let mut project = Project::new(
        "Locked Multiline Fields".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let page_id = project.home_page_id;
    let size_id = project.pages[0].base_size_id();
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(
                r#"<main><section data-d="{parent_id}" data-d-locked="true"><p data-d="{text_id}">Original Copy</p><select data-d="{select_id}"><option>One</option><option>Two</option></select></section></main>"#
            ),
            css: String::new(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, text_id, size_id));
        app.boundary = Some((page_id, size_id));
        cx.notify();
    });
    editor.settle();
    let rev_before = editor.revision();
    editor.clear_calls();

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let state = app
            .fields
            .inputs
            .get("property-text")
            .expect("property-text mounted")
            .state
            .clone();
        assert!(app.fields.inputs.get("property-text").unwrap().locked);
        state.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_value("Mutated Locked Copy".to_owned(), window, cx);
        });
        window.focus(&app.focus);
        cx.notify();
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        let text = app
            .fields
            .inputs
            .get("property-text")
            .unwrap()
            .state
            .read(cx)
            .value()
            .to_string();
        assert_eq!(text, "Original Copy", "Locked multiline Text must revert");
        assert!(app.display_project.is_none(), "Locked Text must not leave preview active");
    });
    assert_eq!(editor.revision(), rev_before);
    assert!(!editor.calls().iter().any(|(cmd, _)| cmd == "edit_project"));

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, select_id, size_id));
        cx.notify();
    });
    editor.settle();
    editor.clear_calls();
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let state = app
            .fields
            .inputs
            .get("property-options")
            .expect("property-options mounted")
            .state
            .clone();
        assert!(app.fields.inputs.get("property-options").unwrap().locked);
        state.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_value("Hacked\nOption".to_owned(), window, cx);
        });
        window.focus(&app.focus);
        cx.notify();
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        let options = app
            .fields
            .inputs
            .get("property-options")
            .unwrap()
            .state
            .read(cx)
            .value()
            .to_string();
        assert_eq!(options, "One\nTwo", "Locked Select Options must revert");
    });
    assert_eq!(editor.revision(), rev_before);
    assert!(!editor.calls().iter().any(|(cmd, _)| cmd == "edit_project"));
}

#[gpui::test]
fn des330_play_preview_wait_for_edit_receipt_and_pen_point_prepare_transition(cx: &mut TestAppContext) {
    let (project, page_id, size_id, _, box_id, _) = canonical_two_layout_project();
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, box_id, size_id));
        app.boundary = Some((page_id, size_id));
        cx.notify();
    });
    editor.settle();

    for (btn_id, expected_tool) in [("tool-pen", "pen"), ("tool-points", "points")] {
        editor.visual.update_window_entity(&editor.view, |app, _, cx| {
            app.paint_format = true;
            app.panel = Some("insert");
            cx.notify();
        });
        editor.settle();
        editor.click(btn_id);
        editor.settle();
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            assert_eq!(app.tool, expected_tool);
            assert!(!app.paint_format, "{btn_id} must clear paint_format");
            assert_ne!(app.panel, Some("insert"), "{btn_id} must close insert panel");
        });
    }
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.paint_format = true;
        app.cache.insert("project-find-open".into(), json!(true));
        app.input_router.overlays.open_code_cleanup_menu();
        app.begin_pen_tool(cx);
        assert_eq!(app.tool, "pen");
        assert!(!app.paint_format);
        assert!(!app.project_find_open());
        assert!(!app.input_router.overlays.has_code_cleanup_menu());
        app.cache.insert("project-find-open".into(), json!(true));
        app.input_router.overlays.open_code_cleanup_menu();
        app.begin_point_editor_tool(cx);
        assert_eq!(app.tool, "points");
        assert!(!app.project_find_open());
        assert!(!app.input_router.overlays.has_code_cleanup_menu());
    });

    editor.clear_calls();
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.invoke(
            "edit_project",
            json!({"revision": 999_999, "command": {"type": "update_elements", "page_id": page_id, "patches": []}}),
            cx,
        );
        app.preview(window, cx);
        assert!(!app.preview_open(), "Preview must NOT open while edit_project is pending");
        assert_eq!(app.deferred_mode_after_edit, Some(("preview", app.session.project().id)));
        app.toggle_play(window, cx);
        assert!(app.play.is_none(), "Play must NOT enter while edit_project is pending");
        assert_eq!(app.deferred_mode_after_edit, Some(("play", app.session.project().id)));
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(app.play.is_none(), "Rejected edit_project must cancel deferred Play");
        assert!(!app.preview_open(), "Rejected edit_project must cancel deferred Preview");
        assert!(app.deferred_mode_after_edit.is_none());
    });
    assert!(
        !editor.calls().iter().any(|(cmd, _)| cmd == "prepare_export"),
        "Preview must not dispatch prepare_export when edit_project fails"
    );

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.execute(
            desegnos_core::Command::UpdateElements {
                page_id,
                patches: vec![desegnos_core::ElementPatch {
                    id: box_id,
                    size_id: Some(size_id),
                    name: Some(Some("Accepted Box".into())),
                    ..Default::default()
                }],
            },
            cx,
        );
        app.toggle_play(window, cx);
        assert!(app.play.is_none(), "Play must wait for backend edit_project receipt");
        assert_eq!(app.deferred_mode_after_edit, Some(("play", app.session.project().id)));
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(app.play.is_some(), "Deferred Play must enter once backend accepts edit_project");
        assert!(app.deferred_mode_after_edit.is_none());
    });
}

#[gpui::test]
fn des334_identity_analysis_lifecycle_gates_active_jobs_and_terminal_states(cx: &mut TestAppContext) {
    let (project, _, _, _, _, _) = canonical_two_layout_project();
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(!app.identity_analysis_active());
        for active in ["reading", "analyzing", "sending", "generating"] {
            app.cache.insert("identity-analysis".into(), json!({"status": active, "jobId": Uuid::new_v4()}));
            assert!(app.identity_analysis_active(), "status {active} must be active");
        }
        for terminal in ["complete", "failed", "cancelled", "unknown"] {
            app.cache.insert("identity-analysis".into(), json!({"status": terminal, "jobId": Uuid::new_v4()}));
            assert!(!app.identity_analysis_active(), "status {terminal} must not be active");
        }
    });
}

#[gpui::test]
fn des333_active_project_tab_scrolls_into_view_on_new_tab_and_narrow_resize(cx: &mut TestAppContext) {
    let (project, _, _, _, _, _) = canonical_two_layout_project();
    let mut editor = HeadlessEditor::mount(cx, size(px(975.), px(882.)), Some(project));
    let tab_ids: Vec<String> = (0..5).map(|i| Uuid::from_u128(0x3330_0001 + i).to_string()).collect();
    let tab_names = [
        "Untitled website",
        "Untitled canvas",
        "Untitled app screen",
        "Untitled slide deck",
        "Untitled image",
    ];

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        let projects: Vec<Value> = tab_ids
            .iter()
            .enumerate()
            .map(|(i, id)| {
                json!({
                    "id": id,
                    "name": tab_names[i],
                    "active": i == 4,
                    "dirty": false,
                })
            })
            .collect();
        app.workspace["openProjects"] = json!(projects);
        cx.notify();
    });
    editor.settle();
    editor.settle();

    let bar = editor.expect_bounds("project-tabs");
    let fifth_tab = editor.expect_bounds(&format!("tab-{}", tab_ids[4]));
    assert!(
        fifth_tab.right() <= bar.right() + px(1.) && fifth_tab.left() >= bar.left() - px(1.),
        "5th active tab {fifth_tab:?} must be visible inside narrow project-tabs viewport {bar:?}"
    );

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.project_tabs_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(
            f32::from(app.project_tabs_scroll.offset().x).abs() <= 1.0,
            "Manual tab strip scroll must not be overridden when active tab and viewport did not change"
        );
    });

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        *app.last_scrolled_project_tab.borrow_mut() =
            Some((tab_ids[4].clone(), 5, 1600, 1200));
        cx.notify();
    });
    editor.settle();
    editor.settle();
    let bar_after = editor.expect_bounds("project-tabs");
    let fifth_after = editor.expect_bounds(&format!("tab-{}", tab_ids[4]));
    assert!(
        fifth_after.right() <= bar_after.right() + px(1.) && fifth_after.left() >= bar_after.left() - px(1.),
        "5th active tab {fifth_after:?} must scroll back into view after wide->narrow resize in {bar_after:?}"
    );
}

#[gpui::test]
fn des324_per_element_ratio_lock_persists_across_selection_switches_and_reopen(cx: &mut TestAppContext) {
    let (project, page_id, desktop_size, phone_size, desktop_box, phone_box) =
        canonical_two_layout_project();
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.dock_layout.layers_collapsed = true;
        app.dock_layout.properties_height = 680.0;
        app.selected = Some((page_id, desktop_box, desktop_size));
        app.boundary = Some((page_id, desktop_size));
        cx.notify();
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(!app.selected_ratio_locked());
    });
    let scroll_b = editor.expect_bounds("properties-scroll");
    let lock_b_initial = editor.expect_bounds("property-lock-ratio");
    if lock_b_initial.bottom() > scroll_b.bottom() {
        let delta = lock_b_initial.bottom() - scroll_b.bottom() + px(40.);
        editor.visual.update_window_entity(&editor.view, |app, _, cx| {
            app.properties_scroll.set_offset(point(px(0.), -delta));
            cx.notify();
        });
        editor.settle();
    }
    let lock_b = editor.expect_bounds("property-lock-ratio");
    editor.clear_calls();
    editor.click("property-lock-ratio");
    editor.settle();
    let calls_after = editor.calls();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(
            app.selected_ratio_locked(),
            "desktop_box scale lock must persist (err={:?}, rev={}, scroll={scroll_b:?}, lock={lock_b:?}, calls={calls_after:?})",
            app.error,
            app.session.project().revision
        );
        let code = app.session.project().page(page_id).unwrap().size(desktop_size).unwrap().document_source().unwrap();
        assert_eq!(
            code.private_layer_metadata().get(&desktop_box).and_then(|p| p.aspect_ratio_locked),
            Some(true)
        );
    });

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, phone_box, phone_size));
        app.boundary = Some((page_id, phone_size));
        cx.notify();
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(!app.selected_ratio_locked(), "phone_box must stay unlocked independently");
    });

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, desktop_box, desktop_size));
        app.boundary = Some((page_id, desktop_size));
        cx.notify();
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(app.selected_ratio_locked(), "desktop_box scale lock must survive selection switches");
    });

    let saved_json = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        serde_json::to_string(app.session.project()).expect("serialize project")
    });
    let reopened: Project = serde_json::from_str(&saved_json).expect("deserialize project");
    reopened.validate().expect("reopened project valid");
    let mut editor2 = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(reopened));
    editor2.visual.update_window_entity(&editor2.view, |app, _, cx| {
        app.selected = Some((page_id, desktop_box, desktop_size));
        app.boundary = Some((page_id, desktop_size));
        cx.notify();
    });
    editor2.settle();
    editor2.visual.update_window_entity(&editor2.view, |app, _, _| {
        assert!(app.selected_ratio_locked(), "desktop_box scale lock must survive project save & reopen");
    });
}

#[gpui::test]
fn des325_border_line_style_reads_back_and_survives_reselect_mixed_authored_undo_reopen(
    cx: &mut TestAppContext,
) {
    let rect_a = Uuid::from_u128(0x3250_0001);
    let rect_b = Uuid::from_u128(0x3250_0002);
    let mixed_el = Uuid::from_u128(0x3250_0003);
    let double_el = Uuid::from_u128(0x3250_0004);
    let mut project = Project::new(
        "DES-325 Line Style".into(),
        desegnos_core::Viewport { width: 1280, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let page_id = project.home_page_id;
    let size_id = project.pages[0].base_size_id();
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(
                "<main>\
                 <div data-d='{rect_a}' class='box-a'></div>\
                 <div data-d='{rect_b}' class='box-b'></div>\
                 <div data-d='{mixed_el}' class='box-mixed'></div>\
                 <div data-d='{double_el}' class='box-double'></div>\
                 </main>"
            ),
            css: ".box-a { border: calc(8 * var(--desegnos-unit, 1px)) solid #d2d2d2 !important; }\n\
                  .box-b { border: calc(8 * var(--desegnos-unit, 1px)) solid #d2d2d2 !important; }\n\
                  .box-mixed { border-top: 4px solid #222222; border-bottom: 4px dashed #222222; }\n\
                  .box-double { border: 4px double #222222; }\n"
                .into(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(1200.)), Some(project));
    let select_single = |editor: &mut HeadlessEditor, id: Uuid| {
        editor.visual.update_window_entity(&editor.view, |app, _, cx| {
            app.selected = Some((page_id, id, size_id));
            app.additional.clear();
            app.boundary = Some((page_id, size_id));
            cx.notify();
        });
        editor.settle();
    };
    let line_style_value = |editor: &mut HeadlessEditor| -> Option<String> {
        editor.visual.update_window_entity(&editor.view, |app, _, cx| {
            app.fields
                .choices
                .get("property-stroke-line-style")
                .and_then(|c| c.state.read(cx).selected_value().map(|v| v.to_string()))
        })
    };

    select_single(&mut editor, rect_a);
    assert_eq!(line_style_value(&mut editor).as_deref(), Some("solid"));
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let handler = app
            .fields
            .select_commits
            .get("property-stroke-line-style")
            .expect("line style select commit registered")
            .clone();
        handler(app, "dashed", window, cx);
        cx.notify();
    });
    editor.settle();
    assert_eq!(
        line_style_value(&mut editor).as_deref(),
        Some("dashed"),
        "Line style dropdown must stay Dashed after committing, never snap back to Solid"
    );

    select_single(&mut editor, rect_b);
    assert_eq!(line_style_value(&mut editor).as_deref(), Some("solid"));
    select_single(&mut editor, rect_a);
    assert_eq!(line_style_value(&mut editor).as_deref(), Some("dashed"));

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, rect_a, size_id));
        app.additional.clear();
        app.additional.insert((page_id, rect_b, size_id));
        app.boundary = Some((page_id, size_id));
        cx.notify();
    });
    editor.settle();
    assert_eq!(
        line_style_value(&mut editor),
        None,
        "Dashed + Solid multi-selection must report Mixed (no single selected value)"
    );

    select_single(&mut editor, mixed_el);
    assert_eq!(
        line_style_value(&mut editor),
        None,
        "Mixed per-side border styles must report Mixed"
    );

    select_single(&mut editor, double_el);
    assert!(
        editor.bounds("property-stroke-line-style-authored").is_some(),
        "Unsupported `double` border style must disclose Authored CSS instead of snapping to Solid"
    );

    let saved_json = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        serde_json::to_string(app.session.project()).expect("serialize project")
    });
    let reopened: Project = serde_json::from_str(&saved_json).expect("deserialize project");
    let mut editor2 = HeadlessEditor::mount(cx, size(px(1280.), px(1200.)), Some(reopened));
    editor2.visual.update_window_entity(&editor2.view, |app, _, cx| {
        app.selected = Some((page_id, rect_a, size_id));
        app.boundary = Some((page_id, size_id));
        cx.notify();
    });
    editor2.settle();
    let reopened_val = editor2.visual.update_window_entity(&editor2.view, |app, _, cx| {
        app.fields
            .choices
            .get("property-stroke-line-style")
            .and_then(|c| c.state.read(cx).selected_value().map(|v| v.to_string()))
    });
    assert_eq!(
        reopened_val.as_deref(),
        Some("dashed"),
        "Dashed line style must survive save & reopen"
    );
}

#[gpui::test]
fn des325_code_apply_reconciles_managed_outside_center_stroke_and_refuses_nonuniform(
    cx: &mut TestAppContext,
) {
    let rect_id = Uuid::from_u128(0x3253_1001);
    let mut project = Project::new(
        "DES-325 V3 Code/Align Parity".into(),
        desegnos_core::Viewport { width: 1280, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let page_id = project.home_page_id;
    let size_id = project.pages[0].base_size_id();
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!("<main><div data-d=\"{rect_id}\" class=\"box\"></div></main>"),
            css: format!(
                "@layer desegnos-override {{\n\
                 [data-d=\"{rect_id}\"] {{ border: calc(12 * var(--desegnos-unit, 1px)) dotted #264d83 !important; }}\n\
                 }}\n"
            ),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(1200.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, rect_id, size_id));
        app.boundary = Some((page_id, size_id));
        cx.notify();
    });
    editor.settle();

    let select_choice = |editor: &mut HeadlessEditor, key: &str, value: &str| {
        editor.visual.update_window_entity(&editor.view, |app, window, cx| {
            let handler = app
                .fields
                .select_commits
                .get(key)
                .unwrap_or_else(|| panic!("missing select commit for {key}"))
                .clone();
            handler(app, value, window, cx);
            cx.notify();
        });
        editor.settle();
    };
    let read_choice = |editor: &mut HeadlessEditor, key: &str| -> Option<String> {
        editor.visual.update_window_entity(&editor.view, |app, _, cx| {
            app.fields
                .choices
                .get(key)
                .and_then(|c| c.state.read(cx).selected_value().map(|v| v.to_string()))
        })
    };
    let layout_code = |editor: &mut HeadlessEditor| -> desegnos_core::PageCode {
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            (**app
                .session
                .project()
                .page(page_id)
                .unwrap()
                .size(size_id)
                .unwrap()
                .document_source()
                .unwrap())
            .clone()
        })
    };

    assert_eq!(read_choice(&mut editor, "property-stroke-line-style").as_deref(), Some("dotted"));
    select_choice(&mut editor, "property-stroke-align", "outside");
    assert_eq!(read_choice(&mut editor, "property-stroke-align").as_deref(), Some("outside"));
    let code = layout_code(&mut editor);
    assert!(code.html.contains("outline:calc(12 * var(--desegnos-unit, 1px)) dotted #264d83!important;"));

    let next_css = code.css.replace("dotted", "solid");
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.execute(
            desegnos_core::Command::PublishCodeDrafts {
                layouts: vec![desegnos_core::LayoutCodeDraft {
                    page_id,
                    size_id,
                    html: None,
                    css: Some(desegnos_core::CodeDraft { expected: code.css.clone(), text: next_css }),
                    js: None,
                }],
            },
            cx,
        );
    });
    editor.settle();
    assert_eq!(read_choice(&mut editor, "property-stroke-line-style").as_deref(), Some("solid"));
    let code_solid = layout_code(&mut editor);
    assert!(code_solid.html.contains("outline:calc(12 * var(--desegnos-unit, 1px)) solid #264d83!important;"));

    let next_css = code_solid.css.replace("solid", "double");
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.execute(
            desegnos_core::Command::PublishCodeDrafts {
                layouts: vec![desegnos_core::LayoutCodeDraft {
                    page_id,
                    size_id,
                    html: None,
                    css: Some(desegnos_core::CodeDraft { expected: code_solid.css.clone(), text: next_css }),
                    js: None,
                }],
            },
            cx,
        );
    });
    editor.settle();
    assert!(editor.bounds("property-stroke-line-style-authored").is_some());
    let code_double = layout_code(&mut editor);
    assert!(code_double.html.contains("outline:calc(12 * var(--desegnos-unit, 1px)) double #264d83!important;"));

    let next_css = code_double.css.replace(
        "calc(12 * var(--desegnos-unit, 1px)) double #264d83",
        "calc(20 * var(--desegnos-unit, 1px)) solid #c44020",
    );
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.execute(
            desegnos_core::Command::PublishCodeDrafts {
                layouts: vec![desegnos_core::LayoutCodeDraft {
                    page_id,
                    size_id,
                    html: None,
                    css: Some(desegnos_core::CodeDraft { expected: code_double.css.clone(), text: next_css }),
                    js: None,
                }],
            },
            cx,
        );
    });
    editor.settle();
    assert_eq!(read_choice(&mut editor, "property-stroke-line-style").as_deref(), Some("solid"));
    let code_red = layout_code(&mut editor);
    assert!(code_red.html.contains("outline:calc(20 * var(--desegnos-unit, 1px)) solid #c44020!important;"));

    let rev_before = editor.visual.update_window_entity(&editor.view, |app, _, _| app.session.project().revision);
    let bad_css = code_red.css.replace(
        "solid #c44020 !important;",
        "solid #c44020 !important; border-bottom-style: dashed !important;",
    );
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.execute(
            desegnos_core::Command::PublishCodeDrafts {
                layouts: vec![desegnos_core::LayoutCodeDraft {
                    page_id,
                    size_id,
                    html: None,
                    css: Some(desegnos_core::CodeDraft { expected: code_red.css.clone(), text: bad_css }),
                    js: None,
                }],
            },
            cx,
        );
    });
    editor.settle();
    let (rev_after, error) = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        (
            app.session.project().revision,
            app.error
                .clone()
                .or_else(|| app.notices.last().map(|n| n.message.clone())),
        )
    });
    assert_eq!(rev_after, rev_before, "Non-uniform CSS edit on Outside box must not mutate revision");
    assert!(
        error.as_deref().is_some_and(|n| n.contains("four sides")),
        "Expected actionable refusal error, got: {error:?}"
    );

    select_choice(&mut editor, "property-stroke-align", "center");
    assert!(layout_code(&mut editor).html.contains("outline-offset:calc((20 * var(--desegnos-unit, 1px)) * -0.5)!important;"));
    select_choice(&mut editor, "property-stroke-align", "inside");
    let code_inside = layout_code(&mut editor);
    assert!(!code_inside.html.contains("data-d-stroke-box-align") && !code_inside.html.contains("desegnos:stroke-align"));
}

#[gpui::test]
fn des325_v4_behavior_panel_reads_and_reconciles_hover_border_on_outside_aligned_box(
    cx: &mut TestAppContext,
) {
    let rect_id = Uuid::from_u128(0x3254_1001);
    let rect_s = rect_id.simple().to_string();
    let mut project = Project::new(
        "DES-325 V4 Behavior + Align".into(),
        desegnos_core::Viewport { width: 1280, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let page_id = project.home_page_id;
    let size_id = project.pages[0].base_size_id();
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!("<main><div data-d=\"{rect_id}\" class=\"control\"></div></main>"),
            css: ".control { border: 12px dotted #264d83; }\n".into(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(1200.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, rect_id, size_id));
        app.boundary = Some((page_id, size_id));
        cx.notify();
    });
    editor.settle();

    let select_choice = |editor: &mut HeadlessEditor, key: &str, value: &str| {
        editor.visual.update_window_entity(&editor.view, |app, window, cx| {
            let handler = app
                .fields
                .select_commits
                .get(key)
                .unwrap_or_else(|| panic!("missing select commit for {key}"))
                .clone();
            handler(app, value, window, cx);
            cx.notify();
        });
        editor.settle();
    };
    let layout_code = |editor: &mut HeadlessEditor| -> desegnos_core::PageCode {
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            (**app
                .session
                .project()
                .page(page_id)
                .unwrap()
                .size(size_id)
                .unwrap()
                .document_source()
                .unwrap())
            .clone()
        })
    };

    select_choice(&mut editor, "property-stroke-align", "outside");
    let code = layout_code(&mut editor);
    assert!(code.html.contains("data-d-stroke-box-align=\"outside\""));

    let next_css = format!(
        "{}\n.control:hover {{ border-color: #c44020; background-color: #f2cbe4; }}\n",
        code.css
    );
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.execute(
            desegnos_core::Command::PublishCodeDrafts {
                layouts: vec![desegnos_core::LayoutCodeDraft {
                    page_id,
                    size_id,
                    html: None,
                    css: Some(desegnos_core::CodeDraft { expected: code.css.clone(), text: next_css }),
                    js: None,
                }],
            },
            cx,
        );
    });
    editor.settle();

    let after = layout_code(&mut editor);
    assert!(
        after.css.contains(&format!("--d-sa-{rect_s}-c:#c44020;")),
        "Managed hover outline custom property must be reconciled: {}",
        after.css
    );
    assert!(
        after.html.contains(&format!("var(--d-sa-{rect_s}-c,#264d83)")),
        "Managed inline outline must bind hover custom property: {}",
        after.html
    );

    let preview_css = super::property_behaviour::build_state_preview_css(
        &after.html,
        &after.css,
        &[rect_id],
        "hover",
        1280.0,
    )
    .expect("hover preview css");
    assert!(
        preview_css.contains(&format!("--d-sa-{rect_s}-c: #c44020 !important;")),
        "Edit-canvas hover preview must apply managed outline color: {preview_css}"
    );

    select_choice(&mut editor, "property-stroke-align", "inside");
    let inside = layout_code(&mut editor);
    assert!(!inside.html.contains("data-d-stroke-box-align"));
    assert!(!inside.css.contains("desegnos-stroke-align"));
}

#[gpui::test]
fn shift_left_semantics_and_token_select_closures_track_reselection_and_respect_locks(
    cx: &mut TestAppContext,
) {
    let mut project = Project::new(
        "Shift-left select closures".into(),
        desegnos_core::Viewport { width: 1280, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let page_id = project.home_page_id;
    let size_id = project.pages[0].base_size_id();
    project.styles.tokens.radii.push(desegnos_core::TokenEntry {
        id: Uuid::new_v4(),
        name: "Radius Lg".into(),
        value: "16px".into(),
    });
    let box_a = Uuid::new_v4();
    let box_b = Uuid::new_v4();
    let box_locked = Uuid::new_v4();
    let code = desegnos_core::PageCode {
        html: format!(
            "<!doctype html><html><body>\
             <div data-d=\"{box_a}\">Box A</div>\
             <div data-d=\"{box_b}\">Box B</div>\
             <div data-d=\"{box_locked}\" data-d-locked=\"true\">Locked</div>\
             </body></html>"
        ),
        css: format!(
            "[data-d=\"{box_a}\"] {{ width: 120px; height: 80px; border-radius: 4px; }}\n\
             [data-d=\"{box_b}\"] {{ width: 120px; height: 80px; border-radius: 2px; }}\n\
             [data-d=\"{box_locked}\"] {{ width: 120px; height: 80px; }}\n"
        ),
        js: String::new(),
    };
    project.pages[0].sizes[0].replace_file_code(Some(code.into()));

    let mut editor = HeadlessEditor::mount(cx, size(px(1440.0), px(900.0)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.cache.insert(
            "properties-section-state".into(),
            serde_json::json!({ "props-semantics": true }),
        );
        app.boundary = Some((page_id, size_id));
        app.selected = Some((page_id, box_a, size_id));
        cx.notify();
    });
    editor.settle();

    let has_controls = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        app.fields.select_commits.contains_key("property-semantic-tag")
            && app.fields.select_commits.contains_key("property-radius-token")
    });
    assert!(has_controls, "Both semantic-tag and radius-token select commits must register");

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, box_b, size_id));
        cx.notify();
    });
    editor.settle();

    for (key, value) in [
        ("property-semantic-tag", "section"),
        ("property-radius-token", "var(--token-radius-lg)"),
    ] {
        editor.visual.update_window_entity(&editor.view, |app, window, cx| {
            let handler = app
                .fields
                .select_commits
                .get(key)
                .cloned()
                .unwrap_or_else(|| panic!("missing select_commits[{key}]"));
            handler(app, value, window, cx);
        });
        editor.settle();
    }

    let updated_code = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        (**app
            .session
            .project()
            .page(page_id)
            .unwrap()
            .size(size_id)
            .unwrap()
            .document_source()
            .unwrap())
        .clone()
    });
    let shared_updated = desegnos_core::SharedPageCode::new(updated_code.clone());
    let idx = shared_updated.layer_index().unwrap();
    assert_eq!(idx.get(box_a).unwrap().tag, "div", "box_a must not be mutated by stale closure");
    assert_eq!(idx.get(box_b).unwrap().tag, "section", "box_b must update to <section>");
    assert!(
        updated_code.css.contains(&format!("{box_b}"))
            && updated_code.css.contains("var(--token-radius-lg)"),
        "box_b must receive radius token: {}",
        updated_code.css
    );

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, box_locked, size_id));
        cx.notify();
    });
    editor.settle();
    let rev_before = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(app.properties_ownership_locked());
        app.session.project().revision
    });
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        if !app.properties_busy()
            && let Some(handler) = app.fields.select_commits.get("property-semantic-tag").cloned()
        {
            handler(app, "article", window, cx);
        }
    });
    editor.settle();
    let rev_after = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        app.session.project().revision
    });
    assert_eq!(rev_after, rev_before, "Locked layer must not mutate");
}

#[gpui::test]
fn des337_web_search_guided_setup_ui_keyboard_narrow_and_provider_switch(cx: &mut TestAppContext) {
    let project = Project::untitled_document(
        "DES-337 Settings".into(),
        Appearance::Light,
        CanvasTemplate::Blank,
    )
    .unwrap();
    let mut editor = HeadlessEditor::mount(cx, size(px(640.0), px(520.0)), Some(project));
    let rev_before = editor
        .visual
        .update_window_entity(&editor.view, |app, _, _| app.session.project().revision);

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.open_settings(SettingsSection::WebSearch, cx);
    });
    editor.settle();
    let calls_after_open: Vec<String> = editor
        .state
        .lock()
        .unwrap()
        .calls
        .iter()
        .map(|(c, _)| c.clone())
        .collect();
    assert!(calls_after_open.contains(&"get_web_search_settings".to_owned()));
    assert!(!calls_after_open.contains(&"pull_temporary_web_search_image".to_owned()));
    assert!(!calls_after_open.contains(&"run_temporary_web_search_setup".to_owned()));

    editor.visual.update_window_entity(&editor.view, |app, window, _| {
        let handle = app
            .fields
            .segment_focus
            .get("roving:web-search-provider:automatic")
            .unwrap()
            .clone();
        window.focus(&handle);
    });
    editor.visual.simulate_keystrokes("end");
    editor.settle();

    let (has_setup_focus, has_secondary_focus) =
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            let install_handle = app
                .fields
                .segment_focus
                .get("panel-btn:web-search-temporary-setup-installDockerDesktop")
                .is_some_and(|h| h.tab_stop);
            let official_handle = app
                .fields
                .segment_focus
                .get("panel-btn:web-search-temporary-setup-openDockerDownload-0")
                .is_some_and(|h| h.tab_stop);
            (install_handle, official_handle)
        });
    assert!(has_setup_focus, "Install Docker Desktop button must be a Tab stop");
    assert!(has_secondary_focus, "Official download secondary button must be a Tab stop");

    editor.visual.update_window_entity(&editor.view, |app, window, _| {
        let handle = app
            .fields
            .segment_focus
            .get("panel-btn:web-search-temporary-setup-installDockerDesktop")
            .unwrap()
            .clone();
        window.focus(&handle);
    });
    editor.visual.simulate_keystrokes("enter");
    editor.settle();

    let setup_calls: Vec<Value> = editor
        .state
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|(c, _)| c == "run_temporary_web_search_setup")
        .map(|(_, args)| args.clone())
        .collect();
    assert_eq!(setup_calls, vec![json!({"action": "installDockerDesktop"})]);

    let (state_after, saved_after, has_pull_btn, rev_after) =
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            let view = app.cache.get("web-search-settings-view").unwrap();
            let state = view["temporaryStatus"]["state"].as_str().unwrap().to_owned();
            let saved = view["preferences"]["provider"].as_str().unwrap().to_owned();
            let pull_btn = app
                .fields
                .segment_focus
                .get("panel-btn:web-search-temporary-pull")
                .is_some_and(|h| h.tab_stop);
            (state, saved, pull_btn, app.session.project().revision)
        });
    assert_eq!(state_after, "needsImage");
    assert_eq!(saved_after, "automatic", "setup must not persist provider change");
    assert!(has_pull_btn, "NeedsImage must present explicit Download SearXNG image button");
    assert_eq!(rev_after, rev_before, "Settings Web Search setup must not mutate project revision");

    let (_tx_hold, rx_hold) = std::sync::mpsc::channel::<Reply>();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.pending.push(Pending {
            command: "run_temporary_web_search_setup".into(),
            args: json!({"action": "installPodman"}),
            project: None,
            workspace_scope: None,
            started: Instant::now(),
            preview: None,
            reply: rx_hold,
        });
        app.cache
            .insert("web-search-provider-draft".into(), json!("searxng"));
        cx.notify();
    });
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.panel = None;
        app.open_settings(SettingsSection::WebSearch, cx);
    });
    editor.settle();
    let (draft_on_reopen, has_cancel_btn) =
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            let draft = app
                .cache
                .get("web-search-provider-draft")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let cancel_btn = app
                .fields
                .segment_focus
                .get("panel-btn:web-search-temporary-cancel-setup")
                .is_some_and(|h| h.tab_stop);
            (draft, cancel_btn)
        });
    assert_eq!(draft_on_reopen.as_deref(), Some("temporary"));
    assert!(has_cancel_btn, "Cancel setup button must be focusable while setup is running");

    editor.visual.update_window_entity(&editor.view, |app, window, _| {
        let handle = app
            .fields
            .segment_focus
            .get("panel-btn:web-search-temporary-cancel-setup")
            .unwrap()
            .clone();
        window.focus(&handle);
    });
    editor.visual.simulate_keystrokes("space");
    editor.settle();
    let cancel_count = editor
        .state
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|(c, _)| c == "cancel_temporary_web_search_setup")
        .count();
    assert_eq!(cancel_count, 1, "Space on Cancel setup must dispatch cancel");

    editor.visual.simulate_keystrokes("escape");
    editor.settle();
    let (panel_after, final_rev) = editor
        .visual
        .update_window_entity(&editor.view, |app, _, _| {
            (app.panel, app.session.project().revision)
        });
    assert_eq!(panel_after, None, "Escape must close Settings");
    assert_eq!(final_rev, rev_before);
}

#[gpui::test]
fn des350_headless_workflows_insert_layers_linked_drafts_and_dock(cx: &mut TestAppContext) {
    let (project, page_id, size_id, _, box_id, _) = canonical_two_layout_project();
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project.clone()));

    let count_layers = |ed: &mut HeadlessEditor| -> usize {
        fn count_tree(els: &[desegnos_core::Element]) -> usize {
            els.iter().map(|e| 1 + count_tree(&e.children)).sum()
        }
        ed.visual.update_window_entity(&ed.view, |app, _, _| {
            let p = app.session.project();
            let page = p.page(page_id).unwrap();
            desegnos_core::with_editor_layout_elements(p, page, size_id, count_tree)
        })
    };
    let initial_layers = count_layers(&mut editor);
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.boundary = Some((page_id, size_id));
        app.selected = Some((page_id, box_id, size_id));
        cx.notify();
    });
    editor.settle();
    editor.click("layers-new");
    editor.settle();
    editor.click("layers-add-layer");
    editor.settle();
    let layers_after_insert = count_layers(&mut editor);
    let (panel_after_insert, created_id) =
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            (app.panel, app.selected.map(|s| s.1))
        });
    assert_eq!(layers_after_insert, initial_layers + 1, "Layers + -> Insert layer must create 1 layer");
    assert_eq!(panel_after_insert, None, "Insert layer must NOT redirect to Insert panel");
    assert_ne!(created_id, Some(box_id), "Insert layer must select the newly created layer");
    editor.visual.update_window_entity(&editor.view, |app, window, _| {
        window.focus(&app.focus);
    });
    editor.visual.simulate_keystrokes("ctrl-z");
    editor.settle();
    assert_eq!(count_layers(&mut editor), initial_layers, "Ctrl+Z must restore exact initial layer count");

    let rev_before_text = editor.revision();
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.set_tool("text");
        let page_size = app
            .session
            .project()
            .page(page_id)
            .unwrap()
            .size(size_id)
            .unwrap()
            .clone();
        app.begin_text_draft(
            page_id,
            page_size,
            Rect { x: 40., y: 40., width: 120., height: 32. },
            true,
            cx,
        );
        let _ = app.fields.state(
            "canvas-text:draft",
            "Transient text",
            FieldMode::Multiline,
            window,
            cx,
        );
        window.focus(&app.focus);
        cx.notify();
    });
    editor.settle();
    editor.visual.simulate_keystrokes("escape");
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(app.text_draft.is_none(), "Escape must cancel populated text draft");
        assert_eq!(app.session.project().revision, rev_before_text, "Cancelled text draft must not mutate project");
    });

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.selected = Some((page_id, box_id, size_id));
        app.open_code_css_for_selection(window, cx);
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(app.code.open, "Custom CSS must open Code drawer");
        assert_eq!(app.code.tab, super::code_targets::Tab::Css, "Custom CSS must stay on CSS tab");
    });

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        assert!(
            AppView::ordered("reply_to_request_history_entry"),
            "History Reply must run through ordered Code draft preflight"
        );
        let pid = app.session.project().id.to_string();
        app.cache.insert("close-after-save".into(), json!(pid));
        app.cache.insert("quit-save-queue".into(), json!([pid]));
        app.modal = Some(Modal::CloseProject(pid));
        window.focus(&app.focus);
        cx.notify();
    });
    editor.settle();
    editor.visual.simulate_keystrokes("escape");
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(app.modal.is_none(), "Escape must dismiss modal");
        assert!(!app.cache.contains_key("close-after-save"), "Escape must clear close-after-save");
        assert!(!app.cache.contains_key("quit-save-queue"), "Escape must clear quit-save-queue");

        let other_pid = Uuid::new_v4();
        let other_owner = Uuid::new_v4();
        app.cache.insert(
            format!("inline-edit:{other_pid}:{other_owner}"),
            json!({"projectId": other_pid, "owner": other_owner, "status": "working"}),
        );
        assert!(app.working(), "working() must detect background-tab AI job");
        let quit_msg = app.quit_message("Close Desegnos");
        assert!(
            quit_msg.contains("AI request is still running"),
            "quit_message() must warn about background-tab AI job: {quit_msg}"
        );
        app.cache.remove(&format!("inline-edit:{other_pid}:{other_owner}"));
    });

    let mut narrow = HeadlessEditor::mount(cx, size(px(760.), px(760.)), Some(project));
    narrow.click("dock-show-properties");
    narrow.settle();
    assert!(f32::from(narrow.expect_bounds("editor-dock").size.width) >= 220.0);
    narrow.click("dock-collapse-properties");
    narrow.settle();
    assert!(
        f32::from(narrow.expect_bounds("editor-dock").size.width) >= 220.0,
        "Collapsing only Properties in narrow dock must keep Layers open"
    );
    narrow.click("dock-collapse-layers");
    narrow.settle();
    assert!(
        (f32::from(narrow.expect_bounds("editor-dock").size.width) - super::dock::COLLAPSED_DOCK_WIDTH as f32).abs() <= 0.01,
        "Collapsing both sections in narrow dock must return to 46px rail"
    );
}

#[gpui::test]
fn des350_v3_headless_ui_pattern_text_gradient_fluid_and_group_drag(cx: &mut TestAppContext) {
    let dot_id = Uuid::from_u128(0x3504_0001);
    let parent_id = Uuid::from_u128(0x3504_0003);
    let child_id = Uuid::from_u128(0x3504_0004);
    let mut project = Project::new(
        "V3 Headless".into(),
        desegnos_core::Viewport { width: 1440, height: 900 },
        Appearance::Light,
    )
    .expect("project");
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(
                r#"<main>
<section data-d="{dot_id}" class="dots">Dots</section>
<div data-d="{parent_id}" class="xform"><div data-d="{child_id}" class="box">Box</div></div>
</main>"#
            ),
            css: r#"
.dots { background-image: radial-gradient(#0055aa00 2px, transparent 2px); background-size: 16px 16px; width: 200px; height: 120px; }
.xform { position: static; transform: translateX(40px); width: 240px; height: 140px; }
.box { position: absolute; left: 20px; top: 10px; width: 80px; height: 40px; }
"#
            .into(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1440.), px(900.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page, dot_id, desktop));
        app.boundary = Some((page, desktop));
        cx.notify();
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        assert!(
            app.fields.pickers.contains_key("property-pattern-colour"),
            "transparent dot-grid color must mount property-pattern-colour picker in Properties"
        );
        let dot_hit = app
            .hit_for_target((page, dot_id, desktop))
            .cloned()
            .expect("dot hit");
        app.patch_dot_pattern_colour(&[dot_hit], "#00aa55", cx);
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let css = &app
            .session
            .project()
            .page(page)
            .unwrap()
            .size(desktop)
            .unwrap()
            .code()
            .unwrap()
            .css;
        assert!(
            css.contains("#00aa55") || css.contains("#0a5"),
            "recolouring transparent dot-grid pattern must write #00aa55 / #0a5: {css}"
        );
    });

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let make_quad = |x: f64, y: f64, w: f64, h: f64| super::scene_quad::SceneQuad {
            local_size: (w, h),
            corners: [(x, y), (x + w, y), (x + w, y + h), (x, y + h)],
            matrix: [1.0, 0.0, 0.0, 1.0, x, y],
            self_linear: [1.0, 0.0, 0.0, 1.0],
            origin_frac: (0.5, 0.5),
            basis_exact: true,
            inner_origin_offset: Some((0.0, 0.0)),
            own_origin_shift: Some((0.0, 0.0)),
            containing_origin: Some((0.0, 0.0)),
            eligibility: super::scene_quad::PickEligibility::Pickable,
            paint_rank: 1,
            free_sibling_group: None,
        };
        app.cef_canvas
            .seed_live_quad_for_test((page, desktop), parent_id, make_quad(40.0, 0.0, 240.0, 140.0));
        app.cef_canvas
            .seed_live_quad_for_test((page, desktop), child_id, make_quad(60.0, 10.0, 80.0, 40.0));
        let hit = app
            .hit_for_target((page, child_id, desktop))
            .cloned()
            .expect("child hit in layout");
        let rects = app
            .document_group_rects(&[hit], Some(parent_id))
            .expect("document_group_rects for child of transformed static parent");
        let child_rect = rects.get(&child_id).copied().unwrap();
        assert!(
            (child_rect.x - 20.0).abs() < 0.01 && (child_rect.y - 10.0).abs() < 0.01,
            "child rect must be relative to transformed static parent (x=20, y=10), got {child_rect:?}"
        );
    });
}

#[gpui::test]
fn des352_frame_budget_profile(cx: &mut TestAppContext) {
    let mut project = Project::new(
        "Frame Profile".into(),
        desegnos_core::Viewport { width: 1440, height: 3200 },
        Appearance::Light,
    )
    .expect("project");
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    let mut html = String::from("<main>");
    let mut css = String::from(".desegnos-viewport { container-type: inline-size; }\n");
    let mut first_id = None;
    for i in 0..200 {
        let id = Uuid::from_u128(0x3520_0000 + i as u128 + 1);
        if first_id.is_none() {
            first_id = Some(id);
        }
        html.push_str(&format!(
            r#"<div data-d="{id}" class="item-{i}"><h2>Heading {i}</h2><p>Body copy {i}</p></div>"#
        ));
        css.push_str(&format!(
            ".item-{i} {{ position: relative; padding: 12px 16px; background: #ffffff; border: 1px solid #e2e8f0; border-radius: 8px; color: #0f172a; font-size: 14px; }}\n.item-{i}:hover {{ background: #f8fafc; }}\n"
        ));
    }
    html.push_str("</main>");
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html,
            css,
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1440.), px(900.)), Some(project));
    editor.settle();

    let measure = |editor: &mut HeadlessEditor, label: &str, frames: usize| {
        let t0 = Instant::now();
        for _ in 0..frames {
            editor.visual.update_window_entity(&editor.view, |_, _, cx| {
                cx.notify();
            });
            editor.visual.run_until_parked();
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let per_frame = elapsed_ms / frames as f64;
        let (mut p_us, mut l_us, mut h_us, mut c_us) = (0u128, 0u128, 0u128, 0u128);
        let mut branch = "";
        for _ in 0..frames {
            editor.visual.update_window_entity(&editor.view, |app, window, cx| {
                branch = if !app.selection().is_empty() {
                    "element"
                } else if app.boundary.is_some() {
                    "boundary"
                } else {
                    "project"
                };
                let a = Instant::now();
                let _ = app.render_properties(window, cx);
                p_us += a.elapsed().as_micros();
                let b = Instant::now();
                let _ = app.render_layers(window, cx);
                l_us += b.elapsed().as_micros();
                let c = Instant::now();
                let _ = app.render_header(window, cx);
                h_us += c.elapsed().as_micros();
                let d = Instant::now();
                let _ = app.render_code_drawer(window, cx);
                c_us += d.elapsed().as_micros();
            });
        }
        let props_ms = (p_us as f64 / frames as f64) / 1000.0;
        eprintln!(
            "PROFILE {label} ({branch}): total={per_frame:.2}ms/f | props={props_ms:.2}ms layers={:.2}ms header={:.2}ms code={:.2}ms",
            (l_us as f64 / frames as f64) / 1000.0,
            (h_us as f64 / frames as f64) / 1000.0,
            (c_us as f64 / frames as f64) / 1000.0,
        );
        assert!(
            props_ms < 5.0,
            "{label} ({branch}) render_properties regressed to {props_ms:.2}ms/f (budget < 5.0ms)"
        );
    };

    measure(&mut editor, "nothing-selected", 10);

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let t0 = Instant::now();
        let _ = app.project_styles_section(window, cx);
        let t1 = Instant::now();
        let _ = app.boundary_properties(div().id("bp"), window, cx);
        let t2 = Instant::now();
        eprintln!(
            "DETAIL nothing-selected: project_styles={:.2}ms boundary_props={:.2}ms",
            t1.duration_since(t0).as_secs_f64() * 1000.0,
            t2.duration_since(t1).as_secs_f64() * 1000.0,
        );
    });

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.panel = Some("menu");
        cx.notify();
    });
    editor.settle();
    measure(&mut editor, "menu-open", 10);

    let target = first_id.unwrap();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.panel = None;
        app.selected = Some((page, target, desktop));
        app.boundary = Some((page, desktop));
        cx.notify();
    });
    editor.settle();
    measure(&mut editor, "element-selected", 10);

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let hits = app.selection();
        let single = hits.first().cloned();
        let t0 = Instant::now();
        let _ = app.text_section(&hits, single.as_ref().map(|h| &h.element.kind), window, cx);
        let t1 = Instant::now();
        let _ = app.layout_section(&hits, single.as_ref(), window, cx);
        let t2 = Instant::now();
        let _ = app.appearance_section(&hits, false, single.as_ref().map(|h| &h.element.kind), window, cx);
        let t3 = Instant::now();
        let _ = app.behaviour_section(&hits, single.as_ref(), None, window, cx);
        let t4 = Instant::now();
        eprintln!(
            "DETAIL element-selected: text={:.2}ms layout={:.2}ms appearance={:.2}ms behaviour={:.2}ms",
            t1.duration_since(t0).as_secs_f64() * 1000.0,
            t2.duration_since(t1).as_secs_f64() * 1000.0,
            t3.duration_since(t2).as_secs_f64() * 1000.0,
            t4.duration_since(t3).as_secs_f64() * 1000.0,
        );
    });

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.code.open = true;
        app.code.tab = super::code_targets::Tab::Css;
        cx.notify();
    });
    editor.settle();
    measure(&mut editor, "element-selected+code-open", 10);
}

#[gpui::test]
fn des34_colour_picker_escape_clears_preview_and_ignores_closed_hover(cx: &mut TestAppContext) {
    let mut project = Project::new(
        "DES-34 Escape".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    let box_id = Uuid::from_u128(0x3400_0001);
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(r#"<main><div data-d="{box_id}" class="card">Hello</div></main>"#),
            css: ".card { position: absolute; left: 20px; top: 20px; width: 200px; height: 120px; background-color: #2563eb; }".into(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(840.)), Some(project));
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page, box_id, desktop));
        app.boundary = Some((page, desktop));
        cx.notify();
    });
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let mut preview_project = app.session.project().clone();
        preview_project.revision = preview_project.revision.saturating_add(1);
        app.display_project = Some(preview_project);
        app.colour_hover_preview = true;
        app.web_preview_css = Some(((page, desktop), ".card { opacity: 0.9; }".into()));

        app.clear_colour_hover_preview(cx);
        assert!(
            !app.colour_hover_preview,
            "clear_colour_hover_preview must clear hover preview state"
        );
        assert!(
            app.display_project.is_none(),
            "clear_colour_hover_preview must clear display_project even when web_preview_css is active"
        );

        let picker = app
            .fill_picker
            .as_ref()
            .expect("fill_picker mounted for selected box")
            .clone();
        picker.update(cx, |state, cx| {
            state.close_and_reset(window, cx);
            assert!(!state.is_open());
        });
    });
}

#[gpui::test]
fn des305_wheel_commit_projects_document_rect_and_guards_input(cx: &mut TestAppContext) {
    let mut project = Project::new(
        "DES-305 Wheel".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    let logo_id = Uuid::from_u128(0x3050_0001);
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(r#"<main><div data-d="{logo_id}" class="logo"></div></main>"#),
            css: ".logo { position: absolute; left: 20px; top: 20px; width: 100px; height: 50px; background: #111827; }".into(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(840.)), Some(project));
    editor.settle();

    let make_quad = |x: f64, y: f64, w: f64, h: f64| super::scene_quad::SceneQuad {
        local_size: (w, h),
        corners: [(x, y), (x + w, y), (x + w, y + h), (x, y + h)],
        matrix: [1.0, 0.0, 0.0, 1.0, x, y],
        self_linear: [1.0, 0.0, 0.0, 1.0],
        origin_frac: (0.5, 0.5),
        basis_exact: true,
        inner_origin_offset: Some((0.0, 0.0)),
        own_origin_shift: Some((0.0, 0.0)),
        containing_origin: Some((0.0, 0.0)),
        eligibility: super::scene_quad::PickEligibility::Pickable,
        paint_rank: 1,
        free_sibling_group: None,
    };

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.cef_canvas
            .seed_live_quad_for_test((page, desktop), logo_id, make_quad(20.0, 20.0, 100.0, 50.0));
        app.selected = Some((page, logo_id, desktop));
        app.boundary = Some((page, desktop));
        cx.notify();
    });
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let before = Rect { x: 20.0, y: 20.0, width: 100.0, height: 50.0 };
        let after = Rect { x: 20.0, y: 20.0, width: 120.0, height: 60.0 };
        let mut patches = BTreeMap::new();
        patches.insert(
            page,
            vec![ElementPatch {
                id: logo_id,
                size_id: Some(desktop),
                rect: Some(after),
                document_before: Some(before),
                ..Default::default()
            }],
        );
        app.execute_patches(patches, cx);
        let projected = app
            .cef_canvas
            .live_rect((page, desktop), logo_id)
            .expect("projected live_rect after execute_patches");
        assert!(
            (projected.width - 120.0).abs() < 0.01 && (projected.height - 60.0).abs() < 0.01,
            "execute_patches must optimistically project document rect (120x60), got {projected:?}"
        );

        let width_state = app
            .fields
            .inputs
            .get("property-width")
            .expect("property-width input mounted")
            .state
            .clone();
        width_state.update(cx, |input, cx| {
            input.set_value("125", window, cx);
        });
        if let Some(field) = app.fields.inputs.get_mut("property-width") {
            field.wheel_commit = Some(cx.spawn(async move |_, _| {}));
        }
        let _ = app.property_state(
            "property-width",
            "100",
            "",
            FieldMode::Single,
            true,
            Rc::new(|_, _, _| {}),
            Some(super::property_fields::FieldRule::number(Some(1.0), Some(10000.0))),
            window,
            cx,
        );
        assert_eq!(
            width_state.read(cx).value().as_ref(),
            "125",
            "stale readback must not overwrite active wheel_commit value"
        );
    });
}

#[gpui::test]
fn des357_live_resize_drag_selection_does_not_recurse(cx: &mut TestAppContext) {
    let mut project = Project::new(
        "DES-357 Resize Drag".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    let logo_id = Uuid::from_u128(0x3570_0001);
    let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100%" height="100%" viewBox="0 0 360 60"><rect width="360" height="60" fill="#111"/></svg>"##;
    let pic = desegnos_core::PictureData::from_bytes("image/svg+xml", svg_bytes.to_vec()).unwrap();
    let pic_id = pic.content_id();
    project.pictures.insert(pic_id, pic);
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(r#"<main><img data-d="{logo_id}" class="logo" src="assets/{pic_id}.svg" alt="Logo"/></main>"#),
            css: ".logo { position: absolute; left: 40px; top: 40px; width: 240px; height: 40px; object-fit: contain; }".into(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(840.)), Some(project));
    editor.settle();

    let make_quad = |x: f64, y: f64, w: f64, h: f64| super::scene_quad::SceneQuad {
        local_size: (w, h),
        corners: [(x, y), (x + w, y), (x + w, y + h), (x, y + h)],
        matrix: [1.0, 0.0, 0.0, 1.0, x, y],
        self_linear: [1.0, 0.0, 0.0, 1.0],
        origin_frac: (0.5, 0.5),
        basis_exact: true,
        inner_origin_offset: Some((0.0, 0.0)),
        own_origin_shift: Some((0.0, 0.0)),
        containing_origin: Some((0.0, 0.0)),
        eligibility: super::scene_quad::PickEligibility::Pickable,
        paint_rank: 1,
        free_sibling_group: None,
    };

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.cef_canvas
            .seed_live_quad_for_test((page, desktop), logo_id, make_quad(40.0, 40.0, 240.0, 40.0));
        app.selected = Some((page, logo_id, desktop));
        app.boundary = Some((page, desktop));
        cx.notify();
    });
    editor.settle();

    for corner in [(1, 0), (1, 1)] {
        editor.visual.update_window_entity(&editor.view, |app, _, cx| {
            app.cef_canvas
                .seed_live_quad_for_test((page, desktop), logo_id, make_quad(40.0, 40.0, 240.0, 40.0));
            let origins = app.selection();
            assert_eq!(origins.len(), 1);
            assert_eq!(origins[0].rect, Rect { x: 40.0, y: 40.0, width: 240.0, height: 40.0 });
            let drag = Drag {
                modifiers: Modifiers::default(),
                item: None,
                points: vec![],
                start: point(px(280.), px(60.)),
                camera: [0.0, 0.0, 1.0],
                document_quads: app.document_gesture_quads(&origins),
                spacing_rects: vec![],
                document_hidden_bases: app.document_gesture_hidden_bases(&origins),
                document_group_drop_bounds: BTreeMap::new(),
                document_copy: None,
                origins,
                copies: vec![],
                references: vec![],
                toggle: None,
                toggle_item: None,
                click_select: None,
                resize: Some(corner),
                marquee: false,
                pan: false,
                zoom: false,
                dx: 60.0,
                dy: if corner.1 != 0 { 20.0 } else { 0.0 },
            };
            app.start_gesture(MouseButton::Left, super::input_router::GestureKind::Canvas(drag));
            let live = app.selection();
            assert_eq!(live.len(), 1);
            assert!(live[0].rect.width > 240.0, "expected live resized width > 240, got {:?}", live[0].rect);
            cx.notify();
        });
        editor.settle();
        editor.visual.update_window_entity(&editor.view, |app, _, cx| {
            let _ = app.input_router.take_gesture();
            cx.notify();
        });
        editor.settle();
    }
}

#[gpui::test]
fn des359_layers_panel_mouse_drag_reorders_siblings_and_inserted_root_layers(
    cx: &mut TestAppContext,
) {
    let mut project = Project::new(
        "DES-359 Layers Drag".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    let a = Uuid::from_u128(0x3590_0001);
    let b = Uuid::from_u128(0x3590_0002);
    let c = Uuid::from_u128(0x3590_0003);
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(
                r#"<div class="desegnos-page"><div data-d="{a}" class="a">A</div><div data-d="{b}" class="b">B</div><div data-d="{c}" class="c">C</div></div>"#
            ),
            css: ".a,.b,.c { position: absolute; width: 100px; height: 60px; }".into(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(840.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.dock_layout.layers_collapsed = false;
        app.dock_layout.properties_collapsed = true;
        app.boundary = Some((page, desktop));
        cx.notify();
    });
    editor.settle();

    let row_c = editor.expect_bounds(&format!("layer-select-{c}"));
    let row_a = editor.expect_bounds(&format!("layer-select-{a}"));
    let start = point(
        row_c.origin.x + row_c.size.width * 0.5,
        row_c.origin.y + row_c.size.height * 0.5,
    );
    let mid = point(start.x, start.y + px(12.));
    let drop_pt = point(
        row_a.origin.x + row_a.size.width * 0.5,
        row_a.origin.y + row_a.size.height * 0.85,
    );
    editor.visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::none());
    editor.visual.simulate_mouse_move(mid, Some(MouseButton::Left), Modifiers::none());
    editor.visual.simulate_mouse_move(drop_pt, Some(MouseButton::Left), Modifiers::none());
    editor.visual.simulate_mouse_up(drop_pt, MouseButton::Left, Modifiers::none());
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let roots = app
            .session
            .project()
            .page(page)
            .unwrap()
            .size(desktop)
            .unwrap()
            .document_source()
            .unwrap()
            .layer_index()
            .unwrap()
            .roots()
            .to_vec();
        assert_eq!(
            roots,
            vec![c, a, b],
            "dragging top row C below bottom row A must reorder DOM roots (err={:?})",
            app.error
        );
    });

    let img_id = Uuid::from_u128(0x3590_0004);
    let mut img = desegnos_core::empty_element(
        ElementKind::Image,
        Rect { x: 20., y: 20., width: 120., height: 80. },
    );
    img.id = img_id;
    img.name = Some("Logo".into());
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.execute(
            Command::InsertElements {
                page_id: page,
                size_id: Some(desktop),
                parent_id: None,
                index: 3,
                elements: vec![img],
                picture_data_uri: Some(
                    "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAxMjAgODAiPjxyZWN0IHdpZHRoPSIxMjAiIGhlaWdodD0iODAiIGZpbGw9IiMxMTEiLz48L3N2Zz4=".into(),
                ),
            },
            cx,
        );
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(app.error, None, "InsertElements must succeed");
    });

    let row_img = editor.expect_bounds(&format!("layer-select-{img_id}"));
    let row_b = editor.expect_bounds(&format!("layer-select-{b}"));
    let start2 = point(
        row_img.origin.x + row_img.size.width * 0.5,
        row_img.origin.y + row_img.size.height * 0.5,
    );
    let mid2 = point(start2.x, start2.y + px(12.));
    let drop2 = point(
        row_b.origin.x + row_b.size.width * 0.5,
        row_b.origin.y + row_b.size.height * 0.85,
    );
    editor.visual.simulate_mouse_down(start2, MouseButton::Left, Modifiers::none());
    editor.visual.simulate_mouse_move(mid2, Some(MouseButton::Left), Modifiers::none());
    editor.visual.simulate_mouse_move(drop2, Some(MouseButton::Left), Modifiers::none());
    editor.visual.simulate_mouse_up(drop2, MouseButton::Left, Modifiers::none());
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let roots = app
            .session
            .project()
            .page(page)
            .unwrap()
            .size(desktop)
            .unwrap()
            .document_source()
            .unwrap()
            .layer_index()
            .unwrap()
            .roots()
            .to_vec();
        assert_eq!(
            roots,
            vec![c, a, img_id, b],
            "reordering newly inserted root image alongside wrapped siblings must succeed (err={:?})",
            app.error
        );
    });

    let mut legacy_project = Project::new(
        "DES-359 Cross-Wrapper".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let lp = legacy_project.home_page_id;
    let ls = legacy_project.pages[0].base_size_id();
    let grp = Uuid::from_u128(0x3590_0010);
    let stray_img = Uuid::from_u128(0x3590_0011);
    legacy_project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(
                r#"<body><div class="desegnos-page"><div data-d="{grp}" class="g">G</div></div><img data-d="{stray_img}" class="i" src="" alt="Logo"/></body>"#
            ),
            css: ".g,.i { position: absolute; width: 100px; height: 60px; }".into(),
            js: String::new(),
        }
        .into(),
    ));
    let mut editor2 = HeadlessEditor::mount(cx, size(px(1280.), px(840.)), Some(legacy_project));
    editor2.visual.update_window_entity(&editor2.view, |app, _, cx| {
        app.dock_layout.layers_collapsed = false;
        app.dock_layout.properties_collapsed = true;
        app.boundary = Some((lp, ls));
        cx.notify();
    });
    editor2.settle();
    let r_img = editor2.expect_bounds(&format!("layer-select-{stray_img}"));
    let r_grp = editor2.expect_bounds(&format!("layer-select-{grp}"));
    let s3 = point(r_img.origin.x + r_img.size.width * 0.5, r_img.origin.y + r_img.size.height * 0.5);
    let m3 = point(s3.x, s3.y + px(12.));
    let d3 = point(r_grp.origin.x + r_grp.size.width * 0.5, r_grp.origin.y + r_grp.size.height * 0.85);
    editor2.visual.simulate_mouse_down(s3, MouseButton::Left, Modifiers::none());
    editor2.visual.simulate_mouse_move(m3, Some(MouseButton::Left), Modifiers::none());
    editor2.visual.simulate_mouse_move(d3, Some(MouseButton::Left), Modifiers::none());
    editor2.visual.simulate_mouse_up(d3, MouseButton::Left, Modifiers::none());
    editor2.settle();
    editor2.visual.update_window_entity(&editor2.view, |app, _, _| {
        let roots = app
            .session
            .project()
            .page(lp)
            .unwrap()
            .size(ls)
            .unwrap()
            .document_source()
            .unwrap()
            .layer_index()
            .unwrap()
            .roots()
            .to_vec();
        assert_eq!(
            roots,
            vec![stray_img, grp],
            "reordering already-saved stray root image below wrapped group must succeed (err={:?})",
            app.error
        );
    });
}

#[gpui::test]
fn des360_pattern_colour_hover_previews_on_canvas_and_reverts_on_escape(cx: &mut TestAppContext) {
    let dot_id = Uuid::from_u128(0x3600_0001);
    let mut project = Project::new(
        "DES-360 Pattern Preview".into(),
        desegnos_core::Viewport { width: 1440, height: 900 },
        Appearance::Light,
    )
    .expect("project");
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(r#"<main><div data-d="{dot_id}" class="dot-grid"></div></main>"#),
            css: ".dot-grid { position: absolute; left: 0; top: 0; width: 400px; height: 300px; background-image: radial-gradient(circle, #2c2c2c 1.5px, transparent 1.5px); background-size: 32px 32px; }".into(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(840.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page, dot_id, desktop));
        app.boundary = Some((page, desktop));
        cx.notify();
    });
    editor.settle();

    let rev_before = editor.revision();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        let picker = app
            .fields
            .pickers
            .get("property-pattern-colour")
            .expect("property-pattern-colour picker must be mounted")
            .state
            .clone();
        picker.update(cx, |_state, cx| {
            cx.emit(gpui_component::color_picker::ColorPickerEvent::Hover(Some(
                Some(super::property_colour::colour_hsla("#ff5500").unwrap()),
            )));
        });
    });
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(app.session.project().revision, rev_before, "hover must not mutate committed project");
        assert!(app.colour_hover_preview, "hover must enable colour_hover_preview");
        let preview = app
            .display_project
            .as_ref()
            .expect("hovering Pattern colour must set display_project for live canvas preview");
        let css = &preview
            .page(page)
            .unwrap()
            .size(desktop)
            .unwrap()
            .code()
            .unwrap()
            .css;
        assert!(
            css.contains("#ff5500") || css.contains("#f50"),
            "preview CSS must contain hovered pattern colour #ff5500: {css}"
        );
    });

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        let picker = app
            .fields
            .pickers
            .get("property-pattern-colour")
            .expect("property-pattern-colour picker must be mounted")
            .state
            .clone();
        picker.update(cx, |_state, cx| {
            cx.emit(gpui_component::color_picker::ColorPickerEvent::Hover(None));
        });
    });
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(!app.colour_hover_preview, "Hover(None) must clear colour_hover_preview");
        assert!(app.display_project.is_none(), "Hover(None) must restore original canvas without preview");
        assert_eq!(app.session.project().revision, rev_before);
    });
}

#[gpui::test]
fn des361_transform_crop_mode_crops_image_with_live_preview_commit_reset_and_undo(
    cx: &mut TestAppContext,
) {
    let img_id = Uuid::from_u128(0x3610_0001);
    let mut project = Project::new(
        "DES-361 Quick Crop".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    let svg_bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 100"><rect width="200" height="100" fill="#2563eb"/></svg>"##;
    let pic = desegnos_core::PictureData::from_bytes("image/svg+xml", svg_bytes.to_vec()).unwrap();
    let pic_id = pic.content_id();
    project.pictures.insert(pic_id, pic);
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(r#"<main><img data-d="{img_id}" class="photo" src="assets/{pic_id}.svg" alt="Photo"/></main>"#),
            css: ".photo { position: absolute; left: 100px; top: 100px; width: 200px; height: 100px; object-fit: contain; }".into(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(840.)), Some(project));
    let quad = super::scene_quad::SceneQuad {
        local_size: (200.0, 100.0),
        corners: [(100.0, 100.0), (300.0, 100.0), (300.0, 200.0), (100.0, 200.0)],
        matrix: [1.0, 0.0, 0.0, 1.0, 100.0, 100.0],
        self_linear: [1.0, 0.0, 0.0, 1.0],
        origin_frac: (0.5, 0.5),
        basis_exact: true,
        inner_origin_offset: Some((0.0, 0.0)),
        own_origin_shift: Some((0.0, 0.0)),
        containing_origin: Some((0.0, 0.0)),
        eligibility: super::scene_quad::PickEligibility::Pickable,
        paint_rank: 1,
        free_sibling_group: None,
    };

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.cef_canvas.seed_live_quad_for_test((page, desktop), img_id, quad.clone());
        app.selected = Some((page, img_id, desktop));
        app.boundary = Some((page, desktop));
        app.camera = [120., 120., 1.];
        app.activate_artwork_tool();
        cx.notify();
    });
    editor.settle();

    let _ = editor.expect_bounds("transform-mode-crop");
    editor.click("transform-mode-crop");
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(app.artwork_mode, super::artwork_transform::Mode::Crop);
    });

    let right_edge_screen = point(px(120. + 300.), px(120. + 150.));
    let dragged_screen = point(px(120. + 260.), px(120. + 150.));
    let rev_before = editor.revision();

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        assert!(app.begin_artwork_drag(right_edge_screen, cx));
        assert!(app.move_artwork_drag(dragged_screen, false, false, cx));
        let preview = app
            .web_preview_css
            .as_ref()
            .map(|(_, css)| css.as_str())
            .unwrap_or("");
        assert!(
            preview.contains("clip-path:inset(0% 20% 0% 0%)"),
            "live crop preview CSS must inject inset(0% 20% 0% 0%), got: {preview}"
        );
        assert_eq!(app.session.project().revision, rev_before);
    });
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        assert!(app.finish_artwork_drag(dragged_screen, false, false, window, cx));
    });
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(app.web_preview_css.is_none(), "preview CSS must clear on commit");
        let css = &app
            .session
            .project()
            .page(page)
            .unwrap()
            .size(desktop)
            .unwrap()
            .code()
            .unwrap()
            .css;
        assert!(
            css.contains("clip-path") && css.contains("inset(0% 20% 0% 0%)"),
            "committed CSS must contain clip-path: inset(0% 20% 0% 0%): {css}"
        );
    });

    let _ = editor.expect_bounds("transform-crop-reset");
    editor.click("transform-crop-reset");
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let hit = app.hit_for_target((page, img_id, desktop)).cloned().unwrap();
        assert!(
            !app.read_artwork_crop_inset(&hit).0.is_cropped(),
            "Reset must clear crop inset"
        );
    });
}

#[gpui::test]
fn des362_request_retry_button_resends_failed_request_without_duplicating_turn(
    cx: &mut TestAppContext,
) {
    let project = Project::new(
        "DES-362 Retry".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));
    let (project_id, page_id, size_id, elem_id, owner_id, run_id) =
        editor.visual.update_window_entity(&editor.view, |app, _, cx| {
            let project_id = app.session.project().id;
            let page_id = app.session.project().pages[0].id;
            let size_id = app.session.project().pages[0].sizes[0].id;
            let elem_id = app.hits.first().map(|h| h.element.id).unwrap_or_else(Uuid::new_v4);
            let owner_id = Uuid::new_v4();
            let run_id = Uuid::new_v4();
            app.workspace["requestOwner"] = json!(owner_id);
            app.cache.insert(
                "inline-edit".into(),
                json!({
                    "runId": run_id,
                    "threadId": run_id,
                    "projectId": project_id,
                    "owner": owner_id,
                    "status": "applied",
                    "changed": true,
                    "error": null,
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [elem_id],
                    "generationMode": "element",
                    "history": [
                        {"role": "user", "text": "Change background to deep blue"},
                        {"role": "assistant", "text": "Done."}
                    ]
                }),
            );
            cx.notify();
            (project_id, page_id, size_id, elem_id, owner_id, run_id)
        });
    editor.settle();
    assert!(
        editor.bounds("inline-edit-retry").is_none(),
        "Retry button must not appear on succeeded requests without errors"
    );

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.cache.insert(
            "inline-edit".into(),
            json!({
                "runId": run_id,
                "threadId": run_id,
                "projectId": project_id,
                "owner": owner_id,
                "status": "failed",
                "error": "AI provider returned HTTP 503 Service Unavailable.",
                "pageId": page_id,
                "sizeId": size_id,
                "areaRect": null,
                "elementIds": [elem_id],
                "pointerIds": [],
                "generationMode": "element",
                "variations": [],
                "variationCount": 3,
                "history": [
                    {"role": "user", "text": "Make the card rounded"},
                    {"role": "assistant", "text": "Updated border-radius."},
                    {"role": "user", "text": "Change background to deep blue"}
                ]
            }),
        );
        cx.notify();
    });
    editor.settle();

    let _ = editor.expect_bounds("inline-edit-retry");
    editor.click("inline-edit-retry");
    editor.settle();

    let calls = editor.calls();
    let retry_call = calls
        .iter()
        .rev()
        .find(|(cmd, _)| cmd == "start_inline_edit")
        .expect("clicking Retry on failed request card must invoke start_inline_edit");
    assert_eq!(retry_call.1["projectId"], json!(project_id));
    assert_eq!(retry_call.1["pageId"], json!(page_id));
    assert_eq!(retry_call.1["sizeId"], json!(size_id));
    assert_eq!(retry_call.1["elementIds"], json!([elem_id]));
    assert_eq!(retry_call.1["expectedOwner"], json!(owner_id));
    assert_eq!(retry_call.1["generationMode"], json!("element"));
    assert_eq!(retry_call.1["prompt"], json!("Change background to deep blue"));
    assert_eq!(retry_call.1["variations"], json!(3));
    assert_eq!(retry_call.1["retryThreadId"], json!(run_id));
    let prior = retry_call.1["history"]
        .as_array()
        .expect("prior history must be preserved");
    assert_eq!(prior.len(), 2);
    assert_eq!(prior[0]["text"], json!("Make the card rounded"));
    assert_eq!(prior[1]["text"], json!("Updated border-radius."));

    let calls_before_space = editor
        .calls()
        .into_iter()
        .filter(|(cmd, _)| cmd == "start_inline_edit")
        .count();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.cache.insert(
            "inline-edit".into(),
            json!({
                "runId": run_id,
                "threadId": run_id,
                "projectId": project_id,
                "owner": owner_id,
                "status": "failed",
                "changed": false,
                "error": "Still rate limited",
                "pageId": page_id,
                "sizeId": size_id,
                "areaRect": null,
                "elementIds": [elem_id],
                "pointerIds": [],
                "generationMode": "element",
                "variations": [],
                "variationCount": 3,
                "history": [
                    {"role": "user", "text": "Make the card rounded"},
                    {"role": "assistant", "text": "Updated border-radius."},
                    {"role": "user", "text": "Change background to deep blue"}
                ]
            }),
        );
        cx.notify();
    });
    editor.settle();
    editor.visual.simulate_keystrokes("space");
    editor.settle();
    let calls_after_space = editor
        .calls()
        .into_iter()
        .filter(|(cmd, _)| cmd == "start_inline_edit")
        .count();
    assert_eq!(
        calls_after_space,
        calls_before_space + 1,
        "pressing Space after clicking floating Retry must preserve focus and retry again"
    );

    let history_entry_id = Uuid::new_v4();
    let history_args = json!({
        "projectId": project_id,
        "requestId": history_entry_id,
        "owner": owner_id,
    });
    let history_detail = json!({
        "requestId": history_entry_id,
        "threadId": history_entry_id,
        "projectId": project_id,
        "owner": owner_id,
        "status": "failed",
        "error": "API key missing",
        "pageId": page_id,
        "sizeId": size_id,
        "elementIds": [elem_id],
        "pointerIds": [],
        "generationMode": "element",
        "variationCount": 3,
        "history": [
            {"role": "user", "text": "Make 3 options"}
        ]
    });
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.cache.remove("inline-edit");
        app.panel = Some("generation");
        app.cache.insert("request-history-selection".into(), history_args.clone());
        app.cache.insert("get_request_history_entry".into(), history_detail.clone());
        cx.notify();
    });
    editor.settle();
    let _ = editor.expect_bounds("request-history-retry");
    let reply_field = format!("request-history-reply:{history_entry_id}");
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let input_handle = app
            .fields
            .state(&reply_field, "", super::FieldMode::Multiline, window, cx)
            .read(cx)
            .focus_handle(cx);
        window.focus(&input_handle);
    });
    editor.settle();
    editor.visual.simulate_keystrokes("shift-tab");
    editor.settle();
    let retry_focused = editor.visual.update_window_entity(&editor.view, |app, window, _| {
        app.panel_button_focus_handle("request-history-retry")
            .is_some_and(|h| h.is_focused(window))
    });
    assert!(
        retry_focused,
        "Shift+Tab from History reply field must focus Retry instead of bypassing it to Send reply"
    );
    let calls_before_enter = editor
        .calls()
        .into_iter()
        .filter(|(cmd, _)| cmd == "start_inline_edit")
        .count();
    editor.visual.simulate_keystrokes("enter");
    editor.settle();
    let calls_after_enter = editor
        .calls()
        .into_iter()
        .filter(|(cmd, _)| cmd == "start_inline_edit")
        .count();
    assert_eq!(
        calls_after_enter,
        calls_before_enter + 1,
        "pressing Enter on focused History Retry must invoke start_inline_edit"
    );

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.cache.remove("inline-edit");
        app.cache.remove("reply-failed-saved-view");
        app.cache.insert(
            "reply_to_request_history_entry-error".into(),
            json!("Temporary pre-dispatch reply error"),
        );
        app.cache.insert(
            "last-request-history-reply-args".into(),
            json!({
                "projectId": project_id,
                "requestId": history_entry_id,
                "owner": owner_id,
                "prompt": "Use teal instead.",
                "generationMode": "element",
            }),
        );
        let input = app.fields.state(&reply_field, "", super::FieldMode::Multiline, window, cx);
        input.update(cx, |s, cx| s.set_value("Edited unrelated draft", window, cx));
        cx.notify();
    });
    editor.settle();
    let _ = editor.expect_bounds("request-history-reply-retry");
    editor.visual.update_window_entity(&editor.view, |app, window, _| {
        let h = app
            .panel_button_focus_handle("request-history-reply-retry")
            .expect("reply retry focus handle");
        window.focus(&h);
    });
    editor.settle();
    editor.visual.simulate_keystrokes("space");
    editor.settle();
    let pre_dispatch_reply = editor
        .calls()
        .into_iter()
        .rev()
        .find(|(cmd, _)| cmd == "reply_to_request_history_entry")
        .expect("pressing Space on pre-dispatch failed reply Retry must invoke reply_to_request_history_entry");
    assert_eq!(
        pre_dispatch_reply.1["prompt"],
        json!("Use teal instead."),
        "pre-dispatch failed reply Retry must resend the exact submitted prompt, not a later edited draft"
    );

    let reply_calls_before_saved_retry = editor
        .calls()
        .into_iter()
        .filter(|(cmd, _)| cmd == "reply_to_request_history_entry")
        .count();
    let start_calls_before_saved_retry = editor
        .calls()
        .into_iter()
        .filter(|(cmd, _)| cmd == "start_inline_edit")
        .count();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.cache.remove("inline-edit");
        app.cache.insert(
            "reply_to_request_history_entry-error".into(),
            json!("Add an API key in Settings before asking AI."),
        );
        app.cache.insert(
            "reply-failed-saved-view".into(),
            json!({
                "runId": Uuid::new_v4(),
                "threadId": history_entry_id,
                "projectId": project_id,
                "owner": owner_id,
                "status": "failed",
                "error": "Add an API key in Settings before asking AI.",
                "pageId": page_id,
                "sizeId": size_id,
                "areaRect": null,
                "elementIds": [elem_id],
                "pointerIds": [],
                "generationMode": "element",
                "variationCount": 1,
                "history": [
                    {"role": "user", "text": "Make 3 options"},
                    {"role": "user", "text": "Use teal instead."}
                ]
            }),
        );
        cx.notify();
    });
    editor.settle();
    editor.click("request-history-reply-retry");
    editor.settle();
    let reply_calls_after_saved_retry = editor
        .calls()
        .into_iter()
        .filter(|(cmd, _)| cmd == "reply_to_request_history_entry")
        .count();
    assert_eq!(
        reply_calls_after_saved_retry, reply_calls_before_saved_retry,
        "retrying an already-recorded failed reply must NOT call reply_to_request_history_entry and duplicate the turn"
    );
    let saved_retry_calls: Vec<_> = editor
        .calls()
        .into_iter()
        .filter(|(cmd, _)| cmd == "start_inline_edit")
        .collect();
    assert_eq!(saved_retry_calls.len(), start_calls_before_saved_retry + 1);
    let last_retry = &saved_retry_calls.last().unwrap().1;
    assert_eq!(last_retry["retryThreadId"], json!(history_entry_id));
    assert_eq!(last_retry["prompt"], json!("Use teal instead."));
    assert_eq!(last_retry["history"].as_array().unwrap().len(), 1);
    assert_eq!(last_retry["history"][0]["text"], json!("Make 3 options"));

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.cache.remove("inline-edit");
        app.cache.insert(
            "reply-failed-saved-view".into(),
            json!({
                "runId": Uuid::new_v4(),
                "threadId": history_entry_id,
                "projectId": project_id,
                "owner": owner_id,
                "status": "failed",
                "changed": false,
                "error": "No API key configured for Anthropic.",
                "pageId": page_id,
                "sizeId": size_id,
                "elementIds": [],
                "generationMode": "page",
                "variationCount": 1,
                "history": [
                    {"role": "user", "text": "Make 3 options"},
                    {"role": "user", "text": "Use teal instead."}
                ]
            }),
        );
        app.cache.insert(
            "reply_to_request_history_entry-error".into(),
            json!("No API key configured for Anthropic."),
        );
        cx.notify();
    });
    editor.settle();
    editor.visual.simulate_keystrokes("space");
    editor.settle();
    let reply_calls_after_space_retry = editor
        .calls()
        .into_iter()
        .filter(|(cmd, _)| cmd == "reply_to_request_history_entry")
        .count();
    assert_eq!(
        reply_calls_after_space_retry, reply_calls_before_saved_retry,
        "pressing Space on restored footer Retry focus must still route via start_inline_edit without duplicating the turn"
    );
    let saved_retry_calls_after_space: Vec<_> = editor
        .calls()
        .into_iter()
        .filter(|(cmd, _)| cmd == "start_inline_edit")
        .collect();
    assert_eq!(saved_retry_calls_after_space.len(), start_calls_before_saved_retry + 2);
    let second_retry = &saved_retry_calls_after_space.last().unwrap().1;
    assert_eq!(second_retry["retryThreadId"], json!(history_entry_id));
    assert_eq!(second_retry["prompt"], json!("Use teal instead."));
    assert_eq!(second_retry["history"].as_array().unwrap().len(), 1);
}

#[gpui::test]
fn des363_review_conflict_displays_summary_and_offers_retry(cx: &mut TestAppContext) {
    let project = Project::new(
        "DES-363 Review".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));
    let (project_id, page_id, size_id, owner_id, run_id) =
        editor.visual.update_window_entity(&editor.view, |app, _, cx| {
            let project_id = app.session.project().id;
            let page_id = app.session.project().pages[0].id;
            let size_id = app.session.project().pages[0].sizes[0].id;
            let owner_id = Uuid::new_v4();
            let run_id = Uuid::new_v4();
            app.workspace["requestOwner"] = json!(owner_id);
            app.cache.insert(
                "inline-edit".into(),
                json!({
                    "runId": run_id,
                    "threadId": run_id,
                    "projectId": project_id,
                    "owner": owner_id,
                    "status": "review",
                    "changed": false,
                    "summary": "Review the conflicting changes.",
                    "conflicts": [
                        {
                            "target": "styles.css",
                            "summary": "Your edits changed height while the AI was working."
                        }
                    ],
                    "proposedLayouts": [
                        {
                            "pageId": page_id,
                            "sizeId": size_id,
                            "pageName": "Page 1",
                            "sizeName": "Desktop",
                            "html": "<main><div class=\"split\">Split</div></main>",
                            "css": ".split { height: 5400px; }",
                            "js": ""
                        }
                    ],
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [],
                    "generationMode": "global",
                    "history": [
                        {"role": "user", "text": "split the pages for easier editing"},
                        {"role": "assistant", "text": "Review the conflicting changes."}
                    ]
                }),
            );
            cx.notify();
            (project_id, page_id, size_id, owner_id, run_id)
        });
    editor.settle();

    let _ = editor.expect_bounds("inline-conflicts-toggle");
    let _ = editor.expect_bounds("inline-conflicts-list");
    let _ = editor.expect_bounds("inline-proposed-code-toggle");
    editor.click("inline-proposed-code-toggle");
    editor.settle();
    let _ = editor.expect_bounds("inline-proposed-code-list");
    let _ = editor.expect_bounds("inline-edit-override");
    editor.click("inline-edit-override");
    editor.settle();
    let override_call = editor
        .calls()
        .into_iter()
        .rev()
        .find(|(cmd, _)| cmd == "apply_inline_proposed_code")
        .expect("clicking Apply anyway must invoke apply_inline_proposed_code");
    assert_eq!(override_call.1["projectId"], json!(project_id));
    assert_eq!(override_call.1["threadId"], json!(run_id));
    assert_eq!(override_call.1["layouts"][0]["css"], json!(".split { height: 5400px; }"));

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.cache.insert(
            "inline-edit".into(),
            json!({
                "runId": run_id,
                "threadId": run_id,
                "projectId": project_id,
                "owner": owner_id,
                "status": "review",
                "changed": false,
                "summary": "Review the conflicting changes.",
                "conflicts": [
                    {
                        "target": "styles.css",
                        "summary": "Your edits changed height while the AI was working."
                    }
                ],
                "pageId": page_id,
                "sizeId": size_id,
                "elementIds": [],
                "generationMode": "global",
                "history": [
                    {"role": "user", "text": "split the pages for easier editing"},
                    {"role": "assistant", "text": "Review the conflicting changes."}
                ]
            }),
        );
        cx.notify();
    });
    editor.settle();
    let _ = editor.expect_bounds("inline-edit-retry");
    editor.click("inline-edit-retry");
    editor.settle();

    let calls = editor.calls();
    let retry_call = calls
        .iter()
        .rev()
        .find(|(cmd, _)| cmd == "start_inline_edit")
        .expect("clicking Retry on unapplied review card must invoke start_inline_edit");
    assert_eq!(retry_call.1["projectId"], json!(project_id));
    assert_eq!(retry_call.1["pageId"], json!(page_id));
    assert_eq!(retry_call.1["sizeId"], json!(size_id));
    assert_eq!(retry_call.1["expectedOwner"], json!(owner_id));
    assert_eq!(retry_call.1["retryThreadId"], json!(run_id));
    assert_eq!(retry_call.1["prompt"], json!("split the pages for easier editing"));
    assert!(retry_call.1["history"].is_null());
}

#[gpui::test]
fn des365_settings_mcp_panel_shows_status_toggles_and_copies_configs(cx: &mut TestAppContext) {
    let project = Project::new(
        "DES-365 MCP Settings".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.open_settings(SettingsSection::Mcp, cx);
    });
    editor.settle();

    let _ = editor.expect_bounds("mcp-toggle-enabled");
    let _ = editor.expect_bounds("mcp-copy-stdio-config");
    let _ = editor.expect_bounds("mcp-copy-http-config");
    let _ = editor.expect_bounds("mcp-rotate-token");

    editor.click("mcp-rotate-token");
    editor.settle();
    assert!(
        editor.calls().iter().any(|(cmd, _)| cmd == "rotate_mcp_token"),
        "clicking Regenerate token must invoke rotate_mcp_token"
    );

    editor.click("mcp-toggle-enabled");
    editor.settle();
    let toggle_call = editor
        .calls()
        .into_iter()
        .rev()
        .find(|(cmd, _)| cmd == "set_mcp_enabled")
        .expect("clicking Disable MCP must invoke set_mcp_enabled");
    assert_eq!(toggle_call.1["enabled"], json!(false));
}

#[gpui::test]
fn des367_request_history_hides_canvas_request_boxes_and_restores_active_controls_on_close(
    cx: &mut TestAppContext,
) {
    let project = Project::new(
        "DES-367 Single Request Box".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));
    let (project_id, page_id, size_id, elem_id, owner_id, thread_id, run_id) =
        editor.visual.update_window_entity(&editor.view, |app, _, cx| {
            let project_id = app.session.project().id;
            let page_id = app.session.project().pages[0].id;
            let size_id = app.session.project().pages[0].sizes[0].id;
            let elem_id = app.hits.first().map(|h| h.element.id).unwrap_or_else(Uuid::new_v4);
            let owner_id = Uuid::new_v4();
            let thread_id = Uuid::new_v4();
            let run_id = Uuid::new_v4();
            app.workspace["requestOwner"] = json!(owner_id);
            app.panel = Some("generation");
            app.cache.insert(
                "request-history-selection".into(),
                json!({
                    "projectId": project_id,
                    "requestId": thread_id,
                    "owner": owner_id,
                }),
            );
            app.cache.insert(
                "get_request_history_entry".into(),
                json!({
                    "requestId": thread_id,
                    "threadId": thread_id,
                    "projectId": project_id,
                    "owner": owner_id,
                    "status": "working",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [elem_id],
                    "generationMode": "element",
                    "history": [{"role": "user", "text": "Refine card layout"}]
                }),
            );
            app.cache.insert(
                "inline-edit".into(),
                json!({
                    "runId": run_id,
                    "threadId": thread_id,
                    "projectId": project_id,
                    "owner": owner_id,
                    "status": "working",
                    "step": "Thinking…",
                    "pageId": page_id,
                    "sizeId": size_id,
                    "elementIds": [elem_id],
                    "generationMode": "element",
                    "history": [{"role": "user", "text": "Refine card layout"}]
                }),
            );
            cx.notify();
            (project_id, page_id, size_id, elem_id, owner_id, thread_id, run_id)
        });
    editor.settle();
    assert!(
        editor.bounds("inline-edit-cancel").is_none(),
        "floating inline request box must be hidden while Request History is open"
    );
    let _ = editor.expect_bounds("request-history-cancel");
    editor.click("request-history-cancel");
    editor.settle();
    let cancel_call = editor
        .calls()
        .into_iter()
        .rev()
        .find(|(cmd, _)| cmd == "cancel_inline_edit")
        .expect("clicking Cancel in Request History must invoke cancel_inline_edit");
    assert_eq!(cancel_call.1["runId"], json!(run_id));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.error = None;
        cx.notify();
    });
    editor.settle();

    editor.click("close-panel");
    editor.settle();
    let _ = editor.expect_bounds("inline-edit-cancel");

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.panel = Some("generation");
        app.cache.insert("inline-started-from-history".into(), json!(thread_id));
        app.cache.insert(
            "inline-edit".into(),
            json!({
                "runId": run_id,
                "threadId": thread_id,
                "projectId": project_id,
                "owner": owner_id,
                "status": "applied",
                "changed": true,
                "pageId": page_id,
                "sizeId": size_id,
                "elementIds": [elem_id],
                "generationMode": "element",
                "history": [
                    {"role": "user", "text": "Refine card layout"},
                    {"role": "assistant", "text": "Updated."}
                ]
            }),
        );
        cx.notify();
    });
    editor.settle();
    assert!(editor.bounds("inline-edit-keep").is_none());
    editor.click("close-panel");
    editor.settle();
    assert!(
        editor.bounds("inline-edit-keep").is_none(),
        "closing Request History after a settled History-initiated run must not pop up a duplicate floating box"
    );
}

#[gpui::test]
fn des368_single_cursor_suppresses_custom_tool_cursor_over_toolbar_request_box_and_panels(
    cx: &mut TestAppContext,
) {
    let project = Project::new(
        "DES-368 Single Cursor".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));
    let (page_id, size_id, elem_id) =
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            let page_id = app.session.project().pages[0].id;
            let size_id = app.session.project().pages[0].sizes[0].id;
            let elem_id = app.hits.first().map(|h| h.element.id).unwrap_or_else(Uuid::new_v4);
            (page_id, size_id, elem_id)
        });

    let req_btn_bounds = editor.expect_bounds("tool-request");
    let req_btn_center = point(
        req_btn_bounds.origin.x + req_btn_bounds.size.width * 0.5,
        req_btn_bounds.origin.y + req_btn_bounds.size.height * 0.5,
    );
    editor.visual.simulate_mouse_move(req_btn_center, None, Modifiers::none());
    editor.click("tool-request");
    editor.settle();
    let (tool, cursor, painted_over_toolbar) =
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            (app.tool, app.canvas_cursor(), app.custom_cursor_painted.get())
        });
    assert_eq!(tool, "request");
    assert_eq!(cursor, CursorStyle::None);
    assert!(
        !painted_over_toolbar,
        "custom tool cursor must NOT paint over the left toolbar while OS cursor is visible"
    );

    let open_canvas_pt = point(px(500.), px(400.));
    editor.visual.simulate_mouse_move(open_canvas_pt, None, Modifiers::none());
    editor.settle();
    let painted_over_canvas =
        editor.visual.update_window_entity(&editor.view, |app, _, _| app.custom_cursor_painted.get());
    assert!(
        painted_over_canvas,
        "custom tool cursor must paint over empty canvas when OS cursor is CursorStyle::None"
    );

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.request_draft = Some(RequestDraft {
            targets: vec![desegnos_core::RequestTarget::Element {
                page: page_id,
                size: Some(size_id),
                id: elem_id,
            }],
            area: None,
        });
        cx.notify();
    });
    editor.settle();
    let move_bounds = editor.expect_bounds("request-draft-move");
    let over_request_card = point(
        move_bounds.origin.x + move_bounds.size.width * 0.5,
        move_bounds.origin.y + px(40.),
    );
    editor.visual.simulate_mouse_move(over_request_card, None, Modifiers::none());
    editor.settle();
    let painted_over_request =
        editor.visual.update_window_entity(&editor.view, |app, _, _| app.custom_cursor_painted.get());
    assert!(
        !painted_over_request,
        "custom tool cursor must NOT paint over the Request composer box while OS cursor is visible"
    );

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.request_draft = None;
        app.panel = Some("generation");
        cx.notify();
    });
    editor.settle();
    let close_bounds = editor.expect_bounds("close-panel");
    let over_panel = point(
        close_bounds.origin.x - px(40.),
        close_bounds.origin.y + px(80.),
    );
    editor.visual.simulate_mouse_move(over_panel, None, Modifiers::none());
    editor.settle();
    let painted_over_panel =
        editor.visual.update_window_entity(&editor.view, |app, _, _| app.custom_cursor_painted.get());
    assert!(
        !painted_over_panel,
        "custom tool cursor must NOT paint over a floating panel while OS cursor is visible"
    );

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.panel = None;
        app.artwork_hover = Some(super::artwork_transform::Pointer::Rotate(45.));
        app.set_tool("select");
        cx.notify();
    });
    editor.settle();
    let (hover_cleared, painted_on_select) =
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            (app.artwork_hover.is_none(), app.custom_cursor_painted.get())
        });
    assert!(hover_cleared, "switching tools must clear stale artwork_hover rotation cursor");
    assert!(!painted_on_select);
}

#[gpui::test]
fn des371_bottom_bar_mcp_toggle_syncs_settings_keyboard_narrow_and_failure(
    cx: &mut TestAppContext,
) {
    let project = Project::new(
        "DES-371 Bottom Bar MCP".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));
    editor.settle();

    let code_bounds = editor.expect_bounds("status-code");
    let grid_bounds = editor.expect_bounds("status-grid");
    let mcp_bounds = editor.expect_bounds("status-mcp");
    let save_bounds = editor.expect_bounds("status-save");
    assert!(code_bounds.right() < grid_bounds.left());
    assert!(grid_bounds.right() < mcp_bounds.left());
    assert!(mcp_bounds.right() < save_bounds.left());
    assert!(save_bounds.right() <= px(1280.));

    let rev_before = editor
        .visual
        .update_window_entity(&editor.view, |app, _, _| app.session.project().revision);

    editor.click("status-mcp");
    editor.settle();
    let (running, rev_after, dirty, busy) =
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            (
                app.cache.get("mcp-settings").is_some_and(|v| v["running"] == true),
                app.session.project().revision,
                app.workspace["dirty"] == true,
                app.native_busy,
            )
        });
    assert!(!running);
    assert_eq!(rev_after, rev_before);
    assert!(!dirty);
    assert!(!busy);

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.open_settings(SettingsSection::Mcp, cx);
    });
    editor.settle();
    editor.click("mcp-toggle-enabled");
    editor.settle();
    let running_after_settings = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        app.cache.get("mcp-settings").is_some_and(|v| v["running"] == true)
    });
    assert!(running_after_settings);

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.panel = None;
        let handle = app
            .fields
            .segment_focus
            .get("status-btn:status-mcp")
            .cloned()
            .expect("status-mcp focus handle");
        window.focus(&handle);
        cx.notify();
    });
    editor.settle();
    editor.visual.simulate_keystrokes("space");
    editor.settle();
    let after_space = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        app.cache.get("mcp-settings").is_some_and(|v| v["running"] == true)
    });
    assert!(!after_space);

    editor.visual.simulate_keystrokes("enter");
    editor.settle();
    let after_enter = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        app.cache.get("mcp-settings").is_some_and(|v| v["running"] == true)
    });
    assert!(after_enter);

    editor.click("status-code");
    editor.settle();
    let (code_open, still_running) = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        (
            app.code.open,
            app.cache.get("mcp-settings").is_some_and(|v| v["running"] == true),
        )
    });
    assert!(code_open);
    assert!(still_running);

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.code.open = false;
        let (_, rx) = std::sync::mpsc::channel();
        app.pending.push(Pending {
            command: "set_mcp_enabled".into(),
            project: None,
            workspace_scope: None,
            started: Instant::now(),
            args: json!({ "enabled": false }),
            preview: None,
            reply: rx,
        });
        cx.notify();
    });
    editor.settle();
    let calls_before_busy_click = editor
        .calls()
        .iter()
        .filter(|(cmd, _)| cmd == "set_mcp_enabled")
        .count();
    editor.click("status-mcp");
    editor.settle();
    let calls_after_busy_click = editor
        .calls()
        .iter()
        .filter(|(cmd, _)| cmd == "set_mcp_enabled")
        .count();
    assert_eq!(calls_after_busy_click, calls_before_busy_click);

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.pending.retain(|p| p.command != "set_mcp_enabled");
        cx.notify();
    });
    editor.settle();
    editor.click("status-mcp");
    editor.settle();

    editor.state.lock().unwrap().mcp_fail_next =
        Some("Desegnos could not bind a localhost port for the MCP server.".into());
    editor.click("status-mcp");
    editor.settle();
    let (running_after_fail, surfaced_err, busy_after_fail) =
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            (
                app.cache.get("mcp-settings").is_some_and(|v| v["running"] == true),
                app.error.clone(),
                app.native_busy,
            )
        });
    assert!(!running_after_fail);
    assert!(surfaced_err.as_deref().is_some_and(|e| e.contains("MCP")));
    assert!(!busy_after_fail);

    editor.state.lock().unwrap().mcp_fail_rpc_next =
        Some("Could not persist MCP settings.".into());
    editor.click("status-mcp");
    editor.settle();
    let (running_after_rpc_err, cached_err, surfaced_rpc_err) =
        editor.visual.update_window_entity(&editor.view, |app, _, _| {
            (
                app.cache.get("mcp-settings").is_some_and(|v| v["running"] == true),
                app.cache
                    .get("mcp-settings-error")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                app.error.clone(),
            )
        });
    assert!(!running_after_rpc_err);
    assert_eq!(cached_err.as_deref(), Some("Could not persist MCP settings."));
    assert_eq!(surfaced_rpc_err.as_deref(), Some("Could not persist MCP settings."));

    let narrow_project = Project::new(
        "DES-371 Narrow".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Light,
    )
    .expect("project");
    let mut narrow = HeadlessEditor::mount(cx, size(px(820.), px(720.)), Some(narrow_project));
    narrow.settle();
    let n_code = narrow.expect_bounds("status-code");
    let n_grid = narrow.expect_bounds("status-grid");
    let n_mcp = narrow.expect_bounds("status-mcp");
    let n_save = narrow.expect_bounds("status-save");
    assert!(n_code.left() >= px(0.));
    assert!(n_code.right() < n_grid.left());
    assert!(n_grid.right() < n_mcp.left());
    assert!(n_mcp.right() < n_save.left());
    assert!(n_save.right() <= px(820.));
}

#[gpui::test]
fn des373_mcp_ui_bridge_observes_and_drives_selection_viewport_panels_and_tools(
    cx: &mut TestAppContext,
) {
    let (project, page_id, size_id, _, elem_id, _) = canonical_two_layout_project();
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(800.)), Some(project));
    editor.settle();

    let rev_before = editor
        .visual
        .update_window_entity(&editor.view, |app, _, _| app.session.project().revision);

    let initial = editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.handle_mcp_ui_request("observe_editor", json!({}), window, cx)
            .expect("observe_editor")
    });
    assert_eq!(initial["home"], false);
    assert_eq!(initial["tool"], "select");
    assert_eq!(initial["selection"]["count"], 0);

    let selected = editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.handle_mcp_ui_request(
            "navigate_and_select",
            json!({
                "action": "select_ids",
                "pageId": page_id,
                "sizeId": size_id,
                "elementIds": [elem_id],
            }),
            window,
            cx,
        )
        .expect("select_ids")
    });
    assert_eq!(selected["selection"]["elementIds"], json!([elem_id.to_string()]));

    let observed_props = editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.handle_mcp_ui_request(
            "observe_editor",
            json!({ "includeComputedProperties": true }),
            window,
            cx,
        )
        .expect("observe_editor with props")
    });
    assert_eq!(observed_props["computedProperties"].as_array().map(Vec::len), Some(1));

    let bad_sel = editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.handle_mcp_ui_request(
            "navigate_and_select",
            json!({ "action": "select_ids", "elementIds": [Uuid::new_v4()] }),
            window,
            cx,
        )
    });
    assert!(bad_sel.is_err());

    let panned = editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.handle_mcp_ui_request(
            "navigate_and_select",
            json!({ "action": "pan_to", "x": 220.0, "y": 140.0, "zoom": 1.25 }),
            window,
            cx,
        )
        .expect("pan_to")
    });
    assert_eq!(panned["viewport"]["cameraX"], json!(220.0));
    assert_eq!(panned["viewport"]["cameraY"], json!(140.0));
    assert_eq!(panned["viewport"]["zoom"], json!(1.25));

    let tool_res = editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.handle_mcp_ui_request(
            "navigate_and_select",
            json!({ "action": "set_tool", "tool": "rectangle" }),
            window,
            cx,
        )
        .expect("set_tool")
    });
    assert_eq!(tool_res["tool"], "rectangle");

    let code_res = editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.handle_mcp_ui_request(
            "navigate_and_select",
            json!({ "action": "toggle_code", "open": true }),
            window,
            cx,
        )
        .expect("toggle_code")
    });
    assert_eq!(code_res["viewport"]["codeOpen"], true);

    let panel_res = editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.handle_mcp_ui_request(
            "navigate_and_select",
            json!({ "action": "open_panel", "panel": "assets" }),
            window,
            cx,
        )
        .expect("open_panel")
    });
    assert_eq!(panel_res["viewport"]["activePanel"], "assets");

    let rulers_res = editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.handle_mcp_ui_request(
            "navigate_and_select",
            json!({ "action": "toggle_rulers", "visible": false }),
            window,
            cx,
        )
        .expect("toggle_rulers")
    });
    assert_eq!(rulers_res["viewport"]["showRulers"], false);

    let cleared = editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.handle_mcp_ui_request(
            "navigate_and_select",
            json!({ "action": "clear_selection" }),
            window,
            cx,
        )
        .expect("clear_selection")
    });
    assert_eq!(cleared["selection"]["count"], 0);

    let rev_after = editor
        .visual
        .update_window_entity(&editor.view, |app, _, _| app.session.project().revision);
    assert_eq!(rev_after, rev_before);
}

#[gpui::test]
fn des380_properties_multiline_text_and_options_allow_enter_newline_and_commit_on_blur(
    cx: &mut TestAppContext,
) {
    let text_id = Uuid::from_u128(0x3800_0001);
    let mut project = Project::new(
        "DES-380 Multiline Enter".into(),
        desegnos_core::Viewport { width: 1200, height: 800 },
        Appearance::Dark,
    )
    .expect("project");
    let page = project.home_page_id;
    let desktop = project.pages[0].base_size_id();
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: format!(
                r#"<main><div class="title" data-d="{text_id}" data-desegnos-layer="" data-d-kind="text">The Tools You Know</div></main>"#
            ),
            css: ".title { position: absolute; left: 40px; top: 40px; width: 320px; white-space: pre-wrap; }".into(),
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(840.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page, text_id, desktop));
        app.boundary = Some((page, desktop));
        cx.notify();
    });
    editor.settle();

    let (input_before, rev_before) = editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let field = app
            .fields
            .inputs
            .get("property-text")
            .expect("property-text mounted");
        assert!(
            !field.enter_commits,
            "multiline property-text must not commit/respawn on Enter"
        );
        let state = field.state.clone();
        state.update(cx, |input, cx| {
            input.focus(window, cx);
            input.set_value("The Tools You Know\n".to_owned(), window, cx);
            cx.emit(gpui_component::input::InputEvent::PressEnter { secondary: false });
        });
        (state, app.session.project().revision)
    });
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let field = app
            .fields
            .inputs
            .get("property-text")
            .expect("property-text still mounted");
        assert_eq!(
            field.state, input_before,
            "PressEnter must not respawn the multiline InputState"
        );
        assert_eq!(
            field.state.read(cx).value().as_str(),
            "The Tools You Know\n",
            "trailing newline must remain intact while typing after Enter"
        );
        assert_eq!(
            app.session.project().revision,
            rev_before,
            "Enter inside multiline property-text must not commit prematurely"
        );
        field.state.update(cx, |input, cx| {
            input.set_value("The Tools You Know\nAnd Some".to_owned(), window, cx);
        });
        window.focus(&app.focus);
    });
    editor.settle();

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let html = &app.session.project().pages[0].sizes[0]
            .code()
            .expect("code")
            .html;
        assert!(
            html.contains("The Tools You Know\nAnd Some"),
            "blurring property-text must commit multi-line text: {html}"
        );
    });
}

#[gpui::test]
fn des373_v3_sync_workspace_from_home_enters_canvas_and_allows_focus_layout(
    cx: &mut TestAppContext,
) {
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(840.)), None);
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.home = true;
        cx.notify();
    });
    editor.settle();

    let project = Project::new(
        "DES-373 Sync".into(),
        desegnos_core::Viewport { width: 1440, height: 900 },
        Appearance::Dark,
    )
    .expect("project");
    let page_id = project.home_page_id;
    let size_id = project.pages[0].base_size_id();
    let ws_view = json!({
        "project": project,
        "path": Value::Null,
        "untitled": true,
        "dirty": false,
        "canUndo": false,
        "canRedo": false,
        "openProjects": [],
        "recentProjects": [],
        "history": { "sessionId": Uuid::new_v4(), "versions": [] },
        "requestOwner": Uuid::new_v4(),
    });

    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        assert!(app.home, "editor starts on Home screen");
        let blocked = app.handle_mcp_ui_request(
            "navigate_and_select",
            json!({ "action": "focus_layout", "pageId": page_id, "sizeId": size_id }),
            window,
            cx,
        );
        assert!(blocked.is_err(), "focus_layout must fail while still on Home");

        let synced = app
            .handle_mcp_ui_request(
                "sync_workspace",
                json!({ "enterCanvas": true, "workspace": ws_view }),
                window,
                cx,
            )
            .expect("sync_workspace should succeed");
        assert_eq!(synced["home"], json!(false));
        assert!(!app.home, "sync_workspace(enterCanvas=true) must leave Home screen");

        let focused = app
            .handle_mcp_ui_request(
                "navigate_and_select",
                json!({ "action": "focus_layout", "pageId": page_id, "sizeId": size_id }),
                window,
                cx,
            )
            .expect("focus_layout must succeed immediately after sync_workspace");
        assert_eq!(focused["ok"], json!(true));
    });
}

#[gpui::test]
fn des380_to_des399_headless_website_blocker_sweep(cx: &mut TestAppContext) {
    let (mut project, page_id, desktop_id, phone_id, box_id, _) = canonical_two_layout_project();
    let header_id = Uuid::from_u128(0x3940_1111);
    let brand_id = Uuid::from_u128(0x3940_2222);
    let hidden_drawer_id = Uuid::from_u128(0x3940_3333);
    let current_html = project.pages[0].sizes[0]
        .document_source()
        .unwrap()
        .html
        .clone();
    let enriched_html = current_html.replace(
        "</main>",
        &format!(
            r#"<header data-d="{header_id}"><a data-d="{brand_id}" href="/">Acme</a><div data-d="{hidden_drawer_id}" style="display:none">Mobile menu</div></header></main>"#
        ),
    );
    let current_css = project.pages[0].sizes[0]
        .document_source()
        .unwrap()
        .css
        .clone();
    project.pages[0].sizes[0].replace_file_code(Some(
        desegnos_core::PageCode {
            html: enriched_html,
            css: current_css,
            js: String::new(),
        }
        .into(),
    ));

    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(840.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.boundary = Some((page_id, desktop_id));
        app.selected = Some((page_id, box_id, desktop_id));
        cx.notify();
    });
    editor.settle();

    // 1. DES-387: Opening panels, Settings, or Command Palette dismisses all transient overlays.
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.input_router
            .overlays
            .push(super::input_router::OverlaySurface::ToolMenu {
                group: "shape",
                top: 40.0,
            });
        app.input_router
            .overlays
            .push(super::input_router::OverlaySurface::LayerMenu {
                x: 80.0,
                y: 80.0,
                cursor: 0,
            });
        app.input_router
            .overlays
            .open_font_picker("property:text:fonts".into());
        app.open_modifier_menu("property:appearance-add-open", window);
        app.cache.insert("project-find-open".into(), json!(true));
        app.show_panel("history", cx);
        assert!(app.input_router.overlays.tool_menu().is_none());
        assert!(app.input_router.overlays.layer_menu().is_none());
        assert!(!app.input_router.overlays.has_font_picker("property:text:fonts"));
        assert!(!app.cache.contains_key("property:appearance-add-open"));
        assert!(!app.project_find_open());

        app.input_router
            .overlays
            .open_font_picker("property:text:fonts".into());
        app.perform("commandPalette", "", window, cx);
        assert!(app.input_router.overlays.is_palette_open());
        assert!(!app.input_router.overlays.has_font_picker("property:text:fonts"));

        app.open_settings(super::SettingsSection::General, cx);
        assert!(!app.input_router.overlays.is_palette_open());
        assert_eq!(app.panel, Some("settings"));
        app.panel = None;
        cx.notify();
    });
    editor.settle();

    // 2. DES-395 & DES-397: Unapplied valid Code draft auto-applies & stamps data-d before visual edit;
    //    invalid Code draft refuses visual edit on same layout atomically while allowing sibling layout edits.
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.selected = Some((page_id, box_id, desktop_id));
        app.perform("toggleCode", "", window, cx);
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        assert!(app.code.open);
        app.code.tab = super::code_targets::Tab::Html;
        cx.notify();
        let _ = window;
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let current = app
            .code
            .tab_text_for_test(super::code_targets::Tab::Html, cx);
        let with_new_section = current.replace(
            "</main>",
            r#"<section class="added-from-code"><h2>Auto Applied Heading</h2></section></main>"#,
        );
        app.code.set_tab_text_for_test(
            super::code_targets::Tab::Html,
            with_new_section,
            window,
            cx,
        );
        // Immediately trigger a visual CSS edit on Desktop WITHOUT clicking Accept in Code!
        let mut decls = BTreeMap::new();
        decls.insert("opacity".to_owned(), Some("0.9".to_owned()));
        app.execute(
            Command::PatchLayoutCss {
                page_id,
                size_id: desktop_id,
                selector_id: box_id.to_string(),
                breakpoint_max_width: None,
                declarations: decls,
            },
            cx,
        );
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(
            !app.code.has_conflict_for(app.session.project().id, None),
            "valid Code draft must auto-apply cleanly without self-inflicted conflict"
        );
        let code = app
            .session
            .project()
            .page(page_id)
            .unwrap()
            .size(desktop_id)
            .unwrap()
            .document_source()
            .unwrap();
        assert!(
            code.html.contains("added-from-code") && code.html.contains("Auto Applied Heading"),
            "Code draft HTML must be committed: {}",
            code.html
        );
        assert!(
            code.css.contains("opacity: 0.9") || code.css.contains("opacity:0.9"),
            "follow-up visual edit must also commit after Code auto-apply: {}",
            code.css
        );
    });

    // Invalid Code draft on Desktop refuses Desktop visual edit with 0 mutation, but allows Phone visual edit.
    let rev_before_invalid = editor.revision();
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let current = app
            .code
            .tab_text_for_test(super::code_targets::Tab::Html, cx);
        let broken = current.replace("</main>", r#"<div data-d="not-a-uuid">Broken</div></main>"#);
        app.code
            .set_tab_text_for_test(super::code_targets::Tab::Html, broken, window, cx);
        let mut decls = BTreeMap::new();
        decls.insert("opacity".to_owned(), Some("0.5".to_owned()));
        app.execute(
            Command::PatchLayoutCss {
                page_id,
                size_id: desktop_id,
                selector_id: box_id.to_string(),
                breakpoint_max_width: None,
                declarations: decls,
            },
            cx,
        );
    });
    editor.settle();
    assert_eq!(
        editor.revision(),
        rev_before_invalid,
        "invalid Code draft on Desktop must refuse Desktop visual mutation atomically"
    );

    // Editing Phone visually while Desktop has an invalid unapplied draft succeeds cleanly!
    let phone_layer_id = editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        let phone_layer = app
            .session
            .project()
            .page(page_id)
            .unwrap()
            .size(phone_id)
            .unwrap()
            .document_source()
            .unwrap()
            .layer_index()
            .unwrap()
            .document_order()[0];
        let mut decls = BTreeMap::new();
        decls.insert("opacity".to_owned(), Some("0.85".to_owned()));
        app.execute(
            Command::PatchLayoutCss {
                page_id,
                size_id: phone_id,
                selector_id: phone_layer.to_string(),
                breakpoint_max_width: None,
                declarations: decls,
            },
            cx,
        );
        phone_layer
    });
    editor.settle();
    assert!(
        editor.revision() > rev_before_invalid,
        "Phone visual edit must succeed even when Desktop has an unapplied draft (layer {phone_layer_id})"
    );
    // Clean up Desktop Code draft before testing Link & Style Guide on Desktop
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.code
            .reset_tab_to_baseline_for_test(super::code_targets::Tab::Html, window, cx);
        app.code.open = false;
        cx.notify();
    });
    editor.settle();

    // 3. DES-394: Physical <header> with unmeasured display:none child links cleanly via UI rect collector.
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        let header_hit = app
            .hits
            .iter()
            .find(|h| h.page == page_id && h.size == desktop_id && h.element.id == header_id)
            .cloned()
            .expect("header hit present");
        let rects = app
            .collect_document_link_rects(page_id, desktop_id, &[&header_hit])
            .expect("physical header with display:none mobile drawer must collect link rects");
        assert!(rects.contains_key(&header_id));
        assert!(rects.contains_key(&hidden_drawer_id));
        app.link_single_document_layer(page_id, desktop_id, header_id, cx);
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(app.session.project().linked.len(), 1);
    });

    // 4. DES-398: Style Guide decisions stay AI-brief (no canvas layer mutation) and expose selectable roles.
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.execute(
            Command::SetDecision {
                topic: "Primary colour".into(),
                value: "#7c3aed".into(),
                scope: desegnos_core::Scope::Project,
                protected: false,
            },
            cx,
        );
        app.execute(
            Command::SetDecision {
                topic: "Heading font".into(),
                value: "Playfair Display".into(),
                scope: desegnos_core::Scope::Project,
                protected: false,
            },
            cx,
        );
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let role_colours = super::style_guide::style_guide_role_colours(app.session.project());
        let role_fonts = super::style_guide::style_guide_role_fonts(app.session.project());
        assert!(role_colours.contains(&("Primary colour".to_owned(), "#7c3aed".to_owned())));
        assert!(role_fonts.contains(&"Playfair Display".to_owned()));
    });

    // 5. DES-393: Spatial paste of URL / plain text outside vs inside boundary.
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.place_external_text_or_url_spatial(
            "https://desegnos.dev/docs".to_owned(),
            Some((-400.0, -400.0)),
            Some(window),
            cx,
        );
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(
            app.session.project().reference.iter().any(|item| matches!(
                &item.kind,
                desegnos_core::ReferenceKind::Link { url, .. } if url == "https://desegnos.dev/docs"
            )),
            "URL pasted on Blank/outside boundary must create a ReferenceKind::Link card"
        );
    });

    // 6. DES-396: Startup CLI .desegnos path opens directly off Home without flashing file-picker scrim.
    let cli_file = std::env::temp_dir().join("CLI Website.desegnos");
    let mut startup_editor = HeadlessEditor::mount(cx, size(px(1280.), px(840.)), None);
    startup_editor.visual.update_window_entity(&startup_editor.view, |app, _, cx| {
        app.home = true;
        app.open_startup_projects(std::slice::from_ref(&cli_file), cx);
        assert!(
            !app.choosing_file(),
            "startup CLI open_project with explicit path must not show modal file-picker scrim"
        );
    });
    startup_editor.settle();
    startup_editor.visual.update_window_entity(&startup_editor.view, |app, _, _| {
        assert!(!app.home, "startup CLI .desegnos must enter canvas");
        assert_eq!(app.session.project().name, "CLI Website");
    });
    drop(startup_editor);

    // 7. DES-387: Clicking Shape tool flyout and then clicking top-bar Export opens Export AND closes Shape on the VERY FIRST click!
    editor.click("tool-shape-flyout");
    editor.settle();
    assert!(
        editor.bounds("tool-menu").is_some(),
        "Shape tool flyout must be open after clicking tool-shape-flyout"
    );
    editor.click("bar-export");
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        assert!(
            app.input_router.overlays.tool_menu().is_none(),
            "first click on bar-export must dismiss tool-menu"
        );
        assert_eq!(
            app.panel,
            Some("export"),
            "first click on bar-export while Shape flyout was open must immediately open Export panel"
        );
        app.panel = None;
        cx.notify();
    });
    editor.settle();

    // 8. DES-388: Alt+drag on a freely positioned PageCode layer updates cursor to DragCopy,
    //    tracks moving duplicate bounding box & snap guides, emits copy:true web_overlay, supports mid-drag Alt toggle, and undoes in 1 step!
    let free_card_id = Uuid::from_u128(0x3880_0001);
    let sibling_card_id = Uuid::from_u128(0x3880_0002);
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        let code = desegnos_core::PageCode {
            html: format!(
                r#"<main class="desegnos-page"><div data-d="{free_card_id}" class="free-a">A</div><div data-d="{sibling_card_id}" class="free-b">B</div></main>"#
            ),
            css: ".free-a { position: absolute; left: 40px; top: 60px; width: 120px; height: 80px; background-color: #2563eb; }\n.free-b { position: absolute; left: 260px; top: 60px; width: 120px; height: 80px; background-color: #16a34a; }\n".into(),
            js: String::new(),
        };
        app.execute(
            Command::SetLayoutCode {
                page_id,
                size_id: desktop_id,
                code,
            },
            cx,
        );
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let make_quad = |x: f64, y: f64, w: f64, h: f64| super::scene_quad::SceneQuad {
            local_size: (w, h),
            corners: [(x, y), (x + w, y), (x + w, y + h), (x, y + h)],
            matrix: [1.0, 0.0, 0.0, 1.0, x, y],
            self_linear: [1.0, 0.0, 0.0, 1.0],
            origin_frac: (0.5, 0.5),
            basis_exact: true,
            inner_origin_offset: Some((0.0, 0.0)),
            own_origin_shift: Some((0.0, 0.0)),
            containing_origin: Some((0.0, 0.0)),
            eligibility: super::scene_quad::PickEligibility::Pickable,
            paint_rank: 1,
            free_sibling_group: Some(1),
        };
        app.camera = [100.0, 100.0, 1.0];
        app.tool = "select";
        app.cef_canvas
            .seed_live_quad_for_test((page_id, desktop_id), free_card_id, make_quad(40.0, 60.0, 120.0, 80.0));
        app.cef_canvas
            .seed_live_quad_for_test((page_id, desktop_id), sibling_card_id, make_quad(260.0, 60.0, 120.0, 80.0));
        app.set_selected_element((page_id, free_card_id, desktop_id));
        app.boundary = Some((page_id, desktop_id));

        let start_pt = point(px(180.0), px(190.0));
        let alt_mods = Modifiers { alt: true, ..Modifiers::none() };
        app.down_at(
            &MouseDownEvent {
                button: MouseButton::Left,
                position: start_pt,
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            },
            Some(Some((page_id, free_card_id, desktop_id))),
            Some((page_id, free_card_id, desktop_id)),
            false,
            window,
            cx,
        );
        assert_eq!(app.resolve_canvas_cursor(), CursorStyle::ClosedHand);

        // Move by +220px X (aligning moving copy's left edge 40+220 = 260 with sibling_card_id's left edge 260, and Y=60 top edge!)
        let drag_pt = point(px(400.0), px(191.0));
        app.movement(
            &MouseMoveEvent {
                position: drag_pt,
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            },
            window,
            cx,
        );
        // Toggle Alt ON mid-drag via ModifiersChangedEvent (Win32 VK_MENU press while mouse captured)
        app.modifiers_changed(
            &ModifiersChangedEvent {
                modifiers: alt_mods,
                capslock: gpui::Capslock { on: false },
            },
            window,
            cx,
        );
        assert_eq!(
            app.resolve_canvas_cursor(),
            CursorStyle::DragCopy,
            "holding Alt during freely positioned layer drag must switch cursor to DragCopy"
        );
        let moving_quad = app
            .selection_quad()
            .expect("Alt+drag must expose live selection_quad bounding box for moving duplicate");
        let moving_aabb = moving_quad.aabb();
        assert!(
            (moving_aabb.x - 260.0).abs() < 1.0 && (moving_aabb.width - 120.0).abs() < 0.1,
            "Alt+drag bounding box must track pointer + snap to sibling at x=260: {moving_aabb:?}"
        );
        let snap = app.drag_snap_result(app.input_router.canvas_drag().unwrap());
        assert!(
            snap.guides[0].is_some() || snap.guides[1].is_some(),
            "Alt+drag snap guides must remain active and follow the moving duplicate: {:?}",
            snap.guides
        );
        let overlay = app.web_overlay((page_id, desktop_id));
        assert_eq!(overlay.draft.len(), 1, "Alt+drag must emit live CEF clone draft");
        let overlay_json = serde_json::to_value(&overlay).unwrap();
        assert_eq!(overlay_json["draft"][0]["copy"], json!(true));

        let rev_before_copy = app.session.project().revision;
        app.finish_canvas_mouse_up(
            &MouseUpEvent {
                button: MouseButton::Left,
                position: drag_pt,
                modifiers: alt_mods,
                click_count: 1,
            },
            window,
            cx,
        );
        let _ = rev_before_copy;
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let html_after = &app
            .session
            .project()
            .page(page_id)
            .unwrap()
            .size(desktop_id)
            .unwrap()
            .code()
            .unwrap()
            .html;
        assert_eq!(
            html_after.matches("data-d=").count(),
            3,
            "Alt+drag release must commit the duplicated layer: {html_after}"
        );
        app.perform("undo", "", window, cx);
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let html_undone = &app
            .session
            .project()
            .page(page_id)
            .unwrap()
            .size(desktop_id)
            .unwrap()
            .code()
            .unwrap()
            .html;
        assert_eq!(
            html_undone.matches("data-d=").count(),
            2,
            "1-step Undo must revert the Alt+drag duplicate cleanly: {html_undone}"
        );
    });

    // 9. DES-393: Open unsent Ctrl+K Page Request composer accepts dropped .md and .png files as attachment chips and enables Send!
    let drop_dir = std::env::temp_dir().join(format!("des393-composer-drop-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&drop_dir).unwrap();
    let brief_md = drop_dir.join("brief.md");
    std::fs::write(&brief_md, "# Launch Brief\nKeep hero headline punchy.").unwrap();
    let png_path = drop_dir.join("LimeGreen.png");
    let mut img = image::RgbaImage::new(4, 4);
    for px_mut in img.pixels_mut() {
        *px_mut = image::Rgba([50, 205, 50, 255]);
    }
    img.save(&png_path).unwrap();

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = None;
        app.additional.clear();
        app.boundary = Some((page_id, desktop_id));
        app.begin_request_on_selection(cx);
    });
    editor.settle();
    let composer_bounds = editor.expect_bounds("request-draft");
    let composer_center = point(
        composer_bounds.origin.x + composer_bounds.size.width * 0.5,
        composer_bounds.origin.y + composer_bounds.size.height * 0.5,
    );
    editor.visual.simulate_event(gpui::FileDropEvent::Entered {
        position: composer_center,
        paths: gpui::ExternalPaths::from(vec![brief_md.clone(), png_path.clone()]),
    });
    editor.visual.simulate_event(gpui::FileDropEvent::Submit {
        position: composer_center,
    });
    editor.settle();
    assert!(
        editor.bounds("request-attachment-chip-request-draft-0").is_some()
            && editor.bounds("request-attachment-chip-request-draft-1").is_some(),
        "dropping brief.md and LimeGreen.png onto open Ctrl+K Request composer must render attachment chips"
    );

    // 9b. DES-393 (V5 regression): Authentic window FileDropEvent onto Request History "Reply to this request"
    //     textbox inside occluded #floating-panel attaches removable chips, leaves project revision unchanged on drop,
    //     and folds attachments into reply_to_request_history_entry on Send reply!
    let hist_req_id = Uuid::new_v4();
    let (proj_id, req_owner_id, rev_before_hist_drop) =
        editor.visual.update_window_entity(&editor.view, |app, _, cx| {
            app.request_draft = None;
            let pid = app.session.project().id;
            let owner = app.request_owner_id().unwrap_or_else(Uuid::new_v4);
            let rev = app.session.project().revision;
            let sel = json!({
                "projectId": pid,
                "requestId": hist_req_id,
                "source": "inline",
                "owner": owner,
            });
            let detail = json!({
                "requestId": hist_req_id,
                "threadId": hist_req_id,
                "projectId": pid,
                "owner": owner,
                "status": "applied",
                "pageId": page_id,
                "sizeId": desktop_id,
                "elementIds": [],
                "pointerIds": [],
                "generationMode": "page",
                "variationCount": 1,
                "history": [
                    { "role": "user", "text": "Initial Northline layout" },
                    { "role": "assistant", "text": "Applied initial layout." }
                ]
            });
            app.cache.remove("inline-edit");
            app.panel = Some("generation");
            app.cache.insert("request-history-selection".into(), sel);
            app.cache.insert("get_request_history_entry".into(), detail);
            cx.notify();
            (pid, owner, rev)
        });
    let _ = (proj_id, req_owner_id);
    editor.settle();

    let reply_input_bounds = editor.expect_bounds("request-history-reply-input");
    let reply_input_center = point(
        reply_input_bounds.origin.x + reply_input_bounds.size.width * 0.5,
        reply_input_bounds.origin.y + reply_input_bounds.size.height * 0.5,
    );
    editor.visual.simulate_event(gpui::FileDropEvent::Entered {
        position: reply_input_center,
        paths: gpui::ExternalPaths::from(vec![brief_md.clone(), png_path.clone()]),
    });
    editor.visual.simulate_event(gpui::FileDropEvent::Submit {
        position: reply_input_center,
    });
    editor.settle();

    let chip0_id = format!("request-attachment-chip-request-history-reply:{hist_req_id}-0");
    let chip1_id = format!("request-attachment-chip-request-history-reply:{hist_req_id}-1");
    assert!(
        editor.bounds(&chip0_id).is_some() && editor.bounds(&chip1_id).is_some(),
        "dropping brief.md and LimeGreen.png onto Request History 'Reply to this request' textbox must render removable attachment chips"
    );
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(
            app.session.project().revision,
            rev_before_hist_drop,
            "dropping files onto Request History reply composer must not mutate canvas revision before Send"
        );
    });

    editor.click("request-history-send");
    editor.settle();
    let reply_calls: Vec<Value> = editor
        .calls()
        .into_iter()
        .filter(|(cmd, _)| cmd == "reply_to_request_history_entry")
        .map(|(_, args)| args)
        .collect();
    let sent_reply = reply_calls
        .last()
        .expect("clicking Send reply with attached files must invoke reply_to_request_history_entry");
    let sent_prompt = sent_reply["prompt"].as_str().unwrap_or_default();
    assert!(
        sent_prompt.contains("<attached-file name=\"brief.md\">")
            && sent_prompt.contains("Keep hero headline punchy.")
            && sent_prompt.contains("LimeGreen.png"),
        "Request History reply prompt must fold attached brief.md and LimeGreen.png context: {sent_prompt}"
    );
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(
            app.session.project().reference.iter().any(|item| matches!(
                &item.kind,
                desegnos_core::ReferenceKind::Image { name, .. } if name == "LimeGreen.png"
            )),
            "sending Request History reply with attached image must stage ReferenceKind::Image"
        );
    });

    let _ = std::fs::remove_dir_all(&drop_dir);
    drop(editor);
}

#[gpui::test]
fn des401_headless_multi_section_unhooked_pick_root_draw_and_wheel_scrolled_alt_drag_copy(
    cx: &mut gpui::TestAppContext,
) {
    let (mut project, page_id, desktop_id, _, _, _) = canonical_two_layout_project();
    project.pages[0].sizes[0].width = 1440;
    project.pages[0].sizes[0].height = 5400;
    let mut editor = HeadlessEditor::mount(cx, size(px(1280.), px(840.)), Some(project));
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.boundary = Some((page_id, desktop_id));
        cx.notify();
    });
    editor.settle();

    let rect1_id = Uuid::from_u128(0x4011_0001);
    let bells_title_id = Uuid::from_u128(0x4011_0002);
    let locked_card_id = Uuid::from_u128(0x4011_0003);
    let multi_section_html = format!(
        concat!(
            "<!doctype html><html><body><div class=\"desegnos-viewport\">",
            "<main class=\"desegnos-page\">",
            "<section id=\"section-manual\" class=\"story-page-manual\">",
            "<div class=\"sidebar-group\">",
            "<div class=\"rectangle-1-2\" data-d=\"{rect1_id}\" data-d-kind=\"box\" data-d-name=\"Rectangle 1\"></div>",
            "<div class=\"locked-box\" data-d=\"{locked_card_id}\" data-d-locked=\"true\" data-d-kind=\"box\" data-d-name=\"Locked\"></div>",
            "</div>",
            "</section>",
            "<section id=\"section-bells\" class=\"story-page-bells\">",
            "<div class=\"scene-hero-echo\" aria-hidden=\"true\"><img class=\"echo-logo\" src=\"assets/logo.svg\" alt=\"\"></div>",
            "<div class=\"callout-bells\"><div class=\"callout-bells-title\" data-d=\"{bells_title_id}\" data-d-kind=\"text\">Bells</div></div>",
            "</section>",
            "</main></div></body></html>"
        ),
        rect1_id = rect1_id,
        locked_card_id = locked_card_id,
        bells_title_id = bells_title_id,
    );
    let multi_section_css = format!(
        concat!(
            ".desegnos-page {{ position: relative; width: 1440px; min-height: 5400px; --desegnos-unit: 1px; }}\n",
            ".story-page-manual, .story-page-bells {{ position: relative; width: 1440px; height: 900px; overflow: hidden; isolation: isolate; }}\n",
            ".sidebar-group {{ position: absolute; left: 0; top: 0; width: 1440px; height: 900px; }}\n",
            ".callout-bells {{ position: absolute; left: 572px; top: 704px; }}\n",
            ".rectangle-1-2 {{ position: absolute; left: 1160px; top: 85px; width: 280px; height: 234px; background-color: #2c2c2c; }}\n",
            ".locked-box {{ position: absolute; left: 100px; top: 100px; width: 120px; height: 80px; background-color: #ef4444; }}\n",
            "/* desegnos-position:{rect1_id} */\n",
            "[data-d=\"{rect1_id}\"]{{translate:0px 491px!important;}}\n",
            "/* end desegnos-position */\n",
            "/* desegnos-position:{rect1_id} */\n",
            "[data-d=\"{rect1_id}\"]{{translate:0px 491px!important;}}\n",
            "/* end desegnos-position */\n"
        ),
        rect1_id = rect1_id,
    );

    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.execute(
            Command::SetLayoutCode {
                page_id,
                size_id: desktop_id,
                code: desegnos_core::PageCode {
                    html: multi_section_html.clone(),
                    css: multi_section_css.clone(),
                    js: String::new(),
                },
            },
            cx,
        );
    });
    editor.settle();

    // 1. Locked layer Alt+drag refusal: 0 source/revision mutation.
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let rev_before = app.session.project().revision;
        let quad = super::scene_quad::SceneQuad {
            local_size: (120.0, 80.0),
            corners: [(100.0, 2800.0), (220.0, 2800.0), (220.0, 2880.0), (100.0, 2880.0)],
            matrix: [1.0, 0.0, 0.0, 1.0, 100.0, 2800.0],
            self_linear: [1.0, 0.0, 0.0, 1.0],
            origin_frac: (0.5, 0.5),
            basis_exact: true,
            inner_origin_offset: Some((0.0, 0.0)),
            own_origin_shift: Some((0.0, 0.0)),
            containing_origin: Some((0.0, 2700.0)),
            eligibility: super::scene_quad::PickEligibility::Pickable,
            paint_rank: 1,
            free_sibling_group: Some(1),
        };
        app.cef_canvas
            .seed_live_quad_for_test((page_id, desktop_id), locked_card_id, quad);
        app.camera = [100.0, -2600.0, 1.0];
        app.tool = "select";
        let alt = Modifiers { alt: true, ..Modifiers::none() };
        app.down_at(
            &MouseDownEvent {
                button: MouseButton::Left,
                position: point(px(250.0), px(230.0)),
                modifiers: alt,
                click_count: 1,
                first_mouse: false,
            },
            Some(Some((page_id, locked_card_id, desktop_id))),
            Some((page_id, locked_card_id, desktop_id)),
            false,
            window,
            cx,
        );
        app.movement(
            &MouseMoveEvent {
                position: point(px(350.0), px(330.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: alt,
            },
            window,
            cx,
        );
        app.finish_canvas_mouse_up(
            &MouseUpEvent {
                button: MouseButton::Left,
                position: point(px(350.0), px(330.0)),
                modifiers: alt,
                click_count: 1,
            },
            window,
            cx,
        );
        assert_eq!(
            app.session.project().revision,
            rev_before,
            "locked layer Alt+drag must refuse with zero revision mutation"
        );
    });
    editor.settle();

    // 2. Alt+click+drag Rectangle 1 from #section-manual (containing_origin = (0, 2700), world y = 3276)
    //    WHILE scrolling the mouse wheel down by 1500px (`camera[1]` shifts by -1500px) onto #section-bells!
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        let rect1_quad = super::scene_quad::SceneQuad {
            local_size: (280.0, 234.0),
            corners: [
                (1160.0, 3276.0),
                (1440.0, 3276.0),
                (1440.0, 3510.0),
                (1160.0, 3510.0),
            ],
            matrix: [1.0, 0.0, 0.0, 1.0, 1160.0, 3276.0],
            self_linear: [1.0, 0.0, 0.0, 1.0],
            origin_frac: (0.5, 0.5),
            basis_exact: true,
            inner_origin_offset: Some((0.0, 0.0)),
            own_origin_shift: Some((0.0, 491.0)),
            containing_origin: Some((0.0, 2700.0)),
            eligibility: super::scene_quad::PickEligibility::Pickable,
            paint_rank: 2,
            free_sibling_group: Some(1),
        };
        app.cef_canvas
            .seed_live_quad_for_test((page_id, desktop_id), rect1_id, rect1_quad);
        app.camera = [0.0, -3000.0, 1.0];
        app.tool = "select";
        app.set_selected_element((page_id, rect1_id, desktop_id));
        app.boundary = Some((page_id, desktop_id));

        let alt = Modifiers { alt: true, ..Modifiers::none() };
        let start_screen = point(px(1200.0), px(300.0)); // world = (1200, 3300)
        app.down_at(
            &MouseDownEvent {
                button: MouseButton::Left,
                position: start_screen,
                modifiers: alt,
                click_count: 1,
                first_mouse: false,
            },
            Some(Some((page_id, rect1_id, desktop_id))),
            Some((page_id, rect1_id, desktop_id)),
            false,
            window,
            cx,
        );
        // Scroll canvas down 1500px via mouse wheel WITHOUT moving cursor past 10px!
        app.scroll_canvas(
            &gpui::ScrollWheelEvent {
                position: start_screen,
                delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-1500.0))),
                modifiers: alt,
                touch_phase: gpui::TouchPhase::Moved,
            },
            window,
            cx,
        );
        let end_screen = point(px(1200.0), px(305.0)); // world = (1200, 4805) -> delta = (0, +1505)!
        app.movement(
            &MouseMoveEvent {
                position: end_screen,
                pressed_button: Some(MouseButton::Left),
                modifiers: alt,
            },
            window,
            cx,
        );
        let ((wdx, wdy), _) = app.drag_translation(app.input_router.canvas_drag().unwrap());
        assert!(
            (wdx - 0.0).abs() < 1.0 && (wdy - 1505.0).abs() < 1.0,
            "mid-drag wheel scroll must include camera pan in world drag delta, got ({wdx}, {wdy})"
        );
        app.finish_canvas_mouse_up(
            &MouseUpEvent {
                button: MouseButton::Left,
                position: end_screen,
                modifiers: alt,
                click_count: 1,
            },
            window,
            cx,
        );
    });
    editor.settle();

    let copy_id = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let (_, sel_id, _) = app.selected.expect("copied layer must be selected after Alt+drag drop");
        assert_ne!(sel_id, rect1_id);
        let code = app.session.project().pages[0].sizes[0].document_source().unwrap();
        let layer_index = code.layer_index().unwrap();
        let copy_entry = layer_index
            .get(sel_id)
            .expect("copied layer must exist in LayerIndex");
        assert!(
            copy_entry.parent.is_none()
                && code.html.contains(&format!("</section><div class=\"rectangle-1-2\" data-d=\"{sel_id}\""))
                && code.html.contains("</div></main></div></body></html>"),
            "cross-section Alt+drag copy must be re-homed directly under main.desegnos-page before </main>, got:\n{}",
            code.html
        );
        // Resting 491 + containing_origin shift 2700 + world delta 1505 = 4696px -> world y = 85 + 4696 = 4781 (exact 3276 + 1505!)
        assert!(
            code.css.contains("4696px"),
            "re-homed copy must land at exact world y (translate 4696px), got:\n{}",
            code.css
        );
        sel_id
    });
    let _ = copy_id;

    // 3. 1-step Undo restores pre-Alt+drag document cleanly.
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.perform("undo", "z", window, cx);
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let code = app.session.project().pages[0].sizes[0].document_source().unwrap();
        assert_eq!(code.html, multi_section_html);
    });

    // 4. Drawing a rectangle with tool = "rectangle" across a mid-drag wheel scroll lands directly under main.desegnos-page
    //    (never inside .callout-bells) at the exact drawn coordinates!
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        app.camera = [0.0, -3000.0, 1.0];
        app.set_tool("rectangle");
        app.down_at(
            &MouseDownEvent {
                button: MouseButton::Left,
                position: point(px(200.0), px(100.0)), // world start = (200, 3100)
                modifiers: Modifiers::none(),
                click_count: 1,
                first_mouse: false,
            },
            None,
            None,
            false,
            window,
            cx,
        );
        app.movement(
            &MouseMoveEvent {
                position: point(px(500.0), px(280.0)), // world end = (500, 3280) -> 300x180
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            },
            window,
            cx,
        );
        app.finish_canvas_mouse_up(
            &MouseUpEvent {
                button: MouseButton::Left,
                position: point(px(500.0), px(280.0)),
                modifiers: Modifiers::none(),
                click_count: 1,
            },
            window,
            cx,
        );
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let (_, drawn_id, _) = app.selected.expect("newly drawn rectangle must be selected");
        let code = app.session.project().pages[0].sizes[0].document_source().unwrap();
        assert!(
            code.html.contains(&format!("</section><div class=\"rectangle-2\" data-desegnos-id=\"{drawn_id}\""))
                || code.html.contains(&format!("</section><div class=\"rectangle-2\" data-d=\"{drawn_id}\"")),
            "drawn rectangle must be inserted directly inside main.desegnos-page after </section>, never inside .callout-bells:\n{}",
            code.html
        );
        assert!(
            code.css.contains("left:calc(200 * var(--desegnos-unit))")
                && code.css.contains("top:calc(3100 * var(--desegnos-unit))"),
            "drawn rectangle CSS must have exact page-root (200, 3100) coordinates:\n{}",
            code.css
        );
    });

    // 5. Add a fresh boundary (`add_boundary`), test short-form `<main class="desegnos-page" data-desegnos-id>` compatibility,
    //    and physically drag two consecutive R-tool rectangles inside that blank boundary without any error toast.
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.add_boundary(None, cx);
    });
    editor.settle();

    let (p2_id, p2_size_id, p2_origin) = editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        assert!(
            app.session.project().pages.len() >= 2,
            "add_boundary must add Page 2"
        );
        let p2 = app.session.project().pages.last().unwrap().clone();
        let s2 = p2.sizes[0].clone();
        assert!(
            s2.document_source().unwrap().layer_index().unwrap().roots().is_empty(),
            "freshly added native boundary must start with 0 layers"
        );
        app.execute(
            Command::SetLayoutCode {
                page_id: p2.id,
                size_id: s2.id,
                code: desegnos_core::PageCode {
                    html: format!("<main class=\"desegnos-page\" data-desegnos-id=\"{}\"></main>", p2.id),
                    css: ".desegnos-page { position: relative; width: 1440px; min-height: 900px; --desegnos-unit: 1px; }\n".into(),
                    js: String::new(),
                },
            },
            cx,
        );
        app.select_boundary_size(p2.id, s2.id, cx);
        (p2.id, s2.id, (s2.x, s2.y))
    });
    editor.settle();

    for n in 0..2 {
        let x0 = 60.0 + (n as f64) * 220.0;
        let y0 = 80.0;
        editor.visual.update_window_entity(&editor.view, |app, window, cx| {
            app.camera = [-p2_origin.0, -p2_origin.1, 1.0];
            app.set_tool("rectangle");
            app.down_at(
                &MouseDownEvent {
                    button: MouseButton::Left,
                    position: point(px(x0 as f32), px(y0 as f32)),
                    modifiers: Modifiers::none(),
                    click_count: 1,
                    first_mouse: false,
                },
                None,
                None,
                false,
                window,
                cx,
            );
            app.movement(
                &MouseMoveEvent {
                    position: point(px((x0 + 160.0) as f32), px((y0 + 80.0) as f32)),
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Modifiers::none(),
                },
                window,
                cx,
            );
            app.finish_canvas_mouse_up(
                &MouseUpEvent {
                    button: MouseButton::Left,
                    position: point(px((x0 + 160.0) as f32), px((y0 + 80.0) as f32)),
                    modifiers: Modifiers::none(),
                    click_count: 1,
                },
                window,
                cx,
            );
        });
        editor.settle();
    }

    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        let p2_code = app
            .session
            .project()
            .page(p2_id)
            .unwrap()
            .size(p2_size_id)
            .unwrap()
            .document_source()
            .unwrap();
        let idx = p2_code.layer_index().unwrap();
        assert_eq!(
            idx.roots().len(),
            2,
            "two consecutive R-drags inside a blank short-form boundary must create 2 root rectangles, got html:\n{}",
            p2_code.html
        );
    });

    drop(editor);
}
