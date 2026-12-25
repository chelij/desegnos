//! Additive text layout controls, using document source for edits and the
//! browser's measured selected-box CSS for the readback.
use super::*;
use desegnos_core::{CascadeLens,CascadeState,CascadeWriter,TypographyModifier as M,document_has_typography_modifier,typography_tabular_active};
use super::property_fields::{FieldRule,LabeledText,NumberFieldPrefix};

#[derive(Clone)]
struct TextLayoutRead {
    wrap:Option<String>, lines:Option<String>, spacing:Option<String>,
    numeric:String, features:String, measured:bool, can_clamp:bool, can_space:bool, owned:[bool;4],
}
impl TextLayoutRead {
    fn value(&self,kind:M)->Option<String>{
        match kind{
            M::Wrap=>self.wrap.clone(),
            M::MaxLines=>self.lines.clone(),
            M::ParagraphSpacing=>self.spacing.clone(),
            M::TabularNumbers=>typography_tabular_active(&self.numeric,&self.features).then(||"tabular-nums".into()),
        }
    }
    fn active(&self,kind:M)->bool{
        self.owned[M::ALL.iter().position(|m|*m==kind).unwrap()]||self.value(kind).is_some()
    }
    fn eligible(&self,kind:M)->bool{
        self.measured&&match kind {M::MaxLines=>self.can_clamp,M::ParagraphSpacing=>self.can_space,_=>true}
    }
}

impl AppView {
    fn text_layout_read(&self,hit:&Hit)->Option<TextLayoutRead>{
        if !self.is_document_hit(hit)||!matches!(hit.element.kind,ElementKind::Text)||self.width_preview.is_some(){return None;}
        let project=self.session.project();let layout=project.page(hit.page).ok()?.size(hit.size)?;
        let source=layout.document_source()?;
        if !project.linked.is_empty() && desegnos_core::DocumentComponentIndex::for_layout(project,hit.page,hit.size).ok()?.binding(hit.element.id).is_some(){return None;}
        let map=self.cef_canvas.inspected_document((hit.page,hit.size),hit.element.id,project.revision)
            .and_then(|_|self.cef_canvas.inspected_style((hit.page,hit.size),hit.element.id));
        let lens=CascadeLens::from_shared(source,f64::from(layout.width));
        let lens=if let Some(g)=self.cef_canvas.inspected_containers((hit.page,hit.size),hit.element.id,project.revision){lens.with_container_geometry(g)}else{lens};
        let read=|key:&str,prop:&str|map.and_then(|m|m.get(&format!("--desegnos-inspected-layout-{key}"))).cloned()
            .or_else(||lens.get(hit.element.id,CascadeState::Default,prop).map(|d|d.resolved_value));
        let measured=map.is_some();
        let display=read("display","display").unwrap_or_default();
        let position=read("position","position").unwrap_or_default();
        let writing=read("writing-mode","writing-mode").unwrap_or_else(||"horizontal-tb".into());
        let mode=read("text-wrap-mode","text-wrap-mode").unwrap_or_default();
        let style=read("text-wrap-style","text-wrap-style").unwrap_or_default();
        let wrap=if mode=="nowrap"{Some("nowrap".into())}else if matches!(style.as_str(),"balance"|"pretty"|"stable"){Some(style)}else{None};
        let lines=(if self.cef_inline_editing(){lens.get(hit.element.id,CascadeState::Default,"-webkit-line-clamp").map(|d|d.resolved_value)}else{read("max-lines","-webkit-line-clamp")}).filter(|v|v.parse::<u32>().is_ok_and(|v|v>0));
        let owned=M::ALL.map(|m|document_has_typography_modifier(&source.css,hit.element.id,m));
        let spacing=read("paragraph-spacing","margin-bottom").and_then(|v|v.trim_end_matches("px").parse::<f64>().ok())
            .filter(|v|v.is_finite()&&(v.abs()>0.0001||owned[2])).map(|v|v.to_string());
        let numeric=read("numeric-variant","font-variant-numeric").unwrap_or_else(||"normal".into());
        let features=read("numeric-features","font-feature-settings").unwrap_or_else(||"normal".into());
        let ratio=read("aspect-ratio","aspect-ratio").unwrap_or_else(||"auto".into());
        let can_clamp=matches!(display.as_str(),"block"|"flow-root"|"inline-block"|"-webkit-box")&&writing=="horizontal-tb"&&ratio=="auto";
        let can_space=!matches!(position.as_str(),"absolute"|"fixed")&&writing=="horizontal-tb"
            &&!matches!(display.as_str(),"inline"|"contents"|"none"|"table-row"|"table-cell"|"table-column"|"table-row-group"|"table-column-group"|"table-header-group"|"table-footer-group");
        Some(TextLayoutRead{wrap,lines,spacing,numeric,features,measured,can_clamp,can_space,owned})
    }

    pub(super) fn text_has_max_lines(&self,hits:&[Hit])->bool{
        hits.iter().any(|hit|self.text_layout_read(hit).is_some_and(|read|read.active(M::MaxLines)))
    }

    fn change_typography_modifier(&mut self,targets:&[Hit],kind:M,value:Option<&str>,cx:&mut Context<Self>){
        if self.properties_busy(){return;}
        // Build every changed source before the single discrete history commit.
        // A refused target must not leave an earlier layout partially edited.
        let mut layouts:BTreeMap<(Uuid,Uuid),desegnos_core::PageCode>=BTreeMap::new();
        for hit in targets{
            let Some(read)=self.text_layout_read(hit) else{return;};
            if value.is_none()&&!read.active(kind){continue;}
            if let Some(value)=value && let Some(current)=read.value(kind){
                let unchanged=match kind{
                    M::MaxLines|M::ParagraphSpacing=>current.parse::<f64>().ok().zip(value.parse::<f64>().ok()).is_some_and(|(a,b)|(a-b).abs()<1e-8),
                    M::Wrap|M::TabularNumbers=>current==value,
                };
                if unchanged{continue;}
            }
            if value.is_some()&&!read.eligible(kind){
                self.error=Some(if !read.measured{"Wait for the text layout to finish measuring.".into()}else{format!("{} is not available for this text layout.",kind.label())});cx.notify();return;
            }
            let Some(layout)=self.session.project().page(hit.page).ok().and_then(|p|p.size(hit.size)) else{return;};
            let width=f64::from(layout.width);
            let geometry=self.cef_canvas.inspected_containers((hit.page,hit.size),hit.element.id,self.session.project().revision);
            let code=layouts.entry((hit.page,hit.size)).or_insert_with(||self.code_for_layout(hit.page,hit.size));
            let result=if let Some(value)=value{
                CascadeWriter::set_document_typography(code,hit.element.id,width,kind,value,&read.numeric,&read.features,geometry)
            }else{
                CascadeWriter::remove_document_typography(code,hit.element.id,width,kind,&read.numeric,&read.features,geometry)
            };
            if let Err(error)=result{self.error=Some(error.to_string());cx.notify();return;}
        }
        let commands=layouts.into_iter().filter_map(|((page_id,size_id),code)|{
            (self.code_for_layout(page_id,size_id)!=code).then_some(Command::SetLayoutCode{page_id,size_id,code})
        }).collect::<Vec<_>>();
        if !commands.is_empty(){self.execute(Command::EditBatch{commands,nudge:false},cx);}
    }

    pub(super) fn typography_modifiers(&mut self,hits:&[Hit],window:&mut Window,cx:&mut Context<Self>)->Div{
        let mut body=div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let Some(reads)=hits.iter().map(|hit|self.text_layout_read(hit)).collect::<Option<Vec<_>>>() else{return body;};
        if reads.is_empty(){return body;}
        let busy=self.properties_busy();
        let t=crate::theme::tokens(cx);
        let targets=hits.to_vec();
        for kind in M::ALL{
            if !reads.iter().any(|r|r.active(kind)){continue;}
            let first=reads[0].value(kind);
            let same=reads.iter().all(|r|r.value(kind)==first).then_some(first).flatten();
            let rm_targets=targets.clone();
            let key=format!("property-text-{}-remove",kind.key());
            let row=div().w_full().flex().items_center().justify_between()
                .text_size(px(crate::theme::TEXT_XS)).text_color(t.muted).child(kind.label())
                .child(div().id(SharedString::from(key)).tooltip(crate::ui::tip(format!("Remove {}",kind.label())))
                    .w(px(20.)).h(px(20.)).flex().items_center().justify_center().rounded(px(crate::theme::RADIUS_SM))
                    .border_1().border_color(rgba(0x00000000)).child(icon("close",10.,t.muted))
                    .when(!busy,|el|{
                        el.cursor_pointer().focusable().tab_stop(true).focus(move|s|s.border_color(t.accent)).hover(move|s|s.bg(t.surface_muted))
                            .on_click(cx.listener(move|s,_,window,cx|{window.focus(&s.focus);s.change_typography_modifier(&rm_targets,kind,None,cx);}))
                    }));
            body=body.child(row);
            match kind{
                M::Wrap=>{
                    let targets=targets.clone();
                    body=body.child(self.field_select(LabeledText{key:"property-text-wrap",label:"Wrap",value:same.as_deref(),placeholder:if same.as_deref()==Some("stable"){"Stable"}else{"Mixed"}},
                        &[("balance","Balance"),("pretty","Pretty"),("nowrap","No wrap")],
                        move|s,value,cx|s.change_typography_modifier(&targets,kind,Some(value),cx),window,cx));
                }
                M::MaxLines|M::ParagraphSpacing=>{
                    let targets=targets.clone();let line=kind==M::MaxLines;
                    body=body.child(self.field_number(if line{"property-text-max-lines"}else{"property-text-paragraph-spacing"},
                        NumberFieldPrefix::Label(if line{"Lines"}else{"Spacing"},None),
                        (!line).then_some("px"),same.as_deref().and_then(|v|v.parse().ok()),"Mixed",
                        move|s,value,cx|s.change_typography_modifier(&targets,kind,Some(value),cx),
                        if line{FieldRule::whole(1.,100.)}else{FieldRule::number(Some(0.),Some(1024.))},window,cx));
                    if line{body=body.child(div().text_size(px(crate::theme::TEXT_XS)).text_color(t.muted).child("Text height is capped by visible lines."));}
                }
                M::TabularNumbers=>{}
            }
        }
        let missing=M::ALL.into_iter().filter(|kind|reads.iter().any(|r|!r.active(*kind))).collect::<Vec<_>>();
        if missing.is_empty(){return body;}
        let eligible=missing.iter().copied().filter(|k|reads.iter().all(|r|r.eligible(*k))).collect::<Vec<_>>();
        let menu_height=px(missing.len() as f32*24.+32.);
        let unmeasured=reads.iter().any(|r|!r.measured);
        let too_many=hits.len()>32;
        let menu_open=self.cache.get("property:text-add-open").and_then(Value::as_bool).unwrap_or(false);
        let mut wrap=div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW))
            .when(menu_open,|d|d.on_mouse_down_out(cx.listener(|s,_,window,cx|{if s.close_modifier_menu(window){cx.notify();}})))
            .child(crate::ui::add_modifier_button("property-text-add-toggle","Add text modifier",cx)
                .when(!busy,|el|el.on_click(cx.listener(move|s,event:&ClickEvent,window,cx|{
                    if menu_open{s.dismiss_modifier_menus();window.focus(&s.focus);}else{
                        s.open_modifier_menu("property:text-add-open",window);
                        // Reveal the whole inline menu when the trigger is at
                        // the bottom of the scroll pane, including keyboard open.
                        let delta=event.position().y+menu_height-s.properties_scroll.bounds().bottom();
                        if delta>px(0.){
                            let entity=cx.entity().downgrade();
                            window.on_next_frame(move|_,cx|{let _=entity.update(cx,|s,cx|{
                                if s.cache.get("property:text-add-open").and_then(Value::as_bool)==Some(true){
                                    let scroll=&s.properties_scroll;let offset=scroll.offset();
                                    scroll.set_offset(point(offset.x,offset.y-delta));
                                    cx.notify();
                                }
                            });});
                        }
                    }
                    cx.notify();
                }))));
        if menu_open{
            let active=(self.cache.get("property:modifier-menu-index").and_then(Value::as_u64).unwrap_or(0) as usize).min(eligible.len().saturating_sub(1));
            let apply=Rc::new(move|s:&mut AppView,kind:M,cx:&mut Context<AppView>|{
                s.dismiss_modifier_menus();
                let default=match kind{M::Wrap=>"balance",M::MaxLines=>"2",M::ParagraphSpacing=>"8",M::TabularNumbers=>"tabular-nums"};
                // Adding to a mixed selection sets only targets that lack the
                // modifier; previously authored values remain unchanged.
                let to_add=targets.iter().filter(|h|s.text_layout_read(h).is_some_and(|r|!r.active(kind))).cloned().collect::<Vec<_>>();
                s.change_typography_modifier(&to_add,kind,Some(default),cx);cx.notify();
            });
            let focus=self.behaviour_menu_focus.clone();let count=eligible.len();
            let mut menu=div().id("property-text-add-menu").track_focus(&focus).w_full().flex().flex_col()
                .p(px(crate::theme::SPACE_1)).rounded(px(crate::theme::RADIUS_SM)).border_1().border_color(t.border).bg(t.surface_raised)
                .on_key_down(cx.listener({let apply=apply.clone();let eligible=eligible.clone();move|s,event:&KeyDownEvent,window,cx|{
                    match event.keystroke.key.as_str(){
                        "up"|"arrowup"|"down"|"arrowdown" if count>0=>{
                            let next=if matches!(event.keystroke.key.as_str(),"up"|"arrowup"){(active+count-1)%count}else{(active+1)%count};
                            s.cache.insert("property:modifier-menu-index".into(),json!(next));cx.stop_propagation();cx.notify();
                        }
                        "enter"|"return"=>{if let Some(kind)=eligible.get(active){window.focus(&s.focus);apply(s,*kind,cx);}cx.stop_propagation();}
                        "escape"=>{s.pop_top_overlay(window,cx);cx.stop_propagation();}
                        _=>{}
                    }
                }}));
            for kind in missing{
                let apply=apply.clone();let enabled=eligible.contains(&kind)&&!busy;
                let selected=eligible.get(active)==Some(&kind);
                let mut item=div().id(SharedString::from(format!("property-text-add-{}",kind.key())))
                    .w_full().h(px(24.)).px(px(crate::theme::SPACE_3)).flex().items_center().rounded(px(crate::theme::RADIUS_SM))
                    .text_size(px(crate::theme::TEXT_XS)).text_color(if enabled{t.text}else{t.muted}).child(kind.label());
                if enabled{item=item.when(selected,|s|s.bg(t.surface_muted)).cursor_pointer().hover(move|s|s.bg(t.surface_muted))
                    .on_click(cx.listener(move|s,_,window,cx|{window.focus(&s.focus);apply(s,kind,cx);}));}
                else{item=item.tooltip(crate::ui::tip(if unmeasured{if too_many{"Select fewer text layers to measure their layouts."}else{"Wait for the text layout to finish measuring."}}else{match kind{M::ParagraphSpacing=>"Paragraph spacing needs block text in normal flow, such as a Stack.",M::MaxLines=>"Max lines needs horizontal block text without an aspect ratio.",_=>"Not available."}}));}
                menu=menu.child(item);
            }
            wrap=wrap.child(menu);
        }
        body.child(wrap)
    }
}
