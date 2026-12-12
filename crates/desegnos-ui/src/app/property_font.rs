use super::*;
use gpui_component::input::{Input, InputEvent};

pub(super) fn canvas_fonts(fonts: &Value) -> Vec<String> {
    let mut families = fonts
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if families.is_empty() {
        families.push("Archivo".into());
    }
    families.sort_by(|first, second| match (first.as_str(), second.as_str()) {
        ("Archivo", "Archivo") => std::cmp::Ordering::Equal,
        ("Archivo", _) => std::cmp::Ordering::Less,
        (_, "Archivo") => std::cmp::Ordering::Greater,
        _ => first.cmp(second),
    });
    families.dedup();
    families
}

fn generic_family(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "sans-serif"
            | "system-ui"
            | "ui-sans-serif"
            | "ui-rounded"
            | "-apple-system"
            | "blinkmacsystemfont"
            | "serif"
            | "ui-serif"
            | "monospace"
            | "ui-monospace"
            | "cursive"
            | "fantasy"
            | "emoji"
            | "math"
            | "fangsong"
    )
}

pub(super) fn font_installed(fonts: &Value, family: &str) -> bool {
    family.split(',').any(|part| {
        let name = part.trim().trim_matches(['"', '\'']).trim();
        !name.is_empty()
            && (name.eq_ignore_ascii_case("Archivo")
                || generic_family(name)
                || fonts.as_array().is_some_and(|list| {
                    list.iter().any(|item| {
                        item.as_str()
                            .is_some_and(|item| item.eq_ignore_ascii_case(name))
                    })
                }))
    })
}

pub(super) fn field_column() -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(crate::theme::SPACE_3))
}

pub(super) fn field_label(label: &'static str, cx: &App) -> Div {
    let t = crate::theme::tokens(cx);
    div()
        .text_size(px(crate::theme::TEXT_XS))
        .font_weight(crate::theme::WEIGHT_REGULAR)
        .text_color(t.muted)
        .child(label)
}

pub(super) fn field_input(input: Input, height: f32, cx: &App) -> Input {
    let t = crate::theme::tokens(cx);
    input
        .small()
        .h(px(height))
        .w_full()
        .rounded(px(crate::theme::RADIUS_SM))
        .border_color(t.border)
        .bg(t.surface_raised)
        .text_size(px(crate::theme::TEXT_SM))
}

impl AppView {
    pub(super) fn font_field(
        &mut self,
        key: &str,
        value: Option<&str>,
        commit: impl Fn(&mut AppView, Option<String>, &mut Context<AppView>) + 'static,
        preview: impl Fn(&AppView, &str) -> Option<(Project, Option<Uuid>)> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let commit = Rc::new(commit);
        let preview = Rc::new(preview);
        let busy = self.properties_busy();
        let open_key = format!("property:{key}:fonts");
        let search_key = format!("{key}:font-search");
        let commit_draft = {
            let commit = commit.clone();
            move |s: &mut AppView, text: &str, cx: &mut Context<AppView>| {
                let text = text.trim();
                if text.is_empty() {
                    return;
                }
                commit(s, Some(text.to_owned()), cx);
            }
        };
        let state = self.property_state(
            &format!("{key}:font"),
            value.unwrap_or_default(),
            "Font",
            FieldMode::Single,
            true,
            Rc::new(commit_draft),
            None,
            window,
            cx,
        );
        let open = self
            .cache
            .get(&open_key)
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let t = crate::theme::tokens(cx);
        let column = field_column()
            .min_w(px(0.))
            .child(field_label("Font", cx));
        let row = div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_2))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        field_input(Input::new(&state), crate::theme::PROPS_FIELD, cx)
                            .disabled(busy),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{key}-toggle")))
                    .flex_none()
                    .w(px(24.))
                    .h(px(crate::theme::PROPS_FIELD))
                    .min_h(px(crate::theme::PROPS_FIELD))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .cursor_pointer()
                    .hover(move |style| style.bg(t.surface_muted))
                    .child(icon("chevron-down", 12., t.muted))
                    .when(!busy, |toggle| {
                        toggle.on_click(cx.listener({
                            let open_key = open_key.clone();
                            let search_key = search_key.clone();
                            let index_key = format!("{key}:font-index");
                            move |s, _, _window, cx| {
                                let open = s
                                    .cache
                                    .get(&open_key)
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                s.cache.insert(open_key.clone(), json!(!open));
                                if !open {
                                    s.property_fields.inputs.remove(&search_key);
                                    s.cache.insert(format!("{search_key}:autofocus"), json!(true));
                                    s.cache.remove(&index_key);
                                } else if s.cache.remove("property-hover-preview").is_some() {
                                    s.refresh();
                                }
                                cx.notify();
                            }
                        }))
                    }),
            );
        let mut column = column
            .when(busy, |column| column.opacity(0.4).cursor_default())
            .child(
                div()
                    .relative()
                    .w_full()
                    .min_w(px(0.))
                    .child(row),
            );
        if open {
            let fresh_search = !self.property_fields.inputs.contains_key(&search_key);
            let search = self.property_state(
                &search_key,
                "",
                "Search fonts",
                FieldMode::Single,
                false,
                Rc::new(|_: &mut AppView, _: &str, _: &mut Context<AppView>| {}),
                None,
                window,
                cx,
            );
            if fresh_search {
                cx.subscribe_in(&search, window, move |_, _, event, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })
                .detach();
            }
            let autofocus_key = format!("{search_key}:autofocus");
            if self.cache.remove(&autofocus_key).is_some() {
                search.update(cx, |input, cx| input.focus(window, cx));
            }
            let query = self
                .property_fields
                .inputs
                .get(&search_key)
                .map(|field| field.state.read(cx).value().to_string())
                .unwrap_or_default();
            let query = query.trim().to_ascii_lowercase();
            let mut project_fonts: Vec<String> = Vec::new();
            fn collect_fonts(elements: &[desegnos_core::Element], out: &mut Vec<String>) {
                for el in elements {
                    let family = el
                        .style
                        .text_style
                        .font_family
                        .split(',')
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .trim_matches(['"', '\''])
                        .to_owned();
                    if !family.is_empty() && !out.iter().any(|f| f.eq_ignore_ascii_case(&family)) {
                        out.push(family);
                    }
                    collect_fonts(&el.children, out);
                }
            }
            for page in &self.session.project().pages {
                for layout in &page.sizes {
                    collect_fonts(&layout.elements, &mut project_fonts);
                }
            }
            let mut fonts =
                canvas_fonts(self.cache.get("list_canvas_fonts").unwrap_or(&Value::Null));
            fonts.sort_by(|a, b| {
                let a_used = project_fonts.iter().any(|f| f.eq_ignore_ascii_case(a));
                let b_used = project_fonts.iter().any(|f| f.eq_ignore_ascii_case(b));
                b_used.cmp(&a_used).then_with(|| match (a.as_str(), b.as_str()) {
                    ("Archivo", "Archivo") => std::cmp::Ordering::Equal,
                    ("Archivo", _) => std::cmp::Ordering::Less,
                    (_, "Archivo") => std::cmp::Ordering::Greater,
                    _ => a.cmp(b),
                })
            });
            if !query.is_empty() {
                fonts.retain(|family| family.to_ascii_lowercase().contains(&query));
            }
            let active_family = value.unwrap_or_default().trim();
            let index_key = format!("{key}:font-index");
            let selected_idx = self
                .cache
                .get(&index_key)
                .and_then(Value::as_u64)
                .map(|i| (i as usize).min(fonts.len().saturating_sub(1)));
            let mut list = div()
                .id(SharedString::from(format!("{key}-fonts")))
                .w_full()
                .max_h(px(240.))
                .overflow_y_scroll()
                .flex()
                .flex_col();
            let empty = fonts.is_empty();
            for (idx, font) in fonts.iter().enumerate() {
                let name = font.clone();
                let is_active = selected_idx
                    .map(|i| i == idx)
                    .unwrap_or_else(|| name.eq_ignore_ascii_case(active_family));
                let commit = commit.clone();
                let preview = preview.clone();
                let state = state.clone();
                let open_key = open_key.clone();
                let hover_token = format!("{key}:font:{name}");
                let row = div()
                    .id(SharedString::from(format!("{key}-font-{name}")))
                    .w_full()
                    .px(px(crate::theme::SPACE_3))
                    .py(px(5.))
                    .rounded(px(crate::theme::RADIUS_XS))
                    .text_size(px(crate::theme::TEXT_SM))
                    .font_family(name.clone())
                    .text_color(if is_active { t.accent } else { t.text })
                    .when(is_active, |row| {
                        row.bg(t.surface_muted)
                            .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                    })
                    .cursor_pointer()
                    .hover(move |style| style.bg(t.surface_muted))
                    .child(name.clone());
                list = list.child(if busy {
                    row
                } else {
                    let preview_name = name.clone();
                    row.on_hover(cx.listener(move |s, hovered: &bool, _, cx| {
                        if *hovered {
                            s.cache
                                .insert("property-hover-preview".into(), json!(hover_token));
                            if let Some((project, page)) = preview(s, &preview_name) {
                                s.show_preview(project, page);
                                cx.notify();
                            }
                        } else if s.cache.get("property-hover-preview") == Some(&json!(hover_token))
                        {
                            s.cache.remove("property-hover-preview");
                            s.refresh();
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.cache.remove("property-hover-preview");
                        state.update(cx, |input, cx| input.set_value(name.clone(), window, cx));
                        s.cache.insert(open_key.clone(), json!(false));
                        commit(s, Some(name.clone()), cx);
                        cx.notify();
                    }))
                });
            }
            if empty {
                list = list.child(
                    div()
                        .px(px(crate::theme::SPACE_3))
                        .py(px(6.))
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.muted)
                        .child("No matching fonts"),
                );
            }
            let nav_fonts = fonts;
            let nav_commit = commit.clone();
            let nav_preview = preview.clone();
            let nav_state = state.clone();
            let nav_open_key = open_key.clone();
            let nav_index_key = index_key.clone();
            let popover = div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_1))
                .p(px(crate::theme::SPACE_1))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(t.border)
                .bg(t.surface_raised)
                .shadow(t.shadow_2())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(move |s, e: &KeyDownEvent, window, cx| {
                    let key_name = e.keystroke.key.as_str();
                    match key_name {
                        "down" | "up" if !nav_fonts.is_empty() => {
                            let len = nav_fonts.len();
                            let current = s
                                .cache
                                .get(&nav_index_key)
                                .and_then(Value::as_u64)
                                .map(|i| i as usize);
                            let next = match (current, key_name) {
                                (None, "down") => 0,
                                (None, _) => len - 1,
                                (Some(i), "down") => (i + 1) % len,
                                (Some(i), _) => (i + len - 1) % len,
                            };
                            s.cache.insert(nav_index_key.clone(), json!(next));
                            let family = &nav_fonts[next];
                            s.cache.insert(
                                "property-hover-preview".into(),
                                json!(format!("kbd-font:{family}")),
                            );
                            if let Some((project, page)) = nav_preview(s, family) {
                                s.show_preview(project, page);
                            }
                            cx.stop_propagation();
                            cx.notify();
                        }
                        "enter" if !nav_fonts.is_empty() => {
                            let idx = s
                                .cache
                                .get(&nav_index_key)
                                .and_then(Value::as_u64)
                                .map(|i| (i as usize).min(nav_fonts.len() - 1))
                                .unwrap_or(0);
                            let family = nav_fonts[idx].clone();
                            s.cache.remove("property-hover-preview");
                            s.cache.remove(&nav_index_key);
                            s.cache.insert(nav_open_key.clone(), json!(false));
                            nav_state.update(cx, |input, cx| {
                                input.set_value(family.clone(), window, cx)
                            });
                            nav_commit(s, Some(family), cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                        "escape" => {
                            s.cache.insert(nav_open_key.clone(), json!(false));
                            s.cache.remove(&nav_index_key);
                            if s.cache.remove("property-hover-preview").is_some() {
                                s.refresh();
                            }
                            window.focus(&s.focus);
                            cx.stop_propagation();
                            cx.notify();
                        }
                        _ => {}
                    }
                }))
                .child(
                    field_input(Input::new(&search), crate::theme::PROPS_FIELD, cx)
                        .disabled(busy),
                )
                .child(list);
            column = column.child(deferred(
                anchored()
                    .anchor(Corner::TopLeft)
                    .position_mode(AnchoredPositionMode::Local)
                    .position(point(px(0.), px(crate::theme::PROPS_FIELD + 4.)))
                    .child(popover),
            ));
        }
        column
    }

    pub(super) fn font_notice(&self, family: &str, cx: &Context<Self>) -> Option<Div> {
        if family.trim().is_empty() {
            return None;
        }
        let fonts = self.cache.get("list_canvas_fonts")?;
        if font_installed(fonts, family.trim()) {
            return None;
        }
        Some(
            div()
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(crate::theme::tokens(cx).muted)
                .child("Not installed — using Archivo"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{canvas_fonts, font_installed};
    use serde_json::json;

    #[test]
    fn fonts_list_the_bundled_face_first() {
        assert_eq!(canvas_fonts(&json!([])), vec!["Archivo".to_string()]);
        assert_eq!(
            canvas_fonts(&json!(["Zilla Slab", "  ", "Archivo", "Alegreya"])),
            vec![
                "Archivo".to_string(),
                "Alegreya".to_string(),
                "Zilla Slab".to_string()
            ]
        );
    }

    #[test]
    fn generic_and_installed_families_need_no_fallback_notice() {
        let fonts = json!(["Archivo", "Liberation Sans"]);
        assert!(font_installed(&fonts, "system-ui"));
        assert!(font_installed(&fonts, "sans-serif"));
        assert!(font_installed(&fonts, "Liberation Sans"));
        assert!(font_installed(&fonts, "\"Liberation Sans\", sans-serif"));
        assert!(!font_installed(&fonts, "Missing Face"));
        assert!(!font_installed(&fonts, ""));
    }
}
