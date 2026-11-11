use super::*;
use gpui_component::{
    input::{Input, InputEvent},
    select::{Select, SelectEvent},
};
fn display(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(items) if items.iter().all(Value::is_string) => items
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Number(n) if n.is_f64() => format!("{:.2}", n.as_f64().unwrap_or_default())
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned(),
        v => v.to_string(),
    }
}

impl AppView {
    // Native inputs keep text selection, clipboard, composition and undo inside the input.
    // The captured target prevents a focus change from applying a draft to another layer.
    fn property_input(
        &mut self,
        hit: &Hit,
        path: &'static str,
        label: &str,
        value: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = format!("property:{}:{}:{path}", hit.element.id, hit.size);
        let initial = display(&value);
        let fresh = !self.fields.contains(&key);
        let state = self.fields.state(
            &key,
            initial.clone(),
            if matches!(path, "/text" | "/source" | "/options") {
                FieldMode::Multiline
            } else {
                FieldMode::Single
            },
            window,
            cx,
        );
        if path == "/name" && self.focus_name {
            state.update(cx, |input, cx| input.focus(window, cx));
            self.focus_name = false;
        }
        let target = (hit.page, hit.element.id, hit.size);
        if !fresh
            && !state.read(cx).focus_handle(cx).is_focused(window)
            && let Some((_, _, before)) = self.property_bindings.get(&key)
            && before != &value
            && state.read(cx).value().as_str() == display(before)
        {
            state.update(cx, |input, cx| input.set_value(initial.clone(), window, cx));
        }
        self.property_bindings
            .insert(key.clone(), (target, path, value));
        if fresh {
            cx.subscribe_in(&state, window, move |s, input, event, _, cx| {
                if (matches!(event, InputEvent::Blur)
                    || matches!(event, InputEvent::PressEnter { secondary: false })
                        && !matches!(path, "/text" | "/source" | "/options"))
                    && let Some((target, path, value)) = s.property_bindings.get(&key).cloned()
                {
                    let text = input.read(cx).value().to_string();
                    if text != display(&value) {
                        s.commit_property(target, path, &value, &text, cx);
                    }
                }
            })
            .detach();
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .child(
                div()
                    .text_xs()
                    .text_color(chrome_color(0x666666, cx))
                    .child(label.to_owned()),
            )
            .child(Input::new(&state).w_full())
    }

    fn property_choice(
        &mut self,
        hit: &Hit,
        path: &'static str,
        label: &str,
        choices: Vec<(&str, &str)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let key = format!("property:{}:{}:{path}", hit.element.id, hit.size);
        let element = serde_json::to_value(&hit.element).expect("serializable element");
        let value = element
            .pointer(path)
            .and_then(Value::as_str)
            .unwrap_or("none");
        let (state, fresh) = self.fields.labelled_choice(
            &key,
            choices
                .into_iter()
                .map(|(value, label)| crate::widgets::ChoiceOption {
                    label: label.into(),
                    value: value.into(),
                })
                .collect(),
            value,
            window,
            cx,
        );
        let target = (hit.page, hit.element.id, hit.size);
        if fresh {
            cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                if let SelectEvent::Confirm(Some(value)) = event {
                    s.flush_properties(cx);
                    s.invoke("__property", json!({"target":target,"path":path,"value":value,"allSizes":s.edit_all_sizes}), cx);
                }
            }).detach();
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label.to_owned())
            .child(Select::new(&state).w_full())
    }

    pub(super) fn commit_property(
        &mut self,
        target: (Uuid, Uuid, Uuid),
        path: &str,
        original: &Value,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(hit) = self
            .hits
            .iter()
            .find(|h| (h.page, h.element.id, h.size) == target)
            .cloned()
        else {
            return;
        };
        let parsed = if path == "/options" {
            json!(text.lines().map(str::to_owned).collect::<Vec<_>>())
        } else if path.starts_with("/style/sizing/")
            && !matches!(path, "/style/sizing/width" | "/style/sizing/height")
            && text.trim().is_empty()
        {
            Value::Null
        } else if original.is_number() || path.starts_with("/style/sizing/m") {
            let number = if original.is_i64() || original.is_u64() {
                text.parse::<i64>().ok().map(|n| json!(n))
            } else {
                text.parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .map(|n| json!(n))
            };
            let Some(number) = number else {
                self.error = Some("Enter a valid number.".into());
                cx.notify();
                return;
            };
            number
        } else if text.is_empty()
            && matches!(
                path,
                "/name" | "/url" | "/style/fill" | "/style/stroke/color"
            )
        {
            Value::Null
        } else {
            json!(text)
        };
        if serde_json::to_value(&hit.element)
            .ok()
            .and_then(|e| e.pointer(path).cloned())
            .as_ref()
            == Some(&parsed)
        {
            return;
        }
        self.invoke(
            "__property",
            json!({"target":target,"path":path,"value":parsed,"allSizes":self.edit_all_sizes}),
            cx,
        );
    }
    pub(super) fn flush_properties(&mut self, cx: &mut Context<Self>) {
        if let Some(target) = self.inline_text.take() {
            let key = format!("inline-text:{}:{}", target.1, target.2);
            let text = self.fields.value(&key, cx);
            self.commit_property(target, "/text", &Value::Null, &text, cx);
        }
        let bindings = self.property_bindings.clone();
        for (key, (target, path, value)) in bindings {
            let text = self.fields.value(&key, cx);
            let original = display(&value);
            if text != original {
                self.commit_property(target, path, &value, &text, cx);
            }
        }
    }
    pub(super) fn property_command(&self, args: &Value) -> Option<Command> {
        let target: (Uuid, Uuid, Uuid) = serde_json::from_value(args["target"].clone()).ok()?;
        let path = args["path"].as_str()?;
        let hit = self
            .hits
            .iter()
            .find(|h| (h.page, h.element.id, h.size) == target)?;
        let mut element = serde_json::to_value(&hit.element).ok()?;
        let (parent, field) = path.rsplit_once('/')?;
        // Optional padding and text decoration are omitted in existing project files.
        if parent == "/style/padding" && !element["style"]["padding"].is_object() {
            let fallback = element["layout"]["padding"].as_f64().unwrap_or(0.);
            element["style"]["padding"] =
                json!({"top":fallback,"right":fallback,"bottom":fallback,"left":fallback});
        }
        element
            .pointer_mut(parent)?
            .as_object_mut()?
            .insert(field.into(), args["value"].clone());
        if path == "/style/fill" {
            element["style"]["references"]["fill"] = Value::Null;
        }
        if path.starts_with("/style/stroke/") {
            element["style"]["references"]["stroke"] = Value::Null;
        }
        if path == "/style/textStyle/color" {
            element["style"]["references"]["textColour"] = Value::Null;
        } else if path.starts_with("/style/textStyle/") {
            element["style"]["references"]["text"] = Value::Null;
        }
        let root = path.trim_start_matches('/').split('/').next()?;
        let mut patch =
            json!({"id":target.1,"size_id":target.2,"all_sizes":args["allSizes"]==true});
        patch[if root == "inputType" {
            "input_type"
        } else {
            root
        }] = element[root].clone();
        Some(Command::UpdateElements {
            page_id: target.0,
            patches: vec![serde_json::from_value(patch).ok()?],
        })
    }

    fn toggle_property(&mut self, hit: &Hit, field: &str, value: bool, cx: &mut Context<Self>) {
        let mut patch =
            json!({"id":hit.element.id,"size_id":hit.size,"all_sizes":self.edit_all_sizes});
        patch[field] = json!(value);
        if let Ok(patch) = serde_json::from_value(patch) {
            self.execute(
                Command::UpdateElements {
                    page_id: hit.page,
                    patches: vec![patch],
                },
                cx,
            );
        }
    }

    pub(super) fn render_properties(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.property_target != self.selected {
            self.fields.reset_prefix("property:");
            self.property_bindings.clear();
            self.property_target = self.selected;
        }
        let mut body = div()
            .id("properties-scroll")
            .h(px(self.dock_layout.properties_height as f32))
            .flex_shrink_0()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_3();
        let item_ids = self
            .selected_references()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>();
        let request_ids = self
            .session
            .project()
            .requests
            .iter()
            .filter(|r| self.selected_items.contains(&CanvasItem::Request(r.id)))
            .map(|r| r.id)
            .collect::<Vec<_>>();
        if !item_ids.is_empty() && !request_ids.is_empty() {
            body = body.child(self.button(
                "attach-selected-context",
                "Attach references to requests",
                move |s, _, cx| {
                    s.execute(
                        Command::AttachReferenceContext {
                            request_ids: request_ids.clone(),
                            item_ids: item_ids.clone(),
                        },
                        cx,
                    );
                },
                cx,
            ));
        }
        if self.reference.is_some() {
            return self.reference_properties(body, window, cx);
        }
        if self.pointer.is_some() {
            return self.pointer_properties(body, window, cx);
        }
        if self.boundary.is_some() && self.selected.is_none() {
            return self.boundary_properties(body, window, cx);
        }
        let Some(hit) = self.hit().cloned() else {
            let project = self.session.project();
            body = body.child(project.name.clone()).child(format!(
                "{} boundaries",
                project.pages.iter().map(|p| p.sizes.len()).sum::<usize>()
            ));
            return body.child(self.button(
                "project-properties",
                "Project settings",
                |s, _, cx| s.show_panel("project", cx),
                cx,
            ));
        };
        let element = serde_json::to_value(&hit.element).expect("serializable element");
        body = body.child(self.button(
            "edit-scope",
            if self.edit_all_sizes {
                "All linked sizes"
            } else {
                "This size"
            },
            |s, _, cx| {
                s.edit_all_sizes = !s.edit_all_sizes;
                cx.notify();
            },
            cx,
        ));
        if hit.element.kind == ElementKind::Text || !hit.element.text.is_empty() {
            body = body.child(self.property_input(
                &hit,
                "/text",
                "Text",
                element["text"].clone(),
                window,
                cx,
            ));
            if self.focus_text {
                let key = format!("property:{}:{}:/text", hit.element.id, hit.size);
                let input = self.fields.state(
                    &key,
                    hit.element.text.clone(),
                    FieldMode::Multiline,
                    window,
                    cx,
                );
                input.update(cx, |input, cx| input.focus(window, cx));
                self.focus_text = false;
            }
        }
        for (path, label) in [
            ("/name", "Name"),
            ("/rect/x", "X"),
            ("/rect/y", "Y"),
            ("/rect/width", "Width"),
            ("/rect/height", "Height"),
            ("/rotation", "Rotation"),
            ("/style/fill", "Fill"),
            ("/style/opacity", "Opacity"),
            ("/style/radius", "Corner radius"),
            ("/style/stroke/color", "Stroke"),
            ("/style/stroke/width", "Stroke width"),
            ("/style/shadow/x", "Shadow X"),
            ("/style/shadow/y", "Shadow Y"),
            ("/style/shadow/blur", "Shadow blur"),
            ("/style/shadow/color", "Shadow colour"),
        ] {
            body = body.child(self.property_input(
                &hit,
                path,
                label,
                element.pointer(path).cloned().unwrap_or_default(),
                window,
                cx,
            ));
        }
        let h = hit.clone();
        body = body.child(self.button(
            "property-visible",
            if hit.element.visible {
                "Hide layer"
            } else {
                "Show layer"
            },
            move |s, _, cx| s.toggle_property(&h, "visible", !h.element.visible, cx),
            cx,
        ));
        let h = hit.clone();
        body = body.child(self.button(
            "property-lock",
            if hit.element.locked {
                "Unlock layer"
            } else {
                "Lock layer"
            },
            move |s, _, cx| s.toggle_property(&h, "locked", !h.element.locked, cx),
            cx,
        ));
        if hit.element.kind == ElementKind::Text || !hit.element.text.is_empty() {
            body = body.child(div().mt_2().font_weight(FontWeight::BOLD).child("Text"));
            for (path, label) in [
                ("/style/textStyle/size", "Font size"),
                ("/style/textStyle/weight", "Weight"),
                ("/style/textStyle/color", "Colour"),
                ("/style/textStyle/lineHeight", "Line height"),
                ("/style/textStyle/letterSpacing", "Letter spacing"),
            ] {
                body = body.child(self.property_input(
                    &hit,
                    path,
                    label,
                    element.pointer(path).cloned().unwrap_or_default(),
                    window,
                    cx,
                ));
            }
            let mut fonts = self
                .cache
                .get("list_canvas_fonts")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            if !fonts.contains(&hit.element.style.text_style.font_family) {
                fonts.push(hit.element.style.text_style.font_family.clone());
            }
            let choices = fonts
                .iter()
                .map(|font| (font.as_str(), font.as_str()))
                .collect();
            body = body.child(self.property_choice(
                &hit,
                "/style/textStyle/fontFamily",
                "Font",
                choices,
                window,
                cx,
            ));
            for (path, label, choices) in [
                (
                    "/style/textStyle/align",
                    "Alignment",
                    vec![("left", "Left"), ("center", "Centre"), ("right", "Right")],
                ),
                (
                    "/style/textStyle/decoration",
                    "Decoration",
                    vec![
                        ("none", "None"),
                        ("underline", "Underline"),
                        ("line-through", "Strikethrough"),
                    ],
                ),
            ] {
                body = body.child(self.property_choice(&hit, path, label, choices, window, cx));
            }
            let target = (hit.page, hit.element.id, hit.size);
            let italic = !hit.element.style.text_style.italic;
            body = body.child(self.button("property-italic", if italic { "Italic" } else { "✓ Italic" }, move |s, _, cx| {
                s.invoke("__property", json!({"target":target,"path":"/style/textStyle/italic","value":italic,"allSizes":s.edit_all_sizes}), cx);
            }, cx));
        }
        if hit.element.kind.holds_children() {
            body = body.child(self.button(
                "element-layout",
                "Layout",
                |s, _, cx| s.show_panel("layout", cx),
                cx,
            ));
        }
        body = body.child(self.button(
            "element-styles",
            "Styles",
            |s, _, cx| s.show_panel("styles", cx),
            cx,
        ));
        for (path, label) in [
            ("/style/sizing/width", "Width sizing"),
            ("/style/sizing/height", "Height sizing"),
        ] {
            body = body.child(self.property_choice(
                &hit,
                path,
                label,
                vec![
                    ("fixed", "Fixed"),
                    ("fit", "Fit content"),
                    ("fill", "Fill parent"),
                ],
                window,
                cx,
            ));
        }
        for (path, label) in [
            ("/style/sizing/minWidth", "Minimum width"),
            ("/style/sizing/maxWidth", "Maximum width"),
            ("/style/sizing/minHeight", "Minimum height"),
            ("/style/sizing/maxHeight", "Maximum height"),
        ] {
            body = body.child(self.property_input(
                &hit,
                path,
                label,
                element.pointer(path).cloned().unwrap_or_default(),
                window,
                cx,
            ));
        }
        if hit.element.kind.holds_children() {
            for (path, label) in [
                ("/style/padding/top", "Padding top"),
                ("/style/padding/right", "Padding right"),
                ("/style/padding/bottom", "Padding bottom"),
                ("/style/padding/left", "Padding left"),
            ] {
                let value = element
                    .pointer(path)
                    .cloned()
                    .unwrap_or_else(|| json!(element["layout"]["padding"].as_f64().unwrap_or(0.)));
                body = body.child(self.property_input(&hit, path, label, value, window, cx));
            }
        }
        if element["kind"] == "input" {
            body = body.child(self.property_choice(
                &hit,
                "/inputType",
                "Input type",
                vec![
                    ("text", "Text"),
                    ("email", "Email"),
                    ("password", "Password"),
                    ("number", "Number"),
                    ("tel", "Telephone"),
                    ("url", "URL"),
                    ("search", "Search"),
                    ("date", "Date"),
                    ("time", "Time"),
                    ("color", "Colour"),
                    ("range", "Range"),
                    ("file", "File"),
                ],
                window,
                cx,
            ));
        }
        for (path, label) in [
            ("/options", "Options (one per line)"),
            ("/language", "Language"),
            ("/source", "Source"),
        ] {
            if let Some(value) = element.pointer(path) {
                body =
                    body.child(self.property_input(&hit, path, label, value.clone(), window, cx));
            }
        }
        if hit.element.kind == ElementKind::Image {
            body = body.child(self.button(
                "replace-layer-picture",
                "Replace picture…",
                |s, _, cx| s.replace_image(cx),
                cx,
            ));
        }
        if matches!(
            hit.element.kind,
            ElementKind::Link | ElementKind::Video | ElementKind::Audio | ElementKind::Embed
        ) || element["url"].is_string()
        {
            body = body.child(self.property_input(
                &hit,
                "/url",
                "Address",
                element["url"].clone(),
                window,
                cx,
            ));
        }
        body
    }
}
