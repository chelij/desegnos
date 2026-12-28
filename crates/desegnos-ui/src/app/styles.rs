use super::*;
use desegnos_core::{
    ColourStyle, DesignTokens, ElementLayout, StackAlign, StackDirection, StackJustify, TextStyle,
    TokenEntry,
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
                    s.patch_targets(std::slice::from_ref(&h), cx, |hit| ElementPatch {
                        id: hit.element.id,
                        layout: Some(layout.clone()),
                        ..Default::default()
                    });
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
                    let mut next = layout.clone();
                    next[field] = json!(choice);
                    let h = hit.clone();
                    row = row.child(self.button(
                        &format!("layout-{field}-{choice}"),
                        choice,
                        move |s, _, cx| {
                            if let Ok(layout) = serde_json::from_value::<desegnos_core::ElementLayout>(next.clone()) {
                                s.patch_targets(std::slice::from_ref(&h), cx, |hit| {
                                    ElementPatch {
                                        id: hit.element.id,
                                        layout: Some(layout.clone()),
                                        ..Default::default()
                                    }
                                });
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
                let is_wrapped = layout["wrap"] == true;
                let wrap_btn = self.button(
                    "layout-wrap",
                    "Wrap",
                    move |s, _, cx| {
                        if let Ok(layout) = serde_json::from_value::<desegnos_core::ElementLayout>(wrapped.clone()) {
                            s.patch_targets(std::slice::from_ref(&h), cx, |hit| {
                                ElementPatch {
                                    id: hit.element.id,
                                    layout: Some(layout.clone()),
                                    ..Default::default()
                                }
                            });
                        }
                    },
                    cx,
                );
                content = content.child(if is_wrapped {
                    crate::ui::active(wrap_btn, cx)
                } else {
                    wrap_btn
                });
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
                    if let Ok(layout) = serde_json::from_value::<desegnos_core::ElementLayout>(layout) {
                        s.patch_targets(std::slice::from_ref(&h), cx, |hit| ElementPatch {
                            id: hit.element.id,
                            layout: Some(layout.clone()),
                            ..Default::default()
                        });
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
                            let mut style = h.element.style.clone();
                            style.references.fill = Some(id);
                            style.fill = Some(value.clone());
                            pages.entry(h.page).or_default().push(ElementPatch {
                                id: h.element.id,
                                style: Some(style),
                                size_id: Some(h.size),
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
                                let mut changed = h.element.style.clone();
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
            content = content.child(
                crate::ui::check_row("style-edit-italic", "Italic", italic, cx).on_click(
                    cx.listener(move |s, _, _, cx| {
                        s.cache.insert("style-edit-italic".into(), json!(!italic));
                        cx.notify();
                    }),
                ),
            );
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

    fn update_design_tokens(
        &mut self,
        change: impl FnOnce(&mut DesignTokens),
        cx: &mut Context<Self>,
    ) {
        let mut tokens = self.session.project().styles.tokens.clone();
        change(&mut tokens);
        self.execute(Command::UpdateDesignTokens { tokens }, cx);
    }

    fn token_group_rows(
        &mut self,
        group: &'static str,
        label: &'static str,
        default_name: &'static str,
        default_value: &'static str,
        entries: &[TokenEntry],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut block = div().flex().flex_col().gap_1().w_full();
        let heading = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(crate::theme::SPACE_2))
            .child(crate::ui::section_label(label, cx))
            .child(
                crate::ui::dock_link_action(format!("tokens-add-{group}"), "Add", cx).on_click(
                    cx.listener(move |s, _, _, cx| {
                        s.update_design_tokens(
                            |tokens| {
                                let list = match group {
                                    "spacing" => &mut tokens.spacing,
                                    "radii" => &mut tokens.radii,
                                    _ => &mut tokens.shadows,
                                };
                                let next_idx = list.len() + 1;
                                list.push(TokenEntry {
                                    id: Uuid::new_v4(),
                                    name: format!("{default_name} {next_idx}"),
                                    value: default_value.to_owned(),
                                });
                            },
                            cx,
                        );
                    }),
                ),
            );
        block = block.child(heading);
        for entry in entries {
            let id = entry.id;
            let current_name = entry.name.clone();
            let current_value = entry.value.clone();
            let row = div()
                .flex()
                .items_center()
                .gap_1()
                .w_full()
                .child(div().flex_1().min_w_0().child(self.field_text(
                    &format!("token-{group}-name-{id}"),
                    Some(&entry.name),
                    "Name",
                    move |s, text, cx| {
                        let trimmed = text.trim();
                        if trimmed.is_empty() || trimmed == current_name {
                            return;
                        }
                        s.update_design_tokens(
                            |tokens| {
                                let list = match group {
                                    "spacing" => &mut tokens.spacing,
                                    "radii" => &mut tokens.radii,
                                    _ => &mut tokens.shadows,
                                };
                                if let Some(item) = list.iter_mut().find(|item| item.id == id) {
                                    item.name = trimmed.to_owned();
                                }
                            },
                            cx,
                        );
                    },
                    window,
                    cx,
                )))
                .child(div().flex_1().min_w_0().child({
                    let field_key = format!("token-{group}-value-{id}");
                    let field_key_cb = field_key.clone();
                    self.field_text(
                        &field_key,
                        Some(&entry.value),
                        default_value,
                        move |s, text, cx| {
                            let trimmed = text.trim();
                            if trimmed.is_empty() || trimmed == current_value {
                                return;
                            }
                            if let Err(err) =
                                desegnos_core::validate_design_token_value(group, trimmed)
                            {
                                s.fields.reset(&field_key_cb);
                                s.set_notice(&err.to_string(), true, cx);
                                return;
                            }
                            s.update_design_tokens(
                                |tokens| {
                                    let list = match group {
                                        "spacing" => &mut tokens.spacing,
                                        "radii" => &mut tokens.radii,
                                        _ => &mut tokens.shadows,
                                    };
                                    if let Some(item) = list.iter_mut().find(|item| item.id == id) {
                                        item.value = trimmed.to_owned();
                                    }
                                },
                                cx,
                            );
                        },
                        window,
                        cx,
                    )
                }))
                .child(self.style_delete_button(
                    format!("delete-token-{group}-{id}"),
                    "Delete token",
                    move |s, cx| {
                        s.update_design_tokens(
                            |tokens| {
                                let list = match group {
                                    "spacing" => &mut tokens.spacing,
                                    "radii" => &mut tokens.radii,
                                    _ => &mut tokens.shadows,
                                };
                                list.retain(|item| item.id != id);
                            },
                            cx,
                        );
                    },
                    cx,
                ));
            block = block.child(row);
        }
        block
    }

    fn design_tokens_section(
        &mut self,
        tokens: &DesignTokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        const KEY: &str = "props-design-tokens";
        let open = super::CollapsedSections::open(&self.cache, "layers-collapsed", KEY);
        let t = crate::theme::tokens(cx);
        let head = div()
            .id("design-tokens-head")
            .flex()
            .items_center()
            .gap(px(1.))
            .h(px(crate::theme::CONTROL_SM))
            .cursor_pointer()
            .child(
                div()
                    .w(px(16.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if open {
                        icon("chevron-down", 12., t.muted)
                    } else {
                        icon("chevron-right", 12., t.muted)
                    }),
            )
            .child(crate::ui::section_label("Tokens", cx))
            .child(
                div()
                    .id("extract-design-tokens")
                    .ml_auto()
                    .px(px(crate::theme::SPACE_2))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .rounded(px(crate::theme::RADIUS_XS))
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted).text_color(t.text))
                    .tooltip(crate::ui::tip(
                        "Extract colours, text styles, spacing, radii and shadows from pages and references",
                    ))
                    .child("Extract")
                    .on_click(cx.listener(|s, _, _, cx| {
                        cx.stop_propagation();
                        let extracted = desegnos_core::extract_project_tokens(s.session.project());
                        if extracted.is_empty() {
                            s.pending_extracted_styles = None;
                            s.set_notice("No new tokens found to extract.", false, cx);
                            return;
                        }
                        if !super::CollapsedSections::open(&s.cache, "layers-collapsed", KEY) {
                            super::CollapsedSections::toggle(&mut s.cache, "layers-collapsed", KEY);
                        }
                        s.pending_extracted_styles = Some(extracted);
                        cx.notify();
                    })),
            )
            .on_click(cx.listener(|s, _, _, cx| {
                super::CollapsedSections::toggle(&mut s.cache, "layers-collapsed", KEY);
                cx.notify();
            }));
        let mut container = div().flex().flex_col().gap_2().w_full().child(head);
        if !open {
            return container;
        }
        let mut details = div().flex().flex_col().gap_2().w_full().pl_2();
        if let Some(pending) = self.pending_extracted_styles.clone() {
            let mut preview = div()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_2))
                .p(px(crate::theme::SPACE_2))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(t.border)
                .bg(t.surface_raised)
                .child(
                    div()
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.text)
                        .child("Proposed tokens"),
                );
            if !pending.colours.is_empty() {
                let mut swatches = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(crate::theme::SPACE_1));
                for colour in &pending.colours {
                    let bg = super::property_colour::colour_hsla(&colour.value)
                        .unwrap_or_else(|| t.muted.into());
                    swatches = swatches.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(4.))
                            .py(px(2.))
                            .rounded(px(crate::theme::RADIUS_XS))
                            .border_1()
                            .border_color(t.border)
                            .child(div().w(px(10.)).h(px(10.)).rounded_full().bg(bg))
                            .child(
                                div()
                                    .text_size(px(crate::theme::TEXT_XS))
                                    .text_color(t.muted)
                                    .child(colour.value.clone()),
                            ),
                    );
                }
                preview = preview.child(swatches);
            }
            if !pending.text.is_empty() {
                let labels: Vec<String> = pending
                    .text
                    .iter()
                    .map(|ts| format!("{} ({} {}px)", ts.name, ts.font_family, ts.size.round() as u32))
                    .collect();
                preview = preview.child(
                    div()
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.muted)
                        .child(format!("Text: {}", labels.join(", "))),
                );
            }
            let scale_items: Vec<String> = pending
                .tokens
                .spacing
                .iter()
                .chain(pending.tokens.radii.iter())
                .chain(pending.tokens.shadows.iter())
                .map(|entry| format!("{}: {}", entry.name, entry.value))
                .collect();
            if !scale_items.is_empty() {
                preview = preview.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(crate::theme::SPACE_1))
                        .children(
                            scale_items
                                .into_iter()
                                .map(|item| crate::ui::badge(item, cx)),
                        ),
                );
            }
            let actions = div()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .child(
                    crate::ui::primary_small("apply-extracted-tokens", "Apply", cx).on_click(
                        cx.listener(|s, _, _, cx| {
                            if let Some(extracted) = s.pending_extracted_styles.take() {
                                let token_count = extracted.tokens.spacing.len()
                                    + extracted.tokens.radii.len()
                                    + extracted.tokens.shadows.len();
                                let summary = format!(
                                    "Applied {} colours, {} text styles, {} tokens.",
                                    extracted.colours.len(),
                                    extracted.text.len(),
                                    token_count
                                );
                                s.execute(
                                    Command::ApplyExtractedStyles {
                                        colours: extracted.colours,
                                        text: extracted.text,
                                        tokens: extracted.tokens,
                                    },
                                    cx,
                                );
                                s.set_notice(&summary, false, cx);
                            }
                        }),
                    ),
                )
                .child(
                    crate::ui::ghost_button("dismiss-extracted-tokens", "Dismiss", cx)
                        .h(px(crate::theme::CONTROL_SM))
                        .min_h(px(crate::theme::CONTROL_SM))
                        .px(px(crate::theme::SPACE_3))
                        .text_size(px(crate::theme::TEXT_XS))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.pending_extracted_styles = None;
                            cx.notify();
                        })),
                );
            preview = preview.child(actions);
            details = details.child(preview);
        }
        details = details
            .child(self.token_group_rows(
                "spacing",
                "Spacing",
                "Space",
                "16px",
                &tokens.spacing,
                window,
                cx,
            ))
            .child(self.token_group_rows(
                "radii",
                "Radius",
                "Radius",
                "8px",
                &tokens.radii,
                window,
                cx,
            ))
            .child(self.token_group_rows(
                "shadows",
                "Shadows",
                "Shadow",
                "0 4px 12px rgba(0,0,0,0.12)",
                &tokens.shadows,
                window,
                cx,
            ));

        let mut dark_block=div().flex().flex_col().gap_1().w_full().child(crate::ui::section_label("Unpaired dark colours",cx));
        for dark in &tokens.dark_colours {
            if self.session.project().styles.colours.iter().any(|c|self.session.project().styles.dark_colour_style(c.id).is_some_and(|d|d.id==dark.id)){continue}
            let id = dark.id;
            let current_name = dark.name.clone();
            let current_value = dark.value.clone();
            let row = div()
                .flex()
                .items_center()
                .gap_1()
                .w_full()
                .child(
                    div()
                        .w(px(16.))
                        .h(px(16.))
                        .flex_none()
                        .rounded(px(crate::theme::RADIUS_XS))
                        .border_1()
                        .border_color(t.border)
                        .bg(color(&dark.value)),
                )
                .child(div().flex_1().min_w_0().child(self.field_text(
                    &format!("token-dark-name-{id}"),
                    Some(&dark.name),
                    "Colour name",
                    move |s, text, cx| {
                        let trimmed = text.trim();
                        if trimmed.is_empty() || trimmed == current_name {
                            return;
                        }
                        s.update_design_tokens(
                            |tokens| {
                                if let Some(item) =
                                    tokens.dark_colours.iter_mut().find(|item| item.id == id)
                                {
                                    item.name = trimmed.to_owned();
                                }
                            },
                            cx,
                        );
                    },
                    window,
                    cx,
                )))
                .child(div().w(px(76.)).flex_none().child(self.field_text(
                    &format!("token-dark-value-{id}"),
                    Some(&dark.value),
                    "#111111",
                    move |s, text, cx| {
                        let trimmed = text.trim();
                        if trimmed.is_empty() || trimmed == current_value {
                            return;
                        }
                        s.update_design_tokens(
                            |tokens| {
                                if let Some(item) =
                                    tokens.dark_colours.iter_mut().find(|item| item.id == id)
                                {
                                    item.value = trimmed.to_owned();
                                }
                            },
                            cx,
                        );
                    },
                    window,
                    cx,
                )))
                .child(self.style_delete_button(
                    format!("delete-token-dark-{id}"),
                    "Delete dark colour",
                    move |s, cx| {
                        s.update_design_tokens(
                            |tokens| {
                                tokens.dark_colours.retain(|item| item.id != id);
                            },
                            cx,
                        );
                    },
                    cx,
                ));
            dark_block = dark_block.child(row);
        }
        if tokens.dark_colours.iter().any(|d|!self.session.project().styles.colours.iter().any(|c|self.session.project().styles.dark_colour_style(c.id).is_some_and(|v|v.id==d.id))){details=details.child(dark_block);}
        container = container.child(details);
        container
    }

    fn update_project_text_style(
        &mut self,
        id: Uuid,
        change: impl FnOnce(&mut TextStyle),
        cx: &mut Context<Self>,
    ) {
        let Some(mut style) = self
            .session
            .project()
            .styles
            .text
            .iter()
            .find(|style| style.id == id)
            .cloned()
        else {
            return;
        };
        change(&mut style);
        self.execute(Command::UpdateTextStyle { style }, cx);
    }

    fn style_delete_button(
        &self,
        id: String,
        tooltip: &'static str,
        on_click: impl Fn(&mut AppView, &mut Context<AppView>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.style_delete_button_ordered(id,tooltip,on_click,false,cx)
    }

    // Palette actions carry a file/alternative epoch and are queued in exact
    // edit order. They can safely accept the next discrete click while a
    // previous palette edit is pending; other modifier removals still need
    // the current projected geometry/selection and remain guarded.
    fn style_delete_button_ordered(
        &self,id:String,tooltip:&'static str,
        on_click:impl Fn(&mut AppView,&mut Context<AppView>)+'static,
        queueable:bool,cx:&mut Context<Self>,
    )->Stateful<Div>{
        let t = crate::theme::tokens(cx);
        let busy = !queueable&&self.properties_busy();
        div()
            .id(SharedString::from(id))
            .tooltip(crate::ui::tip(tooltip))
            .w(px(crate::theme::CONTROL_SM))
            .h(px(crate::theme::CONTROL_SM))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(crate::theme::RADIUS_SM))
            .when(busy, |btn| btn.opacity(0.4).cursor_default())
            .when(!busy, |btn| {
                btn.cursor_pointer().hover(move |s| s.bg(t.surface_muted))
            })
            .child(icon("close", 13., t.muted))
            .on_click(cx.listener(move |s, _, _, cx| {
                if queueable||!s.properties_busy() {
                    on_click(s, cx);
                }
            }))
    }

    pub(super) fn project_styles_section(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        const SECTION: &str = "props-project-styles";
        if !self.property_section_open(SECTION) {
            return self.property_section(SECTION, "Styles", div(), cx);
        }

        let styles = self.session.project().styles.clone();
        let colour_heading = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(crate::theme::SPACE_2))
            .child(crate::ui::section_label("Colours", cx))
            .child(self.project_colour_add_swatch(window, cx));
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .child(colour_heading);
        for style in &styles.colours {
            let id = style.id;
            let epoch=self.input_router.tab_epoch();
            let current_name = style.name.clone();
            let row = div()
                .flex()
                .items_center()
                .gap_1()
                .w_full()
                .child(self.project_colour_swatch(style, false, window, cx))
                .child(div().flex_1().min_w_0().child(self.field_text(
                    &format!("colour-style-name-{id}"),
                    Some(&style.name),
                    "Colour name",
                    move |s, name, cx| {
                        let trimmed = name.trim();
                        if trimmed.is_empty() || trimmed == current_name {
                            return;
                        }
                        s.update_colour_style(
                            id,
                            |item| item.name = trimmed.to_owned(),
                            cx,
                        );
                    },
                    window,
                    cx,
                )))
                .child(self.style_delete_button_ordered(
                    format!("delete-colour-style-{id}"),
                    "Delete colour style",
                    move |s, cx| {
                        if epoch==s.input_router.tab_epoch(){s.queue_palette_edit(Command::RemoveColourStyle{id},false,cx);}
                    },
                    true,cx,
                ));
            let variant=styles.dark_colour_style(id).cloned();
            if let Some(mut variant)=variant{
                // Legacy name-matched values are displayed using the canonical
                // owner ID; the edit command migrates the pair if necessary.
                variant.id=id;variant.name=style.name.clone();
                body=body.child(row).child(div().w_full().flex().items_center().gap_1()
                    .pl(px(crate::theme::SPACE_3))
                    .child(self.project_colour_swatch(&variant,true,window,cx))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(crate::theme::TEXT_XS))
                        .child(format!("Dark ({})",variant.value)))
                    .child(self.style_delete_button_ordered(format!("remove-colour-dark-{id}"),"Remove dark value",move|s,cx|{
                        if epoch==s.input_router.tab_epoch(){s.queue_palette_edit(Command::SetColourStyleDark{id,value:None},false,cx);}
                    },true,cx)));
            }else{
                let value=style.value.clone();
                body=body.child(row.child(crate::ui::dock_link_action(
                    SharedString::from(format!("add-colour-dark-{id}")),"Add dark",cx)
                    .flex_none()
                    .whitespace_nowrap()
                    .on_click(cx.listener(move|s,_,_,cx|{
                        if epoch==s.input_router.tab_epoch(){s.queue_palette_edit(Command::SetColourStyleDark{id,value:Some(value.clone())},false,cx);}
                    }))));
            }
        }

        let text_heading = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(crate::theme::SPACE_2))
            .child(crate::ui::section_label("Text styles", cx))
            .child(
                crate::ui::dock_link_action("styles-add-text", "Add text style", cx).on_click(
                    cx.listener(|s, _, _, cx| {
                        let styles = &s.session.project().styles.text;
                        let defaults = desegnos_core::ElementTextStyle::default();
                        let style = TextStyle {
                            id: Uuid::new_v4(),
                            name: format!("Text {}", styles.len() + 1),
                            font_family: defaults.font_family,
                            size: defaults.size,
                            weight: defaults.weight,
                            line_height: defaults.line_height,
                            letter_spacing: defaults.letter_spacing,
                            italic: defaults.italic,
                        };
                        s.execute(Command::AddTextStyle { style }, cx);
                    }),
                ),
            );
        body = body.child(text_heading);
        for style in styles.text {
            let id = style.id;
            let name = style.name.clone();
            let key = format!("text-style-{id}");
            let open_style = super::CollapsedSections::open(&self.cache, "layers-collapsed", &key);
            let t = crate::theme::tokens(cx);
            let head = div()
                .id(SharedString::from(format!("text-style-head-{id}")))
                .flex()
                .items_center()
                .gap(px(1.))
                .h(px(crate::theme::CONTROL_SM))
                .cursor_pointer()
                .child(
                    div()
                        .w(px(16.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(if open_style {
                            icon("chevron-down", 12., t.muted)
                        } else {
                            icon("chevron-right", 12., t.muted)
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.text)
                        .child(name.clone()),
                )
                .on_click(cx.listener({
                    let key = key.clone();
                    move |s, _, _, cx| {
                        super::CollapsedSections::toggle(&mut s.cache, "layers-collapsed", &key);
                        cx.notify();
                    }
                }));
            body = body.child(head);
            if open_style {
                let mut details = div().flex().flex_col().gap_1().w_full().pl_2();
                let current_name = name.clone();
                details = details.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .w_full()
                        .child(div().flex_1().min_w_0().child(self.field_text(
                            &format!("text-style-name-{id}"),
                            Some(&name),
                            "Style name",
                            move |s, name, cx| {
                                let trimmed = name.trim();
                                if trimmed.is_empty() || trimmed == current_name {
                                    return;
                                }
                                s.update_project_text_style(
                                    id,
                                    |style| style.name = trimmed.to_owned(),
                                    cx,
                                );
                            },
                            window,
                            cx,
                        )))
                        .child(self.style_delete_button(
                            format!("delete-text-style-{id}"),
                            "Delete text style",
                            move |s, cx| {
                                s.execute(Command::RemoveTextStyle { id }, cx);
                            },
                            cx,
                        )),
                );
                let font_control = self.font_field(
                    &format!("text-style-font-{id}"),
                    Some(&style.font_family),
                    move |s: &mut AppView, value: Option<String>, cx| {
                        let Some(family) = value else { return };
                        s.update_project_text_style(id, |style| style.font_family = family, cx);
                    },
                    move |s: &AppView, family: &str| {
                        let mut next = s
                            .session
                            .project()
                            .styles
                            .text
                            .iter()
                            .find(|item| item.id == id)?
                            .clone();
                        next.font_family = family.to_owned();
                        let project = s
                            .session
                            .project()
                            .clone()
                            .apply(
                                s.session.project().revision,
                                Command::UpdateTextStyle { style: next },
                            )
                            .ok()?;
                        Some((project, None))
                    },
                    window,
                    cx,
                );
                details = details.child(crate::ui::property_row(
                    "Font",
                    None,
                    font_control,
                    px(124.),
                    cx,
                ));
                for (kind, slug, label, unit, value) in [
                    (TextStyleNumberField::Size, "size", "Size", Some("px"), style.size),
                    (
                        TextStyleNumberField::Weight,
                        "weight",
                        "Weight",
                        None,
                        f64::from(style.weight),
                    ),
                    (
                        TextStyleNumberField::LineHeight,
                        "line-height",
                        "Line height",
                        None,
                        style.line_height,
                    ),
                    (
                        TextStyleNumberField::LetterSpacing,
                        "letter-spacing",
                        "Letter spacing",
                        Some("px"),
                        style.letter_spacing,
                    ),
                ] {
                    let (min, max) = kind.bounds();
                    let field_key = format!("text-style-{slug}-{id}");
                    details = details.child(self.field_number(
                        &field_key,
                        property_fields::NumberFieldPrefix::Label(label, None),
                        unit,
                        Some(value),
                        "",
                        move |s, text, cx| {
                            let Some(value) = kind.parse_clamped(text) else {
                                return;
                            };
                            s.update_project_text_style(
                                id,
                                move |style| kind.apply(style, value),
                                cx,
                            );
                        },
                        property_fields::FieldRule::number(Some(min), Some(max)),
                        window,
                        cx,
                    ));
                    self.set_scrub_preview(&field_key, move |s, value| {
                        let value = kind.clamp(value);
                        let mut next = s
                            .session
                            .project()
                            .styles
                            .text
                            .iter()
                            .find(|item| item.id == id)?
                            .clone();
                        kind.apply(&mut next, value);
                        let project = s
                            .session
                            .project()
                            .clone()
                            .apply(
                                s.session.project().revision,
                                Command::UpdateTextStyle { style: next },
                            )
                            .ok()?;
                        Some((project, None))
                    });
                }
                let italic = style.italic;
                details = details.child(
                    crate::ui::check_row(format!("text-style-italic-{id}"), "Italic", italic, cx)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.update_project_text_style(id, |style| style.italic = !italic, cx);
                        })),
                );
                body = body.child(details);
            }
        }
        body = body.child(self.design_tokens_section(&styles.tokens, window, cx));
        self.property_section(SECTION, "Styles", body, cx)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextStyleNumberField {
    Size,
    Weight,
    LineHeight,
    LetterSpacing,
}

impl TextStyleNumberField {
    pub(super) fn bounds(self) -> (f64, f64) {
        match self {
            Self::Size => desegnos_core::limits::TEXT_SIZE_RANGE,
            Self::Weight => (1.0, f64::from(desegnos_core::limits::MAX_FONT_WEIGHT)),
            Self::LineHeight => (0.0, desegnos_core::limits::LINE_HEIGHT_MAX),
            Self::LetterSpacing => (
                -desegnos_core::limits::MAX_LETTER_SPACING,
                desegnos_core::limits::MAX_LETTER_SPACING,
            ),
        }
    }

    pub(super) fn clamp(self, value: f64) -> f64 {
        let (min, max) = self.bounds();
        let clamped = value.clamp(min, max);
        match self {
            Self::Weight => clamped.round(),
            _ => clamped,
        }
    }

    pub(super) fn parse_clamped(self, text: &str) -> Option<f64> {
        let value = text.trim().parse::<f64>().ok()?;
        if !value.is_finite() {
            return None;
        }
        Some(self.clamp(value))
    }

    fn apply(self, style: &mut TextStyle, value: f64) {
        match self {
            Self::Size => style.size = value,
            Self::Weight => style.weight = value.round() as u16,
            Self::LineHeight => style.line_height = value,
            Self::LetterSpacing => style.letter_spacing = value,
        }
    }
}

#[cfg(test)]
mod text_style_bounds_tests {
    use super::TextStyleNumberField;
    use desegnos_core::limits;

    #[test]
    fn text_style_number_fields_clamp_to_element_text_limits() {
        assert_eq!(
            TextStyleNumberField::Size.parse_clamped("-12"),
            Some(limits::TEXT_SIZE_RANGE.0)
        );
        assert_eq!(
            TextStyleNumberField::Size.parse_clamped("9999"),
            Some(limits::TEXT_SIZE_RANGE.1)
        );
        assert_eq!(TextStyleNumberField::Weight.parse_clamped("-400"), Some(1.0));
        assert_eq!(
            TextStyleNumberField::Weight.parse_clamped("1500"),
            Some(f64::from(limits::MAX_FONT_WEIGHT))
        );
        assert_eq!(
            TextStyleNumberField::Weight.parse_clamped("499.6"),
            Some(500.0)
        );
        assert_eq!(TextStyleNumberField::LineHeight.parse_clamped("-1.5"), Some(0.0));
        assert_eq!(
            TextStyleNumberField::LineHeight.parse_clamped("42"),
            Some(limits::LINE_HEIGHT_MAX)
        );
        assert_eq!(
            TextStyleNumberField::LetterSpacing.parse_clamped("-500"),
            Some(-limits::MAX_LETTER_SPACING)
        );
        assert_eq!(
            TextStyleNumberField::LetterSpacing.parse_clamped("500"),
            Some(limits::MAX_LETTER_SPACING)
        );
        assert_eq!(TextStyleNumberField::LetterSpacing.parse_clamped("-1.5"), Some(-1.5));
        assert_eq!(TextStyleNumberField::Size.parse_clamped("NaN"), None);
        assert_eq!(TextStyleNumberField::Weight.parse_clamped("abc"), None);
    }
}
