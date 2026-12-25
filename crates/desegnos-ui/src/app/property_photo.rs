//! Photo adjustments read/write the same ordered CSS filter chain as Preview
//! and export; only the changed function is scoped to the selected layer.
use super::*;
use super::property_fields::{FieldRule, NumberFieldPrefix};
use desegnos_core::{PhotoFilterChain, PhotoFilterKind as K};

fn keys(kind:K)->(&'static str,&'static str){
    match kind {
        K::Brightness=>("property-photo-brightness","property-photo-brightness-slider"),
        K::Contrast=>("property-photo-contrast","property-photo-contrast-slider"),
        K::Saturation=>("property-photo-saturation","property-photo-saturation-slider"),
        K::Hue=>("property-photo-hue","property-photo-hue-slider"),
        K::Grayscale=>("property-photo-grayscale","property-photo-grayscale-slider"),
        K::Sepia=>("property-photo-sepia","property-photo-sepia-slider"),
        K::Invert=>("property-photo-invert","property-photo-invert-slider"),
    }
}
fn rail_value(kind:K,percent:f64)->f64 {
    let (lo,hi)=kind.rail();
    (lo+(hi-lo)*percent.clamp(0.,100.)/100.).round()
}
impl AppView{
    fn photo_filter_codes(&self,targets:&[Hit],kind:K,value:Option<f64>)->Result<BTreeMap<(Uuid,Uuid),desegnos_core::PageCode>,String>{
        let mut changed=BTreeMap::new();
        let project=self.session.project();
        for hit in targets{
            if !hit.editable || !self.is_document_hit(hit) || self.request_locks_layer(hit.page,hit.size,hit.element.id){
                return Err("This layer cannot be edited.".into());
            }
            let size=project.page(hit.page).ok().and_then(|p|p.size(hit.size)).ok_or("The layout no longer exists.")?;
            let width=f64::from(size.width);
            let geometry=self.photo_filter_geometry(hit)?;
            let geometry=geometry.as_ref();
            let code=changed.entry((hit.page,hit.size)).or_insert_with(||self.code_for_layout(hit.page,hit.size));
            desegnos_core::patch_photo_filter(code,hit.element.id,width,kind,value,geometry).map_err(|e|e.to_string())?;
        }
        changed.retain(|(page,size),code|self.code_for_layout(*page,*size)!=*code);
        Ok(changed)
    }

    pub(super) fn change_photo_filter(&mut self,targets:&[Hit],kind:K,value:Option<f64>,cx:&mut Context<Self>){
        if self.properties_busy(){return;}
        match self.photo_filter_codes(targets,kind,value){
            Ok(codes)=>{
                let commands=codes.into_iter().map(|((page_id,size_id),code)|Command::SetLayoutCode{page_id,size_id,code}).collect::<Vec<_>>();
                if !commands.is_empty(){self.execute(Command::EditBatch{commands,nudge:false},cx);}
            }
            Err(error)=>{self.error=Some(error);cx.notify();}
        }
    }

    fn preview_photo_filter(&self,targets:&[Hit],kind:K,value:f64)->Option<(Project,Option<Uuid>)>{
        let codes=self.photo_filter_codes(targets,kind,Some(value)).ok()?;
        let mut project=self.session.project().clone();
        for ((page_id,size_id),code) in codes{
            let size=project.pages.iter_mut().find(|p|p.id==page_id)?.sizes.iter_mut().find(|s|s.id==size_id)?;
            *size=size.with_preview_code(code.into()).ok()?;
        }
        Some((project,None))
    }

    /// Show rows in the actual chain order, adding any kinds found on other
    /// selected layers afterwards. Mixed values never coerce the source.
    pub(super) fn photo_filter_rows(&mut self,hits:&[Hit],window:&mut Window,cx:&mut Context<Self>)
        ->(Div,Vec<(&'static str,&'static str)>){
        let mut body=div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let chains=match hits.iter().map(|hit|self.cached_photo_chain(hit)).collect::<std::result::Result<Vec<PhotoFilterChain>,String>>(){
            Ok(chains)=>chains,
            Err(error)=>{
                if hits.iter().all(|h|self.is_document_hit(h)){
                    body=body.child(div().text_xs().text_color(crate::theme::tokens(cx).muted).child(error));
                }
                return (body,vec![]);
            }
        };
        if chains.is_empty(){return (body,vec![]);}
        let mut order=vec![];
        for chain in &chains{
            for kind in chain.kinds(){if !order.contains(&kind){order.push(kind);}}
        }
        let busy=self.properties_busy();
        let t=crate::theme::tokens(cx);
        let targets=hits.to_vec();
        for kind in order.iter().copied(){
            if chains.iter().any(|c|!c.editable(kind)){
                body=body.child(div().text_xs().text_color(t.muted)
                    .child(format!("{}: multiple or custom values. Edit in Code.",kind.label())));
                continue;
            }
            let first=chains[0].value(kind);
            let same=chains.iter().all(|c|c.value(kind)==first).then_some(first).flatten();
            let (field,slider)=keys(kind);
            let (lo,hi)=kind.rail();
            let percent=same.map(|v|((v-lo)/(hi-lo)*100.).clamp(0.,100.));
            let shown=self.slider_value(slider).map(|v|rail_value(kind,v)).or(same);
            let slider_control=self.field_slider(slider,percent,
                {let targets=targets.clone(); move |s,p,cx|s.change_photo_filter(&targets,kind,Some(rail_value(kind,p)),cx)},
                {let targets=targets.clone(); move |s,p|s.preview_photo_filter(&targets,kind,rail_value(kind,p))},cx);
            let value=self.field_number(field,NumberFieldPrefix::Label(kind.label(),Some(Box::new(slider_control))),
                Some(kind.unit()),shown,"Mixed",{
                    let targets=targets.clone();
                    move |s,text,cx|if let Ok(v)=text.trim().parse::<f64>()
                        && kind.accepts(v){s.change_photo_filter(&targets,kind,Some(v),cx);}
                },FieldRule::number(kind.min(),kind.max()),window,cx);
            self.set_scrub_preview(field,{let targets=targets.clone();move |s,v|s.preview_photo_filter(&targets,kind,v)});
            let remove=div().id(SharedString::from(format!("{field}-remove")))
                .tooltip(crate::ui::tip(format!("Remove {}",kind.label())))
                .size(px(20.)).flex_none().flex().items_center().justify_center()
                .rounded(px(crate::theme::RADIUS_SM)).border_1().border_color(rgba(0x00000000))
                .child(icon("close",10.,t.muted)).when(!busy,|d|{
                    let targets=targets.clone();
                    d.cursor_pointer().hover(move|d|d.bg(t.surface_muted)).focusable().tab_stop(true)
                        .focus(move|d|d.border_color(t.accent))
                        .on_click(cx.listener(move|s,_,window,cx|{window.focus(&s.focus);s.change_photo_filter(&targets,kind,None,cx);}))
                });
            body=body.child(div().w_full().flex().items_center().gap_1()
                .child(div().flex_1().min_w(px(0.)).child(value)).child(remove));
        }
        let missing=K::ALL.into_iter().filter(|k|!order.contains(k)).map(|k|(k.css_name(),k.label())).collect();
        (body,missing)
    }
}
