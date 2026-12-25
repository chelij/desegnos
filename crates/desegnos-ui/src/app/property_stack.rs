//! Contextual Stack child positioning. The live browser supplies the
//! conversion from flow coordinates to its absolute containing block.
use super::*;
use super::property_fields::{FieldRule,NumberFieldPrefix};
use desegnos_core::{CascadeLens, CascadeState, CascadeWriter, StackPin, stack_modifier_parent};

impl AppView {
    pub(super) fn stack_modifier_active(&self, hit: &Hit) -> bool {
        self.session.project().page(hit.page).ok()
            .and_then(|page| page.size(hit.size))
            .and_then(|layout| layout.document_source())
            .is_some_and(|code| stack_modifier_parent(&code.css, hit.element.id).is_some())
    }

    pub(super) fn can_add_ignore_stack(&self, hit: &Hit) -> bool {
        if !self.is_document_hit(hit) || self.width_preview.is_some() || !hit.editable
            || self.stack_modifier_active(hit) { return false; }
        let project = self.session.project();
        let Some(layout) = project.page(hit.page).ok().and_then(|p|p.size(hit.size)) else {return false};
        let Some(code) = layout.document_source() else {return false};
        let Some(parent) = code.layer_index().ok().and_then(|idx|idx.get(hit.element.id)?.dom_parent) else {return false};
        let map = self.cef_canvas.inspected_document((hit.page,hit.size),hit.element.id,project.revision)
            .and_then(|_| self.cef_canvas.inspected_style((hit.page,hit.size),hit.element.id));
        let measured = |key:&str| map.and_then(|m|m.get(&format!("--desegnos-inspected-layout-{key}"))).map(String::as_str);
        let flex = |s: &str| matches!(s,"flex"|"inline-flex"|"block flex"|"inline flex");
        if let Some(display) = measured("parent-display") {
            return flex(display) && measured("parent-id").and_then(|v|Uuid::parse_str(v).ok()) == Some(parent)
                && matches!(measured("position"),Some("static"|"relative"))
                && !matches!(measured("display"),Some("none"|"contents"));
        }
        let lens = CascadeLens::from_shared(code,f64::from(layout.width));
        lens.get(parent,CascadeState::Default,"display").is_some_and(|d|flex(&d.resolved_value))
            && lens.get(hit.element.id,CascadeState::Default,"position").is_none_or(|d|matches!(d.resolved_value.as_str(),"static"|"relative"))
    }

    pub(super) fn stack_modifier_field(&mut self, hit: &Hit, cx: &mut Context<Self>) -> Div {
        let t=crate::theme::tokens(cx);
        let target=hit.clone();
        let busy=self.properties_busy();
        div().flex().items_center().justify_between()
            .text_size(px(crate::theme::TEXT_XS)).text_color(t.muted).child("Ignore Stack")
            .child(div().id("property-ignore-stack-remove")
                .tooltip(crate::ui::tip("Return to Stack flow"))
                .w(px(20.)).h(px(20.)).flex().items_center().justify_center()
                .rounded(px(crate::theme::RADIUS_SM)).border_1().border_color(rgba(0x00000000))
                .hover(move |s|s.bg(t.surface_muted)).child(icon("close",10.,t.muted))
                .when(!busy,|el|{
                    el.cursor_pointer().focusable().tab_stop(true)
                        .focus(move |s|s.border_color(t.accent))
                        .on_click(cx.listener(move |s,_,_,cx|{
                            s.remove_ignore_stack(&target,cx);
                        }))
                }))
    }

    pub(super) fn add_ignore_stack(&mut self, hit: &Hit, cx:&mut Context<Self>) {
        if !self.can_add_ignore_stack(hit) {return;}
        let project=self.session.project();
        let Some(layout)=project.page(hit.page).ok().and_then(|p|p.size(hit.size)) else {return;};
        let Some(source)=layout.document_source() else {return;};
        let Some(parent)=source.layer_index().ok().and_then(|idx|idx.get(hit.element.id)?.dom_parent) else {return;};
        let width=f64::from(layout.width);
        let map=self.cef_canvas.inspected_document((hit.page,hit.size),hit.element.id,project.revision)
            .and_then(|_|self.cef_canvas.inspected_style((hit.page,hit.size),hit.element.id));
        let Some(raw)=map.and_then(|m|m.get("--desegnos-inspected-layout-stack-pin")) else {
            self.error=Some("Wait for the Stack layout to finish measuring, then try again.".into());cx.notify();return;
        };
        let pin:StackPin=match serde_json::from_str(raw) {
            Ok(pin)=>pin,
            Err(_)=>{self.error=Some(raw.clone());cx.notify();return;}
        };
        let geometry=self.cef_canvas.inspected_containers((hit.page,hit.size),hit.element.id,project.revision);
        let mut code=self.code_for_layout(hit.page,hit.size);
        match CascadeWriter::ignore_stack(&mut code,hit.element.id,parent,width,pin,geometry) {
            Ok(())=>self.commit_layout_modifier(hit.page,hit.size,code,cx),
            Err(e)=>{self.error=Some(e.to_string());cx.notify();}
        }
    }

    fn remove_ignore_stack(&mut self, hit:&Hit,cx:&mut Context<Self>) {
        if !self.stack_modifier_active(hit) {return;}
        let mut code=self.code_for_layout(hit.page,hit.size);
        match CascadeWriter::remove_ignore_stack(&mut code,hit.element.id) {
            Ok(())=>self.commit_layout_modifier(hit.page,hit.size,code,cx),
            Err(e)=>{self.error=Some(e.to_string());cx.notify();}
        }
    }
}

#[derive(Clone)]
pub(super) enum StackReorder {
    Blocked(String),
    Ready { revision:u64, page:Uuid, size:Uuid, parent:Uuid, child:Uuid,
        before:Vec<Uuid>, visible:Vec<Uuid>, parent_quad:super::scene_quad::SceneQuad,
        row:bool, slots:Vec<StackSlot> },
}
#[derive(Clone)]
pub(super) struct StackSlot {
    after:Vec<Uuid>,
    main:f64,
    cross:(f64,f64),
}
fn stack_local(quad:&super::scene_quad::SceneQuad,p:(f64,f64))->Option<(f64,f64)>{
    let [a,b,c,d,e,f]=quad.matrix;let det=a*d-b*c;
    if det.abs()<1e-9{return None}
    Some(((d*(p.0-e)-c*(p.1-f))/det,(-b*(p.0-e)+a*(p.1-f))/det))
}
impl StackReorder{
    fn slot(&self,world:(f64,f64))->Option<&StackSlot>{
        let Self::Ready{parent_quad,row,slots,..}=self else{return None};
        let (x,y)=stack_local(parent_quad,world)?;
        let (main,cross)=if *row{(x,y)}else{(y,x)};
        // Cross-line proximity matters first. On one row/column, the
        // insertion edges remain stable regardless of pointer motion across
        // the child's other axis.
        let score=|s:&StackSlot|{
            let cross_distance=(s.cross.0-cross).max(cross-s.cross.1).max(0.);
            cross_distance*cross_distance+(main-s.main)*(main-s.main)
        };
        slots.iter().min_by(|a,b|score(a).total_cmp(&score(b)))
    }
    pub(super) fn line(&self,world:(f64,f64))->Option<((f64,f64),(f64,f64))>{
        let Self::Ready{parent_quad,row,..}=self else{return None};
        let slot=self.slot(world)?;
        let p=|cross|if *row{parent_quad.map_local_point(slot.main,cross)}else{parent_quad.map_local_point(cross,slot.main)};
        Some((p(slot.cross.0),p(slot.cross.1)))
    }
}
impl AppView{
    pub(super) fn stack_gap_field(&mut self,hit:&Hit,window:&mut Window,cx:&mut Context<Self>)->Option<Div>{
        let project=self.session.project();
        let layout=project.page(hit.page).ok()?.size(hit.size)?;
        let source=layout.document_source()?;
        let flow=self.cef_canvas.stack_flow((hit.page,hit.size),hit.element.id,project.revision);
        if flow.is_none()&&!matches!(hit.element.layout,desegnos_core::ElementLayout::Stack{..}){return None;}
        let gap=desegnos_core::negative_stack_gap(&source.css,hit.element.id).or_else(||{
            let f=flow?;
            let value=|s:&str|if s=="normal"{Some(0.)}else{s.trim_end_matches("px").parse::<f64>().ok()};
            let [a,b]=&f.gap;
            if value(a)==value(b){value(a)}else{None}
        });
        let target=hit.clone();
        let field=self.field_number("property-stack-gap",NumberFieldPrefix::Label("Gap",None),Some("px"),gap,"Mixed",
            move|s,v,cx|{let Some(n)=super::properties::number(v)else{return};s.set_stack_gap(&target,n,cx);},
            FieldRule::number(Some(-100000.),Some(100000.)),window,cx);
        Some(div().w_full().child(field))
    }
    pub(super) fn set_stack_gap(&mut self,hit:&Hit,n:f64,cx:&mut Context<Self>){
        let project=self.session.project();
        let Some(layout)=project.page(hit.page).ok().and_then(|p|p.size(hit.size))else{return};
        let width=f64::from(layout.width);
        let Some(flow)=self.cef_canvas.stack_flow((hit.page,hit.size),hit.element.id,project.revision).cloned()else{
            self.set_notice("Wait for the Stack to finish measuring, then change Gap.",false,cx);return;
        };
        if self.request_locks_layer(hit.page,hit.size,hit.element.id)||!hit.editable{return}
        let mut code=self.code_for_layout(hit.page,hit.size);
        match desegnos_core::CascadeWriter::set_stack_gap(&mut code,hit.element.id,width,n,&flow){
            Ok(())=>self.commit_layout_modifier(hit.page,hit.size,code,cx),
            Err(e)=>self.set_notice(&e.to_string(),false,cx),
        }
    }

    pub(super) fn plan_stack_reorder(&self,hit:&Hit)->Option<StackReorder>{
        let project=self.session.project();
        let layout=project.page(hit.page).ok()?.size(hit.size)?;
        let source=layout.document_source()?;
        let index=source.layer_index().ok()?;
        let parent=index.get(hit.element.id)?.dom_parent?;
        let blocked=|message:&str|Some(StackReorder::Blocked(message.to_owned()));
        let Some(flow)=self.cef_canvas.stack_flow((hit.page,hit.size),parent,project.revision)else{
            if self.hit_for_target((hit.page,parent,hit.size)).is_some_and(|p|matches!(p.element.layout,desegnos_core::ElementLayout::Stack{..}))
                && source.layer_index().ok().is_some_and(|_|{
                    let lens=CascadeLens::from_shared(source,f64::from(layout.width));
                    lens.get(hit.element.id,CascadeState::Default,"position").is_none_or(|d|matches!(d.resolved_value.as_str(),"static"|"relative"))
                }){return blocked("Wait for the Stack layout to finish measuring, then drag again.");}
            return None;
        };
        if flow.excluded.contains(&hit.element.id){return None;}
        if flow.unsupported||flow.writing_mode!="horizontal-tb"{
            return blocked("Drag-reorder needs direct, tagged Stack children. Edit this Stack in Code.");
        }
        let child=hit.element.id;
        if !flow.children.iter().any(|c|c.id==child){return None;}
        if flow.children.iter().any(|c|c.order!=flow.children[0].order){
            return blocked("CSS order controls this Stack. Make the children share the same order in Code before drag-reordering.");
        }
        if flow.children.len()<2{return blocked("This Stack has no other flow child to reorder.");}
        if self.request_locks_layer(hit.page,hit.size,parent)||flow.children.iter().any(|c|self.request_locks_layer(hit.page,hit.size,c.id)){
            return blocked("Wait for the request to finish before reordering this Stack.");
        }
        let before=index.get(parent)?.children.clone();
        let visible=flow.children.iter().map(|c|c.id).collect::<Vec<_>>();
        if visible.iter().any(|id|!before.contains(id))||before.iter().any(|id|index.get(*id).and_then(|n|n.dom_parent)!=Some(parent)){
            return blocked("Drag-reorder needs direct Stack children without untagged wrappers.");
        }
        let Some(parent_quad)=self.cef_canvas.live_quad((hit.page,hit.size),parent).filter(|q|q.basis_exact)else{
            return blocked("Wait for a measurable Stack frame before drag-reordering.");
        };
        let row=flow.row();let reverse=flow.reversed();
        let mut boxes=Vec::new();
        for id in &visible{
            if *id==child{continue}
            let Some(quad)=self.cef_canvas.live_quad((hit.page,hit.size),*id).filter(|q|q.basis_exact)else{
                return blocked("A Stack child has no stable layout bounds. Finish its animation before drag-reordering.");
            };
            let pts=quad.corners.iter().filter_map(|p|stack_local(&parent_quad,*p)).collect::<Vec<_>>();
            if pts.len()!=4{return blocked("This Stack transform cannot be measured accurately.");}
            let (mut lo,mut hi,mut ca,mut cb)=(f64::INFINITY,f64::NEG_INFINITY,f64::INFINITY,f64::NEG_INFINITY);
            for (x,y) in pts{let (m,c)=if row{(x,y)}else{(y,x)};lo=lo.min(m);hi=hi.max(m);ca=ca.min(c);cb=cb.max(c);}
            boxes.push((*id,lo,hi,ca,cb));
        }
        let remaining=before.iter().copied().filter(|id|*id!=child).collect::<Vec<_>>();
        let mut slots=vec![];
        for (i,&(id,lo,hi,ca,cb)) in boxes.iter().enumerate(){
            let make=|at:usize,main:f64,cross:(f64,f64)|{
                let mut after=remaining.clone();
                after.insert(at,child);
                StackSlot{after,main,cross}
            };
            let index=remaining.iter().position(|x|*x==id)?;
            let near=if reverse{hi}else{lo};let far=if reverse{lo}else{hi};
            let same_line=|a:&(Uuid,f64,f64,f64,f64)|flow.wrap=="nowrap"||(a.4.min(cb)-a.3.max(ca))>0.5;
            if let Some(prev)=i.checked_sub(1).and_then(|p|boxes.get(p)).filter(|p|same_line(p)){
                // Inter-item midpoint is stable even for negative gaps.
                let edge=if reverse{prev.1}else{prev.2};
                slots.push(make(index,(edge+near)/2.,(ca.min(prev.3),cb.max(prev.4))));
            }else{slots.push(make(index,near,(ca,cb)));}
            if boxes.get(i+1).is_none_or(|next|!same_line(next)){
                slots.push(make(index+1,far,(ca,cb)));
            }
        }
        Some(StackReorder::Ready{revision:project.revision,page:hit.page,size:hit.size,parent,child,before,visible,parent_quad,row,slots})
    }

    pub(super) fn finish_stack_reorder(&mut self,plan:&StackReorder,world:(f64,f64),cx:&mut Context<Self>){
        if let StackReorder::Blocked(message)=plan{self.set_notice(message,false,cx);return}
        let StackReorder::Ready{revision,page,size,parent,child,before,visible,..}=plan else{return};
        if self.session.project().revision!=*revision{self.set_notice("The Stack changed during the drag. Try again.",false,cx);return;}
        let Some(slot)=plan.slot(world)else{return};
        if slot.after.iter().filter(|id|visible.contains(id)).eq(before.iter().filter(|id|visible.contains(id))){return;}
        self.execute(Command::ReorderDocumentLayers{orders:vec![desegnos_core::DocumentSiblingOrder{
            page_id:*page,size_id:*size,parent:Some(*parent),before:before.clone(),after:slot.after.clone(),moving:vec![*child],
        }]},cx);
    }
}

impl AppView{
    pub(super) fn stack_gap_compensated(&self,hit:&Hit)->bool{
        self.session.project().page(hit.page).ok().and_then(|p|p.size(hit.size)).and_then(|l|l.document_source())
            .is_some_and(|c|!desegnos_core::negative_stack_gap_padding_sides(&c.css,hit.element.id).is_empty())
    }
    pub(super) fn stack_effective_padding(&self,hit:&Hit)->Option<desegnos_core::ElementPadding>{
        let project=self.session.project();let code=project.page(hit.page).ok()?.size(hit.size)?.document_source()?;
        let gap=desegnos_core::negative_stack_gap(&code.css,hit.element.id)?;
        let sides=desegnos_core::negative_stack_gap_padding_sides(&code.css,hit.element.id);
        if sides.is_empty(){return None;}
        let flow=self.cef_canvas.stack_flow((hit.page,hit.size),hit.element.id,project.revision)?;
        let mut values=[0.;4];
        for (side,value) in values.iter_mut().enumerate(){
            *value=flow.padding[side].trim_end_matches("px").parse::<f64>().ok()?+if sides.contains(&side){gap}else{0.};
            *value=value.max(0.);
        }
        Some(desegnos_core::ElementPadding{top:values[0],right:values[1],bottom:values[2],left:values[3]})
    }
    pub(super) fn plan_stack_padding(&self,hit:&Hit,change:impl Fn(desegnos_core::ElementPadding)->desegnos_core::ElementPadding)
        ->desegnos_core::Result<desegnos_core::PageCode>{
        let err=||desegnos_core::Error("Wait for the overlapping Stack to finish measuring, then edit Padding.".into());
        let project=self.session.project();
        let width=f64::from(project.page(hit.page)?.size(hit.size).ok_or_else(err)?.width);
        let flow=self.cef_canvas.stack_flow((hit.page,hit.size),hit.element.id,project.revision).ok_or_else(err)?;
        let before=self.stack_effective_padding(hit).ok_or_else(err)?;
        let after=change(before);
        after.validate()?;
        let old=[before.top,before.right,before.bottom,before.left];
        let new=[after.top,after.right,after.bottom,after.left];
        let edits=["padding-top","padding-right","padding-bottom","padding-left"].into_iter().enumerate()
            .filter(|(i,_)|(old[*i]-new[*i]).abs()>1e-6)
            .map(|(i,p)|(p.to_owned(),format!("{}px",new[i]))).collect::<Vec<_>>();
        let mut code=self.code_for_layout(hit.page,hit.size);
        if !edits.is_empty(){desegnos_core::CascadeWriter::edit_wrapped_stack_padding(&mut code,hit.element.id,width,flow,&edits)?;}
        Ok(code)
    }
    pub(super) fn preview_stack_padding(&self,hit:&Hit,change:impl Fn(desegnos_core::ElementPadding)->desegnos_core::ElementPadding)->Option<(Project,Option<Uuid>)>{
        let code=self.plan_stack_padding(hit,change).ok()?;
        Some((Self::preview_project(self.session.project(),vec![Command::SetLayoutCode{page_id:hit.page,size_id:hit.size,code}])?,Some(hit.page)))
    }
}
