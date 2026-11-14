//! Searchable font-family field: free text, the installed families and the fallback notice.
use super::*;
use gpui_component::input::{Input, InputEvent};

/// Family names the editor offers: the bundled face first, then installed families.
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

/// CSS generic families resolve to an installed face, so they never read as missing.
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

/// A family list resolves when any part is the bundled face, a generic family or installed.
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

impl AppView {
    pub(super) fn font_field(
        &mut self,
        key: &str,
        value: Option<&str>,
        commit: impl Fn(&mut AppView, Option<String>, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let commit = Rc::new(commit);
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
        let toggle_state = state.clone();
        let t = crate::theme::tokens(cx);
        let column = div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .child(
                div()
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(crate::theme::WEIGHT_REGULAR)
                    .text_color(t.muted)
                    .child("Font"),
            );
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
                        Input::new(&state)
                            .small()
                            .h(px(crate::theme::PROPS_FIELD))
                            .w_full()
                            .rounded(px(crate::theme::RADIUS_SM))
                            .border_color(t.border)
                            .bg(t.surface_raised)
                            .text_size(px(crate::theme::TEXT_SM))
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
                            move |s, _, window, cx| {
                                let open = s
                                    .cache
                                    .get(&open_key)
                                    .and_then(Value::as_bool)
                                    .unwrap_or(false);
                                s.cache.insert(open_key.clone(), json!(!open));
                                if !open {
                                    s.property_fields.inputs.remove(&search_key);
                                }
                                toggle_state.update(cx, |input, cx| input.focus(window, cx));
                                cx.notify();
                            }
                        }))
                    }),
            );
        let field = div()
            .relative()
            .w_full()
            .min_w(px(0.))
            .child(row);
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
            let query = self
                .property_fields
                .inputs
                .get(&search_key)
                .map(|field| field.state.read(cx).value().to_string())
                .unwrap_or_default();
            let query = query.trim().to_ascii_lowercase();
            let mut fonts =
                canvas_fonts(self.cache.get("list_canvas_fonts").unwrap_or(&Value::Null));
            if !query.is_empty() {
                fonts.retain(|family| family.to_ascii_lowercase().contains(&query));
            }
            let mut list = div()
                .id(SharedString::from(format!("{key}-fonts")))
                .w_full()
                .max_h(px(220.))
                .overflow_y_scroll()
                .flex()
                .flex_col();
            let empty = fonts.is_empty();
            for font in fonts {
                let name = font.clone();
                let commit = commit.clone();
                let state = state.clone();
                let open_key = open_key.clone();
                let row = div()
                    .id(SharedString::from(format!("{key}-font-{name}")))
                    .w_full()
                    .px(px(crate::theme::SPACE_3))
                    .py(px(5.))
                    .rounded(px(crate::theme::RADIUS_XS))
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(t.text)
                    .cursor_pointer()
                    .hover(move |style| style.bg(t.surface_muted))
                    .child(name.clone());
                list = list.child(if busy {
                    row
                } else {
                    row.on_click(cx.listener(move |s, _, window, cx| {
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
                .child(
                    Input::new(&search)
                        .small()
                        .h(px(crate::theme::PROPS_FIELD))
                        .w_full()
                        .rounded(px(crate::theme::RADIUS_SM))
                        .border_color(t.border)
                        .bg(t.surface_raised)
                        .text_size(px(crate::theme::TEXT_SM))
                        .disabled(busy),
                )
                .child(list);
            return column
                .when(busy, |column| column.opacity(0.4).cursor_default())
                .child(field)
                .child(deferred(
                    anchored()
                        .anchor(Corner::TopLeft)
                        .position_mode(AnchoredPositionMode::Local)
                        .position(point(px(0.), px(crate::theme::PROPS_FIELD + 4.)))
                        .child(popover),
                ));
        }
        column
            .when(busy, |column| column.opacity(0.4).cursor_default())
            .child(field)
    }

    /// A family the project names but this machine cannot draw reads in Archivo instead.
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
