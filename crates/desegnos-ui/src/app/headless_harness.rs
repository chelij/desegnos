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
                "provider": "none",
                "configured": false,
            }))),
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
            "pending_crash_report" => Ok(ReplyValue::Value(Value::Null)),
            // Explicitly allowlisted non-mutating lifecycle queries/preferences.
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
        // Activate the headless test window (so `window.is_window_active()` is true
        // and `WindowFocusEvent` populates `previous_focus_path` for `on_blur`) and
        // settle initial poll + re-render so `debug_bounds` reflects adopted workspace.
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

    // 1. Focus `property-opacity` (initial "80"), type dirty draft "45", press Escape:
    //    must revert input to "80", keep layer selected, emit 0 mutations, and return focus to canvas.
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

    // 2. Focus `property-opacity` again, enter invalid text "not-a-number", then blur:
    //    must revert input text to "80", record a constraint hint, and emit 0 mutations.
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

    // Select `desktop_box` and verify sequential `select_commits` invocations use the refreshed closure.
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
        // Trigger first Select commit on `property-layout-position` ("sticky"), then mutate cursor,
        // re-render, and trigger second Select commit ("fixed") — verifying cursor edit is preserved!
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

    // Multi-select across Desktop + Phone and patch managed CSS per target:
    // neither layout may receive the other layout's UUID!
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

    // Locked-by-ancestry child must show the disclosure banner and mark Properties busy/disabled.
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
    // 1. Mount with 0 open projects, measure `bar-menu` X position, then adopt 1 project
    //    and verify `bar-menu` stays anchored at the exact same X position (0px shift).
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

    // 2. Project tab position/width must not shift when toggling clean <-> dirty, and Code drafts
    //    must immediately mark `status-save` as Unsaved with 0.0px shift on status bar neighbors.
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

    // Open CSS tab via a real click so `Tab::Css` editor is mounted, then mark CSS conflicted
    // while HTML is dirty & active -> cross-tab conflict banner must appear and neither project
    // tab nor Code tabs nor status-save/neighbors may shift by > 0.01px!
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

    // 3. Toggling grid snap off must not shift `status-grid` or its neighbors (> 0.01px).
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

    // 1. Canonical Find & Replace finds both canonical PageCode layers (with element_id) and colour styles.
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

    // 2. Hide panels with rulers ON -> `#restore-panels` must clear 28px ruler inset AND restore panels on click!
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

    // 3. While a non-canvas chrome control (`menu_focus`) owns focus, single-key canvas shortcuts
    //    (`r`, `backspace`, `left`, `1`) must NOT switch tools, delete selection, or mutate opacity!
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

    // 4. Focusing `layers_focus` while `box_a` (bottom of reverse-z Layers tree) is selected:
    //    pressing `up` moves up to `box_b`, and pressing `down` moves back down to `box_a`,
    //    instead of early-returning or nudging artwork!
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

    // 1. At 900px narrow viewport (< 1024px), Dock width is capped so canvas keeps >= 590px room.
    let dock = editor.expect_bounds("editor-dock");
    assert!(
        f32::from(dock.size.width) <= 306.0,
        "Dock width at 900px viewport must be responsively capped <= 306px, got {:?}",
        dock
    );

    // 2. Manually collapsing Properties must persist across selection changes (never overridden!).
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
        // Reopen at 220px minimum dock width, settle initial property-signature, then expand Export selection
        // and verify controls fit within dock bounds.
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

    // Even if a draft is injected into the locked code_field state, blur / re-render must
    // revert the input text to `original_source` with 0 mutations.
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

    // 1. Clicking BOTH center AND bottom-right edge of `tool-shape-flyout` (and `tool-boundary-flyout`)
    //    must open ONLY the ToolMenu without activating Pen/Request/Text or dropping selection,
    //    and 1st Escape must dismiss ToolMenu while preserving active tool and selection!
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

    // 2. Code drawer `HTML | CSS | JS` tabs: roving `Right`/`Left`/`End`/`Home` must stay
    //    strictly inside the tab group (wrapping cleanly without escaping) and `CodeCleanupMenu`
    //    must dismiss in LIFO order on `OverlayStack`!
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
    // Pressing Right at the JS endpoint wraps back to HTML (never escapes the group!).
    editor.visual.simulate_keystrokes("right");
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert_eq!(app.code.tab, super::code_targets::Tab::Html);
    });
    // LIFO OverlayStack test: open CodeCleanupMenu, then push ToolMenu on top ->
    // 1st Escape closes ToolMenu (top), 2nd Escape closes CodeCleanupMenu!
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
    // 1. At 760px narrow viewport, Dock automatically collapses to the 46px icon strip
    //    WITHOUT mutating persisted `dock_layout.properties_collapsed` / `layers_collapsed`.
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
    // Clicking `dock-show-properties` expands Dock temporarily on narrow window; clicking
    // `dock-collapse-properties` returns to 46px icon strip without overwriting manual pref!
    editor.click("dock-show-properties");
    editor.settle();
    let dock_expanded = editor.expect_bounds("editor-dock");
    assert!(f32::from(dock_expanded.size.width) >= 220.0);

    // 2. At 1024px with Code drawer docked open, Dock also auto-collapses to 46px icon strip.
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

    // 1. Locked multiline Text (`property-text`): injecting draft + blur/enter must revert immediately,
    //    produce no live preview, and emit 0 `edit_project` calls.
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

    // 2. Locked Select Options (`property-options`): injecting draft + blur must revert with 0 mutations.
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

    // 1. Clicking Pen and Point editor toolbar buttons must call `prepare_mode_or_tool_transition`,
    //    clearing paint_format and closing open insert/transient state; direct tool entry also closes Find & overlays.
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

    // 2. While an `edit_project` is in flight, triggering Preview or Play must defer until backend
    //    acceptance; if backend rejects the edit, deferred Play/Preview is cancelled cleanly, and
    //    if backend accepts a real edit, deferred Play proceeds only after acceptance!
    editor.clear_calls();
    editor.visual.update_window_entity(&editor.view, |app, window, cx| {
        // 2a. Rejected edit_project cancels deferred Preview/Play and never dispatches prepare_export.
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

    // 2b. Accepted real edit_project waits until backend receipt, then enters deferred Play cleanly.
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

    // 1. Adding 5 tabs with the 5th active at 975px narrow width must scroll the 5th active tab
    //    (including its right-edge close button) fully into the `project-tabs` viewport!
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

    // 2. Manual scrolling is NOT fought when active tab, tab count, and viewport width are unchanged.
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

    // 3. Simulating viewport width change (wide -> narrow) with the 5th active tab UNCHANGED
    //    must re-evaluate and scroll the 5th active tab back into view!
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

    // Select desktop_box with full-height Properties pane, toggle `property-lock-ratio` -> persists on desktop_box only.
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
    // Scroll Properties so `property-lock-ratio` is inside the visible viewport, then click it.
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

    // Switch to phone_box (different layout/element): must NOT inherit desktop_box's lock!
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, phone_box, phone_size));
        app.boundary = Some((page_id, phone_size));
        cx.notify();
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(!app.selected_ratio_locked(), "phone_box must stay unlocked independently");
    });

    // Switch back to desktop_box: saved lock must still be ON!
    editor.visual.update_window_entity(&editor.view, |app, _, cx| {
        app.selected = Some((page_id, desktop_box, desktop_size));
        app.boundary = Some((page_id, desktop_size));
        cx.notify();
    });
    editor.settle();
    editor.visual.update_window_entity(&editor.view, |app, _, _| {
        assert!(app.selected_ratio_locked(), "desktop_box scale lock must survive selection switches");
    });

    // Simulate Save + Reopen into a fresh HeadlessEditor: scale lock must survive reopen!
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

    // 1. Select rect_a -> starts Solid, choose Dashed via the select commit handler -> stays Dashed!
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

    // 2. Switch to rect_b (Solid), then reselect rect_a -> still Dashed!
    select_single(&mut editor, rect_b);
    assert_eq!(line_style_value(&mut editor).as_deref(), Some("solid"));
    select_single(&mut editor, rect_a);
    assert_eq!(line_style_value(&mut editor).as_deref(), Some("dashed"));

    // 3. Multi-select rect_a (Dashed) + rect_b (Solid) -> dropdown shows Mixed (None)!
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

    // 4. Single element with mixed per-side borders (solid top + dashed bottom) -> Mixed!
    select_single(&mut editor, mixed_el);
    assert_eq!(
        line_style_value(&mut editor),
        None,
        "Mixed per-side border styles must report Mixed"
    );

    // 5. Unsupported `double` border style -> truthful Authored CSS disclosure row!
    select_single(&mut editor, double_el);
    assert!(
        editor.bounds("property-stroke-line-style-authored").is_some(),
        "Unsupported `double` border style must disclose Authored CSS instead of snapping to Solid"
    );

    // 6. Save & reopen into a fresh HeadlessEditor -> rect_a still reads Dashed!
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

    // 1. Switch Align -> Outside via the real Properties dropdown handler.
    assert_eq!(read_choice(&mut editor, "property-stroke-line-style").as_deref(), Some("dotted"));
    select_choice(&mut editor, "property-stroke-align", "outside");
    assert_eq!(read_choice(&mut editor, "property-stroke-align").as_deref(), Some("outside"));
    let code = layout_code(&mut editor);
    assert!(code.html.contains("outline:calc(12 * var(--desegnos-unit, 1px)) dotted #264d83!important;"));

    // 2. Code Apply: dotted -> solid. Both Properties and painted outline must agree.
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

    // 3. Code Apply: solid -> double. Properties shows Authored CSS AND outline reconciles to double!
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

    // 4. Code Apply: 12 -> 20, double -> solid, #264d83 -> #c44020.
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

    // 5. Code Apply: non-uniform border inside @layer desegnos-override on Outside box -> atomic zero-mutation refusal!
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

    // 6. Align -> Center -> Inside works cleanly and strips managed outline.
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

    // 1. Align -> Outside
    select_choice(&mut editor, "property-stroke-align", "outside");
    let code = layout_code(&mut editor);
    assert!(code.html.contains("data-d-stroke-box-align=\"outside\""));

    // 2. Publish `.control:hover { border-color: #c44020; background-color: #f2cbe4; }`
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

    // 3. Edit-canvas Hover preview CSS includes `--d-sa-...-c: #c44020 !important;`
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

    // 4. Switch Align -> Inside removes both HTML and managed CSS block cleanly.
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

    // Verify `property-semantic-tag` and `property-radius-token` mounted while `box_a` was selected.
    let has_controls = editor.visual.update_window_entity(&editor.view, |app, _, _| {
        app.fields.select_commits.contains_key("property-semantic-tag")
            && app.fields.select_commits.contains_key("property-radius-token")
    });
    assert!(has_controls, "Both semantic-tag and radius-token select commits must register");

    // Switch selection to `box_b` and confirm `section` tag + `var(--token-radius-lg)` radius token.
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

    // `box_b` must be `<section>` with `var(--token-radius-lg)`, while `box_a` remains `<div>`!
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

    // Selecting locked `box_locked` must refuse any semantic tag mutation atomically (`0` revision diff).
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
