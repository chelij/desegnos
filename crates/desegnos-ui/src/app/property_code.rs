use super::*;

type Commit = Rc<dyn Fn(&mut AppView, &str, &mut Context<AppView>)>;
use gpui_component::input::{Input, InputEvent, InputState};

pub(super) fn editor_language(language: &str) -> &'static str {
    let language = language.trim();
    if language.eq_ignore_ascii_case("css") {
        "css"
    } else if language.eq_ignore_ascii_case("html") {
        "html"
    } else {
        "javascript"
    }
}

impl AppView {
    pub(super) fn code_field(
        &mut self,
        key: &str,
        language: &str,
        source: &str,
        commit: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let language = editor_language(language);
        let key = format!("{key}:{language}");
        let commit: Commit = Rc::new(commit);
        let state = if let Some(existing) = self.property_fields.inputs.get(&key) {
            let state = existing.state.clone();
            let initial = existing.initial.clone();
            let focused = state.read(cx).focus_handle(cx).is_focused(window);
            let current = state.read(cx).value().to_string();
            let replaced = !focused && initial != source && current == initial;
            if replaced {
                state.update(cx, |input, cx| {
                    input.set_value(source.to_owned(), window, cx)
                });
            }
            if let Some(existing) = self.property_fields.inputs.get_mut(&key)
                && (replaced || current == source)
            {
                existing.initial = source.to_owned();
            }
            state
        } else {
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .code_editor(language.to_owned())
                    .default_value(source.to_owned())
            });
            let owned = key.clone();
            cx.subscribe_in(&state, window, move |s, input, event, _, cx| {
                if !matches!(event, InputEvent::Blur) {
                    return;
                }
                let commit = s
                    .property_fields
                    .inputs
                    .get(&owned)
                    .map(|field| field.commit.clone());
                if let Some(commit) = commit {
                    commit(s, input.read(cx).value().as_ref(), cx);
                }
            })
            .detach();
            self.property_fields.inputs.insert(
                key,
                property_fields::PropertyInput {
                    state: state.clone(),
                    initial: source.to_owned(),
                    commit,
                    preview: None,
                    enter_commits: false,
                    wheel_commit: None,
                    rule: None,
                },
            );
            state
        };
        div()
            .w_full()
            .h(px(160.))
            .overflow_hidden()
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(crate::theme::tokens(cx).border)
            .bg(crate::theme::tokens(cx).surface_raised)
            .child(Input::new(&state).appearance(false).h_full().w_full())
    }

    /// Image framing (`object-fit`), 3x3 focal-point grid (`object-position`),
    /// and shape masks (`clip-path`) for Image Properties (DES-132).
    pub(super) fn image_framing_section(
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
        let current_fit = match decls
            .get("object-fit")
            .map(|v| v.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("contain") => "contain",
            Some("fill") => "fill",
            _ => "cover",
        };
        let current_pos = decls
            .get("object-position")
            .map(|v| v.trim().to_owned())
            .unwrap_or_else(|| "50% 50%".into());
        let current_mask = match decls.get("clip-path").map(|v| v.trim()) {
            Some("circle(50% at 50% 50%)") => "circle",
            Some("inset(0 round 16px)") => "rounded",
            Some("inset(0 round 9999px)") => "pill",
            Some("polygon(50% 0%, 100% 50%, 50% 100%, 0% 50%)") => "diamond",
            Some("polygon(25% 0%, 75% 0%, 100% 50%, 75% 100%, 25% 100%, 0% 50%)") => "hexagon",
            _ => "none",
        };

        let fit_choice = self.field_choice(
            "property-image-fit",
            "Fit",
            Some(current_fit),
            &[("cover", "Cover"), ("contain", "Contain"), ("fill", "Fill")],
            {
                let targets = targets.clone();
                move |s, value, cx| {
                    let mut code = s.code_for_layout(page_id, size_id);
                    for id in &targets {
                        let mut patch = BTreeMap::new();
                        patch.insert("object-fit".into(), Some(value.to_owned()));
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
            cx,
        );
        body = body.child(fit_choice);

        let busy = self.properties_busy();
        let t = crate::theme::tokens(cx);
        let mut grid = div()
            .w(px(54.))
            .h(px(54.))
            .p(px(2.))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(t.border)
            .bg(t.surface_raised)
            .flex()
            .flex_col()
            .justify_between();
        for (row_idx, y_pct) in ["0%", "50%", "100%"].iter().enumerate() {
            let mut row = div().w_full().flex().items_center().justify_between();
            for (col_idx, x_pct) in ["0%", "50%", "100%"].iter().enumerate() {
                let pos_value = format!("{x_pct} {y_pct}");
                let active = current_pos == pos_value;
                let cell = div()
                    .id(SharedString::from(format!(
                        "property-image-focal-{row_idx}-{col_idx}"
                    )))
                    .w(px(16.))
                    .h(px(16.))
                    .rounded(px(crate::theme::RADIUS_XS))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |style| style.bg(t.surface_muted))
                    .child(
                        div()
                            .w(px(if active { 6. } else { 4. }))
                            .h(px(if active { 6. } else { 4. }))
                            .rounded_full()
                            .bg(if active { t.accent } else { t.muted }),
                    );
                let cell = if busy {
                    cell
                } else {
                    let targets = targets.clone();
                    cell.on_click(cx.listener(move |s, _, _, cx| {
                        let mut code = s.code_for_layout(page_id, size_id);
                        for id in &targets {
                            let mut patch = BTreeMap::new();
                            patch.insert("object-position".into(), Some(pos_value.clone()));
                            code.css = desegnos_core::patch_managed_css(
                                &code.css,
                                &id.to_string(),
                                None,
                                &patch,
                            );
                        }
                        s.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
                    }))
                };
                row = row.child(cell);
            }
            grid = grid.child(row);
        }
        body = body.child(crate::ui::property_row(
            "Focal point",
            None,
            grid,
            px(124.),
            cx,
        ));

        let mask_select = self.field_select(
            property_fields::LabeledText {
                key: "property-image-mask",
                label: "Mask",
                value: Some(current_mask),
                placeholder: "None",
            },
            &[
                ("none", "None"),
                ("circle", "Circle"),
                ("rounded", "Rounded"),
                ("pill", "Pill"),
                ("diamond", "Diamond"),
                ("hexagon", "Hexagon"),
            ],
            {
                let targets = targets.clone();
                move |s, value, cx| {
                    let clip = match value {
                        "circle" => Some("circle(50% at 50% 50%)".to_owned()),
                        "rounded" => Some("inset(0 round 16px)".to_owned()),
                        "pill" => Some("inset(0 round 9999px)".to_owned()),
                        "diamond" => {
                            Some("polygon(50% 0%, 100% 50%, 50% 100%, 0% 50%)".to_owned())
                        }
                        "hexagon" => Some(
                            "polygon(25% 0%, 75% 0%, 100% 50%, 75% 100%, 25% 100%, 0% 50%)"
                                .to_owned(),
                        ),
                        _ => None,
                    };
                    let mut code = s.code_for_layout(page_id, size_id);
                    for id in &targets {
                        let mut patch = BTreeMap::new();
                        patch.insert("clip-path".into(), clip.clone());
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
        body = body.child(mask_select);
        body
    }

    /// Compact Properties token picker for CSS design tokens (`var(--token-...)`).
    /// Returns `None` when the project defines no tokens in the requested category.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn css_token_picker(
        &mut self,
        key: &str,
        label: &'static str,
        css_property: &'static str,
        tokens: &[desegnos_core::TokenEntry],
        hits: &[Hit],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if tokens.is_empty() {
            return None;
        }
        let first = hits.first()?;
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
        let active_var = decls
            .get(css_property)
            .map(|value| value.trim().to_owned())
            .filter(|value| value.starts_with("var(--token-"))
            .unwrap_or_default();

        let mut items = vec![crate::widgets::ChoiceOption {
            label: "Custom".into(),
            value: String::new(),
        }];
        for entry in tokens {
            let var_expr = format!("var(--token-{})", desegnos_core::token_slug(&entry.name));
            items.push(crate::widgets::ChoiceOption {
                label: format!("{} ({})", entry.name, entry.value.trim()),
                value: var_expr,
            });
        }
        let selected = if items.iter().any(|opt| opt.value == active_var) {
            active_var
        } else {
            String::new()
        };
        let is_bound = !selected.is_empty();
        let busy = self.properties_busy();
        let (state, fresh) = self
            .fields
            .labelled_choice(key, items, &selected, window, cx);
        if fresh {
            cx.subscribe_in(&state, window, move |s, _, event, _, cx| {
                if s.properties_busy() {
                    return;
                }
                if let gpui_component::select::SelectEvent::Confirm(Some(value)) = event {
                    let next_value = if value.is_empty() {
                        None
                    } else {
                        Some(value.to_string())
                    };
                    let mut code = s.code_for_layout(page_id, size_id);
                    for id in &targets {
                        let mut patch = BTreeMap::new();
                        patch.insert(css_property.to_owned(), next_value.clone());
                        code.css = desegnos_core::patch_managed_css(
                            &code.css,
                            &id.to_string(),
                            None,
                            &patch,
                        );
                    }
                    s.execute(Command::SetLayoutCode { page_id, size_id, code }, cx);
                }
            })
            .detach();
        }
        let picker = div()
            .w_full()
            .min_w(px(0.))
            .when(busy, |row| row.opacity(0.4).cursor_default())
            .child(
                crate::ui::props_select(&state, None, cx)
                    .w_full()
                    .disabled(busy),
            );
        let display_label = if is_bound {
            format!("{label} •")
        } else {
            label.to_owned()
        };
        Some(crate::ui::property_row(&display_label, None, picker, px(124.), cx))
    }
}
