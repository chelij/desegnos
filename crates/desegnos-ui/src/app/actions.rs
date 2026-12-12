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
    pub(super) fn is_history_shortcut(keystroke: &Keystroke) -> bool {
        keystroke.key.eq_ignore_ascii_case("z")
            && (keystroke.modifiers.control || keystroke.modifiers.platform)
            && !keystroke.modifiers.alt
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
        let code_input = self.code_has_focus(window, cx);
        if code_input && !code_allows_parent_key(&event.keystroke) {
            return;
        }
        let key = normalized(event.keystroke.key.as_str());
        let key = key.as_str();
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
        if key == "enter" && !self.polygon_points.is_empty() {
            self.finish_polygon(cx);
            return;
        }
        if key == "escape" && self.floating.cancel() {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if key == "escape" && self.artwork_drag.take().is_some() {
            cx.notify();
            return;
        }
        if key == "escape" && self.tool == "transform" && self.panel.is_none() && self.modal.is_none() {
            self.set_tool("select");
            cx.notify();
            return;
        }
        if key == "escape" {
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
                self.width_slider = None;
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
                self.cache.remove("inline-history-open");
                self.cache.remove("inline-bar-pos");
                self.cache.remove("request-card-drag");
                self.fields.reset("inline-followup");
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if !self.polygon_points.is_empty() {
                self.polygon_points.clear();
                self.request_cursor = None;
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
        let input = code_input || window.has_focused_input(cx);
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
            let matches = binding["keys"].as_array().is_some_and(|keys| {
                keys.iter().any(|combo| {
                    if combo["mod"].as_bool().unwrap_or(false)
                        != (modifiers.control || modifiers.platform)
                        || combo["alt"].as_bool().unwrap_or(false) != modifiers.alt
                        || combo["shift"]
                            .as_bool()
                            .is_some_and(|shift| shift != modifiers.shift)
                    {
                        return false;
                    }
                    combo["key"]
                        .as_str()
                        .is_some_and(|expected| normalized(expected) == normalized(key))
                        || combo["code"].as_str().is_some_and(|code| {
                            let physical = code
                                .strip_prefix("Digit")
                                .or_else(|| code.strip_prefix("Key"))
                                .unwrap_or(match code {
                                    "Equal" => "=",
                                    "Minus" => "-",
                                    "BracketLeft" => "[",
                                    "BracketRight" => "]",
                                    "Period" => ".",
                                    "Comma" => ",",
                                    other => other,
                                });
                            normalized(physical) == normalized(key)
                        })
                })
            });
            if matches {
                if input
                    && !matches!(
                        binding["action"].as_str(),
                        Some("save" | "saveAs" | "preview")
                    )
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
            "distributeHorizontal" | "distributeVertical" => self.selection().len() >= 3,
            "bold" | "italic" => self
                .hit()
                .is_some_and(|hit| hit.element.kind == ElementKind::Text),
            "requestFromShape" => !self.selection().is_empty(),
            "selectChild" => self
                .hit()
                .is_some_and(|hit| !hit.element.children.is_empty()),
            "paste" | "pasteChoice" | "pasteStyle" | "copyStyle" | "paintFormat" | "duplicate"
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
            "exitPresentation" => self.toggle_play(window, cx),
            "hidePanels" => self.panels_hidden = !self.panels_hidden,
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
            "selectAll" => {
                self.additional = self
                    .hits
                    .iter()
                    .filter(|h| {
                        !h.element.locked && self.selected.is_none_or(|(_, _, size)| h.size == size)
                    })
                    .map(|h| (h.page, h.element.id, h.size))
                    .collect();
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
            "duplicate" => self.paste(true, window, cx),
            "renameLayer" => self.focus_name = true,
            "requestFromShape" => self.request_from_shape(cx),
            "selectChild" => {
                if let Some(hit) = self.hit() {
                    if hit.element.kind == ElementKind::Text {
                        let target = (hit.page, hit.element.id, hit.size);
                        self.inline_text = Some(target);
                        self.fields
                            .reset_prefix(&format!("inline-text:{}:", target.1));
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

#[cfg(test)]
mod code_shortcut_tests {
    use super::code_allows_parent_key;
    use gpui::Keystroke;

    #[test]
    fn code_keeps_history_navigation_and_editing_keys_out_of_canvas() {
        for key in ["ctrl-z", "ctrl-shift-z", "ctrl-enter", "ctrl-f", "tab", "shift-tab", "h", "v", "r", "delete"] {
            assert!(!code_allows_parent_key(&Keystroke::parse(key).unwrap()), "{key}");
        }
        for key in ["ctrl-s", "ctrl-shift-s"] {
            assert!(code_allows_parent_key(&Keystroke::parse(key).unwrap()), "{key}");
        }
    }
}
