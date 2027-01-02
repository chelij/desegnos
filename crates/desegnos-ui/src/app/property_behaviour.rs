use super::*;
use super::property_fields::LabeledText;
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
            size_id,
        } => desegnos_core::editor_layer_description(project, Some(*page_id), *size_id, *element_id)
            .is_some(),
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

pub(super) use desegnos_core::ensure_important;

#[cfg(test)]
pub(super) fn build_state_preview_css(
    html: &str,
    css: &str,
    targets: &[Uuid],
    state: &str,
    viewport_width_px: f64,
) -> Option<String> {
    build_state_preview_css_with_geometry(html, css, targets, state, viewport_width_px, |_| None)
}

fn build_state_preview_css_with_geometry<'a>(
    html: &str,
    css: &str,
    targets: &[Uuid],
    state: &str,
    viewport_width_px: f64,
    mut measured: impl FnMut(Uuid) -> Option<&'a desegnos_core::BrowserLayerContainers>,
) -> Option<String> {
    if state == "default" {
        return None;
    }
    let state_kind = desegnos_core::InteractionState::from_str_name(state)
        .map(desegnos_core::CascadeState::from_interaction);
    let code = desegnos_core::SharedPageCode::new(desegnos_core::PageCode {
        html:html.to_owned(),css:css.to_owned(),js:String::new(),
    });
    let mut out = String::new();
    for id in targets {
        let (outer,inner) = if let Some(state_kind)=state_kind.filter(|_| !html.is_empty()) {
            let lens=desegnos_core::CascadeLens::from_shared(&code,viewport_width_px);
            let lens=if let Some(geometry)=measured(*id) {lens.with_container_geometry(geometry)}else{lens};
            lens.state_preview_declarations(*id,state_kind)
        } else {
            (desegnos_core::read_state_declarations_for_width(html,css,*id,state,viewport_width_px),Default::default())
        };
        for (decls,is_child) in [(outer,false),(inner,true)] {
            if decls.is_empty(){continue;}
            let selector = if is_child {
                format!(r#":is([data-d="{id}"],[data-desegnos-id="{id}"]) > :is(button,a,input,select,textarea):only-child"#)
            } else {format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#)};
            out.push_str(&format!("{selector} {{\n"));
            for (prop,val) in decls {
                let clean=val.strip_suffix("!important").unwrap_or(&val).trim();
                if !clean.is_empty(){out.push_str(&format!("  {prop}: {clean} !important;\n"));}
            }
            out.push_str("}\n");
        }
    }
    (!out.is_empty()).then(|| format!(
        "/* desegnos-interaction-preview */\n@layer __desegnos_editor_state_preview {{\n{out}}}\n/* desegnos-interaction-preview-end */\n"
    ))
}

impl AppView {
    pub(super) fn interaction_preview_css(
        &self,
        page: Uuid,
        size: Uuid,
        html: &str,
        css: &str,
        targets: &[Uuid],
        state: &str,
        width: f64,
    ) -> Option<((Uuid, Uuid), String)> {
        let revision = self.session.project().revision;
        build_state_preview_css_with_geometry(html, css, targets, state, width, |id| {
            if self.width_preview.is_some() {
                return None;
            }
            self.cef_canvas.inspected_containers((page, size), id, revision)
        }).map(|css| ((page, size), css))
    }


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
        let parse_px = |raw: Option<&String>| -> Option<f64> {
            let s = raw?.trim();
            s.strip_suffix("px")
                .unwrap_or(s)
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
        };
        let decls_per_hit: Vec<BTreeMap<String, String>> = hits
            .iter()
            .map(|hit| self.read_hit_managed_css(hit))
            .collect();
        let mode_for = |decls: &BTreeMap<String, String>| -> &'static str {
            match decls
                .get("position")
                .map(|v| v.trim().to_ascii_lowercase())
                .as_deref()
            {
                Some("sticky") => "sticky",
                Some("fixed") => "fixed",
                _ => "auto",
            }
        };
        let top_for = |decls: &BTreeMap<String, String>| parse_px(decls.get("top"));
        let bottom_for = |decls: &BTreeMap<String, String>| parse_px(decls.get("bottom"));
        let z_for = |decls: &BTreeMap<String, String>| {
            decls
                .get("z-index")
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite())
        };
        let first_decls = &decls_per_hit[0];
        let first_mode = mode_for(first_decls);
        let shared_mode = decls_per_hit.iter().all(|d| mode_for(d) == first_mode).then_some(first_mode);
        let all_auto = shared_mode == Some("auto") || decls_per_hit.iter().all(|d| mode_for(d) == "auto");
        let first_top = top_for(first_decls);
        let same_top = decls_per_hit.iter().all(|d| top_for(d) == first_top);
        let top_px = same_top.then_some(first_top).flatten();
        let top_placeholder = if same_top { "Auto" } else { "Mixed" };
        let first_bottom = bottom_for(first_decls);
        let same_bottom = decls_per_hit.iter().all(|d| bottom_for(d) == first_bottom);
        let bottom_px = same_bottom.then_some(first_bottom).flatten();
        let bottom_placeholder = if same_bottom { "Auto" } else { "Mixed" };
        let first_z = z_for(first_decls);
        let same_z = decls_per_hit.iter().all(|d| z_for(d) == first_z);
        let z_index = same_z.then_some(first_z).flatten();
        let z_placeholder = if same_z { "Auto" } else { "Mixed" };
        let _ = first;
        let targets = hits.to_vec();

        let position_select = self.field_select(
            property_fields::LabeledText {
                key: "property-layout-position",
                label: "Position",
                value: shared_mode,
                placeholder: if shared_mode.is_none() { "Mixed" } else { "Auto" },
            },
            &[("auto", "Auto"), ("sticky", "Sticky"), ("fixed", "Fixed")],
            {
                let targets = targets.clone();
                move |s, value, cx| {
                    let val = value.to_owned();
                    s.patch_managed_css_per_target(&targets, cx, move |_, _, decls| {
                        let has_offset = parse_px(decls.get("top")).is_some()
                            || parse_px(decls.get("bottom")).is_some();
                        let mut patch = BTreeMap::new();
                        match val.as_str() {
                            "sticky" | "fixed" => {
                                patch.insert("position".into(), Some(val.clone()));
                                if val == "sticky" && !has_offset {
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
                        patch
                    });
                }
            },
            window,
            cx,
        );
        body = body.child(position_select);

        if all_auto {
            return body;
        }

        let top_field = self.field_number(
            "property-layout-position-top",
            property_fields::NumberFieldPrefix::Label("Top", None),
            Some("px"),
            top_px,
            top_placeholder,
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
                    s.patch_managed_css_per_target(&targets, cx, move |_, _, _| {
                        let mut patch = BTreeMap::new();
                        patch.insert("top".into(), next.clone());
                        patch
                    });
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
            bottom_placeholder,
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
                    s.patch_managed_css_per_target(&targets, cx, move |_, _, _| {
                        let mut patch = BTreeMap::new();
                        patch.insert("bottom".into(), next.clone());
                        patch
                    });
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
            z_placeholder,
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
                    s.patch_managed_css_per_target(&targets, cx, move |_, _, _| {
                        let mut patch = BTreeMap::new();
                        patch.insert("z-index".into(), next.clone());
                        patch
                    });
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

#[cfg(test)]
mod measured_state_preview_tests {
    use super::{build_state_preview_css, build_state_preview_css_with_geometry};
    use uuid::Uuid;

    #[test]
    fn layered_wrapped_preview_is_isolated_and_uses_actual_subject() {
        let id=Uuid::new_v4();
        let html=format!(r#"<div data-d="{id}" class="cta"><button>Button</button></div>"#);
        let css="@layer ui{.cta{opacity:.25!important}.cta:hover{opacity:.8!important}.cta>button{background:red!important}.cta>button:hover{background:blue!important;transform:scale(1.1)!important}}";
        let preview=build_state_preview_css(&html,css,&[id],"hover",1440.).unwrap();
        assert!(preview.starts_with("/* desegnos-interaction-preview */"));
        assert!(preview.ends_with("/* desegnos-interaction-preview-end */\n"));
        let (wrapper,child)=preview.split_once("}\n:is(").unwrap();
        assert!(wrapper.contains("opacity: 0.8 !important")&&!wrapper.contains("transform:"));
        assert!(child.contains(" > :is(button,a,input,select,textarea):only-child")&&child.contains("transform: scale(1.1) !important"));
        assert!(child.contains("background")&&!child.contains("opacity:"));
        assert!(build_state_preview_css(&html,css,&[id],"default",1440.).is_none());
    }

    #[test]
    fn measured_container_state_preview_tracks_each_selection() {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let html = format!("<main><section><div data-d='{first}'></div></section><section><div data-d='{second}'></div></section></main>");
        let css = "main{display:flex}section{container-type:inline-size;flex:1}@container(min-width:500px){div{opacity:.6!important}div:hover{opacity:.3!important}}";
        let measured = |width| desegnos_core::BrowserLayerContainers {
            outer: vec![desegnos_core::BrowserContainer { names: vec![], width }],
            child: None,
        };
        let wide = measured(600.);
        let narrow = measured(300.);
        assert!(build_state_preview_css(&html, css, &[first], "hover", 1440.).is_none());
        let result = build_state_preview_css_with_geometry(
            &html, css, &[first, second], "hover", 1440.,
            |id| if id == first { Some(&wide) } else { Some(&narrow) },
        ).expect("measured wide state must preview");
        assert!(result.contains(&first.to_string()) && result.contains("opacity: 0.3 !important"));
        assert!(!result.contains(&second.to_string()));
        assert!(build_state_preview_css_with_geometry(
            &html, css, &[first], "hover", 1440., |_| Some(&narrow),
        ).is_none());
    }
}

use desegnos_core::{
    OverlayPlacement, OverlaySettings, PlayAction, PointerKind, PointerTarget,
    ScrollToSectionSettings,
};

fn default_overlay(owned:bool,previous_kind:PointerKind)->OverlaySettings{
    OverlaySettings{placement:OverlayPlacement::Center,dim:true,close:None,owned,previous_kind}
}
fn default_scroll_to_section(owned: bool, previous_kind: PointerKind) -> ScrollToSectionSettings {
    ScrollToSectionSettings {
        owned,
        previous_kind,
    }
}
fn default_go_to_page(owned: bool, previous_kind: PointerKind) -> desegnos_core::GoToPageSettings {
    desegnos_core::GoToPageSettings {
        owned,
        previous_kind,
    }
}
fn overlay_placement(value:&str)->OverlayPlacement{match value{
    "left"=>OverlayPlacement::Left,"right"=>OverlayPlacement::Right,"top"=>OverlayPlacement::Top,
    "bottom"=>OverlayPlacement::Bottom,_=>OverlayPlacement::Center,
}}
fn placement_value(p:OverlayPlacement)->&'static str{match p{
    OverlayPlacement::Center=>"center",OverlayPlacement::Left=>"left",OverlayPlacement::Right=>"right",
    OverlayPlacement::Top=>"top",OverlayPlacement::Bottom=>"bottom",
}}

impl AppView{
    pub(super) fn overlay_for_source(&self,page:Uuid,size:Uuid,trigger:Uuid)->Option<Pointer>{
        self.session.project().pointers.iter().find(|p|p.overlay().is_some()&&matches!(p.from,
            PointerSource::Element{page_id,element_id,size_id:Some(s)}if page_id==page&&s==size&&element_id==trigger)).cloned()
    }
    fn add_overlay(&mut self,page:Uuid,size:Uuid,trigger:Uuid,target:Uuid,cx:&mut Context<Self>){
        if self.overlay_for_source(page,size,trigger).is_some(){return}
        let pointer=Pointer{id:Uuid::new_v4(),from:PointerSource::Element{page_id:page,element_id:trigger,size_id:Some(size)},
            to:PointerTarget::Element{page_id:page,element_id:target,size_id:Some(size)},comment:String::new(),
            kind:PointerKind::Change,wiring:None,play:Some(PlayAction::OpenOverlay{settings:default_overlay(true,PointerKind::Reference)}),play_comment:String::new()};
        self.execute(Command::AddPointer{pointer},cx);
    }
    pub(super) fn pointer_overlay_can_add(&self,pointer:&Pointer)->bool{
        let (PointerSource::Element{page_id,element_id:source,size_id:Some(size)},
            PointerTarget::Element{page_id:dest,element_id:target,size_id:Some(dest_size)})=(&pointer.from,&pointer.to)else{return false};
        if page_id!=dest||size!=dest_size||source==target||pointer.play.is_some()||pointer.wiring.is_some()||
            (pointer.kind==PointerKind::Change&&!pointer.comment.trim().is_empty())||
            self.overlay_for_source(*page_id,*size,*source).is_some()||
            self.scroll_for_source(*page_id,*size,*source).is_some(){return false}
        self.session.project().page(*page_id).ok().filter(|p|p.output==desegnos_core::OutputType::Webpage)
            .and_then(|p|p.size(*size)).and_then(|l|l.document_source()).is_some_and(|code|
                code.layer_index().ok().is_some_and(|idx|!idx.locked_by_ancestry(*source))
                && desegnos_core::overlay_eligible_targets(code,*source).iter().any(|(id,_)|id==target))
    }
    pub(super) fn set_overlay_on_pointer(&mut self,id:Uuid,cx:&mut Context<Self>){
        let Some(pointer)=self.session.project().pointers.iter().find(|p|p.id==id)else{return};
        let settings=default_overlay(false,pointer.kind);
        self.execute(Command::SetPointerOverlay{pointer_id:id,to:None,settings:Some(settings)},cx);
    }
    fn edit_overlay(&mut self,id:Uuid,to:Option<PointerTarget>,edit:impl FnOnce(&mut OverlaySettings),cx:&mut Context<Self>){
        let Some(mut settings)=self.session.project().pointers.iter().find(|p|p.id==id).and_then(|p|p.overlay().cloned())else{return};
        edit(&mut settings);
        self.execute(Command::SetPointerOverlay{pointer_id:id,to,settings:Some(settings)},cx);
    }
    pub(super) fn overlay_settings_rows(&mut self,page:Uuid,size:Uuid,trigger:Uuid,pointer:Option<&Pointer>,
        window:&mut Window,cx:&mut Context<Self>)->Div{
        let project_id=self.session.project().id;
        let key=format!("overlay-{project_id}-{page}-{size}-{trigger}");
        let settings=pointer.and_then(|p|p.overlay()).cloned();
        let current_target=pointer.and_then(|p|match p.to{PointerTarget::Element{element_id,..}=>Some(element_id),_=>None});
        let (mut targets,mut closes)=self.session.project().page(page).ok().and_then(|p|p.size(size)).and_then(|s|s.document_source())
            .map(|code|(desegnos_core::overlay_eligible_targets(code,trigger),
                current_target.map(|target|desegnos_core::overlay_close_targets(code,trigger,target)).unwrap_or_default()))
            .unwrap_or_default();
        let mut row=div().flex().flex_col().gap(px(crate::theme::PROPS_ROW)).w_full();
        let missing_target=current_target.is_some_and(|id|!targets.iter().any(|(i,_)|*i==id));
        if let Some(id)=current_target.filter(|_|missing_target){targets.push((id,"Missing or invalid target".into()));}
        if targets.is_empty(){return row.text_color(crate::theme::tokens(cx).muted).text_xs().child("Create a separate HTML frame or group in this layout first.")}
        let target_value=current_target.map(|id|id.to_string());
        let target_choices=targets.iter().map(|(id,name)|(id.to_string(),name.as_str())).collect::<Vec<_>>();
        let opts=target_choices.iter().map(|(id,name)|(id.as_str(),*name)).collect::<Vec<_>>();
        let existing=pointer.map(|p|p.id);
        row=row.child(self.field_select_commit(LabeledText{key:&format!("{key}-target-{}",existing.map_or_else(||"new".into(),|id|id.to_string())),
            label:"Target",value:target_value.as_deref(),placeholder:"Choose frame"},&opts,
            move|s,value,cx|if s.session.project().id==project_id && let Ok(target)=Uuid::parse_str(value){
                if let Some(id)=existing{
                    if s.session.project().pointers.iter().find(|p|p.id==id).is_some_and(|p|matches!(p.to,PointerTarget::Element{element_id,..}if element_id==target)){return}
                    s.edit_overlay(id,Some(PointerTarget::Element{page_id:page,element_id:target,size_id:Some(size)}),|set|set.close=None,cx);
                }else{s.add_overlay(page,size,trigger,target,cx);}
            },window,cx));
        let (Some(settings),Some(id))=(settings,existing)else{return row};
        if missing_target{return row.child(div().text_xs().text_color(crate::theme::tokens(cx).muted).child("Choose another frame; the missing target cannot open."))}
        row=row.child(self.field_select_commit(LabeledText{key:&format!("{key}-{id}-placement"),label:"Placement",value:Some(placement_value(settings.placement)),placeholder:"Center"},
            &[("center","Center"),("left","Left"),("right","Right"),("top","Top"),("bottom","Bottom")],
            move|s,value,cx|s.edit_overlay(id,None,|set|set.placement=overlay_placement(value),cx),window,cx));
        row=row.child(self.field_choice(&format!("{key}-{id}-dim"),"Dim backdrop",Some(if settings.dim{"on"}else{"off"}),
            &[("on","On"),("off","Off")],move|s,value,cx|s.edit_overlay(id,None,|set|set.dim=value=="on",cx),cx));
        let missing_close=settings.close.is_some_and(|id|!closes.iter().any(|(i,_)|*i==id));
        if let Some(id)=settings.close.filter(|_|missing_close){closes.push((id,"Missing close layer".into()));}
        let choices=std::iter::once(("none".to_string(),"None")).chain(closes.iter().map(|(id,name)|(id.to_string(),name.as_str()))).collect::<Vec<_>>();
        let options=choices.iter().map(|(id,name)|(id.as_str(),*name)).collect::<Vec<_>>();
        let close=settings.close.map_or_else(||"none".into(),|id|id.to_string());
        row=row.child(self.field_select_commit(LabeledText{key:&format!("{key}-{id}-close"),label:"Close target",value:Some(&close),placeholder:"None"},&options,
            move|s,value,cx|s.edit_overlay(id,None,|set|set.close=Uuid::parse_str(value).ok(),cx),window,cx));
        row.child(div().text_xs().text_color(crate::theme::tokens(cx).muted).child("Click the backdrop or press Esc to close. Cross-origin frames are view-only in overlays."))
    }
    pub(super) fn pointer_overlay_controls(&mut self,pointer:&Pointer,window:&mut Window,cx:&mut Context<Self>)->Option<Div>{
        if pointer.scroll_to_section().is_some() {
            return None;
        }
        let (PointerSource::Element{page_id:page,element_id:trigger,size_id:Some(size)},
            PointerTarget::Element{page_id:target_page,element_id:target,size_id:Some(target_size)})=(&pointer.from,&pointer.to)else{return None};
        let (page,size,trigger,target)=(*page,*size,*trigger,*target);
        if page!=*target_page||size!=*target_size||trigger==target{return None}
        if self.session.project().page(page).ok()?.output!=desegnos_core::OutputType::Webpage{return None}
        let id=pointer.id;
        let t=crate::theme::tokens(cx);
        if pointer.overlay().is_some(){
            let header=div().flex().items_center().justify_between().child("Open overlay")
                .child(div().id("pointer-overlay-remove").tooltip(crate::ui::tip("Remove overlay action"))
                    .w(px(24.)).h(px(24.)).flex().items_center().justify_center().cursor_pointer()
                    .rounded(px(crate::theme::RADIUS_SM)).hover(move|s|s.bg(t.surface_muted))
                    .child(icon("close",10.,t.muted))
                    .on_click(cx.listener(move|s,_,_,cx|s.execute(Command::SetPointerOverlay{pointer_id:id,to:None,settings:None},cx))));
            return Some(div().flex().flex_col().gap(px(crate::theme::PROPS_ROW)).child(header)
                .child(self.overlay_settings_rows(page,size,trigger,Some(pointer),window,cx)));
        }
        let valid=self.session.project().page(page).ok()?.size(size)?.document_source().is_some_and(|c|
            desegnos_core::overlay_eligible_targets(c,trigger).iter().any(|(id,_)|*id==target));
        let occupied=pointer.play.is_some()||pointer.wiring.is_some()||self.overlay_for_source(page,size,trigger).is_some()||
            self.scroll_for_source(page,size,trigger).is_some()||
            (pointer.kind==PointerKind::Change&&!pointer.comment.trim().is_empty());
        let action=crate::ui::dock_action("pointer-open-overlay","Open overlay",cx);
        Some(div().flex().flex_col().gap_1().child(if valid&&!occupied{
            action.on_click(cx.listener(move|s,_,_,cx|s.set_overlay_on_pointer(id,cx)))
        }else{crate::ui::disabled(action)}).when(!valid,|row|row.child(div().text_xs().text_color(t.muted).child("Choose a separate HTML frame or group.")))
            .when(valid&&occupied,|row|row.child(div().text_xs().text_color(t.muted).child("Remove the current interaction first."))))
    }

    pub(super) fn scroll_for_source(&self, page: Uuid, size: Uuid, trigger: Uuid) -> Option<Pointer> {
        self.session
            .project()
            .pointers
            .iter()
            .find(|p| {
                p.scroll_to_section().is_some()
                    && matches!(
                        p.from,
                        PointerSource::Element {
                            page_id,
                            element_id,
                            size_id: Some(s),
                        } if page_id == page && s == size && element_id == trigger
                    )
            })
            .cloned()
    }

    pub(super) fn trigger_has_conflicting_play_action(
        &self,
        page: Uuid,
        size: Uuid,
        trigger: Uuid,
        excluded_pointer: Option<Uuid>,
    ) -> bool {
        self.session.project().pointers.iter().any(|p| {
            Some(p.id) != excluded_pointer
                && p.play.is_some()
                && matches!(
                    p.from,
                    PointerSource::Element {
                        page_id,
                        element_id,
                        size_id,
                    } if page_id == page
                        && element_id == trigger
                        && size_id.is_none_or(|s| s == size)
                )
        })
    }

    pub(super) fn scroll_targets(&self, page: Uuid, size: Uuid, trigger: Uuid)
        -> Vec<(Uuid,String)> {
        let project=self.session.project();
        let Some(layout)=project.page(page).ok().and_then(|p|p.size(size)) else{return vec![];};
        let Some(code)=layout.document_source() else{return vec![];};
        let mut eligible=desegnos_core::scroll_eligible_targets(code,trigger,f64::from(layout.width));
        eligible.retain(|(id,_)|
            self.cef_canvas.scroll_painted_now(project.id,(page,size),project.revision,*id)!=Some(false));
        eligible
    }

    fn add_scroll_to_section(
        &mut self,
        page: Uuid,
        size: Uuid,
        trigger: Uuid,
        target: Uuid,
        cx: &mut Context<Self>,
    ) {
        if self.scroll_for_source(page, size, trigger).is_some() {
            return;
        }
        if self.request_locks_layer(page,size,trigger) ||
            !self.scroll_targets(page,size,trigger).iter().any(|(id,_)|*id==target) {
            self.set_notice("Choose a currently visible section on an unlocked trigger.",true,cx);
            return;
        }
        let pointer = Pointer {
            id: Uuid::new_v4(),
            from: PointerSource::Element {
                page_id: page,
                element_id: trigger,
                size_id: Some(size),
            },
            to: PointerTarget::Element {
                page_id: page,
                element_id: target,
                size_id: Some(size),
            },
            comment: String::new(),
            kind: PointerKind::Change,
            wiring: None,
            play: Some(PlayAction::ScrollToSection {
                settings: default_scroll_to_section(true, PointerKind::Reference),
            }),
            play_comment: String::new(),
        };
        self.execute(Command::AddPointer { pointer }, cx);
    }

    pub(super) fn pointer_scroll_can_add(&self, pointer: &Pointer) -> bool {
        let (
            PointerSource::Element {
                page_id,
                element_id: source,
                size_id: Some(size),
            },
            PointerTarget::Element {
                page_id: dest,
                element_id: target,
                size_id: Some(dest_size),
            },
        ) = (&pointer.from, &pointer.to)
        else {
            return false;
        };
        if page_id != dest
            || size != dest_size
            || source == target
            || pointer.play.is_some()
            || pointer.wiring.is_some()
            || (pointer.kind == PointerKind::Change && !pointer.comment.trim().is_empty())
            || self.trigger_has_conflicting_play_action(*page_id, *size, *source, Some(pointer.id))
        {
            return false;
        }
        self.session
            .project()
            .page(*page_id)
            .ok()
            .filter(|p| p.output == desegnos_core::OutputType::Webpage)
            .and_then(|p| p.size(*size))
            .and_then(|l| l.document_source())
            .is_some_and(|code| {
                code.layer_index()
                    .ok()
                    .is_some_and(|idx| !idx.locked_by_ancestry(*source))
                    && !self.request_locks_layer(*page_id,*size,*source)
                    && self.scroll_targets(*page_id,*size,*source).iter().any(|(id,_)|id==target)
            })
    }

    pub(super) fn set_scroll_on_pointer(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(pointer) = self.session.project().pointers.iter().find(|p| p.id == id) else {
            return;
        };
        if !self.pointer_scroll_can_add(pointer) {
            self.set_notice("Choose a currently visible section on an unlocked trigger.",true,cx);
            return;
        }
        let settings = default_scroll_to_section(false, pointer.kind);
        self.execute(
            Command::SetPointerScrollToSection {
                pointer_id: id,
                to: None,
                settings: Some(settings),
            },
            cx,
        );
    }

    fn edit_scroll_to_section(
        &mut self,
        id: Uuid,
        to: Option<PointerTarget>,
        cx: &mut Context<Self>,
    ) {
        let Some(pointer) = self.session.project().pointers.iter().find(|p|p.id==id)
        else{return;};
        let Some(settings)=pointer.scroll_to_section().cloned() else{return;};
        if let (PointerSource::Element{page_id,size_id:Some(size),element_id:trigger},
                Some(PointerTarget::Element{element_id:target,..}))=(&pointer.from,&to) {
            if self.request_locks_layer(*page_id,*size,*trigger) ||
                !self.scroll_targets(*page_id,*size,*trigger).iter().any(|(id,_)|id==target){
                self.set_notice("Choose a currently visible section on an unlocked trigger.",true,cx);
                return;
            }
        }
        self.execute(
            Command::SetPointerScrollToSection {
                pointer_id: id,
                to,
                settings: Some(settings),
            },
            cx,
        );
    }

    pub(super) fn scroll_to_section_rows(
        &mut self,
        page: Uuid,
        size: Uuid,
        trigger: Uuid,
        pointer: Option<&Pointer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let project_id = self.session.project().id;
        let key = format!("scroll-section-{project_id}-{page}-{size}-{trigger}");
        let current_target = pointer.and_then(|p| match p.to {
            PointerTarget::Element { element_id, .. } => Some(element_id),
            _ => None,
        });
        let mut targets = self.scroll_targets(page,size,trigger);
        let mut row = div()
            .flex()
            .flex_col()
            .gap(px(crate::theme::PROPS_ROW))
            .w_full();
        let missing_target =
            current_target.is_some_and(|id| !targets.iter().any(|(i, _)| *i == id));
        if let Some(id) = current_target.filter(|_| missing_target) {
            targets.push((id, "Missing or invalid target".into()));
        }
        if targets.is_empty() {
            return row
                .text_color(crate::theme::tokens(cx).muted)
                .text_xs()
                .child("No verified visible section. Check hidden layers or unsupported visibility rules in Code.");
        }
        let target_value = current_target.map(|id| id.to_string());
        let target_choices = targets
            .iter()
            .map(|(id, name)| (id.to_string(), name.as_str()))
            .collect::<Vec<_>>();
        let opts = target_choices
            .iter()
            .map(|(id, name)| (id.as_str(), *name))
            .collect::<Vec<_>>();
        let existing = pointer.map(|p| p.id);
        row = row.child(self.field_select_commit(
            LabeledText {
                key: &format!(
                    "{key}-target-{}",
                    existing.map_or_else(|| "new".into(), |id| id.to_string())
                ),
                label: "Target",
                value: target_value.as_deref(),
                placeholder: "Choose section",
            },
            &opts,
            move |s, value, cx| {
                if s.session.project().id == project_id
                    && let Ok(target) = Uuid::parse_str(value)
                {
                    if let Some(id) = existing {
                        if s.session
                            .project()
                            .pointers
                            .iter()
                            .find(|p| p.id == id)
                            .is_some_and(|p| {
                                matches!(p.to, PointerTarget::Element { element_id, .. } if element_id == target)
                            })
                        {
                            return;
                        }
                        s.edit_scroll_to_section(
                            id,
                            Some(PointerTarget::Element {
                                page_id: page,
                                element_id: target,
                                size_id: Some(size),
                            }),
                            cx,
                        );
                    } else {
                        s.add_scroll_to_section(page, size, trigger, target, cx);
                    }
                }
            },
            window,
            cx,
        ));
        if missing_target {
            return row.child(
                div()
                    .text_xs()
                    .text_color(crate::theme::tokens(cx).muted)
                    .child("Missing or invalid target. Choose a visible section or remove this action."),
            );
        }
        if existing.is_some() {
            row = row.child(
                div()
                    .text_xs()
                    .text_color(crate::theme::tokens(cx).muted)
                    .child("Scrolls smoothly in Play, Preview, and website; jumps immediately under reduced motion."),
            );
        }
        row
    }

    pub(super) fn pointer_scroll_controls(
        &mut self,
        pointer: &Pointer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if pointer.overlay().is_some() {
            return None;
        }
        let (
            PointerSource::Element {
                page_id: page,
                element_id: trigger,
                size_id: Some(size),
            },
            PointerTarget::Element {
                page_id: target_page,
                element_id: target,
                size_id: Some(target_size),
            },
        ) = (&pointer.from, &pointer.to)
        else {
            return None;
        };
        let (page, size, trigger, target) = (*page, *size, *trigger, *target);
        if page != *target_page || size != *target_size || trigger == target {
            return None;
        }
        if self.session.project().page(page).ok()?.output != desegnos_core::OutputType::Webpage {
            return None;
        }
        let id = pointer.id;
        let t = crate::theme::tokens(cx);
        let (locked, valid) = self
            .session
            .project()
            .page(page)
            .ok()
            .and_then(|p| p.size(size))
            .and_then(|l| Some((f64::from(l.width), l.document_source()?)))
            .map(|(_width, code)| {
                let locked = code
                    .layer_index()
                    .ok()
                    .is_some_and(|idx| idx.locked_by_ancestry(trigger));
                let valid = self.scroll_targets(page,size,trigger)
                    .iter().any(|(eid, _)| *eid == target);
                (locked || self.request_locks_layer(page,size,trigger), valid)
            })
            .unwrap_or((false, false));
        let busy = self.properties_busy() || locked;
        if pointer.scroll_to_section().is_some() {
            if locked {
                return Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(crate::theme::TEXT_XS))
                                .font_weight(crate::theme::WEIGHT_MEDIUM)
                                .text_color(t.text)
                                .child("Scroll to section"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(t.muted)
                                .child("Locked. Unlock the trigger layer or group to change it."),
                        ),
                );
            }
            let header = div()
                .flex()
                .items_center()
                .justify_between()
                .child("Scroll to section")
                .child(
                    div()
                        .id("pointer-scroll-remove")
                        .tooltip(crate::ui::tip("Remove scroll action"))
                        .w(px(24.))
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .rounded(px(crate::theme::RADIUS_SM))
                        .hover(move |s| s.bg(t.surface_muted))
                        .child(icon("close", 10., t.muted))
                        .when(!busy, |btn| {
                            btn.on_click(cx.listener(move |s, _, _, cx| {
                                s.execute(
                                    Command::SetPointerScrollToSection {
                                        pointer_id: id,
                                        to: None,
                                        settings: None,
                                    },
                                    cx,
                                )
                            }))
                        }),
                );
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::PROPS_ROW))
                    .child(header)
                    .child(self.scroll_to_section_rows(
                        page,
                        size,
                        trigger,
                        Some(pointer),
                        window,
                        cx,
                    )),
            );
        }
        let occupied = pointer.play.is_some()
            || pointer.wiring.is_some()
            || self.trigger_has_conflicting_play_action(page, size, trigger, Some(id))
            || (pointer.kind == PointerKind::Change && !pointer.comment.trim().is_empty());
        let action = crate::ui::dock_action("pointer-scroll-to-section", "Scroll to section", cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(if valid && !occupied && !busy {
                    action.on_click(cx.listener(move |s, _, _, cx| s.set_scroll_on_pointer(id, cx)))
                } else {
                    crate::ui::disabled(action)
                })
                .when(locked, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(t.muted)
                            .child("Unlock the trigger layer or group to add Scroll to section."),
                    )
                })
                .when(!locked && !valid, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(t.muted)
                            .child("Choose a visible painted target layer."),
                    )
                })
                .when(!locked && valid && occupied, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(t.muted)
                            .child("Remove the current interaction first."),
                    )
                }),
        )
    }

    pub(super) fn pointer_go_to_page_controls(
        &mut self,
        pointer: &Pointer,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if pointer.overlay().is_some() || pointer.scroll_to_section().is_some() {
            return None;
        }
        let PointerSource::Element {
            page_id: page,
            element_id: trigger,
            size_id: Some(size),
        } = &pointer.from
        else {
            return None;
        };
        let (page, size, trigger) = (*page, *size, *trigger);
        if self.session.project().page(page).ok()?.output != desegnos_core::OutputType::Webpage {
            return None;
        }
        let dest_label = match &pointer.to {
            PointerTarget::Boundary {
                page_id: dest_page, ..
            } if *dest_page != page => {
                let dest = self.session.project().page(*dest_page).ok()?;
                if dest.output != desegnos_core::OutputType::Webpage {
                    return None;
                }
                format!("{} ({})", dest.name, dest.path)
            }
            PointerTarget::Url { url } if desegnos_core::valid_link_url(url) => url.clone(),
            _ => return None,
        };
        let id = pointer.id;
        let t = crate::theme::tokens(cx);
        let (locked, valid) = self
            .session
            .project()
            .page(page)
            .ok()
            .and_then(|p| p.size(size))
            .and_then(|l| l.document_source())
            .and_then(|code| code.layer_index().ok())
            .map(|idx| {
                let exists = idx.get(trigger).is_some();
                let locked = idx.locked_by_ancestry(trigger)
                    || self.request_locks_layer(page, size, trigger);
                (locked, exists)
            })
            .unwrap_or((false, false));
        let busy = self.properties_busy() || locked;
        if pointer.go_to_page().is_some() {
            let header = div()
                .flex()
                .items_center()
                .justify_between()
                .child("Go to page")
                .child(
                    div()
                        .id("pointer-goto-remove")
                        .tooltip(crate::ui::tip("Remove page link action"))
                        .w(px(24.))
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .rounded(px(crate::theme::RADIUS_SM))
                        .hover(move |s| s.bg(t.surface_muted))
                        .child(icon("close", 10., t.muted))
                        .when(!busy, |btn| {
                            btn.on_click(cx.listener(move |s, _, _, cx| {
                                s.execute(
                                    Command::SetPointerGoToPage {
                                        pointer_id: id,
                                        to: None,
                                        settings: None,
                                    },
                                    cx,
                                )
                            }))
                        }),
                );
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_1))
                    .child(header)
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.muted)
                            .child(format!("Opens {dest_label} directly without AI credits.")),
                    )
                    .when(locked, |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(t.muted)
                                .child("Locked. Unlock the trigger layer or group to change it."),
                        )
                    }),
            );
        }
        let occupied = pointer.play.is_some()
            || pointer.wiring.is_some()
            || self.trigger_has_conflicting_play_action(page, size, trigger, Some(id))
            || (pointer.kind == PointerKind::Change && !pointer.comment.trim().is_empty());
        let prev_kind = pointer.kind;
        let action = crate::ui::dock_action("pointer-go-to-page", "Go to page", cx);
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(if valid && !occupied && !busy {
                    action.on_click(cx.listener(move |s, _, _, cx| {
                        s.execute(
                            Command::SetPointerGoToPage {
                                pointer_id: id,
                                to: None,
                                settings: Some(default_go_to_page(false, prev_kind)),
                            },
                            cx,
                        )
                    }))
                } else {
                    crate::ui::disabled(action)
                })
                .when(locked, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(t.muted)
                            .child("Unlock the trigger layer or group to add Go to page."),
                    )
                })
                .when(!locked && valid && occupied, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(t.muted)
                            .child("Remove the current interaction first."),
                    )
                }),
        )
    }
}

use desegnos_core::{SlideTransition, SlideTransitionKind};

fn parse_slide_transition_duration(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_suffix('s').unwrap_or(trimmed).trim();
    let val = stripped.parse::<f64>().ok()?;
    (val.is_finite()
        && (SlideTransition::MIN_DURATION..=SlideTransition::MAX_DURATION).contains(&val))
    .then(|| (val * 1000.0).round() / 1000.0)
}

fn format_slide_transition_summary(t: SlideTransition) -> String {
    let dur = (t.duration * 100.0).round() / 100.0;
    format!("{} ({dur}s)", t.kind.label())
}

impl AppView {
    pub(super) fn slide_behaviour_section(
        &mut self,
        slide_page_ids: &[Uuid],
        note: Option<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if slide_page_ids.is_empty() {
            return None;
        }
        let project = self.session.project();
        if !slide_page_ids.iter().all(|&id| {
            project
                .page(id)
                .is_ok_and(|p| p.output == desegnos_core::OutputType::Slide)
        }) {
            return None;
        }
        let project_id = project.id;
        let locked_by_request = slide_page_ids
            .iter()
            .any(|&id| self.request_locks_any_on_page(id));
        let busy = self.properties_busy() || locked_by_request;
        let transitions: Vec<Option<SlideTransition>> = slide_page_ids
            .iter()
            .map(|id| project.styles.slide_deck.transitions.get(id).copied())
            .collect();
        let any_configured = transitions.iter().any(Option::is_some);
        let shared_transition = transitions
            .first()
            .copied()
            .flatten()
            .filter(|first| transitions.iter().all(|item| *item == Some(*first)));
        let shared_kind = transitions
            .first()
            .and_then(|t| t.map(|v| v.kind))
            .filter(|k| transitions.iter().all(|t| t.map(|v| v.kind) == Some(*k)));
        let shared_duration = transitions
            .first()
            .and_then(|t| t.map(|v| v.duration))
            .filter(|d| transitions.iter().all(|t| t.map(|v| v.duration) == Some(*d)));
        let fallback_kind = transitions
            .iter()
            .flatten()
            .next()
            .map_or(SlideTransitionKind::Fade, |t| t.kind);
        let fallback_duration = transitions
            .iter()
            .flatten()
            .next()
            .map_or(SlideTransition::DEFAULT_DURATION, |t| t.duration);
        let all_slide_ids: Vec<Uuid> = project
            .pages
            .iter()
            .filter(|p| p.output == desegnos_core::OutputType::Slide)
            .map(|p| p.id)
            .collect();
        let can_apply_all = shared_transition.is_some_and(|current| {
            all_slide_ids.len() > 1
                && all_slide_ids
                    .iter()
                    .any(|id| project.styles.slide_deck.transitions.get(id) != Some(&current))
        });
        let t = crate::theme::tokens(cx);
        let mut body = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::PROPS_ROW));
        if let Some(note) = note {
            body = body.child(note);
        }

        if locked_by_request {
            if any_configured {
                let summary = shared_transition
                    .map(format_slide_transition_summary)
                    .unwrap_or_else(|| "Mixed".into());
                body = body.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(crate::theme::SPACE_1))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(crate::theme::SPACE_2))
                                .child(
                                    div()
                                        .text_size(px(crate::theme::TEXT_XS))
                                        .font_weight(crate::theme::WEIGHT_MEDIUM)
                                        .text_color(t.text)
                                        .child("Transition"),
                                )
                                .child(
                                    div()
                                        .text_size(px(crate::theme::TEXT_XS))
                                        .text_color(t.muted)
                                        .child(summary),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(crate::theme::TEXT_XS))
                                .text_color(t.muted)
                                .child("AI is editing this slide. Wait for the request to finish or cancel it."),
                        ),
                );
            } else {
                body = body
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .child(crate::ui::disabled(crate::ui::add_modifier_button(
                                "property-slide-behaviour-add-toggle",
                                "Add slide modifier",
                                cx,
                            ))),
                    )
                    .child(
                        div()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child("AI is editing this slide. Wait for the request to finish or cancel it."),
                    );
            }
            return Some(body);
        }

        let expanded = self
            .cache
            .get("property:slide-behaviour-open")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if any_configured {
            let is_open = expanded.as_deref().unwrap_or("transition") == "transition";
            let summary = shared_transition
                .map(format_slide_transition_summary)
                .unwrap_or_else(|| "Mixed".into());
            let rm_pages = slide_page_ids.to_vec();
            let mut hdr = div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_1));
            let toggle_btn = div()
                .id("property-slide-behaviour-toggle-transition")
                .flex_1()
                .min_w(px(0.))
                .h(px(26.))
                .px(px(crate::theme::SPACE_2))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(crate::theme::SPACE_2))
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(if is_open { t.accent } else { t.border })
                .bg(if is_open {
                    t.selected
                } else {
                    t.surface_raised
                })
                .cursor_pointer()
                .hover(move |s| s.bg(t.surface_muted))
                .focusable()
                .tab_stop(true)
                .focus(move |d| d.border_color(t.accent))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::SPACE_2))
                        .child(icon(
                            if is_open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            11.,
                            if is_open { t.accent_ink } else { t.muted },
                        ))
                        .child(
                            div()
                                .text_size(px(crate::theme::TEXT_XS))
                                .font_weight(crate::theme::WEIGHT_MEDIUM)
                                .text_color(if is_open { t.accent_ink } else { t.text })
                                .child("Transition"),
                        ),
                )
                .child(
                    div()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(t.muted)
                        .child(summary),
                )
                .when(!busy, |btn| {
                    btn.on_click(cx.listener(move |s, _, _, cx| {
                        s.cache.insert(
                            "property:slide-behaviour-open".into(),
                            json!(if is_open { "closed" } else { "transition" }),
                        );
                        cx.notify();
                    }))
                });
            let rm_btn = div()
                .id("property-slide-behaviour-rm-transition")
                .tooltip(crate::ui::tip("Remove Transition"))
                .flex_none()
                .w(px(20.))
                .h(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(rgba(0x00000000))
                .cursor_pointer()
                .hover(move |s| s.bg(t.surface_muted))
                .focusable()
                .tab_stop(true)
                .focus(move |d| d.border_color(t.accent))
                .child(icon("close", 10., t.muted))
                .when(!busy, |btn| {
                    btn.on_click(cx.listener(move |s, _, window, cx| {
                        if s.session.project().id != project_id {
                            return;
                        }
                        s.execute(
                            Command::SetSlideTransitions {
                                page_ids: rm_pages.clone(),
                                transition: None,
                            },
                            cx,
                        );
                        s.cache.remove("property:slide-behaviour-open");
                        window.focus(&s.focus);
                        cx.notify();
                    }))
                });
            hdr = hdr.child(toggle_btn).child(rm_btn);
            body = body.child(hdr);

            if is_open {
                let kind_pages = slide_page_ids.to_vec();
                let dur_pages = slide_page_ids.to_vec();
                let scope_tag = slide_page_ids
                    .iter()
                    .map(|id| id.simple().to_string())
                    .collect::<Vec<_>>()
                    .join("-");
                let kind_placeholder = if shared_kind.is_none() { "Mixed" } else { "Fade" };
                let preset_field = self.field_select_commit(
                    LabeledText {
                        key: &format!("property-slide-transition-kind-{scope_tag}"),
                        label: "Transition",
                        value: shared_kind.map(SlideTransitionKind::as_str),
                        placeholder: kind_placeholder,
                    },
                    SlideTransitionKind::OPTIONS,
                    move |s, value, cx| {
                        if s.session.project().id != project_id {
                            return;
                        }
                        let Some(next_kind) = SlideTransitionKind::from_str_name(value) else {
                            return;
                        };
                        let dur = kind_pages
                            .first()
                            .and_then(|id| {
                                s.session
                                    .project()
                                    .styles
                                    .slide_deck
                                    .transitions
                                    .get(id)
                                    .map(|t| t.duration)
                            })
                            .filter(|d| {
                                kind_pages.iter().all(|id| {
                                    s.session
                                        .project()
                                        .styles
                                        .slide_deck
                                        .transitions
                                        .get(id)
                                        .map(|t| t.duration)
                                        == Some(*d)
                                })
                            })
                            .unwrap_or(fallback_duration);
                        let target = SlideTransition::new(next_kind, dur);
                        let already = kind_pages.iter().all(|id| {
                            s.session.project().styles.slide_deck.transitions.get(id)
                                == Some(&target)
                        });
                        if !already {
                            s.execute(
                                Command::SetSlideTransitions {
                                    page_ids: kind_pages.clone(),
                                    transition: Some(target),
                                },
                                cx,
                            );
                        }
                    },
                    window,
                    cx,
                );
                let dur_placeholder = if shared_duration.is_none() { "Mixed" } else { "0.35" };
                let duration_field = self.field_number(
                    &format!("property-slide-transition-duration-{scope_tag}"),
                    property_fields::NumberFieldPrefix::Label("Duration", None),
                    Some("s"),
                    shared_duration,
                    dur_placeholder,
                    move |s, text, cx| {
                        if s.session.project().id != project_id {
                            return;
                        }
                        let Some(next_dur) = parse_slide_transition_duration(text) else {
                            return;
                        };
                        let kind = dur_pages
                            .first()
                            .and_then(|id| {
                                s.session
                                    .project()
                                    .styles
                                    .slide_deck
                                    .transitions
                                    .get(id)
                                    .map(|t| t.kind)
                            })
                            .filter(|k| {
                                dur_pages.iter().all(|id| {
                                    s.session
                                        .project()
                                        .styles
                                        .slide_deck
                                        .transitions
                                        .get(id)
                                        .map(|t| t.kind)
                                        == Some(*k)
                                })
                            })
                            .unwrap_or(fallback_kind);
                        let target = SlideTransition::new(kind, next_dur);
                        let already = dur_pages.iter().all(|id| {
                            s.session.project().styles.slide_deck.transitions.get(id)
                                == Some(&target)
                        });
                        if !already {
                            s.execute(
                                Command::SetSlideTransitions {
                                    page_ids: dur_pages.clone(),
                                    transition: Some(target),
                                },
                                cx,
                            );
                        }
                    },
                    property_fields::FieldRule::new(
                        |raw| parse_slide_transition_duration(raw).is_some(),
                        "Enter a duration from 0.1 to 3.",
                    )
                    .range(Some(0.1), Some(3.0))
                    .step(0.05),
                    window,
                    cx,
                );
                let apply_btn = crate::ui::dock_action(
                    "property-slide-transition-apply-all",
                    "Apply to all slides",
                    cx,
                );
                let apply_row = if let Some(current) = shared_transition
                    && can_apply_all
                    && !busy
                {
                    let targets = all_slide_ids.clone();
                    apply_btn.on_click(cx.listener(move |s, _, _, cx| {
                        if s.session.project().id != project_id {
                            return;
                        }
                        let slides: Vec<Uuid> = s
                            .session
                            .project()
                            .pages
                            .iter()
                            .filter(|p| p.output == desegnos_core::OutputType::Slide)
                            .map(|p| p.id)
                            .collect();
                        let page_ids = if slides.is_empty() {
                            targets.clone()
                        } else {
                            slides
                        };
                        s.execute(
                            Command::SetSlideTransitions {
                                page_ids,
                                transition: Some(current),
                            },
                            cx,
                        );
                    }))
                } else {
                    crate::ui::disabled(apply_btn)
                };
                body = body.child(
                    div()
                        .w_full()
                        .pl(px(crate::theme::SPACE_3))
                        .flex()
                        .flex_col()
                        .gap(px(crate::theme::PROPS_ROW))
                        .child(preset_field)
                        .child(duration_field)
                        .child(div().w_full().flex().child(apply_row)),
                );
            }
        }

        if !any_configured {
            let menu_open = self
                .cache
                .get("property:slide-behaviour-add-open")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let add_pages = slide_page_ids.to_vec();
            let focus = self.behaviour_menu_focus.clone();
            let mut wrap = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::PROPS_ROW))
                .when(menu_open, |d| {
                    d.on_mouse_down_out(cx.listener(|s, _, window, cx| {
                        if s.close_modifier_menu(window) {
                            cx.notify();
                        }
                    }))
                })
                .child(
                    div().w_full().flex().child(
                        crate::ui::add_modifier_button(
                            "property-slide-behaviour-add-toggle",
                            "Add slide modifier",
                            cx,
                        )
                        .when(!busy, |btn| {
                            btn.on_click(cx.listener(move |s, _, window, cx| {
                                if menu_open {
                                    s.close_modifier_menu(window);
                                } else {
                                    s.open_modifier_menu("property:slide-behaviour-add-open", window);
                                }
                                cx.notify();
                            }))
                        }),
                    ),
                );
            if menu_open {
                let apply_pages = add_pages.clone();
                let key_pages = add_pages;
                let mut item = div()
                    .id("property-slide-behaviour-add-transition")
                    .w_full()
                    .h(px(24.))
                    .px(px(crate::theme::SPACE_3))
                    .flex()
                    .items_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .text_size(px(crate::theme::TEXT_XS))
                    .text_color(t.text)
                    .bg(t.surface_muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.surface_muted))
                    .child("Transition");
                if !busy {
                    item = item.on_click(cx.listener(move |s, _, window, cx| {
                        s.dismiss_modifier_menus();
                        window.focus(&s.focus);
                        if s.session.project().id == project_id {
                            s.cache.insert("property:slide-behaviour-open".into(), json!("transition"));
                            s.execute(
                                Command::SetSlideTransitions {
                                    page_ids: apply_pages.clone(),
                                    transition: Some(SlideTransition::default()),
                                },
                                cx,
                            );
                        }
                        cx.notify();
                    }));
                }
                let menu = div()
                    .id("property-slide-behaviour-add-menu")
                    .track_focus(&focus)
                    .occlude()
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                    .w_full()
                    .flex()
                    .flex_col()
                    .p(px(crate::theme::SPACE_1))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .on_key_down(cx.listener(move |s, event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "enter" | "return" | " " | "space" if !busy => {
                                s.dismiss_modifier_menus();
                                window.focus(&s.focus);
                                if s.session.project().id == project_id {
                                    s.cache.insert(
                                        "property:slide-behaviour-open".into(),
                                        json!("transition"),
                                    );
                                    s.execute(
                                        Command::SetSlideTransitions {
                                            page_ids: key_pages.clone(),
                                            transition: Some(SlideTransition::default()),
                                        },
                                        cx,
                                    );
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }
                            "escape" => {
                                s.pop_top_overlay(window, cx);
                                cx.stop_propagation();
                            }
                            "up" | "arrowup" | "down" | "arrowdown" => {
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                    }))
                    .child(item);
                wrap = wrap.child(menu);
            }
            body = body.child(wrap);
        }
        Some(body)
    }
}
