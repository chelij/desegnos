use super::*;
use gpui_component::input::{Input, InputEvent};

const GOOGLE_FONTS: &[&str] = &[
    "Anton",
    "Archivo Black",
    "Arvo",
    "Barlow",
    "Bebas Neue",
    "Bitter",
    "Bricolage Grotesque",
    "Cabin",
    "Cormorant Garamond",
    "Crimson Pro",
    "DM Mono",
    "DM Sans",
    "DM Serif Display",
    "EB Garamond",
    "Fira Code",
    "Fira Sans",
    "Fraunces",
    "Geist",
    "IBM Plex Mono",
    "IBM Plex Sans",
    "IBM Plex Serif",
    "Inconsolata",
    "Instrument Sans",
    "Instrument Serif",
    "Inter",
    "JetBrains Mono",
    "Karla",
    "Lato",
    "Libre Baskerville",
    "Lora",
    "Manrope",
    "Merriweather",
    "Montserrat",
    "Mulish",
    "Nunito",
    "Open Sans",
    "Oswald",
    "Outfit",
    "Playfair Display",
    "Plus Jakarta Sans",
    "Poppins",
    "Quicksand",
    "Raleway",
    "Roboto",
    "Roboto Mono",
    "Rubik",
    "Sora",
    "Source Code Pro",
    "Source Sans 3",
    "Source Serif 4",
    "Space Grotesk",
    "Space Mono",
    "Syne",
    "Ubuntu",
    "Work Sans",
];

pub(super) fn is_google_font(family: &str) -> bool {
    let primary = family
        .split(',')
        .next()
        .unwrap_or_default()
        .trim()
        .trim_matches(['"', '\''])
        .trim();
    !primary.is_empty()
        && GOOGLE_FONTS
            .iter()
            .any(|name| name.eq_ignore_ascii_case(primary))
}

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

thread_local! {
    static PROJECT_FONTS_CACHE: std::cell::RefCell<Option<(Uuid, u64, u64, Arc<Vec<String>>)>> =
        const { std::cell::RefCell::new(None) };
}

fn cached_project_fonts(project: &desegnos_core::Project) -> Arc<Vec<String>> {
    let fp = super::property_colour::project_layout_fingerprint(project);
    let key = (project.id, project.revision, fp);
    if let Some(hit) = PROJECT_FONTS_CACHE.with(|cell| {
        cell.borrow()
            .as_ref()
            .filter(|(id, rev, f, _)| (*id, *rev, *f) == key)
            .map(|(_, _, _, list)| Arc::clone(list))
    }) {
        return hit;
    }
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
    let mut project_fonts: Vec<String> = Vec::new();
    for page in &project.pages {
        for layout in &page.sizes {
            desegnos_core::with_editor_layout_elements(project, page, layout.id, |layers| {
                collect_fonts(layers, &mut project_fonts)
            });
        }
    }
    let computed = Arc::new(project_fonts);
    PROJECT_FONTS_CACHE.with(|cell| {
        *cell.borrow_mut() = Some((key.0, key.1, key.2, Arc::clone(&computed)));
    });
    computed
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
        let open = self.input_router.overlays.has_font_picker(&open_key);
        let t = crate::theme::tokens(cx);
        let column = field_column().min_w(px(0.));
        let locked = self.properties_ownership_locked();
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
                            .disabled(locked),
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
                    .focusable()
                    .tab_stop(!locked)
                    .focus(move |s| s.border_color(t.accent))
                    .tooltip(crate::ui::tip("Choose font"))
                    .hover(move |style| style.bg(t.surface_muted))
                    .child(icon("chevron-down", 12., t.muted))
                    .when(!locked, |toggle| {
                        toggle.on_click(cx.listener({
                            let open_key = open_key.clone();
                            let search_key = search_key.clone();
                            let index_key = format!("{key}:font-index");
                            move |s, _, _window, cx| {
                                if s.properties_busy() {
                                    return;
                                }
                                let open = s.input_router.overlays.has_font_picker(&open_key);
                                if !open {
                                    s.input_router.overlays.open_font_picker(open_key.clone());
                                    s.fields.inputs.remove(&search_key);
                                    s.cache.insert(format!("{search_key}:autofocus"), json!(true));
                                    s.cache.remove(&index_key);
                                } else {
                                    s.input_router.overlays.close_font_picker(&open_key);
                                    if s.cache.remove("property-hover-preview").is_some() {
                                        s.refresh();
                                    }
                                }
                                cx.notify();
                            }
                        }))
                    }),
            );
        let mut column = column
            .when(locked, |column| column.opacity(0.4).cursor_default())
            .child(
                div()
                    .relative()
                    .w_full()
                    .min_w(px(0.))
                    .child(row),
            );
        if open {
            let fresh_search = !self.fields.inputs.contains_key(&search_key);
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
                let index_key_for_change = format!("{key}:font-index");
                cx.subscribe_in(&search, window, move |s, _, event, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        s.cache.remove(&index_key_for_change);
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
                .fields
                .inputs
                .get(&search_key)
                .map(|field| field.state.read(cx).value().to_string())
                .unwrap_or_default();
            let query = query.trim().to_ascii_lowercase();
            let project = self.session.project();
            let style_guide_fonts = super::style_guide::style_guide_role_fonts(project);
            let project_fonts = cached_project_fonts(project);
            let mut fonts =
                canvas_fonts(self.cache.get("list_canvas_fonts").unwrap_or(&Value::Null));
            for &google in GOOGLE_FONTS {
                if !fonts.iter().any(|existing| existing.eq_ignore_ascii_case(google)) {
                    fonts.push(google.to_owned());
                }
            }
            for guide_font in &style_guide_fonts {
                if !fonts
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(guide_font))
                {
                    fonts.push(guide_font.clone());
                }
            }
            for project_font in project_fonts.iter() {
                if !fonts
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(project_font))
                {
                    fonts.push(project_font.clone());
                }
            }
            fonts.sort_by(|a, b| {
                let a_guide = style_guide_fonts.iter().any(|f| f.eq_ignore_ascii_case(a));
                let b_guide = style_guide_fonts.iter().any(|f| f.eq_ignore_ascii_case(b));
                let a_used = project_fonts.iter().any(|f| f.eq_ignore_ascii_case(a));
                let b_used = project_fonts.iter().any(|f| f.eq_ignore_ascii_case(b));
                b_guide
                    .cmp(&a_guide)
                    .then_with(|| b_used.cmp(&a_used))
                    .then_with(|| match (a.as_str(), b.as_str()) {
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
                .track_scroll(&self.font_picker_scroll)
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
                        s.input_router.overlays.close_font_picker(&open_key);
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
            let out_open_key = open_key.clone();
            let out_index_key = index_key.clone();
            let popover = div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_2))
                .p(px(crate::theme::POPUP_PADDING))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(t.border)
                .bg(t.surface_raised)
                .shadow(t.shadow_2())
                .on_mouse_down_out(cx.listener(move |s, _, _, cx| {
                    if s.dismiss_font_popover(&out_open_key, &out_index_key) {
                        cx.notify();
                    }
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .occlude()
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(move |s, e: &KeyDownEvent, window, cx| {
                    let key_name = e.keystroke.key.as_str();
                    match key_name {
                        "down" | "up" if !busy && !nav_fonts.is_empty() => {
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
                            s.font_picker_scroll.scroll_to_item(next);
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
                        "enter" if !busy && !nav_fonts.is_empty() => {
                            let idx = s
                                .cache
                                .get(&nav_index_key)
                                .and_then(Value::as_u64)
                                .map(|i| (i as usize).min(nav_fonts.len() - 1))
                                .unwrap_or(0);
                            let family = nav_fonts[idx].clone();
                            s.cache.remove("property-hover-preview");
                            s.cache.remove(&nav_index_key);
                            s.input_router.overlays.close_font_picker(&nav_open_key);
                            nav_state.update(cx, |input, cx| {
                                input.set_value(family.clone(), window, cx)
                            });
                            nav_commit(s, Some(family), cx);
                            cx.stop_propagation();
                            cx.notify();
                        }
                        "escape" => {
                            s.dismiss_font_popover(&nav_open_key, &nav_index_key);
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

    fn dismiss_font_popover(&mut self, open_key: &str, index_key: &str) -> bool {
        if !self.input_router.overlays.close_font_picker(open_key) {
            return false;
        }
        self.cache.remove(index_key);
        if self.cache.remove("property-hover-preview").is_some() {
            self.refresh();
        }
        true
    }

    pub(super) fn font_notice(&self, family: &str, cx: &Context<Self>) -> Option<Div> {
        let family = family.trim();
        if family.is_empty() {
            return None;
        }
        let fonts = self.cache.get("list_canvas_fonts")?;
        if font_installed(fonts, family) {
            return None;
        }
        let message = if is_google_font(family) {
            "Google Font — loads on export"
        } else {
            "Not installed — using Archivo"
        };
        Some(
            div()
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(crate::theme::tokens(cx).muted)
                .child(message),
        )
    }

    pub(super) fn text_format_extras(
        &mut self,
        hits: &[Hit],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut body = div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let Some(first) = hits.first() else {
            return body;
        };
        let decls_per_hit: Vec<BTreeMap<String, String>> = hits
            .iter()
            .map(|hit| self.read_hit_managed_css(hit))
            .collect();
        let case_for = |decls: &BTreeMap<String, String>| -> &'static str {
            match decls
                .get("text-transform")
                .map(|v| v.trim().to_ascii_lowercase())
                .as_deref()
            {
                Some("uppercase") => "uppercase",
                Some("lowercase") => "lowercase",
                Some("capitalize") => "capitalize",
                _ => "none",
            }
        };
        let list_for = |decls: &BTreeMap<String, String>| -> &'static str {
            match decls
                .get("list-style-type")
                .map(|v| v.trim().to_ascii_lowercase())
                .as_deref()
            {
                Some("disc" | "circle" | "square") => "disc",
                Some(
                    "decimal"
                    | "decimal-leading-zero"
                    | "lower-alpha"
                    | "upper-alpha"
                    | "lower-latin"
                    | "upper-latin"
                    | "lower-roman"
                    | "upper-roman",
                ) => "decimal",
                _ => "none",
            }
        };
        let shadow_for = |decls: &BTreeMap<String, String>| -> &'static str {
            match decls.get("text-shadow").map(|v| v.trim()) {
                Some("0 1px 2px rgba(0, 0, 0, 0.25)") => "subtle",
                Some("0 2px 8px rgba(0, 0, 0, 0.35)") => "soft",
                Some("2px 2px 0 rgba(0, 0, 0, 0.45)") => "hard",
                Some(v) if !v.is_empty() && !v.eq_ignore_ascii_case("none") => "soft",
                _ => "none",
            }
        };
        let first_decls = &decls_per_hit[0];
        let first_case = case_for(first_decls);
        let current_case = decls_per_hit.iter().all(|d| case_for(d) == first_case).then_some(first_case);
        let first_list = list_for(first_decls);
        let current_list = decls_per_hit.iter().all(|d| list_for(d) == first_list).then_some(first_list);
        let first_shadow = shadow_for(first_decls);
        let current_shadow = decls_per_hit.iter().all(|d| shadow_for(d) == first_shadow).then_some(first_shadow);
        let _ = first;
        let targets = hits.to_vec();

        let case_choice = self.field_choice(
            "property-text-transform",
            "Case",
            current_case,
            &[
                ("none", "—"),
                ("uppercase", "AA"),
                ("lowercase", "aa"),
                ("capitalize", "Aa"),
            ],
            {
                let targets = targets.clone();
                move |s, value, cx| {
                    let next = (value != "none").then(|| value.to_owned());
                    s.patch_managed_css_per_target(&targets, cx, move |_, _, _| {
                        let mut patch = BTreeMap::new();
                        patch.insert("text-transform".into(), next.clone());
                        patch
                    });
                }
            },
            cx,
        );

        let list_choice = self.field_choice(
            "property-text-list",
            "List",
            current_list,
            &[("none", "None"), ("disc", "Bulleted"), ("decimal", "Numbered")],
            {
                let targets = targets.clone();
                move |s, value, cx| {
                    let selected = s.selection();
                    if value != "none" && s.text_has_max_lines(&selected) {
                        s.error = Some("Remove Max lines before adding a list.".into());
                        cx.notify();
                        return;
                    }
                    let val = value.to_owned();
                    s.patch_managed_css_per_target(&targets, cx, move |_, _, _| {
                        let mut patch = BTreeMap::new();
                        match val.as_str() {
                            "disc" | "decimal" => {
                                patch.insert("display".into(), Some("list-item".into()));
                                patch.insert("list-style-type".into(), Some(val.clone()));
                                patch.insert("list-style-position".into(), Some("inside".into()));
                            }
                            _ => {
                                patch.insert("display".into(), None);
                                patch.insert("list-style-type".into(), None);
                                patch.insert("list-style-position".into(), None);
                            }
                        }
                        patch
                    });
                }
            },
            cx,
        );

        let shadow_select = self.field_select(
            property_fields::LabeledText {
                key: "property-text-shadow",
                label: "Text shadow",
                value: current_shadow,
                placeholder: if current_shadow.is_none() { "Mixed" } else { "None" },
            },
            &[
                ("none", "None"),
                ("subtle", "Subtle"),
                ("soft", "Soft"),
                ("hard", "Hard"),
            ],
            {
                let targets = targets.clone();
                move |s, value, cx| {
                    let next = match value {
                        "subtle" => Some("0 1px 2px rgba(0, 0, 0, 0.25)".to_owned()),
                        "soft" => Some("0 2px 8px rgba(0, 0, 0, 0.35)".to_owned()),
                        "hard" => Some("2px 2px 0 rgba(0, 0, 0, 0.45)".to_owned()),
                        _ => None,
                    };
                    s.patch_managed_css_per_target(&targets, cx, move |_, _, _| {
                        let mut patch = BTreeMap::new();
                        patch.insert("text-shadow".into(), next.clone());
                        patch
                    });
                }
            },
            window,
            cx,
        );

        body = body
            .child(case_choice)
            .child(list_choice)
            .child(shadow_select);
        body
    }
}

#[cfg(test)]
fn close_font_popover_cache(
    cache: &mut BTreeMap<String, Value>,
    open_key: &str,
    index_key: &str,
) -> (bool, bool) {
    let was_open = cache
        .get(open_key)
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !was_open {
        return (false, false);
    }
    cache.insert(open_key.to_owned(), json!(false));
    cache.remove(index_key);
    let cleared_preview = cache.remove("property-hover-preview").is_some();
    (true, cleared_preview)
}

#[cfg(test)]
mod tests {
    use super::{canvas_fonts, close_font_popover_cache, font_installed};
    use serde_json::{Value, json};
    use std::collections::BTreeMap;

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

    #[test]
    fn dismissing_font_popover_closes_and_clears_transient_state() {
        let mut cache: BTreeMap<String, Value> = BTreeMap::new();
        cache.insert("text:font-open".into(), json!(true));
        cache.insert("text:font-index".into(), json!(2));
        cache.insert("property-hover-preview".into(), json!("kbd-font:Archivo"));

        let (closed, cleared_preview) =
            close_font_popover_cache(&mut cache, "text:font-open", "text:font-index");
        assert!(closed);
        assert!(cleared_preview);
        assert_eq!(cache.get("text:font-open"), Some(&json!(false)));
        assert!(!cache.contains_key("text:font-index"));
        assert!(!cache.contains_key("property-hover-preview"));

        let (closed_again, cleared_again) =
            close_font_popover_cache(&mut cache, "text:font-open", "text:font-index");
        assert!(!closed_again);
        assert!(!cleared_again);
    }

    #[test]
    fn recognizes_google_font_catalog_entries() {
        assert!(super::is_google_font("Inter"));
        assert!(super::is_google_font("\"Playfair Display\", serif"));
        assert!(!super::is_google_font("Unknown Local Face"));
        assert!(!super::is_google_font(""));
    }
}
