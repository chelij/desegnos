use super::*;
use super::property_fields::{FieldRule, NumberFieldPrefix};
use desegnos_core::FillOverlay;

#[derive(Clone)]
enum Edit { Add, Colour(String,Option<Uuid>), Alpha(f64), Image(String), Reorder(isize), Remove }

impl AppView {
    fn fill_overlay_target_capable(&self, hits: &[Hit]) -> bool {
        let project = self.session.project();
        !hits.is_empty() && hits.iter().all(|h| {
            if !self.is_document_hit(h)
                || matches!(h.element.kind,ElementKind::Line|ElementKind::Path{..}|ElementKind::Image|ElementKind::Video|ElementKind::Audio|ElementKind::Embed) {
                return false;
            }
            project.page(h.page).ok().and_then(|p|p.size(h.size)).and_then(|s|s.document_source())
                .and_then(|code|code.layer_index().ok()).is_some_and(|index|
                    index.get(h.element.id).is_some_and(|entry| !matches!(entry.tag.as_str(),
                        "img"|"video"|"audio"|"canvas"|"iframe"|"object"|"embed"|"svg")))
        })
    }
    pub(super) fn fill_overlay_available(&self,hits:&[Hit])->bool{
        hits.iter().all(|h| h.editable) && self.fill_overlay_target_capable(hits)
    }
    fn fill_overlay_values(&self,hit:&Hit)->std::result::Result<Vec<FillOverlay>,String>{
        let project=self.session.project();
        let size=project.page(hit.page).ok().and_then(|p|p.size(hit.size)).ok_or("The layout no longer exists.")?;
        let code=size.document_source().ok_or("There is no document fill to edit.")?;
        if !code.css.contains("--desegnos-fill-overlay-") { return Ok(vec![]); }
        let geometry=self.photo_filter_geometry(hit)?;
        desegnos_core::read_fill_overlays_for_project(project, code, hit.element.id, f64::from(size.width), geometry.as_ref()).map_err(|e|e.to_string())
    }
    fn overlay_codes(&self,targets:&[Hit],id:Uuid,edit:&Edit)->std::result::Result<BTreeMap<(Uuid,Uuid),desegnos_core::PageCode>,String>{
        let mut changed=BTreeMap::new();
        let project=self.session.project();
        for hit in targets{
            if !self.fill_overlay_available(std::slice::from_ref(hit)) || self.request_locks_layer(hit.page,hit.size,hit.element.id){return Err("This fill cannot be edited.".into());}
            let size=project.page(hit.page).ok().and_then(|p|p.size(hit.size)).ok_or("The layout no longer exists.")?;
            let geometry=self.photo_filter_geometry(hit)?;
            let width=f64::from(size.width);
            let code=changed.entry((hit.page,hit.size)).or_insert_with(||self.code_for_layout(hit.page,hit.size));
            let current=desegnos_core::read_fill_overlays_for_project(project, &desegnos_core::SharedPageCode::new(code.clone()),hit.element.id,width,geometry.as_ref()).map_err(|e|e.to_string())?;
            if let Edit::Reorder(delta) = edit {
                desegnos_core::reorder_fill_overlay(project, code, hit.element.id, width, id, *delta, geometry.as_ref()).map_err(|e|e.to_string())?;
                continue;
            }
            let current=current.into_iter().find(|v|v.id==id);
            let next=match edit{
                Edit::Add=>Some(current.unwrap_or_else(||FillOverlay::new(id))),
                Edit::Remove=>{if current.is_none(){continue;}None},
                _=>{
                    let Some(mut value)=current else{continue;};
                    match edit{
                        Edit::Colour(hex,pin)=>{let value_text=pin.map(|id|format!("var(--colour-{id})")).unwrap_or_else(||hex.clone());value=value.with_colour(&value_text).map_err(|e|e.to_string())?;},
                        Edit::Alpha(p)=>value.alpha=(p.clamp(0.,100.)*100.).round()/10000.,
                        Edit::Image(url)=>value=value.with_image(url).map_err(|e|e.to_string())?,
                        _=>unreachable!(),
                    }
                    Some(value)
                }
            };
            desegnos_core::patch_fill_overlay_for_project(project, code, hit.element.id, width, id, next, geometry.as_ref()).map_err(|e|e.to_string())?;
        }
        changed.retain(|(page,size),code|self.code_for_layout(*page,*size)!=*code);
        Ok(changed)
    }
    fn change_overlay(&mut self,targets:&[Hit],id:Uuid,edit:Edit,cx:&mut Context<Self>){
        if self.properties_busy(){return;}
        match self.overlay_codes(targets,id,&edit){
            Ok(codes)=>{let commands=codes.into_iter().map(|((page_id,size_id),code)|Command::SetLayoutCode{page_id,size_id,code}).collect::<Vec<_>>();if !commands.is_empty(){self.execute(Command::EditBatch{commands,nudge:false},cx);}},
            Err(error)=>{self.error=Some(error);cx.notify();}
        }
    }
    pub(super) fn add_fill_overlay(&mut self,hits:&[Hit],cx:&mut Context<Self>){self.change_overlay(hits,Uuid::new_v4(),Edit::Add,cx);}
    fn preview_overlay(&self,targets:&[Hit],id:Uuid,edit:Edit)->Option<Project>{
        let codes=self.overlay_codes(targets,id,&edit).ok()?;
        let mut project=self.session.project().clone();
        for ((page_id,size_id),code) in codes{
            let layout=project.pages.iter_mut().find(|p|p.id==page_id)?.sizes.iter_mut().find(|s|s.id==size_id)?;
            *layout=layout.with_preview_code(code.into()).ok()?;
        }
        Some(project)
    }
    fn choose_overlay_image(&mut self,targets:Vec<Hit>,id:Uuid,cx:&mut Context<Self>){
        self.flush_properties(cx);
        let project=self.session.project().id;
        let picker=cx.prompt_for_paths(PathPromptOptions{files:true,directories:false,multiple:false,prompt:Some("Choose overlay image".into())});
        cx.spawn(async move|app,cx|{
            let Ok(Ok(Some(paths)))=picker.await else{return;};let Some(path)=paths.into_iter().next() else{return;};
            let result=cx.background_executor().spawn(async move{super::files::read_picture(&path)}).await;
            let _=app.update(cx,|s,cx|{
                if s.session.project().id!=project{return;}
                match result{Ok((uri,_,_))=>s.change_overlay(&targets,id,Edit::Image(uri),cx),Err(e)=>{s.error=Some(format!("Couldn't open that picture: {e}"));cx.notify();}}
            });
        }).detach();
    }
    pub(super) fn fill_overlay_rows(&mut self,hits:&[Hit],window:&mut Window,cx:&mut Context<Self>)->Div{
        let mut body=div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        if !self.fill_overlay_target_capable(hits){return body;}
        let rows=match hits.iter().map(|h|self.fill_overlay_values(h)).collect::<std::result::Result<Vec<_>,_>>(){Ok(rows)=>rows,Err(error)=>return body.child(div().text_xs().text_color(crate::theme::tokens(cx).muted).child(error))};
        let mut order=vec![];for list in &rows{for item in list{if !order.contains(&item.id){order.push(item.id);}}}
        let overlay_count = order.len();
        let busy=self.properties_busy();let t=crate::theme::tokens(cx);
        for (i,id) in order.into_iter().enumerate(){
            let samples=rows.iter().map(|row|row.iter().find(|v|v.id==id)).collect::<Vec<_>>();
            let Some(first)=samples.iter().flatten().next().copied() else{continue;};
            let same=samples.iter().all(|v|*v==Some(first));
            let key=format!("property-fill-overlay-{id}");
            let targets=hits.to_vec();
            let label=format!("Overlay {}",i+1);
            let remove=div().id(SharedString::from(format!("{key}-remove"))).tooltip(crate::ui::tip("Remove fill overlay"))
                .size(px(20.)).flex_none().flex().items_center().justify_center().rounded(px(crate::theme::RADIUS_SM)).border_1().border_color(rgba(0x00000000)).child(icon("close",10.,t.muted))
                .when(!busy,|d|{let targets=targets.clone();d.cursor_pointer().hover(move|d|d.bg(t.surface_muted)).focusable().tab_stop(true).focus(move|d|d.border_color(t.accent)).on_click(cx.listener(move|s,_,window,cx|{window.focus(&s.focus);s.change_overlay(&targets,id,Edit::Remove,cx);} ))});
            let mut row=div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
            if first.image().is_some(){
                let image=crate::ui::dock_action(SharedString::from(format!("{key}-image")),"Replace",cx).when(!busy,|d|{let targets=targets.clone();d.on_click(cx.listener(move|s,_,_,cx|s.choose_overlay_image(targets.clone(),id,cx)))});
                row=row.child(crate::ui::property_row(&label,None,image,px(124.),cx));
                let colour=crate::ui::dock_action(SharedString::from(format!("{key}-colour")),"Colour",cx).when(!busy,|d|{let targets=targets.clone();d.on_click(cx.listener(move|s,_,_,cx|s.change_overlay(&targets,id,Edit::Colour("#000000".into(),None),cx)))});
                row=row.child(colour);
            }else{
                let mut shown=first.colour().unwrap_or_else(||first.paint.clone());
                if let Some(pin)=shown.strip_prefix("var(--colour-").and_then(|s|s.strip_suffix(')')).and_then(|s|Uuid::parse_str(s).ok()){
                    if let Some(hit)=targets.first()
                        && let Some(value)=self.effective_pin_value(hit.page,hit.size,hit.element.id,pin,cx){shown=value;}
                }
                let colour=self.colour_field_preview(&key,&label,same.then_some(shown.as_str()),!same,"#000000",false,"fill",
                    {let targets=targets.clone();move|s,hex,pin,cx|if let Some(hex)=hex{s.change_overlay(&targets,id,Edit::Colour(hex,pin),cx)}},
                    {let targets=targets.clone();move|s,hex|s.preview_overlay(&targets,id,Edit::Colour(hex?,None))},window,cx);
                let image=crate::ui::dock_action(SharedString::from(format!("{key}-image")),"Image",cx).when(!busy,|d|{let targets=targets.clone();d.on_click(cx.listener(move|s,_,_,cx|s.choose_overlay_image(targets.clone(),id,cx)))});
                row=row.child(colour).child(image);
            }
            let alpha_key=format!("{key}-alpha");
            let alpha=samples.iter().all(|v|v.is_some_and(|v|v.alpha==first.alpha)).then_some(first.alpha*100.);
            row=row.child(self.field_number(&alpha_key,NumberFieldPrefix::Label("Alpha",None),Some("%"),alpha,"Mixed",
                {let targets=targets.clone();move|s,text,cx|if let Ok(value)=text.trim().parse::<f64>(){s.change_overlay(&targets,id,Edit::Alpha(value),cx)}},FieldRule::number(Some(0.),Some(100.)),window,cx));
            self.set_scrub_preview(&alpha_key,{let targets=targets.clone();move|s,v|s.preview_overlay(&targets,id,Edit::Alpha(v)).map(|p|(p,None))});
            let mut controls = div().flex().items_center().gap(px(1.)).flex_none();
            if overlay_count > 1 {
                if i > 0 {
                    let targets_up = targets.clone();
                    controls = controls.child(
                        div()
                            .id(SharedString::from(format!("{key}-up")))
                            .tooltip(crate::ui::tip("Move overlay up"))
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(crate::theme::RADIUS_SM))
                            .child(icon("chevron-up", 10., t.muted))
                            .when(!busy, |d| {
                                d.cursor_pointer()
                                    .hover(move |d| d.bg(t.surface_muted))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.change_overlay(&targets_up, id, Edit::Reorder(-1), cx);
                                    }))
                            }),
                    );
                }
                if i + 1 < overlay_count {
                    let targets_down = targets.clone();
                    controls = controls.child(
                        div()
                            .id(SharedString::from(format!("{key}-down")))
                            .tooltip(crate::ui::tip("Move overlay down"))
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(crate::theme::RADIUS_SM))
                            .child(icon("chevron-down", 10., t.muted))
                            .when(!busy, |d| {
                                d.cursor_pointer()
                                    .hover(move |d| d.bg(t.surface_muted))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.change_overlay(&targets_down, id, Edit::Reorder(1), cx);
                                    }))
                            }),
                    );
                }
            }
            controls = controls.child(remove);
            body=body.child(div().w_full().flex().items_start().gap_1().child(div().flex_1().min_w(px(0.)).child(row)).child(controls));
        }
        body
    }
}
