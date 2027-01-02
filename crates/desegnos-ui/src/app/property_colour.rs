use super::*;
use super::property_fields::FieldRule;
use desegnos_core::ColourStyle;
use gpui_component::{
    Colorize as _,
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    input::Input,
};

pub(super) fn colour_hex(value: &str) -> Option<String> {
    let text = value.trim();
    let digits = text.strip_prefix('#').unwrap_or(text).to_ascii_lowercase();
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
    Some(format!("#{digits}"))
}

pub(super) fn colour_hsla(value: &str) -> Option<Hsla> {
    let hex=if value.trim().eq_ignore_ascii_case("transparent"){Some("#00000000".to_owned())}else{colour_hex(value)};
    hex.and_then(|hex|Hsla::parse_hex(&hex).ok())
}

pub(super) fn picker_hex(value: Hsla) -> String {
    let c = value.to_rgb();
    let byte = |v: f32| (255. * v).round() as u8;
    if byte(c.a) == 255 {
        format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b), byte(c.a))
    }
}

type ColourCommit = Rc<dyn Fn(&mut AppView, Option<String>, Option<Uuid>, &mut Context<AppView>)>;
type ColourPreview = Rc<dyn Fn(&AppView, Option<String>) -> Option<Project>>;
type ColourPreviewTint = Rc<dyn Fn(Option<String>) -> Vec<((Uuid, Uuid), super::canvas_overlay::TintPreview)>>;

pub(super) struct PropertyColourPicker {
    pub(super) state: Entity<ColorPickerState>,
    commit: ColourCommit,
    preview: Option<ColourPreview>,
    pub(super) preview_tint: Option<ColourPreviewTint>,
    pinned_ids: Vec<Option<Uuid>>,
}

pub(super) fn tint_preview(
    targets: &[((Uuid, Uuid), Uuid, desegnos_core::DocumentFilterPreview)],
    hex: Option<&str>,
) -> Vec<((Uuid, Uuid), super::canvas_overlay::TintPreview)> {
    targets.iter().filter_map(|(layout, id, preview)| {
        if hex.is_none() && !preview.filter.is_some_and(|f| f.kind.as_str() == "tint") {
            return None;
        }
        let strength = preview.filter.filter(|f|f.kind.as_str()=="tint").map_or(1.0, |f| f.strength);
        let matrix = hex.and_then(desegnos_core::ColorFilterKind::tint_from_hex)
            .filter(|_| strength > 0.001)
            .map(|kind| {
                desegnos_core::ColorFilter { kind, strength }.matrix()
                    .iter().map(|v| format!("{v:.4}")).collect::<Vec<_>>().join(" ")
            });
        let url = matrix.as_ref().map(|_| format!("url(#desegnos-preview-tint-{id})"));
        Some((*layout, super::canvas_overlay::TintPreview {
            id: *id,
            matrix,
            filter: preview.value_with_tint(url.as_deref()),
        }))
    }).collect()
}

impl AppView {
    pub(super) fn palette_dark_for_page(&self,page:Uuid,cx:&Context<Self>)->bool{
        self.session.project().page(page).ok().and_then(|p|p.appearance)
            .map_or(gpui_component::Theme::global(cx).mode==gpui_component::ThemeMode::Dark,|a|a==desegnos_core::Appearance::Dark)
    }

    pub(super) fn inspector_pin_value(&self,page:Uuid,size:Uuid,layer:Uuid,id:Uuid,cx:&Context<Self>)->Option<String>{
        let project=self.session.project();
        if project.styles.dark_colour_style(id).is_some()
            && let Some(raw)=self.inspector_style((page,size),layer).and_then(|s|s.get(&format!("--desegnos-inspected-colour-{id}")))
            && let Some(value)=desegnos_core::ProjectStyles::effective_css_colour(raw){return Some(value)}
        project.styles.colour_value(id,self.palette_dark_for_page(page,cx)).map(str::to_owned)
    }

    pub(super) fn effective_pin_value(&self,page:Uuid,size:Uuid,layer:Uuid,id:Uuid,cx:&Context<Self>)->Option<String>{
        let project=self.session.project();
        if project.styles.dark_colour_style(id).is_some()
            && self.cef_canvas.inspected_document((page,size),layer,project.revision).is_some()
            && let Some(raw)=self.cef_canvas.inspected_style((page,size),layer).and_then(|s|s.get(&format!("--desegnos-inspected-colour-{id}")))
            && let Some(value)=desegnos_core::ProjectStyles::effective_css_colour(raw){return Some(value)}
        project.styles.colour_value(id,self.palette_dark_for_page(page,cx)).map(str::to_owned)
    }

    pub(super) fn project_pinned_colours_with_ids(&self) -> Vec<(Uuid, SharedString, Hsla)> {
        let project=self.session.project();
        let page=self.selection().first().map(|h|h.page).or_else(||self.boundary.map(|b|b.0));
        let dark=page.and_then(|id|project.page(id).ok()).and_then(|p|p.appearance)
            .unwrap_or(project.appearance)==desegnos_core::Appearance::Dark;
        self.session
            .project()
            .styles
            .colours
            .iter()
            .filter_map(|style| {
                let value=project.styles.colour_value(style.id,dark)?;
                let hsla = colour_hsla(value)?;
                let label = format!("{} · {}", style.name, value);
                Some((style.id, SharedString::from(label), hsla))
            })
            .collect()
    }

    pub(super) fn project_pinned_colours(&self) -> Vec<(SharedString, Hsla)> {
        self.project_pinned_colours_with_ids()
            .into_iter()
            .map(|(_, label, hsla)| (label, hsla))
            .collect()
    }

    pub(super) fn preview_style_patch(
        &self,
        targets: &[Hit],
        mutate: impl Fn(&mut desegnos_core::ElementStyle),
    ) -> Option<Project> {
        let mut project = self.session.project().clone();
        let groups = self.style_patches(targets, mutate);
        for (page_id, patches) in groups {
            project = project
                .apply(
                    project.revision,
                    Command::UpdateElements { page_id, patches },
                )
                .ok()?;
        }
        Some(project)
    }

    pub(super) fn reset_tint_preview(&mut self) {
        if !self.web_tint_preview.is_empty() {
            self.web_tint_preview.clear();
            self.colour_hover_preview = false;
            self.sync_tint_preview_now();
        }
    }

    pub(super) fn clear_colour_hover_preview(&mut self, cx: &mut Context<Self>) {
        if !self.colour_hover_preview && self.web_tint_preview.is_empty() {
            return;
        }
        self.colour_hover_preview = false;
        if !self.web_tint_preview.is_empty() {
            self.reset_tint_preview();
        }
        if self.display_project.is_some() {
            self.refresh();
        } else if self.web_preview_css.is_some() {
            self.sync_interaction_state_preview();
        }
        cx.notify();
    }

    pub(super) fn dismiss_open_colour_pickers(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut closed = false;
        let open_pickers: Vec<Entity<ColorPickerState>> = self
            .fields
            .pickers
            .values()
            .map(|picker| picker.state.clone())
            .chain(self.fill_picker.iter().cloned())
            .filter(|state| state.read(cx).is_open())
            .collect();
        for state in open_pickers {
            state.update(cx, |picker, cx| picker.close_and_reset(window, cx));
            closed = true;
        }
        if closed {
            self.clear_colour_hover_preview(cx);
            cx.notify();
        }
        closed
    }

    pub(super) fn dismiss_property_colour_pickers(&mut self, cx: &mut Context<Self>) {
        let before = self.fields.pickers.len();
        self.fields.pickers.retain(|_, picker| !picker.state.read(cx).is_open());
        let had_fill = self
            .fill_picker
            .as_ref()
            .is_some_and(|state| state.read(cx).is_open());
        if had_fill {
            self.fill_picker = None;
        }
        if self.fields.pickers.len() != before || had_fill {
            self.clear_colour_hover_preview(cx);
            cx.notify();
        }
    }

    pub(super) fn queue_palette_edit(&mut self,command:Command,value_only:bool,cx:&mut Context<Self>){
        let epoch=self.input_router.tab_epoch();
        self.invoke("end_history_step",json!({"_paletteEpoch":epoch}),cx);
        self.invoke("edit_project",json!({"revision":self.session.project().revision,"command":command,
            "_paletteEpoch":epoch,"_paletteValueOnly":value_only}),cx);
    }

    pub(super) fn project_colour_swatch(
        &mut self,
        style: &ColourStyle,
        dark: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = style.id;
        let key = if dark{format!("style-dark-value-{id}")}else{format!("style-value-{id}")};
        let desired = colour_hsla(&style.value);
        let pinned = self.project_pinned_colours();
        let remembered = self.remembered("colour-style");
        let commit: ColourCommit = Rc::new(move |s, value, _, cx| {
            if dark {
                s.queue_palette_edit(Command::SetColourStyleDark{id,value},false,cx);
            }else{match value {
                Some(hex) => if let Some(mut style)=s.session.project().styles.colours.iter().find(|c|c.id==id).cloned(){
                    style.value=hex;s.queue_palette_edit(Command::UpdateColourStyle{style},true,cx);
                },
                None => s.queue_palette_edit(Command::RemoveColourStyle { id },false,cx),
            }}
        });
        let preview: ColourPreview = Rc::new(move |s, value| {
            let project = s.session.project();
            if dark{return project.apply(project.revision,Command::SetColourStyleDark{id,value}).ok()}
            let mut item = project
                .styles
                .colours
                .iter()
                .find(|item| item.id == id)?
                .clone();
            item.value = value.unwrap_or_else(|| "#ffffff".into());
            project
                .apply(project.revision, Command::UpdateColourStyle { style: item })
                .ok()
        });
        let picker = match self.fields.pickers.get_mut(&key) {
            Some(picker) => {
                picker.commit = commit.clone();
                picker.preview = Some(preview.clone());
                picker.state.clone()
            }
            None => {
                let state = cx.new(|cx| {
                    let state = ColorPickerState::new(window, cx);
                    match desired {
                        Some(colour) => state.default_value(colour),
                        None => state,
                    }
                });
                let owned = key.clone();
                let epoch=self.input_router.tab_epoch();
                let scope=(self.boundary,self.selected_boundary,self.selection().iter().map(|h|(h.page,h.size,h.element.id)).collect::<Vec<_>>());
                cx.subscribe(&state, move |s, state, event: &ColorPickerEvent, cx| {
                    if epoch!=s.input_router.tab_epoch(){return;}
                    if scope!=(s.boundary,s.selected_boundary,s.selection().iter().map(|h|(h.page,h.size,h.element.id)).collect::<Vec<_>>()){
                        s.clear_colour_hover_preview(cx);return;
                    }
                    if s.properties_busy()&&matches!(event,ColorPickerEvent::Hover(Some(_))){return;}
                    let Some(picker) = s
                        .fields
                        .pickers
                        .get(&owned)
                        .filter(|picker| picker.state == state)
                    else {
                        return;
                    };
                    match event {
                        ColorPickerEvent::Change(colour) => {
                            let chosen = picker.commit.clone();
                            s.colour_hover_preview = false;
                            let hex = colour.map(picker_hex);
                            if let Some(hex) = &hex {
                                s.remember_colour("colour-style", hex);
                            }
                            chosen(s, hex, None, cx);
                        }
                        ColorPickerEvent::ChangePinned(_, colour) => {
                            let chosen = picker.commit.clone();
                            s.colour_hover_preview = false;
                            let hex = picker_hex(*colour);
                            s.remember_colour("colour-style", &hex);
                            chosen(s, Some(hex), None, cx);
                        }
                        ColorPickerEvent::Hover(Some(colour)) => {
                            let Some(build) = picker.preview.clone() else {
                                return;
                            };
                            if let Some(project) = build(s, colour.map(picker_hex)) {
                                s.colour_hover_preview = true;
                                s.show_preview(project, None);
                                cx.notify();
                            }
                        }
                        ColorPickerEvent::Hover(None) => {
                            s.clear_colour_hover_preview(cx);
                        }
                    }
                })
                .detach();
                self.fields.pickers.insert(
                    key,
                    PropertyColourPicker {
                        state: state.clone(),
                        commit,
                        preview: Some(preview),
                        preview_tint: None,
                        pinned_ids: Vec::new(),
                    },
                );
                state
            }
        };
        if !self.colour_hover_preview && !picker.read(cx).is_open() && picker.read(cx).value() != desired {
            picker.update(cx, |state, cx| state.set_optional_value(desired, window, cx));
        }
        let t = crate::theme::tokens(cx);
        div()
            .id(SharedString::from(format!("project-colour-swatch-{}{id}",if dark{"dark-"}else{""})))
            .tooltip(crate::ui::tip(format!("{} · {} · {}", style.name, if dark{"Dark"}else{"Light"}, style.value)))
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
            .justify_center()
            .child(
                ColorPicker::new(&picker)
                    .small()
                    .pinned_colors(pinned)
                    .featured_colors(remembered)
                    .allow_none(if dark{"Remove dark"}else{"Delete colour"}),
            )
    }

    pub(super) fn project_colour_add_swatch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = "project-colour-add".to_owned();
        let pinned = self.project_pinned_colours();
        let remembered = self.remembered("colour-style");
        let commit: ColourCommit = Rc::new(|s: &mut AppView, value: Option<String>, _, cx| {
            let Some(hex) = value else { return };
            let count = s.session.project().styles.colours.len();
            let style = ColourStyle {
                id: Uuid::new_v4(),
                name: format!("Colour {}", count + 1),
                value: hex,
            };
            s.execute(Command::AddColourStyle { style }, cx);
        });
        let picker = match self.fields.pickers.get_mut(&key) {
            Some(existing) => {
                existing.commit = commit;
                existing.preview = None;
                existing.state.clone()
            }
            None => {
                let state = cx.new(|cx| ColorPickerState::new(window, cx));
                let owned = key.clone();
                cx.subscribe(&state, move |s, state, event: &ColorPickerEvent, cx| {
                    if s.properties_busy() {
                        return;
                    }
                    let Some(picker) = s
                        .fields
                        .pickers
                        .get(&owned)
                        .filter(|picker| picker.state == state)
                    else {
                        return;
                    };
                    match event {
                        ColorPickerEvent::Change(Some(colour))
                        | ColorPickerEvent::ChangePinned(_, colour) => {
                            let chosen = picker.commit.clone();
                            let hex = picker_hex(*colour);
                            s.remember_colour("colour-style", &hex);
                            s.invoke("end_history_step", json!({}), cx);
                            chosen(s, Some(hex), None, cx);
                        }
                        _ => {}
                    }
                })
                .detach();
                self.fields.pickers.insert(
                    key,
                    PropertyColourPicker {
                        state: state.clone(),
                        commit,
                        preview: None,
                        preview_tint: None,
                        pinned_ids: Vec::new(),
                    },
                );
                state
            }
        };
        if picker.read(cx).value().is_some() {
            picker.update(cx, |state, cx| state.set_optional_value(None, window, cx));
        }
        let t = crate::theme::tokens(cx);
        div()
            .id("styles-add-colour")
            .tooltip(crate::ui::tip("Add colour"))
            .relative()
            .flex_none()
            .w(px(crate::theme::PROPS_FIELD))
            .h(px(crate::theme::PROPS_FIELD))
            .overflow_hidden()
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(t.border)
            .bg(t.surface)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |d| d.bg(t.surface_muted))
            .child(
                ColorPicker::new(&picker)
                    .small()
                    .icon(crate::icons::component_icon("plus", 12., t.muted))
                    .pinned_colors(pinned)
                    .featured_colors(remembered),
            )
    }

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
        let suggestions = cached_project_colour_suggestions(self.session.project());
        for raw in suggestions.iter() {
            push_hex(raw);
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
    pub(super) fn colour_field_preview(
        &mut self,
        key: &str,
        label: &str,
        value: Option<&str>,
        mixed: bool,
        fallback: &str,
        optional: bool,
        kind: &'static str,
        commit: impl Fn(&mut AppView, Option<String>, Option<Uuid>, &mut Context<AppView>) + 'static,
        preview: impl Fn(&AppView, Option<String>) -> Option<Project> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.colour_field_with_preview(
            key,
            label,
            value,
            mixed,
            fallback,
            optional,
            kind,
            commit,
            Some(Rc::new(preview)),
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn colour_field_with_preview(
        &mut self,
        key: &str,
        label: &str,
        value: Option<&str>,
        mixed: bool,
        fallback: &str,
        optional: bool,
        kind: &'static str,
        commit: impl Fn(&mut AppView, Option<String>, Option<Uuid>, &mut Context<AppView>) + 'static,
        preview: Option<ColourPreview>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let commit = Rc::new(commit);
        let busy = self.properties_busy();
        let supports_gradient = (kind == "fill" || kind == "text") && key != "property-icon-fill";
        let active_gradient = if supports_gradient {
            value.and_then(desegnos_core::CssGradient::parse)
        } else {
            None
        };
        let mut pinned_entries: Vec<(Option<Uuid>, SharedString, Hsla)> = if let Some(hit) =
            self.selection().first()
        {
            self.session
                .project()
                .styles
                .colours
                .iter()
                .filter_map(|c| {
                    let value = self.inspector_pin_value(hit.page, hit.size, hit.element.id, c.id, cx)?;
                    Some((
                        Some(c.id),
                        SharedString::from(format!("{} ({value})", c.name)),
                        colour_hsla(&value)?,
                    ))
                })
                .collect()
        } else {
            self.project_pinned_colours_with_ids()
                .into_iter()
                .map(|(id, label, hsla)| (Some(id), label, hsla))
                .collect()
        };
        if kind != "style-guide" {
            for (role, hex) in super::style_guide::style_guide_role_colours(self.session.project()) {
                if let Some(hsla) = colour_hsla(&hex) {
                    pinned_entries.push((
                        None,
                        SharedString::from(format!("{role} (Style Guide {hex})")),
                        hsla,
                    ));
                }
            }
        }
        let pinned_ids: Vec<Option<Uuid>> = pinned_entries.iter().map(|(id, _, _)| *id).collect();
        let pinned: Vec<(SharedString, Hsla)> = pinned_entries
            .into_iter()
            .map(|(_, label, hsla)| (label, hsla))
            .collect();
        let remembered = self.remembered(kind);
        let desired = active_gradient
            .as_ref()
            .and_then(|g| g.stops.first())
            .and_then(|s| colour_hsla(&s.color))
            .or_else(|| value.and_then(colour_hsla));
        let picker = match self.fields.pickers.get_mut(key) {
            Some(picker) => {
                picker.commit = commit.clone();
                picker.preview = preview.clone();
                picker.pinned_ids = pinned_ids;
                picker.state.clone()
            }
            None => {
                let state = cx.new(|cx| {
                    let state = ColorPickerState::new(window, cx);
                    match desired {
                        Some(colour) => state.default_value(colour),
                        None => state,
                    }
                });
                let key = key.to_owned();
                let owned = key.clone();
                cx.subscribe_in(&state, window, move |s, state, event: &ColorPickerEvent, window, cx| {
                    if s.properties_busy() && !matches!(event, ColorPickerEvent::Hover(None)) {
                        return;
                    }
                    let Some(picker) = s.fields.pickers.get(&owned)
                        .filter(|picker| picker.state == *state)
                    else {
                        return;
                    };
                    match event {
                        ColorPickerEvent::Change(colour) => {
                            let chosen = picker.commit.clone();
                            if colour.is_none(){window.focus(&s.focus);}
                            s.colour_hover_preview = false;
                            s.reset_tint_preview();
                            s.web_preview_css = None;
                            let hex = colour.map(picker_hex);
                            if let Some(hex) = &hex {
                                s.remember_colour(kind, hex);
                            }
                            s.invoke("end_history_step", json!({}), cx);
                            chosen(s, hex, None, cx);
                        }
                        ColorPickerEvent::ChangePinned(index, colour) => {
                            let chosen = picker.commit.clone();
                            let pinned_id = picker.pinned_ids.get(*index).copied().flatten();
                            s.colour_hover_preview = false;
                            s.reset_tint_preview();
                            s.web_preview_css = None;
                            let hex = pinned_id
                                .and_then(|id| s.selection().first().and_then(|h|
                                    s.effective_pin_value(h.page,h.size,h.element.id,id,cx)))
                                .or_else(||pinned_id.and_then(|id|s.session.project().styles.colour_value(id,false).map(str::to_owned)))
                                .unwrap_or_else(|| picker_hex(*colour));
                            s.remember_colour(kind, &hex);
                            s.invoke("end_history_step", json!({}), cx);
                            chosen(s, Some(hex), pinned_id, cx);
                        }
                        ColorPickerEvent::Hover(Some(colour)) => {
                            let hex = colour.map(picker_hex);
                            if let Some(build_tint) = picker.preview_tint.clone() {
                                let preview = build_tint(hex.clone());
                                if !preview.is_empty() {
                                    s.colour_hover_preview = true;
                                    s.web_tint_preview = preview;
                                    if !s.sync_tint_preview_now() {
                                        cx.notify();
                                    }
                                    return;
                                }
                            }
                            let Some(build) = picker.preview.clone() else {
                                return;
                            };
                            if let Some(project) = build(s, hex) {
                                s.colour_hover_preview = true;
                                s.show_preview(project, None);
                                cx.notify();
                            }
                        }
                        ColorPickerEvent::Hover(None) => {
                            s.clear_colour_hover_preview(cx);
                        }
                    }
                })
                .detach();
                self.fields.pickers.insert(
                    key,
                    PropertyColourPicker {
                        state: state.clone(),
                        commit: commit.clone(),
                        preview: preview.clone(),
                        preview_tint: None,
                        pinned_ids,
                    },
                );
                state
            }
        };
        if !self.colour_hover_preview && !picker.read(cx).is_open() && picker.read(cx).value() != desired {
            picker.update(cx, |state, cx| state.set_optional_value(desired, window, cx));
        }
        let hex_commit = {
            let commit = commit.clone();
            move |s: &mut AppView, text: &str, cx: &mut Context<AppView>| {
                let text = text.trim();
                if text.is_empty() {
                    if optional {
                        commit(s, None, None, cx);
                    }
                    return;
                }
                if supports_gradient
                    && let Some(grad) = desegnos_core::CssGradient::parse(text)
                {
                    commit(s, Some(grad.to_css()), None, cx);
                    return;
                }
                let Some(hex) = colour_hex(text) else {
                    return;
                };
                s.remember_colour(kind, &hex);
                commit(s, Some(hex), None, cx);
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
                    (text.is_empty() && optional)
                        || colour_hex(text).is_some()
                        || (supports_gradient && desegnos_core::CssGradient::parse(text).is_some())
                },
                if supports_gradient {
                    if optional {
                        "Enter a hex colour, CSS gradient, or leave empty."
                    } else {
                        "Enter a hex colour or CSS gradient."
                    }
                } else if optional {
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
        if desired.is_none() {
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
                .pinned_colors(pinned)
                .featured_colors(remembered)
                .allow_none(if optional && kind != "text" {
                    "Clear this colour".into()
                } else {
                    format!("Reset to {fallback}")
                }),
        );
        let eyedropper_active = self
            .eyedropper
            .as_ref()
            .is_some_and(|d| d.key == key);
        let eyedropper_commit: Rc<dyn Fn(&mut AppView, Option<String>, &mut Context<AppView>)> = {
            let commit = commit.clone();
            Rc::new(move |s, value, cx| commit(s, value, None, cx))
        };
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
                        });
                    }
                    cx.notify();
                }))
            });
        let grad_cache_key = format!("property:grad-open:{key}");
        let grad_open = supports_gradient
            && self
                .cache
                .get(&grad_cache_key)
                .and_then(Value::as_bool)
                .unwrap_or(false);
        let grad_active = active_gradient.is_some();
        let locked = self.properties_ownership_locked();
        let mut row = div()
            .relative()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_2))
            .w_full()
            .min_w(px(0.))
            .when(locked, |row| row.opacity(0.4).cursor_default())
            .child(swatch)
            .child(
                div()
                    .flex_1()
                    .min_w(px(64.))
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
                            .disabled(locked),
                    ),
            )
            .child(eyedropper_btn);
        if supports_gradient {
            let toggle_key = grad_cache_key.clone();
            row = row.child(
                div()
                    .id(SharedString::from(format!("{key}-gradient-toggle")))
                    .tooltip(crate::ui::tip("Solid / Linear / Radial fill"))
                    .flex_none()
                    .w(px(crate::theme::PROPS_FIELD))
                    .h(px(crate::theme::PROPS_FIELD))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(if grad_open || grad_active {
                        t.accent
                    } else {
                        t.border
                    })
                    .bg(if grad_open || grad_active {
                        t.selected
                    } else {
                        t.surface_raised
                    })
                    .cursor_pointer()
                    .focusable()
                    .tab_stop(!busy)
                    .focus(move |s| s.border_color(t.accent))
                    .hover(move |style| style.bg(t.surface_muted))
                    .child(icon(
                        if grad_open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        11.,
                        if grad_open || grad_active {
                            t.accent_ink
                        } else {
                            t.muted
                        },
                    ))
                    .when(!busy, |btn| {
                        btn.on_click(cx.listener(move |s, _, _, cx| {
                            let open = s
                                .cache
                                .get(&toggle_key)
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            s.cache.insert(toggle_key.clone(), json!(!open));
                            cx.notify();
                        }))
                    }),
            );
        }
        let field_block = if let Some(hint) = hint {
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .child(row)
                .child(hint)
        } else {
            row
        };
        let field_block = if supports_gradient || key == "property-icon-fill" {
            crate::ui::property_row(if kind == "text" { "Colour" } else { label }, None, field_block, px(124.), cx)
        } else { field_block };
        if !grad_open {
            return field_block;
        }
        let mut container = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_2))
            .child(field_block);
        let current_mode = match active_gradient.as_ref().map(|g| g.kind) {
            None => 0usize,
            Some(desegnos_core::GradientKind::Linear) => 1,
            Some(desegnos_core::GradientKind::Radial) => 2,
        };
        let fallback_hex = value
            .and_then(colour_hex)
            .or_else(|| {
                active_gradient
                    .as_ref()
                    .and_then(|g| g.stops.first())
                    .map(|s| s.color.clone())
            })
            .unwrap_or_else(|| fallback.to_owned());
        let mut tabs = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_1));
        for (mode_idx, tab_label) in [(0usize, "Solid"), (1, "Linear"), (2, "Radial")] {
            let active = current_mode == mode_idx;
            let commit = commit.clone();
            let base_hex = fallback_hex.clone();
            let existing = active_gradient.clone();
            tabs = tabs.child(
                div()
                    .id(SharedString::from(format!("{key}-mode-{mode_idx}")))
                    .flex_1()
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(if active { t.accent } else { t.border })
                    .bg(if active { t.selected } else { t.surface_raised })
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(if active { t.accent_ink } else { t.muted })
                    .cursor_pointer()
                    .child(tab_label)
                    .when(!busy, |tab| {
                        tab.on_click(cx.listener(move |s, _, _, cx| {
                            let next = match mode_idx {
                                0 => Some(base_hex.clone()),
                                1 => {
                                    let mut grad = existing.clone().unwrap_or_else(|| {
                                        desegnos_core::CssGradient::default_linear(&base_hex)
                                    });
                                    grad.kind = desegnos_core::GradientKind::Linear;
                                    Some(grad.to_css())
                                }
                                _ => {
                                    let mut grad = existing.clone().unwrap_or_else(|| {
                                        desegnos_core::CssGradient::default_radial(&base_hex)
                                    });
                                    grad.kind = desegnos_core::GradientKind::Radial;
                                    Some(grad.to_css())
                                }
                            };
                            commit(s, next, None, cx);
                        }))
                    }),
            );
        }
        let mut panel = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_2))
            .pt(px(crate::theme::SPACE_1))
            .child(tabs);
        if let Some(grad) = active_gradient {
            if grad.kind == desegnos_core::GradientKind::Linear {
                let angle_key = format!("{key}:grad-angle");
                let grad_clone = grad.clone();
                let commit_angle = commit.clone();
                panel = panel.child(self.field_number(
                    &angle_key,
                    "Angle",
                    Some("°"),
                    Some(grad.angle),
                    "135",
                    move |s, text, cx| {
                        let Some(angle) = super::properties::number(text) else {
                            return;
                        };
                        let mut next = grad_clone.clone();
                        next.angle = angle.rem_euclid(360.0);
                        next.corner = None;
                        commit_angle(s, Some(next.to_css()), None, cx);
                    },
                    FieldRule::number(Some(-360.0), Some(360.0)),
                    window,
                    cx,
                ));
            }
            let stop_count = grad.stops.len();
            for (idx, stop) in grad.stops.iter().enumerate() {
                let stop_color_key = format!("{key}:stop-{idx}-color");
                let stop_pos_key = format!("{key}:stop-{idx}-pos");
                let grad_c = grad.clone();
                let commit_c = commit.clone();
                let stop_color_state = self.property_state(
                    &stop_color_key,
                    &stop.color,
                    "#000000",
                    FieldMode::Single,
                    true,
                    Rc::new(move |s, text, cx| {
                        let Some(hex) = colour_hex(text).or_else(||text.trim().eq_ignore_ascii_case("transparent").then(||"transparent".to_owned())) else { return };
                        let mut next = grad_c.clone();
                        if let Some(entry) = next.stops.get_mut(idx) {
                            entry.color = hex;
                            commit_c(s, Some(next.to_css()), None, cx);
                        }
                    }),
                    Some(FieldRule::new(
                        |text| colour_hex(text).is_some()||text.trim().eq_ignore_ascii_case("transparent"),
                        "Enter a hex colour or transparent.",
                    )),
                    window,
                    cx,
                );
                let grad_p = grad.clone();
                let commit_p = commit.clone();
                let pos_field = self.field_number(
                    &stop_pos_key,
                    super::property_fields::NumberFieldPrefix::Bare,
                    Some("%"),
                    Some(stop.position),
                    "0",
                    move |s, text, cx| {
                        let Some(val) = super::properties::number(text) else {
                            return;
                        };
                        let mut next = grad_p.clone();
                        if let Some(entry) = next.stops.get_mut(idx) {
                            entry.position = val.clamp(0.0, 100.0);
                            commit_p(s, Some(next.to_css()), None, cx);
                        }
                    },
                    FieldRule::number(Some(0.0), Some(100.0)),
                    window,
                    cx,
                );
                let stop_row = div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(crate::theme::SPACE_1))
                    .child(div().flex_1().min_w(px(100.)).flex().items_center().gap(px(crate::theme::SPACE_1)).child(
                        div()
                            .flex_none()
                            .w(px(14.))
                            .h(px(14.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(t.border)
                            .when_some(colour_hsla(&stop.color), |d, hsla| d.bg(hsla)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .h(px(crate::theme::PROPS_FIELD))
                            .flex()
                            .items_center()
                            .px(px(crate::theme::SPACE_1))
                            .rounded(px(crate::theme::RADIUS_SM))
                            .border_1()
                            .border_color(t.border)
                            .bg(t.surface_raised)
                            .child(
                                Input::new(&stop_color_state)
                                    .small()
                                    .appearance(false)
                                    .w_full()
                                    .text_size(px(crate::theme::TEXT_XS))
                                    .disabled(busy),
                            ),
                    )
                    );
                let mut position = div().flex_none().flex().items_center().gap(px(crate::theme::SPACE_1))
                    .child(div().w(px(82.)).flex_none().child(pos_field));
                if stop_count > 2 {
                    let grad_rm = grad.clone();
                    let commit_rm = commit.clone();
                    position = position.child(
                        div()
                            .id(SharedString::from(format!("{key}-stop-{idx}-rm")))
                            .tooltip(crate::ui::tip("Remove stop"))
                            .flex_none()
                            .w(px(20.))
                            .h(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(crate::theme::RADIUS_SM))
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.surface_muted))
                            .child(icon("close", 10., t.muted))
                            .when(!busy, |btn| {
                                btn.on_click(cx.listener(move |s, _, _, cx| {
                                    let mut next = grad_rm.clone();
                                    if next.stops.len() > 2 && idx < next.stops.len() {
                                        next.stops.remove(idx);
                                        commit_rm(s, Some(next.to_css()), None, cx);
                                    }
                                }))
                            }),
                    );
                }
                panel = panel.child(stop_row.child(position));
            }
            if stop_count < 8 {
                let grad_add = grad.clone();
                let commit_add = commit.clone();
                panel = panel.child(
                    div()
                        .id(SharedString::from(format!("{key}-add-stop")))
                        .h(px(22.))
                        .px(px(crate::theme::SPACE_2))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(crate::theme::SPACE_1))
                        .rounded(px(crate::theme::RADIUS_SM))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.surface_raised)
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.muted)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.surface_muted))
                        .child(icon("plus", 10., t.muted))
                        .child("Add stop")
                        .when(!busy, |btn| {
                            btn.on_click(cx.listener(move |s, _, _, cx| {
                                let mut next = grad_add.clone();
                                let last_color = next
                                    .stops
                                    .last()
                                    .map(|st| st.color.clone())
                                    .unwrap_or_else(|| "#0ea5e9".into());
                                next.stops.push(desegnos_core::GradientStop {
                                    color: last_color,
                                    position: 100.0,
                                });
                                let len = next.stops.len();
                                if len >= 3 {
                                    next.stops[len - 2].position = 50.0;
                                }
                                commit_add(s, Some(next.to_css()), None, cx);
                            }))
                        }),
                );
            }
        }
        container = container.child(panel);
        container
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
        let locked = self.properties_ownership_locked();
        let (state, fresh) = self
            .fields
            .labelled_choice(key, items, &selected, window, cx);
        let targets_snapshot = targets.to_vec();
        let choice_key = key.to_owned();
        self.fields.select_commits.insert(
            key.to_owned(),
            Rc::new(move |s, value, _, cx| {
                if value == "__create" {
                    let created = targets_snapshot
                        .first()
                        .is_some_and(|hit| s.create_style_from(hit, reference, cx));
                    if !created {
                        s.fields.reset(&choice_key);
                        cx.notify();
                    }
                    return;
                }
                let id = Uuid::parse_str(value).ok();
                s.set_style_reference(&targets_snapshot, reference, id, cx);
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
        div()
            .w_full()
            .min_w(px(0.))
            .when(locked, |row| row.opacity(0.4).cursor_default())
            .child(
                crate::ui::props_select(&state, None, cx)
                    .w_full()
                    .disabled(locked),
            )
    }

    fn create_style_from(
        &mut self,
        hit: &Hit,
        reference: &'static str,
        cx: &mut Context<AppView>,
    ) -> bool {
        if self.refuse_locked_hits(std::slice::from_ref(hit), cx) {
            return false;
        }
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
            return true;
        }
        let style = &hit.element.style;
        let value = match reference {
            "fill" => style.fill.clone(),
            "stroke" => style.stroke.color.clone(),
            _ => Some(style.text_style.color.clone()),
        };
        let Some(value) = value else {
            return false;
        };
        let style = desegnos_core::ColourStyle {
            id: Uuid::new_v4(),
            name: format!("Colour {}", project.styles.colours.len() + 1),
            value,
        };
        let id = style.id;
        self.execute(desegnos_core::Command::AddColourStyle { style }, cx);
        self.set_style_reference(std::slice::from_ref(hit), reference, Some(id), cx);
        true
    }
}

pub(super) fn project_layout_fingerprint(project: &desegnos_core::Project) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    project.id.hash(&mut h);
    project.revision.hash(&mut h);
    project.pages.len().hash(&mut h);
    for page in &project.pages {
        page.id.hash(&mut h);
        page.background.hash(&mut h);
        page.sizes.len().hash(&mut h);
        for layout in &page.sizes {
            layout.id.hash(&mut h);
            if let Some(code) = layout.code() {
                code.version().hash(&mut h);
            } else {
                layout.width.hash(&mut h);
                layout.height.hash(&mut h);
            }
        }
    }
    project.styles.colours.len().hash(&mut h);
    for c in &project.styles.colours {
        c.id.hash(&mut h);
        c.value.hash(&mut h);
    }
    h.finish()
}

thread_local! {
    static PROJECT_COLOUR_SUGGESTIONS_CACHE: std::cell::RefCell<Option<(Uuid, u64, u64, Arc<Vec<String>>)>> =
        const { std::cell::RefCell::new(None) };
}

fn cached_project_colour_suggestions(project: &desegnos_core::Project) -> Arc<Vec<String>> {
    let fp = project_layout_fingerprint(project);
    let key = (project.id, project.revision, fp);
    if let Some(hit) = PROJECT_COLOUR_SUGGESTIONS_CACHE.with(|cell| {
        cell.borrow()
            .as_ref()
            .filter(|(id, rev, f, _)| (*id, *rev, *f) == key)
            .map(|(_, _, _, list)| Arc::clone(list))
    }) {
        return hit;
    }
    let computed = Arc::new(project_colour_suggestions(project));
    PROJECT_COLOUR_SUGGESTIONS_CACHE.with(|cell| {
        *cell.borrow_mut() = Some((key.0, key.1, key.2, Arc::clone(&computed)));
    });
    computed
}

fn project_colour_suggestions(project: &desegnos_core::Project) -> Vec<String> {
    fn collect(elements: &[desegnos_core::Element], styles: &desegnos_core::ProjectStyles, out: &mut Vec<String>) {
        for element in elements {
            let mut style=element.style.clone();
            styles.resolve(&mut style);
            if let Some(fill)=style.fill { out.push(fill); }
            if let Some(stroke)=style.stroke.color { out.push(stroke); }
            if !style.text_style.color.is_empty() { out.push(style.text_style.color); }
            collect(&element.children,styles,out);
        }
    }
    let mut colours=Vec::new();
    for page in &project.pages {
        colours.push(page.background.clone());
        for layout in &page.sizes {
            desegnos_core::with_editor_layout_elements(project,page,layout.id,|layers|
                collect(layers,&project.styles,&mut colours));
        }
    }
    colours
}

#[cfg(test)]
mod tests {
    use super::{colour_hex, colour_hsla, picker_hex};

    #[test]
    fn document_artwork_paint_appears_in_the_project_colour_picker() {
        use desegnos_core::{Appearance,PageCode,Project,Viewport};
        let mut project=Project::new("Mixed palette".into(),Viewport { width:800,height:600 },Appearance::Light).unwrap();
        let id=uuid::Uuid::new_v4();
        project.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html:format!(r#"<main><p data-d="{id}" class="ink">Sample</p></main>"#),
            css:".ink{color:#35729a;background:#7334ad}".into(),
            js:String::new(),
        }.into()));
        let result=super::project_colour_suggestions(&project);
        assert!(result.contains(&"#35729a".into()),"{result:?}");
        assert!(result.contains(&"#7334ad".into()),"{result:?}");
    }

    #[test]
    fn colour_hex_expands_short_forms_and_keeps_alpha() {
        assert_eq!(colour_hex("#FF8800").as_deref(), Some("#ff8800"));
        assert_eq!(colour_hex("  #f80 ").as_deref(), Some("#ff8800"));
        assert_eq!(colour_hex("#ff880080").as_deref(), Some("#ff880080"));
        assert_eq!(picker_hex(colour_hsla("#01234567").unwrap()), "#01234567");
        assert_eq!(colour_hex("ff8800").as_deref(), Some("#ff8800"));
        assert_eq!(colour_hex("  F80 ").as_deref(), Some("#ff8800"));
        assert_eq!(colour_hex("ff880080").as_deref(), Some("#ff880080"));
        assert_eq!(colour_hex("f80c").as_deref(), Some("#ff8800cc"));
        assert_eq!(colour_hex("##ff8800"), None);
        assert_eq!(colour_hex("rebeccapurple"), None);
        assert_eq!(colour_hex("#12345"), None);
        assert_eq!(colour_hex("12345"), None);
        assert_eq!(colour_hex(""), None);
    }
}
