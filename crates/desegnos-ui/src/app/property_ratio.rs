//! CSS aspect-ratio is a persistent layout modifier, not a temporary handle lock.
use super::*;
use super::property_fields::{FieldRule,LabeledText};
use desegnos_core::{CascadeLens,CascadeState,CascadeWriter,DocumentRatio,RatioDriver,document_ratio_driver,document_ratio_alignment};

const PRESETS:[(&str,&str);6]=[("1:1","1:1"),("16:9","16:9"),("4:3","4:3"),("3:2","3:2"),("9:16","9:16"),("custom","Custom")];

struct RatioControl {
    value:Option<DocumentRatio>,
    driver:RatioDriver,
    align:Option<&'static str>,
    measured:DocumentRatio,
}

impl AppView {
    pub(super) fn selected_css_ratio_driver(&self)->Option<RatioDriver>{
        if !self.additional.is_empty()||!self.selected_items.is_empty(){return None;}
        let (page,id,size)=self.selected?;
        let source=self.session.project().page(page).ok()?.size(size)?.document_source()?;
        document_ratio_driver(&source.css,id)
    }

    fn ratio_control(&self,hit:&Hit)->Option<RatioControl>{
        if !self.is_document_hit(hit)||self.width_preview.is_some()||self.is_auto_fit_group(hit){return None;}
        let project=self.session.project();
        let layout=project.page(hit.page).ok()?.size(hit.size)?;
        let source=layout.document_source()?;
        let map=self.inspector_style((hit.page,hit.size),hit.element.id);
        let measured=|key:&str| map.and_then(|m|m.get(&format!("--desegnos-inspected-layout-{key}"))).map(String::as_str);
        let lens=CascadeLens::from_shared(source,f64::from(layout.width));
        let lens=if let Some(g)=self.inspector_containers((hit.page,hit.size),hit.element.id){lens.with_container_geometry(g)}else{lens};
        let read=|prop|lens.get(hit.element.id,CascadeState::Default,prop).map(|v|v.resolved_value);
        let display=measured("display").map(str::to_owned).or_else(||read("display")).unwrap_or("block".into());
        if matches!(display.as_str(),"inline"|"contents"|"none"|"table-row"|"table-cell"){return None;}
        let owned=document_ratio_driver(&source.css,hit.element.id);
        let raw_width=read("width");
        let raw_height=read("height");
        let width_auto=raw_width.as_deref().is_none_or(|v|v=="auto");
        let height_auto=raw_height.as_deref().is_none_or(|v|v=="auto");
        // Width is the normal responsive driver. An explicitly height-sized,
        // auto-width positioned/replaced item can instead derive its width.
        let position=measured("position").map(str::to_owned).or_else(||read("position"));
        let driver=owned.unwrap_or_else(||if width_auto&&!height_auto&&
            (matches!(position.as_deref(),Some("absolute"|"fixed"))||matches!(hit.element.kind,ElementKind::Image))
            {RatioDriver::Height}else{RatioDriver::Width});
        let stretch=|own:Option<&str>,parent:Option<&str>|{
            let value=own.filter(|v|*v!="auto").or(parent).unwrap_or("normal");
            matches!(value,"stretch"|"normal")
        };
        let parent_display=measured("parent-display").unwrap_or("");
        let grid=matches!(parent_display,"grid"|"inline-grid");
        let flex=matches!(parent_display,"flex"|"inline-flex");
        let row=measured("parent-flex-direction").is_none_or(|v|v.starts_with("row"));
        // An Ignore Stack child may return to this flex/grid later. Keep
        // the ratio's alignment correction prepared for that flow as well.
        let in_flow=!matches!(position.as_deref(),Some("absolute"|"fixed"))
            || desegnos_core::stack_modifier_parent(&source.css,hit.element.id).is_some();
        let align=document_ratio_alignment(&source.css,hit.element.id).or_else(||if !in_flow{None}else{match driver{
            RatioDriver::Width if (grid||flex&&row)&&stretch(measured("align-self"),measured("parent-align-items"))=>Some("align-self"),
            RatioDriver::Height if grid&&stretch(measured("justify-self"),measured("parent-justify-items"))=>Some("justify-self"),
            RatioDriver::Height if flex&&!row&&stretch(measured("align-self"),measured("parent-align-items"))=>Some("align-self"),
            _=>None,
        }});
        let value=read("aspect-ratio").as_deref().and_then(DocumentRatio::parse)
            .or_else(||measured("aspect-ratio").and_then(DocumentRatio::parse));
        let rect=self.scene_quad_for(hit).local_size;
        let n=|key:&str,fallback:f64| measured(key).and_then(|v|v.trim_end_matches("px").parse::<f64>().ok()).filter(|v|v.is_finite()&&*v>0.).unwrap_or(fallback);
        let measured=DocumentRatio::new(n("css-width",rect.0).max(0.001),n("css-height",rect.1).max(0.001))?;
        Some(RatioControl{value,driver,align,measured})
    }

    pub(super) fn can_add_aspect_ratio(&self,hit:&Hit)->bool{
        hit.editable && self.ratio_control(hit).is_some_and(|c|c.value.is_none())
    }
    pub(super) fn add_aspect_ratio(&mut self,hit:&Hit,cx:&mut Context<Self>){
        if self.refuse_locked_hits(std::slice::from_ref(hit), cx) { return; }
        if let Some(control)=self.ratio_control(hit) {
            if control.value.is_none(){self.set_aspect_ratio(hit,control.measured,cx);}
        }
    }
    fn set_aspect_ratio(&mut self,hit:&Hit,value:DocumentRatio,cx:&mut Context<Self>){
        if self.refuse_locked_hits(std::slice::from_ref(hit), cx) { return; }
        let Some(control)=self.ratio_control(hit) else{return;};
        let project=self.session.project();
        let Some(layout)=project.page(hit.page).ok().and_then(|p|p.size(hit.size)) else{return;};
        let width=f64::from(layout.width);
        if layout.document_source().is_some_and(|source|document_ratio_driver(&source.css,hit.element.id).is_none())
            && self.cef_canvas.inspected_document((hit.page,hit.size),hit.element.id,project.revision).is_none() {
            self.error=Some("Wait for the artwork to finish measuring, then try again.".into());cx.notify();return;
        }
        let geometry=self.cef_canvas.inspected_containers((hit.page,hit.size),hit.element.id,project.revision);
        let mut code=self.code_for_layout(hit.page,hit.size);
        match CascadeWriter::set_document_aspect_ratio(&mut code,hit.element.id,width,value,control.driver,control.align,geometry){
            Ok(())=>self.commit_layout_modifier(hit.page,hit.size,code,cx),
            Err(e)=>{self.error=Some(e.to_string());cx.notify();}
        }
    }
    fn remove_aspect_ratio(&mut self,hit:&Hit,cx:&mut Context<Self>){
        if self.refuse_locked_hits(std::slice::from_ref(hit), cx) { return; }
        let project=self.session.project();
        let Some(layout)=project.page(hit.page).ok().and_then(|p|p.size(hit.size)) else{return;};
        let width=f64::from(layout.width);
        let geometry=self.cef_canvas.inspected_containers((hit.page,hit.size),hit.element.id,project.revision);
        let mut code=self.code_for_layout(hit.page,hit.size);
        match CascadeWriter::remove_document_aspect_ratio(&mut code,hit.element.id,width,geometry){
            Ok(())=>{self.cache.remove(&format!("property:ratio-custom:{}",hit.element.id));self.commit_layout_modifier(hit.page,hit.size,code,cx);}
            Err(e)=>{self.error=Some(e.to_string());cx.notify();}
        }
    }

    pub(super) fn aspect_ratio_fields(&mut self,hit:&Hit,window:&mut Window,cx:&mut Context<Self>)->Option<Div>{
        let value=self.ratio_control(hit)?.value?;
        // Compare proportions, not the particular equivalent W:H spelling.
        let preset=PRESETS[..5].iter().find(|(raw,_)|DocumentRatio::parse(raw).is_some_and(|r|
            ((r.width/r.height)-(value.width/value.height)).abs()<1e-8)).map(|(k,_)|*k);
        let cache_key=format!("property:ratio-custom:{}",hit.element.id);
        let custom=preset.is_none()||self.cache.get(&cache_key).and_then(Value::as_bool).unwrap_or(false);
        let t=crate::theme::tokens(cx);let busy=self.properties_busy();let target=hit.clone();
        let row=div().flex().items_center().justify_between().text_size(px(crate::theme::TEXT_XS)).text_color(t.muted).child("Aspect ratio")
            .child(div().id("property-aspect-ratio-remove").tooltip(crate::ui::tip("Remove Aspect ratio"))
                .w(px(20.)).h(px(20.)).flex().items_center().justify_center().rounded(px(crate::theme::RADIUS_SM))
                .border_1().border_color(rgba(0x00000000)).hover(move|s|s.bg(t.surface_muted)).child(icon("close",10.,t.muted))
                .when(!busy,|el|{
                    el.cursor_pointer().focusable().tab_stop(true).focus(move|s|s.border_color(t.accent))
                    .on_click(cx.listener(move|s,_,_,cx|s.remove_aspect_ratio(&target,cx)))
                }));
        let target=hit.clone();let selected=if custom{"custom"}else{preset.unwrap_or("custom")};
        let mut body=div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW)).child(row)
            .child(self.field_select(LabeledText{key:"property-aspect-ratio",label:"Ratio",value:Some(selected),placeholder:"Ratio"},&PRESETS,
                move|s,raw,cx|{
                    if raw=="custom"{s.cache.insert(cache_key.clone(),json!(true));cx.notify();return;}
                    if let Some(ratio)=DocumentRatio::parse(raw){s.cache.remove(&cache_key);s.set_aspect_ratio(&target,ratio,cx);}
                },window,cx));
        if custom {
            // One W:H edit avoids committing a temporarily enormous ratio
            // while the user is still entering the other component.
            let target=hit.clone();
            let text=format!("{} : {}",value.width,value.height);
            body=body.child(self.field_labeled_text_with_rule(
                LabeledText{key:"property-ratio-custom",label:"Custom",value:Some(&text),placeholder:"W : H"},
                move|s,raw,cx|{if let Some(next)=DocumentRatio::parse(raw){s.set_aspect_ratio(&target,next,cx);}},
                Some(FieldRule::new(|raw|DocumentRatio::parse(raw).is_some_and(|r|r.width<=1_000_000.&&r.height<=1_000_000.),
                    "Enter two positive numbers, e.g. 7:5.")),window,cx));
        }
        Some(body)
    }
}
