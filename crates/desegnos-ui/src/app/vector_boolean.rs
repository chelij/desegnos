use super::*;
use desegnos_core::{BooleanCombine,BooleanOperand,BooleanPaint};

impl AppView {
    pub(super) fn vector_combine_available(&self,hits:&[Hit])->bool{
        let Some(first)=hits.first() else{return false};
        (2..=32).contains(&hits.len())&&hits.iter().all(|h|
            h.page==first.page&&h.size==first.size&&h.parent==first.parent&&h.editable&&h.painted
            &&self.is_document_hit(h)&&!h.element.meta.document_icon&&h.element.link.is_none()
            &&h.element.image.is_none()&&h.element.url.is_none()&&h.element.children.is_empty()
            &&h.element.text.trim().is_empty()&&match &h.element.kind{
                ElementKind::Box|ElementKind::Ellipse=>true,
                ElementKind::Path{path}=>path.closed,
                _=>false,
            })
    }
    pub(super) fn combine_vectors(&mut self,op:BooleanCombine,cx:&mut Context<Self>){
        let hits=self.selection();
        if !self.vector_combine_available(&hits){self.set_notice("Select unlocked closed sibling shapes.",false,cx);return;}
        if self.properties_busy()||hits.iter().any(|h|self.request_locks_layer(h.page,h.size,h.element.id)){return}
        let page=hits[0].page;let size=hits[0].size;
        let result_id=Uuid::new_v4();
        let result=(||->std::result::Result<_,String>{
            let project = self.session.project();
            let layout=project.page(page).map_err(|e|e.to_string())?.size(size).ok_or("The layout no longer exists.")?;
            let code=layout.document_source().ok_or("The shapes need a document layout.")?;
            let width=layout.width as f64;
            let lens=desegnos_core::CascadeLens::for_project(project,code,width);
            let origin=self.cef_canvas.live_quad((page,size),hits[0].element.id).and_then(|q|q.containing_origin)
                .ok_or("Combine absolutely positioned sibling shapes in one compatible parent.")?;
            let mut ordered=Vec::new();
            for hit in &hits {
                let id=hit.element.id;
                if self.cef_canvas.has_unmeasurable_animation((page,size),id){return Err("Pause or remove the shape animation before combining.".into())}
                let q=self.cef_canvas.live_quad((page,size),id).ok_or("Wait for the rendered shape bounds.")?;
                if !q.basis_exact||q.containing_origin.is_none_or(|p|(p.0-origin.0).abs()+(p.1-origin.1).abs()>0.001)
                    ||q.matrix[..4].iter().zip(q.self_linear).any(|(a,b)|(a-b).abs()>0.001){
                    return Err("Make both shapes absolute in the same untransformed positioning parent.".into())
                }
                let mut matrix=q.matrix;matrix[4]-=origin.0;matrix[5]-=origin.1;
                let z=lens.get(id,desegnos_core::CascadeState::Default,"z-index").and_then(|d|d.resolved_value.parse::<i32>().ok()).unwrap_or_default();
                ordered.push((z,q.paint_rank,hit,BooleanOperand{id,local_size:[q.local_size.0,q.local_size.1],matrix}));
            }
            ordered.sort_by_key(|(z,rank,_,_)|(*z,*rank));
            let (z,_,bottom,_)=ordered[0];
            let style=&bottom.element.style;
            let pin=|id:Uuid|format!("var(--colour-{id})");
            let fill=style.references.fill.map(pin).or_else(||style.fill.clone()).unwrap_or_else(||"none".into());
            let stroke=style.references.stroke.map(pin).or_else(||style.stroke.color.clone());
            let paint=BooleanPaint{fill,stroke,stroke_width:style.stroke.width,opacity:style.opacity,z_index:z};
            let operands=ordered.into_iter().map(|(_,_,_,operand)|operand).collect::<Vec<_>>();
            let draft=desegnos_core::combine_document_vectors(code,&operands,result_id,op,&paint,width).map_err(|e|e.to_string())?;
            Ok(desegnos_core::document_vector_command(page,size,code,draft))
        })();
        match result {
            Ok(command)=>{if self.execute_edit_commands(vec![command],cx){self.replace_selected(Some((page,result_id,size)));}},
            Err(error)=>self.set_notice(&error,false,cx),
        }
    }
}
