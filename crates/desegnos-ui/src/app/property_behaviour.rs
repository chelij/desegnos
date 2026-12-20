use super::*;
use desegnos_core::{Pointer, PointerSource, PointerState};

fn same_source(pointer: &PointerSource, source: &PointerSource) -> bool {
    match (pointer, source) {
        (
            PointerSource::Element {
                page_id: first_page,
                element_id: first_element,
                ..
            },
            PointerSource::Element {
                page_id: second_page,
                element_id: second_element,
                ..
            },
        ) => first_page == second_page && first_element == second_element,
        (
            PointerSource::Boundary {
                page_id: first_page,
                ..
            },
            PointerSource::Boundary {
                page_id: second_page,
                ..
            },
        ) => first_page == second_page,
        _ => false,
    }
}

pub(super) fn behaviour_for(project: &Project, source: &PointerSource) -> Option<Pointer> {
    project
        .pointers
        .iter()
        .find(|pointer| pointer.is_behaviour() && same_source(&pointer.from, source))
        .cloned()
}

fn source_exists(project: &Project, source: &PointerSource) -> bool {
    match source {
        PointerSource::Element {
            page_id,
            element_id,
            ..
        } => project.page(*page_id).is_ok_and(|page| {
            project
                .element(*element_id)
                .is_some_and(|(owner, _)| owner.id == page.id)
        }),
        PointerSource::Boundary { page_id, .. } => project.page(*page_id).is_ok(),
    }
}

pub(super) fn behaviour_state_label(state: Option<PointerState>) -> &'static str {
    match state {
        Some(PointerState::Wired) => "Built",
        Some(
            PointerState::Unwired | PointerState::NeedsGenerating | PointerState::NeedsExporting,
        ) => "Not built yet",
        _ => "",
    }
}

fn action_row(actions: Vec<AnyElement>) -> Div {
    let mut row = div()
        .w_full()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(crate::theme::SPACE_4));
    for action in actions {
        row = row.child(action);
    }
    row
}

fn quiet_action(id: &str, label: &str, cx: &App) -> AnyElement {
    div()
        .id(SharedString::from(id.to_owned()))
        .h(px(crate::theme::PROPS_FIELD))
        .px(px(crate::theme::SPACE_4))
        .flex()
        .items_center()
        .rounded(px(crate::theme::RADIUS_SM))
        .border_1()
        .border_color(crate::theme::tokens(cx).border)
        .text_size(px(crate::theme::TEXT_XS))
        .opacity(0.4)
        .child(label.to_owned())
        .into_any_element()
}

pub(super) fn ensure_important(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.to_ascii_lowercase().ends_with("!important") {
        trimmed.to_owned()
    } else {
        format!("{trimmed} !important")
    }
}

pub(super) fn build_state_preview_css(
    html: &str,
    css: &str,
    targets: &[Uuid],
    state: &str,
) -> Option<String> {
    if state == "default" {
        return None;
    }
    let mut out = String::new();
    for id in targets {
        let decls = desegnos_core::read_state_declarations(html, css, *id, state);
        if decls.is_empty() {
            continue;
        }
        out.push_str(&format!(
            "[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"] {{\n"
        ));
        for (prop, val) in decls {
            let clean = val.strip_suffix("!important").unwrap_or(&val).trim();
            if !clean.is_empty() {
                out.push_str(&format!("  {prop}: {clean} !important;\n"));
            }
        }
        out.push_str("}\n");
    }
    (!out.is_empty()).then_some(out)
}

impl AppView {
    pub(super) fn behaviour_note(
        &mut self,
        source: &PointerSource,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let (pointer, state, broken, start_missing, ai_connected) = {
            let project = self.session.project();
            let pointer = behaviour_for(project, source)?;
            let state = project
                .pointer_states()
                .into_iter()
                .find(|view| view.id == pointer.id);
            let broken = pointer.is_broken(project);
            let start_missing = !source_exists(project, &pointer.from);
            let ai_connected = self
                .cache
                .get("ai")
                .is_some_and(|ai| ai["readiness"]["ready"] == true);
            (pointer, state, broken, start_missing, ai_connected)
        };
        let mut note = div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().child(pointer.comment.clone()));
        let clash = broken
            || matches!(
                state.as_ref().map(|view| view.state),
                Some(PointerState::CodeChanged | PointerState::Contradicts)
            );
        if !clash {
            let label = behaviour_state_label(state.as_ref().map(|view| view.state));
            if !label.is_empty() {
                note = note.child(
                    div()
                        .text_xs()
                        .text_color(crate::theme::tokens(cx).muted)
                        .child(label),
                );
            }
            return Some(note);
        }
        let state = state?;
        let id = pointer.id;
        match state.state {
            PointerState::Broken => {
                note = note.child(div().child(format!(
                    "Its {} no longer exists.",
                    if start_missing { "start" } else { "target" }
                )));
                let from = pointer.from.clone();
                let reattach = crate::ui::dock_action("behaviour-reattach", "Reattach", cx)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.flush_properties(cx);
                        s.pointer_start = Some(from.clone());
                        s.tool = "pointer";
                        s.pointer = None;
                        s.selected = None;
                        s.additional.clear();
                        s.selected_items.clear();
                        cx.notify();
                    }))
                    .into_any_element();
                let remove = crate::ui::dock_action("behaviour-remove", "Remove", cx)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.execute(Command::RemovePointers { ids: vec![id] }, cx);
                        s.pointer = None;
                    }))
                    .into_any_element();
                note = note.child(action_row(vec![reattach, remove]));
            }
            PointerState::CodeChanged => {
                note = note.child(div().child("Its exported code changed outside the pointer."));
                let export = matches!(
                    state.state,
                    PointerState::CodeChanged | PointerState::NeedsExporting
                );
                let keep_comment = crate::ui::dock_action("behaviour-keep-comment", "Keep comment", cx)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.execute(
                            if export {
                                Command::ForgetExportPointer { pointer_id: id }
                            } else {
                                Command::SetPointerWiring {
                                    pointer_id: id,
                                    wiring: None,
                                    comment: None,
                                }
                            },
                            cx,
                        )
                    }))
                    .into_any_element();
                let keep_code = if ai_connected {
                    crate::ui::dock_action("behaviour-keep-code", "Keep code", cx)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.invoke(
                                "keep_pointer_code",
                                json!({"projectId":s.session.project().id,"pointerId":id}),
                                cx,
                            )
                        }))
                        .into_any_element()
                } else {
                    quiet_action("behaviour-keep-code", "Keep code", cx)
                };
                note = note.child(action_row(vec![keep_comment, keep_code]));
                if !ai_connected {
                    note = note.child(
                        div()
                            .text_xs()
                            .text_color(crate::theme::tokens(cx).muted)
                            .child("Connect AI to rewrite the comment from the code."),
                    );
                }
            }
            PointerState::Contradicts => {
                note = note.child(
                    div().child("Another pointer from the same source says something different."),
                );
                let other = state.clash_with.first().copied();
                let merged = other.and_then(|other_id| {
                    self.session
                        .project()
                        .pointers
                        .iter()
                        .find(|other| other.id == other_id)
                        .map(|other| {
                            [pointer.comment.trim(), other.comment.trim()]
                                .into_iter()
                                .filter(|comment| !comment.is_empty())
                                .collect::<Vec<_>>()
                                .join("\n\n")
                        })
                });
                let keep_this = match other {
                    Some(other) => crate::ui::dock_action(
                        "behaviour-keep-this",
                        "Keep this one",
                        cx,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.execute(
                            Command::ResolvePointerClash {
                                keep: id,
                                drop: vec![other],
                                merged_comment: None,
                            },
                            cx,
                        );
                    }))
                    .into_any_element(),
                    None => quiet_action("behaviour-keep-this", "Keep this one", cx),
                };
                let merge = match (other, merged) {
                    (Some(other), Some(comment)) => crate::ui::dock_action(
                        "behaviour-merge",
                        "Merge",
                        cx,
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.execute(
                            Command::ResolvePointerClash {
                                keep: id,
                                drop: vec![other],
                                merged_comment: Some(comment.clone()),
                            },
                            cx,
                        );
                    }))
                    .into_any_element(),
                    _ => quiet_action("behaviour-merge", "Merge", cx),
                };
                note = note.child(action_row(vec![keep_this, merge]));
            }
            _ => {}
        }
        Some(note)
    }

    pub(super) fn interaction_state(&self) -> &'static str {
        match self
            .cache
            .get("property:behaviour-open")
            .and_then(Value::as_str)
        {
            Some("hover") => "hover",
            Some("focus") => "focus",
            Some("focus-visible") => "focus-visible",
            Some("active") => "active",
            Some("disabled") => "disabled",
            Some("checked") => "checked",
            _ => "default",
        }
    }

    /// Collapsible Position mode (`Auto / Sticky / Fixed`) in Layout Properties (DES-128).
    /// Reveals `Top`, `Bottom`, and `Z-index` only when set to `Sticky` or `Fixed`.
    pub(super) fn position_mode_section(
        &mut self,
        hits: &[Hit],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let Some(first) = hits.first() else {
            return body;
        };
        let page_id = first.page;
        let size_id = first.size;
        let targets: Vec<Uuid> = hits.iter().map(|hit| hit.element.id).collect();
        let current_css = self
            .session
            .project()
            .page(page_id)
            .ok()
            .and_then(|page| page.size(size_id))
            .and_then(|size| size.code.as_ref())
            .map(|code| code.css.as_str())
            .unwrap_or("");
        let decls = desegnos_core::read_managed_css(
            current_css,
            &first.element.id.to_string(),
            None,
        );
        let mode = match decls
            .get("position")
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("sticky") => "sticky",
            Some("fixed") => "fixed",
            _ => "auto",
        };
        let parse_px = |raw: Option<&String>| -> Option<f64> {
            let s = raw?.trim();
            s.strip_suffix("px")
                .unwrap_or(s)
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
        };
        let top_px = parse_px(decls.get("top"));
        let bottom_px = parse_px(decls.get("bottom"));
        let z_index = decls
            .get("z-index")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite());

        let position_select = self.field_select(
            property_fields::LabeledText {
                key: "property-layout-position",
                label: "Position",
                value: Some(mode),
                placeholder: "Auto",
            },
            &[("auto", "Auto"), ("sticky", "Sticky"), ("fixed", "Fixed")],
            {
                let targets = targets.clone();
                let has_vertical_offset = top_px.is_some() || bottom_px.is_some();
                move |s, value, cx| {
                    let mut code = s.code_for_layout(page_id, size_id);
                    for id in &targets {
                        let mut patch = BTreeMap::new();
                        match value {
                            "sticky" | "fixed" => {
                                patch.insert("position".into(), Some(value.to_owned()));
                                if value == "sticky" && !has_vertical_offset {
                                    patch.insert("top".into(), Some("0px".into()));
                                }
                            }
                            _ => {
                                patch.insert("position".into(), None);
                                patch.insert("top".into(), None);
                                patch.insert("bottom".into(), None);
                                patch.insert("z-index".into(), None);
                            }
                        }
                        code.css = desegnos_core::patch_managed_css(
                            &code.css,
                            &id.to_string(),
                            None,
                            &patch,
                        );
                    }
                    s.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
                }
            },
            window,
            cx,
        );
        body = body.child(position_select);

        if mode == "auto" {
            return body;
        }

        let top_field = self.field_number(
            "property-layout-position-top",
            property_fields::NumberFieldPrefix::Label("Top", None),
            Some("px"),
            top_px,
            "Auto",
            {
                let targets = targets.clone();
                move |s, text, cx| {
                    let trimmed = text.trim();
                    let next = if trimmed.is_empty() {
                        None
                    } else if let Ok(v) = trimmed.parse::<f64>()
                        && v.is_finite()
                    {
                        Some(format!("{}px", v.clamp(-9999.0, 9999.0).round()))
                    } else {
                        return;
                    };
                    let mut code = s.code_for_layout(page_id, size_id);
                    for id in &targets {
                        let mut patch = BTreeMap::new();
                        patch.insert("top".into(), next.clone());
                        code.css = desegnos_core::patch_managed_css(
                            &code.css,
                            &id.to_string(),
                            None,
                            &patch,
                        );
                    }
                    s.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
                }
            },
            property_fields::FieldRule::number(Some(-9999.), Some(9999.)),
            window,
            cx,
        );

        let bottom_field = self.field_number(
            "property-layout-position-bottom",
            property_fields::NumberFieldPrefix::Label("Bottom", None),
            Some("px"),
            bottom_px,
            "Auto",
            {
                let targets = targets.clone();
                move |s, text, cx| {
                    let trimmed = text.trim();
                    let next = if trimmed.is_empty() {
                        None
                    } else if let Ok(v) = trimmed.parse::<f64>()
                        && v.is_finite()
                    {
                        Some(format!("{}px", v.clamp(-9999.0, 9999.0).round()))
                    } else {
                        return;
                    };
                    let mut code = s.code_for_layout(page_id, size_id);
                    for id in &targets {
                        let mut patch = BTreeMap::new();
                        patch.insert("bottom".into(), next.clone());
                        code.css = desegnos_core::patch_managed_css(
                            &code.css,
                            &id.to_string(),
                            None,
                            &patch,
                        );
                    }
                    s.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
                }
            },
            property_fields::FieldRule::number(Some(-9999.), Some(9999.)),
            window,
            cx,
        );

        let z_field = self.field_number(
            "property-layout-z-index",
            property_fields::NumberFieldPrefix::Label("Z-index", None),
            None,
            z_index,
            "Auto",
            {
                let targets = targets.clone();
                move |s, text, cx| {
                    let trimmed = text.trim();
                    let next = if trimmed.is_empty() {
                        None
                    } else if let Ok(v) = trimmed.parse::<f64>()
                        && v.is_finite()
                    {
                        Some((v.clamp(-9999.0, 9999.0).round() as i32).to_string())
                    } else {
                        return;
                    };
                    let mut code = s.code_for_layout(page_id, size_id);
                    for id in &targets {
                        let mut patch = BTreeMap::new();
                        patch.insert("z-index".into(), next.clone());
                        code.css = desegnos_core::patch_managed_css(
                            &code.css,
                            &id.to_string(),
                            None,
                            &patch,
                        );
                    }
                    s.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
                }
            },
            property_fields::FieldRule::number(Some(-9999.), Some(9999.)),
            window,
            cx,
        );

        body = body.child(top_field).child(bottom_field).child(z_field);
        body
    }
}
