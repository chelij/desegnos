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
fn normalized(key: &str) -> String {
    match key.to_ascii_lowercase().as_str() {
        "arrowleft" => "left".into(),
        "arrowright" => "right".into(),
        "arrowup" => "up".into(),
        "arrowdown" => "down".into(),
        " " => "space".into(),
        other => other.into(),
    }
}

impl AppView {
    /// The label and shortcut a keymap action shows in menus.
    pub(super) fn action_binding(action: &str) -> Option<(String, String)> {
        keymap().iter().find(|binding| binding["action"] == action).map(|binding| {
            (
                binding["label"].as_str().unwrap_or_default().to_owned(),
                binding["display"].as_str().unwrap_or_default().to_owned(),
            )
        })
    }
    pub(super) fn available_bindings(&self) -> Vec<Value> {
        keymap()
            .iter()
            .filter(|b| {
                b["palette"] != false
                    && b["scope"].is_null()
                    && (!self.home && self.workspace["project"].is_object()
                        || b["withoutProject"] == true)
            })
            .flat_map(|binding| {
                if matches!(binding["action"].as_str(), Some("nudge" | "nudgeFar")) {
                    [
                        ("left", "left"),
                        ("right", "right"),
                        ("up", "up"),
                        ("down", "down"),
                    ]
                    .into_iter()
                    .map(|(key, direction)| {
                        let mut item = binding.clone();
                        item["label"] = json!(format!(
                            "{} {direction}",
                            binding["label"].as_str().unwrap_or("Nudge")
                        ));
                        item["paletteKey"] = json!(key);
                        item
                    })
                    .collect::<Vec<_>>()
                } else {
                    vec![binding.clone()]
                }
            })
            .collect()
    }
    pub(super) fn key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if self.panel == Some("palette") {
            let handled = match key {
                "escape" => {
                    self.panel = None;
                    window.focus(&self.focus);
                    true
                }
                "arrowdown" => {
                    self.palette_move(1, cx);
                    true
                }
                "arrowup" => {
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
                "arrowleft" | "arrowright" => {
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
        if key == "enter" && !self.polygon_points.is_empty() {
            self.finish_polygon(cx);
            return;
        }
        if key == "escape" {
            if self.cache.remove("layer-menu").is_some() {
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
                cx.notify();
                return;
            }
            if self.layer_field.take().is_some() {
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if self.inline_text.is_some() {
                // Escape commits the edit, as in the reference, and returns the keyboard to
                // the canvas.
                self.commit_inline_text(cx);
                window.focus(&self.focus);
                cx.notify();
                return;
            }
            if self.text_draft.is_some() {
                // Escape commits the typing, as in the reference; nothing typed creates nothing.
                self.commit_text_draft(cx);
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
                self.cache.remove("retry-generation");
                self.cache.remove("playing-preview");
            } else if self.panel.is_some() {
                self.panel = None;
            } else if self.play.is_some() {
                self.toggle_play(window, cx);
            } else if self.preview_open() {
                self.preview(window, cx);
            } else if let Some(id) = self.cancellable_generation() {
                self.invoke("cancel_generation", json!({"jobId":id}), cx);
            } else if self.drag.is_some() {
                self.drag = None;
                self.refresh();
            } else if self.selected.is_some()
                || !self.additional.is_empty()
                || !self.selected_items.is_empty()
                || self.reference.is_some()
                || self.pointer.is_some()
            {
                // React clears the layer selection first and leaves its page focused, so
                // Properties shows the page; a second Escape then clears that too.
                self.boundary = self.selected.map(|(page, _, size)| (page, size));
                self.selected = None;
                self.additional.clear();
                self.selected_items.clear();
                self.reference = None;
                self.pointer = None;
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
        let input = window.has_focused_input(cx);
        let modifiers = event.keystroke.modifiers;
        // React's Home page is a normal tab sequence; the body itself is not in it.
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
                    break;
                }
            }
        }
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
        matches!(job["status"].as_str(), Some("generating" | "applying" | "ready"))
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
            "group" | "stack" => self.selection().len() >= 2,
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
            "stack" => "Select layers in the same boundary.".into(),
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
                self.cache.remove("request-area");
                self.cache.remove("request-targets");
                self.show_panel("request", cx);
            }
            "boundaryTool" => self.set_tool("boundary"),
            "requestTool" => self.set_tool("request"),
            "pointerTool" => self.set_tool("pointer"),
            "noteTool" => self.set_tool("note"),
            "imageTool" => self.pick_image(cx),
            "insert" => self.show_panel("insert", cx),
            "selectTool" => self.set_tool("select"),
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
                        // Enter starts editing the layer in place on the canvas.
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
                if let Some((page_id, _, size_id)) = self.selected {
                    self.execute(Command::AdaptSize { page_id, size_id }, cx);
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
            | "stack"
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
            // React fits the selection with the same fitCamera as "Fit all".
            "fitSelection" => {
                if let Some(rect) = self.hit().map(|hit| hit.rect) {
                    self.camera = self.fit_camera(window, rect);
                }
            }
            "commandPalette" => {
                self.fields.reset("command-search");
                self.palette_active = None;
                self.show_panel("palette", cx);
            }
            "help" => self.show_panel("help", cx),
            _ => return false,
        }
        cx.notify();
        true
    }
}
