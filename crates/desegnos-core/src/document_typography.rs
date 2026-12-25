//! Reversible, scoped typography modifiers. Compound CSS (notably the
//! legacy line-clamp box) is kept separate from existing layout declarations.
use crate::{BrowserLayerContainers, CascadeLens, CascadeState, CascadeWriter, Error, PageCode, Result, RuleOrigin, SharedPageCode};
use crate::cascade::{modifier_source, verify_modifier_value};
use std::{collections::{BTreeMap,BTreeSet},ops::Range};
use uuid::Uuid;

const STATE:CascadeState=CascadeState::Default;
const PREFIX:&str="/* desegnos-typography:";
const LAYER:&str="@layer desegnos-override;";
pub(crate) const LAYER_RECEIPT:&str="/* desegnos-typography-override-layer */";

#[derive(Clone,Copy,Debug,PartialEq,Eq,PartialOrd,Ord)]
pub enum TypographyModifier { Wrap, MaxLines, ParagraphSpacing, TabularNumbers }
impl TypographyModifier {
    pub const ALL:[Self;4]=[Self::Wrap,Self::MaxLines,Self::ParagraphSpacing,Self::TabularNumbers];
    pub fn key(self)->&'static str { match self {Self::Wrap=>"wrap",Self::MaxLines=>"max-lines",Self::ParagraphSpacing=>"paragraph-spacing",Self::TabularNumbers=>"tabular-numbers"} }
    pub fn label(self)->&'static str { match self {Self::Wrap=>"Text wrap",Self::MaxLines=>"Max lines",Self::ParagraphSpacing=>"Paragraph spacing",Self::TabularNumbers=>"Tabular numbers"} }
}

fn marker(id:Uuid,modifier:TypographyModifier)->String {format!("{PREFIX}{id}:{} */",modifier.key())}
fn end_marker(id:Uuid,modifier:TypographyModifier)->String {format!("/* end desegnos-typography:{id}:{} */",modifier.key())}
fn receipt(css:&str,id:Uuid,modifier:TypographyModifier)->Option<Range<usize>> {
    let marker=marker(id,modifier);let start=css.find(&marker)?;
    let body=start+marker.len();let end_marker=end_marker(id,modifier);
    let end=body+css[body..].find(&end_marker)?+end_marker.len();
    let start=if start>0&&css.as_bytes()[start-1]==b'\n'{start-1}else{start};
    let end=if css.as_bytes().get(end)==Some(&b'\n'){end+1}else{end};
    Some(start..end)
}
pub fn document_has_typography_modifier(css:&str,id:Uuid,modifier:TypographyModifier)->bool {receipt(css,id,modifier).is_some()}
fn receipts(css:&str)->Vec<(Uuid,TypographyModifier)> {
    css.match_indices(PREFIX).filter_map(|(at,_)|{
        let text=&css[at+PREFIX.len()..];let (id,kind)=text.split_once(':')?;
        let id=Uuid::parse_str(id).ok()?;
        let kind=TypographyModifier::ALL.into_iter().find(|m|kind.starts_with(&format!("{} */",m.key())))?;
        receipt(css,id,kind).map(|_|(id,kind))
    }).collect()
}
pub(crate) fn take_copy_receipts(css:&str,ids:&BTreeSet<Uuid>)->(String,Vec<String>) {
    let mut rest=css.to_owned();let mut copied=Vec::new();
    for (id,kind) in receipts(css){if ids.contains(&id)&&let Some(range)=receipt(&rest,id,kind){
        copied.push(rest[range.clone()].trim().to_owned());rest.replace_range(range,"");
    }}
    (crate::document_ratio::cleanup_modifier_layer(&rest),copied)
}
pub(crate) fn remap_copy_receipt(css:&str,ids:&BTreeMap<Uuid,Uuid>)->Option<String>{
    let markers=receipts(css);let [(id,kind)]=markers.as_slice() else{return None;};
    let range=receipt(css,*id,*kind)?;
    if !css[..range.start].trim().is_empty()||!css[range.end..].trim().is_empty(){return None;}
    Some(css.replace(&id.to_string(),&ids.get(id)?.to_string()))
}
pub(crate) fn ensure_copy_layer(css:&mut String,block:&str){
    if block.contains(PREFIX)&&block.contains("@layer desegnos-override {")&&!css.contains(LAYER){
        *css=crate::page_code::prepend_layer_declaration(css,&format!("{LAYER_RECEIPT}\n{LAYER}"));
    }
}
pub(crate) fn strip_removed(css:&str,removed:&BTreeSet<Uuid>)->String{
    let mut next=css.to_owned();
    for (id,kind) in receipts(css){if removed.contains(&id)&&let Some(range)=receipt(&next,id,kind){next.replace_range(range,"");}}
    crate::document_ratio::cleanup_modifier_layer(&next)
}
pub(crate) fn reconcile(html:&str,css:&str)->Result<String>{
    let index=crate::LayerIndex::parse(html)?;
    Ok(strip_removed(css,&receipts(css).into_iter().filter_map(|(id,_)|index.get(id).is_none().then_some(id)).collect()))
}

// Normal CSS first; escalate only declarations that cannot win, keeping the
// original authored/shared rules and prior managed layout intact.
fn candidate(source:&str,id:Uuid,kind:TypographyModifier,decls:&BTreeMap<&str,String>,hi:&BTreeSet<&str>)->String{
    let suffix=format!(":not(#_):not(#_):not(#_):not(#_):not(#desegnos-typography-{id})");
    let selector=format!("[data-d=\"{id}\"]{suffix},[data-desegnos-id=\"{id}\"]{suffix}");
    let mut out=source.to_owned();
    out.push_str(&format!("\n{}\n",marker(id,kind)));
    for important in [false,true]{
        let props=decls.iter().filter(|(k,_)|hi.contains(**k)==important).collect::<Vec<_>>();
        if props.is_empty(){continue;}
        if important {out.push_str("@layer desegnos-override {\n");}
        out.push_str(&selector);out.push('{');
        for (prop,value) in props{
            out.push_str(prop);out.push(':');out.push_str(value);
            if important{out.push_str("!important");}out.push(';');
        }
        out.push_str("}\n");if important{out.push_str("}\n");}
    }
    out.push_str(&end_marker(id,kind));out.push('\n');
    if !hi.is_empty()&&!out.contains(LAYER){out=crate::page_code::prepend_layer_declaration(&out,&format!("{LAYER_RECEIPT}\n{LAYER}"));}
    out
}
fn numeric_variant(current:&str,enabled:bool)->String{
    let mut parts=current.split_ascii_whitespace().filter(|x|matches!(*x,
        "lining-nums"|"oldstyle-nums"|"proportional-nums"|"tabular-nums"|"diagonal-fractions"|"stacked-fractions"|"ordinal"|"slashed-zero")
        && *x!="tabular-nums" && (!enabled||*x!="proportional-nums")).collect::<Vec<_>>();
    if enabled {parts.push("tabular-nums");}
    if parts.is_empty(){"normal".into()}else{parts.join(" ")}
}
// The browser's low-level OpenType features can override the high-level
// numeric variant. Preserve every unrelated feature, but remove explicit
// tnum/pnum conflicts in the owned rule while tabular numbers is active.
fn numeric_features(raw:&str)->Option<Vec<(&str,&str,bool)>>{
    if raw.trim().is_empty()||raw.trim()=="normal"{return Some(Vec::new());}
    crate::css_ast::split_top_level_commas(raw).into_iter().map(|part|{
        let part=part.trim();let quote=part.chars().next()?;
        if !matches!(quote,'"'|'\''){return None;}
        let end=part[1..].find(quote)?+1;
        let tag=&part[1..end];if tag.len()!=4||!tag.bytes().all(|b|b.is_ascii_graphic()){return None;}
        let enabled=match part[end+1..].trim(){""|"on"=>true,"off"=>false,value=>value.parse::<u32>().ok()?!=0};
        Some((part,tag,enabled))
    }).collect()
}
pub fn typography_tabular_active(numeric:&str,features:&str)->bool{
    let Some(features)=numeric_features(features) else{return false;};
    if features.iter().any(|(_,tag,on)|(*tag=="tnum"&&!*on)||(*tag=="pnum"&&*on)){return false;}
    features.iter().any(|(_,tag,on)|*tag=="tnum"&&*on)||numeric.split_ascii_whitespace().any(|v|v=="tabular-nums")
}
fn without_numeric_features(raw:&str,enabling:bool)->Result<Option<String>>{
    let parts=numeric_features(raw).ok_or_else(||Error("Could not safely change the authored font features.".into()))?;
    if !parts.iter().any(|(_,tag,_)|*tag=="tnum"||(enabling&&*tag=="pnum")){return Ok(None);}
    let keep=parts.into_iter().filter(|(_,tag,_)|*tag!="tnum"&&(!enabling||*tag!="pnum")).map(|(part,_,_)|part).collect::<Vec<_>>();
    Ok(Some(if keep.is_empty(){"normal".into()}else{keep.join(", ")}))
}

impl CascadeWriter {
    pub fn set_document_typography(code:&mut PageCode,id:Uuid,width:f64,kind:TypographyModifier,
        value:&str,current_numeric:&str,current_features:&str,geometry:Option<&BrowserLayerContainers>)->Result<()>{
        let shared=SharedPageCode::new(code.clone());let index=shared.layer_index()?;
        if index.get(id).is_none()||index.locked_by_ancestry(id){return Err(Error("Choose unlocked text.".into()));}
        let mut source=code.css.clone();
        if let Some(range)=receipt(&source,id,kind){source.replace_range(range,"");}
        let invalid=||Error(format!("Enter a valid {} value.",kind.label()));
        let decls=BTreeMap::from_iter(match kind {
            TypographyModifier::Wrap=>{
                let (mode,style)=match value {"balance"=>("wrap","balance"),"pretty"=>("wrap","pretty"),"nowrap"=>("nowrap","auto"),_=>return Err(invalid())};
                vec![("text-wrap-mode",mode.into()),("text-wrap-style",style.into())]
            }
            TypographyModifier::MaxLines=>{
                let count=value.parse::<u32>().ok().filter(|v|(1..=100).contains(v)).ok_or_else(invalid)?;
                // Legacy clamp alone still paints later lines in a fixed-height
                // or growing flex item. Its intrinsic capped height clips at
                // the actual line boundary (including variable line heights),
                // while preserving the authored height under the receipt.
                // Clip at the content box: legacy clamp + overflow:hidden
                // otherwise paints later lines inside bottom padding.
                vec![("-webkit-line-clamp",count.to_string()),("display","-webkit-box".into()),("-webkit-box-orient","vertical".into()),("overflow-x","clip".into()),("overflow-y","clip".into()),("overflow-clip-margin","content-box".into()),
                    ("min-height","0px".into()),("min-block-size","0px".into()),("max-height","fit-content".into()),("max-block-size","fit-content".into())]
            }
            TypographyModifier::ParagraphSpacing=>{
                let amount=value.parse::<f64>().ok().filter(|v|v.is_finite()&&(0.0..=1024.0).contains(v)).ok_or_else(invalid)?;
                vec![("margin-bottom",format!("{amount}px")),("margin-block-end",format!("{amount}px"))]
            }
            TypographyModifier::TabularNumbers=>{
                let mut props=vec![("font-variant-numeric",numeric_variant(current_numeric,true))];
                if let Some(features)=without_numeric_features(current_features,true)? {props.push(("font-feature-settings",features));}
                props
            }
        });
        // Confirming the same owned value does not reorder the independent
        // CSS blocks or create another history step.
        if receipt(&code.css,id,kind).is_some() && decls.iter().all(|(prop,value)|verify_modifier_value(&shared,width,id,prop,value,geometry)){return Ok(());}
        let old=modifier_source(code,&source);
        let old_lens=CascadeLens::from_shared(&old,width);let old_lens=if let Some(g)=geometry{old_lens.with_container_geometry(g)}else{old_lens};
        let plain=candidate(&source,id,kind,&decls,&BTreeSet::new());
        let plain_shared=modifier_source(code,&plain);let ast=crate::CssDocument::parse(&source);
        let mut hi=BTreeSet::new();
        for (prop,value) in &decls{
            let important=old_lens.get(id,STATE,prop).is_some_and(|d|matches!(d.origin,
                RuleOrigin::AuthorRule{important:true,..}|RuleOrigin::ManagedOverride{important:true,..}|RuleOrigin::InlineStyle{important:true}));
            let conditional=ast.rules.iter().any(|r|r.has_responsive_condition()&&r.declarations.iter().any(|d|
                d.important&&crate::cascade::inline_shorthand_covers_property(&d.property,prop)));
            if important||conditional||!verify_modifier_value(&plain_shared,width,id,prop,value,geometry){hi.insert(*prop);}
        }
        let next=candidate(&source,id,kind,&decls,&hi);
        let next_shared=modifier_source(code,&next);
        let new_lens=CascadeLens::from_shared(&next_shared,width);let new_lens=if let Some(g)=geometry{new_lens.with_container_geometry(g)}else{new_lens};
        let states=[CascadeState::Hover,CascadeState::Focus,CascadeState::FocusVisible,CascadeState::Active,CascadeState::Disabled,CascadeState::Checked];
        if decls.iter().any(|(prop,value)|!verify_modifier_value(&next_shared,width,id,prop,value,geometry)
            || states.iter().any(|state| {
                let before=old_lens.get(id,*state,prop);let after=new_lens.get(id,*state,prop);
                before.as_ref().is_some_and(|old|after.as_ref().is_none_or(|new|old.resolved_value!=new.resolved_value))
            })){
            return Err(Error(format!("A stronger or interactive CSS rule prevents {}. No artwork was changed.",kind.label())));
        }
        code.css=crate::document_ratio::cleanup_modifier_layer(&next);Ok(())
    }

    pub fn remove_document_typography(code:&mut PageCode,id:Uuid,width:f64,kind:TypographyModifier,
        current_numeric:&str,current_features:&str,geometry:Option<&BrowserLayerContainers>)->Result<()>{
        if let Some(range)=receipt(&code.css,id,kind){
            let mut next=code.css.clone();next.replace_range(range,"");
            code.css=crate::document_ratio::cleanup_modifier_layer(&next);return Ok(());
        }
        let neutral=match kind{
            TypographyModifier::Wrap=>vec![("text-wrap-mode","wrap".into()),("text-wrap-style","auto".into())],
            TypographyModifier::MaxLines=>vec![("-webkit-line-clamp","none".into())],
            TypographyModifier::ParagraphSpacing=>vec![("margin-bottom","0px".into()),("margin-block-end","0px".into())],
            TypographyModifier::TabularNumbers=>{
                let mut props=vec![("font-variant-numeric",numeric_variant(current_numeric,false))];
                if let Some(features)=without_numeric_features(current_features,false)? {props.push(("font-feature-settings",features));}
                props
            }
        };
        let mut css=code.css.clone();
        for (prop,value) in neutral{
            let result=Self::write_scoped_property_with_geometry(&code.html,&css,id,width,STATE,prop,&value,geometry);
            if !result.verified{return Err(Error(format!("Could not remove {} without changing shared CSS.",kind.label())));}
            css=result.css;
        }
        code.css=css;Ok(())
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn fixture()->(PageCode,Uuid,Uuid){
        let id=Uuid::new_v4();let peer=Uuid::new_v4();
        let code=PageCode{html:format!("<main><p data-d=\"{id}\" class=\"copy\">One two three</p><p data-d=\"{peer}\" class=\"copy\">Unchanged</p></main>"),
            css:".copy{display:block;width:180px;white-space:pre-wrap;margin:3px 2px 5px 4px;font-variant:oldstyle-nums proportional-nums;overflow:visible}".into(),js:String::new()};
        (code,id,peer)
    }
    fn read(c:&PageCode,id:Uuid,prop:&str)->Option<String>{CascadeLens::new(&c.html,&c.css,900.).get(id,STATE,prop).map(|d|d.resolved_value)}
    #[test]
    fn typography_compound_modifiers_are_isolated_reversible_and_copyable(){
        let (mut c,id,peer)=fixture();let original=c.clone();
        for (kind,value,numeric) in [(TypographyModifier::Wrap,"nowrap",""),(TypographyModifier::MaxLines,"2",""),
            (TypographyModifier::ParagraphSpacing,"17",""),(TypographyModifier::TabularNumbers,"","oldstyle-nums proportional-nums")]{
            CascadeWriter::set_document_typography(&mut c,id,900.,kind,value,numeric,"normal",None).unwrap();
            assert!(document_has_typography_modifier(&c.css,id,kind));
        }
        assert_eq!(read(&c,id,"text-wrap-mode").as_deref(),Some("nowrap"));
        assert_eq!(read(&c,id,"-webkit-line-clamp").as_deref(),Some("2"));
        assert_eq!(read(&c,id,"display").as_deref(),Some("-webkit-box"));
        assert_eq!(read(&c,id,"margin-bottom").as_deref(),Some("17px"));
        assert_eq!(read(&c,id,"font-variant-numeric").as_deref(),Some("oldstyle-nums tabular-nums"));
        assert_eq!(read(&c,peer,"display").as_deref(),Some("block"));
        assert_eq!(read(&c,peer,"margin-bottom").as_deref(),Some("5px"));
        assert_eq!(read(&c,peer,"font-variant-numeric").as_deref(),Some("oldstyle-nums proportional-nums"));
        let (rest,blocks)=take_copy_receipts(&c.css,&[id].into_iter().collect());
        assert_eq!(blocks.len(),4);assert_eq!(rest,original.css);
        let new=Uuid::new_v4();
        for block in blocks{assert!(remap_copy_receipt(&block,&BTreeMap::from([(id,new)])).unwrap().contains(&new.to_string()));}
        for kind in TypographyModifier::ALL{CascadeWriter::remove_document_typography(&mut c,id,900.,kind,"","normal",None).unwrap();}
        assert_eq!(c,original);
    }
    #[test]
    fn stronger_inline_and_interaction_cannot_be_silently_overwritten(){
        let (mut c,id,_)=fixture();c.html=c.html.replace("class=\"copy\"","class=\"copy\" style=\"white-space:nowrap!important\"");
        let before=c.clone();assert!(CascadeWriter::set_document_typography(&mut c,id,900.,TypographyModifier::Wrap,"balance","","normal",None).is_err());assert_eq!(c,before);
        let (mut c,id,_)=fixture();c.css.push_str(&format!("[data-d=\"{id}\"]:hover{{display:flex}}"));
        let before=c.clone();assert!(CascadeWriter::set_document_typography(&mut c,id,900.,TypographyModifier::MaxLines,"2","","normal",None).is_err());assert_eq!(c,before);
        assert!(CascadeWriter::set_document_typography(&mut c,id,900.,TypographyModifier::MaxLines,"2.5","","normal",None).is_err());assert_eq!(c,before);
    }
    #[test]
    fn layered_important_wrap_and_numeric_shorthands_are_read_and_overridden(){
        let (mut c,id,peer)=fixture();c.css.push_str("@layer first{.copy{white-space:nowrap!important;font-variant:oldstyle-nums proportional-nums!important}}");
        let before=c.clone();
        CascadeWriter::set_document_typography(&mut c,id,900.,TypographyModifier::Wrap,"pretty","","normal",None).unwrap();
        CascadeWriter::set_document_typography(&mut c,id,900.,TypographyModifier::TabularNumbers,"","oldstyle-nums proportional-nums","normal",None).unwrap();
        assert_eq!(read(&c,id,"text-wrap-mode").as_deref(),Some("wrap"));
        assert_eq!(read(&c,id,"text-wrap-style").as_deref(),Some("pretty"));
        assert_eq!(read(&c,id,"font-variant-numeric").as_deref(),Some("oldstyle-nums tabular-nums"));
        assert_eq!(read(&c,peer,"text-wrap-mode").as_deref(),Some("nowrap"));
        assert_eq!(read(&c,peer,"font-variant-numeric").as_deref(),Some("oldstyle-nums proportional-nums"));
        CascadeWriter::remove_document_typography(&mut c,id,900.,TypographyModifier::Wrap,"","normal",None).unwrap();
        CascadeWriter::remove_document_typography(&mut c,id,900.,TypographyModifier::TabularNumbers,"","normal",None).unwrap();
        assert_eq!(c,before);
    }

    #[test]
    fn physical_logical_margin_and_overflow_aliases_are_atomic(){
        let (mut code,id,peer)=fixture();
        code.css.push_str(".copy{margin-block:5px 12px!important;overflow-y:visible!important;overflow-x:visible!important}");
        let before=code.clone();
        CascadeWriter::set_document_typography(&mut code,id,900.,TypographyModifier::ParagraphSpacing,"28","normal","normal",None).unwrap();
        assert_eq!(read(&code,id,"margin-block-end").as_deref(),Some("28px"));
        assert_eq!(read(&code,id,"margin-bottom").as_deref(),Some("28px"));
        assert_eq!(read(&code,peer,"margin-block-end").as_deref(),Some("12px"));
        CascadeWriter::set_document_typography(&mut code,id,900.,TypographyModifier::MaxLines,"2","normal","normal",None).unwrap();
        assert_eq!(read(&code,id,"overflow-x").as_deref(),Some("clip"));
        assert_eq!(read(&code,id,"overflow-y").as_deref(),Some("clip"));
        assert_eq!(read(&code,peer,"overflow-y").as_deref(),Some("visible"));
        assert_eq!(read(&code,id,"overflow-clip-margin").as_deref(),Some("content-box"));
        CascadeWriter::remove_document_typography(&mut code,id,900.,TypographyModifier::ParagraphSpacing,"normal","normal",None).unwrap();
        CascadeWriter::remove_document_typography(&mut code,id,900.,TypographyModifier::MaxLines,"normal","normal",None).unwrap();
        assert_eq!(code,before);
        code.html=code.html.replace("class=\"copy\"","class=\"copy\" style=\"overflow-y:visible!important\"");
        let before=code.clone();
        assert!(CascadeWriter::set_document_typography(&mut code,id,900.,TypographyModifier::MaxLines,"2","normal","normal",None).is_err());assert_eq!(code,before);
    }
    #[test]
    fn numeric_low_level_features_are_preserved_or_refused_without_false_activation(){
        let (mut code,id,peer)=fixture();
        let raw=r#""tnum" 0, "pnum" 1, "kern" 0, "ss01" 1"#;
        code.css.push_str(&format!(".copy{{font-feature-settings:{raw}!important}}"));
        let before=code.clone();
        assert!(!typography_tabular_active("tabular-nums",raw));
        assert!(typography_tabular_active("normal",r#""tnum" 1"#));
        CascadeWriter::set_document_typography(&mut code,id,900.,TypographyModifier::TabularNumbers,"tabular-nums","oldstyle-nums proportional-nums",raw,None).unwrap();
        let computed=read(&code,id,"font-feature-settings").unwrap();
        assert!(computed.contains("kern")&&computed.contains("ss01")&&!computed.contains("tnum")&&!computed.contains("pnum"),"{computed}");
        assert!(typography_tabular_active(&read(&code,id,"font-variant-numeric").unwrap(),&computed));
        assert_eq!(read(&code,peer,"font-feature-settings").as_deref(),Some(raw));
        let committed=code.clone();
        CascadeWriter::set_document_typography(&mut code,id,900.,TypographyModifier::TabularNumbers,"tabular-nums","oldstyle-nums tabular-nums",&computed,None).unwrap();
        assert_eq!(code,committed,"Same value leaves receipt order and features intact");
        CascadeWriter::remove_document_typography(&mut code,id,900.,TypographyModifier::TabularNumbers,"oldstyle-nums tabular-nums",&computed,None).unwrap();
        assert_eq!(code,before);
    }
}
