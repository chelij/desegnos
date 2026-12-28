use super::*;
use std::sync::OnceLock;

pub(super) fn keymap() -> &'static Vec<Value> {
    static MAP: OnceLock<Vec<Value>> = OnceLock::new();
    MAP.get_or_init(|| {
        serde_json::from_str(include_str!("../../assets/keymap.json")).expect("bundled keymap")
    })
}
pub(super) fn shortcut_label(action: &str) -> String {
    binding_for(action).map(|binding| binding_label(binding,cfg!(target_os="macos"))).unwrap_or_default()
}
pub(super) fn action_tooltip(action:&str,label:&str)->String{
    let keys=shortcut_label(action);if keys.is_empty(){label.into()}else{format!("{label} · {keys}")}
}
fn binding_for(action: &str) -> Option<&'static Value> {
    keymap().iter().find(|binding| binding["action"] == action)
}
fn combo_platform(combo:&Value,mac:bool)->bool{
    match combo["os"].as_str(){Some("mac")=>mac,Some("nonMac")=>!mac,_=>true}
}
fn combo_modifiers(combo:&Value,mac:bool)->(bool,bool,bool,bool){
    let primary=combo["mod"]==true;
    (combo["ctrl"]==true||primary&&!mac,combo["platform"]==true||primary&&mac,combo["alt"]==true,combo["shift"]==true)
}
fn combo_key(combo:&Value)->Option<String>{
    combo["key"].as_str().or_else(||combo["code"].as_str().map(physical_code_key)).map(normalized)
}
fn modifier_label(combo:&Value,mac:bool)->String{
    let (ctrl,platform,alt,shift)=combo_modifiers(combo,mac);
    if mac {
        format!("{}{}{}{}",if ctrl{"⌃"}else{""},if platform{"⌘"}else{""},if alt{"⌥"}else{""},if shift{"⇧"}else{""})
    } else {
        format!("{}{}{}{}",if ctrl{"Ctrl+"}else{""},if platform{"Super+"}else{""},if alt{"Alt+"}else{""},if shift{"Shift+"}else{""})
    }
}
pub(super) fn binding_label(binding:&Value,mac:bool)->String{
    let Some(keys)=binding["keys"].as_array()else{return String::new()};
    let mut labels=Vec::new();
    for combo in keys.iter().filter(|k|combo_platform(k,mac)&&k["alias"]!=true){
        let Some(key)=combo_key(combo)else{continue};
        let label=match binding["labelStyle"].as_str(){
            Some("arrows")=>format!("{}Arrows",modifier_label(combo,mac)),
            Some("slots")=>format!("{}1…9",modifier_label(combo,mac)),
            _=>{
                let (ctrl,platform,alt,shift)=combo_modifiers(combo,mac);
                if key=="/"&&shift&&!ctrl&&!platform&&!alt{"?".into()}else{
                    let name=match key.as_str(){
                        "space"=>"Space".into(),"enter"|"return"=>if mac{"↵".into()}else{"Enter".into()},
                        "left"=>"Left".into(),"right"=>"Right".into(),"up"=>"Up".into(),"down"=>"Down".into(),
                        "pagedown"=>"PageDown".into(),"pageup"=>"PageUp".into(),"backspace"=>"Backspace".into(),
                        "delete"=>"Delete".into(),"escape"=>"Escape".into(),"tab"=>"Tab".into(),
                        "home"=>"Home".into(),"end"=>"End".into(),_=>key.to_uppercase()
                    };format!("{}{name}",modifier_label(combo,mac))
                }
            }
        };
        if !labels.contains(&label){labels.push(label);}
    }
    labels.join(" / ")
}
pub(super) fn action_matches(action:&str,key:&Keystroke)->bool{
    binding_for(action).and_then(|b|b["keys"].as_array()).is_some_and(|keys|keys.iter().any(|combo|combo_matches(combo,key)))
}
pub(super) fn action_released(action:&str,key:&Keystroke)->bool{
    binding_for(action).and_then(|b|b["keys"].as_array()).is_some_and(|keys|keys.iter().any(|combo|
        combo_platform(combo,cfg!(target_os="macos"))&&combo_key(combo).is_some_and(|k|k==normalized(&key.key) || key.key_char.as_deref().is_some_and(|c|normalized(c)==k))))
}
pub(super) fn held_physical_key_down(action:&str)->Option<bool>{
    let binding=binding_for(action)?;
    if binding["scope"]!="held"{return None}
    let key=binding["keys"].as_array()?.iter()
        .find(|c|combo_platform(c,cfg!(target_os="macos"))).and_then(combo_key)?;
    crate::platform::x11_shortcut_key_down(&key)
}
pub(super) fn action_gpui_keys(action:&str)->Vec<String>{action_gpui_keys_for(action,cfg!(target_os="macos"))}
fn action_gpui_keys_for(action:&str,mac:bool)->Vec<String>{
    let mut result=Vec::new();
    if let Some(keys)=binding_for(action).and_then(|b|b["keys"].as_array()){
        for combo in keys.iter().filter(|c|combo_platform(c,mac)){
            let Some(key)=combo_key(combo)else{continue};
            let (ctrl,platform,alt,shift)=combo_modifiers(combo,mac);
            let spec=format!("{}{}{}{}{key}",if ctrl{"ctrl-"}else{""},if platform{"cmd-"}else{""},if alt{"alt-"}else{""},if shift{"shift-"}else{""});
            if !result.contains(&spec){result.push(spec)}
        }
    }
    result
}
pub(super) fn project_history_shortcut_allowed(
    code_focused: bool,
    cef_inline_editing: bool,
    input_focused: bool,
) -> bool {
    !code_focused && !cef_inline_editing && !input_focused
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
    keymap().iter().any(|binding|binding["scope"].is_null()&&binding["inText"]==true
        &&binding["textLayer"]!=true
        && binding["keys"].as_array().is_some_and(|keys|keys.iter().any(|combo|combo["canvasOnly"]!=true&&combo_matches(combo,key))))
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
        "'" => Some("\""),
        "/" => Some("?"),
        "`" => Some("~"),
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
            "Quote" => "'",
            "Slash" => "/",
            "Backquote" => "`",
            "Space" => "space",
            "NumpadAdd" => "+",
            "NumpadSubtract" => "-",
            other => other,
        })
}

pub(super) fn combo_matches(combo: &Value, keystroke: &Keystroke) -> bool {
    combo_matches_for(combo,keystroke,cfg!(target_os="macos"))
}
fn combo_matches_for(combo:&Value,keystroke:&Keystroke,mac:bool)->bool{
    let actual=keystroke.modifiers;
    let (ctrl,platform,alt,shift)=combo_modifiers(combo,mac);
    if !combo_platform(combo,mac)
        || (ctrl,platform,alt)!=(actual.control,actual.platform,actual.alt)
        || actual.function {return false}
    let key=normalized(&keystroke.key);
    let matches_key=|expected:&str|{
        let expected=normalized(expected);
        if expected==key && shift==actual.shift {return true}
        // GPUI on Linux and Windows consumes Shift for symbols/digits
        // (Shift+/ is the logical key "?" with shift=false). macOS and
        // alternate layouts may retain Shift. Match the exact shifted glyph,
        // never an unshifted digit or punctuation with missing Shift.
        shift && shifted_physical_key(&expected)==Some(key.as_str())
    };
    combo["key"].as_str().is_some_and(matches_key)
        || combo["code"].as_str().is_some_and(|code|{
            matches_key(physical_code_key(code))
                || (shift==actual.shift && ((code=="NumpadAdd"&&key=="numpadadd")
                    ||(code=="NumpadSubtract"&&key=="numpadsubtract")))
        })
}

impl AppView {
    pub(super) fn action_binding(action: &str) -> Option<(String, String)> {
        keymap().iter().find(|binding| binding["action"] == action).map(|binding| {
            (
                binding["label"].as_str().unwrap_or_default().to_owned(),
                binding_label(binding,cfg!(target_os="macos")),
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
        if action_matches("undo",keystroke){Some(false)}
        else if action_matches("redo",keystroke){Some(true)}else{None}
    }

    pub(super) fn should_handle_project_history(&self, window: &mut Window, cx: &mut App) -> bool {
        if self.preview_has_focus(window) {
            return false;
        }
        let code_focused = self.code_has_focus(window, cx);
        let cef_inline = self.cef_inline_editing();
        let input_focused =
            window.focused_input(cx).is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window))
            || self.fields.has_focused_text_input(window, cx);
        project_history_shortcut_allowed(code_focused, cef_inline, input_focused)
    }

    pub(super) fn key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = normalized(event.keystroke.key.as_str());
        let key = key.as_str();
        let cancel=action_matches("cancel",&event.keystroke);
        if cancel && self.cef_canvas.cancel_deep_layout_pick() {
            cx.stop_propagation(); cx.notify(); return;
        }
        let code_input = self.code_has_focus(window, cx);
        let form_input_focused = code_input
            || window.focused_input(cx).is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window))
            || self.fields.has_focused_text_input(window, cx)
            || self.cef_inline_editing();
        let focus_scope = super::input_router::resolve_focus_scope(
            self.input_router.has_active_gesture(),
            form_input_focused,
            self.preview_has_focus(window),
            !self.input_router.overlays.is_empty() || self.modal.is_some(),
            self.vector_edit.is_some(),
        );
        if focus_scope == super::input_router::FocusScope::ActiveGesture
            && cancel
            && self.cancel_active_gesture(window, cx)
        {
            cx.stop_propagation();
            return;
        }
        // While the Menu trigger owns focus, its open overlay takes
        // navigation before active tools. Enter/Space activate on key-up.
        if self.panel == Some("menu") && self.menu_focus.is_focused(window)
            && self.menu_key(key, event, window, cx)
        {
            cx.stop_propagation();
            return;
        }
        // A focused native control owns its bare Enter/Space activation on
        // key-up. Do not also run a canvas/tool/presentation shortcut on
        // key-down (notably Space advancing a slide before a Notes/Next click).
        // Text inputs, Preview and explicit overlay navigation retain their
        // existing higher-priority routes.
        if matches!(focus_scope,
            super::input_router::FocusScope::Canvas | super::input_router::FocusScope::ActiveTool)
            && !self.focus.is_focused(window)
            && !event.keystroke.modifiers.modified()
            && matches!(key, "enter" | "space")
        {
            return;
        }
        // Rich-text commands belong to the currently focused inline range,
        // not layer Properties, Canvas/Request or project-history shortcuts.
        if self.cef_inline_editing() && self.inline_rich_expected.is_some() {
            let mods=event.keystroke.modifiers;
            if cancel && !mods.control&&!mods.platform&&!mods.alt {
                if self.inline_format_panel.take().is_some() {
                    self.fields.reset("inline-rich-value");
                    window.focus(&self.focus);
                }else{
                    self.cancel_cef_inline_edit();
                    self.inline_format=None;
                }
                cx.stop_propagation();cx.notify();return;
            }
            if self.focus.is_focused(window) {
                let action=["bold","italic","underline","undo","redo"].into_iter().find(|action|action_matches(action,&event.keystroke));
                if let Some(action)=action {
                    if action=="underline"&&self.inline_format.as_ref().is_some_and(|f|f.underline_locked){
                        self.set_notice("Underline comes from the text layer. Change it in Properties.",false,cx);
                    }else{self.cef_inline_format(action,None);}
                    cx.stop_propagation();return;
                }
                if action_matches("inlineApply",&event.keystroke){self.commit_inline_text(cx);cx.stop_propagation();return;}
                if action_matches("inlineLink",&event.keystroke){
                    self.open_inline_format_panel(super::inline_text::InlineFormatPanel::Link,window,cx);
                    cx.stop_propagation();return;
                }
            }
        }
        if self.cef_inline_editing()&&self.inline_rich_expected.is_none()&&self.focus.is_focused(window)
            && ["bold","italic","underline","inlineLink"].iter().any(|a|action_matches(a,&event.keystroke)) {
            self.set_notice("This text uses custom or linked markup. Edit formatting in Code or detach the component.",false,cx);
            cx.stop_propagation();return;
        }
        if self.cef_inline_editing()&&self.inline_format_panel.is_some()&&!self.focus.is_focused(window){return;}
        if focus_scope == super::input_router::FocusScope::EmbeddedCef
            && !(cancel
                && !event.keystroke.modifiers.control
                && !event.keystroke.modifiers.alt
                && !event.keystroke.modifiers.platform)
        {
            return;
        }
        if code_input
            && !code_allows_parent_key(&event.keystroke)
            && !(cancel && self.modal.is_some())
        {
            return;
        }
        if action_matches("findCode",&event.keystroke)
            && self.modal.is_none() && self.focus.is_focused(window)
            && !form_input_focused && self.find_code(window,cx) {
            cx.stop_propagation();return;
        }
        if cancel
            && self.input_router.has_active_gesture()
            && self.cancel_active_gesture(window, cx)
        {
            cx.stop_propagation();
            return;
        }
        if self.vector_edit.is_some()&&self.fields.segment_has_focus("vector-handle-mode-",window)&&matches!(key,"left"|"right"|"up"|"down"|"enter"|"return"|"space"|"backspace"|"delete"){return;}
        if !form_input_focused&&self.vector_edit.is_some() && self.vector_edit_key(&event.keystroke, cx) {
            cx.stop_propagation();
            return;
        }
        if self.input_router.overlays.is_palette_open() {
            let handled = match key {
                "escape" => {
                    self.input_router.overlays.close_palette();
                    if self.history_trigger_focus.is_some() { self.restore_history_trigger_focus(window); }
                    else { window.focus(&self.focus); }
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
        if self.input_router.overlays.paste_choice().is_some() {
            let handled = match key {
                "escape" => {
                    self.input_router.overlays.take_paste_choice();
                    window.focus(&self.focus);
                    true
                }
                "enter" => {
                    self.confirm_paste_choice(window, cx);
                    true
                }
                "left" | "right" => {
                    if let Some(choice) = self.input_router.overlays.paste_choice_mut() {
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
        if !form_input_focused&&action_matches("selectChild",&event.keystroke)&&can_finish_polygon_on_enter(self.tool, &self.polygon_points) {
            self.finish_polygon(cx);
            return;
        }
        if cancel && self.cancel_active_gesture(window, cx) {
            cx.stop_propagation();
            return;
        }
        if cancel {
            if self.pop_top_overlay(window, cx) {
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.cancel_focused_property_input(window, cx) {
                cx.stop_propagation();
                cx.notify();
                return;
            }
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
                if self.input_router.request_card_drag().is_some() {
                    self.input_router.take_gesture();
                }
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
                window.focus(&self.focus);
            } else if self.play.is_some() {
                self.toggle_play(window, cx);
            } else if self.preview_open() {
                self.preview(window, cx);
            } else if self.image_crop.is_some() {
                self.cancel_image_crop(window, cx);
            } else if escape_exits_tool(self.tool) {
                self.set_tool("select");
            } else if self.selected.is_some()
                || !self.additional.is_empty()
                || !self.selected_items.is_empty()
                || self.selected_boundary.is_some()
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
        if matches!(focus_scope,super::input_router::FocusScope::ActiveGesture|super::input_router::FocusScope::TopOverlay)
            || self.modal.is_some() || self.choosing_file() {
            return;
        }
        if self.panel == Some("settings") {
            return;
        }
        let input = form_input_focused;
        if self.cef_inline_editing() && self.focus.is_focused(window) {
            let mods = event.keystroke.modifiers;
            if action_matches("copy",&event.keystroke)||action_matches("cut",&event.keystroke){
                self.cef_inline_copy(action_matches("cut",&event.keystroke));cx.stop_propagation();return;
            }
            if action_matches("paste",&event.keystroke)||action_matches("pasteChoice",&event.keystroke){
                if let Some(text)=cx.read_from_clipboard().and_then(|item|item.text()){self.cef_inline_paste(&text);}
                cx.stop_propagation();return;
            }
            if !(mods.control||mods.platform){
                self.cef_key(&event.keystroke,false,window);cx.stop_propagation();return;
            }
        }
        // Native runtime keyboard input belongs to Chromium whenever the
        // canvas has focus. Presentation navigation remains available when
        // no actual HTML control owns focus; editor shortcuts cannot edit
        // the project while it is playing.
        if self.play.is_some()&&self.focus.is_focused(window){
            if action_matches("play",&event.keystroke){self.toggle_play(window,cx);}
            else if self.presenting()&&!self.cef_play_focused_control()&&action_matches("nextSlide",&event.keystroke){self.slide(1,window,cx);}
            else if self.presenting()&&!self.cef_play_focused_control()&&action_matches("previousSlide",&event.keystroke){self.slide(-1,window,cx);}
            else if self.presenting()&&!self.cef_play_focused_control()&&action_matches("togglePresenterNotes",&event.keystroke){self.toggle_presenter_notes();cx.notify();}
            else {self.cef_key(&event.keystroke,false,window);}
            cx.stop_propagation();return;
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
        if !input&&!self.home&&!self.presenting()&&self.focus.is_focused(window)
            &&matches!(focus_scope,super::input_router::FocusScope::Canvas|super::input_router::FocusScope::ActiveTool) {
            if action_matches("holdPan",&event.keystroke){self.hold_pan=true;cx.stop_propagation();cx.notify();return;}
            if action_matches("holdZoom",&event.keystroke){self.hold_zoom=true;cx.stop_propagation();cx.notify();return;}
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
            let text_layer=self.hit().is_some_and(|h|super::properties::is_text_kind(&h.element.kind));
            if binding["textLayer"] == true && !text_layer && !input {
                continue;
            }
            let scope = if self.presenting() {
                Some("presentation")
            } else {
                None
            };
            let canvas_focused = self.focus.is_focused(window);
            let layers_focused = !self.panels_hidden && self.layers_focus.is_focused(window);
            if binding["scope"].as_str()!=scope || input&&binding["inText"]!=true
                ||binding["canvasOnly"]==true&&!canvas_focused
                ||binding["canvasTool"]==true&&!canvas_focused
                ||matches!(focus_scope,super::input_router::FocusScope::ActiveGesture|super::input_router::FocusScope::TopOverlay)
                    &&binding["inText"]!=true {
                continue;
            }
            let action=binding["action"].as_str().unwrap_or_default();
            let matches=binding["keys"].as_array().is_some_and(|keys|keys.iter().any(|combo|{
                if combo["canvasOnly"]==true && (input || !canvas_focused) {
                    return false;
                }
                if !non_canvas_binding_allowed(binding, combo, scope, canvas_focused, layers_focused) {
                    return false;
                }
                combo_matches(combo,&event.keystroke)
            }));
            if matches {
                if input&&binding["textLayer"]==true
                    && !(self.inline_text.is_some()||self.text_draft.is_some()){continue;}
                if !input && self.cef_canvas.defer_canvas_selection_action(action, key) {
                    cx.stop_propagation();
                    return;
                }
                if self.perform(action, key, window, cx) {
                    cx.stop_propagation();
                    return;
                }
            }
        }
        self.cef_key(&event.keystroke, false, window);
    }

    pub(super) fn can_action(&self, action: &str) -> bool {
        if (self.home || self.workspace["project"].is_null())
            && binding_for(action).is_none_or(|binding| binding["withoutProject"] != true)
        {
            return false;
        }
        match action {
            "undo" => self.can_undo_action(),
            "redo" => self.can_redo_action(),
            "recoverUnsaved" => !self.recoveries().is_empty(),
            "checkUpdates" => !self.pending.iter().any(|p| p.command == "check_for_updates"),
            "group" => {
                let selection = self.selection();
                selection.len() >= 2
                    && selection
                        .iter()
                        .all(|hit| hit.page == selection[0].page && hit.size == selection[0].size)
            }
            "ungroup" => self.ungroup_target().is_some(),
            "wrapInStack" => wrap_in_stack_command(&self.selection()).is_some(),
            "distributeHorizontal" | "distributeVertical" => self.selection().len() >= 3,
            "bold"|"italic"|"underline"|"fontSizeUp"|"fontSizeDown"=>self.hit().is_some_and(|h|super::properties::is_text_kind(&h.element.kind)),
            "booleanUnion"|"booleanSubtract"|"booleanIntersect"|"booleanExclude"=>self.vector_combine_available(&self.selection()),
            "nextProject"|"previousProject"=>self.workspace["openProjects"].as_array().is_some_and(|tabs|tabs.len()>1),
            "findCode"|"applyCode"=>self.code.open,
            "requestFromShape" => !self.selection().is_empty(),
            "selectChild" => self
                .hit()
                .is_some_and(|hit| !hit.element.children.is_empty()),
            "duplicate" => !self.selection().is_empty()
                || self.has_copyable_items()
                || self.can_duplicate_focused_layout(),
            "delete" => !self.selection().is_empty() || !self.selected_items.is_empty()
                || self.reference.is_some() || self.pointer.is_some()
                || self.boundary.is_some() && self.boundary == self.selected_boundary,
            "paste" | "pasteChoice" | "pasteStyle" | "copyStyle" | "paintFormat"
            | "forward" | "backward" | "front" | "back" | "alignLeft"
            | "alignCentre" | "alignRight" | "alignTop" | "alignMiddle" | "alignBottom"
            | "flipHorizontal" | "flipVertical" | "toggleHidden" | "toggleLocked"
            | "copy" | "cut" | "renameLayer" => !self.selection().is_empty(),
            "link"=>{let selection=self.selection();!selection.is_empty()&&self.selection_link_definitions(&selection).iter().all(Option::is_none)},
            "unlink"=>self.selection_link_definitions(&self.selection()).iter().any(Option::is_some),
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
            "booleanUnion"|"booleanSubtract"|"booleanIntersect"|"booleanExclude"=>"Select at least two unlocked closed sibling vector shapes.".into(),
            "group" => "Select at least two layers in the same boundary.".into(),
            "ungroup" => "Select one group.".into(),
            "wrapInStack" => "Select one or more layers in the same boundary.".into(),
            "requestFromShape" => "Select one layer.".into(),
            "distributeHorizontal" | "distributeVertical" => {
                "Select at least three layers.".into()
            }
            "selectChild" => "Select a layer with children.".into(),
            "bold" | "italic" | "underline" => "Edit text to change its formatting.".into(),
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
    fn cycle_project_tab(&mut self,next:bool,cx:&mut Context<Self>){
        let Some(tabs)=self.workspace["openProjects"].as_array()else{return};
        if tabs.len()<2{return}
        let current=tabs.iter().position(|tab|tab["active"]==true).unwrap_or(0);
        let index=if next{(current+1)%tabs.len()}else{(current+tabs.len()-1)%tabs.len()};
        let Some(id)=tabs[index]["id"].as_str().map(str::to_owned)else{return};
        self.flush_properties(cx);
        self.prepare_mode_or_tool_transition(cx);
        self.input_router.overlays.clear();
        self.home=false;
        self.invoke("switch_project",json!({"projectId":id}),cx);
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
            "toggleGrid"=>{let enabled=!self.session.project().show_grid;self.execute(Command::SetGrid{enabled},cx);self.reset_grid_draft();}
            "toggleSnap"=>{let mut settings=self.session.project().grid_settings.clone();settings.snap=!settings.snap;self.execute(Command::SetGridSettings{settings},cx);self.reset_grid_draft();}
            "toggleCode"=>self.toggle_code_pane(window,cx),
            "findCode"=>{return self.find_code(window,cx);}
            "applyCode"=>{if self.code.open{self.apply_code(cx);}else{return false;}}
            "preferences"=>self.open_settings(SettingsSection::General,cx),
            "nextProject"|"previousProject"=>self.cycle_project_tab(action=="nextProject",cx),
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
            "undo" => { self.route_history(false, false, window, cx); }
            "redo" => { self.route_history(true, false, window, cx); }
            "preview" => self.preview(window, cx),
            "export" => self.show_panel("export", cx),
            "styleGuide" => self.show_panel("style", cx),
            "askAI" => {
                if self.additional.is_empty()
                    && let Some((page, id, size)) = self.selected
                {
                    self.open_element_request(page, id, size, window, cx);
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
            "boundaryTool" => { self.prepare_mode_or_tool_transition(cx); self.set_tool("boundary"); }
            "requestTool" => { self.prepare_mode_or_tool_transition(cx); self.set_tool("request"); }
            "pointerTool" => { self.prepare_mode_or_tool_transition(cx); self.set_tool("pointer"); }
            "noteTool" => { self.prepare_mode_or_tool_transition(cx); self.set_tool("note"); }
            "imageTool" => self.pick_image(cx),
            "insert" => self.show_panel("insert", cx),
            "selectTool" => { self.prepare_mode_or_tool_transition(cx); self.set_tool("select"); }
            "transformTool" => { self.prepare_mode_or_tool_transition(cx); self.activate_artwork_tool(); }
            "panTool" => { self.prepare_mode_or_tool_transition(cx); self.set_tool("pan"); }
            "rectTool" => { self.prepare_mode_or_tool_transition(cx); self.set_tool("rectangle"); }
            "textTool" => { self.prepare_mode_or_tool_transition(cx); self.set_tool("text"); }
            "ellipseTool" => { self.prepare_mode_or_tool_transition(cx); self.set_tool("ellipse"); }
            "lineTool" => { self.prepare_mode_or_tool_transition(cx); self.set_tool("line"); }
            "penTool" => self.begin_pen_tool(cx),
            "pointEditorTool" => self.begin_point_editor_tool(cx),
            "eyedropper"=>self.begin_shortcut_eyedropper(cx),
            "booleanUnion"|"booleanSubtract"|"booleanIntersect"|"booleanExclude"=>{
                use desegnos_core::BooleanCombine;
                self.combine_vectors(match action{"booleanUnion"=>BooleanCombine::Union,"booleanSubtract"=>BooleanCombine::Subtract,"booleanIntersect"=>BooleanCombine::Intersect,_=>BooleanCombine::Exclude},cx);
            }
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
                    if self
                        .session
                        .project()
                        .page(page)
                        .is_ok_and(|p| p.output == desegnos_core::OutputType::Slide && p.sizes.len() == 1)
                    {
                        self.duplicate_slide(page, size, cx);
                    } else {
                        self.duplicate_page_size(page, size, cx);
                    }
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
                        sizes: vec![desegnos_core::PageSize::new_document(
                            new_size_id, label.into(), width, height,
                            desegnos_core::BoundaryKind::Screen, right + 160., source.y,
                        )]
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
                let selection = self.selection();
                if !self.group_document_selection(&selection, true, cx)
                    && let Some(command) = wrap_in_stack_command(&selection)
                {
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
            | "alignLeft"
            | "alignCentre"
            | "alignRight"
            | "alignTop"
            | "alignMiddle"
            | "alignBottom"
            | "distributeHorizontal"
            | "distributeVertical" => self.edit_selection(action, cx),
            "bold"|"italic"|"underline"|"fontSizeUp"|"fontSizeDown"=>self.shortcut_typography(action,cx),
            op if op.starts_with("opacity")=>{
                if let Ok(opacity)=op[7..].parse::<f64>(){let hits=self.selection();self.patch_style(&hits,cx,|style|style.opacity=opacity/100.);}
            }
            "fitAll" => self.fit(window),
            "zoomIn" | "zoomOut" | "zoomReset" => self.zoom_step(action, window),
            "fitSelection" => {
                if let Some(rect) = self.hit().map(|hit| hit.rect) {
                    self.camera = self.fit_camera(window, rect);
                }
            }
            "commandPalette" => {
                self.capture_history_trigger_focus(window, cx);
                self.fields.reset("command-search");
                self.palette_active = None;
                self.palette_opens += 1;
                self.input_router
                    .overlays
                    .push(super::input_router::OverlaySurface::Palette);
            }
            "help" => self.show_panel("help", cx),
            _ => return false,
        }
        cx.notify();
        true
    }
}

fn non_canvas_binding_allowed(
    binding: &Value,
    combo: &Value,
    scope: Option<&str>,
    canvas_focused: bool,
    layers_focused: bool,
) -> bool {
    if canvas_focused {
        return true;
    }
    if binding["canvasOnly"] == true || binding["canvasTool"] == true || combo["canvasOnly"] == true {
        return false;
    }
    if combo["mod"] != true && combo["ctrl"] != true && combo["alt"] != true && scope.is_none() {
        let action = binding["action"].as_str().unwrap_or_default();
        return match action {
            "help" => combo["key"].as_str() == Some("F1"),
            "delete" | "renameLayer" => layers_focused,
            _ => false,
        };
    }
    true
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
        for key in ["ctrl-z", "ctrl-shift-z", "ctrl-y", "ctrl-enter", "ctrl-f", "tab", "shift-tab", "h", "v", "r", "delete", "/", "ctrl-alt-/"] {
            assert!(!code_allows_parent_key(&Keystroke::parse(key).unwrap()), "{key}");
        }
        for key in ["ctrl-s", "ctrl-shift-s", "ctrl-/"] {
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
        assert!(matches_action("commandPalette", "ctrl-/"));
        assert_eq!(binding_for("commandPalette").unwrap()["inText"], true);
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

        assert!(super::project_history_shortcut_allowed(false, false, false));
        assert!(!super::project_history_shortcut_allowed(true, false, false));
        assert!(!super::project_history_shortcut_allowed(false, true, false));
        assert!(!super::project_history_shortcut_allowed(false, false, true));
    }

    #[test]
    fn canonical_five_tables_have_real_bindings_and_no_scope_collisions_on_all_platforms(){
        use super::{action_gpui_keys_for,binding_label,combo_key,combo_modifiers,combo_matches_for,combo_platform,keymap,shifted_physical_key};
        let expected=[
            ("selectTool","v"),("pointEditorTool","a"),("transformTool","q"),("penTool","p"),("pointerTool","w"),
            ("boundaryTool","b"),("requestTool","f"),("requestFromShape","shift-f"),("textTool","t"),("rectTool","r"),
            ("ellipseTool","o"),("lineTool","l"),("imageTool","ctrl-shift-k"),("eyedropper","i"),("insert","shift-i"),
            ("noteTool","n"),("panTool","h"),("holdPan","space"),("holdZoom","z"),("holdZoom","alt-z"),
            ("new","ctrl-n"),("open","ctrl-o"),("save","ctrl-s"),("saveAs","ctrl-shift-s"),("closeProject","ctrl-w"),
            ("nextProject","ctrl-tab"),("previousProject","ctrl-shift-tab"),("export","ctrl-e"),("preferences","ctrl-,"),
            ("commandPalette","ctrl-/"),("help","f1"),("help","shift-/"),
            ("undo","ctrl-z"),("redo","ctrl-shift-z"),("redo","ctrl-y"),("cut","ctrl-x"),("copy","ctrl-c"),("paste","ctrl-v"),
            ("pasteChoice","ctrl-shift-v"),("duplicate","ctrl-d"),("copyStyle","ctrl-alt-c"),("pasteStyle","ctrl-alt-v"),
            ("paintFormat","ctrl-alt-shift-c"),("delete","delete"),("delete","backspace"),("renameLayer","ctrl-r"),("renameLayer","f2"),
            ("selectAll","ctrl-a"),("selectChild","enter"),("selectParent","shift-enter"),
            ("nudge","left"),("nudge","right"),("nudge","up"),("nudge","down"),
            ("nudgeFar","shift-left"),("nudgeFar","shift-right"),("nudgeFar","shift-up"),("nudgeFar","shift-down"),
            ("bold","ctrl-b"),("italic","ctrl-i"),("underline","ctrl-u"),("fontSizeUp","ctrl-shift-."),("fontSizeDown","ctrl-shift-,"),
            ("findCode","ctrl-f"),("projectFindReplace","ctrl-shift-f"),
            ("opacity10","1"),("opacity20","2"),("opacity30","3"),("opacity40","4"),("opacity50","5"),
            ("opacity60","6"),("opacity70","7"),("opacity80","8"),("opacity90","9"),("opacity100","0"),
            ("group","ctrl-g"),("ungroup","ctrl-shift-g"),("wrapInStack","shift-a"),
            ("forward","ctrl-]"),("backward","ctrl-["),("front","ctrl-shift-]"),("back","ctrl-shift-["),
            ("flipHorizontal","shift-h"),("flipVertical","shift-v"),("alignLeft","alt-a"),("alignCentre","alt-h"),
            ("alignRight","alt-d"),("alignTop","alt-w"),("alignMiddle","alt-v"),("alignBottom","alt-s"),
            ("distributeHorizontal","alt-shift-h"),("distributeVertical","alt-shift-v"),
            ("booleanUnion","alt-shift-u"),("booleanSubtract","alt-shift-s"),("booleanIntersect","alt-shift-i"),("booleanExclude","alt-shift-e"),
            ("link","ctrl-alt-k"),("unlink","ctrl-alt-b"),("toggleHidden","ctrl-shift-h"),("toggleLocked","ctrl-shift-l"),("adaptLayout","ctrl-alt-shift-a"),
            ("zoomIn","ctrl-="),("zoomOut","ctrl--"),("zoomReset","ctrl-0"),("zoomReset","shift-0"),
            ("fitAll","shift-1"),("fitSelection","shift-2"),("toggleGrid","ctrl-'"),("toggleSnap","ctrl-shift-'"),
            ("toggleRulers","shift-r"),("toggleGuides","ctrl-;"),("toggleLockGuides","ctrl-alt-;"),("minimap","shift-m"),
            ("hidePanels","ctrl-\\"),("toggleCode","ctrl-`"),("applyCode","ctrl-enter"),("preview","ctrl-enter"),
            ("askAI","ctrl-k"),("play","shift-space"),("nextSlide","right"),("nextSlide","down"),("nextSlide","space"),("nextSlide","pagedown"),
            ("previousSlide","left"),("previousSlide","up"),("previousSlide","pageup"),("togglePresenterNotes","n"),("exitPresentation","escape")
        ];
        let bindings=keymap();
        let ids=bindings.iter().map(|b|b["action"].as_str().unwrap()).collect::<BTreeSet<_>>();
        assert_eq!(ids.len(),bindings.len());
        for mac in [false,true]{
            let matches=|action:&str,spec:&str|{
                let key=Keystroke::parse(spec).unwrap_or_else(|e|panic!("invalid {spec}: {e}"));
                binding_for(action).unwrap()["keys"].as_array().unwrap().iter().any(|c|combo_matches_for(c,&key,mac))
            };
            for (a,spec) in expected{
                if mac&&spec=="ctrl-y"{assert!(!matches(a,spec));continue}
                let expected=if mac&&spec.starts_with("ctrl-")&&!matches!(a,"nextProject"|"previousProject"){
                    spec.replacen("ctrl-","cmd-",1)
                }else{spec.into()};
                assert!(matches(a,&expected),"{a} {expected} mac={mac}");
            }
            for digit in 1..=9{
                let m=if mac{"cmd"}else{"ctrl"};
                assert!(matches("saveView",&format!("{m}-alt-{digit}")));
                assert!(matches("goToView",&format!("alt-{digit}")));
            }
            // Test accepted logical and shifted physical key forms against
            // every action in the actual simultaneous routing scope.
            for binding in bindings{
                let Some(keys)=binding["keys"].as_array()else{continue};
                let scope=match binding["scope"].as_str(){None|Some("held")=>Some("canvas"),v=>v};
                for combo in keys.iter().filter(|c|combo_platform(c,mac)){
                    let Some(key)=combo_key(combo)else{continue};
                    let (control,platform,alt,shift)=combo_modifiers(combo,mac);
                    let modifiers=gpui::Modifiers{control,platform,alt,shift,function:false};
                    let mut forms=vec![key.clone()];
                    if shift&&let Some(s)=shifted_physical_key(&key){forms.push(s.into());}
                    for form in forms{
                        let variants=if shift&&form!=key{
                            vec![modifiers,gpui::Modifiers{shift:false,..modifiers}]
                        }else{vec![modifiers]};
                        for modifiers in variants{
                        let actual=Keystroke{key:form.clone(),key_char:None,modifiers};
                        let matching=bindings.iter().filter(|b|{
                            let s=match b["scope"].as_str(){None|Some("held")=>Some("canvas"),v=>v};
                            s==scope&&b["keys"].as_array().is_some_and(|k|k.iter().any(|c|combo_matches_for(c,&actual,mac)))
                        }).map(|b|b["action"].as_str().unwrap()).collect::<Vec<_>>();
                        assert_eq!(matching,vec![binding["action"].as_str().unwrap()],"collision {:?} mac={mac} scope={scope:?}",actual);
                        }
                    }
                }
                assert!(!binding_label(binding,mac).contains("Ctrl/Cmd"));
            }
        }
        assert_eq!(action_gpui_keys_for("applyCode",false),["ctrl-enter"]);
        assert_eq!(action_gpui_keys_for("applyCode",true),["cmd-enter"]);
        assert_eq!(binding_label(binding_for("redo").unwrap(),false),"Ctrl+Shift+Z / Ctrl+Y");
        assert_eq!(binding_label(binding_for("redo").unwrap(),true),"⌘⇧Z");
        assert_eq!(binding_label(binding_for("nextProject").unwrap(),true),"⌃Tab");
        assert!(!combo_matches_for(&binding_for("save").unwrap()["keys"][0],&Keystroke::parse("ctrl-s").unwrap(),true));
        assert!(!combo_matches_for(&binding_for("save").unwrap()["keys"][0],&Keystroke::parse("cmd-s").unwrap(),false));
        let docs=include_str!("../../../../CANVAS.md");
        for b in bindings.iter().filter(|b|b["sheet"]!=false&&b["keys"].as_array().is_some_and(|k|!k.is_empty())){
            assert!(docs.contains(&format!("| {}",b["label"].as_str().unwrap())),"missing CANVAS row {}",b["action"]);
        }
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

    #[test]
    fn non_canvas_focus_blocks_single_key_tool_delete_opacity_and_nudge_shortcuts() {
        for binding in super::keymap() {
            if binding["scope"].as_str().is_some() {
                continue;
            }
            let action = binding["action"].as_str().unwrap_or_default();
            let Some(keys) = binding["keys"].as_array() else {
                continue;
            };
            for combo in keys {
                let single_key =
                    combo["mod"] != true && combo["ctrl"] != true && combo["alt"] != true;
                if !single_key {
                    continue;
                }
                let allowed_chrome =
                    super::non_canvas_binding_allowed(binding, combo, None, false, false);
                let allowed_layers =
                    super::non_canvas_binding_allowed(binding, combo, None, false, true);
                let is_f1_help = action == "help" && combo["key"].as_str() == Some("F1");
                assert_eq!(
                    allowed_chrome, is_f1_help,
                    "non-canvas chrome focus must block single-key binding {action:?} ({combo})"
                );
                let expected_layers = is_f1_help || matches!(action, "delete" | "renameLayer");
                assert_eq!(
                    allowed_layers, expected_layers,
                    "Layers focus must allow only F1/delete/renameLayer for {action:?} ({combo})"
                );
            }
        }
    }
}
