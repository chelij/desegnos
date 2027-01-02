use crate::{
    Error, Result, limits::MAX_POINTERS, model::Pointer, model::PointerKind, model::PointerSource,
    model::PointerTarget, model::Project, validation::ensure,
};
use uuid::Uuid;

impl Project {
    fn ensure_behaviour_source(&self, pointer: &Pointer, excluded: Option<Uuid>) -> Result<()> {
        ensure(
            !pointer.is_behaviour()
                || !self.pointers.iter().any(|e| Some(e.id) != excluded && e.is_behaviour() && e.from == pointer.from),
            "A source can have at most one behaviour pointer.",
        )
    }

    pub(crate) fn pointer_mut(&mut self, id: Uuid) -> Result<&mut Pointer> {
        self.pointers
            .iter_mut()
            .find(|pointer| pointer.id == id)
            .ok_or_else(|| Error("This pointer no longer exists.".into()))
    }

    fn ensure_no_scroll_conflict(&self, pointer: &Pointer) -> Result<()> {
        if pointer.play.is_none() || pointer.scroll_to_section().is_some() {
            return Ok(());
        }
        let PointerSource::Element {
            page_id,
            element_id: trigger,
            size_id,
        } = &pointer.from
        else {
            return Ok(());
        };
        ensure(
            !self.pointers.iter().any(|p| {
                p.id != pointer.id
                    && p.scroll_to_section().is_some()
                    && matches!(
                        p.from,
                        PointerSource::Element {
                            page_id: other_page,
                            element_id: other_trigger,
                            size_id: other_size,
                        } if other_page == *page_id
                            && other_trigger == *trigger
                            && (size_id.is_none() || other_size.is_none() || other_size == *size_id)
                    )
            }),
            "Remove Scroll to section from this trigger before adding another click action.",
        )
    }

    pub(crate) fn add_pointer(&mut self, pointer: Pointer) -> Result<()> {
        crate::validation::admit!(
            self.pointers,
            pointer,
            MAX_POINTERS,
            format!("A project holds at most {} pointers.", crate::limits::MAX_POINTERS),
            "This pointer already exists.",
            {
                pointer.validate()?;
                self.validate_overlay_pointer(&pointer)?;
                self.validate_scroll_to_section_pointer(&pointer, true)?;
                self.validate_go_to_page_pointer(&pointer, true)?;
                self.ensure_no_scroll_conflict(&pointer)?;
                self.ensure_behaviour_source(&pointer, None)?;
            }
        )
    }

    pub(crate) fn update_pointer(
        &mut self,
        pointer_id: Uuid,
        from: Option<PointerSource>,
        to: Option<PointerTarget>,
        comment: Option<String>,
        kind: Option<PointerKind>,
    ) -> Result<()> {
        let mut pointer = self.pointer_mut(pointer_id)?.clone();
        if let Some(from) = from {
            pointer.from = from;
        }
        if let Some(to) = to {
            pointer.to = to;
        }
        if let Some(comment) = comment {
            pointer.comment = comment;
        }
        if let Some(kind) = kind {
            pointer.kind = kind;
        }
        pointer.validate()?;
        self.validate_overlay_pointer(&pointer)?;
        self.validate_scroll_to_section_pointer(&pointer, true)?;
        self.validate_go_to_page_pointer(&pointer, true)?;
        self.ensure_no_scroll_conflict(&pointer)?;
        self.ensure_behaviour_source(&pointer, Some(pointer_id))?;
        *self.pointer_mut(pointer_id)? = pointer;
        Ok(())
    }

    pub(crate) fn validate_overlay_pointer(&self,pointer:&Pointer)->Result<()>{
        let Some(settings)=pointer.overlay()else{return Ok(())};
        let (PointerSource::Element{page_id,element_id:trigger,size_id:Some(size)},
             PointerTarget::Element{element_id:target,..})=(&pointer.from,&pointer.to)else{
            return Err(Error("Choose a trigger and overlay in the same layout.".into()))
        };
        let page=self.page(*page_id)?;
        ensure(page.output==crate::OutputType::Webpage,"Overlay actions require a web layout.")?;
        let layout=page.size(*size).ok_or_else(||Error("This layout no longer exists.".into()))?;
        let code=layout.document_source().ok_or_else(||Error("Choose an editable web layer.".into()))?;
        validate_overlay_elements(code,*trigger,*target,settings.close)?;
        ensure(!self.pointers.iter().any(|p|p.id!=pointer.id&&(p.overlay().is_some()||p.scroll_to_section().is_some()||p.go_to_page().is_some())&&p.from==pointer.from),
            "This trigger already has a built-in click action.")?;
        Ok(())
    }

    pub(crate) fn validate_scroll_to_section_pointer(
        &self,
        pointer: &Pointer,
        check_lock: bool,
    ) -> Result<()> {
        if pointer.scroll_to_section().is_none() {
            return Ok(());
        }
        let (
            PointerSource::Element {
                page_id,
                element_id: trigger,
                size_id: Some(size),
            },
            PointerTarget::Element {
                page_id: dest_page,
                element_id: target,
                size_id: Some(dest_size),
            },
        ) = (&pointer.from, &pointer.to)
        else {
            return Err(Error(
                "Choose a trigger and target section in the same layout.".into(),
            ));
        };
        ensure(
            page_id == dest_page && size == dest_size && trigger != target,
            "Choose distinct trigger and target layers in the same layout.",
        )?;
        let page = self.page(*page_id)?;
        ensure(
            page.output == crate::OutputType::Webpage,
            "Scroll to section is available on website layouts.",
        )?;
        let layout = page
            .size(*size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let code = layout
            .document_source()
            .ok_or_else(|| Error("Choose an editable web layer.".into()))?;
        if check_lock {
            let index = code.layer_index()?;
            ensure(
                index.get(*trigger).is_some(),
                "The trigger layer is missing.",
            )?;
            ensure(
                !index.locked_by_ancestry(*trigger),
                "Unlock the selected layer or its group to change Scroll to section.",
            )?;
        }
        validate_scroll_elements(code, *trigger, *target, f64::from(layout.width))?;
        ensure(
            !self.pointers.iter().any(|p| {
                p.id != pointer.id
                    && p.play.is_some()
                    && matches!(
                        p.from,
                        PointerSource::Element {
                            page_id: other_page,
                            element_id: other_trigger,
                            size_id: other_size,
                        } if other_page == *page_id
                            && other_trigger == *trigger
                            && other_size.is_none_or(|s| s == *size)
                    )
            }),
            "This trigger already has a click navigation action in this layout.",
        )?;
        Ok(())
    }

    pub(crate) fn set_pointer_scroll_to_section(
        &mut self,
        id: Uuid,
        to: Option<PointerTarget>,
        settings: Option<crate::ScrollToSectionSettings>,
    ) -> Result<()> {
        let mut pointer = self.pointer_mut(id)?.clone();
        if let PointerSource::Element {
            page_id,
            element_id: trigger,
            size_id: Some(size),
        } = &pointer.from
            && let Ok(page) = self.page(*page_id)
            && let Some(code) = page.size(*size).and_then(|l| l.document_source())
        {
            let index = code.layer_index()?;
            ensure(
                !index.locked_by_ancestry(*trigger),
                "Unlock the selected layer or its group to change Scroll to section.",
            )?;
        }
        match settings {
            None => {
                let Some(previous) = pointer.scroll_to_section().cloned() else {
                    return Ok(());
                };
                if previous.owned {
                    self.pointers.retain(|p| p.id != id);
                    self.prune_requests();
                    return Ok(());
                }
                pointer.play = None;
                pointer.kind = previous.previous_kind;
            }
            Some(mut settings) => {
                if let Some(previous) = pointer.scroll_to_section() {
                    settings.owned = previous.owned;
                    settings.previous_kind = previous.previous_kind;
                } else {
                    ensure(
                        pointer.play.is_none()
                            && pointer.wiring.is_none()
                            && (pointer.kind == PointerKind::Reference
                                || pointer.comment.trim().is_empty()),
                        "Remove the existing interaction before adding Scroll to section.",
                    )?;
                    settings.owned = false;
                    settings.previous_kind = pointer.kind;
                }
                if let Some(to) = to {
                    pointer.to = to;
                }
                pointer.kind = PointerKind::Change;
                pointer.play = Some(crate::PlayAction::ScrollToSection { settings });
                pointer.play_comment.clear();
                pointer.wiring = None;
                pointer.validate()?;
                self.validate_scroll_to_section_pointer(&pointer, true)?;
            }
        }
        pointer.validate()?;
        self.ensure_behaviour_source(&pointer, Some(id))?;
        *self.pointer_mut(id)? = pointer;
        Ok(())
    }

    pub(crate) fn validate_go_to_page_pointer(
        &self,
        pointer: &Pointer,
        check_lock: bool,
    ) -> Result<()> {
        if pointer.go_to_page().is_none() {
            return Ok(());
        }
        let PointerSource::Element {
            page_id,
            element_id: trigger,
            size_id: Some(size),
        } = &pointer.from
        else {
            return Err(Error("Choose a trigger layer in a web layout.".into()));
        };
        let page = self.page(*page_id)?;
        ensure(
            page.output == crate::OutputType::Webpage,
            "Go to page is available on website layouts.",
        )?;
        let layout = page
            .size(*size)
            .ok_or_else(|| Error("This layout no longer exists.".into()))?;
        let code = layout
            .document_source()
            .ok_or_else(|| Error("Choose an editable web layer.".into()))?;
        let index = code.layer_index()?;
        ensure(
            index.get(*trigger).is_some(),
            "The trigger layer is missing.",
        )?;
        if check_lock {
            ensure(
                !index.locked_by_ancestry(*trigger),
                "Unlock the selected layer or its group to change Go to page.",
            )?;
        }
        match &pointer.to {
            PointerTarget::Boundary {
                page_id: dest_page, ..
            } => {
                ensure(
                    dest_page != page_id,
                    "Choose a different destination page.",
                )?;
                let dest = self.page(*dest_page)?;
                ensure(
                    dest.output == crate::OutputType::Webpage,
                    "Go to page requires a website page destination.",
                )?;
            }
            PointerTarget::Url { url } => {
                ensure(
                    crate::validation::valid_link_url(url),
                    "Enter a valid destination URL.",
                )?;
            }
            _ => {
                return Err(Error(
                    "Choose a destination website page or URL.".into(),
                ));
            }
        }
        ensure(
            !self.pointers.iter().any(|p| {
                p.id != pointer.id
                    && p.play.is_some()
                    && matches!(
                        p.from,
                        PointerSource::Element {
                            page_id: other_page,
                            element_id: other_trigger,
                            size_id: other_size,
                        } if other_page == *page_id
                            && other_trigger == *trigger
                            && other_size.is_none_or(|s| s == *size)
                    )
            }),
            "This trigger already has a click action in this layout.",
        )?;
        Ok(())
    }

    pub(crate) fn set_pointer_go_to_page(
        &mut self,
        id: Uuid,
        to: Option<PointerTarget>,
        settings: Option<crate::GoToPageSettings>,
    ) -> Result<()> {
        let mut pointer = self.pointer_mut(id)?.clone();
        if let PointerSource::Element {
            page_id,
            element_id: trigger,
            size_id: Some(size),
        } = &pointer.from
            && let Ok(page) = self.page(*page_id)
            && let Some(code) = page.size(*size).and_then(|l| l.document_source())
        {
            let index = code.layer_index()?;
            ensure(
                !index.locked_by_ancestry(*trigger),
                "Unlock the selected layer or its group to change Go to page.",
            )?;
        }
        match settings {
            None => {
                let Some(previous) = pointer.go_to_page().cloned() else {
                    return Ok(());
                };
                if previous.owned {
                    self.pointers.retain(|p| p.id != id);
                    self.prune_requests();
                    return Ok(());
                }
                pointer.play = None;
                pointer.kind = previous.previous_kind;
            }
            Some(mut settings) => {
                if let Some(previous) = pointer.go_to_page() {
                    settings.owned = previous.owned;
                    settings.previous_kind = previous.previous_kind;
                } else {
                    ensure(
                        pointer.play.is_none()
                            && pointer.wiring.is_none()
                            && (pointer.kind == PointerKind::Reference
                                || pointer.comment.trim().is_empty()),
                        "Remove the existing interaction before adding Go to page.",
                    )?;
                    settings.owned = false;
                    settings.previous_kind = pointer.kind;
                }
                if let Some(to) = to {
                    pointer.to = to;
                }
                pointer.kind = PointerKind::Change;
                pointer.play = Some(crate::PlayAction::GoToPage { settings });
                pointer.play_comment.clear();
                pointer.wiring = None;
                pointer.validate()?;
                self.validate_go_to_page_pointer(&pointer, true)?;
            }
        }
        pointer.validate()?;
        self.ensure_behaviour_source(&pointer, Some(id))?;
        *self.pointer_mut(id)? = pointer;
        Ok(())
    }

    pub(crate) fn set_pointer_overlay(&mut self,id:Uuid,to:Option<PointerTarget>,settings:Option<crate::OverlaySettings>)->Result<()>{
        let mut pointer=self.pointer_mut(id)?.clone();
        match settings{
            None=>{
                let Some(previous)=pointer.overlay().cloned()else{return Ok(())};
                if previous.owned{
                    self.pointers.retain(|p|p.id!=id);
                    self.prune_requests();
                    return Ok(())
                }
                pointer.play=None;pointer.kind=previous.previous_kind;
            }
            Some(mut settings)=>{
                if let Some(previous)=pointer.overlay(){
                    settings.owned=previous.owned;settings.previous_kind=previous.previous_kind;
                }else{
                    ensure(pointer.play.is_none()&&pointer.wiring.is_none()&&
                        (pointer.kind==PointerKind::Reference||pointer.comment.trim().is_empty()),
                        "Remove the existing interaction before adding an overlay.")?;
                    settings.owned=false;settings.previous_kind=pointer.kind;
                }
                if let Some(to)=to{pointer.to=to;}
                pointer.kind=PointerKind::Change;
                pointer.play=Some(crate::PlayAction::OpenOverlay{settings});
                pointer.play_comment.clear();
                pointer.wiring=None;
                pointer.validate()?;
                self.validate_overlay_pointer(&pointer)?;
            }
        }
        pointer.validate()?;
        self.ensure_behaviour_source(&pointer,Some(id))?;
        *self.pointer_mut(id)?=pointer;
        Ok(())
    }
}

fn overlay_nodes(code:&crate::SharedPageCode)->dom_query::Document{
    dom_query::Document::from(code.html.as_str())
}
fn node_for(doc:&dom_query::Document,id:Uuid)->Option<dom_query::NodeRef<'_>>{
    let found=doc.select(&format!("[data-d='{id}'],[data-desegnos-id='{id}']"));
    (found.nodes().len()==1).then(||found.nodes()[0])
}
fn ancestor(parent:dom_query::NodeRef<'_>,child:dom_query::NodeRef<'_>)->bool{
    let mut at=child.parent();while let Some(n)=at{if n.id==parent.id{return true}at=n.parent()}false
}
fn frame_eligible(code:&crate::SharedPageCode,id:Uuid,node:dom_query::NodeRef<'_>)->bool{
    let tag=node.node_name().unwrap_or_default();
    !code.logical_groups().contains_key(&id)&&matches!(&*tag,"div"|"section"|"article"|"aside"|"nav"|"main"|"header"|"footer"|"form"|"fieldset"|"figure")&&
        !node.has_attr("popover")&&!node.has_attr("data-desegnos-model")
}
pub fn overlay_eligible_targets(code:&crate::SharedPageCode,trigger:Uuid)->Vec<(Uuid,String)>{
    let Ok(index)=code.layer_index()else{return vec![]};
    let doc=overlay_nodes(code);let Some(source)=node_for(&doc,trigger)else{return vec![]};
    doc.select("[data-d],[data-desegnos-id]").nodes().iter().filter_map(|&node|{
        let id=node.attr("data-d").or_else(||node.attr("data-desegnos-id")).and_then(|s|Uuid::parse_str(&s).ok())?;
        if id==trigger||ancestor(node,source)||ancestor(source,node)||!frame_eligible(code,id,node){return None}
        let entry=index.get(id)?;Some((id,entry.name.clone().unwrap_or_else(||entry.tag.clone())))
    }).collect()
}
pub fn overlay_close_targets(code:&crate::SharedPageCode,trigger:Uuid,target:Uuid)->Vec<(Uuid,String)>{
    let Ok(index)=code.layer_index()else{return vec![]};
    let doc=overlay_nodes(code);let Some(frame)=node_for(&doc,target)else{return vec![]};
    doc.select("[data-d],[data-desegnos-id]").nodes().iter().filter_map(|&node|{
        if !ancestor(frame,node){return None}
        let id=node.attr("data-d").or_else(||node.attr("data-desegnos-id")).and_then(|s|Uuid::parse_str(&s).ok())?;
        if id==target||id==trigger{return None}
        let entry=index.get(id)?;Some((id,entry.name.clone().unwrap_or_else(||entry.tag.clone())))
    }).collect()
}
pub(crate) fn validate_overlay_elements(code:&crate::SharedPageCode,trigger:Uuid,target:Uuid,close:Option<Uuid>)->Result<()>{
    let doc=overlay_nodes(code);
    let source=node_for(&doc,trigger).ok_or_else(||Error("The trigger layer is missing.".into()))?;
    let overlay=node_for(&doc,target).ok_or_else(||Error("The overlay layer is missing.".into()))?;
    ensure(trigger!=target&&!ancestor(overlay,source)&&!ancestor(source,overlay),
        "Choose an overlay frame separate from its trigger.")?;
    ensure(frame_eligible(code,target,overlay),
        "Choose an HTML frame or group, not an image, SVG or existing popover.")?;
    if let Some(close)=close{
        let el=node_for(&doc,close).ok_or_else(||Error("The close layer is missing.".into()))?;
        ensure(ancestor(overlay,el),"Choose a close layer within the overlay.")?;
    }
    Ok(())
}

#[derive(Debug, Default)]
pub(crate) struct ScrollSourceTargets {
    sources: std::collections::BTreeSet<Uuid>,
    candidates: Vec<(Uuid, String, Vec<Uuid>)>,
}

pub(crate) fn scroll_source_targets_for_width(
    code: &crate::SharedPageCode,
    width_px: f64,
) -> ScrollSourceTargets {
    use std::collections::{BTreeMap, BTreeSet};
    let Ok(index) = code.layer_index() else { return ScrollSourceTargets::default(); };
    let doc = overlay_nodes(code);
    let visible = crate::authored_geometry::scroll_source_visible_nodes(code, &doc, width_px);
    let hooks = doc.select("[data-d],[data-desegnos-id]");
    let node_uuid = |node: dom_query::NodeRef<'_>| node.attr("data-d")
        .or_else(|| node.attr("data-desegnos-id"))
        .and_then(|s| Uuid::parse_str(&s).ok());
    let mut counts = BTreeMap::<Uuid, usize>::new();
    for node in hooks.nodes() {
        let d=node.attr("data-d").and_then(|s|Uuid::parse_str(&s).ok());
        let legacy=node.attr("data-desegnos-id").and_then(|s|Uuid::parse_str(&s).ok());
        for id in [d, legacy.filter(|id|Some(*id)!=d)].into_iter().flatten() {
            *counts.entry(id).or_default()+=1;
        }
    }
    let sources: BTreeSet<_> = hooks.nodes().iter().copied()
        .filter(|node|!node.has_attr("data-desegnos-model"))
        .filter_map(node_uuid)
        .filter(|id|counts.get(id)==Some(&1)&&index.get(*id).is_some()).collect();
    let candidates=hooks.nodes().iter().copied().filter_map(|node|{
        let id=node_uuid(node)?;
        if !sources.contains(&id)||!visible.contains(&node.id)||
            code.logical_groups().contains_key(&id)||code.has_dormant_hook(id){return None;}
        let tag=node.node_name().unwrap_or_default().to_ascii_lowercase();
        if matches!(tag.as_str(),""|"template"|"script"|"style"|"head"|"meta"|"link"|"title"|"noscript"){
            return None;
        }
        let entry=index.get(id)?;
        if entry.html_hidden{return None;}
        let mut editor_parent=index.editor_parent(id);
        while let Some(ancestor)=editor_parent {
            if index.hides_logical_members(ancestor)||
                (index.logical_members(ancestor).is_none()&&index.get(ancestor).is_some_and(|e|e.html_hidden)){
                return None;
            }
            editor_parent=index.editor_parent(ancestor);
        }
        let ancestors=node.ancestors_it(None).filter_map(node_uuid).collect();
        Some((id,entry.name.clone().unwrap_or_else(||entry.tag.clone()),ancestors))
    }).collect();
    ScrollSourceTargets{sources,candidates}
}

pub fn scroll_eligible_targets(
    code: &crate::SharedPageCode,
    trigger: Uuid,
    width_px: f64,
) -> Vec<(Uuid, String)> {
    let eligible=code.cached_scroll_source_targets(width_px);
    if !eligible.sources.contains(&trigger){return vec![];}
    eligible.candidates.iter().filter(|(id,_,ancestors)|*id!=trigger&&!ancestors.contains(&trigger))
        .map(|(id,name,_)|(*id,name.clone())).collect()
}

pub(crate) fn validate_scroll_elements(
    code: &crate::SharedPageCode,
    trigger: Uuid,
    target: Uuid,
    width_px: f64,
) -> Result<()> {
    let eligible=code.cached_scroll_source_targets(width_px);
    ensure(eligible.sources.contains(&trigger),"The trigger layer is missing or invalid.")?;
    ensure(eligible.sources.contains(&target),"The target section is missing or invalid.")?;
    ensure(trigger!=target&&eligible.candidates.iter().any(|(id,_,ancestors)|*id==target&&!ancestors.contains(&trigger)),
        "Choose a distinct visible painted section or layer with supported visibility in this layout.")?;
    Ok(())
}

#[cfg(test)]
mod scroll_visibility_regression {
    use super::*;
    #[test]
    fn physical_ancestor_visibility_is_batched_and_responsive() {
        let trigger=Uuid::new_v4();
        let hidden=Uuid::new_v4();
        let visible=Uuid::new_v4();
        let responsive=Uuid::new_v4();
        let covered=Uuid::new_v4();
        let code: crate::SharedPageCode=crate::PageCode {
            html: format!(r#"<button data-d="{trigger}">Go</button>
                <div class="hidden"><section data-d="{hidden}">Hidden</section></div>
                <div class="invisible"><section class="override" data-d="{visible}">Visible</section></div>
                <div class="responsive"><section data-d="{responsive}">Responsive</section></div>
                <div style="opacity:0"><section data-d="{covered}">Covered</section></div>"#),
            css: ".hidden{display:none}.invisible{visibility:hidden}.override{visibility:visible}.responsive{--paint:block;display:var(--paint)}@media(max-width:600px){.responsive{--paint:none}}".into(),
            js:String::new(),
        }.into();
        let targets=|w|scroll_eligible_targets(&code,trigger,w).into_iter().map(|(id,_)|id).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(targets(1440.),[visible,responsive].into_iter().collect());
        assert_eq!(targets(390.),[visible].into_iter().collect());
        assert!(validate_scroll_elements(&code,trigger,hidden,1440.).is_err());
        assert!(validate_scroll_elements(&code,trigger,visible,1440.).is_ok());
    }

    #[test]
    fn scroll_target_cache_reuses_source_and_invalidates_after_edit() {
        let trigger=Uuid::new_v4();
        let mut html=format!("<button data-d=\"{trigger}\">Go</button>");
        let mut css=String::new();
        for i in 0..400 {
            html.push_str(&format!("<section class=\"target{i}\" data-d=\"{}\">Section</section>",Uuid::new_v4()));
            css.push_str(&format!(".target{i}{{display:block;opacity:1}}"));
        }
        let mut code:crate::SharedPageCode=crate::PageCode{html,css,js:String::new()}.into();
        let before=std::time::Instant::now();
        let first=code.cached_scroll_source_targets(1440.);
        eprintln!("400 target cold: {:?}",before.elapsed());
        assert_eq!(scroll_eligible_targets(&code,trigger,1440.).len(),400);
        let warm=std::time::Instant::now();
        assert!(std::sync::Arc::ptr_eq(&first,&code.cached_scroll_source_targets(1440.)));
        eprintln!("400 target warm: {:?}",warm.elapsed());
        code.css.push_str(".target399{display:none}");
        assert!(!std::sync::Arc::ptr_eq(&first,&code.cached_scroll_source_targets(1440.)));
        assert_eq!(scroll_eligible_targets(&code,trigger,1440.).len(),399);
    }
}
