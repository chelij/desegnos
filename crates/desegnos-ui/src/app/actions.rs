use super::*;
use std::sync::OnceLock;

pub(super) fn keymap() -> &'static Vec<Value> {
    static MAP: OnceLock<Vec<Value>> = OnceLock::new();
    MAP.get_or_init(|| {
        serde_json::from_str(include_str!("../../assets/keymap.json")).expect("bundled keymap")
    })
}
pub(super) fn shortcut_label(action: &str) -> String {
    keymap()
        .iter()
        .find(|binding| binding["action"] == action)
        .and_then(|binding| binding["display"].as_str())
        .unwrap_or_default()
        .to_owned()
}
fn binding_for(action: &str) -> Option<&'static Value> {
    keymap().iter().find(|binding| binding["action"] == action)
}
pub(super) fn normalized(key: &str) -> String {
    match key.to_ascii_lowercase().as_str() {
        "arrowleft" => "left".into(),
        "arrowright" => "right".into(),
        "arrowup" => "up".into(),
        "arrowdown" => "down".into(),
        " " => "space".into(),
        other => other.into(),
    }
}

// Parent actions must not consume editing commands in an active Code input.
fn code_allows_parent_key(key: &Keystroke) -> bool {
    key.key.eq_ignore_ascii_case("s")
        && (key.modifiers.control || key.modifiers.platform)
        && !key.modifiers.alt
}

fn shifted_physical_key(unshifted: &str) -> Option<&'static str> {
    match unshifted {
        "0" => Some(")"),
        "1" => Some("!"),
        "2" => Some("@"),
        "3" => Some("#"),
        "4" => Some("$"),
        "5" => Some("%"),
        "6" => Some("^"),
        "7" => Some("&"),
        "8" => Some("*"),
        "9" => Some("("),
        "=" => Some("+"),
        "-" => Some("_"),
        "[" => Some("{"),
        "]" => Some("}"),
        "\\" => Some("|"),
        "." => Some(">"),
        "," => Some("<"),
        ";" => Some(":"),
        _ => None,
    }
}

fn physical_code_key(code: &str) -> &str {
    code.strip_prefix("Digit")
        .or_else(|| code.strip_prefix("Key"))
        .unwrap_or(match code {
            "Equal" => "=",
            "Minus" => "-",
            "BracketLeft" => "[",
            "BracketRight" => "]",
            "Backslash" => "\\",
            "Period" => ".",
            "Comma" => ",",
            "Semicolon" => ";",
            "Space" => "space",
            "NumpadAdd" => "+",
            "NumpadSubtract" => "-",
            other => other,
        })
}

pub(super) fn combo_matches(combo: &Value, keystroke: &Keystroke) -> bool {
    let modifiers = keystroke.modifiers;
    if combo["mod"].as_bool().unwrap_or(false) != (modifiers.control || modifiers.platform)
        || combo["alt"].as_bool().unwrap_or(false) != modifiers.alt
        || combo["shift"]
            .as_bool()
            .is_some_and(|shift| shift != modifiers.shift)
    {
        return false;
    }
    let key = normalized(keystroke.key.as_str());
    let matches_key = |expected: &str| {
        let expected = normalized(expected);
        expected == key
            || (modifiers.shift && shifted_physical_key(expected.as_str()) == Some(key.as_str()))
    };
    combo["key"].as_str().is_some_and(matches_key)
        || combo["code"].as_str().is_some_and(|code| {
            let physical = physical_code_key(code);
            matches_key(physical)
                || (code == "NumpadAdd" && key == "numpadadd")
                || (code == "NumpadSubtract" && key == "numpadsubtract")
        })
}

impl AppView {
    pub(super) fn action_binding(action: &str) -> Option<(String, String)> {
        keymap().iter().find(|binding| binding["action"] == action).map(|binding| {
            (
                binding["label"].as_str().unwrap_or_default().to_owned(),
                binding["display"].as_str().unwrap_or_default().to_owned(),
            )
        })
    }
    pub(super) fn menu_move(len: usize, current: Option<usize>, key: &str) -> Option<usize> {
        if len == 0 {
            return None;
        }
        match key {
            "down" => Some(current.map_or(0, |index| (index + 1) % len)),
            "up" => Some(current.map_or(len - 1, |index| (index + len - 1) % len)),
            "home" => Some(0),
            "end" => Some(len - 1),
            _ => None,
        }
    }
    pub(super) fn menu_enabled(
        len: usize,
        enabled: impl Fn(usize) -> bool,
        current: impl Fn(usize) -> bool,
    ) -> Option<(Vec<usize>, usize)> {
        let rows: Vec<_> = (0..len).filter(|&index| enabled(index)).collect();
        if rows.is_empty() {
            return None;
        }
        let current = rows.iter().position(|&index| current(index)).unwrap_or(0);
        Some((rows, current))
    }
    pub(super) fn history_shortcut_kind(keystroke: &Keystroke) -> Option<bool> {
        if !(keystroke.modifiers.control || keystroke.modifiers.platform) || keystroke.modifiers.alt
        {
            return None;
        }
        if keystroke.key.eq_ignore_ascii_case("z") {
            Some(keystroke.modifiers.shift)
        } else if keystroke.key.eq_ignore_ascii_case("y") && !keystroke.modifiers.shift {
            Some(true)
        } else {
            None
        }
    }

    pub(super) fn history_shortcut(&mut self, redo: bool, cx: &mut Context<Self>) -> bool {
        if self.home
            || self.modal.is_some()
            || self.panel == Some("settings")
            || self.inline_text.is_some()
            || self.text_draft.is_some()
        {
            return false;
        }
        self.flush_properties(cx);
        if redo {
            self.redo(cx);
        } else {
            self.undo(cx);
        }
        cx.notify();
        true
    }

    pub(super) fn key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = normalized(event.keystroke.key.as_str());
        let key = key.as_str();
        let code_input = self.code_has_focus(window, cx);
        if code_input && !code_allows_parent_key(&event.keystroke)
            && !(key == "escape" && self.modal.is_some())
        {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        if key == "f"
            && (modifiers.control || cfg!(target_os = "macos") && modifiers.platform)
            && !modifiers.alt
            && !modifiers.shift
            && self.modal.is_none()
            && self.focus.is_focused(window)
            && self.find_code(window, cx)
        {
            cx.stop_propagation();
            return;
        }
        if self.vector_edit.is_some() && self.vector_edit_key(key, modifiers, cx) {
            cx.stop_propagation();
            return;
        }
        if self.palette_open {
            let handled = match key {
                "escape" => {
                    self.palette_open = false;
                    window.focus(&self.focus);
                    true
                }
                "down" => {
                    self.palette_move(1, cx);
                    true
                }
                "up" => {
                    self.palette_move(-1, cx);
                    true
                }
                "home" => {
                    self.palette_edge(true, cx);
                    true
                }
                "end" => {
                    self.palette_edge(false, cx);
                    true
                }
                "enter" => {
                    self.palette_run_active(window, cx);
                    true
                }
                _ => false,
            };
            if handled {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if self.paste_choice.is_some() {
            let handled = match key {
                "escape" => {
                    self.paste_choice = None;
                    window.focus(&self.focus);
                    true
                }
                "enter" => {
                    self.confirm_paste_choice(window, cx);
                    true
                }
                "left" | "right" => {
                    if let Some(choice) = &mut self.paste_choice {
                        choice.linked = !choice.linked;
                    }
                    true
                }
                _ => false,
            };
            if handled {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if self.panel == Some("menu") && self.menu_key(key, event, window, cx) {
            cx.stop_propagation();
            return;
        }
        if key == "enter" && can_finish_polygon_on_enter(self.tool, &self.polygon_points) {
            self.finish_polygon(cx);
            return;
        }
        if key == "escape" && self.floating.cancel() {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if key == "escape" && self.guide_drag.iter().any(Option::is_some) {
            self.guide_drag = [None; 2];
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if key == "escape" && self.artwork_drag.take().is_some() {
            self.artwork_hover = None;
            cx.notify();
            return;
        }
        if key == "escape" {
            if self.project_find_open() {
                self.close_project_find_replace(window, cx);
                cx.stop_propagation();
                return;
            }
            if self.cache.remove("layer-rename").is_some() {
                self.fields.reset("layer-rename-input");
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if self.cache.remove("view-rename").is_some() {
                self.fields.reset("view-rename-input");
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if let Some(panel) = self.cache.remove("layers-toolbar-panel") {
                if panel.as_str() == Some("search") {
                    self.fields.reset("layers-search");
                }
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if self.cache.contains_key("layer-menu") {
                self.close_layer_menu(window);
                cx.notify();
                return;
            }
            if matches!(self.modal, Some(Modal::UpdateInstalled))
                || self.pending.iter().any(|p| p.command == "install_update")
            {
                return;
            }
            if self.width_preview.take().is_some() {
                self.refresh();
                cx.notify();
                return;
            }
            if self.context_menu.take().is_some() {
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if self.layer_field.take().is_some() {
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if self.inline_text.is_some() {
                self.commit_inline_text(cx);
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if self.text_draft.is_some() {
                self.commit_text_draft(cx);
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if self.eyedropper.take().is_some() {
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if self.open_element_request.take().is_some() {
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if self.request_draft.take().is_some() {
                self.fields.reset("request-draft");
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if let Some(inline) = self.cache.get("inline-edit")
                && inline["projectId"] == json!(self.session.project().id)
                && inline["status"] != "working"
            {
                let dismissed = format!("inline-dismissed:{}", self.session.project().id);
                self.cache.insert(dismissed, inline["runId"].clone());
                self.cache.remove("inline-edit");
                self.cache.remove("inline-bar-focused");
                self.cache.remove("inline-bar-pos");
                self.cache.remove("request-card-drag");
                self.fields.reset("inline-followup");
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if !self.polygon_points.is_empty() || self.pointer_start.is_some() {
                self.set_tool("select");
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            self.hold_pan = false;
            self.hold_zoom = false;
            self.paint_format = false;
            self.cache.remove("close-after-save");
            if self.modal.is_some() {
                self.modal = None;
                self.cache.remove("quit-save-queue");
                self.cache.remove("quit-save-after-flush");
                self.cache.remove("quit-after-flush");
                self.cache.remove("update-version");
                self.cache.remove("restart-interface");
                self.cache.remove("playing-preview");
            } else if self.panel.is_some() {
                self.clear_settings_credentials();
                self.panel = None;
            } else if self.play.is_some() {
                self.toggle_play(window, cx);
            } else if self.preview_open() {
                self.preview(window, cx);
            } else if let Some(id) = self.cancellable_generation() {
                self.invoke("cancel_generation", json!({"jobId":id}), cx);
            } else if self.drag.is_some() || self.reference_resize.is_some() {
                self.drag = None;
                self.reference_resize = None;
                self.reference_preview_position = None;
                self.refresh();
            } else if escape_exits_tool(self.tool) {
                self.set_tool("select");
            } else if self.selected.is_some()
                || !self.additional.is_empty()
                || !self.selected_items.is_empty()
                || self.reference.is_some()
                || self.pointer.is_some()
            {
                self.boundary = self.selected.map(|(page, _, size)| (page, size));
                self.clear_selection();
                self.refresh();
            } else {
                self.boundary = None;
                self.refresh();
            }
            window.focus(&self.focus);
            cx.notify();
            return;
        }
        if self.modal.is_some() || self.choosing_file() {
            return;
        }
        if self.panel == Some("settings") {
            return;
        }
        let input = code_input || window.has_focused_input(cx) || self.cef_inline_editing();
        if self.cef_inline_editing() {
            let mods = event.keystroke.modifiers;
            if (mods.control || mods.platform) && !mods.alt && !mods.shift {
                match key {
                    "c" => {
                        self.cef_inline_copy(false);
                        cx.stop_propagation();
                        return;
                    }
                    "x" => {
                        self.cef_inline_copy(true);
                        cx.stop_propagation();
                        return;
                    }
                    "v" => {
                        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                            self.cef_inline_paste(&text);
                        }
                        cx.stop_propagation();
                        return;
                    }
                    _ => {}
                }
            } else if !(mods.control || mods.platform) {
                self.cef_key(&event.keystroke, false, window);
                cx.stop_propagation();
                return;
            }
        }
        let modifiers = event.keystroke.modifiers;
        if self.home
            && !input
            && key == "tab"
            && !modifiers.control
            && !modifiers.platform
            && !modifiers.alt
        {
            if modifiers.shift {
                window.focus_prev();
            } else {
                window.focus_next();
            }
            cx.stop_propagation();
            return;
        }
        if !input
            && !self.home
            && !self.presenting()
            && !modifiers.control
            && !modifiers.platform
            && !modifiers.alt
            && !modifiers.shift
        {
            if key == "space" {
                self.hold_pan = true;
                cx.notify();
                return;
            }
            if key == "z" {
                self.hold_zoom = true;
                cx.notify();
                return;
            }
        }
        for binding in keymap() {
            if (self.home || self.workspace["project"].is_null())
                && binding["withoutProject"] != true
            {
                continue;
            }
            if event.is_held && binding["repeat"] == false {
                continue;
            }
            let text_layer = self
                .hit()
                .is_some_and(|h| h.element.kind == ElementKind::Text);
            if binding["textLayer"] == true && !text_layer && !input {
                continue;
            }
            if binding["yieldsToText"] == true && (text_layer || input) {
                continue;
            }
            let scope = if self.presenting() {
                Some("presentation")
            } else {
                None
            };
            if binding["scope"].as_str() != scope || input && binding["inText"] != true {
                continue;
            }
            let matches = binding["keys"]
                .as_array()
                .is_some_and(|keys| keys.iter().any(|combo| combo_matches(combo, &event.keystroke)));
            if matches {
                let inline_text_editing = self.inline_text.is_some() || self.text_draft.is_some();
                if input
                    && !matches!(
                        binding["action"].as_str(),
                        Some("save" | "saveAs" | "preview" | "projectFindReplace")
                    )
                    && !(inline_text_editing
                        && matches!(binding["action"].as_str(), Some("bold" | "italic")))
                {
                    continue;
                }
                if self.perform(
                    binding["action"].as_str().unwrap_or_default(),
                    key,
                    window,
                    cx,
                ) {
                    cx.stop_propagation();
                    return;
                }
            }
        }
        self.cef_key(&event.keystroke, false, window);
    }

    fn cancellable_generation(&self) -> Option<Value> {
        if let Some(id) = self.pending.iter().find_map(|p| {
            matches!(p.command.as_str(), "start_generation" | "retry_generation")
                .then(|| p.args["jobId"].clone())
                .filter(|id| id.is_string())
        }) {
            return Some(id);
        }
        let job = self.cache.get("generation")?;
        matches!(job["status"].as_str(), Some("prepared" | "generating"))
            .then(|| job["jobId"].clone())
            .filter(|id| id.is_string())
    }
    pub(super) fn can_action(&self, action: &str) -> bool {
        if (self.home || self.workspace["project"].is_null())
            && binding_for(action).is_none_or(|binding| binding["withoutProject"] != true)
        {
            return false;
        }
        match action {
            "undo" => self.workspace["canUndo"] == true && !self.native_busy,
            "redo" => self.workspace["canRedo"] == true && !self.native_busy,
            "recoverUnsaved" => !self.recoveries().is_empty(),
            "checkUpdates" => !self.pending.iter().any(|p| p.command == "check_for_updates"),
            "group" => self.selection().len() >= 2,
            "ungroup" => self.ungroup_target().is_some(),
            "wrapInStack" => wrap_in_stack_command(&self.selection()).is_some(),
            "distributeHorizontal" | "distributeVertical" => self.selection().len() >= 3,
            "bold" | "italic" => self
                .hit()
                .is_some_and(|hit| hit.element.kind == ElementKind::Text),
            "requestFromShape" => !self.selection().is_empty(),
            "selectChild" => self
                .hit()
                .is_some_and(|hit| !hit.element.children.is_empty()),
            "duplicate" => !self.selection().is_empty()
                || self.has_copyable_items()
                || self.can_duplicate_focused_layout(),
            "paste" | "pasteChoice" | "pasteStyle" | "copyStyle" | "paintFormat"
            | "delete" | "forward" | "backward" | "front" | "back" | "alignLeft"
            | "alignCentre" | "alignRight" | "alignTop" | "alignMiddle" | "alignBottom"
            | "flipHorizontal" | "flipVertical" | "toggleHidden" | "toggleLocked"
            | "copy" | "cut" | "link" | "unlink" | "renameLayer" | "fontSizeUp"
            | "fontSizeDown" => !self.selection().is_empty(),
            action if action.starts_with("opacity") => !self.selection().is_empty(),
            _ => true,
        }
    }
    pub(super) fn disabled_reason(&self, action: &str) -> String {
        if self.home || self.workspace["project"].is_null() {
            return if self.workspace["project"].is_object() {
                "Return to the canvas to use this command.".into()
            } else {
                "Open a project to use this command.".into()
            };
        }
        match action {
            "undo" | "redo" => format!("No changes to {action}."),
            "checkUpdates" => "An update check is already running.".into(),
            "recoverUnsaved" => "No recovered projects are available.".into(),
            "group" => "Select at least two layers in the same boundary.".into(),
            "ungroup" => "Select one group.".into(),
            "wrapInStack" => "Select one or more layers in the same boundary.".into(),
            "requestFromShape" => "Select one layer.".into(),
            "distributeHorizontal" | "distributeVertical" => {
                "Select at least three layers.".into()
            }
            "selectChild" => "Select a layer with children.".into(),
            "bold" | "italic" => "Edit text to change its formatting.".into(),
            "fontSizeUp" | "fontSizeDown" => {
                "Select a text layer without editing its text.".into()
            }
            "paste" | "pasteChoice" => {
                "Copy layers and choose a boundary to paste into.".into()
            }
            _ => "Select layers or a boundary that supports this command.".into(),
        }
    }
    pub(super) fn recoveries(&self) -> Vec<Value> {
        self.workspace["recoveries"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }
    pub(super) fn perform(
        &mut self,
        action: &str,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match action {
            "new" => {
                self.flush_properties(cx);
                self.web = None;
                self.close_preview_cef();
                self.preview_url = None;
                self.cache.remove("playing-preview");
                self.hold_pan = false;
                self.hold_zoom = false;
                self.play = None;
                self.home = true;
            }
            "play" => self.toggle_play(window, cx),
            "nextSlide" => self.slide(1, window, cx),
            "previousSlide" => self.slide(-1, window, cx),
            "togglePresenterNotes" => self.toggle_presenter_notes(),
            "exitPresentation" => self.toggle_play(window, cx),
            "projectFindReplace" => self.open_project_find_replace(window, cx),
            "hidePanels" => self.panels_hidden = !self.panels_hidden,
            "toggleRulers" => self.show_rulers = !self.show_rulers,
            "toggleGuides" => self.show_guides = !self.show_guides,
            "toggleLockGuides" => self.toggle_guides_locked(cx),
            "clearGuides" => self.clear_ruler_guides(cx),
            "minimap" => {
                self.minimap_preference = if self.minimap_visible(window) {
                    "off"
                } else {
                    "on"
                };
            }
            "saveView" => self.save_view(key, cx),
            "goToView" => self.go_to_view(key, cx),
            "open" => self.open(window, cx),
            "save" => self.save(cx),
            "saveAs" => self.save_as(cx),
            "closeProject" => self.close_tab(self.session.project().id.to_string(), cx),
            "undo" => self.undo(cx),
            "redo" => self.redo(cx),
            "preview" => self.preview(window, cx),
            "export" => self.show_panel("export", cx),
            "styleGuide" => self.show_panel("style", cx),
            "askAI" => {
                if let [hit] = self.selection().as_slice() {
                    self.open_element_request(hit.page, hit.element.id, hit.size, window, cx);
                    return true;
                }
                if self.selection().is_empty()
                    && let Some(pointer_id) = self.pointer
                {
                    self.open_pointer_request(pointer_id, window, cx);
                    return true;
                }
                let active_inline = self.cache.get("inline-edit").is_some_and(|v| {
                    v["projectId"] == json!(self.session.project().id)
                        && !matches!(
                            v["status"].as_str().unwrap_or_default(),
                            "" | "idle" | "cancelled" | "working"
                        )
                });
                if active_inline && self.fields.contains("inline-followup") {
                    self.cache.insert("inline-bar-focused".into(), json!(true));
                    let input =
                        self.fields
                            .state("inline-followup", "", FieldMode::Single, window, cx);
                    input.update(cx, |input, cx| input.focus(window, cx));
                    cx.notify();
                } else {
                    self.begin_request_on_selection(cx);
                }
            }
            "boundaryTool" => self.set_tool("boundary"),
            "requestTool" => self.set_tool("request"),
            "pointerTool" => self.set_tool("pointer"),
            "noteTool" => self.set_tool("note"),
            "imageTool" => self.pick_image(cx),
            "insert" => self.show_panel("insert", cx),
            "selectTool" => self.set_tool("select"),
            "transformTool" => self.activate_artwork_tool(),
            "panTool" => self.set_tool("pan"),
            "rectTool" => self.set_tool("rectangle"),
            "textTool" => self.set_tool("text"),
            "ellipseTool" => self.set_tool("ellipse"),
            "lineTool" => self.set_tool("line"),
            "penTool" => self.begin_pen_tool(cx),
            "pointEditorTool" => self.begin_point_editor_tool(cx),
            "selectAll" => {
                self.additional = select_all_hit_keys(&self.hits, self.selected);
                if self.selected.is_none() {
                    self.selected = self.additional.pop_first();
                }
            }
            "copyStyle" => self.copy_style(cx),
            "pasteStyle" => self.paste_style(cx),
            "paintFormat" => {
                self.copy_style(cx);
                self.paint_format = true;
            }
            "pasteChoice" => self.open_paste_choice(window, cx),
            "copy" => {
                self.paste_count = 0;
                self.copy_selection(false, cx)
            }
            "cut" => {
                self.paste_count = 0;
                self.copy_selection(true, cx)
            }
            "paste" => self.paste(false, window, cx),
            "duplicate" => {
                if let Some((page, size)) = self.focused_duplicate_layout() {
                    self.duplicate_page_size(page, size, cx);
                } else if !self.selection().is_empty() || self.has_copyable_items() {
                    self.paste(true, window, cx);
                }
            }
            "renameLayer" => {
                if !self.panels_hidden
                    && self.layers_focus.is_focused(window)
                    && let Some((_, id, _)) = self.selected
                {
                    self.fields.reset("layer-rename-input");
                    self.cache.insert("layer-rename".into(), json!(id));
                } else if self.selected.is_some() {
                    self.panels_hidden = false;
                    self.focus_name = true;
                }
            }
            "requestFromShape" => self.request_from_shape(cx),
            "selectChild" => {
                if let Some(hit) = self.hit() {
                    if hit.element.kind == ElementKind::Text {
                        let target = (hit.page, hit.element.id, hit.size);
                        self.start_inline_text(target, window, cx);
                    } else if let Some(child) = hit.element.children.first() {
                        self.selected = Some((hit.page, child.id, hit.size));
                        self.additional.clear();
                        self.selected_items.clear();
                    }
                }
            }
            "selectParent" => {
                if let Some(hit) = self.hit()
                    && let Some((Some(parent), _)) = self.location(hit)
                {
                    self.selected = Some((hit.page, parent, hit.size));
                    self.additional.clear();
                    self.selected_items.clear();
                }
            }
            "adaptLayout" => {
                let project = self.session.project();
                if let Some((page, target)) = self.active_layout_in(project) {
                    let (page_id, source_size_id, size_id) = (page.id, page.base_size_id(), target.id);
                    if source_size_id != size_id {
                        self.execute(Command::AdaptLayout { page_id, source_size_id, size_id }, cx);
                    }
                }
            }
            "adaptToSlide" | "adaptToSocial" | "adaptToStory" => {
                let project = self.session.project();
                if let Some((page, source)) = self.active_layout_in(project) {
                    let (output, suffix, label, width, height) = match action {
                        "adaptToSlide" => (desegnos_core::OutputType::Slide, "Slide", "Slide 16:9", 1920, 1080),
                        "adaptToStory" => (desegnos_core::OutputType::Image, "Story", "Story 1080×1920", 1080, 1920),
                        _ => (desegnos_core::OutputType::Image, "Social", "Social 1080×1080", 1080, 1080),
                    };
                    let right = project
                        .pages
                        .iter()
                        .flat_map(|p| &p.sizes)
                        .map(|layout| layout.x + f64::from(layout.width))
                        .fold(source.x, f64::max);
                    let new_page_id = Uuid::new_v4();
                    let new_size_id = Uuid::new_v4();
                    let name = format!("{} ({suffix})", page.name);
                    let path = format!("/adapted-{}", &new_page_id.simple().to_string()[..8]);
                    let dest_page = desegnos_core::Page {
                        id: new_page_id,
                        name,
                        path,
                        output,
                        included: true,
                        background: page.background.clone(),
                        appearance: page.appearance,
                        sizes: vec![desegnos_core::PageSize {
                            id: new_size_id,
                            label: label.into(),
                            width,
                            height,
                            x: right + 160.0,
                            y: source.y,
                            kind: desegnos_core::BoundaryKind::Screen,
                            elements: Default::default(),
                            code: None,
                        }]
                        .into(),
                    };
                    let selected_element_ids: Vec<Uuid> = self
                        .selection()
                        .into_iter()
                        .filter(|hit| hit.page == page.id && hit.size == source.id)
                        .map(|hit| hit.element.id)
                        .collect();
                    self.execute(
                        Command::AdaptBoundaryToOutput {
                            source_page_id: page.id,
                            source_size_id: source.id,
                            page: dest_page,
                            selected_element_ids,
                        },
                        cx,
                    );
                    self.select_boundary_size(new_page_id, new_size_id, cx);
                }
            }
            "delete" => self.delete_selection(cx),
            "nudge" | "nudgeFar" => {
                let step = if action == "nudgeFar" { 10. } else { 1. };
                let (dx, dy) = match key {
                    "left" => (-step, 0.),
                    "right" => (step, 0.),
                    "up" => (0., -step),
                    "down" => (0., step),
                    _ => (0., 0.),
                };
                self.nudge(dx, dy, cx);
            }
            "forward" | "backward" | "front" | "back" => self.reorder_selection(action, cx),
            "wrapInStack" => {
                if let Some(command) = wrap_in_stack_command(&self.selection()) {
                    self.execute(command, cx);
                }
            }
            "group"
            | "ungroup"
            | "link"
            | "unlink"
            | "toggleHidden"
            | "toggleLocked"
            | "flipHorizontal"
            | "flipVertical"
            | "bold"
            | "italic"
            | "fontSizeUp"
            | "fontSizeDown"
            | "alignLeft"
            | "alignCentre"
            | "alignRight"
            | "alignTop"
            | "alignMiddle"
            | "alignBottom"
            | "distributeHorizontal"
            | "distributeVertical" => self.edit_selection(action, cx),
            op if op.starts_with("opacity") => self.edit_selection(op, cx),
            "fitAll" => self.fit(window),
            "zoomIn" | "zoomOut" | "zoomReset" => self.zoom_step(action, window),
            "fitSelection" => {
                if let Some(rect) = self.hit().map(|hit| hit.rect) {
                    self.camera = self.fit_camera(window, rect);
                }
            }
            "commandPalette" => {
                self.fields.reset("command-search");
                self.palette_active = None;
                self.palette_opens += 1;
                self.palette_open = true;
            }
            "help" => self.show_panel("help", cx),
            _ => return false,
        }
        cx.notify();
        true
    }
}

fn can_finish_polygon_on_enter(tool: &str, polygon_points: &[desegnos_core::RequestPoint]) -> bool {
    tool == "request" && !polygon_points.is_empty()
}

fn escape_exits_tool(tool: &str) -> bool {
    tool != "select"
}

pub(super) fn wrap_in_stack_command(selection: &[Hit]) -> Option<Command> {
    let first = selection.first()?;
    if !selection.iter().all(|hit| hit.page == first.page) {
        return None;
    }
    Some(Command::StackElements {
        page_id: first.page,
        ids: selection.iter().map(|hit| hit.element.id).collect(),
    })
}

fn select_all_hit_keys(
    hits: &[Hit],
    selected: Option<(Uuid, Uuid, Uuid)>,
) -> BTreeSet<(Uuid, Uuid, Uuid)> {
    hits.iter()
        .filter(|h| h.editable && selected.is_none_or(|(_, _, size)| h.size == size))
        .map(|h| (h.page, h.element.id, h.size))
        .collect()
}

#[cfg(test)]
mod code_shortcut_tests {
    use super::{
        AppView, binding_for, can_finish_polygon_on_enter, code_allows_parent_key, combo_matches,
        escape_exits_tool, select_all_hit_keys, wrap_in_stack_command,
    };
    use crate::app::{ElementHandle, Hit};
    use desegnos_core::{Command, ElementKind, Rect, empty_element};
    use gpui::Keystroke;
    use std::collections::BTreeSet;
    use uuid::Uuid;

    #[test]
    fn select_all_skips_hidden_and_locked_group_children() {
        let size_a = Uuid::new_v4();
        let size_b = Uuid::new_v4();
        let make_hit = |size: Uuid, painted: bool, editable: bool, locked: bool| {
            let rect = Rect {
                x: 0.,
                y: 0.,
                width: 40.,
                height: 20.,
            };
            let mut element = empty_element(ElementKind::Box, rect);
            element.visible = painted;
            element.locked = locked;
            Hit {
                page: Uuid::nil(),
                size,
                element: ElementHandle::owned(element),
                rect,
                parent: None,
                index: 0,
                painted,
                editable,
                visual: None,
            }
        };
        let editable_a = make_hit(size_a, true, true, false);
        let hidden_a = make_hit(size_a, false, false, false);
        let locked_group_child_a = make_hit(size_a, true, false, false);
        let editable_b = make_hit(size_b, true, true, false);
        let hits = vec![
            editable_a.clone(),
            hidden_a,
            locked_group_child_a,
            editable_b.clone(),
        ];

        assert_eq!(
            select_all_hit_keys(&hits, None),
            BTreeSet::from([
                (editable_a.page, editable_a.element.id, editable_a.size),
                (editable_b.page, editable_b.element.id, editable_b.size),
            ])
        );
        assert_eq!(
            select_all_hit_keys(
                &hits,
                Some((editable_a.page, editable_a.element.id, editable_a.size))
            ),
            BTreeSet::from([(editable_a.page, editable_a.element.id, editable_a.size)])
        );
    }

    #[test]
    fn code_keeps_history_navigation_and_editing_keys_out_of_canvas() {
        for key in ["ctrl-z", "ctrl-shift-z", "ctrl-y", "ctrl-enter", "ctrl-f", "tab", "shift-tab", "h", "v", "r", "delete"] {
            assert!(!code_allows_parent_key(&Keystroke::parse(key).unwrap()), "{key}");
        }
        for key in ["ctrl-s", "ctrl-shift-s"] {
            assert!(code_allows_parent_key(&Keystroke::parse(key).unwrap()), "{key}");
        }
    }

    #[test]
    fn shifted_and_physical_keymap_shortcuts_match_gpui_keystrokes() {
        let matches_action = |action: &str, spec: &str| {
            let binding = binding_for(action).unwrap_or_else(|| panic!("missing {action}"));
            let ks = Keystroke::parse(spec).unwrap_or_else(|e| panic!("bad keystroke {spec}: {e}"));
            binding["keys"]
                .as_array()
                .unwrap()
                .iter()
                .any(|combo| combo_matches(combo, &ks))
        };
        assert!(matches_action("fitAll", "shift-!"));
        assert!(matches_action("fitAll", "shift-1"));
        assert!(matches_action("fitSelection", "shift-@"));
        assert!(matches_action("fitSelection", "shift-2"));
        assert!(matches_action("front", "ctrl-shift-}"));
        assert!(matches_action("front", "ctrl-shift-]"));
        assert!(matches_action("back", "ctrl-shift-{"));
        assert!(matches_action("back", "ctrl-shift-["));
        assert!(matches_action("fontSizeUp", "ctrl-shift->"));
        assert!(matches_action("fontSizeDown", "ctrl-shift-<"));
        assert!(matches_action("hidePanels", "ctrl-\\"));
        assert!(matches_action("zoomIn", "ctrl-+"));
        assert!(matches_action("zoomIn", "ctrl-="));
        assert!(matches_action("zoomOut", "ctrl--"));
        assert!(matches_action("redo", "ctrl-shift-z"));
        assert!(matches_action("redo", "ctrl-y"));
        assert!(matches_action("play", "shift-space"));
        assert!(matches_action("delete", "delete"));
        assert!(matches_action("delete", "backspace"));
        assert!(matches_action("wrapInStack", "shift-a"));
        assert!(!matches_action("wrapInStack", "a"));
        assert!(matches_action("toggleRulers", "shift-r"));
        assert!(!matches_action("toggleRulers", "r"));
        assert!(matches_action("toggleGuides", "ctrl-;"));
        assert!(!matches_action("toggleGuides", ";"));
        assert!(matches_action("projectFindReplace", "ctrl-shift-f"));
        assert!(!matches_action("projectFindReplace", "ctrl-f"));
        assert!(matches_action("togglePresenterNotes", "n"));
        assert!(binding_for("toggleLockGuides").is_some());
        assert_eq!(AppView::history_shortcut_kind(&Keystroke::parse("ctrl-z").unwrap()), Some(false));
        assert_eq!(AppView::history_shortcut_kind(&Keystroke::parse("ctrl-shift-z").unwrap()), Some(true));
        assert_eq!(AppView::history_shortcut_kind(&Keystroke::parse("ctrl-y").unwrap()), Some(true));
        assert_eq!(AppView::history_shortcut_kind(&Keystroke::parse("ctrl-shift-y").unwrap()), None);
    }

    #[test]
    fn escape_exits_armed_tools_and_enter_only_finishes_polygon_in_request_tool() {
        for armed in [
            "insert",
            "rectangle",
            "ellipse",
            "line",
            "text",
            "boundary",
            "note",
            "request",
            "pointer",
            "pan",
            "transform",
        ] {
            assert!(escape_exits_tool(armed), "{armed}");
        }
        assert!(!escape_exits_tool("select"));

        let pts = vec![desegnos_core::RequestPoint { x: 10., y: 20. }];
        assert!(can_finish_polygon_on_enter("request", &pts));
        assert!(!can_finish_polygon_on_enter("select", &pts));
        assert!(!can_finish_polygon_on_enter("request", &[]));
    }

    #[test]
    fn wrap_in_stack_command_requires_non_empty_same_page_selection() {
        let page_a = Uuid::new_v4();
        let page_b = Uuid::new_v4();
        let size = Uuid::new_v4();
        let make_hit = |page: Uuid| {
            let rect = Rect {
                x: 0.,
                y: 0.,
                width: 40.,
                height: 20.,
            };
            Hit {
                page,
                size,
                element: ElementHandle::owned(empty_element(ElementKind::Box, rect)),
                rect,
                parent: None,
                index: 0,
                painted: true,
                editable: true,
                visual: None,
            }
        };
        assert!(wrap_in_stack_command(&[]).is_none());
        let first = make_hit(page_a);
        let second = make_hit(page_a);
        let other = make_hit(page_b);
        assert!(matches!(
            wrap_in_stack_command(std::slice::from_ref(&first)),
            Some(Command::StackElements { page_id, ids })
                if page_id == page_a && ids == vec![first.element.id]
        ));
        assert!(matches!(
            wrap_in_stack_command(&[first.clone(), second.clone()]),
            Some(Command::StackElements { page_id, ids })
                if page_id == page_a && ids == vec![first.element.id, second.element.id]
        ));
        assert!(wrap_in_stack_command(&[first, other]).is_none());
    }
}
