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

/// Identify a whole-property direct project-token reference. Function
/// spelling is not significant in CSS, but the token identifier is.
fn canonical_design_token(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if !raw.get(..4)?.eq_ignore_ascii_case("var(") { return None; }
    let inner = raw.get(4..)?.strip_suffix(')')?;
    // Reject compound values such as var(--token-shadow), var(--other).
    // Preserve nested fallback functions, but only bind a single outer var().
    let mut depth = 0u32;
    for ch in inner.chars() {
        if ch == '(' { depth = depth.checked_add(1)?; }
        if ch == ')' { depth = depth.checked_sub(1)?; }
    }
    if depth != 0 { return None; }
    let name = inner.split(',').next()?.trim();
    if !name.starts_with("--token-") || name.len() == "--token-".len()
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
        return None;
    }
    Some(format!("var({name})"))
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
        let busy = self.properties_busy();
        let locked = self.properties_ownership_locked();
        let commit: Commit = Rc::new(commit);
        let state = if let Some(existing) = self.fields.inputs.get(&key) {
            let state = existing.state.clone();
            let initial = existing.initial.clone();
            let focused = state.read(cx).focus_handle(cx).is_focused(window);
            let current = state.read(cx).value().to_string();
            // When locked/busy, revert any stale dirty draft immediately; otherwise
            // adopt authoritative source updates when unfocused and pristine.
            let should_sync = (busy && current != source)
                || (!focused && initial != source && current == initial);
            if should_sync {
                state.update(cx, |input, cx| {
                    input.set_value(source.to_owned(), window, cx)
                });
            }
            if let Some(existing) = self.fields.inputs.get_mut(&key) {
                existing.commit = commit;
                if should_sync || current == source {
                    existing.initial = source.to_owned();
                }
            }
            state
        } else {
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .code_editor(language.to_owned())
                    .default_value(source.to_owned())
            });
            let owned = key.clone();
            cx.subscribe_in(&state, window, move |s, input, event, window, cx| {
                if !matches!(event, InputEvent::Blur) {
                    return;
                }
                let text = input.read(cx).value().to_string();
                let Some((initial, commit)) = s
                    .fields
                    .inputs
                    .get(&owned)
                    .map(|field| (field.initial.clone(), field.commit.clone()))
                else {
                    return;
                };
                if text == initial {
                    return;
                }
                if s.properties_busy() || s.selection_has_locked() {
                    input.update(cx, |state, cx| {
                        state.set_value(initial.clone(), window, cx)
                    });
                    cx.notify();
                    return;
                }
                if let Some(field) = s.fields.inputs.get_mut(&owned) {
                    field.initial = text.clone();
                }
                commit(s, &text, cx);
            })
            .detach();
            self.fields.inputs.insert(
                key,
                property_fields::PropertyInput {
                    state: state.clone(),
                    initial: source.to_owned(),
                    commit,
                    preview: None,
                    enter_commits: false,
                    wheel_commit: None,
                    rule: None,
                    locked: self.properties_ownership_locked(),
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
            .when(locked, |box_| box_.opacity(0.6))
            .child(
                Input::new(&state)
                    .appearance(false)
                    .disabled(locked)
                    .h_full()
                    .w_full(),
            )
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
        let fit_for = |hit: &Hit| -> &'static str {
            let decls = self.read_hit_managed_css(hit);
            match decls
                .get("object-fit")
                .map(|v| v.trim().to_ascii_lowercase())
                .as_deref()
            {
                Some("contain") => "contain",
                Some("fill") => "fill",
                _ => "cover",
            }
        };
        let pos_for = |hit: &Hit| -> String {
            self.read_hit_managed_css(hit)
                .get("object-position")
                .map(|v| v.trim().to_owned())
                .unwrap_or_else(|| "50% 50%".into())
        };
        let mask_for = |hit: &Hit| -> &'static str {
            let decls = self.read_hit_managed_css(hit);
            match decls.get("clip-path").map(|v| v.trim()) {
                Some("circle(50% at 50% 50%)") => "circle",
                Some("inset(0 round 16px)") => "rounded",
                Some("inset(0 round 9999px)") => "pill",
                Some("polygon(50% 0%, 100% 50%, 50% 100%, 0% 50%)") => "diamond",
                Some("polygon(25% 0%, 75% 0%, 100% 50%, 75% 100%, 25% 100%, 0% 50%)") => "hexagon",
                _ => "none",
            }
        };
        let first_fit = fit_for(first);
        let current_fit = hits.iter().all(|h| fit_for(h) == first_fit).then_some(first_fit);
        let first_pos = pos_for(first);
        let current_pos = hits.iter().all(|h| pos_for(h) == first_pos).then_some(first_pos);
        let first_mask = mask_for(first);
        let current_mask = hits.iter().all(|h| mask_for(h) == first_mask).then_some(first_mask);
        let targets = hits.to_vec();

        let fit_choice = self.field_choice(
            "property-image-fit",
            "Fit",
            current_fit,
            &[("cover", "Cover"), ("contain", "Contain"), ("fill", "Fill")],
            {
                let targets = targets.clone();
                move |s, value, cx| {
                    let val = value.to_owned();
                    s.patch_managed_css_per_target(&targets, cx, move |_, _, _| {
                        let mut patch = BTreeMap::new();
                        patch.insert("object-fit".into(), Some(val.clone()));
                        patch
                    });
                }
            },
            cx,
        );
        body = body.child(fit_choice);

        let busy = self.properties_busy();
        let locked = self.properties_ownership_locked();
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
            .justify_between()
            .when(locked, |d| d.opacity(0.4));
        for (row_idx, (y_pct, y_name)) in [("0%", "Top"), ("50%", "Center"), ("100%", "Bottom")]
            .iter()
            .enumerate()
        {
            let mut row = div().w_full().flex().items_center().justify_between();
            for (col_idx, (x_pct, x_name)) in [("0%", "left"), ("50%", "center"), ("100%", "right")]
                .iter()
                .enumerate()
            {
                let pos_value = format!("{x_pct} {y_pct}");
                let tip_label = if *y_name == "Center" && *x_name == "center" {
                    "Center".to_owned()
                } else {
                    format!("{y_name} {x_name}")
                };
                let active = current_pos.as_deref() == Some(pos_value.as_str());
                let cell = div()
                    .id(SharedString::from(format!(
                        "property-image-focal-{row_idx}-{col_idx}"
                    )))
                    .w(px(16.))
                    .h(px(16.))
                    .rounded(px(crate::theme::RADIUS_XS))
                    .border_1()
                    .border_color(rgba(0x00000000))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(crate::ui::tip(tip_label))
                    .child(
                        div()
                            .w(px(if active { 6. } else { 4. }))
                            .h(px(if active { 6. } else { 4. }))
                            .rounded_full()
                            .bg(if active { t.accent } else { t.muted }),
                    );
                let cell = if busy {
                    cell.cursor_default()
                } else {
                    let targets = targets.clone();
                    cell.cursor_pointer()
                        .focusable()
                        .tab_stop(true)
                        .focus(move |style| style.border_color(t.accent))
                        .hover(move |style| style.bg(t.surface_muted))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let val = pos_value.clone();
                            s.patch_managed_css_per_target(&targets, cx, move |_, _, _| {
                                let mut patch = BTreeMap::new();
                                patch.insert("object-position".into(), Some(val.clone()));
                                patch
                            });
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
                value: current_mask,
                placeholder: if current_mask.is_none() { "Mixed" } else { "None" },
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
                    s.patch_managed_css_per_target(&targets, cx, move |_, _, _| {
                        let mut patch = BTreeMap::new();
                        patch.insert("clip-path".into(), clip.clone());
                        patch
                    });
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
        let targets: Vec<_> = hits.iter().map(|hit| (hit.page,hit.element.id,hit.size)).collect();
        let owner = self.request_owner_id();
        let active_var = self.active_css_design_token(first, css_property)
            .filter(|first| hits.iter().all(|hit| self.active_css_design_token(hit,css_property).as_ref() == Some(first)))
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
        let locked = self.properties_ownership_locked();
        let (state, fresh) = self
            .fields
            .labelled_choice(key, items, &selected, window, cx);
        let choice_key = key.to_owned();
        self.fields.select_commits.insert(
            key.to_owned(),
            Rc::new(move |s, value, _, cx| {
                let hits = s.selection();
                let live_targets: Vec<_> =
                    hits.iter().map(|hit| (hit.page, hit.element.id, hit.size)).collect();
                if s.properties_busy() || s.request_owner_id() != owner || live_targets != targets {
                    return;
                }
                if !value.is_empty() {
                    let expr = value.to_owned();
                    if hits.iter().all(|hit| {
                        s.active_css_design_token(hit, css_property).as_deref()
                            == Some(expr.as_str())
                    }) {
                        return;
                    }
                    s.patch_authored_css_property_per_target(
                        &hits,
                        css_property,
                        |_, _| expr.clone(),
                        cx,
                    );
                    s.fields.reset(&choice_key);
                    return;
                }
                // Custom detaches only the token-bound instances, retaining
                // their effective value and the shared author rule/token.
                let bound: Vec<_> = hits
                    .into_iter()
                    .filter(|hit| s.active_css_design_token(hit, css_property).is_some())
                    .collect();
                let values: BTreeMap<_, _> = bound
                    .iter()
                    .filter_map(|hit| {
                        let literal = s.resolved_css_design_value(hit, css_property)?;
                        Some(((hit.page, hit.element.id, hit.size), literal))
                    })
                    .collect();
                if values.len() != bound.len() {
                    s.fields.reset(&choice_key);
                    s.set_notice(
                        "This token cannot be detached safely. Edit its CSS value.",
                        true,
                        cx,
                    );
                    return;
                }
                if !bound.is_empty() {
                    s.patch_authored_css_property_per_target(
                        &bound,
                        css_property,
                        |_, hit| {
                            values
                                .get(&(hit.page, hit.element.id, hit.size))
                                .expect("checked token")
                                .clone()
                        },
                        cx,
                    );
                    s.fields.reset(&choice_key);
                }
            }),
        );
        if fresh {
            let owned_key = key.to_owned();
            cx.subscribe_in(&state, window, move |s, _, event, window, cx| {
                if s.properties_busy() {
                    cx.notify();
                    return;
                }
                if let gpui_component::select::SelectEvent::Confirm(Some(value)) = event
                    && let Some(handler) = s.fields.select_commits.get(&owned_key).cloned()
                {
                    handler(s, value, window, cx);
                    cx.notify();
                }
            })
            .detach();
        }
        let picker = div()
            .w_full()
            .min_w(px(0.))
            .when(locked, |row| row.opacity(0.4).cursor_default())
            .child(
                crate::ui::props_select(&state, None, cx)
                    .w_full()
                    .disabled(locked),
            );
        let display_label = if is_bound {
            format!("{label} •")
        } else {
            label.to_owned()
        };
        Some(crate::ui::property_row(&display_label, None, picker, px(124.), cx))
    }

    /// Detach the value effective for this exact layer, not the token's
    /// project-level default. A container or local custom property can
    /// shadow the token (including aliases) and must keep its current units.
    fn resolved_css_design_value(&self, hit: &Hit, property: &str) -> Option<String> {
        let project = self.session.project();
        let layout = project.page(hit.page).ok()?.size(hit.size)?;
        // Read the compiled canvas stylesheet, which includes refreshed
        // project-token defaults even when they are not stored in PageCode.
        // Prefer the already measured document instead of recompiling assets.
        let compiled;
        let document = if let Some(doc) = self.cef_canvas.inspected_document(
            (hit.page, hit.size), hit.element.id, project.revision,
        ) { doc } else {
            compiled = desegnos_core::CanvasDocument::for_editor_layout(project, hit.page, hit.size).ok()?;
            &compiled
        };
        let source = desegnos_core::SharedPageCode::new(desegnos_core::PageCode {
            html: document.html.clone(), css: document.css.clone(), js: String::new(),
        });
        let lens = desegnos_core::CascadeLens::from_shared(&source, f64::from(layout.width));
        let lens = if let Some(geometry) = self.cef_canvas.inspected_containers(
            (hit.page, hit.size), hit.element.id, project.revision,
        ) { lens.with_container_geometry(geometry) } else {
            if document.css.contains("@container") { return None; }
            lens
        };
        let value = desegnos_core::StyleBinding::resolved(property, desegnos_core::CascadeState::Default)
            .read(&lens, hit.element.id)?;
        let value = value.trim();
        // Never silently flatten an unresolved dependency to a model estimate
        // or substitute the project default. A refusal preserves all paint.
        let lower = value.to_ascii_lowercase();
        (!value.is_empty() && !lower.contains("var(") && !lower.contains("env(")
            && !matches!(lower.as_str(), "inherit" | "unset" | "revert" | "revert-layer"))
            .then(|| value.to_owned())
    }

    fn active_css_design_token(&self, hit: &Hit, property: &str) -> Option<String> {
        let project=self.session.project();
        let layout=project.page(hit.page).ok()?.size(hit.size)?;
        let code=layout.code()?;
        let lens=desegnos_core::CascadeLens::from_shared(code,f64::from(layout.width));
        let lens=if let Some(geometry)=self.inspector_containers(
            (hit.page,hit.size),hit.element.id
        ) { lens.with_container_geometry(geometry) } else { lens };
        let read=|property:&str| desegnos_core::StyleBinding::raw(property,desegnos_core::CascadeState::Default)
            .read(&lens,hit.element.id);
        let value=canonical_design_token(&read(property)?)?;
        // A shorthand token no longer owns Round when an individual corner
        // has been overridden. Do not display the old pin as if it controls all.
        if property=="border-radius" && ["border-top-left-radius","border-top-right-radius",
            "border-bottom-right-radius","border-bottom-left-radius"].iter().any(|p| read(p).and_then(|raw| canonical_design_token(&raw)).as_deref()!=Some(value.as_str())) {
            return None;
        }
        Some(value)
    }
}

#[cfg(test)]
mod css_design_token_tests {
    use super::canonical_design_token;

    #[test]
    fn token_picker_recognizes_case_insensitive_var_without_changing_identifier() {
        assert_eq!(canonical_design_token("VAR(--token-small)").as_deref(), Some("var(--token-small)"));
        assert_eq!(canonical_design_token("Var( --token-Small , 12% )").as_deref(), Some("var(--token-Small)"));
        assert!(canonical_design_token("var(--TOKEN-small)").is_none());
        assert!(canonical_design_token("calc(var(--token-small) + 5px)").is_none());
        assert!(canonical_design_token("var(--token-small) var(--token-else)").is_none());
    }
}
