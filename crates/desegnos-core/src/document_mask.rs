use crate::{CascadeLens,CascadeState,Error,PageCode,PathNode,Rect,Result,SharedPageCode,VectorPath};
use dom_query::Document;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClipMaskPreset {
    None,
    Circle,
    Rounded,
    Pill,
    Diamond,
    Hexagon,
}

impl ClipMaskPreset {
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Circle,
        Self::Rounded,
        Self::Pill,
        Self::Diamond,
        Self::Hexagon,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Circle => "circle",
            Self::Rounded => "rounded",
            Self::Pill => "pill",
            Self::Diamond => "diamond",
            Self::Hexagon => "hexagon",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Circle => "Circle",
            Self::Rounded => "Rounded",
            Self::Pill => "Pill",
            Self::Diamond => "Diamond",
            Self::Hexagon => "Hexagon",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id.trim().to_ascii_lowercase().as_str() {
            "circle" => Self::Circle,
            "rounded" => Self::Rounded,
            "pill" => Self::Pill,
            "diamond" => Self::Diamond,
            "hexagon" => Self::Hexagon,
            _ => Self::None,
        }
    }

    pub const fn to_css(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Circle => Some("circle(50% at 50% 50%)"),
            Self::Rounded => Some("inset(0 round 16px)"),
            Self::Pill => Some("inset(0 round 9999px)"),
            Self::Diamond => Some("polygon(50% 0%, 100% 50%, 50% 100%, 0% 50%)"),
            Self::Hexagon => Some("polygon(25% 0%, 75% 0%, 100% 50%, 75% 100%, 25% 100%, 0% 50%)"),
        }
    }

    pub fn from_css(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
            return Self::None;
        }
        for preset in [
            Self::Circle,
            Self::Rounded,
            Self::Pill,
            Self::Diamond,
            Self::Hexagon,
        ] {
            if let Some(canonical) = preset.to_css()
                && crate::css_ast::css_values_equivalent("clip-path", trimmed, canonical)
            {
                return preset;
            }
        }
        let norm = trimmed
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        match norm.as_str() {
            "circle(50%)"
            | "circle(50% at 50% 50%)"
            | "circle(50% at center)"
            | "circle(50% at center center)" => Self::Circle,
            "inset(0 round 16px)" | "inset(0px round 16px)" => Self::Rounded,
            "inset(0 round 9999px)" | "inset(0px round 9999px)" => Self::Pill,
            "polygon(50% 0%, 100% 50%, 50% 100%, 0% 50%)"
            | "polygon(50% 0, 100% 50%, 50% 100%, 0 50%)" => Self::Diamond,
            "polygon(25% 0%, 75% 0%, 100% 50%, 75% 100%, 25% 100%, 0% 50%)"
            | "polygon(25% 0, 75% 0, 100% 50%, 75% 100%, 25% 100%, 0 50%)" => Self::Hexagon,
            _ => Self::None,
        }
    }
}

const TEXT_CLIP_ATTR:&str="data-d-text-clip";
const TEXT_CLIP_LAYER:&str="@layer desegnos-text-clip;";
pub(crate) const TEXT_CLIP_RULE:&str="\n@layer desegnos-text-clip{[data-d-text-clip]{background-clip:text!important;-webkit-background-clip:text!important;-webkit-text-fill-color:transparent!important}}\n";
const MASK_ATTR:&str="data-d-mask";
const MASK_SOURCE_ATTR:&str="data-d-mask-source";
const MASK_LAYER:&str="@layer desegnos-shape-mask;";
const LEGACY_MASK_RULE:&str="\n[data-d-mask]>[data-d-mask-source]{visibility:hidden!important;pointer-events:none!important}\n";
const MASK_RULE:&str="\n@layer desegnos-shape-mask{[data-d-mask]>[data-d-mask-source]{opacity:0!important;interactivity:inert!important;visibility:hidden!important;pointer-events:none!important;transition:none!important}[data-d-mask]>[data-d-mask-source] *,[data-d-mask]>[data-d-mask-source]::before,[data-d-mask]>[data-d-mask-source]::after,[data-d-mask]>[data-d-mask-source] *::before,[data-d-mask]>[data-d-mask-source] *::after{pointer-events:none!important;transition-property:none!important}}\n";
fn strip_mask_rules(css:&str)->String{
    css.replacen(MASK_RULE,"",1).replacen(LEGACY_MASK_RULE,"",1).replacen(&format!("{MASK_LAYER}\n"),"",1)
}
fn install_mask_rule(css:&mut String){
    if !css.contains(MASK_LAYER){*css=crate::page_code::prepend_layer_declaration(css,MASK_LAYER);}
    if !css.contains(MASK_RULE){*css=css.replacen(LEGACY_MASK_RULE,"",1);css.push_str(MASK_RULE);}
}
pub(crate) fn verify_mask_source(code:&PageCode,id:Uuid,width:f64)->Result<()>{
    let doc=Document::from(code.html.as_str());
    let selection=doc.select(&format!("[data-d='{id}'],[data-desegnos-id='{id}']"));
    let [root]=selection.nodes() else{return Err(Error("The mask source no longer exists.".into()));};
    let descendants=doc.select(&format!("[data-d='{id}'] *,[data-desegnos-id='{id}'] *"));
    for (index,node) in std::iter::once(root).chain(descendants.nodes().iter()).enumerate(){
        if let Some(style)=node.attr("style"){
            crate::validation::ensure(!crate::css_ast::parse_inline_style_declarations(&style).iter().any(|d|
                d.important && (matches!(d.property.as_str(),"all"|"transition"|"transition-property") ||
                    d.property=="pointer-events"&&d.value.trim()!="none" ||
                    index==0 && matches!(d.property.as_str(),"opacity"|"visibility"))),
                "An inline important paint or interaction rule prevents hiding this mask shape. Edit it in Code.")?;
        }
    }
    let lens=CascadeLens::new(&code.html,&code.css,width);
    let wins=|prop:&str,value:&str|lens.get(id,CascadeState::Default,prop).is_some_and(|d|d.resolved_value.trim()==value);
    crate::validation::ensure(wins("opacity","0")&&wins("visibility","hidden")&&wins("pointer-events","none")&&wins("transition","none"),
        "A stronger paint or interaction rule prevents hiding this mask shape. Edit it in Code.")?;
    Ok(())
}

fn attr(html:&str,id:Uuid,key:&str)->Option<String>{
    let doc=crate::page_code::cached_dom_for_html(html);
    let found=doc.select(&format!("[data-d='{id}'],[data-desegnos-id='{id}']"));
    let [node]=found.nodes() else{return None};
    node.attr(key).map(|s|s.to_string())
}
pub fn has_text_clip(code:&PageCode,id:Uuid)->bool{
    code.html.contains(TEXT_CLIP_ATTR)&&attr(&code.html,id,TEXT_CLIP_ATTR).is_some()
}
pub fn is_mask_group(code:&PageCode,id:Uuid)->bool{
    code.html.contains(MASK_ATTR)&&attr(&code.html,id,MASK_ATTR).is_some()
}
pub fn mask_source(code:&PageCode,id:Uuid)->Option<Uuid>{
    if !is_mask_group(code,id){return None;}
    let doc=crate::page_code::cached_dom_for_html(code.html.as_str());
    let selection=doc.select(&format!("[data-d='{id}']>[data-d-mask-source],[data-desegnos-id='{id}']>[data-d-mask-source]"));
    let [child]=selection.nodes() else{return None};
    child.attr("data-d").or_else(||child.attr("data-desegnos-id")).and_then(|s|Uuid::parse_str(&s).ok())
}

pub fn set_text_clip(code:&PageCode,id:Uuid,width:f64,enabled:bool)->Result<PageCode>{
    if has_text_clip(code,id)==enabled{return Ok(code.clone());}
    let doc=Document::from(code.html.as_str());
    let selection=doc.select(&format!("[data-d='{id}'],[data-desegnos-id='{id}']"));
    let [node]=selection.nodes() else{return Err(Error("The text layer no longer exists.".into()));};
    if enabled{
        crate::validation::ensure((node.attr("data-d-kind").is_some_and(|v|&*v=="text")||node.node_name().is_some_and(|v|matches!(&*v,"h1"|"h2"|"h3"|"h4"|"h5"|"h6"|"p"|"span"|"label"))) && !node.text().trim().is_empty(),
           "Choose a text layer with visible text.")?;
        crate::validation::ensure(node.children().iter().all(|child|!child.is_element()||child.node_name().is_some_and(|tag|&*tag=="br")),
            "Clip to text currently supports a plain text layer. Use Code for nested rich text.")?;
        if let Some(style)=node.attr("style"){
            crate::validation::ensure(!crate::css_ast::parse_inline_style_declarations(&style).iter().any(|d|
                d.important&&matches!(d.property.as_str(),"all"|"background"|"background-clip"|"-webkit-background-clip"|"-webkit-text-fill-color")),
                "An inline important rule prevents clipping this text. Edit it in Code.")?;
        }
        let lens=CascadeLens::new(&code.html,&code.css,width);
        crate::validation::ensure(!lens.get(id,CascadeState::Default,"background-clip").is_some_and(|d|d.resolved_value.split(',').any(|v|v.trim().eq_ignore_ascii_case("text"))),
            "This text already uses authored clipping. Edit the text gradient or its CSS instead.")?;
        let paint=lens.get(id,CascadeState::Default,"background-image").map(|d|d.resolved_value).unwrap_or_default();
        let col=lens.get(id,CascadeState::Default,"background-color").map(|d|d.resolved_value).unwrap_or_default();
        crate::validation::ensure(!paint.is_empty()&&paint.trim()!="none"||crate::Rgba::parse(&col).is_some_and(|v|v.a>0.),
            "Add a gradient or image Fill overlay before clipping to text.")?;
    }
    let mut next=code.clone();
    next.html=unclip_text_html(&next.html,id,enabled)?;
    if enabled{
        if !next.css.contains(TEXT_CLIP_LAYER){next.css=crate::page_code::prepend_layer_declaration(&next.css,TEXT_CLIP_LAYER);}
        if !next.css.contains(TEXT_CLIP_RULE){next.css.push_str(TEXT_CLIP_RULE);}
        let lens=CascadeLens::new(&next.html,&next.css,width);
        crate::validation::ensure(lens.get(id,CascadeState::Default,"background-clip").is_some_and(|v|v.resolved_value.trim()=="text"),
            "A stronger background rule prevents text clipping. Edit it in Code.")?;
    }else if Document::from(next.html.as_str()).select("[data-d-text-clip]").nodes().is_empty(){
        next.css=next.css.replacen(TEXT_CLIP_RULE,"",1).replacen(&format!("{TEXT_CLIP_LAYER}\n"),"",1);
    }
    Ok(next)
}

pub(crate) fn unclipped_background(code:&SharedPageCode,id:Uuid)->Option<SharedPageCode>{
    if !has_text_clip(code,id){return None;}
    let mut next=(**code).clone();
    next.html=unclip_text_html(&next.html,id,false).ok()?;
    Some(SharedPageCode::new(next))
}
pub(crate) fn unclip_text_html(html:&str,id:Uuid,enabled:bool)->Result<String>{
    crate::code_index::patch_layer_attributes(html,id,&[(TEXT_CLIP_ATTR,enabled.then_some(""))])
}

pub(crate) fn strip_modifier_rules_for_copy(css:&str)->String{
    strip_mask_rules(css).replacen(TEXT_CLIP_RULE,"",1)
        .replacen(&format!("{TEXT_CLIP_LAYER}\n"),"",1)
}
pub(crate) fn install_copied_modifier_rules(code:&mut PageCode,snippet:&str){
    if snippet.contains(MASK_ATTR)&&!code.css.contains(MASK_RULE){
        let doc=Document::from(snippet);
        if !doc.select("[data-d-mask]>[data-d-mask-source]").nodes().is_empty(){install_mask_rule(&mut code.css);}
    }
    if snippet.contains(TEXT_CLIP_ATTR)&&!code.css.contains(TEXT_CLIP_RULE){
        let doc=Document::from(snippet);
        if !doc.select("[data-d-text-clip]").nodes().is_empty(){
            if !code.css.contains(TEXT_CLIP_LAYER){code.css=crate::page_code::prepend_layer_declaration(&code.css,TEXT_CLIP_LAYER);}
            code.css.push_str(TEXT_CLIP_RULE);
        }
    }
}
pub(crate) fn cleanup_unused_modifier_rules(code:&mut PageCode){
    if code.css.contains(MASK_RULE)||code.css.contains(LEGACY_MASK_RULE)||code.css.contains(TEXT_CLIP_RULE){
        let doc=Document::from(code.html.as_str());
        if doc.select("[data-d-mask]>[data-d-mask-source]").nodes().is_empty(){code.css=strip_mask_rules(&code.css);}
        if doc.select("[data-d-text-clip]").nodes().is_empty(){
            code.css=code.css.replacen(TEXT_CLIP_RULE,"",1).replacen(&format!("{TEXT_CLIP_LAYER}\n"),"",1);
        }
    }
}

pub(crate) fn mark_shape_mask(code:&PageCode,group:Uuid,source:Uuid,path:&VectorPath)->Result<PageCode>{
    let mut next=crate::set_document_clip(code,group,Some(path))?;
    next.html=crate::code_index::patch_layer_attributes(&next.html,group,&[(MASK_ATTR,Some(""))])?;
    next.html=crate::code_index::patch_layer_attributes(&next.html,source,&[(MASK_SOURCE_ATTR,Some(""))])?;
    install_mask_rule(&mut next.css);
    Ok(next)
}

pub fn release_shape_mask(code:&PageCode,group:Uuid)->Result<PageCode>{
    if !is_mask_group(code,group){return Ok(code.clone());}
    let source=mask_source(code,group);
    let mut next=crate::set_document_clip(code,group,None)?;
    next.html=crate::code_index::patch_layer_attributes(&next.html,group,&[(MASK_ATTR,None)])?;
    if let Some(source)=source.filter(|id|attr(&next.html,*id,MASK_SOURCE_ATTR).is_some()){
        next.html=crate::code_index::patch_layer_attributes(&next.html,source,&[(MASK_SOURCE_ATTR,None)])?;
    }
    cleanup_unused_modifier_rules(&mut next);
    Ok(next)
}

pub fn mask_rectangle(rect:Rect,radii:crate::CornerRadii,ellipse:bool)->VectorPath{
    let w=rect.width.max(0.001);let h=rect.height.max(0.001);
    let r=radii.as_array();
    let (rx,ry)=if ellipse{([0.5;4],[0.5;4])}else{(r.map(|x|x/w),r.map(|x|x/h))};
    rounded_mask(rx,ry)
}

pub fn document_mask_rectangle(code:&SharedPageCode,id:Uuid,width:f64,rect:Rect,ellipse:bool)->Result<VectorPath>{
    document_mask_rectangle_with_styles(code, None, id, width, rect, ellipse)
}

pub fn document_mask_rectangle_for_project(
    project: &crate::Project,
    code: &SharedPageCode,
    id: Uuid,
    width: f64,
    rect: Rect,
    ellipse: bool,
) -> Result<VectorPath> {
    document_mask_rectangle_with_styles(code, Some(&project.styles), id, width, rect, ellipse)
}

fn document_mask_rectangle_with_styles(
    code: &SharedPageCode,
    styles: Option<&crate::ProjectStyles>,
    id: Uuid,
    width: f64,
    rect: Rect,
    ellipse: bool,
) -> Result<VectorPath> {
    let mut lens = CascadeLens::from_shared(code, width);
    if let Some(styles) = styles {
        lens = lens.with_project_styles(styles);
    }
    for prop in ["clip-path","mask-image","-webkit-mask-image"]{
        crate::validation::ensure(lens.get(id,CascadeState::Default,prop).is_none_or(|d|d.resolved_value.trim()=="none"),
            "This shape already uses a custom CSS clip or mask. Use Code for its contour.")?;
    }
    if ellipse{return Ok(mask_rectangle(rect,crate::CornerRadii::uniform(0.),true));}
    let mut rx=[0.;4];let mut ry=[0.;4];
    let length=|v:&str,basis:f64|->Option<f64>{
        let simplified = crate::cascade::simplify_desegnos_unit_calc(v.trim());
        let v = simplified.trim();
        if v=="0"{return Some(0.);}
        if let Some(v)=v.strip_suffix('%'){return v.parse::<f64>().ok().map(|x|x/100.);}
        if let Some(v)=v.strip_suffix("rem"){return v.parse::<f64>().ok().map(|x|(x*16.)/basis);}
        if let Some(v)=v.strip_suffix("em"){return v.parse::<f64>().ok().map(|x|(x*16.)/basis);}
        v.strip_suffix("px").and_then(|v|v.parse::<f64>().ok()).map(|x|x/basis)
    };
    for (i,prop) in ["border-top-left-radius","border-top-right-radius","border-bottom-right-radius","border-bottom-left-radius"].into_iter().enumerate(){
        let Some(decl)=lens.get(id,CascadeState::Default,prop)else{continue;};
        let simplified = crate::cascade::simplify_desegnos_unit_calc(&decl.resolved_value);
        let parts=simplified.split_whitespace().collect::<Vec<_>>();
        let err=||Error("This shape has a radius that cannot be measured safely. Use a pixel or percentage radius.".into());
        let Some(x)=parts.first()else{return Err(err());};
        if parts.len()>2{return Err(err());}
        rx[i]=length(x,rect.width).filter(|v|v.is_finite()&&*v>=0.).ok_or_else(err)?;
        ry[i]=length(parts.get(1).unwrap_or(x),rect.height).filter(|v|v.is_finite()&&*v>=0.).ok_or_else(err)?;
    }
    Ok(rounded_mask(rx,ry))
}

fn rounded_mask(mut rx:[f64;4],mut ry:[f64;4])->VectorPath{
    let k=0.5522847498307936;
    let factor=(1_f64).min(1./(rx[0]+rx[1])).min(1./(rx[3]+rx[2])).min(1./(ry[0]+ry[3])).min(1./(ry[1]+ry[2]));
    rx=rx.map(|v|v*factor);ry=ry.map(|v|v*factor);
    let mut nodes=vec![];
    let mut push=|x:f64,y:f64,ih:Option<[f64;2]>,oh:Option<[f64;2]>| {
        if let Some(last)=nodes.last_mut() {
            let last:&mut PathNode=last;
            if (last.x-x).abs()<1e-9&&(last.y-y).abs()<1e-9{last.out_handle=oh;return;}
        }
        nodes.push(PathNode{x,y,in_handle:ih,out_handle:oh});
    };
    push(rx[0],0.,Some([rx[0]*(1.-k),0.]),None);
    push(1.-rx[1],0.,None,Some([1.-rx[1]*(1.-k),0.]));
    push(1.,ry[1],Some([1.,ry[1]*(1.-k)]),None);
    push(1.,1.-ry[2],None,Some([1.,1.-ry[2]*(1.-k)]));
    push(1.-rx[2],1.,Some([1.-rx[2]*(1.-k),1.]),None);
    push(rx[3],1.,None,Some([rx[3]*(1.-k),1.]));
    push(0.,1.-ry[3],Some([0.,1.-ry[3]*(1.-k)]),None);
    push(0.,ry[0],None,Some([0.,ry[0]*(1.-k)]));
    if nodes.len()>3&&nodes.first().zip(nodes.last()).is_some_and(|(a,b)|(a.x-b.x).abs()<1e-9&&(a.y-b.y).abs()<1e-9){let last=nodes.pop().unwrap();nodes[0].in_handle=last.in_handle;}
    VectorPath{nodes,closed:true}
}
