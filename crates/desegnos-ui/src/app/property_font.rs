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
            window,
            cx,
        );
        let open = self
            .cache
            .get(&open_key)
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let toggle_state = state.clone();
        let mut column = div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(chrome_color(0x666666, cx))
                    .child("Font"),
            );
        let row = div()
            .w_full()
            .min_w(px(0.))
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(Input::new(&state).small().w_full()),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{key}-toggle")))
                    .flex_none()
                    .w(px(24.))
                    .h(px(26.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(chrome_color(0x666666, cx))
                    .hover(|style| style.bg(chrome_color(0xe6e6e6, cx)))
                    .child(if open { "▾" } else { "▸" })
                    .on_click(cx.listener({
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
                    })),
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
            column = column
                .child(row)
                .child(Input::new(&search).small().w_full());
            let mut list = div()
                .id(SharedString::from(format!("{key}-fonts")))
                .w_full()
                .max_h(px(220.))
                .overflow_y_scroll()
                .rounded_sm()
                .border_1()
                .border_color(chrome_color(0xd4d4d4, cx))
                .bg(chrome_color(0xffffff, cx))
                .p_1()
                .flex()
                .flex_col();
            let empty = fonts.is_empty();
            for font in fonts {
                let name = font.clone();
                let commit = commit.clone();
                let state = state.clone();
                let open_key = open_key.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("{key}-font-{name}")))
                        .w_full()
                        .px_2()
                        .py_1()
                        .rounded_xs()
                        .text_xs()
                        .cursor_pointer()
                        .hover(|style| style.bg(chrome_color(0xe6e6e6, cx)))
                        .child(name.clone())
                        .on_click(cx.listener(move |s, _, window, cx| {
                            state.update(cx, |input, cx| input.set_value(name.clone(), window, cx));
                            s.cache.insert(open_key.clone(), json!(false));
                            commit(s, Some(name.clone()), cx);
                            cx.notify();
                        })),
                );
            }
            if empty {
                list = list.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(chrome_color(0x666666, cx))
                        .child("No matching fonts"),
                );
            }
            column = column.child(list);
            return column;
        }
        column.child(row)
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
                .text_xs()
                .text_color(chrome_color(0x666666, cx))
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
