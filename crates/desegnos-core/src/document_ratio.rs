//! Reversible CSS aspect-ratio sizing. This is document state, distinct from
//! the editor's temporary transform aspect lock.
use crate::{BrowserLayerContainers, CascadeLens, CascadeState, CascadeWriter, Error, PageCode, Rect, Result, SharedPageCode};
use crate::cascade::{modifier_source,verify_modifier_value};
use std::collections::{BTreeMap,BTreeSet};
use std::ops::Range;
use uuid::Uuid;

const STATE:CascadeState=CascadeState::Default;
const LAYER:&str="@layer desegnos-override;";
const RECEIPT:&str="/* desegnos-ratio-override-layer */";

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum RatioDriver { Width, Height }
impl RatioDriver {
    pub fn derived(self)->&'static str {match self {Self::Width=>"height",Self::Height=>"width"}}
    fn label(self)->&'static str {match self {Self::Width=>"width",Self::Height=>"height"}}
}

#[derive(Clone,Copy,Debug,PartialEq)]
pub struct DocumentRatio {pub width:f64,pub height:f64}
impl DocumentRatio {
    pub fn new(width:f64,height:f64)->Option<Self> {
        (width.is_finite()&&height.is_finite()&&width>0.&&height>0.
            &&(width/height).is_finite()&&width/height>0.).then_some(Self{width,height})
    }
    pub fn parse(raw:&str)->Option<Self> {
        let raw=raw.trim();
        let raw=raw.strip_prefix("auto ").unwrap_or(raw).trim();
        let (w,h)=raw.split_once('/').or_else(||raw.split_once(':')).unwrap_or((raw,"1"));
        Self::new(w.trim().parse().ok()?,h.trim().parse().ok()?)
    }
    pub fn css(self)->String {format!("{} / {}",self.width,self.height)}
}

fn marker(id:Uuid)->String {format!("/* desegnos-aspect-ratio:{id} ")}
fn end_marker(id:Uuid)->String {format!("/* end desegnos-aspect-ratio:{id} */")}
fn receipt(css:&str,id:Uuid)->Option<(RatioDriver,Range<usize>)> {
    let prefix=marker(id);let start=css.find(&prefix)?;let body=start+prefix.len();
    let header=css[body..].find(" */")?;
    let driver=match &css[body..body+header] {"width"=>RatioDriver::Width,"height"=>RatioDriver::Height,_=>return None};
    let end_marker=end_marker(id);let end=body+header+css[body+header..].find(&end_marker)?+end_marker.len();
    let start=if start>0&&css.as_bytes()[start-1]==b'\n'{start-1}else{start};
    let end=if css.as_bytes().get(end)==Some(&b'\n'){end+1}else{end};
    Some((driver,start..end))
}
pub fn document_ratio_driver(css:&str,id:Uuid)->Option<RatioDriver> {receipt(css,id).map(|(d,_)|d)}
pub fn document_ratio_alignment(css:&str,id:Uuid)->Option<&'static str> {
    let (_,range)=receipt(css,id)?;
    let block=&css[range];
    if block.contains("align-self:start"){Some("align-self")}
    else if block.contains("justify-self:start"){Some("justify-self")}
    else{None}
}


fn receipts(css:&str)->Vec<Uuid> {
    css.match_indices("/* desegnos-aspect-ratio:").filter_map(|(at,prefix)|{
        let id=Uuid::parse_str(css[at+prefix.len()..].split_whitespace().next()?).ok()?;
        receipt(css,id).map(|_|id)
    }).collect()
}
pub(crate) fn take_ratio_copy_receipts(css:&str,ids:&BTreeSet<Uuid>)->(String,Vec<String>){
    let mut rest=css.to_owned();let mut copied=Vec::new();
    for id in receipts(css){
        if ids.contains(&id)&&let Some((_,range))=receipt(&rest,id){
            copied.push(rest[range.clone()].trim().to_owned());rest.replace_range(range,"");
        }
    }
    (cleanup_modifier_layer(&rest),copied)
}
pub(crate) fn remap_ratio_copy_receipt(css:&str,ids:&BTreeMap<Uuid,Uuid>)->Option<String>{
    let markers=receipts(css);let [id]=markers.as_slice() else{return None;};
    let (_,range)=receipt(css,*id)?;
    if !css[..range.start].trim().is_empty()||!css[range.end..].trim().is_empty(){return None;}
    let new=ids.get(id)?;
    Some(css.replace(&id.to_string(),&new.to_string()))
}
pub(crate) fn ensure_ratio_copy_layer(css:&mut String,block:&str){
    if block.contains(":not(#desegnos-ratio-")&&block.contains("@layer desegnos-override {")&&!css.contains(LAYER){
        *css=crate::page_code::prepend_layer_declaration(css,&format!("{RECEIPT}\n{LAYER}"));
    }
}
pub(crate) fn strip_removed_ratio_modifiers(css:&str,removed:&BTreeSet<Uuid>)->String{
    let mut next=css.to_owned();
    for id in receipts(css){if removed.contains(&id)&&let Some((_,range))=receipt(&next,id){next.replace_range(range,"");}}
    cleanup_modifier_layer(&next)
}
pub(crate) fn reconcile_ratio_modifiers(html:&str,css:&str)->Result<String>{
    let ids=receipts(css);if ids.is_empty(){return Ok(css.to_owned());}
    let index=crate::LayerIndex::parse(html)?;
    let removed=ids.into_iter().filter(|id|index.get(*id).is_none()).collect();
    Ok(strip_removed_ratio_modifiers(css,&removed))
}

fn selector(id:Uuid)->String {
    let suffix=format!(":not(#_):not(#_):not(#_):not(#_):not(#desegnos-ratio-{id})");
    format!("[data-d=\"{id}\"]{suffix},[data-desegnos-id=\"{id}\"]{suffix}")
}
fn candidate(source:&str,id:Uuid,driver:RatioDriver,decls:&BTreeMap<&str,String>,hi:&BTreeSet<&str>)->String {
    let mut out=source.to_owned();
    let sel=selector(id);
    out.push_str(&format!("\n{}{} */\n",marker(id),driver.label()));
    for important in [false,true] {
        let props=decls.iter().filter(|(k,_)|hi.contains(**k)==important).collect::<Vec<_>>();
        if props.is_empty(){continue;}
        if important {out.push_str("@layer desegnos-override {\n");}
        out.push_str(&sel);out.push('{');
        for (prop,value) in props {
            out.push_str(prop);out.push(':');out.push_str(value);
            if important {out.push_str("!important");}out.push(';');
        }
        out.push_str("}\n");
        if important {out.push_str("}\n");}
    }
    out.push_str(&end_marker(id));out.push('\n');
    if !hi.is_empty()&&!out.contains(LAYER) {
        out=crate::page_code::prepend_layer_declaration(&out,&format!("{RECEIPT}\n{LAYER}"));
    }
    out
}

pub(crate) fn cleanup_modifier_layer(css:&str)->String {
    // Independent additive modifiers can share the first-priority editor
    // layer. Its declaration belongs to the editor only if one introduced
    // it explicitly. Never remove an authored layer declaration.
    const STACK:&str="/* desegnos-stack-override-layer */";
    const TYPOGRAPHY:&str=crate::document_typography::LAYER_RECEIPT;
    if !css.contains(RECEIPT)&&!css.contains(STACK)&&!css.contains(TYPOGRAPHY){return css.to_owned();}
    let mut next=crate::page_code::strip_override_layer_statement_if_unused(css);
    if !next.contains(LAYER){
        for tag in [RECEIPT,STACK,TYPOGRAPHY] {next=next.replace(&format!("{tag}\n"),"");}
    }
    next
}

impl CascadeWriter {
    /// Persist a ratio and its automatic axis as one source transaction.
    /// A separate scoped rule keeps the pre-existing dimension intact for ×.
    pub fn set_document_aspect_ratio(code:&mut PageCode,id:Uuid,width:f64,ratio:DocumentRatio,
        driver:RatioDriver,align_override:Option<&str>,geometry:Option<&BrowserLayerContainers>)->Result<()> {
        let ratio=DocumentRatio::new(ratio.width,ratio.height).ok_or_else(||Error("Enter a positive aspect ratio.".into()))?;
        let shared=SharedPageCode::new(code.clone());
        let index=shared.layer_index()?;
        if index.get(id).is_none()||index.locked_by_ancestry(id){return Err(Error("Choose an unlocked artwork layer.".into()));}
        let mut source=code.css.clone();
        if let Some((_,range))=receipt(&source,id){source.replace_range(range,"");}
        let mut decls=BTreeMap::from([("aspect-ratio",ratio.css()),(driver.derived(),"auto".into())]);
        if let Some(prop @ ("align-self"|"justify-self"))=align_override {decls.insert(prop,"start".into());}
        // The derived axis belongs to the ratio while it is active. Give
        // it the editor layer priority, with specificity above the Stack
        // pin, so Add order never overrides automatic sizing. The hidden
        // numeric Stack pin is still available when the ratio is removed.
        let mut hi=BTreeSet::from([driver.derived()]);
        let plain=candidate(&source,id,driver,&decls,&BTreeSet::new());
        let plain_shared=modifier_source(code,&plain);
        let ast=crate::CssDocument::parse(&source);
        let lens=CascadeLens::from_shared(&plain_shared,width);
        let lens=if let Some(g)=geometry{lens.with_container_geometry(g)}else{lens};
        for (prop,value) in &decls {
            let stronger=lens.get(id,STATE,prop).is_some_and(|d|match d.origin {
                crate::RuleOrigin::AuthorRule{important,..}|crate::RuleOrigin::ManagedOverride{important,..}|crate::RuleOrigin::InlineStyle{important}=>important
            });
            let dormant=ast.rules.iter().any(|r|r.has_responsive_condition()&&r.declarations.iter().any(|d|
                d.important&&crate::cascade::inline_shorthand_covers_property(&d.property,prop)));
            if stronger||dormant||!verify_modifier_value(&plain_shared,width,id,prop,value,geometry){hi.insert(*prop);}
        }
        let next=candidate(&source,id,driver,&decls,&hi);
        let next_shared=modifier_source(code,&next);
        if decls.iter().any(|(prop,value)|!verify_modifier_value(&next_shared,width,id,prop,value,geometry)) {
            return Err(Error("A stronger CSS rule prevents this aspect ratio. No artwork was changed.".into()));
        }
        code.css=cleanup_modifier_layer(&next);
        Ok(())
    }
    pub fn remove_document_aspect_ratio(code:&mut PageCode,id:Uuid,width:f64,
        geometry:Option<&BrowserLayerContainers>)->Result<()> {
        if let Some((_,range))=receipt(&code.css,id){
            let mut next=code.css.clone();next.replace_range(range,"");code.css=cleanup_modifier_layer(&next);
            return Ok(());
        }
        let next=Self::remove_or_suppress_property_with_geometry(&code.html,&code.css,id,width,STATE,
            "aspect-ratio","auto",geometry,true);
        if !next.verified {return Err(Error("Could not remove the authored aspect ratio without changing other artwork.".into()));}
        code.css=next.css;Ok(())
    }
}

/// A constrained resize writes the driving dimension, never a fixed value
/// for the automatic axis. If a vertical-only drag reaches the gateway,
/// preserve the observed proportion by converting it to a driver delta.
pub(crate) fn constrain_ratio_resize(css:&str,id:Uuid,before:Rect,mut after:Rect)->Rect {
    match document_ratio_driver(css,id) {
        Some(RatioDriver::Width)=>{
            if before.width==after.width&&before.height!=after.height&&before.height>0. {
                after.width=before.width*after.height/before.height;
            }
            after.height=before.height;
        }
        Some(RatioDriver::Height)=>{
            if before.height==after.height&&before.width!=after.width&&before.width>0. {
                after.height=before.height*after.width/before.width;
            }
            after.width=before.width;
        }
        None=>{}
    }
    after
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn ratio_preserves_responsive_width_restores_fixed_height_and_allows_resize(){
        let id=Uuid::from_u128(2);
        let css=".card{width:50%;height:140px;min-height:20px}".to_owned();
        let mut code=PageCode{html:format!(r#"<main><div data-d="{id}" class="card"></div></main>"#),css:css.clone(),js:String::new()};
        CascadeWriter::set_document_aspect_ratio(&mut code,id,1440.,DocumentRatio::new(16.,9.).unwrap(),RatioDriver::Width,None,None).unwrap();
        let lens=CascadeLens::new(&code.html,&code.css,1440.);
        assert_eq!(lens.get(id,STATE,"width").unwrap().resolved_value,"50%");
        assert_eq!(lens.get(id,STATE,"height").unwrap().resolved_value,"auto");
        assert_eq!(document_ratio_driver(&code.css,id),Some(RatioDriver::Width));
        let before=Rect{x:0.,y:0.,width:720.,height:405.};
        let after=Rect{width:640.,height:360.,..before};
        assert_eq!(constrain_ratio_resize(&code.css,id,before,after).height,405.);
        CascadeWriter::remove_document_aspect_ratio(&mut code,id,1440.,None).unwrap();
        assert_eq!(code.css,css);
        for bad in ["0/9","-2/1","NaN/1","3/0","1e999/1","bad"]{assert!(DocumentRatio::parse(bad).is_none());}
    }
    #[test]
    fn ratio_and_ignore_stack_coexist_and_release_only_their_own_rules(){
        let parent=Uuid::from_u128(1);let id=Uuid::from_u128(2);
        let css=".stack{display:flex}.card{width:120px;height:60px}".to_owned();
        let mut code=PageCode{html:format!(r#"<main><div data-d="{parent}" class="stack"><div data-d="{id}" class="card"></div></div></main>"#),css:css.clone(),js:String::new()};
        CascadeWriter::ignore_stack(&mut code,id,parent,1440.,crate::StackPin{left:10.,top:20.,width:120.,height:60.,parent_relative:true},None).unwrap();
        CascadeWriter::set_document_aspect_ratio(&mut code,id,1440.,DocumentRatio::new(2.,1.).unwrap(),RatioDriver::Width,None,None).unwrap();
        let before=Rect{x:10.,y:20.,width:120.,height:60.};
        let after=Rect{x:25.,y:35.,width:180.,height:90.};
        crate::authored_geometry::place_in_document(&mut code,id,before,after,1440.,true).unwrap();
        let lens=CascadeLens::new(&code.html,&code.css,1440.);
        assert_eq!(lens.get(id,STATE,"width").unwrap().resolved_value,"180px");
        assert_eq!(lens.get(id,STATE,"height").unwrap().resolved_value,"auto");
        assert_eq!(lens.get(id,STATE,"left").unwrap().resolved_value,"25px");
        CascadeWriter::remove_document_aspect_ratio(&mut code,id,1440.,None).unwrap();
        assert_eq!(CascadeLens::new(&code.html,&code.css,1440.).get(id,STATE,"height").unwrap().resolved_value,"60px");
        CascadeWriter::remove_ignore_stack(&mut code,id).unwrap();
        assert_eq!(code.css,css);
    }

    #[test]
    fn adding_stack_after_ratio_never_replaces_automatic_axis(){
        let parent=Uuid::from_u128(1);let id=Uuid::from_u128(2);
        let css=".stack{display:flex}.card{width:120px;height:80px!important}".to_owned();
        let mut code=PageCode{html:format!(r#"<main><div data-d="{parent}" class="stack"><div data-d="{id}" class="card"></div></div></main>"#),css:css.clone(),js:String::new()};
        CascadeWriter::set_document_aspect_ratio(&mut code,id,1440.,DocumentRatio::new(2.,1.).unwrap(),RatioDriver::Width,Some("align-self"),None).unwrap();
        CascadeWriter::ignore_stack(&mut code,id,parent,1440.,crate::StackPin{left:10.,top:20.,width:120.,height:60.,parent_relative:true},None).unwrap();
        let before=Rect{x:10.,y:20.,width:120.,height:60.};let after=Rect{width:180.,height:90.,..before};
        crate::authored_geometry::place_in_document(&mut code,id,before,after,1440.,true).unwrap();
        let lens=CascadeLens::new(&code.html,&code.css,1440.);
        assert_eq!(lens.get(id,STATE,"width").unwrap().resolved_value,"180px");
        assert_eq!(lens.get(id,STATE,"height").unwrap().resolved_value,"auto");
        let mut remove_stack_first=code.clone();
        CascadeWriter::remove_ignore_stack(&mut remove_stack_first,id).unwrap();
        let lens=CascadeLens::new(&remove_stack_first.html,&remove_stack_first.css,1440.);
        assert_eq!(lens.get(id,STATE,"height").unwrap().resolved_value,"auto");
        assert_eq!(lens.get(id,STATE,"align-self").unwrap().resolved_value,"start");
        CascadeWriter::remove_document_aspect_ratio(&mut remove_stack_first,id,1440.,None).unwrap();
        assert_eq!(remove_stack_first.css,css);
        CascadeWriter::remove_document_aspect_ratio(&mut code,id,1440.,None).unwrap();
        assert_eq!(CascadeLens::new(&code.html,&code.css,1440.).get(id,STATE,"height").unwrap().resolved_value,"60px");
        CascadeWriter::remove_ignore_stack(&mut code,id).unwrap();
        assert_eq!(code.css,css);
    }

    #[test]
    fn copied_ratio_keeps_automatic_axis_receipt_and_removes_cleanly(){
        let id=Uuid::from_u128(1);let copy=Uuid::from_u128(2);
        let css=".card{width:50%;height:120px}".to_owned();
        let mut code=PageCode{html:format!(r#"<main><div data-d="{id}" class="card"></div></main>"#),css:css.clone(),js:String::new()};
        CascadeWriter::set_document_aspect_ratio(&mut code,id,1440.,DocumentRatio::new(7.,5.).unwrap(),RatioDriver::Width,None,None).unwrap();
        let (rest,rules)=take_ratio_copy_receipts(&code.css,&[id].into_iter().collect());
        assert_eq!(rest,css);assert_eq!(rules.len(),1);
        let mapped=remap_ratio_copy_receipt(&rules[0],&BTreeMap::from([(id,copy)])).unwrap();
        let mut dest=PageCode{html:code.html.replace(&id.to_string(),&copy.to_string()),css:css.clone(),js:String::new()};
        ensure_ratio_copy_layer(&mut dest.css,&mapped);
        dest.css.push_str(&format!("\n{mapped}\n"));
        assert_eq!(document_ratio_driver(&dest.css,copy),Some(RatioDriver::Width));
        assert_eq!(CascadeLens::new(&dest.html,&dest.css,1440.).get(copy,STATE,"height").unwrap().resolved_value,"auto");
        CascadeWriter::remove_document_aspect_ratio(&mut dest,copy,1440.,None).unwrap();
        assert_eq!(dest.css,css);
    }

    #[test]
    fn deleting_last_marker_is_a_css_change_even_without_other_scoped_rules(){
        let parent=Uuid::from_u128(1);let id=Uuid::from_u128(2);
        let css=".stack{display:flex}.card{width:120px;height:60px}".to_owned();
        let html=format!(r#"<main><div data-d="{parent}" class="stack"><div data-d="{id}" class="card"></div></div></main>"#);
        let mut code=PageCode{html,css:css.clone(),js:String::new()};
        CascadeWriter::ignore_stack(&mut code,id,parent,1440.,crate::StackPin{left:10.,top:20.,width:120.,height:60.,parent_relative:true},None).unwrap();
        CascadeWriter::set_document_aspect_ratio(&mut code,id,1440.,DocumentRatio::new(2.,1.).unwrap(),RatioDriver::Width,None,None).unwrap();
        let remaining=format!(r#"<main><div data-d="{parent}" class="stack"></div><div class="card"></div></main>"#);
        let cleaned=crate::code_index::clean_removed_code(&code,Some(remaining),&[id].into_iter().collect()).unwrap();
        assert!(!cleaned.css.contains("desegnos-ignore-stack:")&&!cleaned.css.contains("desegnos-aspect-ratio:"));
        assert_eq!(cleaned.css,css);
    }

    #[test]
    fn aspect_ratio_important_height_and_shared_ratio_are_reversible(){
        let id=Uuid::from_u128(1);let sibling=Uuid::from_u128(2);
        let css="@layer components{main .card{height:160px!important;aspect-ratio:3/2!important}}.card{width:50%}".to_owned();
        let mut code=PageCode{html:format!(r#"<main><div data-d="{id}" class="card"></div><div data-d="{sibling}" class="card"></div></main>"#),css:css.clone(),js:String::new()};
        CascadeWriter::set_document_aspect_ratio(&mut code,id,1440.,DocumentRatio::new(4.,3.).unwrap(),RatioDriver::Width,Some("align-self"),None).unwrap();
        let lens=CascadeLens::new(&code.html,&code.css,1440.);
        assert_eq!(lens.get(id,STATE,"height").unwrap().resolved_value,"auto");
        assert_eq!(lens.get(sibling,STATE,"height").unwrap().resolved_value,"160px");
        CascadeWriter::remove_document_aspect_ratio(&mut code,id,1440.,None).unwrap();
        assert_eq!(code.css,css);
    }
}
