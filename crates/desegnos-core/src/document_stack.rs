//! Reversible absolute positioning for a direct Stack child.
//! A distinct marked rule overlays the original source. Removing it never
//! rewrites shared or prior authored declarations, even after canvas drags.
use crate::{BrowserLayerContainers, CascadeLens, CascadeState, CascadeWriter, Error, PageCode, Result, SharedPageCode};
use crate::cascade::{DefaultCascadeSnapshot,modifier_source as with_stylesheet, verify_modifier_value as verified};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ops::Range;
use uuid::Uuid;

mod runtime_policy;

const STATE: CascadeState = CascadeState::Default;
const LAYER: &str = "@layer desegnos-override;";
const LAYER_RECEIPT: &str = "/* desegnos-stack-override-layer */";

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct StackPin {
    pub left: f64, pub top: f64, pub width: f64, pub height: f64,
    /// Parent needs a new containing block, as measured by the live DOM.
    pub parent_relative: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Receipt {
    parent: Uuid,
    relative: bool,
    placement: Option<String>,
}

fn marker(id: Uuid) -> String { format!("/* desegnos-ignore-stack:{id} ") }
fn end_marker(id: Uuid) -> String { format!("/* end desegnos-ignore-stack:{id} */") }

fn receipt(css: &str, id: Uuid) -> Option<(Receipt, Range<usize>)> {
    let prefix = marker(id);
    let start = css.find(&prefix)?;
    let body_start = start + prefix.len();
    let header_len = css[body_start..].find(" */")?;
    let original: Receipt = serde_json::from_str(&css[body_start..body_start+header_len]).ok()?;
    let end_marker = end_marker(id);
    let end = body_start + header_len + css[body_start+header_len..].find(&end_marker)? + end_marker.len();
    let start = if start > 0 && css.as_bytes()[start-1] == b'\n' {start-1} else {start};
    let end = if css.as_bytes().get(end)==Some(&b'\n') {end+1} else {end};
    Some((original,start..end))
}

pub fn stack_modifier_parent(css: &str, id: Uuid) -> Option<Uuid> {
    receipt(css,id).map(|(r,_)| r.parent)
}

fn all_receipts(css: &str) -> Vec<(Uuid, Receipt)> {
    css.match_indices("/* desegnos-ignore-stack:").filter_map(|(start, prefix)| {
        let raw = css[start+prefix.len()..].split_whitespace().next()?;
        let id=Uuid::parse_str(raw).ok()?;
        receipt(css,id).map(|(r,_)|(id,r))
    }).collect()
}

/// Remove modifier rules belonging to a deleted child or parent before
/// generic selector cleanup, which otherwise could leave a parent rule.
pub(crate) fn strip_removed_stack_modifiers(css: &str, removed: &std::collections::BTreeSet<Uuid>) -> String {
    let mut next = css.to_owned();
    for (id, r) in all_receipts(css) {
        if removed.contains(&id) || removed.contains(&r.parent) {
            if let Some((_, range)) = receipt(&next, id) { next.replace_range(range, ""); }
        }
    }
    for id in gap_ids(&next).into_iter().filter(|_|!removed.is_empty()) {
        if let Some((_,range))=gap_receipt(&next,id){
            if removed.contains(&id){next.replace_range(range,"");continue;}
            // Remove stale exclusions from the generated sibling selectors.
            // Removing the whole selector would silently clear the gap for
            // every remaining item when an absolute/hidden child is deleted.
            let mut block=next[range.clone()].to_owned();
            if !removed.iter().any(|gone|block.contains(&gone.to_string())){continue;}
            for gone in removed{
                let hook=gap_hook(*gone);
                for (old,replacement) in [(format!(":not({hook})"),String::new()),(format!("{hook},"),String::new()),(format!(",{hook}"),String::new())]{
                    block=block.replace(&old,&replacement);
                }
                block=block.lines().filter(|line|!line.contains(&gone.to_string())).collect::<Vec<_>>().join("\n");
                if !block.ends_with('\n'){block.push('\n');}
            }
            if !block.starts_with('\n'){block.insert(0,'\n');}
            next.replace_range(range,&block);
        }
    }
    crate::document_ratio::cleanup_modifier_layer(&next)
}

/// HTML edits can remove a detached child without the Layers deletion
/// path. Release its owned parent rule. A surviving detached child cannot
/// silently keep a pin tied to a different containing block.
pub(crate) fn reconcile_stack_modifiers(html:&str,css:&str)->Result<String> {
    let receipts=all_receipts(css);
    if receipts.is_empty() && gap_ids(css).is_empty() {return Ok(css.to_owned());}
    let index=crate::LayerIndex::parse(html)?;
    let mut removed=std::collections::BTreeSet::new();
    for (id,r) in receipts {
        match index.get(id) {
            None=>{removed.insert(id);}
            Some(e) if e.dom_parent!=Some(r.parent)=>{
                return Err(Error("Return the layer to Stack flow before moving it into another parent.".into()));
            }
            _=>{}
        }
    }
    for id in gap_ids(css){if index.get(id).is_none(){removed.insert(id);}}
    Ok(strip_removed_stack_modifiers(css,&removed))
}

/// Copy a complete Stack subtree with its reversible modifier receipts.
/// The paste destination determines whether a copied child still belongs
/// to that Stack; a standalone copy must not change the old parent.
pub(crate) fn take_stack_copy_receipts(
    css: &str, ids: &std::collections::BTreeSet<Uuid>,
) -> (String, Vec<String>) {
    let mut rest=css.to_owned();
    let mut copied=Vec::new();
    for (id,_) in all_receipts(css) {
        if ids.contains(&id)
            && let Some((_,range))=receipt(&rest,id) {
            copied.push(rest[range.clone()].trim().to_owned());
            rest.replace_range(range,"");
        }
    }
    for id in gap_ids(&rest){
        if let Some((_,range))=gap_receipt(&rest,id){
            if ids.contains(&id){copied.push(rest[range.clone()].trim().to_owned());}
            rest.replace_range(range,"");
        }
    }
    (rest,copied)
}

/// This is a generated receipt, not arbitrary user CSS: its UUIDs appear
/// in the child and parent selectors and in the encoded saved placement.
pub(crate) fn remap_stack_copy_receipt(css:&str, ids:&BTreeMap<Uuid,Uuid>) -> Option<String> {
    if let Some(mapped)=remap_gap_copy(css,ids){return Some(mapped);}
    let receipts=all_receipts(css);
    let [(child,r)]=receipts.as_slice() else {return None;};
    let (id,parent)=(*child,r.parent);
    let (_,range)=receipt(css,id)?;
    if !css[..range.start].trim().is_empty() || !css[range.end..].trim().is_empty()
        || !ids.contains_key(&id) || !ids.contains_key(&parent) {return None;}
    let mut next=css.to_owned();
    for old in [id,parent] {
        next=next.replace(&old.to_string(),&ids[&old].to_string());
    }
    Some(next)
}

/// Preserve a duplicate's modifier if it is still under the same
/// containing Stack (or copied together with that Stack). If pasted
/// elsewhere, carry only the child's ordinary absolute declaration, not
/// a receipt or rule targeting a parent that was not pasted.
pub(crate) fn remap_stack_copy_for_destination(
    css:&str, ids:&BTreeMap<Uuid,Uuid>, html:&str,
) -> Option<String> {
    if let Some(mapped)=remap_gap_copy(css,ids){return Some(mapped);}
    let receipts=all_receipts(css);
    let [(child,r)]=receipts.as_slice() else {return None;};
    let (_,range)=receipt(css,*child)?;
    if !css[..range.start].trim().is_empty() || !css[range.end..].trim().is_empty() {return None;}
    let new_child=*ids.get(child)?;
    let new_parent=ids.get(&r.parent).copied().unwrap_or(r.parent);
    let index=crate::LayerIndex::parse(html).ok()?;
    if index.get(new_child).and_then(|e|e.dom_parent)==Some(new_parent) {
        let mut next=css.replace(&child.to_string(),&new_child.to_string());
        if new_parent!=r.parent {next=next.replace(&r.parent.to_string(),&new_parent.to_string());}
        return Some(next);
    }
    let sel=selector(*child);
    let mut output=String::new();
    for (start,_) in css.match_indices(&sel) {
        let body=start+sel.len()+1;
        if css.as_bytes().get(body-1)!=Some(&b'{') {continue;}
        let Some(end)=css[body..].find('}').map(|i|body+i+1) else {continue;};
        let rule=css[start..end].replace(&child.to_string(),&new_child.to_string());
        if rule.contains("!important") {
            output.push_str("@layer desegnos-override {\n");output.push_str(&rule);output.push_str("\n}\n");
        } else {output.push_str(&rule);output.push('\n');}
    }
    Some(output)
}

pub(crate) fn ensure_stack_copy_layer(css:&mut String, block:&str) {
    if (block.contains(":not(#desegnos-stack-")||block.contains(GAP_MARKER)) && block.contains("@layer desegnos-override {")
        && !css.contains(LAYER) {
        *css=crate::page_code::prepend_layer_declaration(css,&format!("{LAYER_RECEIPT}\n{LAYER}"));
    }
}

fn selector(id: Uuid) -> String {
    // Distinct from the ordinary managed selector: the position modifier
    // must not overwrite the author's scoped declarations or vice versa.
    let suffix = format!(":not(#_):not(#_):not(#_):not(#desegnos-stack-{id})");
    format!("[data-d=\"{id}\"]{suffix},[data-desegnos-id=\"{id}\"]{suffix}")
}

fn number_px(v: f64) -> String { format!("{v}px") }

fn rule(id: Uuid, declarations: &BTreeMap<&str,String>, important: bool) -> String {
    if declarations.is_empty() {return String::new()}
    let mut css = format!("{}{{",selector(id));
    for (property,value) in declarations {
        css.push_str(property); css.push(':'); css.push_str(value);
        if important { css.push_str("!important"); }
        css.push(';');
    }
    css.push_str("}\n"); css
}

fn candidate(
    source: &str, id: Uuid, original: &Receipt, groups: &[(Uuid,BTreeMap<&str,String>)],
    important: &std::collections::BTreeSet<(Uuid,String)>,
) -> String {
    let mut css = source.to_owned();
    let encoded = serde_json::to_string(original).unwrap_or_default().replace("*/","*\\/");
    css.push('\n');css.push_str(&marker(id));css.push_str(&encoded);css.push_str(" */\n");
    let mut hi = String::new();
    for (target,decls) in groups {
        let (high,normal): (BTreeMap<_,_>,BTreeMap<_,_>) = decls.iter()
            .map(|(k,v)|(*k,v.clone())).partition(|(key,_)|
                important.contains(&(*target,(*key).to_owned())));
        css.push_str(&rule(*target,&normal,false));
        hi.push_str(&rule(*target,&high,true));
    }
    if !hi.is_empty() {
        css.push_str("@layer desegnos-override {\n");css.push_str(&hi);css.push_str("}\n");
    }
    css.push_str(&end_marker(id));css.push('\n');
    if !hi.is_empty() && !css.contains(LAYER) {
        css = crate::page_code::prepend_layer_declaration(&css,&format!("{LAYER_RECEIPT}\n{LAYER}"));
    }
    css
}

/// Move or resize the pinned absolute box through the same document
/// placement transaction as other canvas artwork. Update only the selected
/// modifier's owned insets/dimensions, never its authored transform or
/// another positioning rule. This also handles layered important pins.
pub(crate) fn place_ignored_stack(
    code: &mut PageCode, id: Uuid, before: crate::Rect, after: crate::Rect, width: f64,
) -> Result<bool> {
    let Some((_,range))=receipt(&code.css,id) else { return Ok(false); };
    let shared=SharedPageCode::new(code.clone());
    let lens=CascadeLens::from_shared(&shared,width);
    let mut changes=BTreeMap::new();
    for (name,delta) in [("left",after.x-before.x),("top",after.y-before.y)] {
        if delta==0. {continue;}
        let raw=lens.get(id,STATE,name).and_then(|d|
            d.resolved_value.trim_end_matches("px").trim().parse::<f64>().ok());
        let val=raw.map(|v|v+delta).filter(|v|v.is_finite()).ok_or_else(||
            Error("The detached Stack position is no longer a measurable pixel inset.".into()))?;
        changes.insert(name,number_px(val));
    }
    if before.width!=after.width {changes.insert("width",number_px(after.width));}
    if before.height!=after.height {changes.insert("height",number_px(after.height));}
    if changes.is_empty() {return Ok(true);}
    let mut block=code.css[range.clone()].to_owned();
    let sel=selector(id);
    // The modifier's rules have a distinctive exact generated selector.
    // Restrict replacement to its own declarations, including inside
    // its cascade override layer; the receipt and parent rules stay intact.
    let mut edits=Vec::new();
    for (start,_) in block.match_indices(&sel) {
        let body=start+sel.len()+1;
        if block.as_bytes().get(body-1)!=Some(&b'{') {continue;}
        let Some(end)=block[body..].find('}').map(|i|body+i) else {continue;};
        let mut offset=body;
        for decl in block[body..end].split(';') {
            if let Some((key,value))=decl.split_once(':')
                && let Some(new)=changes.get(key) {
                let important=if value.ends_with("!important") {"!important"} else {""};
                edits.push((offset+key.len()+1..offset+decl.len(),format!("{new}{important}"),key.to_owned()));
            }
            offset+=decl.len()+1;
        }
    }
    if changes.keys().any(|key|edits.iter().filter(|(_,_,prop)|prop==*key).count()!=1) {
        return Err(Error("The detached Stack rule changed in Code. Remove and re-add Ignore Stack before moving it.".into()));
    }
    for (range,value,_) in edits.into_iter().rev() {block.replace_range(range,&value);}
    let mut next=code.css.clone();
    next.replace_range(range,&block);
    let next_shared=with_stylesheet(code,&next);
    if changes.iter().any(|(prop,value)|!verified(&next_shared,width,id,prop,value,None)) {
        return Err(Error("A stronger CSS rule prevents this detached Stack edit. No artwork was changed.".into()));
    }
    code.css=next;
    Ok(true)
}

impl CascadeWriter {
    /// Atomically append a separate per-element positioning rule while
    /// retaining the prior cascade. Escalate only properties which need it
    /// (or face a dormant important responsive rule) and verify the result
    /// with the same Lens used by other inspector writers.
    pub fn ignore_stack(
        code:&mut PageCode, id:Uuid, parent:Uuid, width:f64, pin:StackPin,
        geometry: Option<&BrowserLayerContainers>,
    )->Result<()> {
        if stack_modifier_parent(&code.css,id).is_some() { return Ok(()); }
        let shared=SharedPageCode::new(code.clone());
        let index=shared.layer_index()?;
        if index.get(id).and_then(|e|e.dom_parent)!=Some(parent) || index.locked_by_ancestry(id) {
            return Err(Error("Choose an unlocked direct Stack child.".into()));
        }
        if ![pin.left,pin.top,pin.width,pin.height].iter().all(|n|n.is_finite())
            || pin.width<=0. || pin.height<=0. {
            return Err(Error("The Stack child's layout cannot be measured safely.".into()));
        }
        let original=Receipt {parent,
            relative:pin.parent_relative || all_receipts(&code.css).iter().any(|(_,r)|r.parent==parent && r.relative),
            placement:crate::authored_geometry::capture_stack_placement(&code.css,id)?};
        let mut groups=vec![(id,BTreeMap::from([
            ("position","absolute".into()), ("left",number_px(pin.left)), ("top",number_px(pin.top)),
            ("right","auto".into()), ("bottom","auto".into()), ("box-sizing","border-box".into()),
            ("width",number_px(pin.width)), ("height",number_px(pin.height)),
            ("min-width","0px".into()), ("min-height","0px".into()),
            ("max-width","none".into()), ("max-height","none".into()),
            ("margin-left","0px".into()), ("margin-right","0px".into()),
            ("margin-top","0px".into()), ("margin-bottom","0px".into()),
        ]))];
        if original.relative {
            // Static positioning ignores inset declarations. Establishing a
            // containing block must not activate those previously dormant
            // offsets and move the Stack or its other children.
            groups.push((parent,BTreeMap::from([
                ("position","relative".into()),
                ("left","auto".into()), ("top","auto".into()),
                ("right","auto".into()), ("bottom","auto".into()),
                ("inset-block-start","auto".into()), ("inset-block-end","auto".into()),
                ("inset-inline-start","auto".into()), ("inset-inline-end","auto".into()),
            ])));
        }
        let ratio_axis=crate::document_ratio::document_ratio_driver(&code.css,id).map(|driver|driver.derived());
        let gap_css=gap_exclusion_css(&code.css,parent,id,true);
        let mut important=std::collections::BTreeSet::new();
        let plain=candidate(&gap_css,id,&original,&groups,&important);
        let ast=crate::CssDocument::parse(&gap_css);
        let plain_shared=with_stylesheet(code,&plain);
        for (target,decls) in &groups {
            for (prop,value) in decls {
                if *target==id&&ratio_axis==Some(*prop) {
                    // Store the measured numeric pin underneath the ratio
                    // so × ratio restores detached sizing, but the live
                    // automatic axis must win regardless of Add order.
                    important.insert((*target,(*prop).to_owned()));continue;
                }
                let g=if *target==id {geometry}else{None};
                let dormant=ast.rules.iter().any(|r|r.has_responsive_condition() && r.declarations.iter().any(|d|
                    d.important && crate::cascade::inline_shorthand_covers_property(&d.property,prop)));
                let plain_lens=CascadeLens::from_shared(&plain_shared,width);
                let plain_lens=if let Some(g)=g {plain_lens.with_container_geometry(g)} else {plain_lens};
                let stronger=plain_lens.get(*target,STATE,prop).is_some_and(|d|match d.origin {
                    crate::RuleOrigin::AuthorRule{important,..}|crate::RuleOrigin::ManagedOverride{important,..}|crate::RuleOrigin::InlineStyle{important}=>important
                });
                if dormant || stronger || !verified(&plain_shared,width,*target,prop,value,g) {
                    important.insert((*target,(*prop).to_owned()));
                }
            }
        }
        let next=candidate(&gap_css,id,&original,&groups,&important);
        let next_shared=with_stylesheet(code,&next);
        if groups.iter().any(|(target,decls)| decls.iter().any(|(prop,value)|{
            let expected=if *target==id&&ratio_axis==Some(*prop){"auto"}else{value.as_str()};
            !verified(&next_shared,width,*target,prop,expected,if *target==id {geometry}else{None})
        })) {
            return Err(Error("Could not ignore Stack without overriding a stronger CSS declaration. No artwork was changed.".into()));
        }
        code.css=next;
        Ok(())
    }

    pub fn remove_ignore_stack(code:&mut PageCode,id:Uuid)->Result<()> {
        let Some((original,range))=receipt(&code.css,id) else {return Ok(())};
        let mut css=code.css.clone();
        css.replace_range(range,"");
        css=crate::authored_geometry::restore_stack_placement(&css,id,original.placement.as_deref());
        css=gap_exclusion_css(&css,original.parent,id,false);
        code.css=crate::document_ratio::cleanup_modifier_layer(&css);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stack_detach_reversible_and_parent_position_is_shared_by_detached_children() {
        let parent=Uuid::from_u128(1);
        let a=Uuid::from_u128(2); let b=Uuid::from_u128(3);
        let html=format!(r#"<main><div data-d="{parent}" class="stack"><div data-d="{a}" class="card"></div><div data-d="{b}" class="card"></div></div></main>"#);
        let css=".stack{display:flex;padding:20px;gap:10px;left:35px;top:25px;inset-inline-start:40px}.card{width:120px;height:60px;margin:5px}".to_owned();
        let mut code=PageCode{html,css:css.clone(),js:String::new()};
        let pin=StackPin{left:25.,top:25.,width:120.,height:60.,parent_relative:true};
        CascadeWriter::ignore_stack(&mut code,a,parent,1440.,pin,None).unwrap();
        assert_eq!(stack_modifier_parent(&code.css,a),Some(parent));
        let lens=CascadeLens::new(&code.html,&code.css,1440.);
        assert_eq!(lens.get(a,STATE,"position").unwrap().resolved_value,"absolute");
        assert_eq!(lens.get(parent,STATE,"position").unwrap().resolved_value,"relative");
        for prop in ["left","top","right","bottom","inset-inline-start"] {
            assert_eq!(lens.get(parent,STATE,prop).unwrap().resolved_value,"auto");
        }
        CascadeWriter::ignore_stack(&mut code,b,parent,1440.,StackPin {parent_relative:false,left:155.,..pin},None).unwrap();
        CascadeWriter::remove_ignore_stack(&mut code,a).unwrap();
        assert_eq!(CascadeLens::new(&code.html,&code.css,1440.).get(parent,STATE,"position").unwrap().resolved_value,"relative");
        assert!(stack_modifier_parent(&code.css,a).is_none());
        CascadeWriter::remove_ignore_stack(&mut code,b).unwrap();
        assert_eq!(code.css,css);
    }
    #[test]
    fn stack_detach_moves_without_losing_authored_translate_and_restores_flow() {
        let parent=Uuid::from_u128(1);let id=Uuid::from_u128(2);
        let css=".stack{position:relative;display:flex;gap:10px}.card{width:120px;height:60px;translate:13px 4px}.card:hover{translate:13px 1px}".to_owned();
        let mut code=PageCode{html:format!(r#"<main><div data-d="{parent}" class="stack"><div data-d="{id}" class="card"></div></div></main>"#),css:css.clone(),js:String::new()};
        let pin=StackPin{left:10.,top:20.,width:120.,height:60.,parent_relative:false};
        CascadeWriter::ignore_stack(&mut code,id,parent,1440.,pin,None).unwrap();
        let before=crate::Rect{x:23.,y:24.,width:120.,height:60.};
        let after=crate::Rect{x:53.,y:41.,..before};
        crate::authored_geometry::place_in_document(&mut code,id,before,after,1440.,true).unwrap();
        let shared=SharedPageCode::new(code.clone());
        crate::authored_geometry::verify_document_placements(&shared,&[crate::DocumentPlacement{id,before,after}],1440.).unwrap();
        assert_eq!(CascadeLens::new(&code.html,&code.css,1440.).get(id,STATE,"translate").unwrap().resolved_value,"13px 4px");
        CascadeWriter::remove_ignore_stack(&mut code,id).unwrap();
        assert_eq!(code.css,css);
    }

    #[test]
    fn detached_child_with_stronger_insets_can_move_and_restore() {
        let parent=Uuid::from_u128(1);let id=Uuid::from_u128(2);
        let css="@layer components { main .stack .card { left:8px!important;top:3px!important;translate:13px 4px; } }.stack{position:relative;display:flex}.card{width:120px;height:60px}.card:hover{translate:13px 1px}".to_owned();
        let mut code=PageCode{html:format!(r#"<main><div data-d="{parent}" class="stack"><div data-d="{id}" class="card"></div></div></main>"#),css:css.clone(),js:String::new()};
        let pin=StackPin{left:10.,top:20.,width:120.,height:60.,parent_relative:false};
        CascadeWriter::ignore_stack(&mut code,id,parent,1440.,pin,None).unwrap();
        let before=crate::Rect{x:23.,y:24.,width:120.,height:60.};
        let after=crate::Rect{x:53.,y:41.,..before};
        crate::authored_geometry::place_in_document(&mut code,id,before,after,1440.,true).unwrap();
        let shared=SharedPageCode::new(code.clone());
        crate::authored_geometry::verify_document_placements(&shared,&[crate::DocumentPlacement{id,before,after}],1440.).unwrap();
        assert_eq!(CascadeLens::new(&code.html,&code.css,1440.).get(id,STATE,"translate").unwrap().resolved_value,"13px 4px");
        CascadeWriter::remove_ignore_stack(&mut code,id).unwrap();
        assert_eq!(code.css,css);
    }

    #[test]
    fn removing_detached_child_releases_only_its_parent_rule() {
        let parent=Uuid::from_u128(1);let a=Uuid::from_u128(2);let b=Uuid::from_u128(3);
        let css=".stack{display:flex}.card{width:120px;height:60px}".to_owned();
        let mut code=PageCode{html:format!(r#"<main><div data-d="{parent}" class="stack"><div data-d="{a}" class="card"></div><div data-d="{b}" class="card"></div></div></main>"#),css:css.clone(),js:String::new()};
        let pin=StackPin{left:10.,top:20.,width:120.,height:60.,parent_relative:true};
        CascadeWriter::ignore_stack(&mut code,a,parent,1440.,pin,None).unwrap();
        CascadeWriter::ignore_stack(&mut code,b,parent,1440.,StackPin{parent_relative:false,left:140.,..pin},None).unwrap();
        code.css=strip_removed_stack_modifiers(&code.css,&[a].into_iter().collect());
        assert!(stack_modifier_parent(&code.css,a).is_none());
        assert_eq!(stack_modifier_parent(&code.css,b),Some(parent));
        assert_eq!(strip_removed_stack_modifiers(&code.css,&[b].into_iter().collect()),css);
    }

    #[test]
    fn html_deletion_prunes_modifier_and_reparenting_requires_explicit_removal() {
        let parent=Uuid::from_u128(1);let child=Uuid::from_u128(2);
        let css=".stack{display:flex}.card{width:120px;height:60px}".to_owned();
        let mut code=PageCode{html:format!(r#"<main><div data-d="{parent}" class="stack"><div data-d="{child}" class="card"></div></div></main>"#),css:css.clone(),js:String::new()};
        CascadeWriter::ignore_stack(&mut code,child,parent,1440.,
            StackPin{left:10.,top:20.,width:120.,height:60.,parent_relative:true},None).unwrap();
        let detached=format!(r#"<main><div data-d="{parent}" class="stack"></div><div data-d="{child}" class="card"></div></main>"#);
        assert!(reconcile_stack_modifiers(&detached,&code.css).is_err());
        let deleted=format!(r#"<main><div data-d="{parent}" class="stack"></div></main>"#);
        assert_eq!(reconcile_stack_modifiers(&deleted,&code.css).unwrap(),css);
    }

    #[test]
    fn stack_detach_refuses_inline_important_without_partial_write() {
        let parent=Uuid::from_u128(1);let id=Uuid::from_u128(2);
        let mut code=PageCode{html:format!(r#"<main><div data-d="{parent}" style="display:flex"><div data-d="{id}" style="position:static!important"></div></div></main>"#),css:String::new(),js:String::new()};
        let pin=StackPin{left:10.,top:20.,width:120.,height:60.,parent_relative:true};
        assert!(CascadeWriter::ignore_stack(&mut code,id,parent,1440.,pin,None).is_err());
        assert!(code.css.is_empty());
    }
}

/// Direct flex participation measured by the browser, not inferred from the
/// compatibility artwork projection. Excluded children have no flex item.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all="camelCase")]
pub struct StackFlow {
    pub direction:String,
    pub writing_mode:String,
    pub rtl:bool,
    pub wrap:String,
    pub children:Vec<StackFlowChild>,
    pub excluded:Vec<Uuid>,
    pub unsupported:bool,
    pub padding:[String;4],
    pub box_sizing:String,
    pub gap:[String;2],
}
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct StackFlowChild {
    pub id:Uuid,
    pub order:i32,
    pub margins:[String;4],
}
impl StackFlow {
    pub fn row(&self)->bool {self.direction.starts_with("row")}
    pub fn reversed(&self)->bool {self.direction.ends_with("reverse") ^ (self.row()&&self.rtl)}
    pub fn main_start(&self)->usize {match (self.row(),self.reversed()){(true,false)=>3,(true,true)=>1,(false,false)=>0,(false,true)=>2}}
    pub fn cross_start(&self)->usize {match (self.row(),(self.wrap=="wrap-reverse")^(!self.row()&&self.rtl)){(true,false)=>0,(true,true)=>2,(false,false)=>3,(false,true)=>1}}
}

const GAP_MARKER:&str="/* desegnos-negative-stack-gap:";
fn gap_receipt(css:&str,id:Uuid)->Option<(f64,Range<usize>)>{
    let prefix=format!("{GAP_MARKER}{id} ");
    let start=css.find(&prefix)?;
    let value_start=start+prefix.len();
    let len=css[value_start..].find(" */")?;
    let gap=css[value_start..value_start+len].parse::<f64>().ok().filter(|v|v.is_finite()&&*v<0.)?;
    let end_marker=format!("/* end desegnos-negative-stack-gap:{id} */");
    let end=value_start+len+css[value_start+len..].find(&end_marker)?+end_marker.len();
    let start=if start>0&&css.as_bytes()[start-1]==b'\n'{start-1}else{start};
    let end=if css.as_bytes().get(end)==Some(&b'\n'){end+1}else{end};
    Some((gap,start..end))
}
pub fn negative_stack_gap(css:&str,id:Uuid)->Option<f64>{gap_receipt(css,id).map(|(n,_)|n)}
fn gap_ids(css:&str)->Vec<Uuid>{css.match_indices(GAP_MARKER).filter_map(|(start,prefix)|css[start+prefix.len()..].split_whitespace().next().and_then(|id|Uuid::parse_str(id).ok())).collect()}
fn remap_gap_copy(css:&str,ids:&BTreeMap<Uuid,Uuid>)->Option<String>{
    let ids_in_gap=gap_ids(css);let [id]=ids_in_gap.as_slice()else{return None};
    let (_,range)=gap_receipt(css,*id)?;
    if !css[..range.start].trim().is_empty()||!css[range.end..].trim().is_empty()||!ids.contains_key(id){return None;}
    let mut next=css.to_owned();
    for (old,new) in ids{next=next.replace(&old.to_string(),&new.to_string());}
    Some(next)
}
pub fn negative_stack_gap_padding_sides(css:&str,id:Uuid)->Vec<usize>{
    let Some((_,range))=gap_receipt(css,id)else{return vec![]};
    (0..4).filter(|side|css[range.clone()].contains(&format!("padding-{}:calc(",side_name(*side)))).collect()
}
fn gap_exclusion_css(css:&str,parent:Uuid,child:Uuid,exclude:bool)->String{
    let Some((_,range))=gap_receipt(css,parent)else{return css.to_owned()};
    let item=":where([data-d],[data-desegnos-id])";
    let hook=gap_hook(child);
    let exclusion=format!(":not({hook})");
    let mut block=css[range.clone()].to_owned();
    if exclude&&!block.contains(&exclusion){
        block=block.replace(item,&format!("{item}{exclusion}"));
    }else if !exclude{
        block=block.replace(&exclusion,"");
    }
    let mut next=css.to_owned();next.replace_range(range,&block);next
}
fn gap_hook(id:Uuid)->String{format!(":is([data-d=\"{id}\"],[data-desegnos-id=\"{id}\"])")}
fn gap_selector(id:Uuid)->String{format!("{}:not(#__desegnos_gap):not(#__desegnos_gap):not(#__desegnos_gap)",gap_hook(id))}
fn gap_error(detail:&str)->Error{Error(format!("{detail} No artwork changed."))}
fn px_number(s:&str)->Option<f64>{s.trim().strip_suffix("px").unwrap_or(s.trim()).parse::<f64>().ok().filter(|v|v.is_finite())}
fn gap_box_term(lens:&DefaultCascadeSnapshot,id:Uuid,name:&str,side:usize,measured:&str,previous:bool)->Result<String>{
    let prop=format!("{name}-{}",side_name(side));
    let d=lens.get(id,&prop);
    let raw=d.as_ref().map(|d|d.raw_value.clone()).unwrap_or_else(||"0px".into());
    let resolved=d.as_ref().map(|d|d.resolved_value.as_str()).unwrap_or("0px");
    if matches!(raw.trim(),"auto"|"inherit"|"initial"|"unset"|"revert"|"revert-layer")||raw.contains(';') {
        return Err(gap_error("An auto or inherited spacing value cannot be combined with negative gap. Edit the spacing in Code."));
    }
    if raw.to_ascii_lowercase().contains("var(") && lens.get(id,name).is_some_and(|d|
        d.raw_value==raw&&crate::authored_geometry::split_css_tokens(&d.resolved_value).len()>1){
        return Err(gap_error("A spacing token expands to multiple sides. Use per-side tokens in Code before setting negative gap."));
    }
    if !previous && px_number(resolved).zip(px_number(measured)).is_some_and(|(a,b)|(a-b).abs()>0.05){
        return Err(gap_error("A logical or computed spacing value cannot be preserved. Edit negative gap in Code."));
    }
    // Physical and logical declarations share CSS cascade, while Lens
    // exposes them separately. A stronger important logical declaration can
    // win over the generated physical rule; explicitly decline it.
    let logical_axis=if side==1||side==3{"inline"}else{"block"};
    for logical in [format!("{name}-{logical_axis}"),format!("{name}-{logical_axis}-start"),format!("{name}-{logical_axis}-end")]{
        if lens.has_direct(id,&logical){
            return Err(gap_error("Logical spacing on the compensated axis needs an explicit physical margin or padding. Change it in Code before setting negative gap."));
        }
    }
    if lens.get(id,"all").is_some_and(|d|d.inline_important)
        ||d.is_some_and(|d|d.inline_important){
        return Err(gap_error("An inline important spacing value prevents negative gap. Remove its priority in Code."));
    }
    Ok(if px_number(&raw)==Some(0.){"0px".into()}else{raw})
}
fn side_name(side:usize)->&'static str{["top","right","bottom","left"][side]}

/// Derive a stable flex topology from canonical authored source. Unlike
/// the initial live CEF packet, this path runs on a candidate document
/// before it can be published. Refuse CSS that can change participation or
/// basis outside the verified default state, rather than store stale margins.
struct GapSourceFlow {
    flow:StackFlow,
    // Only positively proved [hidden] toggles; dormant items can become
    // participants without another editor transaction.
    hidden_toggle:Vec<Uuid>,
    dormant:Vec<StackFlowChild>,
}
/// Cached generated behaviour programs execute outside authored PageCode.
/// Only the same proved read-only subset can accompany a checked gap.
/// Hidden mutations require canonical selector receipts, so they are only
/// supported when the actual author code owns the proved target.
pub(crate) fn gap_safe_generated_behaviour(js:&str)->bool{
    let mut policy=runtime_policy::RuntimePolicy::default();
    policy.script(js,false)&&policy.hidden_targets.is_empty()
}
fn stack_runtime_policy(shared:&SharedPageCode,doc:&dom_query::Document)->Result<runtime_policy::RuntimePolicy>{
    let mut policy=runtime_policy::RuntimePolicy::default();
    let refuse=||gap_error("Set overlap in Code: this script's layout effects cannot be verified.");
    if !policy.script(&shared.js,false){return Err(refuse())}
    for node in doc.select("script").nodes(){
        let mime=node.attr("type").map(|v|v.trim().to_ascii_lowercase()).unwrap_or_default();
        // Only recognized inert blocks are exempt from proof. Unknown
        // executable MIME aliases must not evade the parser.
        if !matches!(mime.as_str(),"application/json"|"application/ld+json"|"application/schema+json"|"importmap"|"speculationrules"|"text/plain"){
            if node.has_attr("src")||!policy.script(&node.text(),false){return Err(refuse())}
        }
    }
    for node in doc.select("*").nodes(){
        for attr in node.attrs(){
            let name=attr.name.local.as_ref();
            if name.starts_with("on")&&!policy.script(&attr.value,true){return Err(refuse())}
            if matches!(name,"href"|"xlink:href"|"src"|"action"|"formaction"){
                let url=attr.value.trim_start_matches(|c:char|c.is_ascii_control()||c==' ')
                    .chars().filter(|c|!matches!(c,'\r'|'\n'|'\t')).collect::<String>();
                if url.to_ascii_lowercase().starts_with("javascript:"){return Err(refuse())}
            }
        }
    }
    // A same-origin frame or an external executable can mutate its parent
    // despite the local script being harmless.
    if doc.select("object,embed,[data-d-gap-overlay]").exists(){return Err(refuse())}
    if doc.select("iframe[src],iframe[srcdoc]").nodes().iter().any(|n|
        n.attr("sandbox").is_none_or(|s|s.split_ascii_whitespace().any(|v|v.eq_ignore_ascii_case("allow-same-origin")))){
        return Err(refuse())
    }
    Ok(policy)
}
fn stack_flow_from_source(shared:&SharedPageCode,id:Uuid,width:f64,play_visibility:Option<&BTreeMap<Uuid,bool>>)->Result<GapSourceFlow>{
    let index=shared.layer_index()?;
    let Some(parent)=index.get(id)else{return Err(gap_error("Choose a Stack."))};
    let doc=dom_query::Document::from(shared.html.as_str());
    let selector=format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]");
    let found=doc.select(&selector);
    let [owner]=found.nodes()else{return Err(gap_error("The Stack hook is ambiguous."))};
    let ast=shared.combined_css_ast();
    let mut ancestors=vec![*owner];
    let mut node=*owner;
    while let Some(up)=node.parent(){ancestors.push(up);node=up;}
    let direct=owner.children().iter().filter(|n|n.is_element()).copied().collect::<Vec<_>>();
    if owner.children().iter().any(|n|n.is_text()&&!n.text().trim().is_empty()){
        return Err(gap_error("Negative gap needs direct tagged Stack children, not anonymous text items."));
    }
    let node_matches=|query:&str,node:dom_query::NodeRef<'_>|{
        if query==":root"{return node.node_name().as_deref()==Some("html")}
        doc.try_select(query).is_some_and(|set|set.nodes().iter().any(|n|n.id==node.id))
    };
    // Direction and writing mode inherit through untagged wrappers (body,
    // main, etc.). Test conditional selectors against the actual ancestors,
    // not merely the editor layer index.
    for rule in &ast.rules {
        let conditional=rule.has_responsive_condition()||rule.has_scopes();
        let flow_change=rule.declarations.iter().any(|d|{
            let p=d.property.as_str();p.starts_with("margin")||p.starts_with("padding")||p.starts_with("flex-")
                ||matches!(p,"flex"|"display"|"position"|"order"|"direction"|"writing-mode"|"box-sizing"|"gap"|"row-gap"|"column-gap"|"all")
        });
        let inherited_change=rule.declarations.iter().any(|d|matches!(d.property.as_str(),"direction"|"writing-mode"|"all"));
        let pseudo_content=rule.declarations.iter().any(|d|d.property=="content"&&!matches!(d.value.trim(),"none"|"normal"));
        if !pseudo_content&&!(flow_change&&(conditional||rule.selectors.iter().any(|a|!a.states.is_empty()))){continue;}
        for arm in &rule.selectors{
            let stateful=conditional||!arm.states.is_empty();
            let query=arm.base_selector.as_str();
            if stateful&&flow_change{
                let matching=doc.try_select(query);
                let matches=|n:dom_query::NodeRef<'_>|if query==":root"{n.node_name().as_deref()==Some("html")}else{
                    matching.as_ref().is_some_and(|set|set.nodes().iter().any(|m|m.id==n.id))
                };
                if std::iter::once(*owner).chain(direct.iter().copied()).any(matches)
                    ||inherited_change&&ancestors.iter().copied().any(matches){
                    return Err(gap_error("Set overlap in Code: responsive or state CSS changes Stack flow or inherited direction."));
                }
            }
            if pseudo_content{
                let lower=arm.full_selector.to_ascii_lowercase();
                if (lower.contains(":before")||lower.contains(":after"))&&node_matches(query.split("::").next().unwrap_or(query),*owner){
                    return Err(gap_error("A Stack pseudo-element can participate in flow. Use tagged items before setting negative gap."));
                }
            }
        }
    }
    let policy=stack_runtime_policy(shared,&doc)?;
    // The exact literal hidden toggles are representable with a live
    // attribute selector, provided author CSS cannot reinterpret hidden
    // or use it to mutate flow through another selector.
    if !policy.hidden_targets.is_empty(){
        if doc.select("link[rel~=stylesheet][href]").exists(){return Err(gap_error("Hidden toggles with external CSS cannot be verified. Set overlap in Code."))}
        for rule in &ast.rules{
            let layout=rule.declarations.iter().any(|d|{
                let p=d.property.as_str();p.starts_with("margin")||p.starts_with("padding")||p.starts_with("flex")
                    ||matches!(p,"display"|"position"|"order"|"direction"|"writing-mode"|"all"|"gap"|"row-gap"|"column-gap")
            });
            if layout&&rule.selectors.iter().any(|a|{
                let selector=a.full_selector.to_ascii_lowercase();
                (selector.contains("hidden")&&selector.contains('['))||selector.contains('\\')
            }){
                // The conventional [hidden] reset only reinforces the UA.
                if rule.selectors.iter().all(|a|a.full_selector.trim().eq_ignore_ascii_case("[hidden]"))
                    &&rule.declarations.iter().all(|d|d.property=="display"&&d.value.trim().eq_ignore_ascii_case("none")){continue;}
                return Err(gap_error("Hidden-dependent CSS can change Stack flow. Set overlap in Code."))
            }
        }
    }
    let lens=DefaultCascadeSnapshot::new(shared,width);
    // The parent/child flex properties must be static literals. A token
    // can change position/direction/order across a viewport without a
    // matching conditional declaration for the property itself.
    let literal=|layer:Uuid,prop:&str,default:&str|->Result<String>{
        let Some(d)=lens.get(layer,prop)else{return Ok(default.to_owned())};
        let raw=d.raw_value.trim().to_ascii_lowercase();
        if raw.contains("var(")||raw.contains("env(")||matches!(raw.as_str(),"inherit"|"initial"|"unset"|"revert"|"revert-layer"){
            return Err(gap_error("A computed Stack flow property cannot be reconciled safely. Use a literal layout property in Code."));
        }
        Ok(d.resolved_value.trim().to_ascii_lowercase())
    };
    let inherited_literal=|property:&str,default:&str|->Result<String>{
        for n in &ancestors{
            let mut values=std::collections::BTreeSet::new();
            for rule in &ast.rules{
                if rule.has_responsive_condition()||rule.has_scopes()||!rule.declarations.iter().any(|d|d.property==property||d.property=="all"){continue;}
                if rule.selectors.iter().any(|a|a.states.is_empty()&&node_matches(&a.base_selector,*n)){
                    for d in &rule.declarations{
                        if d.property==property{values.insert(d.value.trim().to_ascii_lowercase());}
                        else if d.property=="all" {return Err(gap_error("An inherited CSS reset can change Stack direction. Use explicit flow properties in Code."))}
                    }
                }
            }
            if let Some(style)=n.attr("style"){
                for d in crate::css_ast::parse_inline_style_declarations(&style){
                    if d.property==property{values.insert(d.value.trim().to_ascii_lowercase());}
                    else if d.property=="all"{return Err(gap_error("An inherited CSS reset can change Stack direction."))}
                }
            }
            if let Some(dir)=n.attr("dir").filter(|_|property=="direction"){
                values.insert(dir.trim().to_ascii_lowercase());
            }
            if values.len()>1{return Err(gap_error("Conflicting inherited direction or writing mode cannot be reconciled safely. Set an explicit Stack direction in Code."))}
            if let Some(value)=values.into_iter().next(){
                match value.as_str(){"inherit"|"unset"=>continue,"initial"=>return Ok(default.to_owned()),
                    "ltr"|"rtl" if property=="direction"=>return Ok(value),
                    "horizontal-tb" if property=="writing-mode"=>return Ok(value),
                    _=>return Err(gap_error("A computed or vertical writing direction cannot be reconciled safely. Use a literal horizontal Stack in Code."))}
            }
        }
        Ok(default.to_owned())
    };
    if !matches!(literal(id,"display","block")?.as_str(),"flex"|"inline-flex"|"block flex"|"inline flex"){
        return Err(gap_error("Set Gap to zero before changing the Stack to a non-flex layout."));
    }
    let direction=literal(id,"flex-direction","row")?;
    let wrap=literal(id,"flex-wrap","nowrap")?;
    let writing_mode=inherited_literal("writing-mode","horizontal-tb")?;
    let rtl=inherited_literal("direction","ltr")?=="rtl";
    let box_sizing=literal(id,"box-sizing","content-box")?;
    if !matches!(direction.as_str(),"row"|"row-reverse"|"column"|"column-reverse")||!matches!(wrap.as_str(),"nowrap"|"wrap"|"wrap-reverse"){
        return Err(gap_error("Unsupported Stack direction or wrapping."));
    }
    if wrap!="nowrap"&&box_sizing!="border-box"{return Err(gap_error("For wrapped negative gap use border-box sizing on the Stack in Code."))}
    let mut children=vec![];let mut excluded=vec![];let mut hidden_toggle=vec![];let mut dormant=vec![];
    // Wrapped overlap compensates at the parent's padding edge. The inner
    // box becomes smaller by |gap|, so child percentages (and its own
    // container units if this Stack is a query container) would otherwise
    // quietly change their authored base lengths. A responsive width on
    // the Stack itself is fine; only child-relative bases are constrained.
    let stack_container=lens.get(id,"container-type").is_some_and(|d|d.resolved_value.split_whitespace().any(|v|matches!(v,"inline-size"|"size")));
    let relative_length=|value:&str|{
        let value=value.to_ascii_lowercase();
        value.contains('%')||stack_container&&["cqw","cqh","cqi","cqb","cqmin","cqmax"].iter().any(|u|value.contains(u))
    };
    let relative_props=["width","height","min-width","min-height","max-width","max-height","flex","flex-basis",
        "margin","margin-top","margin-right","margin-bottom","margin-left","padding","padding-top","padding-right","padding-bottom","padding-left",
        "inline-size","block-size","min-inline-size","min-block-size","max-inline-size","max-block-size"];
    for child in direct{
        if matches!(child.node_name().as_deref(),Some("script"|"style"|"template"|"noscript")){continue;}
        let Some(child_id)=crate::layer_index::layer_hook(&child)?else{
            return Err(gap_error("Negative gap needs direct tagged Stack children without untracked wrappers."));
        };
        if index.get(child_id).and_then(|e|e.dom_parent)!=Some(id)||!parent.children.contains(&child_id){
            return Err(gap_error("Negative gap needs direct tagged Stack children."));
        }
        // Logical Fit anchors are not flex items; their hidden state
        // projects onto physically separate paint roots. Reconcile that
        // same visibility in canonical editor mutations and transient Play.
        let hidden_by_group=|id|{
            let mut at=index.editor_parent(id);
            while let Some(group)=at{
                if index.logical_members(group).is_some()
                    &&play_visibility.and_then(|v|v.get(&group)).copied().unwrap_or_else(||index.hides_logical_members(group)){
                    return true
                }
                at=index.editor_parent(group);
            }
            false
        };
        if index.logical_members(child_id).is_some()||hidden_by_group(child_id){
            excluded.push(child_id);continue;
        }
        let default_display=if child.has_attr("hidden")||child.node_name().as_deref()==Some("input")&&child.attr("type").as_deref()==Some("hidden"){"none"}else{"block"};
        let dynamic=child.attr("id").is_some_and(|dom_id|policy.hidden_targets.contains(dom_id.as_ref()));
        if dynamic{
            let dom_id=child.attr("id").unwrap();
            if doc.select("[id]").nodes().iter().filter(|n|n.attr("id").as_ref()==Some(&dom_id)).count()!=1
                ||lens.get(child_id,"all").is_some()
                ||child.attr("hidden").is_some_and(|v|v.eq_ignore_ascii_case("until-found"))
                ||lens.get(child_id,"animation-name").is_some_and(|v|v.resolved_value.trim()!="none")
                ||lens.get(child_id,"animation").is_some_and(|v|v.resolved_value.trim()!="none")
                ||lens.get(child_id,"transition-behavior").is_some_and(|v|v.resolved_value.contains("allow-discrete"))
                ||lens.get(child_id,"transition").is_some_and(|v|v.resolved_value.contains("allow-discrete"))
                ||lens.get(child_id,"display").is_some_and(|d|d.raw_value.trim()!="none"||!child.has_attr("hidden"))
                ||child.node_name().as_deref()==Some("input")&&child.attr("type").as_deref()==Some("hidden")
            {return Err(gap_error("A hidden toggle needs one ordinary item without an authored display override. Set overlap in Code."))}
            // CSS display:none from the conventional attribute reset is
            // allowed only on an actually hidden target; a static authored
            // none may remain hidden on removal and is refused below.
            if child.has_attr("hidden")&&lens.get(child_id,"display").is_some(){
                return Err(gap_error("A hidden toggle with authored display cannot be verified. Set overlap in Code."))
            }
        }
        let mut display=literal(child_id,"display",default_display)?;
        let position=literal(child_id,"position","static")?;
        if let Some(hidden)=play_visibility.and_then(|v|v.get(&child_id)){
            if *hidden{display="none".into()}else if display=="none"{display="block".into()}
        }
        let absolute=matches!(position.as_str(),"absolute"|"fixed");
        let dynamic_dormant=dynamic&&display=="none"&&child.has_attr("hidden")&&!absolute
            &&play_visibility.and_then(|v|v.get(&child_id))!=Some(&true);
        if (display=="none"&&!dynamic_dormant)||absolute{
            excluded.push(child_id);continue;
        }
        if dynamic{hidden_toggle.push(child_id);}

        if display=="contents"||!matches!(position.as_str(),"static"|"relative"){
            return Err(gap_error("Negative gap needs stable, direct Stack flow items."));
        }
        if wrap!="nowrap"{
            let active_relative=relative_props.iter().any(|p|lens.get(child_id,p).is_some_and(|d|
                relative_length(&d.raw_value)||relative_length(&d.resolved_value)));
            let dormant_relative=ast.rules.iter().any(|rule|
                rule.declarations.iter().any(|d|relative_props.contains(&d.property.as_str())&&relative_length(&d.value))
                &&rule.selectors.iter().any(|a|node_matches(&a.base_selector,child)));
            if active_relative||dormant_relative{
                return Err(gap_error("Use fixed or intrinsic child sizes for wrapped negative gap; relative child lengths depend on the changing inner box."));
            }
        }
        let order=literal(child_id,"order","0")?.parse::<i32>().map_err(|_|gap_error("CSS order cannot be reconciled."))?;
        let item=StackFlowChild{id:child_id,order,margins:std::array::from_fn(|_|"0px".into())};
        if dynamic_dormant{excluded.push(child_id);dormant.push(item)}else{children.push(item)}
    }
    if children.iter().chain(dormant.iter()).next().is_some_and(|first|children.iter().chain(dormant.iter()).any(|c|c.order!=first.order)){
        return Err(gap_error("Negative gap needs Stack items in the same CSS order."))}

    // Stable UUID order makes a pure DOM reorder change only HTML, not
    // the generated compensation rule order or unrelated CSS bytes.
    children.sort_by_key(|c|c.id);excluded.sort();
    hidden_toggle.sort();dormant.sort_by_key(|c|c.id);
    Ok(GapSourceFlow{flow:StackFlow{direction,writing_mode,rtl,wrap,children,excluded,unsupported:false,
        padding:std::array::from_fn(|_|"0px".into()),box_sizing,gap:["0px".into(),"0px".into()]},hidden_toggle,dormant})
}
fn checked_stack_flow_matches(measured:&StackFlow,authored:&StackFlow)->bool{
    !measured.unsupported&&measured.direction==authored.direction&&measured.writing_mode==authored.writing_mode
        &&measured.rtl==authored.rtl&&measured.wrap==authored.wrap&&measured.box_sizing==authored.box_sizing
        &&measured.children.iter().map(|c|(c.id,c.order)).collect::<std::collections::BTreeSet<_>>()
            ==authored.children.iter().map(|c|(c.id,c.order)).collect()
        &&measured.excluded.iter().copied().collect::<std::collections::BTreeSet<_>>()
            ==authored.excluded.iter().copied().collect()
}

fn build_gap_block(base:&SharedPageCode,id:Uuid,width:f64,gap:f64,flow:&StackFlow,runtime:&GapSourceFlow,previous:bool)->Result<String>{
    let lens=DefaultCascadeSnapshot::new(base,width);
    let wrap=flow.wrap!="nowrap";
    let main=flow.main_start();let cross=flow.cross_start();
    let sides=if wrap&&main!=cross{vec![main,cross]}else{vec![main]};
    let owner=gap_selector(id);
    let mut excluded=flow.excluded.clone();excluded.retain(|id|!runtime.hidden_toggle.contains(id));excluded.sort();
    let item=format!(":where([data-d],[data-desegnos-id]):not([data-d-gap-overlay]){}{}",
        excluded.iter().map(|id|format!(":not({})",gap_hook(*id))).collect::<String>(),
        runtime.hidden_toggle.iter().map(|id|format!(":not({}[hidden])",gap_hook(*id))).collect::<String>());
    let following=if wrap{format!("{owner} > {item}")}else{format!("{owner} > {item} ~ {item}")};
    let mut rules=format!("{owner}{{gap:0px!important;");
    let mut padding=Vec::new();
    for &side in &sides{
        if wrap{
            let prop=format!("padding-{}",side_name(side));
            let raw=gap_box_term(&lens,id,"padding",side,&flow.padding[side],previous)?;
            let value=format!("calc(({raw}) - ({gap}px))");
            rules.push_str(&format!("{prop}:{value}!important;"));
            padding.push((prop,value));
        }
    }
    rules.push_str("}\n");
    rules.push_str(&format!("{following}{{"));
    for &side in &sides{rules.push_str(&format!("margin-{}:{gap}px!important;",side_name(side)));}
    rules.push_str("}\n");
    let first=base.layer_index()?.get(id).and_then(|parent|parent.children.iter().find(|p|flow.children.iter().any(|c|c.id==**p))).copied();
    let mut expected_margins=Vec::new();
    let mut children=flow.children.iter().chain(runtime.dormant.iter()).collect::<Vec<_>>();children.sort_by_key(|c|c.id);
    for child in children{
        let mut decls=String::new();
        let dormant=runtime.dormant.iter().any(|c|c.id==child.id);
        for &side in &sides{
            let prop=format!("margin-{}",side_name(side));
            let raw=gap_box_term(&lens,child.id,"margin",side,&child.margins[side],previous||dormant)?;
            let value=if px_number(&raw)!=Some(0.){
                let value=format!("calc(({raw}) + ({gap}px))");
                decls.push_str(&format!("{prop}:{value}!important;"));
                value
            }else{number_px(gap)};
            if !dormant&&(wrap||Some(child.id)!=first){expected_margins.push((child.id,prop,value));}
        }
        if !decls.is_empty(){rules.push_str(&format!("{following}{}{{{decls}}}\n",gap_hook(child.id)));}
    }
    let block=format!("\n{GAP_MARKER}{id} {gap} */\n@layer desegnos-override {{\n{rules}}}\n/* end desegnos-negative-stack-gap:{id} */\n");
    let mut next=base.css.clone();next.push_str(&block);
    if !next.contains(LAYER){next=crate::page_code::prepend_layer_declaration(&next,&format!("{LAYER_RECEIPT}\n{LAYER}"));}
    let candidate=with_stylesheet(base,&next);
    let candidate=DefaultCascadeSnapshot::new(&candidate,width);
    if !candidate.verifies(id,"gap","0px"){return Err(gap_error("A stronger CSS declaration prevents negative gap."))}
    for (prop,value) in padding{
        if !candidate.verifies(id,&prop,&value){return Err(gap_error("A stronger Stack padding declaration prevents negative gap."))}
    }
    for (child,prop,value) in expected_margins{
        if !candidate.verifies(child,&prop,&value){return Err(gap_error("A stronger child margin declaration prevents negative gap."))}
    }
    Ok(block)
}

/// One canonical source-install gate for every negative Stack. Rebuild
/// generated selectors and authored margin terms from the new source, so
/// Position, layer visibility, copy/insert/delete, Code and AI cannot leave
/// a stale participant list. Pure reorder retains identical CSS.
pub(crate) fn reconcile_negative_stack_gaps(source:&SharedPageCode,width:f64)->Result<String>{
    reconcile_gap_css(source,width,None)
}
/// Transient Play visibility is known editor-owned state, never author JS.
/// Rebuild only negative-gap receipts from the original source and that state,
/// then splice them into the generated render CSS without changing the
/// saved document or the actual Play Show/Swap program.
pub(crate) fn play_visibility_gap_css(original:&SharedPageCode,css:&str,width:f64,visibility:&BTreeMap<Uuid,bool>)->Result<String>{
    if !original.css.contains(GAP_MARKER){return Ok(css.to_owned())}
    let mut source=original.clone();
    for (&id,&hidden) in visibility{
        if !hidden&&source.layer_index()?.get(id).is_some(){
            source.html=crate::code_index::patch_layer_attributes(&source.html,id,&[("hidden",None)])?;
        }
    }
    let checked=reconcile_gap_css(&source,width,Some(visibility))?;
    let mut next=css.to_owned();
    let mut replacements=Vec::new();
    for id in gap_ids(css){
        let Some((_,range))=gap_receipt(css,id)else{return Err(gap_error("A Play Stack gap rule is incomplete."))};
        let Some((_,output))=gap_receipt(&checked,id)else{return Err(gap_error("A Play Stack gap rule is missing."))};
        // Preserve adjacent authored text and avoid shared newline overlap.
        let mut range=range;
        if css.as_bytes().get(range.start)==Some(&b'\n'){range.start+=1;}
        if css.as_bytes().get(range.end.saturating_sub(1))==Some(&b'\n'){range.end-=1;}
        replacements.push((range,checked[output].trim_matches('\n').to_owned()));
    }
    replacements.sort_by_key(|(range,_)|range.start);
    for (range,block) in replacements.into_iter().rev(){next.replace_range(range,&block)}
    Ok(next)
}
fn reconcile_gap_css(source:&SharedPageCode,width:f64,play_visibility:Option<&BTreeMap<Uuid,bool>>)->Result<String>{
    if !source.css.contains(GAP_MARKER){
        if source.css.contains("/* end desegnos-negative-stack-gap:")||source.css.contains(":not(#__desegnos_gap)"){
            return Err(gap_error("Remove the complete managed negative-gap CSS block, not just its marker."));
        }
        return Ok(source.css.clone())
    }
    let ids=gap_ids(&source.css);
    let mut blocks=ids.iter().copied().filter_map(|id|gap_receipt(&source.css,id).map(|(gap,mut range)|{
        // A pasted receipt may be immediately adjacent to another receipt.
        // Own its generated text, not the shared separating newline.
        if source.css.as_bytes().get(range.start)==Some(&b'\n'){range.start+=1;}
        if source.css.as_bytes().get(range.end.saturating_sub(1))==Some(&b'\n'){range.end-=1;}
        (id,gap,range)
    })).collect::<Vec<_>>();
    if blocks.is_empty()||blocks.len()!=ids.len()||ids.iter().copied().collect::<std::collections::BTreeSet<_>>().len()!=ids.len(){
        return Err(gap_error("The negative Stack gap rule was edited incompletely. Remove/re-add Gap in Code."))
    }
    blocks.sort_by_key(|(_,_,r)|r.start);
    if blocks.windows(2).any(|w|w[0].2.end>w[1].2.start){return Err(gap_error("Overlapping managed Stack gap rules need Code repair."))}

    let mut base_css=source.css.clone();
    for (_,_,range) in blocks.iter().rev(){base_css.replace_range(range.clone(),"");}
    let mut base=source.clone();base.css=base_css;
    let index=base.layer_index()?;
    let mut replacements=Vec::new();
    for (id,gap,range) in blocks{
        let block=if index.get(id).is_none(){String::new()}else{
            let runtime=stack_flow_from_source(&base,id,width,play_visibility)?;
            build_gap_block(&base,id,width,gap,&runtime.flow,&runtime,true)?.trim_matches('\n').to_owned()
        };
        replacements.push((range,block));
    }
    let mut next=source.css.clone();
    for (range,block) in replacements.into_iter().rev(){next.replace_range(range,&block);}
    if next.contains(GAP_MARKER)&&!next.contains(LAYER){next=crate::page_code::prepend_layer_declaration(&next,&format!("{LAYER_RECEIPT}\n{LAYER}"));}
    Ok(crate::document_ratio::cleanup_modifier_layer(&next))
}

impl CascadeWriter {
    /// Enter negative gap as checked, responsive browser margin layout.
    /// The measured topology must agree with representable source; the
    /// canonical install gate will reconcile every later source change.
    pub fn set_stack_gap(code:&mut PageCode,id:Uuid,width:f64,gap:f64,flow:&StackFlow)->Result<()>{
        if !gap.is_finite()||gap.abs()>100000.{return Err(gap_error("Enter a finite pixel gap."))}
        let mut base=code.clone();let prior=gap_receipt(&base.css,id);
        if let Some((_,range))=&prior{base.css.replace_range(range.clone(),"");base.css=crate::document_ratio::cleanup_modifier_layer(&base.css);}
        if gap>=0.{
            let result=Self::write_scoped_property(&base.html,&base.css,id,width,STATE,"gap",&number_px(gap));
            if !result.verified{return Err(gap_error("A stronger CSS declaration controls the Stack gap."))}
            code.css=result.css;return Ok(())
        }
        let shared=SharedPageCode::from(base.clone());
        if shared.layer_index()?.locked_by_ancestry(id){return Err(gap_error("Unlock the Stack before editing its gap."))}
        let inferred=stack_flow_from_source(&shared,id,width,None)?;
        if !checked_stack_flow_matches(flow,&inferred.flow){return Err(gap_error("Browser and authored Stack flow differ. Set the dynamic layout overlap in Code."))}
        let block=build_gap_block(&shared,id,width,gap,flow,&inferred,prior.is_some())?;
        let mut next=base.css;next.push_str(&block);
        if !next.contains(LAYER){next=crate::page_code::prepend_layer_declaration(&next,&format!("{LAYER_RECEIPT}\n{LAYER}"));}
        code.css=next;Ok(())
    }

    /// Edit authored/effective padding under a wrapped overlap receipt. Its
    /// actual browser padding includes compensation and is not the property
    /// the user intended to edit. Rebuild compensation after checked base
    /// writes, in one document transaction.
    pub fn edit_wrapped_stack_padding(code:&mut PageCode,id:Uuid,width:f64,flow:&StackFlow,changes:&[(String,String)])->Result<()>{
        let Some((gap,range))=gap_receipt(&code.css,id)else{return Err(gap_error("This Stack has no negative gap."))};
        if negative_stack_gap_padding_sides(&code.css,id).is_empty(){return Err(gap_error("This Stack has no wrapped overlap padding."))}
        let mut base=code.clone();
        let block=base.css[range.clone()].to_owned();
        base.css.replace_range(range,"");
        for (property,value) in changes{
            let result=Self::write_scoped_property(&base.html,&base.css,id,width,STATE,property,value);
            if !result.verified{return Err(gap_error("A stronger CSS rule controls the Stack padding."))}
            base.css=result.css;
        }
        // Keep the old receipt only to communicate that measured margins and
        // padding are currently compensated; set_stack_gap strips it before
        // reading the newly changed base.
        base.css.push_str(&block);
        Self::set_stack_gap(&mut base,id,width,gap,flow)?;
        code.css=base.css;Ok(())
    }
}

#[cfg(test)]
mod gap_tests{
    use super::*;
    #[test]
    fn negative_stack_gap_is_valid_css_preserves_margin_and_restores_positive(){
        let p=Uuid::from_u128(12);let a=Uuid::from_u128(13);let b=Uuid::from_u128(14);
        let css=".stack{display:flex;gap:16px;box-sizing:border-box;padding:8px}.card{margin-left:4px}".to_owned();
        let mut code=PageCode{html:format!("<main><div class=\"stack\" data-d=\"{p}\"><div class=\"card\" data-d=\"{a}\"></div><div class=\"card\" data-d=\"{b}\"></div></div></main>"),css:css.clone(),js:String::new()};
        let flow=StackFlow{direction:"row".into(),writing_mode:"horizontal-tb".into(),rtl:false,wrap:"nowrap".into(),children:[a,b].into_iter().map(|id|StackFlowChild{id,order:0,margins:["0px".into(),"0px".into(),"0px".into(),"4px".into()]}).collect(),excluded:vec![],unsupported:false,padding:std::array::from_fn(|_|"8px".into()),box_sizing:"border-box".into(),gap:["16px".into(),"16px".into()]};
        CascadeWriter::set_stack_gap(&mut code,p,1440.,-12.,&flow).unwrap();
        assert_eq!(negative_stack_gap(&code.css,p),Some(-12.));
        assert!(code.css.contains("margin-left:calc((4px) + (-12px))"));
        assert!(!code.css.contains("gap:-12px"));
        CascadeWriter::set_stack_gap(&mut code,p,1440.,-8.,&flow).unwrap();
        assert_eq!(negative_stack_gap(&code.css,p),Some(-8.));
        CascadeWriter::set_stack_gap(&mut code,p,1440.,0.,&flow).unwrap();
        assert!(negative_stack_gap(&code.css,p).is_none());assert!(code.css.contains(".card{margin-left:4px}"));
        assert!(!code.css.contains("desegnos-negative-stack-gap"));
        assert_eq!(px_number(&CascadeLens::new(&code.html,&code.css,1440.).get(p,STATE,"gap").unwrap().resolved_value),Some(0.));
        let mut wrapped=flow.clone();wrapped.wrap="wrap".into();
        code.css=css.replace("display:flex;","display:flex;flex-wrap:wrap;");
        let mut percent=code.clone();percent.css.push_str(".card{width:50%}");
        let before=percent.clone();
        assert!(CascadeWriter::set_stack_gap(&mut percent,p,1440.,-12.,&wrapped).is_err());
        assert_eq!(percent,before);
        CascadeWriter::set_stack_gap(&mut code,p,1440.,-12.,&wrapped).unwrap();
        assert!(code.css.contains("padding-left:calc((8px) - (-12px))"));
        assert!(code.css.contains("padding-top:calc((8px) - (-12px))"));
        assert_eq!(negative_stack_gap_padding_sides(&code.css,p),vec![0,3]);
        CascadeWriter::edit_wrapped_stack_padding(&mut code,p,1440.,&wrapped,&[("padding-left".into(),"24px".into())]).unwrap();
        assert!(code.css.contains("padding-left:calc((24px) - (-12px))"));
        CascadeWriter::ignore_stack(&mut code,a,p,1440.,StackPin{left:10.,top:10.,width:30.,height:40.,parent_relative:true},None).unwrap();
        let (_,range)=gap_receipt(&code.css,p).unwrap();assert!(code.css[range].contains(&format!(":not({})",gap_hook(a))));
        CascadeWriter::remove_ignore_stack(&mut code,a).unwrap();
        let (_,range)=gap_receipt(&code.css,p).unwrap();assert!(!code.css[range].contains(&format!(":not({})",gap_hook(a))));
        // A whole Stack copy can append its receipt adjoining the old one.
        // Rebuild both without consuming a shared newline or targeting the
        // original parent's authored spacing.
        let q=Uuid::from_u128(113);let x=Uuid::from_u128(114);let y=Uuid::from_u128(115);
        let map=BTreeMap::from([(p,q),(a,x),(b,y)]);
        let (_,range)=gap_receipt(&code.css,p).unwrap();
        let copied=remap_gap_copy(code.css[range].trim(),&map).unwrap();
        let markup=code.html.replace(&p.to_string(),&q.to_string()).replace(&a.to_string(),&x.to_string()).replace(&b.to_string(),&y.to_string());
        code.html.push_str(&markup);
        code.css.push_str(&copied);
        let reconciled=reconcile_negative_stack_gaps(&SharedPageCode::new(code.clone()),1440.).unwrap();
        assert_eq!(negative_stack_gap(&reconciled,p),Some(-12.));
        assert_eq!(negative_stack_gap(&reconciled,q),Some(-12.));
    }
    #[test]
    fn negative_gap_respects_physical_members_of_logical_group_visibility(){
        let [p,g,a,b,c]=[201,202,203,204,205].map(Uuid::from_u128);
        let mut source=SharedPageCode::new(PageCode{
            html:format!("<main><div data-d='{p}' class='stack'><div data-d='{g}' data-d-kind='group' style='display:none'></div><div data-d='{a}' class='item'></div><div data-d='{b}' class='item'></div><div data-d='{c}' class='item'></div></div></main>"),
            css:".stack{display:flex;box-sizing:border-box;gap:20px}.item{width:100px;height:80px}".into(),js:String::new()
        }).with_logical_groups(BTreeMap::from([(g,vec![a,b])])).unwrap();
        let flow=StackFlow{direction:"row".into(),writing_mode:"horizontal-tb".into(),rtl:false,wrap:"nowrap".into(),children:[a,b,c].into_iter().map(|id|StackFlowChild{id,order:0,margins:std::array::from_fn(|_|"0px".into())}).collect(),
            excluded:vec![g],unsupported:false,padding:std::array::from_fn(|_|"0px".into()),box_sizing:"border-box".into(),gap:["20px".into(),"20px".into()]};
        let runtime=stack_flow_from_source(&source,p,900.,None).unwrap();
        let block=build_gap_block(&source,p,900.,-12.,&flow,&runtime,false).unwrap();
        source.css.push_str(&block);
        let hidden=crate::document_group_play_visibility(&source,g,false).unwrap();
        let css=reconcile_negative_stack_gaps(&hidden,900.).unwrap();
        for member in [a,b]{assert!(css.contains(&format!(":not({})",gap_hook(member))),"canonical hidden group member excluded: {member}");}
        let play=play_visibility_gap_css(&source,&source.css,900.,&BTreeMap::from([(g,true)])).unwrap();
        for member in [a,b]{assert!(play.contains(&format!(":not({})",gap_hook(member))),"Play hidden group member excluded: {member}");}
        let shown=play_visibility_gap_css(&hidden,&css,900.,&BTreeMap::from([(g,false)])).unwrap();
        for member in [a,b]{assert!(!shown.contains(&format!(":not({})",gap_hook(member))),"Play shown group member participates: {member}");}
    }

}
