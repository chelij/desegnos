//! Reversible Appearance paint modifiers backed by document CSS/DOM.
use super::*;

impl AppView {
    fn mask_document_code(&self,hit:&Hit)->Option<&desegnos_core::PageCode>{
        self.session.project().page(hit.page).ok()?.size(hit.size)?.document_source().map(|s|&**s)
    }
    pub(super) fn text_clip_available(&self,hits:&[Hit])->bool{
        !hits.is_empty()&&hits.iter().all(|hit|hit.editable&&self.is_document_hit(hit)&&hit.element.kind==ElementKind::Text)
    }
    pub(super) fn text_clip_active(&self,hits:&[Hit])->bool{
        hits.iter().any(|hit|self.mask_document_code(hit).is_some_and(|code|desegnos_core::has_text_clip(code,hit.element.id)))
    }
    pub(super) fn change_text_clip(&mut self,targets:&[Hit],enabled:bool,cx:&mut Context<Self>){
        if self.properties_busy(){return;}
        let result=(||->std::result::Result<Vec<Command>,String>{
            let mut drafts=BTreeMap::new();
            for hit in targets{
                if !self.text_clip_available(std::slice::from_ref(hit))||self.request_locks_layer(hit.page,hit.size,hit.element.id){return Err("Choose unlocked text layers.".into());}
                let width=self.session.project().page(hit.page).ok().and_then(|p|p.size(hit.size)).ok_or("The layout no longer exists.")?.width as f64;
                let code=drafts.entry((hit.page,hit.size)).or_insert_with(||self.code_for_layout(hit.page,hit.size));
                *code=desegnos_core::set_text_clip(code,hit.element.id,width,enabled).map_err(|e|e.to_string())?;
            }
            Ok(drafts.into_iter().filter(|((p,s),c)|self.code_for_layout(*p,*s)!=*c).map(|((page_id,size_id),code)|Command::SetLayoutCode{page_id,size_id,code}).collect())
        })();
        match result{Ok(commands) if !commands.is_empty()=>{self.execute_edit_commands(commands,cx);},Ok(_)=>{},Err(e)=>{self.set_notice(&e,false,cx);}}
    }
    pub(super) fn is_mask_frame(&self,hit:&Hit)->bool{
        self.session.project().page(hit.page).ok().and_then(|p|p.size(hit.size))
            .and_then(|layout|layout.document_source())
            .and_then(|code|code.layer_index().ok())
            .is_some_and(|index|index.get(hit.element.id).is_some_and(|entry|entry.mask_frame))
    }
    pub(super) fn mask_group_active(&self,hits:&[Hit])->bool{
        hits.len()==1&&self.is_mask_frame(&hits[0])
    }
    fn front_mask(&self,hits:&[Hit])->Option<Hit>{
        let first=hits.first()?;
        if hits.len()<2||!hits.iter().all(|h|h.editable&&self.is_document_hit(h)&&h.page==first.page&&h.size==first.size&&h.parent==first.parent){return None;}
        let layout=self.session.project().page(first.page).ok()?.size(first.size)?;
        let index=layout.document_source()?.layer_index().ok()?;
        let top=index.document_order().iter().rev().find_map(|id|hits.iter().find(|h|h.element.id==*id))?;
        matches!(top.element.kind,ElementKind::Box|ElementKind::Ellipse|ElementKind::Path{..})
            .then(||top.clone())
    }
    pub(super) fn shape_mask_available(&self,hits:&[Hit])->bool{self.front_mask(hits).is_some()}
    /// Actual untransformed CSS border boxes in an identity destination
    /// containing block. Measured shift includes rotate/scale/translate and
    /// transform-origin. Groups retain the authored transform after reparent.
    pub(super) fn mask_document_rects(&self,hits:&[Hit],release_group:Option<Uuid>)->Option<BTreeMap<Uuid,Rect>>{
        let first=hits.first()?;
        if !hits.iter().all(|h|h.page==first.page&&h.size==first.size&&h.editable&&self.is_document_hit(h)){return None;}
        let artboard=(first.page,first.size);
        let current=self.cef_canvas.live_quad(artboard,first.element.id)?.containing_origin?;
        let origin=if let Some(group)=release_group{
            self.cef_canvas.live_quad(artboard,group)?.containing_origin?
        }else{current};
        hits.iter().map(|h|{
            let q=self.cef_canvas.live_quad(artboard,h.element.id)?;
            if !q.basis_exact||q.containing_origin.is_none_or(|p|(p.0-current.0).abs()>0.001||(p.1-current.1).abs()>0.001){return None;}
            // Reject nonidentity ancestor transform, rather than subtracting
            // the element-local shift from a different coordinate basis.
            if q.matrix[..4].iter().zip(q.self_linear).any(|(a,b)|(a-b).abs()>0.001){return None;}
            let (dx,dy)=q.own_origin_shift?;
            Some((h.element.id,Rect{x:q.matrix[4]-dx-origin.0,y:q.matrix[5]-dy-origin.1,width:q.local_size.0,height:q.local_size.1}))
        }).collect()
    }
    pub(super) fn apply_shape_mask(&mut self,hits:&[Hit],cx:&mut Context<Self>){
        let Some(mask)=self.front_mask(hits)else{return;};
        if self.properties_busy()||hits.iter().any(|h|self.request_locks_layer(h.page,h.size,h.element.id)){return;}
        if hits.iter().any(|h|self.cef_canvas.has_unmeasurable_animation((h.page,h.size),h.element.id)){
            self.set_notice("Pause or remove the layer animation in Code before masking.",false,cx);return;
        }
        let Some(mask_quad)=self.cef_canvas.live_quad((mask.page,mask.size),mask.element.id)else{
            self.set_notice("Wait for the mask's rendered bounds.",false,cx);return;
        };
        let Some(layout)=self.session.project().page(mask.page).ok().and_then(|p|p.size(mask.size))else{return;};
        let Some(code)=layout.document_source()else{return;};
        let untransformed=Rect{x:0.,y:0.,width:mask_quad.local_size.0,height:mask_quad.local_size.1};
        let vector=match desegnos_core::document_mask_vector(code,mask.element.id,untransformed,layout.width as f64){
            Ok(value)=>value,Err(error)=>{self.set_notice(&error.to_string(),false,cx);return;}
        };
        let Some(rects)=self.mask_document_rects(hits,None)else{
            self.set_notice("Masking needs measurable absolute siblings in one containing block. Flow, fixed or unsupported transformed parents need Code.",false,cx);return;
        };
        if !mask.element.children.is_empty()||mask.element.style.clip_path.is_some()||!mask.painted{
            self.set_notice("Choose a plain visible closed shape on top of the content.",false,cx);return;
        }
        let mut path=if let Some(path)=vector{path}else{match &mask.element.kind{
            ElementKind::Box|ElementKind::Ellipse=>{
                match desegnos_core::document_mask_rectangle(code,mask.element.id,layout.width as f64,rects[&mask.element.id],mask.element.kind==ElementKind::Ellipse){
                    Ok(path)=>path,Err(error)=>{self.set_notice(&error.to_string(),false,cx);return;}
                }
            },
            _=>{self.set_notice("Close the vector path before using it as a mask.",false,cx);return;}
        }};
        // Normalize the source contour against its exact measured painted
        // quad AABB. A rotated/scaled shape becomes a rotated clip contour,
        // while its untouched source is still restorable on release.
        let aabb=mask_quad.aabb();
        if aabb.width<=0.001||aabb.height<=0.001{return;}
        let map=|x:f64,y:f64|{
            let (x,y)=mask_quad.map_local_point(x*mask_quad.local_size.0,y*mask_quad.local_size.1);
            [(x-aabb.x)/aabb.width,(y-aabb.y)/aabb.height]
        };
        for node in &mut path.nodes{
            let [x,y]=map(node.x,node.y);node.x=x;node.y=y;
            node.in_handle=node.in_handle.map(|[x,y]|map(x,y));
            node.out_handle=node.out_handle.map(|[x,y]|map(x,y));
        }
        let base=rects[&mask.element.id];
        let (dx,dy)=mask_quad.own_origin_shift.unwrap_or_default();
        let bounds=Rect{x:base.x+dx+aabb.x-mask_quad.matrix[4],y:base.y+dy+aabb.y-mask_quad.matrix[5],width:aabb.width,height:aabb.height};
        let group_id=Uuid::new_v4();let (page_id,size_id)=(mask.page,mask.size);
        if self.execute_edit_commands(vec![Command::StructureDocumentLayers{page_id,size_id,edit:desegnos_core::DocumentStructure::Mask{group_id,mask_id:mask.element.id,bounds,rects,path}}],cx){
            self.replace_selected(Some((page_id,group_id,size_id)));
        }
    }
    pub(super) fn mask_modifier_row(&mut self,hits:&[Hit],group:bool,cx:&mut Context<Self>)->Div{
        let targets=hits.to_vec();let busy=self.properties_busy();let t=crate::theme::tokens(cx);
        let label=if group{"Use as mask"}else{"Clip to text"};
        let mut row=div().w_full().flex().items_center().gap(px(crate::theme::SPACE_2))
            .child(div().id(if group{"property-mask-label"}else{"property-text-clip-label"}).flex_1().min_w(px(0.)).child(label)
                .when(group,|d|d.tooltip(crate::ui::tip("Ctrl-click the content to reframe it inside the mask"))));
        if group{
            let hit=&hits[0];let target=(hit.page,hit.element.id,hit.size);
            let edit=crate::ui::dock_action("property-mask-edit","Edit clip",cx).when(!busy,|btn|btn.on_click(cx.listener(move|s,_,_,cx|s.begin_vector_node_edit(target,true,cx))));
            row=row.child(edit);
        }
        row.child(div().id(if group{"property-mask-remove"}else{"property-text-clip-remove"})
            .tooltip(crate::ui::tip(if group{"Release mask and restore the shape"}else{"Restore normal text colour"}))
            .size(px(20.)).flex_none().flex().items_center().justify_center().rounded(px(crate::theme::RADIUS_SM))
            .border_1().border_color(rgba(0x00000000)).child(icon("close",10.,t.muted))
            .when(!busy,|d|d.cursor_pointer().hover(move|d|d.bg(t.surface_muted)).focusable().tab_stop(true)
                .focus(move|d|d.border_color(t.accent)).on_click(cx.listener(move|s,_,window,cx|{
                    window.focus(&s.focus);
                    if group{
                        s.cancel_vector_edit(cx);
                        let h=&targets[0];
                        if h.element.children.is_empty(){
                            let code=s.code_for_layout(h.page,h.size);
                            match desegnos_core::release_shape_mask(&code,h.element.id){
                                Ok(code)=>{s.execute_edit_commands(vec![Command::SetLayoutCode{page_id:h.page,size_id:h.size,code}],cx);},
                                Err(e)=>{s.set_notice(&e.to_string(),false,cx);}
                            }
                        }else{s.ungroup_selection(cx);}
                    }else{s.change_text_clip(&targets,false,cx);}
                }))))
    }
}
