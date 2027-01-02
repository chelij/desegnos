use super::*;
use super::property_fields::{FieldRule,NumberFieldPrefix,LabeledText};
use desegnos_core::{DocumentStrokeEdit,DocumentStrokeGeometry};

impl AppView{
    pub(super) fn stroke_values(&self,hit:&Hit)->Option<DocumentStrokeGeometry>{
        let size=self.session.project().page(hit.page).ok()?.size(hit.size)?;
        let code=size.document_source()?;
        desegnos_core::document_stroke_geometry_for_width(code,hit.element.id,f64::from(size.width))
    }
    pub(super) fn authored_stroke_row(label:&str,key:&'static str,value:Option<String>,cx:&Context<Self>)->Div{
        let t=crate::theme::tokens(cx);
        crate::ui::property_row(label,None,
            div().id(key).min_h(px(crate::theme::PROPS_FIELD)).flex().flex_col().justify_center()
                .text_size(px(crate::theme::TEXT_XS)).text_color(t.muted)
                .child("Authored CSS").when_some(value,|row,value|row.child(div().text_color(t.text).child(value)))
                .tooltip(crate::ui::tip("This property is controlled by authored CSS. Edit it in Code.")),
            px(92.),cx)
    }
    fn edit_document_stroke(&mut self,hits:&[Hit],edit:DocumentStrokeEdit<'_>,cx:&mut Context<Self>){
        if self.properties_busy(){return;}
        let result=(||->std::result::Result<Vec<Command>,String>{
            let mut drafts=BTreeMap::new();
            for hit in hits{
                if !hit.editable||!self.is_document_hit(hit)||self.request_locks_layer(hit.page,hit.size,hit.element.id){return Err("Choose unlocked stroke layers.".into());}
                let size=self.session.project().page(hit.page).ok().and_then(|p|p.size(hit.size)).ok_or("The layout no longer exists.")?;
                let rect=self.unrotated_world_rect_for(hit);
                let code=drafts.entry((hit.page,hit.size)).or_insert_with(||self.code_for_layout(hit.page,hit.size));
                *code=desegnos_core::set_document_stroke(code,hit.element.id,f64::from(size.width),rect,edit).map_err(|e|e.to_string())?;
            }
            Ok(drafts.into_iter().filter(|((p,s),c)|self.code_for_layout(*p,*s)!=*c).map(|((page_id,size_id),code)|Command::SetLayoutCode{page_id,size_id,code}).collect())
        })();
        match result{
            Ok(commands) if !commands.is_empty()=>self.execute(Command::EditBatch{commands,nudge:false},cx),
            Ok(_)=>{},Err(e)=>{self.set_notice(&e,false,cx);}
        }
    }
    pub(super) fn stroke_geometry_rows(&mut self,hits:&[Hit],values:&[DocumentStrokeGeometry],window:&mut Window,cx:&mut Context<Self>)->Div{
        let mut body=div().w_full().flex().flex_col().gap(px(crate::theme::PROPS_ROW));
        let Some(first)=values.first()else{return body;};
        let same=|f:fn(&DocumentStrokeGeometry)->&str| values.iter().all(|v|f(v)==f(first)).then(||f(first));
        let authored=|properties:&[&str]|values.iter().any(|v|v.authored_owns(properties));
        let authored_row=|label:&str,key:&'static str,cx:&Context<Self>|Self::authored_stroke_row(label,key,None,cx);
        let vector=values.iter().all(|v|v.vector);
        let boxes=values.iter().all(|v|!v.vector);
        if boxes||vector&&values.iter().all(|v|v.closed){
            let targets=hits.to_vec();
            let partial_box_sides = boxes && hits.iter().any(|h| !self.box_border_sides(h).is_all());
            if authored(&["align","stroke","stroke-width","fill","opacity","fill-opacity","clip-path","mask","d","transform"]){
                body=body.child(authored_row("Align","property-stroke-align-authored",cx));
            }else if partial_box_sides{
                let t=crate::theme::tokens(cx);
                body=body.child(crate::ui::property_row("Align",None,
                    div().id("property-stroke-align-partial").min_h(px(crate::theme::PROPS_FIELD)).flex().items_center()
                        .text_size(px(crate::theme::TEXT_XS)).text_color(t.muted)
                        .child("Inside")
                        .tooltip(crate::ui::tip("Center and Outside require the same border on all four sides.")),
                    px(92.),cx));
            }else{
                body=body.child(self.field_select(LabeledText{key:"property-stroke-align",label:"Align",value:same(|g|&g.align),placeholder:"Mixed"},
                    &[("inside","Inside"),("center","Center"),("outside","Outside")],
                    move|s,v,cx|s.edit_document_stroke(&targets,DocumentStrokeEdit::Align(v),cx),window,cx));
            }
        }
        if !vector{return body;}
        let targets=hits.to_vec();
        if authored(&["stroke-dasharray"]){body=body.child(authored_row("Line style","property-stroke-line-style-authored",cx));}else{body=body.child(self.field_select(LabeledText{key:"property-stroke-line-style",label:"Line style",value:same(|g|&g.line_style),placeholder:"Mixed"},
            if authored(&["stroke-linecap"]){&[("solid","Solid"),("dashed","Dashed")]}else{&[("solid","Solid"),("dashed","Dashed"),("dotted","Dotted")]},
            move|s,v,cx|s.edit_document_stroke(&targets,DocumentStrokeEdit::LineStyle(v),cx),window,cx));}
        let targets=hits.to_vec();
        if authored(&["stroke-linecap"]){body=body.child(authored_row("Cap","property-stroke-cap-authored",cx));}else{body=body.child(self.field_select(LabeledText{key:"property-stroke-cap",label:"Cap",value:same(|g|&g.cap),placeholder:"Mixed"},
            &[("butt","Butt"),("round","Round"),("square","Square")],
            move|s,v,cx|s.edit_document_stroke(&targets,DocumentStrokeEdit::Cap(v),cx),window,cx));}
        let targets=hits.to_vec();
        if authored(&["stroke-linejoin"]){body=body.child(authored_row("Join","property-stroke-join-authored",cx));}else{body=body.child(self.field_select(LabeledText{key:"property-stroke-join",label:"Join",value:same(|g|&g.join),placeholder:"Mixed"},
            &[("miter","Miter"),("round","Round"),("bevel","Bevel")],
            move|s,v,cx|s.edit_document_stroke(&targets,DocumentStrokeEdit::Join(v),cx),window,cx));}
        if !authored(&["stroke-dasharray"])&&values.iter().any(|v|v.dash.is_some()){
            for (label,key,field) in [("Dash","property-stroke-dash",true),("Gap","property-stroke-gap",false)]{
                let value=if field{first.dash}else{first.gap};
                let common=values.iter().all(|g|if field{g.dash==value}else{g.gap==value}).then_some(value).flatten();
                let targets=hits.to_vec();
                body=body.child(self.field_number(key,NumberFieldPrefix::Label(label,None),Some("px"),common,"Mixed",
                    move|s,v,cx|{if let Ok(n)=v.trim().parse::<f64>(){s.edit_document_stroke(&targets,if field{DocumentStrokeEdit::Dash(n)}else{DocumentStrokeEdit::Gap(n)},cx);}},
                    FieldRule::number(Some(0.),Some(8192.)),window,cx));
            }
        }
        if values.iter().all(|g|!g.closed){
            for (label,key,start) in [("Start","property-stroke-start",true),("End","property-stroke-end",false)]{
                if authored(&["marker",if start{"marker-start"}else{"marker-end"}]){
                    body=body.child(authored_row(label,if start{"property-stroke-start-authored"}else{"property-stroke-end-authored"},cx));
                    continue;
                }
                let targets=hits.to_vec();
                body=body.child(self.field_select(LabeledText{key,label,value:if start{same(|g|&g.start)}else{same(|g|&g.end)},placeholder:"Mixed"},
                    &[("none","None"),("arrow","Arrow"),("triangle","Triangle"),("circle","Circle"),("diamond","Diamond")],
                    move|s,v,cx|s.edit_document_stroke(&targets,if start{DocumentStrokeEdit::Start(v)}else{DocumentStrokeEdit::End(v)},cx),window,cx));
            }
        }
        body
    }
}
