//! Layout-owned viewport entrance metadata. It never changes the editable
//! document's paint; only the interactive web compiler wires the effect.
use crate::{CascadeLens,CascadeState,Error,OutputType,Project,Result,RuleOrigin,SharedPageCode};
use serde::{Deserialize,Serialize};
use uuid::Uuid;

pub const APPEAR_ON_SCROLL_ATTR:&str="data-d-appear-on-scroll";

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="kebab-case")]
pub enum EntrancePreset{#[default] FadeIn,FadeUp,FadeDown,SlideLeft,SlideRight,ScaleIn}
impl EntrancePreset{
    pub const OPTIONS:&[(&'static str,&'static str)]=&[
        ("fade-in","Fade in"),("fade-up","Fade up"),("fade-down","Fade down"),
        ("slide-left","Slide left"),("slide-right","Slide right"),("scale-in","Scale in"),
    ];
    pub fn as_str(self)->&'static str{
        match self{Self::FadeIn=>"fade-in",Self::FadeUp=>"fade-up",Self::FadeDown=>"fade-down",
            Self::SlideLeft=>"slide-left",Self::SlideRight=>"slide-right",Self::ScaleIn=>"scale-in"}
    }
    pub fn from_str_name(name:&str)->Option<Self>{
        Some(match name{"fade-in"=>Self::FadeIn,"fade-up"=>Self::FadeUp,"fade-down"=>Self::FadeDown,
            "slide-left"=>Self::SlideLeft,"slide-right"=>Self::SlideRight,"scale-in"=>Self::ScaleIn,_=>return None})
    }
    pub fn label(self)->&'static str{
        Self::OPTIONS.iter().find(|(id,_)|*id==self.as_str()).expect("preset name").1
    }
    pub fn moves(self)->bool{!matches!(self,Self::FadeIn|Self::ScaleIn)}
    pub fn max_offset(self)->f64{if self==Self::ScaleIn{95.}else{500.}}
}
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="kebab-case")]
pub enum EntranceEasing{Ease,EaseIn,#[default] EaseOut,EaseInOut,Linear}
impl EntranceEasing{
    pub const OPTIONS:&[(&'static str,&'static str)]=&[
        ("ease","Ease"),("ease-in","Ease in"),("ease-out","Ease out"),("ease-in-out","Ease in-out"),("linear","Linear")];
    pub fn as_str(self)->&'static str{
        match self{Self::Ease=>"ease",Self::EaseIn=>"ease-in",Self::EaseOut=>"ease-out",Self::EaseInOut=>"ease-in-out",Self::Linear=>"linear"}
    }
    pub fn from_str_name(name:&str)->Option<Self>{
        Some(match name{"ease"=>Self::Ease,"ease-in"=>Self::EaseIn,"ease-out"=>Self::EaseOut,"ease-in-out"=>Self::EaseInOut,"linear"=>Self::Linear,_=>return None})
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct AppearOnScroll{
    pub preset:EntrancePreset,
    /// Seconds. A zero duration reveals immediately after its optional delay.
    pub duration:f64,
    pub delay:f64,
    /// Web pixels for directional presets; percentage reduction for Scale in.
    pub offset:f64,
    pub easing:EntranceEasing,
    pub replay:bool,
}
impl Default for AppearOnScroll{
    fn default()->Self{Self{preset:EntrancePreset::FadeIn,duration:0.6,delay:0.,offset:32.,easing:EntranceEasing::EaseOut,replay:false}}
}
impl AppearOnScroll{
    pub fn validate(self)->Result<()>{
        crate::validation::ensure(self.duration.is_finite()&&(0.0..=20.0).contains(&self.duration),"Duration must be between 0 and 20 seconds.")?;
        crate::validation::ensure(self.delay.is_finite()&&(0.0..=20.0).contains(&self.delay),"Delay must be between 0 and 20 seconds.")?;
        crate::validation::ensure(self.offset.is_finite()&&(0.0..=self.preset.max_offset()).contains(&self.offset),
            if self.preset==EntrancePreset::ScaleIn{"Scale offset must be between 0 and 95 percent."}else{"Offset must be between 0 and 500 pixels."})
    }
    pub fn with_preset(mut self,preset:EntrancePreset)->Self{
        if self.preset!=preset && (self.preset==EntrancePreset::ScaleIn||preset==EntrancePreset::ScaleIn){
            self.offset=if preset==EntrancePreset::ScaleIn{12.}else{32.};
        }
        self.preset=preset;self
    }
    pub(crate) fn css_offset(self)->(&'static str,String){
        let n=self.offset;
        match self.preset{
            EntrancePreset::FadeIn=>("none","none".into()),
            EntrancePreset::FadeUp=>("translate",format!("0px {n}px")),
            EntrancePreset::FadeDown=>("translate",format!("0px {}px",-n)),
            EntrancePreset::SlideLeft=>("translate",format!("{n}px 0px")),
            EntrancePreset::SlideRight=>("translate",format!("{}px 0px",-n)),
            EntrancePreset::ScaleIn=>("scale",format!("{}",1.-n/100.)),
        }
    }
}

fn parse_settings(raw:&str)->Result<AppearOnScroll>{
    let settings=serde_json::from_str::<AppearOnScroll>(raw)
        .map_err(|_|Error("This entrance modifier has invalid settings. Remove it and add it again.".into()))?;
    settings.validate()?;
    Ok(settings)
}
fn target_node<'a>(doc:&'a dom_query::Document,id:Uuid)->Option<dom_query::NodeRef<'a>>{
    let selection=doc.select(&format!("body :is([data-d=\"{id}\"],[data-desegnos-id=\"{id}\"])"));
    let nodes=selection.nodes();
    (nodes.len()==1).then(||nodes[0].clone())
}
pub fn read_appear_on_scroll(code:&SharedPageCode,id:Uuid)->Result<Option<AppearOnScroll>>{
    if !code.html.contains(APPEAR_ON_SCROLL_ATTR){return Ok(None)}
    let doc=dom_query::Document::from(code.html.as_str());
    target_node(&doc,id).and_then(|node|node.attr(APPEAR_ON_SCROLL_ATTR))
        .map(|raw|parse_settings(raw.as_ref())).transpose()
}

/// Read valid configured actual visible hooks in one layout parse; invalid
/// manually authored metadata never hides content or blocks unrelated export.
pub(crate) fn layout_appear_on_scroll(code:&SharedPageCode)->Vec<(Uuid,AppearOnScroll)>{
    if !code.html.contains(APPEAR_ON_SCROLL_ATTR){return vec![]}
    let Ok(index)=code.layer_index()else{return vec![]};
    let doc=dom_query::Document::from(code.html.as_str());
    doc.select(&format!("body [{APPEAR_ON_SCROLL_ATTR}]")).nodes().iter().filter_map(|node|{
        let id=crate::layer_index::layer_hook(node).ok()??;
        index.get(id)?;
        let settings=parse_settings(node.attr(APPEAR_ON_SCROLL_ATTR)?.as_ref()).ok()?;
        Some((id,settings))
    }).collect()
}
fn important(origin:&RuleOrigin)->bool{
    match origin{RuleOrigin::AuthorRule{important,..}|RuleOrigin::InlineStyle{important}|RuleOrigin::ManagedOverride{important,..}=>*important}
}
pub(crate) fn validate_entrance_target(code:&SharedPageCode,id:Uuid,width:f64,settings:AppearOnScroll)->Result<()>{
    settings.validate()?;
    let index=code.layer_index()?;
    crate::validation::ensure(index.get(id).is_some(),"Choose a layer that is present in the document.")?;
    let lens=CascadeLens::from_shared(code,width);
    crate::validation::ensure(!lens.get(id,CascadeState::Default,"display")
        .is_some_and(|d|d.resolved_value.trim().eq_ignore_ascii_case("contents")),
        "Appear on scroll needs a layer with its own box. Choose its painted child.")?;
    let property=if settings.preset.moves(){Some("translate")}else if settings.preset==EntrancePreset::ScaleIn{Some("scale")}else{None};
    for state in [CascadeState::Default,CascadeState::Hover,CascadeState::Focus,CascadeState::FocusVisible,
        CascadeState::Active,CascadeState::Disabled,CascadeState::Checked]{
        for prop in ["filter"].into_iter().chain(property){
            crate::validation::ensure(!lens.get(id,state,prop).is_some_and(|decl|important(&decl.origin)),
                format!("Appear on scroll cannot animate the authored !important {prop}. Adjust it in Code first."))?;
        }
    }
    // An opacity filter changes the containing block of fixed descendants.
    // Do not configure a known conflicting target; dynamic CSS is also
    // checked by the browser before starting an effect.
    let doc=dom_query::Document::from(code.html.as_str());
    if let Some(node)=target_node(&doc,id){
        for child in node.descendants_it(){
            if let Some(hook)=crate::layer_index::layer_hook(&child)?
                && lens.get(hook,CascadeState::Default,"position").is_some_and(|d|d.resolved_value.trim()=="fixed"){
                return Err(Error("Appear on scroll cannot move a frame with fixed-position children. Choose the individual layer instead.".into()));
            }
        }
    }
    Ok(())
}
impl Project{
    pub(crate) fn set_appear_on_scroll(&mut self,page:Uuid,size:Uuid,ids:Vec<Uuid>,settings:Option<AppearOnScroll>)->Result<()>{
        crate::validation::ensure(!ids.is_empty(),"Choose a layer for Appear on scroll.")?;
        let page_ref=self.page(page)?;
        crate::validation::ensure(page_ref.output==OutputType::Webpage,"Appear on scroll is available on website layouts.")?;
        let layout=page_ref.size(size).ok_or_else(||Error("The selected layout no longer exists.".into()))?;
        let base=layout.document_source().cloned().ok_or_else(||Error("Appear on scroll needs an editable document.".into()))?;
        let index=base.layer_index()?;
        // Resolve every target against the current canonical document before
        // editing anything. This protects stale inspector callbacks, direct
        // commands, mixed selections and logical/physical ancestor locks alike.
        for &id in &ids{
            crate::validation::ensure(index.get(id).is_some(),"The selected layer no longer exists in this layout.")?;
            crate::validation::ensure(!index.locked_by_ancestry(id),
                "Unlock the selected layer or its group to change Appear on scroll.")?;
        }
        for &id in &ids{
            if let Some(settings)=settings{
                validate_entrance_target(&base,id,f64::from(layout.width),settings)?;
                if settings.preset!=EntrancePreset::FadeIn{
                    crate::validation::ensure(!self.pointers.iter().any(|p|p.overlay().is_some()&&matches!(&p.to,
                        crate::PointerTarget::Element{page_id,element_id,size_id:Some(target_size)}
                        if (*page_id,*target_size,*element_id)==(page,size,id))),
                        "An overlay frame owns its position. Use Fade in on the frame or animate a child.")?;
                }
            }
        }
        let raw=settings.map(|s|serde_json::to_string(&s)).transpose().map_err(|e|Error(e.to_string()))?;
        let mut tx=crate::DocTransaction::begin(&base);
        tx.edit_code(|code|{
            for id in ids{
                code.html=crate::code_index::patch_layer_attributes(&code.html,id,&[(APPEAR_ON_SCROLL_ATTR,raw.as_deref())])?;
            }
            Ok(())
        })?;
        self.commit_layout_document(page,size,&base,tx)
    }
}
