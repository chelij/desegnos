use super::*;
use desegnos_core::{
    ColourStyle, ElementLayout, StackAlign, StackDirection, StackJustify, TextStyle,
};

impl AppView {
    pub(super) fn layout_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(hit) = self.hit().cloned() else {
            return content.child("Select a box or group.");
        };
        let layout = serde_json::to_value(&hit.element.layout).unwrap_or_default();
        for (kind, label) in [("free", "Free"), ("stack", "Stack"), ("grid", "Grid")] {
            let h = hit.clone();
            content = content.child(self.button(
                &format!("layout-{kind}"),
                &format!("{label}{}", if layout["kind"] == kind { " ✓" } else { "" }),
                move |s, _, cx| {
                    let layout = match kind {
                        "stack" => ElementLayout::Stack {
                            direction: StackDirection::Column,
                            gap: 16.,
                            padding: 16.,
                            align: StackAlign::Start,
                            justify: StackJustify::Start,
                            wrap: false,
                        },
                        "grid" => ElementLayout::Grid {
                            columns: 2,
                            gap: 16.,
                            padding: 16.,
                        },
                        _ => ElementLayout::Free,
                    };
                    s.execute(
                        Command::UpdateElements {
                            page_id: h.page,
                            patches: vec![ElementPatch {
                                id: h.element.id,
                                size_id: Some(h.size),
                                all_sizes: s.edit_all_sizes,
                                layout: Some(layout),
                                ..Default::default()
                            }],
                        },
                        cx,
                    );
                },
                cx,
            ));
        }
        if layout["kind"] != "free" {
            for (key, label, value) in [
                ("layout-gap", "Gap", layout["gap"].as_f64().unwrap_or(16.)),
                (
                    "layout-padding",
                    "Padding",
                    layout["padding"].as_f64().unwrap_or(16.),
                ),
            ] {
                content = content.child(self.fields.surface_input(
                    key,
                    label,
                    value.to_string(),
                    FieldMode::Single,
                    window,
                    cx,
                ));
            }
            if layout["kind"] == "grid" {
                content = content.child(self.fields.surface_input(
                    "layout-columns",
                    "Columns",
                    layout["columns"].as_u64().unwrap_or(2).to_string(),
                    FieldMode::Single,
                    window,
                    cx,
                ));
            }
            for (field, label, choices) in [
                ("direction", "Direction", vec!["row", "column"]),
                ("align", "Align", vec!["start", "center", "end", "stretch"]),
                (
                    "justify",
                    "Justify",
                    vec!["start", "center", "end", "spaceBetween"],
                ),
            ] {
                if layout["kind"] != "stack" {
                    break;
                }
                content = content.child(label);
                let mut row = div().flex().flex_wrap().gap_1();
                for choice in choices {
                    let field = field.to_owned();
                    let mut layout = layout.clone();
                    layout[&field] = json!(choice);
                    let h = hit.clone();
                    row = row.child(self.button(
                        &format!("layout-{field}-{choice}"),
                        choice,
                        move |s, _, cx| {
                            if let Ok(layout) = serde_json::from_value(layout.clone()) {
                                s.execute(
                                    Command::UpdateElements {
                                        page_id: h.page,
                                        patches: vec![ElementPatch {
                                            id: h.element.id,
                                            size_id: Some(h.size),
                                            all_sizes: s.edit_all_sizes,
                                            layout: Some(layout),
                                            ..Default::default()
                                        }],
                                    },
                                    cx,
                                );
                            }
                        },
                        cx,
                    ));
                }
                content = content.child(row);
            }
            let mut wrapped = layout.clone();
            wrapped["wrap"] = json!(layout["wrap"] != true);
            if layout["kind"] == "stack" {
                let h = hit.clone();
                content = content.child(self.button(
                    "layout-wrap",
                    if layout["wrap"] == true {
                        "✓ Wrap"
                    } else {
                        "Wrap"
                    },
                    move |s, _, cx| {
                        if let Ok(layout) = serde_json::from_value(wrapped.clone()) {
                            s.execute(
                                Command::UpdateElements {
                                    page_id: h.page,
                                    patches: vec![ElementPatch {
                                        id: h.element.id,
                                        size_id: Some(h.size),
                                        all_sizes: s.edit_all_sizes,
                                        layout: Some(layout),
                                        ..Default::default()
                                    }],
                                },
                                cx,
                            );
                        }
                    },
                    cx,
                ));
            }
            content = content.child(self.button(
                "apply-layout-spacing",
                "Apply spacing",
                move |s, _, cx| {
                    let Some(h) = s.hit().cloned() else { return };
                    let mut layout = serde_json::to_value(&h.element.layout).unwrap_or_default();
                    for (key, field) in [("layout-gap", "gap"), ("layout-padding", "padding")] {
                        let Ok(value) = s.fields.value(key, cx).parse::<f64>() else {
                            s.error = Some("Enter a number for spacing.".into());
                            cx.notify();
                            return;
                        };
                        layout[field] = json!(value);
                    }
                    if layout["kind"] == "grid" {
                        let Ok(columns) = s.fields.value("layout-columns", cx).parse::<u32>()
                        else {
                            s.error = Some("Enter a whole number of columns.".into());
                            cx.notify();
                            return;
                        };
                        layout["columns"] = json!(columns);
                    }
                    if let Ok(layout) = serde_json::from_value(layout) {
                        s.execute(
                            Command::UpdateElements {
                                page_id: h.page,
                                patches: vec![ElementPatch {
                                    id: h.element.id,
                                    size_id: Some(h.size),
                                    all_sizes: s.edit_all_sizes,
                                    layout: Some(layout),
                                    ..Default::default()
                                }],
                            },
                            cx,
                        );
                    }
                },
                cx,
            ));
        }
        content
    }

    pub(super) fn styles_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.cache.contains_key("style-edit") {
            return self.style_editor(content, window, cx);
        }
        let styles = self.session.project().styles.clone();
        content = content.child(div().font_weight(FontWeight::BOLD).child("Colours"));
        for style in styles.colours {
            let id = style.id;
            let value = style.value.clone();
            let mut row = div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w_5().h_5().bg(color(&value)))
                .child(style.name);
            row = row
                .child(self.button(
                    &format!("apply-colour-{id}"),
                    "Apply",
                    move |s, _, cx| {
                        let mut pages: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
                        for h in s.selection() {
                            let mut style = h.element.style;
                            style.references.fill = Some(id);
                            style.fill = Some(value.clone());
                            pages.entry(h.page).or_default().push(ElementPatch {
                                id: h.element.id,
                                style: Some(style),
                                size_id: Some(h.size),
                                all_sizes: s.edit_all_sizes,
                                ..Default::default()
                            });
                        }
                        for (page_id, patches) in pages {
                            s.execute(Command::UpdateElements { page_id, patches }, cx);
                        }
                    },
                    cx,
                ))
                .child(self.button(
                    &format!("edit-colour-{id}"),
                    "Edit",
                    move |s, _, cx| {
                        s.cache
                            .insert("style-edit".into(), json!({"kind":"colour","id":id}));
                        s.fields.reset_prefix("style-edit-");
                        s.cache.remove("style-edit-italic");
                        cx.notify();
                    },
                    cx,
                ))
                .child(self.button(
                    &format!("remove-colour-{id}"),
                    "Delete",
                    move |s, _, cx| s.execute(Command::RemoveColourStyle { id }, cx),
                    cx,
                ));
            content = content.child(row);
        }
        content = content
            .child(self.fields.surface_input(
                "colour-style-name",
                "Colour name",
                "",
                FieldMode::Single,
                window,
                cx,
            ))
            .child(self.fields.surface_input(
                "colour-style-value",
                "Colour",
                "#0d99ff",
                FieldMode::Single,
                window,
                cx,
            ))
            .child(self.button(
                "add-colour-style",
                "Add colour",
                |s, _, cx| {
                    let name = s.fields.value("colour-style-name", cx);
                    let value = s.fields.value("colour-style-value", cx);
                    s.execute(
                        Command::AddColourStyle {
                            style: ColourStyle {
                                id: Uuid::new_v4(),
                                name,
                                value,
                            },
                        },
                        cx,
                    );
                },
                cx,
            ))
            .child(
                div()
                    .mt_3()
                    .font_weight(FontWeight::BOLD)
                    .child("Text styles"),
            );
        for style in styles.text {
            let id = style.id;
            let name = style.name.clone();
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(name)
                    .child(self.button(
                        &format!("apply-text-style-{id}"),
                        "Apply",
                        move |s, _, cx| {
                            for h in s.selection() {
                                let mut changed = h.element.style;
                                changed.references.text = Some(id);
                                changed.text_style.font_family = style.font_family.clone();
                                changed.text_style.size = style.size;
                                changed.text_style.weight = style.weight;
                                changed.text_style.line_height = style.line_height;
                                changed.text_style.letter_spacing = style.letter_spacing;
                                changed.text_style.italic = style.italic;
                                s.execute(
                                    Command::UpdateElements {
                                        page_id: h.page,
                                        patches: vec![ElementPatch {
                                            id: h.element.id,
                                            size_id: Some(h.size),
                                            all_sizes: s.edit_all_sizes,
                                            style: Some(changed),
                                            ..Default::default()
                                        }],
                                    },
                                    cx,
                                );
                            }
                        },
                        cx,
                    ))
                    .child(self.button(
                        &format!("edit-text-style-{id}"),
                        "Edit",
                        move |s, _, cx| {
                            s.cache
                                .insert("style-edit".into(), json!({"kind":"text","id":id}));
                            s.fields.reset_prefix("style-edit-");
                            s.cache.remove("style-edit-italic");
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(self.button(
                        &format!("remove-text-style-{id}"),
                        "Delete",
                        move |s, _, cx| s.execute(Command::RemoveTextStyle { id }, cx),
                        cx,
                    )),
            );
        }
        content = content.child(self.fields.surface_input(
            "text-style-name",
            "Style name",
            "",
            FieldMode::Single,
            window,
            cx,
        ));
        if self.hit().is_some() {
            content = content.child(self.button(
                "add-text-style",
                "Create style from selection",
                |s, _, cx| {
                    let Some(h) = s.hit() else { return };
                    let text = &h.element.style.text_style;
                    let style = TextStyle {
                        id: Uuid::new_v4(),
                        name: s.fields.value("text-style-name", cx),
                        font_family: text.font_family.clone(),
                        size: text.size,
                        weight: text.weight,
                        line_height: text.line_height,
                        letter_spacing: text.letter_spacing,
                        italic: text.italic,
                    };
                    s.execute(Command::AddTextStyle { style }, cx);
                },
                cx,
            ));
        }
        content
    }
    fn style_editor(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let edit = self.cache["style-edit"].clone();
        let id = edit["id"].clone();
        let text = edit["kind"] == "text";
        let styles = serde_json::to_value(&self.session.project().styles).unwrap_or_default();
        let field = if text { "text" } else { "colours" };
        let Some(style) = styles[field]
            .as_array()
            .and_then(|items| items.iter().find(|s| s["id"] == id))
            .cloned()
        else {
            self.cache.remove("style-edit");
            return content;
        };
        content = content.child(self.button(
            "style-edit-back",
            "Back to styles",
            |s, _, cx| {
                s.cache.remove("style-edit");
                cx.notify();
            },
            cx,
        ));
        let fields = if text {
            vec![
                ("name", "Name"),
                ("fontFamily", "Font"),
                ("size", "Font size"),
                ("weight", "Weight"),
                ("lineHeight", "Line height"),
                ("letterSpacing", "Letter spacing"),
            ]
        } else {
            vec![("name", "Name"), ("value", "Colour")]
        };
        for (field, label) in &fields {
            let value = match &style[*field] {
                Value::String(v) => v.clone(),
                v => v.to_string(),
            };
            content = content.child(self.fields.surface_input(
                &format!("style-edit-{field}"),
                label,
                value,
                FieldMode::Single,
                window,
                cx,
            ));
        }
        if text {
            let italic = self
                .cache
                .get("style-edit-italic")
                .and_then(Value::as_bool)
                .unwrap_or(style["italic"] == true);
            content = content.child(self.button(
                "style-edit-italic",
                if italic { "✓ Italic" } else { "Italic" },
                move |s, _, cx| {
                    s.cache.insert("style-edit-italic".into(), json!(!italic));
                    cx.notify();
                },
                cx,
            ));
        }
        content.child(self.button(
            "style-edit-save",
            "Save style",
            move |s, _, cx| {
                let mut changed = style.clone();
                for (field, _) in &fields {
                    let value = s.fields.value(&format!("style-edit-{field}"), cx);
                    changed[*field] = if style[*field].is_number() {
                        let number = if *field == "weight" {
                            value.parse::<u16>().ok().map(|n| json!(n))
                        } else {
                            value
                                .parse::<f64>()
                                .ok()
                                .filter(|n| n.is_finite())
                                .map(|n| json!(n))
                        };
                        let Some(number) = number else {
                            s.error = Some("Enter a valid style value.".into());
                            cx.notify();
                            return;
                        };
                        number
                    } else {
                        json!(value)
                    };
                }
                if text {
                    changed["italic"] = s
                        .cache
                        .get("style-edit-italic")
                        .cloned()
                        .unwrap_or_else(|| style["italic"].clone());
                }
                let command = if text {
                    serde_json::from_value(changed).map(|style| Command::UpdateTextStyle { style })
                } else {
                    serde_json::from_value(changed)
                        .map(|style| Command::UpdateColourStyle { style })
                };
                match command {
                    Ok(command) => s.execute(command, cx),
                    Err(error) => {
                        s.error = Some(error.to_string());
                        cx.notify();
                    }
                }
            },
            cx,
        ))
    }
}
