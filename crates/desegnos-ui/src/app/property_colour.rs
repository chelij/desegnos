use super::*;
use super::property_fields::FieldRule;
use gpui_component::{
    Colorize as _,
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    input::Input,
};

pub(super) fn colour_hex(value: &str) -> Option<String> {
    let text = value.trim();
    let digits = text.strip_prefix('#')?.to_ascii_lowercase();
    let digits = match digits.len() {
        3 | 4 => digits.chars().flat_map(|c| [c, c]).collect::<String>(),
        _ => digits,
    };
    if digits.len() != 6 && digits.len() != 8 {
        return None;
    }
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Hsla::parse_hex(&digits)
        .ok()
        .map(|colour| colour.to_hex().to_ascii_lowercase())
}

fn colour_hsla(value: &str) -> Option<Hsla> {
    colour_hex(value).and_then(|hex| Hsla::parse_hex(&hex).ok())
}

impl AppView {
    fn remembered(&self, kind: &str) -> Vec<Hsla> {
        let mut seen: Vec<String> = Vec::new();
        let mut out: Vec<Hsla> = Vec::new();
        let mut push_hex = |raw: &str| {
            if out.len() >= 16 {
                return;
            }
            if let Some(hex) = colour_hex(raw)
                && !seen.iter().any(|existing| existing == &hex)
                && let Ok(hsla) = Hsla::parse_hex(&hex)
            {
                seen.push(hex);
                out.push(hsla);
            }
        };
        if let Some(list) = self
            .cache
            .get("property-colours")
            .and_then(|value| value.get(kind))
            .and_then(Value::as_array)
        {
            for item in list.iter().filter_map(Value::as_str) {
                push_hex(item);
            }
        }
        fn collect_element_colours(elements: &[desegnos_core::Element], out: &mut Vec<String>) {
            for el in elements {
                if let Some(fill) = el.style.fill.as_deref() {
                    out.push(fill.to_owned());
                }
                if let Some(stroke) = el.style.stroke.color.as_deref() {
                    out.push(stroke.to_owned());
                }
                if !el.style.text_style.color.is_empty() {
                    out.push(el.style.text_style.color.clone());
                }
                collect_element_colours(&el.children, out);
            }
        }
        let mut project_colours = Vec::new();
        for page in &self.session.project().pages {
            project_colours.push(page.background.clone());
            for layout in &page.sizes {
                collect_element_colours(&layout.elements, &mut project_colours);
            }
        }
        for raw in project_colours {
            push_hex(&raw);
        }
        out
    }

    pub(super) fn remember_colour(&mut self, kind: &str, value: &str) {
        let mut colours = self
            .cache
            .get("property-colours")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let mut list = colours
            .get(kind)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        list.retain(|item| item.as_str() != Some(value));
        list.insert(0, json!(value));
        list.truncate(8);
        colours[kind] = json!(list);
        self.cache.insert("property-colours".into(), colours);
    }

    pub(super) fn remember_picked(&mut self, kind: &str, value: Option<&str>) {
        self.cache.insert(format!("picked-{kind}"), json!(value));
    }

    pub(super) fn picked(&self, kind: &str) -> Option<Option<String>> {
        self.cache
            .get(&format!("picked-{kind}"))
            .map(|value| value.as_str().map(str::to_owned))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn colour_field(
        &mut self,
        key: &str,
        label: &str,
        value: Option<&str>,
        mixed: bool,
        fallback: &str,
        optional: bool,
        kind: &'static str,
        commit: impl Fn(&mut AppView, Option<String>, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let commit = Rc::new(commit);
        let busy = self.properties_busy();
        let remembered = self.remembered(kind);
        let empty = value.map(str::trim).filter(|text| !text.is_empty()).is_none();
        let mut desired = colour_hsla(value.unwrap_or_default())
            .or_else(|| colour_hsla(fallback))
            .unwrap_or_else(|| rgb(0xffffff).into());
        if empty {
            desired.a = 0.;
        }
        let picker = match self.property_fields.pickers.get(key).cloned() {
            Some(state) => state,
            None => {
                let shown = colour_hsla(value.unwrap_or_default());
                let state = cx.new(|cx| {
                    let state = ColorPickerState::new(window, cx);
                    match shown {
                        Some(colour) => state.default_value(colour),
                        None => state,
                    }
                });
                let chosen = commit.clone();
                cx.subscribe(&state, move |s, _, event: &ColorPickerEvent, cx| {
                    if s.properties_busy() {
                        return;
                    }
                    if let ColorPickerEvent::Change(Some(colour)) = event {
                        let hex = colour.to_hex().to_ascii_lowercase();
                        s.remember_colour(kind, &hex);
                        chosen(s, Some(hex), cx);
                    }
                })
                .detach();
                self.property_fields
                    .pickers
                    .insert(key.to_owned(), state.clone());
                state
            }
        };
        let current = picker
            .read(cx)
            .value()
            .map(|colour| colour.to_hex().to_ascii_lowercase());
        if current != Some(desired.to_hex().to_ascii_lowercase()) {
            picker.update(cx, |state, cx| state.set_value(desired, window, cx));
        }
        let hex_commit = {
            let commit = commit.clone();
            move |s: &mut AppView, text: &str, cx: &mut Context<AppView>| {
                let text = text.trim();
                if text.is_empty() {
                    if optional {
                        commit(s, None, cx);
                    }
                    return;
                }
                let Some(hex) = colour_hex(text) else {
                    return;
                };
                s.remember_colour(kind, &hex);
                commit(s, Some(hex), cx);
            }
        };
        let hex_key = format!("{key}:hex");
        let hex = self.property_state(
            &hex_key,
            value.unwrap_or_default(),
            if mixed { "Mixed" } else { "None" },
            FieldMode::Single,
            true,
            Rc::new(hex_commit),
            Some(FieldRule::new(
                move |text| {
                    let text = text.trim();
                    (text.is_empty() && optional) || colour_hex(text).is_some()
                },
                if optional {
                    "Enter a hex colour, such as #ff8800, or leave empty."
                } else {
                    "Enter a hex colour, such as #ff8800."
                },
            )),
            window,
            cx,
        );
        let hint = self.constraint_hint(&hex_key, cx);
        let t = crate::theme::tokens(cx);
        let mut swatch = div()
            .id(SharedString::from(format!("{key}-swatch")))
            .tooltip(crate::ui::tip(label.to_owned()))
            .relative()
            .flex_none()
            .w(px(crate::theme::PROPS_FIELD))
            .h(px(crate::theme::PROPS_FIELD))
            .overflow_hidden()
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .flex()
            .items_center()
            .justify_center();
        if empty {
            swatch = swatch.child(
                div()
                    .absolute()
                    .top(px(0.))
                    .left(px(0.))
                    .w(px(crate::theme::PROPS_FIELD))
                    .h(px(crate::theme::PROPS_FIELD))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("line", crate::theme::PROPS_FIELD, t.danger)),
            );
        }
        let swatch = swatch.child(
            ColorPicker::new(&picker)
                .small()
                .featured_colors(remembered),
        );
        let eyedropper_active = self
            .eyedropper
            .as_ref()
            .is_some_and(|d| d.key == key);
        let eyedropper_commit = commit.clone();
        let eyedropper_key = key.to_owned();
        let eyedropper_btn = div()
            .id(SharedString::from(format!("{key}-eyedropper")))
            .tooltip(crate::ui::tip(format!("Pick {} from the canvas", label.to_ascii_lowercase())))
            .flex_none()
            .w(px(crate::theme::PROPS_FIELD))
            .h(px(crate::theme::PROPS_FIELD))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(if eyedropper_active { t.accent } else { t.border })
            .bg(if eyedropper_active {
                t.surface_muted
            } else {
                t.surface_raised
            })
            .cursor_pointer()
            .hover(move |style| style.bg(t.surface_muted))
            .child(icon(
                "eyedropper",
                13.,
                if eyedropper_active { t.accent } else { t.muted },
            ))
            .when(!busy, |btn| {
                btn.on_click(cx.listener(move |s, _, _, cx| {
                    if s.eyedropper.as_ref().is_some_and(|d| d.key == eyedropper_key) {
                        s.eyedropper = None;
                    } else {
                        s.eyedropper = Some(super::EyedropperState {
                            key: eyedropper_key.clone(),
                            kind,
                            commit: eyedropper_commit.clone(),
                            cursor: None,
                            hex: None,
                        });
                    }
                    cx.notify();
                }))
            });
        div()
            .relative()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_2))
            .w_full()
            .min_w(px(0.))
            .when(busy, |row| row.opacity(0.4).cursor_default())
            .child(swatch)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(crate::theme::PROPS_FIELD))
                    .flex()
                    .items_center()
                    .px(px(crate::theme::SPACE_2))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .child(
                        Input::new(&hex)
                            .small()
                            .appearance(false)
                            .w_full()
                            .text_size(px(crate::theme::TEXT_SM))
                            .disabled(busy),
                    ),
            )
            .child(eyedropper_btn)
            .children(hint)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn style_picker(
        &mut self,
        key: &str,
        _label: &str,
        text: bool,
        reference: &'static str,
        value: Option<Uuid>,
        targets: &[Hit],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let styles = &self.session.project().styles;
        let mut items = vec![crate::widgets::ChoiceOption {
            label: "Custom".into(),
            value: String::new(),
        }];
        if text {
            items.extend(
                styles
                    .text
                    .iter()
                    .map(|style| crate::widgets::ChoiceOption {
                        label: style.name.clone(),
                        value: style.id.to_string(),
                    }),
            );
        } else {
            items.extend(
                styles
                    .colours
                    .iter()
                    .map(|style| crate::widgets::ChoiceOption {
                        label: style.name.clone(),
                        value: style.id.to_string(),
                    }),
            );
        }
        items.push(crate::widgets::ChoiceOption {
            label: "Create style from this".into(),
            value: "__create".into(),
        });
        let selected = value.map(|id| id.to_string()).unwrap_or_default();
        let busy = self.properties_busy();
        let (state, fresh) = self
            .fields
            .labelled_choice(key, items, &selected, window, cx);
        if fresh {
            let targets = targets.to_vec();
            cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                if s.properties_busy() {
                    return;
                }
                if let gpui_component::select::SelectEvent::Confirm(Some(value)) = event {
                    if value == "__create" {
                        if let Some(hit) = targets.first() {
                            s.create_style_from(hit, reference, cx);
                        }
                        return;
                    }
                    let id = Uuid::parse_str(value).ok();
                    s.set_style_reference(&targets, reference, id, cx);
                }
            })
            .detach();
        }
        div()
            .flex_none()
            .w(px(100.))
            .when(busy, |row| row.opacity(0.4).cursor_default())
            .child(
                crate::ui::props_select(&state, Some(px(100.)), cx)
                    .disabled(busy),
            )
    }

    fn create_style_from(&mut self, hit: &Hit, reference: &'static str, cx: &mut Context<AppView>) {
        let project = self.session.project();
        if reference == "text" {
            let style = hit.element.style.text_style.clone();
            let style = desegnos_core::TextStyle {
                id: Uuid::new_v4(),
                name: format!("Text {}", project.styles.text.len() + 1),
                font_family: style.font_family,
                size: style.size,
                weight: style.weight,
                line_height: style.line_height,
                letter_spacing: style.letter_spacing,
                italic: style.italic,
            };
            let id = style.id;
            self.execute(desegnos_core::Command::AddTextStyle { style }, cx);
            self.set_style_reference(std::slice::from_ref(hit), reference, Some(id), cx);
            return;
        }
        let style = &hit.element.style;
        let value = match reference {
            "fill" => style.fill.clone(),
            "stroke" => style.stroke.color.clone(),
            _ => Some(style.text_style.color.clone()),
        };
        let Some(value) = value else {
            return;
        };
        let style = desegnos_core::ColourStyle {
            id: Uuid::new_v4(),
            name: format!("Colour {}", project.styles.colours.len() + 1),
            value,
        };
        let id = style.id;
        self.execute(desegnos_core::Command::AddColourStyle { style }, cx);
        self.set_style_reference(std::slice::from_ref(hit), reference, Some(id), cx);
    }
}

#[cfg(test)]
mod tests {
    use super::colour_hex;

    #[test]
    fn colour_hex_expands_short_forms_and_keeps_alpha() {
        assert_eq!(colour_hex("#FF8800").as_deref(), Some("#ff8800"));
        assert_eq!(colour_hex("  #f80 ").as_deref(), Some("#ff8800"));
        assert_eq!(colour_hex("#ff880080").as_deref(), Some("#ff880080"));
        assert_eq!(colour_hex("ff8800"), None);
        assert_eq!(colour_hex("rebeccapurple"), None);
        assert_eq!(colour_hex("#12345"), None);
        assert_eq!(colour_hex(""), None);
    }
}
