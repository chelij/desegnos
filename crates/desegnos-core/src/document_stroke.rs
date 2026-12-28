//! Canonical SVG stroke controls. The source path remains the sole geometry;
//! aligned paint is a reference to that same path, never a second editable path.
use super::*;
use crate::SharedPageCode;

const BOX_ALIGN:&str="data-d-stroke-box-align";
const BOX_OWNED:&str=";/* desegnos:stroke-align */";
const BOX_CSS_START_PREFIX:&str="/* desegnos-stroke-align:";
const BOX_CSS_END_PREFIX:&str="/* end desegnos-stroke-align:";
const SVG_ALIGN:&str="data-d-stroke-align";
const MARKER_OVERFLOW:&str=";/* desegnos:marker-overflow */overflow:visible!important;";
const SVG_OWNED:&str=";/* desegnos:stroke-visibility */--desegnos-stroke-visible:none;overflow:visible!important;";
const SVG_DEF:&str="data-d-stroke-def";
const SVG_DECORATION:&str="data-d-stroke-decoration";
const ORIGINAL_FILL:&str="data-d-stroke-original-fill";
const ORIGINAL_STROKE:&str="data-d-stroke-original-paint";
const ORIGINAL_WIDTH:&str="data-d-stroke-original-width";
const GENERATED_ID:&str="data-d-stroke-generated-id";
const ALIGN_BASIS:&str="data-d-stroke-align-basis";
// Owned SVG helpers are geometry, not independent authored artwork. Reset
// the CSS cascade on each generated node (including containers), then opt in
// only the exact geometry/paint that the helper needs. Custom properties are
// deliberately not affected by CSS all, preserving the source token binding.
const HELPER_RESET:&str="all:initial!important;";
const MARKER_RESET:&str="all:initial!important;overflow:visible!important;";
const CLIP_RESET:&str="all:initial!important;fill-rule:inherit!important;clip-rule:inherit!important;";
const DECORATION_RESET:&str="all:initial!important;color:inherit!important;stroke-linecap:inherit!important;stroke-linejoin:inherit!important;stroke-miterlimit:inherit!important;stroke-dasharray:inherit!important;stroke-dashoffset:inherit!important;stroke-opacity:inherit!important;fill-rule:inherit!important;clip-rule:inherit!important;";


#[derive(Clone,Debug,PartialEq)]
pub struct DocumentStrokeGeometry {
    pub vector:bool,
    pub closed:bool,
    pub align:String,
    pub cap:String,
    pub join:String,
    pub dash:Option<f64>,
    pub gap:Option<f64>,
    pub start:String,
    pub end:String,
    pub line_style:String,
    pub authored:std::collections::BTreeSet<String>,
    local_paint:[bool;3],
}
impl DocumentStrokeGeometry{
    pub fn authored_owns(&self,props:&[&str])->bool{self.authored.contains("all")||props.iter().any(|p|self.authored.contains(*p))}
}
#[derive(Clone,Copy,Debug,PartialEq)]
pub enum DocumentStrokeEdit<'a>{
    Align(&'a str), Cap(&'a str), Join(&'a str), Dash(f64), Gap(f64),
    Start(&'a str), End(&'a str), LineStyle(&'a str),
}
fn unsupported(message:&str)->Error{Error(message.into())}
fn number(raw:&str)->Option<f64>{raw.trim().trim_end_matches("px").parse::<f64>().ok().filter(|n|n.is_finite()&&*n>=0.)}
fn choice(value:&str,options:&[&str])->Result<()>{
    crate::validation::ensure(options.contains(&value),"Choose a supported stroke option.")
}
fn aligned(node:NodeRef<'_>)->bool{node.attr(SVG_ALIGN).is_some_and(|v|matches!(&*v,"inside"|"outside"))}
pub(super) fn original_vector_paint(node:NodeRef<'_>,key:&str)->Option<String>{
    let raw=if aligned(node){match key{"fill"=>ORIGINAL_FILL,"stroke"=>ORIGINAL_STROKE,"stroke-width"=>ORIGINAL_WIDTH,_=>key}}else{key};
    if !aligned(node)&&matches!(key,"fill"|"stroke"|"stroke-width"){
        if let Some(value)=node.attr("style").and_then(|style|crate::css_ast::parse_inline_style_declarations(&style).into_iter().rev().find(|d|d.property==key).map(|d|d.value)){return Some(value);}
    }
    node.attr(raw).filter(|s|!s.is_empty()).map(|s|s.to_string())
}
fn stroke_wrap(key:&str,value:&str)->String{
    match key{
        "fill"=>format!("var(--desegnos-stroke-fill, {value})"),
        "stroke"=>format!("var(--desegnos-stroke-visible, {value})"),
        "stroke-width"=>format!("calc(var(--desegnos-stroke-multiplier,1) * {}px)",value.trim_end_matches("px")),
        _=>value.into(),
    }
}
pub(super) fn aligned_paint_edit(node:NodeRef<'_>,key:&str,value:&str)->Option<(String,&'static str)>{
    if !aligned(node){return None;}
    let receipt=match key{"fill"=>ORIGINAL_FILL,"stroke"=>ORIGINAL_STROKE,"stroke-width"=>ORIGINAL_WIDTH,_=>return None};
    Some((stroke_wrap(key,value),receipt))
}
pub(super) fn vector_line_style(node:NodeRef<'_>)->String{
    node.attr("data-d-stroke-line-style").map_or_else(||if dash_pair(node).is_some(){"dashed".into()}else{"solid".into()},|v|v.to_string())
}
fn dash_pair(node:NodeRef<'_>)->Option<(f64,f64)>{
    dash_values(&node.attr("stroke-dasharray")?)
}
fn dash_values(raw:&str)->Option<(f64,f64)>{
    let values=raw.split(|c:char|c.is_ascii_whitespace()||c==',').filter(|s|!s.is_empty()).map(number).collect::<Option<Vec<_>>>()?;
    match values.as_slice(){[a,b] if *a+*b>0.=>Some((*a,*b)),[a] if *a>0.=>Some((*a,*a)),_=>None}
}
fn svg_closed(svg:NodeRef<'_>,node:NodeRef<'_>)->Result<bool>{
    if is_tag(&node,"line"){return Ok(false);}
    Ok(boolean::parse_contours(&node.attr("d").ok_or_else(invalid)?,Units::from_viewbox(svg)?)?.iter().all(|p|p.closed))
}
pub fn document_stroke_geometry(code:&PageCode,id:Uuid)->Option<DocumentStrokeGeometry>{
    let doc=Document::from(code.html.as_str());let owner=layer(&doc,id).ok().flatten()?;
    if let Some(svg)=pen_svg(owner).filter(|_| matches!(owner.attr("data-d-kind").as_deref(),Some("path"|"line"))||is_tag(&owner,"svg")||owner.children().iter().any(|n|is_tag(n,"svg"))){
        if let Some(node)=pen_path(svg){
            let closed=svg_closed(svg,node).ok()?;
            let dash=dash_pair(node);
            let mut authored=svg_owned_properties(code,&doc,node);
            if ["opacity","fill-opacity"].iter().any(|prop|node.attr(prop).is_some_and(|v|number(&v)!=Some(1.))){authored.insert("align".into());}

            for (side,prop) in [("start","marker-start"),("end","marker-end")]{
                if node.attr(prop).is_some_and(|v|&*v!="none")&&!node.has_attr(&format!("data-d-stroke-{side}")){authored.insert(prop.into());}
            }
            return Some(DocumentStrokeGeometry{vector:true,closed,align:node.attr(SVG_ALIGN).map_or("center".into(),|v|v.to_string()),
                cap:node.attr("stroke-linecap").map_or("butt".into(),|v|v.to_string()),
                join:node.attr("stroke-linejoin").map_or("miter".into(),|v|v.to_string()),
                dash:dash.map(|v|v.0),gap:dash.map(|v|v.1),
                start:node.attr("data-d-stroke-start").map_or("none".into(),|v|v.to_string()),
                end:node.attr("data-d-stroke-end").map_or("none".into(),|v|v.to_string()),
                line_style:vector_line_style(node),authored,local_paint:[node.has_attr("stroke"),node.has_attr("stroke-width"),node.has_attr("fill")]});
        }
    }
    Some(DocumentStrokeGeometry{vector:false,closed:true,align:owner.attr(BOX_ALIGN).map_or("inside".into(),|v|v.to_string()),cap:"butt".into(),join:"miter".into(),dash:None,gap:None,start:"none".into(),end:"none".into(),line_style:String::new(),authored:Default::default(),local_paint:[false;3]})
}

/// Inspector readback uses the cached cascade of the actual SVG paint node.
/// The editing guard remains conservative for CSS declarations it cannot
/// safely replace, while independent presentation properties are editable.
pub fn document_stroke_geometry_for_width(code:&SharedPageCode,id:Uuid,width:f64)->Option<DocumentStrokeGeometry>{
    let mut geometry=document_stroke_geometry(code,id)?;
    if !geometry.vector{return Some(geometry);}
    let contexts=code.cached_vector_paint_contexts(width);
    let Some(context)=contexts.get(&id)else{return Some(geometry)};
    let computed=|property:&str|context.bindings.get(property).map(|binding|binding.resolved.trim());
    for (prop,field,choices) in [
        ("stroke-linecap",&mut geometry.cap,["butt","round","square"]),
        ("stroke-linejoin",&mut geometry.join,["miter","round","bevel"])] {
        if let Some(value)=computed(prop){
            if choices.contains(&value){*field=value.to_owned();}else{geometry.authored.insert(prop.into());}
        }
    }
    if let Some(value)=computed("stroke-dasharray"){
        if value.eq_ignore_ascii_case("none"){
            geometry.dash=None;geometry.gap=None;geometry.line_style="solid".into();
        }else if let Some((dash,gap))=dash_values(value){
            geometry.dash=Some(dash);geometry.gap=Some(gap);
            geometry.line_style=if dash==0.&&geometry.cap=="round"{"dotted".into()}else{"dashed".into()};
        }else{geometry.authored.insert("stroke-dasharray".into());}
    }
    // Paint-server URLs, unsupported expressions and non-numeric lengths
    // cannot be represented by our hex/numeric controls. Make that obvious
    // before offering an edit which would discard an authored binding.
    if !context.managed_align{
        let inherited= [("stroke","none"),("stroke-width","1"),("fill","black")].iter().enumerate().any(|(i,(key,initial))|
            !geometry.local_paint[i] && computed(key).is_some_and(|value|value!=*initial));
        if inherited{geometry.authored.insert("align".into());}
        if let Some(value)=computed("stroke") && crate::authored_geometry::parse_css_color(value).is_none()
            && context.bindings.get("stroke").and_then(|binding|crate::authored_geometry::parse_colour_var(&binding.raw)).is_none(){
            geometry.authored.insert("stroke".into());
        }
        if let Some(value)=computed("stroke-width") && number(value).is_none(){
            geometry.authored.insert("stroke-width".into());
        }
    }
    Some(geometry)
}

fn svg_owned_properties(code:&PageCode,doc:&Document,node:NodeRef<'_>)->std::collections::BTreeSet<String>{
    svg_owned_properties_for_nodes(code,doc,&[node])
}
pub(super) fn svg_owned_properties_for_nodes(code:&PageCode,doc:&Document,nodes:&[NodeRef<'_>])->std::collections::BTreeSet<String>{
    let mut owned=std::collections::BTreeSet::new();
    let relevant=|p:&str|p=="all"||p=="color"||p=="fill"||p=="opacity"||p=="fill-opacity"||p=="d"||p=="transform"||p=="clip-path"||p=="mask"||p.starts_with("stroke")||p.starts_with("marker");
    for node in nodes{if let Some(style)=node.attr("style"){
        owned.extend(crate::css_ast::parse_inline_style_declarations(&style).into_iter().filter(|d|relevant(&d.property)).map(|d|d.property));
    }}
    let all=crate::code_index::find_inline_style_blocks(&code.html).into_iter().map(|(_,start,end,_)|&code.html[start..end]).chain(std::iter::once(code.css.as_str()));
    for css in all{
        for rule in &crate::CssDocument::parse(css).rules{
            if rule.declarations.iter().any(|d|relevant(&d.property))&&rule.selectors.iter().any(|sel|
                doc.try_select(&sel.base_selector).is_some_and(|matches|matches.nodes().iter().any(|n|nodes.iter().any(|owner|n.id==owner.id)))){
                owned.extend(rule.declarations.iter().filter(|d|relevant(&d.property)).map(|d|d.property.clone()));
            }
        }
    }
    owned
}
fn svg_property_owned(code:&PageCode,doc:&Document,node:NodeRef<'_>,props:&[&str])->bool{
    let owned=svg_owned_properties(code,doc,node);
    owned.contains("all")||props.iter().any(|p|owned.contains(*p))
}
pub(super) fn require_presentation(code:&PageCode,doc:&Document,path:NodeRef<'_>,props:&[&str])->Result<()>{
    crate::validation::ensure(!svg_property_owned(code,doc,path,props),"This stroke property is controlled by authored CSS. Edit it in Code.")
}
fn patch_path(code:&PageCode,id:Uuid,edits:&[(&str,Option<&str>)])->Result<PageCode>{
    let doc=Document::from(code.html.as_str());let owner=layer(&doc,id)?.ok_or_else(invalid)?;check_editable(owner)?;
    let path=pen_svg(owner).and_then(pen_path).ok_or_else(invalid)?;
    let mut next=code.clone();next.html=patch_svg_attrs(&code.html,layer_range(&code.html,id)?,&doc,path,None,edits)?;Ok(next)
}
fn patch_svg(code:&PageCode,id:Uuid,edits:&[(&str,Option<&str>)])->Result<PageCode>{
    let doc=Document::from(code.html.as_str());let svg=layer(&doc,id)?.and_then(pen_svg).ok_or_else(invalid)?;
    let mut next=code.clone();next.html=patch_svg_attrs(&code.html,layer_range(&code.html,id)?,&doc,svg,None,edits)?;Ok(next)
}
fn remove_owned(code:&PageCode,id:Uuid,kind:&str)->Result<PageCode>{
    let mut next=code.clone();
    loop{
        let doc=Document::from(next.html.as_str());let svg=layer(&doc,id)?.and_then(pen_svg).ok_or_else(invalid)?;
        let Some(node)=svg.children().into_iter().find(|n|n.attr(SVG_DEF).as_deref()==Some(kind)||(kind=="align"&&n.has_attr(SVG_DECORATION)))else{break;};
        next.html=remove_svg_node(&next.html,&doc,node)?;
    }
    Ok(next)
}
fn append_to_svg(code:&PageCode,id:Uuid,markup:&str)->Result<PageCode>{
    let doc=Document::from(code.html.as_str());let svg=layer(&doc,id)?.and_then(pen_svg).ok_or_else(invalid)?;
    // Parse inside an actual SVG context; dom_query's bare fragment parser
    // otherwise lowercases SVG names and creates HTML-namespace nodes.
    let temp=format!("desegnos-stroke-fragment-{}",Uuid::new_v4());
    let body=doc.select("body");let body=body.nodes().first().ok_or_else(invalid)?;
    body.append_html(format!("<svg id=\"{temp}\">{markup}</svg>"));
    let tmp=doc.select(&format!("[id='{temp}']"));let tmp=tmp.nodes().first().ok_or_else(invalid)?;
    for child in tmp.children(){svg.append_child(&child);}
    tmp.remove_from_parent();
    let scope=layer_range(&code.html,id)?;
    for span in tag_spans(&code.html[scope.clone()],"svg",true).into_iter().rev(){
        let mut next=code.clone();next.html.insert_str(scope.start+span.start,markup);
        if dom_matches(&next.html,&doc){return Ok(next);}
    }
    Err(invalid())
}
fn owned_helper(node:NodeRef<'_>)->bool{
    let owned=|n:&NodeRef<'_>|n.has_attr(SVG_DEF)||n.has_attr(SVG_DECORATION);
    owned(&node)||node.ancestors_it(None).any(|n|owned(&n))
}
fn authored_node_address(mut node:NodeRef<'_>)->Option<Vec<usize>>{
    if owned_helper(node){return None;}
    let mut address=Vec::new();
    while let Some(parent)=node.parent(){
        let pos=parent.children().into_iter().filter(|child|child.is_element()&&!owned_helper(*child)).position(|child|child.id==node.id)?;
        address.push(pos);node=parent;
    }
    address.reverse();Some(address)
}
/// Adding a real SVG definition changes DOM structure. A positional selector
/// (or :has()) could restyle the original source or some unrelated artwork.
/// Do not silently change that author paint as a side effect of a helper.
fn verify_helper_selector_stability(before:&PageCode,after:&PageCode)->Result<()>{
    let first=Document::from(before.html.as_str());let second=Document::from(after.html.as_str());
    let css=crate::code_index::find_inline_style_blocks(&before.html).into_iter().map(|(_,a,b,_)|&before.html[a..b]).chain(std::iter::once(before.css.as_str()));
    for text in css{
        for rule in &crate::CssDocument::parse(text).rules{
            for selector in &rule.selectors{
                let query=&selector.base_selector;
                let lower=query.to_ascii_lowercase();
                let sensitive=[":has(",":nth-",":first-",":last-",":only-",":empty","+", "~","[marker-","[data-d-stroke"].iter().any(|part|lower.contains(part));
                if !sensitive||query.is_empty(){continue;}
                let addresses=|doc:&Document|doc.try_select(query).map(|matched|matched.nodes().iter().filter_map(|n|authored_node_address(*n)).collect::<std::collections::BTreeSet<_>>());
                match (addresses(&first),addresses(&second)){
                    (Some(a),Some(b)) if a==b=>{},
                    (None,None) if !["svg","path","marker","defs","[data-d"].iter().any(|part|lower.contains(part))=>{},
                    _=>return Err(unsupported("An authored positional or structural CSS selector changes when stroke helpers are added. Update that selector in Code first.")),
                }
            }
        }
    }
    Ok(())
}

fn remove_vector_align(code:&PageCode,id:Uuid)->Result<PageCode>{
    let doc=Document::from(code.html.as_str());let svg=layer(&doc,id)?.and_then(pen_svg).ok_or_else(invalid)?;let node=pen_path(svg).ok_or_else(invalid)?;
    if !aligned(node){return Ok(code.clone());}
    let f=original_vector_paint(node,"fill");let s=original_vector_paint(node,"stroke");let w=original_vector_paint(node,"stroke-width");
    let mut edits=vec![(SVG_ALIGN,None),(ALIGN_BASIS,None),(ORIGINAL_FILL,None),(ORIGINAL_STROKE,None),(ORIGINAL_WIDTH,None),("fill",f.as_deref()),("stroke",s.as_deref()),("stroke-width",w.as_deref())];
    if node.has_attr(GENERATED_ID){edits.extend([("id",None),(GENERATED_ID,None)]);}
    let style=svg.attr("style").map(|v|v.to_string()).unwrap_or_default();
    let base=style.strip_suffix(SVG_OWNED).ok_or_else(||unsupported("The shape stroke alignment was changed in Code."))?;
    let draft=remove_owned(code,id,"align")?;
    let draft=patch_path(&draft,id,&edits)?;
    patch_svg(&draft,id,&[("style",(!base.is_empty()).then_some(base))])
}
fn set_vector_align(code:&PageCode,id:Uuid,rect:Rect,align:&str)->Result<PageCode>{
    choice(align,&["inside","center","outside"])?;
    let base=remove_vector_align(code,id)?;
    if align=="center"{return Ok(base);}
    let doc=Document::from(base.html.as_str());let svg=layer(&doc,id)?.and_then(pen_svg).ok_or_else(invalid)?;let path=pen_path(svg).ok_or_else(invalid)?;
    crate::validation::ensure(svg_closed(svg,path)?,"Close the path before aligning its stroke.")?;
    require_presentation(&base,&doc,path,&["stroke","stroke-width","fill","opacity","fill-opacity","clip-path","mask","d","transform"])?;
    crate::validation::ensure(["opacity","fill-opacity"].iter().all(|prop|path.attr(prop).is_none_or(|v|number(&v)==Some(1.))),
        "Use a fully opaque SVG path before aligning its stroke; artwork opacity can be set on the layer.")?;
    crate::validation::ensure(!path.has_attr("clip-path")&&!path.has_attr("mask")&&!path.has_attr("transform")&&!path.has_attr("filter"),
        "This path has an authored clip, mask, transform or filter. Align its stroke in Code.")?;
    let raw_fill=path.attr("fill").map(|v|v.to_string());let raw_stroke=path.attr("stroke").map(|v|v.to_string());let raw_width=path.attr("stroke-width").map(|v|v.to_string());
    let width=raw_width.as_deref().unwrap_or("1");
    crate::validation::ensure(number(width).is_some(),"Use a numeric stroke width before changing alignment.")?;
    let fill=stroke_wrap("fill",raw_fill.as_deref().unwrap_or("black"));
    let stroke=stroke_wrap("stroke",raw_stroke.as_deref().unwrap_or("none"));
    let wide=stroke_wrap("stroke-width",width);
    let generated=path.attr("id").is_none();
    let path_id=path.attr("id").map(|v|v.to_string()).unwrap_or_else(||format!("d-stroke-source-{id}"));
    let def_id=format!("d-stroke-align-{id}");
    crate::validation::ensure(doc.select(&format!("[id='{def_id}']")).nodes().is_empty()
        && (!generated||doc.select(&format!("[id='{path_id}']")).nodes().is_empty()),"An authored SVG uses this stroke definition ID.")?;
    let basis=format!("{} {}",rect.width,rect.height);
    let mut edits=vec![(SVG_ALIGN,Some(align)),(ALIGN_BASIS,Some(basis.as_str())),(ORIGINAL_FILL,Some(raw_fill.as_deref().unwrap_or(""))),(ORIGINAL_STROKE,Some(raw_stroke.as_deref().unwrap_or(""))),(ORIGINAL_WIDTH,Some(raw_width.as_deref().unwrap_or(""))),("fill",Some(fill.as_str())),("stroke",Some(stroke.as_str())),("stroke-width",Some(wide.as_str()))];
    if generated{edits.extend([("id",Some(path_id.as_str())),(GENERATED_ID,Some(""))]);}
    let style=format!("{}{SVG_OWNED}",svg.attr("style").as_deref().unwrap_or(""));
    let draft=patch_path(&base,id,&edits)?;
    let draft=patch_svg(&draft,id,&[("style",Some(&style))])?;
    let href=attr(&path_id);
    let shape=format!("<use href=\"#{href}\" style=\"{CLIP_RESET}--desegnos-stroke-visible:none!important;--desegnos-stroke-fill:black!important;\"/>");
    let definition=if align=="inside"{format!("<clipPath id=\"{def_id}\" style=\"{CLIP_RESET}\">{shape}</clipPath>")}
        else{
            let units=Units::from_viewbox(svg)?;
            // SVG masks are rasterized within their actual region by Blink.
            // A giant sentinel rectangle can overflow Skia and erase all
            // paint. Fit the inverse mask to the viewBox plus stroke extent.
            let base=if path.attr("vector-effect").as_deref()==Some("non-scaling-stroke"){rect.width.min(rect.height)}
                else{units.dimensions[0].min(units.dimensions[1])};
            let miter=path.attr("stroke-miterlimit").as_deref().and_then(number).unwrap_or(4.).max(1.);
            let margin=(number(width).unwrap_or_default()*miter/base.max(0.001)+2.).ceil().max(2.);
            crate::validation::ensure(margin.is_finite()&&margin<=128.,"This stroke is too wide for the current shape. Reduce its width or enlarge the shape.")?;
            let x=units.origin[0]-margin*units.dimensions[0];let y=units.origin[1]-margin*units.dimensions[1];
            let w=(1.+2.*margin)*units.dimensions[0];let h=(1.+2.*margin)*units.dimensions[1];
            let dimensions=format!("x:{x}px!important;y:{y}px!important;width:{w}px!important;height:{h}px!important;");
            format!("<mask id=\"{def_id}\" maskUnits=\"userSpaceOnUse\" x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" style=\"{CLIP_RESET}mask-type:luminance!important;{dimensions}\"><rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" fill=\"white\" style=\"{HELPER_RESET}fill:white!important;stroke:none!important;{dimensions}\"/>{shape}</mask>")
        };
    let prop=if align=="inside"{"clip-path"}else{"mask"};
    let next=append_to_svg(&draft,id,&format!("<defs {SVG_DEF}=\"align\" style=\"{CLIP_RESET}\">{definition}</defs><use {SVG_DECORATION}=\"\" href=\"#{href}\" style=\"{DECORATION_RESET}--desegnos-stroke-visible:initial!important;--desegnos-stroke-fill:none!important;--desegnos-stroke-multiplier:2!important;{prop}:url(#{def_id})!important;\" {prop}=\"url(#{def_id})\"/>"))?;
    verify_helper_selector_stability(code,&next)?;
    Ok(next)
}

fn marker_graphic(kind:&str)->(String,f64,f64){
    let filled=|d:&str|format!("<path d=\"{d}\" fill=\"context-stroke\" stroke=\"none\" style=\"{HELPER_RESET}d:path('{d}')!important;fill:context-stroke!important;stroke:none!important;stroke-width:0!important;\"/>");
    match kind{
        "arrow"=>{
            let d="M0 0 L6 3 L0 6";
            (format!("<path d=\"{d}\" fill=\"none\" stroke=\"context-stroke\" stroke-width=\"0.85\" stroke-linecap=\"round\" stroke-linejoin=\"round\" style=\"{HELPER_RESET}d:path('{d}')!important;fill:none!important;stroke:context-stroke!important;stroke-width:0.85px!important;stroke-linecap:round!important;stroke-linejoin:round!important;\"/>"),6.,3.)
        },
        "triangle"=>(filled("M0 0 L6 3 L0 6 Z"),6.,3.),
        "circle"=>(format!("<circle cx=\"3\" cy=\"3\" r=\"2.5\" fill=\"context-stroke\" stroke=\"none\" style=\"{HELPER_RESET}cx:3px!important;cy:3px!important;r:2.5px!important;fill:context-stroke!important;stroke:none!important;stroke-width:0!important;\"/>"),3.,3.),
        _=>(filled("M0 3 L3 0 L6 3 L3 6 Z"),3.,3.),
    }
}
fn marker_transform(svg:NodeRef<'_>,node:NodeRef<'_>,side:&str,rect:Rect,rx:f64,ry:f64)->Result<String>{
    let units=Units::from_viewbox(svg)?;
    let mut sx=rect.width/units.dimensions[0];let mut sy=rect.height/units.dimensions[1];
    if svg.attr("preserveAspectRatio").as_deref()!=Some("none"){let scale=sx.min(sy);sx=scale;sy=scale;}
    if node.attr("vector-effect").as_deref()!=Some("non-scaling-stroke")||(sx-sy).abs()<1e-9{return Ok(String::new());}
    let (dx,dy)=if is_tag(&node,"line"){
        let n=|k:&str|node.attr(k).and_then(|v|v.parse::<f64>().ok()).unwrap_or_default();
        (n("x2")-n("x1"),n("y2")-n("y1"))
    }else{
        let path=parse_d(&node.attr("d").ok_or_else(invalid)?,units)?;
        let (a,b,handles)=if side=="start"{let a=&path.nodes[0];let b=&path.nodes[1];(a,b,[a.out_handle,b.in_handle])}
            else{let n=path.nodes.len();let a=&path.nodes[n-1];let b=&path.nodes[n-2];(a,b,[a.in_handle,b.out_handle])};
        let p=handles.into_iter().flatten().find(|p|(p[0]-a.x).abs()+(p[1]-a.y).abs()>1e-8).unwrap_or([b.x,b.y]);
        ((p[0]-a.x)*units.dimensions[0],(p[1]-a.y)*units.dimensions[1])
    };
    if !sx.is_finite()||!sy.is_finite()||sx<=0.||sy<=0.||dx.abs()+dy.abs()<1e-8{return Err(unsupported("The path endpoint has no measurable direction."));}
    let t=dy.atan2(dx);let p=(sy*dy).atan2(sx*dx);let (st,ct)=t.sin_cos();let (sp,cp)=p.sin_cos();
    // Chromium removes the mean SVG scale for non-scaling stroke markers,
    // but leaves anisotropic distortion. Cancel that distortion in the
    // endpoint's own tangent basis.
    let m=(sx+sy)/2.;
    let a=m*(ct*cp/sx+st*sp/sy);let b=m*(-st*cp/sx+ct*sp/sy);
    let c=m*(-ct*sp/sx+st*cp/sy);let d=m*(st*sp/sx+ct*cp/sy);
    Ok(format!("matrix({a} {b} {c} {d} {} {})",rx-a*rx-c*ry,ry-b*rx-d*ry))
}
fn set_marker(code:&PageCode,id:Uuid,rect:Rect,side:&str,kind:&str)->Result<PageCode>{
    choice(kind,&["none","arrow","triangle","circle","diamond"])?;
    let doc=Document::from(code.html.as_str());let svg=layer(&doc,id)?.and_then(pen_svg).ok_or_else(invalid)?;let path=pen_path(svg).ok_or_else(invalid)?;
    let prop=if side=="start"{"marker-start"}else{"marker-end"};
    let receipt=if side=="start"{"data-d-stroke-start"}else{"data-d-stroke-end"};
    if kind!="none"{crate::validation::ensure(!svg_closed(svg,path)?,"Open the path before adding arrowheads.")?;}
    require_presentation(code,&doc,path,&[prop,"marker"])?;
    crate::validation::ensure(path.attr(prop).is_none_or(|v|&*v=="none")||path.has_attr(receipt),"This endpoint has an authored SVG marker. Edit it in Code.")?;
    let old_id=path.attr(prop).and_then(|v|v.strip_prefix("url(#").and_then(|v|v.strip_suffix(')')).map(str::to_owned));
    let def_id=old_id.unwrap_or_else(||format!("d-stroke-{side}-{id}"));
    let draft=remove_owned(code,id,side)?;
    if kind!="none"{
        let remaining=Document::from(draft.html.as_str());
        crate::validation::ensure(remaining.select("[id]").nodes().iter().all(|n|n.attr("id").as_deref()!=Some(def_id.as_str())),
            "An authored SVG uses this endpoint marker ID.")?;
    }
    if kind=="none"{
        let next=patch_path(&draft,id,&[(receipt,None),(prop,None)])?;
        let other=if side=="start"{"data-d-stroke-end"}else{"data-d-stroke-start"};
        if !path.has_attr(other){
            let style=svg.attr("style").map(|v|v.to_string()).unwrap_or_default();
            if let Some(base)=style.strip_suffix(MARKER_OVERFLOW){return patch_svg(&next,id,&[("style",(!base.is_empty()).then_some(base))]);}
        }
        return Ok(next);
    }
    let (graphic,rx,ry)=marker_graphic(kind);
    let matrix=marker_transform(svg,path,side,rect,rx,ry)?;
    let transform=if matrix.is_empty(){graphic}else{
        let css_matrix=matrix.replace(' ',",");
        format!("<g transform=\"{matrix}\" style=\"{HELPER_RESET}transform:{css_matrix}!important;transform-origin:0 0!important;transform-box:view-box!important;\">{graphic}</g>")
    };
    let url=format!("url(#{def_id})");
    let draft=patch_path(&draft,id,&[(receipt,Some(kind)),(prop,Some(&url))])?;
    let style=svg.attr("style").map(|v|v.to_string()).unwrap_or_default();
    let draft=if style.ends_with(MARKER_OVERFLOW){draft}
        else{patch_svg(&draft,id,&[("style",Some(&format!("{style}{MARKER_OVERFLOW}")))])?};
    let next=append_to_svg(&draft,id,&format!("<defs {SVG_DEF}=\"{side}\" style=\"{MARKER_RESET}\"><marker id=\"{}\" viewBox=\"0 0 6 6\" markerWidth=\"6\" markerHeight=\"6\" refX=\"{rx}\" refY=\"{ry}\" orient=\"auto-start-reverse\" markerUnits=\"strokeWidth\" overflow=\"visible\" style=\"{MARKER_RESET}\">{transform}</marker></defs>",attr(&def_id)))?;
    verify_helper_selector_stability(code,&next)?;
    Ok(next)
}
/// Width changes scale markerUnits automatically. Preserve the measured
/// endpoint correction unless the path itself or its viewport changes.
pub(crate) fn refresh_vector_stroke_width(code:&PageCode,id:Uuid)->Result<PageCode>{
    let doc=Document::from(code.html.as_str());
    let Some(path)=layer(&doc,id)?.and_then(pen_svg).and_then(pen_path)else{return Ok(code.clone())};
    if path.attr(SVG_ALIGN).as_deref()!=Some("outside"){return Ok(code.clone());}
    let basis=path.attr(ALIGN_BASIS).and_then(|v|{
        let values=v.split_ascii_whitespace().map(str::parse::<f64>).collect::<std::result::Result<Vec<_>,_>>().ok()?;
        match values.as_slice(){[width,height] if *width>0.&&*height>0.&&width.is_finite()&&height.is_finite()=>Some(Rect{x:0.,y:0.,width:*width,height:*height}),_=>None}
    }).ok_or_else(||unsupported("Reapply Outside alignment to measure this shape before changing its stroke width."))?;
    set_vector_align(code,id,basis,"outside")
}

pub(crate) fn refresh_vector_markers(code:&PageCode,id:Uuid,rect:Rect)->Result<PageCode>{
    if !code.html.contains("data-d-stroke-start")&&!code.html.contains("data-d-stroke-end")&&!code.html.contains("data-d-stroke-align"){return Ok(code.clone());}
    let Some(g)=document_stroke_geometry(code,id).filter(|g|g.vector)else{return Ok(code.clone());};
    if g.closed && g.align=="outside"{return set_vector_align(code,id,rect,"outside");}
    if g.closed{return Ok(code.clone());}
    let mut next=code.clone();if g.start!="none"{next=set_marker(&next,id,rect,"start",&g.start)?;}if g.end!="none"{next=set_marker(&next,id,rect,"end",&g.end)?;}Ok(next)
}

fn wrapped_control_child<'a>(owner:NodeRef<'a>)->Option<NodeRef<'a>>{
    let mut elems=owner.children().into_iter().filter(|n|n.is_element());
    let child=elems.next()?;
    if elems.next().is_some(){return None;}
    let tag=child.node_name()?;
    matches!(tag.as_ref(),"button"|"a"|"input"|"select"|"textarea").then_some(child)
}

fn strip_box_owned_suffix(style:&str)->Result<Option<&str>>{
    let Some((base,suffix))=style.split_once(BOX_OWNED)else{return Ok(None);};
    let mut parts=Vec::new();
    let mut start=0usize;
    let mut depth=0i32;
    for (idx,ch) in suffix.char_indices(){
        match ch{
            '('=>depth+=1,
            ')'=>depth-=1,
            ';' if depth==0=>{
                let item=suffix[start..idx].trim();
                if !item.is_empty(){parts.push(item);}
                start=idx+1;
            }
            _=>{}
        }
    }
    let tail=suffix[start..].trim();
    if !tail.is_empty(){parts.push(tail);}
    let mut has_border_color=false;
    let mut has_outline=false;
    let mut has_outline_offset=false;
    for part in &parts{
        let Some((prop,val))=part.split_once(':')else{
            return Err(unsupported("The box stroke alignment inline style was changed in Code. Put custom inline styles before /* desegnos:stroke-align */, or remove data-d-stroke-box-align."));
        };
        let prop=prop.trim().to_ascii_lowercase();
        let val_trimmed=val.trim();
        let clean=crate::css_ast::strip_css_important(val_trimmed).trim();
        let important=clean.len()!=val_trimmed.len();
        if !important{
            return Err(unsupported("The box stroke alignment inline style was changed in Code. Put custom inline styles before /* desegnos:stroke-align */, or remove data-d-stroke-box-align."));
        }
        match prop.as_str(){
            "border-color" if clean.eq_ignore_ascii_case("transparent")=>{has_border_color=true;}
            "outline"=>{has_outline=true;}
            "outline-offset"=>{has_outline_offset=true;}
            _=>{
                return Err(unsupported("The box stroke alignment inline style was changed in Code. Put custom inline styles before /* desegnos:stroke-align */, or remove data-d-stroke-box-align."));
            }
        }
    }
    if parts.len()!=3||!has_border_color||!has_outline||!has_outline_offset{
        return Err(unsupported("The box stroke alignment inline style was changed in Code. Switch Align to Inside or remove data-d-stroke-box-align."));
    }
    Ok(Some(base))
}

fn box_css_markers(id:Uuid)->(String,String){
    (format!("{BOX_CSS_START_PREFIX}{id} */"),format!("{BOX_CSS_END_PREFIX}{id} */"))
}

fn find_box_align_css_spans(css:&str)->Result<Vec<(Uuid,std::ops::Range<usize>)>>{
    if !css.contains(BOX_CSS_START_PREFIX)&&!css.contains(BOX_CSS_END_PREFIX){
        return Ok(Vec::new());
    }
    let mut spans=Vec::new();
    let mut seen=std::collections::BTreeSet::new();
    let mut cursor=0usize;
    while let Some(rel)=css[cursor..].find(BOX_CSS_START_PREFIX){
        let start=cursor+rel;
        let after_prefix=start+BOX_CSS_START_PREFIX.len();
        let Some(end_comment)=css[after_prefix..].find(" */")else{
            return Err(unsupported("The managed box stroke alignment CSS block was edited incompletely. Remove the complete /* desegnos-stroke-align:... */ block or switch Align to Inside."));
        };
        let id_str=css[after_prefix..after_prefix+end_comment].trim();
        let id=Uuid::parse_str(id_str).map_err(|_|unsupported("The managed box stroke alignment CSS block has an invalid layer ID. Remove the complete /* desegnos-stroke-align:... */ block or switch Align to Inside."))?;
        if !seen.insert(id){
            return Err(unsupported("Duplicate managed box stroke alignment CSS blocks found. Remove the duplicate /* desegnos-stroke-align:... */ block in Code."));
        }
        let end_marker=format!("{BOX_CSS_END_PREFIX}{id} */");
        let search_from=after_prefix+end_comment+3;
        let Some(end_rel)=css[search_from..].find(&end_marker)else{
            return Err(unsupported("The managed box stroke alignment CSS block was edited incompletely. Remove the complete /* desegnos-stroke-align:... */ block or switch Align to Inside."));
        };
        let mut block_end=search_from+end_rel+end_marker.len();
        if css.as_bytes().get(block_end)==Some(&b'\r'){block_end+=1;}
        if css.as_bytes().get(block_end)==Some(&b'\n'){block_end+=1;}
        spans.push((id,start..block_end));
        cursor=block_end;
    }
    spans.sort_by_key(|(_,r)|r.start);
    if spans.windows(2).any(|w|w[0].1.end>w[1].1.start){
        return Err(unsupported("Overlapping managed box stroke alignment CSS blocks need Code repair."));
    }
    let mut stripped=css.to_owned();
    for (_,range) in spans.iter().rev(){stripped.replace_range(range.clone(),"");}
    if stripped.contains(BOX_CSS_START_PREFIX)||stripped.contains(BOX_CSS_END_PREFIX){
        return Err(unsupported("The managed box stroke alignment CSS block was edited incompletely. Remove the complete /* desegnos-stroke-align:... */ block or switch Align to Inside."));
    }
    Ok(spans)
}

fn strip_all_box_align_css_blocks(css:&str)->Result<String>{
    let spans=find_box_align_css_spans(css)?;
    if spans.is_empty(){return Ok(css.to_owned());}
    let mut next=css.to_owned();
    for (_,range) in spans.into_iter().rev(){next.replace_range(range,"");}
    Ok(next)
}

fn strip_box_align_css_block(css:&str,id:Uuid)->Result<String>{
    let (start_marker,end_marker)=box_css_markers(id);
    if !css.contains(&start_marker)&&!css.contains(&end_marker){
        return Ok(css.to_owned());
    }
    let spans=find_box_align_css_spans(css)?;
    let mut next=css.to_owned();
    for (block_id,range) in spans.into_iter().rev(){
        if block_id==id{next.replace_range(range,"");}
    }
    Ok(next)
}

fn clear_box_owned(code:&PageCode,id:Uuid)->Result<PageCode>{
    let doc=Document::from(code.html.as_str());
    let node=layer(&doc,id)?.ok_or_else(invalid)?;
    let clean_css=strip_box_align_css_block(&code.css,id)?;
    if !node.has_attr(BOX_ALIGN){
        let mut next=code.clone();
        next.css=clean_css;
        return Ok(next);
    }
    let owner_style=node.attr("style").map(|v|v.to_string()).unwrap_or_default();
    let owner_base=strip_box_owned_suffix(&owner_style)?;
    let child=wrapped_control_child(node);
    let child_style=child.and_then(|c|c.attr("style").map(|v|v.to_string())).unwrap_or_default();
    let child_base=if child.is_some(){strip_box_owned_suffix(&child_style)?}else{None};
    match (owner_base,child_base){
        (Some(base),None)=>{
            let mut next=code.clone();
            next.css=clean_css;
            next.html=crate::code_index::patch_layer_attributes(&code.html,id,&[(BOX_ALIGN,None),("style",(!base.is_empty()).then_some(base))])?;
            Ok(next)
        }
        (None,Some(base))=>{
            let child_node=child.ok_or_else(invalid)?;
            let mut next=code.clone();
            next.css=clean_css;
            next.html=patch_svg_attrs(&code.html,layer_range(&code.html,id)?,&doc,child_node,None,&[("style",(!base.is_empty()).then_some(base))])?;
            next.html=crate::code_index::patch_layer_attributes(&next.html,id,&[(BOX_ALIGN,None)])?;
            Ok(next)
        }
        (Some(_),Some(_))=>Err(unsupported("The box stroke alignment was duplicated in Code. Switch Align to Inside or remove data-d-stroke-box-align.")),
        (None,None)=>Err(unsupported("The box stroke alignment was changed in Code. Switch Align to Inside or remove data-d-stroke-box-align.")),
    }
}

pub fn document_box_stroke_base(code:&SharedPageCode,id:Uuid)->Option<SharedPageCode>{
    if !code.html.contains(BOX_ALIGN){return None;}
    let doc=Document::from(code.html.as_str());if !layer(&doc,id).ok().flatten()?.has_attr(BOX_ALIGN){return None;}
    clear_box_owned(code,id).ok().map(SharedPageCode::new)
}
pub(crate) fn box_stroke_alignment(code:&PageCode,id:Uuid)->Option<String>{
    if !code.html.contains(BOX_ALIGN){return None;}
    let doc=Document::from(code.html.as_str());layer(&doc,id).ok().flatten()?.attr(BOX_ALIGN).map(|v|v.to_string())
}
pub(crate) fn restore_box_stroke_base(code:&PageCode,id:Uuid)->Result<PageCode>{clear_box_owned(code,id)}

fn is_box_border_or_outline_prop(prop:&str)->bool{
    if prop=="all"||prop=="border"||prop=="outline"||prop.starts_with("outline-"){return true;}
    if let Some(rest)=prop.strip_prefix("border-"){
        return !matches!(rest,"radius"|"top-left-radius"|"top-right-radius"|"bottom-right-radius"|"bottom-left-radius"|"collapse"|"spacing");
    }
    false
}

fn has_responsive_border_or_outline_rule(code:&PageCode,id:Uuid,wrapped:bool)->bool{
    let all_css=crate::code_index::find_inline_style_blocks(&code.html)
        .into_iter().map(|(_,a,b,_)|&code.html[a..b])
        .chain(std::iter::once(code.css.as_str()));
    for css in all_css{
        for rule in &crate::CssDocument::parse(css).rules{
            if !rule.has_responsive_condition(){continue;}
            if !rule.declarations.iter().any(|d|is_box_border_or_outline_prop(&d.property)){continue;}
            if rule.selectors.iter().any(|arm|crate::authored_geometry::scoped_selector_matches_hook(&code.html,&rule.scopes,&arm.base_selector,id,wrapped)){
                return true;
            }
        }
    }
    false
}

fn is_outline_active_from_decls(
    outline:Option<(crate::authored_geometry::CascadePriority,&str)>,
    outline_style:Option<(crate::authored_geometry::CascadePriority,&str)>,
)->bool{
    let mut active=false;
    let mut entries:Vec<(crate::authored_geometry::CascadePriority,u8,bool,&str)>=Vec::new();
    if let Some((p,v))=outline{entries.push((p,0,false,v));}
    if let Some((p,v))=outline_style{entries.push((p,1,true,v));}
    entries.sort_by_key(|(p,rank,_,_)|(*p,*rank));
    for (_,_,is_style,val) in entries{
        let clean=val.trim();
        let lower=clean.to_ascii_lowercase();
        if is_style{
            active=!lower.is_empty()&&!matches!(lower.as_str(),"none"|"hidden"|"initial"|"unset");
        }else if lower.is_empty()||matches!(lower.as_str(),"none"|"0"|"0px"|"hidden"|"initial"|"unset"){
            active=false;
        }else{
            let tokens=crate::authored_geometry::split_css_tokens(clean);
            let has_none=tokens.iter().any(|t|matches!(t.to_ascii_lowercase().as_str(),"none"|"hidden"));
            let has_visible_style=tokens.iter().any(|t|matches!(t.to_ascii_lowercase().as_str(),"solid"|"dashed"|"dotted"|"double"|"groove"|"ridge"|"inset"|"outset"|"auto")||t.to_ascii_lowercase().contains("var("));
            active=!has_none&&has_visible_style;
        }
    }
    active
}

fn node_declarations_for_props(
    code:&PageCode,
    doc:&Document,
    target:NodeRef<'_>,
    width:f64,
    include_states:bool,
    keep:impl Fn(&str)->bool,
)->std::collections::BTreeMap<String,(crate::authored_geometry::CascadePriority,String)>{
    let mut map:std::collections::BTreeMap<String,(crate::authored_geometry::CascadePriority,String)>=Default::default();
    let mut record=|prop:&str,val:&str,important:bool,inline:bool,layer:Option<usize>,spec:(u32,u32,u32),order:usize|{
        if !keep(prop){return;}
        let layer_prio=match (important,layer){
            (false,None)=>i64::MAX,
            (false,Some(rank))=>rank as i64,
            (true,None)=>i64::MIN,
            (true,Some(rank))=>-(rank as i64),
        };
        let prio=(important,inline,layer_prio,spec,0usize,order);
        let value=crate::css_ast::strip_css_important(val).to_owned();
        match map.get(prop){
            Some((existing,_)) if *existing>prio=>{}
            _=>{map.insert(prop.to_owned(),(prio,value));}
        }
    };
    let all_css=crate::code_index::find_inline_style_blocks(&code.html)
        .into_iter().map(|(_,a,b,_)|&code.html[a..b])
        .chain(std::iter::once(code.css.as_str()));
    let mut order=0usize;
    for css in all_css{
        let parsed=crate::CssDocument::parse(css);
        for rule in &parsed.rules{
            order+=1;
            if !rule.media_applies(width)||rule.has_container_query(){continue;}
            if !rule.declarations.iter().any(|d|keep(&d.property)){continue;}
            let best_spec=rule.selectors.iter().filter_map(|sel|{
                if !include_states&&(!sel.states.is_empty()||sel.has_non_base_pseudo){return None;}
                if sel.base_selector.is_empty()||sel.full_selector.contains("::"){return None;}
                let matched=doc.try_select(&sel.base_selector)?.nodes().iter().any(|n|n.id==target.id);
                matched.then_some(sel.specificity)
            }).max();
            if let Some(spec)=best_spec{
                for decl in &rule.declarations{
                    record(&decl.property,&decl.value,decl.important,false,rule.layer_rank,spec,order);
                }
            }
        }
    }
    order+=1;
    if let Some(inline)=target.attr("style"){
        for decl in crate::css_ast::parse_inline_style_declarations(&inline){
            record(&decl.property,&decl.value,decl.important,true,None,(0,0,0),order);
        }
    }
    map
}

fn has_authored_outline(
    base:&PageCode,
    doc:&Document,
    owner:NodeRef<'_>,
    target:NodeRef<'_>,
    width:f64,
    decls:&std::collections::BTreeMap<String,crate::CascadeDeclaration>,
    priorities:&std::collections::BTreeMap<String,crate::authored_geometry::CascadePriority>,
)->bool{
    if target.id==owner.id{
        let outline=decls.get("outline").and_then(|d|Some((*priorities.get("outline")?,d.resolved_value.as_str())));
        let style=decls.get("outline-style").and_then(|d|Some((*priorities.get("outline-style")?,d.resolved_value.as_str())));
        return is_outline_active_from_decls(outline,style);
    }
    let child_map=node_declarations_for_props(base,doc,target,width,false,|p|matches!(p,"outline"|"outline-style"));
    let outline=child_map.get("outline").map(|(p,v)|(*p,v.as_str()));
    let style=child_map.get("outline-style").map(|(p,v)|(*p,v.as_str()));
    is_outline_active_from_decls(outline,style)
}

#[derive(Clone,Debug,Default,PartialEq)]
struct AlignBorderSide{
    width_px:Option<f64>,
    raw_width:Option<String>,
    style:Option<String>,
    raw_style:Option<String>,
    color:Option<String>,
    raw_color:Option<String>,
    unsupported:bool,
}

impl AlignBorderSide{
    fn is_active(&self)->bool{
        if self.unsupported{return true;}
        let style_active=self.style.as_deref().is_some_and(|s|!matches!(s,"none"|"hidden"));
        style_active&&self.width_px.unwrap_or(0.0)>0.0
    }
    fn style_supported(&self)->bool{
        self.style.as_deref().is_some_and(|s|matches!(s,"solid"|"dashed"|"dotted"|"double"|"groove"|"ridge"|"inset"|"outset"))
    }
}

fn is_valid_align_color_token(tok:&str)->bool{
    let lower=tok.trim().to_ascii_lowercase();
    lower=="currentcolor"||lower=="transparent"
        ||crate::authored_geometry::parse_colour_var(tok).is_some()
        ||crate::authored_geometry::parse_css_color(tok).is_some()
}

fn parse_align_border_shorthand(resolved:&str,raw:&str)->AlignBorderSide{
    let clean_res=crate::css_ast::strip_css_important(resolved).trim();
    let clean_raw=crate::css_ast::strip_css_important(raw).trim();
    if clean_res.eq_ignore_ascii_case("none")||clean_res=="0"||clean_res=="0px"{
        return AlignBorderSide{width_px:Some(0.0),style:Some("none".into()),..Default::default()};
    }
    let res_tokens=crate::authored_geometry::split_css_tokens(clean_res);
    let raw_tokens=crate::authored_geometry::split_css_tokens(clean_raw);
    let paired=raw_tokens.len()==res_tokens.len();
    let mut side=AlignBorderSide::default();
    for (idx,tok) in res_tokens.iter().enumerate(){
        let lower=tok.to_ascii_lowercase();
        let raw_tok=paired.then(||raw_tokens[idx]);
        if crate::authored_geometry::is_css_border_style_keyword(&lower){
            side.style=Some(lower);
            if let Some(rt)=raw_tok.filter(|t|t.to_ascii_lowercase().contains("var(")){
                side.raw_style=Some(rt.to_owned());
            }
        }else if let Some(w)=crate::authored_geometry::parse_css_border_width_token(tok){
            side.width_px=Some(w);
            if let Some(rt)=raw_tok.filter(|t|t.to_ascii_lowercase().contains("var(")){
                side.raw_width=Some(rt.to_owned());
            }
        }else if is_valid_align_color_token(tok){
            side.color=Some((*tok).to_owned());
            if let Some(rt)=raw_tok.filter(|t|t.to_ascii_lowercase().contains("var(")){
                side.raw_color=Some(rt.to_owned());
            }else if crate::authored_geometry::parse_colour_var(tok).is_some(){
                side.raw_color=Some((*tok).to_owned());
            }
        }else{
            side.unsupported=true;
        }
    }
    if !side.unsupported{
        if side.style.is_none(){side.style=Some("none".into());}
        if side.width_px.is_none(){
            side.width_px=Some(if side.style.as_deref().is_some_and(|s|matches!(s,"none"|"hidden")){0.0}else{3.0});
        }
    }
    side
}

fn align_border_key_rank(key:&str)->u8{
    match key{
        "border"=>0,
        "border-top"|"border-right"|"border-bottom"|"border-left"=>1,
        "border-width"|"border-style"|"border-color"=>2,
        _=>3,
    }
}

fn resolve_align_border_sides(
    decls:&std::collections::BTreeMap<String,crate::CascadeDeclaration>,
    priorities:&std::collections::BTreeMap<String,crate::authored_geometry::CascadePriority>,
)->[AlignBorderSide;4]{
    const KEYS:[&str;20]=[
        "border","border-top","border-right","border-bottom","border-left",
        "border-width","border-style","border-color",
        "border-top-width","border-right-width","border-bottom-width","border-left-width",
        "border-top-style","border-right-style","border-bottom-style","border-left-style",
        "border-top-color","border-right-color","border-bottom-color","border-left-color",
    ];
    let mut present:Vec<&str>=KEYS.into_iter().filter(|k|decls.contains_key(*k)).collect();
    present.sort_by_key(|k|(priorities.get(*k).copied(),align_border_key_rank(k)));
    let mut sides:[AlignBorderSide;4]=Default::default();
    for key in present{
        let Some(decl)=decls.get(key)else{continue;};
        let res=decl.resolved_value.trim();
        let raw=decl.raw_value.trim();
        match key{
            "border"=>{
                let s=parse_align_border_shorthand(res,raw);
                sides=[s.clone(),s.clone(),s.clone(),s];
            }
            "border-top"=>sides[0]=parse_align_border_shorthand(res,raw),
            "border-right"=>sides[1]=parse_align_border_shorthand(res,raw),
            "border-bottom"=>sides[2]=parse_align_border_shorthand(res,raw),
            "border-left"=>sides[3]=parse_align_border_shorthand(res,raw),
            "border-width"=>{
                let res_vals=crate::authored_geometry::expand_box_four_values(res);
                let raw_vals=crate::authored_geometry::expand_box_four_values(raw);
                if let Some(vals)=res_vals{
                    for (idx,tok) in vals.into_iter().enumerate(){
                        if let Some(w)=crate::authored_geometry::parse_css_border_width_token(tok){
                            sides[idx].width_px=Some(w);
                            sides[idx].raw_width=raw_vals.and_then(|rv|rv[idx].to_ascii_lowercase().contains("var(").then(||rv[idx].to_owned()));
                        }else{
                            sides[idx].unsupported=true;
                        }
                    }
                }else{
                    for s in &mut sides{s.unsupported=true;}
                }
            }
            "border-style"=>{
                let res_vals=crate::authored_geometry::expand_box_four_values(res);
                let raw_vals=crate::authored_geometry::expand_box_four_values(raw);
                if let Some(vals)=res_vals{
                    for (idx,tok) in vals.into_iter().enumerate(){
                        let lower=tok.trim().to_ascii_lowercase();
                        if crate::authored_geometry::is_css_border_style_keyword(&lower){
                            sides[idx].style=Some(lower);
                            sides[idx].raw_style=raw_vals.and_then(|rv|rv[idx].to_ascii_lowercase().contains("var(").then(||rv[idx].to_owned()));
                        }else{
                            sides[idx].unsupported=true;
                        }
                    }
                }else{
                    for s in &mut sides{s.unsupported=true;}
                }
            }
            "border-color"=>{
                let res_vals=crate::authored_geometry::expand_box_four_values(res);
                let raw_vals=crate::authored_geometry::expand_box_four_values(raw);
                if let Some(vals)=res_vals{
                    for (idx,tok) in vals.into_iter().enumerate(){
                        if is_valid_align_color_token(tok){
                            sides[idx].color=Some(tok.to_owned());
                            sides[idx].raw_color=raw_vals.and_then(|rv|rv[idx].to_ascii_lowercase().contains("var(").then(||rv[idx].to_owned()))
                                .or_else(||crate::authored_geometry::parse_colour_var(tok).map(|_|tok.to_owned()));
                        }else{
                            sides[idx].unsupported=true;
                        }
                    }
                }else{
                    for s in &mut sides{s.unsupported=true;}
                }
            }
            _=>{
                for (idx,side) in ["top","right","bottom","left"].into_iter().enumerate(){
                    if key==format!("border-{side}-width"){
                        if let Some(w)=crate::authored_geometry::parse_css_border_width_token(res){
                            sides[idx].width_px=Some(w);
                            sides[idx].raw_width=raw.to_ascii_lowercase().contains("var(").then(||raw.to_owned());
                        }else{
                            sides[idx].unsupported=true;
                        }
                    }else if key==format!("border-{side}-style"){
                        let lower=res.to_ascii_lowercase();
                        if crate::authored_geometry::is_css_border_style_keyword(&lower){
                            sides[idx].style=Some(lower);
                            sides[idx].raw_style=raw.to_ascii_lowercase().contains("var(").then(||raw.to_owned());
                        }else{
                            sides[idx].unsupported=true;
                        }
                    }else if key==format!("border-{side}-color"){
                        if is_valid_align_color_token(res){
                            sides[idx].color=Some(res.to_owned());
                            sides[idx].raw_color=raw.to_ascii_lowercase().contains("var(").then(||raw.to_owned())
                                .or_else(||crate::authored_geometry::parse_colour_var(res).map(|_|res.to_owned()));
                        }else{
                            sides[idx].unsupported=true;
                        }
                    }
                }
            }
        }
    }
    sides
}

fn strip_outer_calc(raw:&str)->Option<&str>{
    let trimmed=raw.trim();
    let inner=trimmed.get(5..trimmed.len().checked_sub(1)?)?;
    if !trimmed.get(..5)?.eq_ignore_ascii_case("calc(")||!trimmed.ends_with(')'){return None;}
    let mut depth=0i32;
    for ch in inner.chars(){
        match ch{
            '('=>depth+=1,
            ')'=>{
                depth-=1;
                if depth<0{return None;}
            }
            _=>{}
        }
    }
    (depth==0).then_some(inner.trim())
}

fn format_center_offset_css(width_px:f64,raw_width:Option<&str>,align:&str)->String{
    if align!="center"{
        return "0px".to_owned();
    }
    if let Some(raw_w)=raw_width{
        if let Some(inner)=strip_outer_calc(raw_w){
            format!("calc(({inner}) * -0.5)")
        }else{
            format!("calc({raw_w} * -0.5)")
        }
    }else if width_px==0.0{
        "0px".to_owned()
    }else{
        format!("{}px",-width_px/2.)
    }
}

#[derive(Clone,Copy,Default)]
struct RestBorderPriorities{
    width:Option<crate::authored_geometry::CascadePriority>,
    style:Option<crate::authored_geometry::CascadePriority>,
    color:Option<crate::authored_geometry::CascadePriority>,
}

fn rest_border_priorities(
    priorities:&std::collections::BTreeMap<String,crate::authored_geometry::CascadePriority>,
)->RestBorderPriorities{
    let best=|keys:&[&str]|keys.iter().filter_map(|k|priorities.get(*k).copied()).max();
    RestBorderPriorities{
        width:best(&["border","border-top","border-right","border-bottom","border-left","border-width","border-top-width","border-right-width","border-bottom-width","border-left-width"]),
        style:best(&["border","border-top","border-right","border-bottom","border-left","border-style","border-top-style","border-right-style","border-bottom-style","border-left-style"]),
        color:best(&["border","border-top","border-right","border-bottom","border-left","border-color","border-top-color","border-right-color","border-bottom-color","border-left-color"]),
    }
}

#[derive(Clone,Debug,Default,PartialEq)]
struct StateBorderSide{
    width:Option<(f64,Option<String>,bool)>,
    style:Option<(String,Option<String>,bool)>,
    color:Option<(String,Option<String>,bool)>,
    unsupported:bool,
}

fn strip_extra_dynamic_pseudos(selector:&str)->String{
    let mut out=selector.to_owned();
    for pseudo in [":focus-within",":visited",":target"]{
        out=out.replace(pseudo,"");
    }
    out.trim().to_owned()
}

fn parse_state_border_declarations(
    declarations:&[crate::css_ast::CssDeclaration],
    local_vars:&std::collections::BTreeMap<String,String>,
)->[StateBorderSide;4]{
    let mut sides:[StateBorderSide;4]=Default::default();
    let resolve_val=|raw:&str|->String{
        let clean=crate::css_ast::strip_css_important(raw).trim();
        if crate::authored_geometry::has_css_var_function(clean){
            crate::authored_geometry::resolve_css_vars(clean,local_vars)
        }else{
            clean.to_owned()
        }
    };
    for decl in declarations{
        let key=decl.property.as_str();
        let raw=crate::css_ast::strip_css_important(&decl.value).trim();
        let res=resolve_val(raw);
        let imp=decl.important;
        match key{
            "border"|"border-top"|"border-right"|"border-bottom"|"border-left"=>{
                let parsed=parse_align_border_shorthand(&res,raw);
                let mut side=StateBorderSide{unsupported:parsed.unsupported,..Default::default()};
                if !parsed.unsupported{
                    side.width=parsed.width_px.map(|w|(w,parsed.raw_width.clone(),imp));
                    side.style=parsed.style.clone().map(|s|(s,parsed.raw_style.clone(),imp));
                    let c=parsed.color.clone().unwrap_or_else(||"currentColor".into());
                    side.color=Some((c,parsed.raw_color.clone(),imp));
                }
                match key{
                    "border"=>sides=[side.clone(),side.clone(),side.clone(),side],
                    "border-top"=>sides[0]=side,
                    "border-right"=>sides[1]=side,
                    "border-bottom"=>sides[2]=side,
                    _=>sides[3]=side,
                }
            }
            "border-width"=>{
                let res_vals=crate::authored_geometry::expand_box_four_values(&res);
                let raw_vals=crate::authored_geometry::expand_box_four_values(raw);
                if let Some(vals)=res_vals{
                    for (idx,tok) in vals.into_iter().enumerate(){
                        if let Some(w)=crate::authored_geometry::parse_css_border_width_token(tok){
                            let rw=raw_vals.and_then(|rv|rv[idx].to_ascii_lowercase().contains("var(").then(||rv[idx].to_owned()));
                            sides[idx].width=Some((w,rw,imp));
                        }else{
                            sides[idx].unsupported=true;
                        }
                    }
                }else{
                    for s in &mut sides{s.unsupported=true;}
                }
            }
            "border-style"=>{
                let res_vals=crate::authored_geometry::expand_box_four_values(&res);
                let raw_vals=crate::authored_geometry::expand_box_four_values(raw);
                if let Some(vals)=res_vals{
                    for (idx,tok) in vals.into_iter().enumerate(){
                        let lower=tok.trim().to_ascii_lowercase();
                        if crate::authored_geometry::is_css_border_style_keyword(&lower){
                            let rs=raw_vals.and_then(|rv|rv[idx].to_ascii_lowercase().contains("var(").then(||rv[idx].to_owned()));
                            sides[idx].style=Some((lower,rs,imp));
                        }else{
                            sides[idx].unsupported=true;
                        }
                    }
                }else{
                    for s in &mut sides{s.unsupported=true;}
                }
            }
            "border-color"=>{
                let res_vals=crate::authored_geometry::expand_box_four_values(&res);
                let raw_vals=crate::authored_geometry::expand_box_four_values(raw);
                if let Some(vals)=res_vals{
                    for (idx,tok) in vals.into_iter().enumerate(){
                        if is_valid_align_color_token(tok){
                            let rc=raw_vals.and_then(|rv|rv[idx].to_ascii_lowercase().contains("var(").then(||rv[idx].to_owned()))
                                .or_else(||crate::authored_geometry::parse_colour_var(tok).map(|_|tok.to_owned()));
                            sides[idx].color=Some((tok.to_owned(),rc,imp));
                        }else{
                            sides[idx].unsupported=true;
                        }
                    }
                }else{
                    for s in &mut sides{s.unsupported=true;}
                }
            }
            _=>{
                for (idx,side) in ["top","right","bottom","left"].into_iter().enumerate(){
                    if key==format!("border-{side}-width"){
                        if let Some(w)=crate::authored_geometry::parse_css_border_width_token(&res){
                            let rw=raw.to_ascii_lowercase().contains("var(").then(||raw.to_owned());
                            sides[idx].width=Some((w,rw,imp));
                        }else{
                            sides[idx].unsupported=true;
                        }
                    }else if key==format!("border-{side}-style"){
                        let lower=res.to_ascii_lowercase();
                        if crate::authored_geometry::is_css_border_style_keyword(&lower){
                            let rs=raw.to_ascii_lowercase().contains("var(").then(||raw.to_owned());
                            sides[idx].style=Some((lower,rs,imp));
                        }else{
                            sides[idx].unsupported=true;
                        }
                    }else if key==format!("border-{side}-color"){
                        if is_valid_align_color_token(&res){
                            let rc=raw.to_ascii_lowercase().contains("var(").then(||raw.to_owned())
                                .or_else(||crate::authored_geometry::parse_colour_var(&res).map(|_|res.to_owned()));
                            sides[idx].color=Some((res.clone(),rc,imp));
                        }else{
                            sides[idx].unsupported=true;
                        }
                    }
                }
            }
        }
    }
    sides
}

fn collect_state_box_align_rules(
    base:&PageCode,
    doc:&Document,
    id:Uuid,
    target:NodeRef<'_>,
    is_child:bool,
    width:f64,
    align:&str,
    rest_prios:RestBorderPriorities,
    local_vars:&std::collections::BTreeMap<String,String>,
)->Result<Vec<String>>{
    let mut parsed_docs:Vec<crate::CssDocument>=crate::code_index::find_inline_style_blocks(&base.html)
        .into_iter().map(|(_,a,b,_)|crate::CssDocument::parse(&base.html[a..b]))
        .collect();
    parsed_docs.push(crate::CssDocument::parse(&base.css));
    let merged=crate::CssDocument::merge_ordered(&parsed_docs);
    let s_id=id.simple().to_string();
    let child_tag=if is_child{target.node_name().map(|t|t.to_string()).unwrap_or_default()}else{String::new()};
    let scope_where=if is_child{
        format!(":where([data-d=\"{id}\"] > {child_tag},[data-desegnos-id=\"{id}\"] > {child_tag})")
    }else{
        format!(":where([data-d=\"{id}\"],[data-desegnos-id=\"{id}\"])")
    };
    let mut emitted=Vec::new();
    for (order,rule) in merged.rules.iter().enumerate(){
        if !rule.media_applies(width)||rule.has_container_query(){continue;}
        if !rule.declarations.iter().any(|d|is_box_border_or_outline_prop(&d.property)){continue;}
        let matching_arms:Vec<&crate::css_ast::CssSelectorArm>=rule.selectors.iter().filter(|arm|{
            if arm.states.is_empty()&&!arm.has_non_base_pseudo{return false;}
            if arm.full_selector.contains("::"){return false;}
            let query=strip_extra_dynamic_pseudos(&arm.base_selector);
            if query.is_empty(){return false;}
            doc.try_select(&query).is_some_and(|m|m.nodes().iter().any(|n|n.id==target.id))
        }).collect();
        if matching_arms.is_empty(){continue;}
        if rule.has_scopes(){
            return Err(unsupported("This interactive border rule uses @scope, which cannot use Center or Outside alignment. Switch Align to Inside or edit stroke alignment in Code."));
        }
        let layer_name=if let Some(rank)=rule.layer_rank{
            let name=merged.layer_order.get(rank).map(String::as_str).unwrap_or("");
            if name.is_empty()||name.starts_with("__anon_"){
                return Err(unsupported("This interactive border rule uses an anonymous @layer. Use a named @layer or switch Align to Inside."));
            }
            Some(name)
        }else{None};
        // Check for independently authored interactive outline (e.g. :focus focus ring) — never overwrite!
        let mut outline_decl:Option<(crate::authored_geometry::CascadePriority,&str)>=None;
        let mut outline_style_decl:Option<(crate::authored_geometry::CascadePriority,&str)>=None;
        let mut rule_vars:Option<std::collections::BTreeMap<String,String>>=None;
        for decl in &rule.declarations{
            let clean=crate::css_ast::strip_css_important(&decl.value).trim();
            if decl.property.starts_with("--"){
                rule_vars.get_or_insert_with(||local_vars.clone()).insert(decl.property.clone(),clean.to_owned());
                continue;
            }
            let p=(decl.important,false,0i64,(0,0,0),0usize,order);
            if decl.property=="outline"{outline_decl=Some((p,clean));}
            else if decl.property=="outline-style"{outline_style_decl=Some((p,clean));}
            else if matches!(decl.property.as_str(),"border-image"|"border-image-source"){
                let lower=clean.to_ascii_lowercase();
                if !lower.is_empty()&&!matches!(lower.as_str(),"none"|"initial"|"unset"){
                    return Err(unsupported("This box uses border-image in an interactive state, which cannot use Center or Outside alignment. Edit it in Code."));
                }
            }else if decl.property=="all"{
                return Err(unsupported("This box resets all properties in an interactive state, which cannot use Center or Outside alignment. Switch Align to Inside or edit in Code."));
            }
        }
        if is_outline_active_from_decls(outline_decl,outline_style_decl){
            return Err(unsupported("This box already has an authored outline. Switch Align to Inside or edit stroke alignment in Code."));
        }
        let active_vars=rule_vars.as_ref().unwrap_or(local_vars);
        let sides=parse_state_border_declarations(&rule.declarations,active_vars);
        if sides.iter().any(|s|s.unsupported){
            return Err(unsupported("Use a fixed or CSS-variable pixel border width and standard line style across interactive states before choosing Center or Outside."));
        }
        let first=&sides[0];
        if !sides.iter().all(|s|s==first){
            return Err(unsupported("Box stroke alignment (Center/Outside) requires the same border on all four sides across interactive states. Switch Align to Inside or edit stroke alignment in Code."));
        }
        if first.width.is_none()&&first.style.is_none()&&first.color.is_none(){
            continue;
        }
        let make_prio=|important:bool,spec:(u32,u32,u32)|->crate::authored_geometry::CascadePriority{
            let layer_prio=match (important,rule.layer_rank){
                (false,None)=>i64::MAX,
                (false,Some(rank))=>rank as i64,
                (true,None)=>i64::MIN,
                (true,Some(rank))=>-(rank as i64),
            };
            (important,false,layer_prio,spec,0usize,order)
        };
        for arm in matching_arms{
            let mut decls_out=Vec::new();
            if let Some((w,ref raw_w,imp))=first.width{
                let p=make_prio(imp,arm.specificity);
                if rest_prios.width.is_none_or(|rp|p>=rp){
                    let imp_str=if imp{"!important"}else{""};
                    let w_css=raw_w.clone().unwrap_or_else(||format!("{w}px"));
                    let o_css=format_center_offset_css(w,raw_w.as_deref(),align);
                    decls_out.push(format!("--d-sa-{s_id}-w:{w_css}{imp_str};"));
                    decls_out.push(format!("--d-sa-{s_id}-o:{o_css}{imp_str};"));
                }
            }
            if let Some((ref st,ref raw_s,imp))=first.style{
                let p=make_prio(imp,arm.specificity);
                if rest_prios.style.is_none_or(|rp|p>=rp){
                    let imp_str=if imp{"!important"}else{""};
                    let s_css=raw_s.as_deref().unwrap_or(st.as_str());
                    decls_out.push(format!("--d-sa-{s_id}-s:{s_css}{imp_str};"));
                }
            }
            if let Some((ref col,ref raw_c,imp))=first.color{
                let p=make_prio(imp,arm.specificity);
                if rest_prios.color.is_none_or(|rp|p>=rp){
                    let imp_str=if imp{"!important"}else{""};
                    let c_css=raw_c.as_deref().unwrap_or(col.as_str());
                    decls_out.push(format!("--d-sa-{s_id}-c:{c_css}{imp_str};"));
                }
            }
            if decls_out.is_empty(){continue;}
            let body=decls_out.join("");
            let selector=format!(":is({}){scope_where}",arm.full_selector.trim());
            let rule_css=if let Some(layer)=layer_name{
                format!("@layer {layer}{{{selector}{{{body}}}}}")
            }else{
                format!("{selector}{{{body}}}")
            };
            emitted.push(rule_css);
        }
    }
    Ok(emitted)
}

fn set_box_stroke_align_inner(code:&PageCode,id:Uuid,width:f64,align:&str,check_lock:bool)->Result<PageCode>{
    choice(align,&["inside","center","outside"])?;
    let base=clear_box_owned(code,id)?;
    if align=="inside"{return Ok(base);}
    let doc=Document::from(base.html.as_str());
    let node=layer(&doc,id)?.ok_or_else(invalid)?;
    if check_lock{check_editable(node)?;}
    let child=wrapped_control_child(node);
    let wrapped=child.is_some();
    if has_responsive_border_or_outline_rule(&base,id,wrapped){
        return Err(unsupported("This border changes with viewport or container size. Switch Align to Inside or edit stroke alignment in Code."));
    }
    let target=if let Some(child_node)=child{
        let outer_map=crate::authored_geometry::direct_layer_declarations(&SharedPageCode::new(base.clone()),width)
            .remove(&id).unwrap_or_default();
        let outer_sides=crate::authored_geometry::resolve_border_sides_from_decls(&outer_map);
        let outer_active=outer_sides.iter().any(|s|s.is_active());
        let child_decls=node_declarations_for_props(&base,&doc,child_node,width,false,|p|p=="border"||p.starts_with("border-"));
        let child_vals:std::collections::BTreeMap<String,String>=child_decls.iter().map(|(k,(_,v))|(k.clone(),v.clone())).collect();
        let child_prios:std::collections::BTreeMap<String,crate::authored_geometry::CascadePriority>=child_decls.iter().map(|(k,(p,_))|(k.clone(),*p)).collect();
        let child_sides=crate::authored_geometry::resolve_border_sides_with_priorities(&child_vals,Some(&child_prios));
        let child_active=child_sides.iter().any(|s|s.is_active());
        if outer_active&&child_active{
            return Err(unsupported("This control has borders on both its wrapper and inner element. Edit stroke alignment in Code."));
        }
        if child_active{child_node}else{node}
    }else{
        node
    };
    let is_child=target.id!=node.id;
    let lens=crate::CascadeLens::new(&base.html,&base.css,width);
    let (decls,priorities)=lens.declarations_with_priorities(id);
    if has_authored_outline(&base,&doc,node,target,width,&decls,&priorities){
        return Err(unsupported("This box already has an authored outline. Switch Align to Inside or edit stroke alignment in Code."));
    }
    for key in ["border-image","border-image-source"]{
        if let Some(decl)=decls.get(key){
            let lower=decl.resolved_value.trim().to_ascii_lowercase();
            if !lower.is_empty()&&!matches!(lower.as_str(),"none"|"initial"|"unset"){
                return Err(unsupported("This box uses border-image, which cannot use Center or Outside alignment. Edit it in Code."));
            }
        }
    }
    let sides=resolve_align_border_sides(&decls,&priorities);
    if sides.iter().any(|s|s.unsupported){
        return Err(unsupported("Use a fixed or CSS-variable pixel border width and standard line style before choosing Center or Outside."));
    }
    if sides.iter().all(|s|!s.is_active()){return Ok(base);}
    let first=&sides[0];
    crate::validation::ensure(
        first.is_active()&&first.style_supported()&&sides.iter().all(|s|s==first),
        "Use the same stroke on all four sides before choosing Center or Outside.",
    )?;
    let (_,_,mut all_vars)=crate::authored_geometry::cascade_declarations_priorities_and_vars_for_width(&base.html,&base.css,width);
    let local_vars=all_vars.remove(&id).unwrap_or_default();
    let state_rules=collect_state_box_align_rules(
        &base,&doc,id,target,is_child,width,align,rest_border_priorities(&priorities),&local_vars,
    )?;
    let w=first.width_px.unwrap_or_default();
    let width_css=first.raw_width.clone().unwrap_or_else(||format!("{w}px"));
    let offset_css=format_center_offset_css(w,first.raw_width.as_deref(),align);
    let line_css=first.raw_style.as_deref().or(first.style.as_deref()).unwrap_or("solid");
    let paint_css=first.raw_color.as_deref().or(first.color.as_deref()).unwrap_or("currentColor");
    let prior=target.attr("style").map(|v|v.to_string()).unwrap_or_default();
    let style=if state_rules.is_empty(){
        format!("{prior}{BOX_OWNED}border-color:transparent!important;outline:{width_css} {line_css} {paint_css}!important;outline-offset:{offset_css}!important;")
    }else{
        let s_id=id.simple();
        format!("{prior}{BOX_OWNED}border-color:transparent!important;outline:var(--d-sa-{s_id}-w,{width_css}) var(--d-sa-{s_id}-s,{line_css}) var(--d-sa-{s_id}-c,{paint_css})!important;outline-offset:var(--d-sa-{s_id}-o,{offset_css})!important;")
    };
    let mut next=base.clone();
    if !is_child{
        next.html=crate::code_index::patch_layer_attributes(&base.html,id,&[(BOX_ALIGN,Some(align)),("style",Some(&style))])?;
    }else{
        next.html=patch_svg_attrs(&base.html,layer_range(&base.html,id)?,&doc,target,None,&[("style",Some(&style))])?;
        next.html=crate::code_index::patch_layer_attributes(&next.html,id,&[(BOX_ALIGN,Some(align))])?;
    }
    if !state_rules.is_empty(){
        let (start_marker,end_marker)=box_css_markers(id);
        if !next.css.is_empty()&&!next.css.ends_with('\n'){next.css.push('\n');}
        next.css.push_str(&start_marker);
        next.css.push('\n');
        for rule in state_rules{
            next.css.push_str(&rule);
            next.css.push('\n');
        }
        next.css.push_str(&end_marker);
        next.css.push('\n');
    }
    Ok(next)
}

pub(crate) fn set_box_stroke_align(code:&PageCode,id:Uuid,width:f64,align:&str)->Result<PageCode>{
    set_box_stroke_align_inner(code,id,width,align,true)
}

/// Reconciles every managed Center/Outside box stroke alignment (both base
/// inline bindings and interactive state CSS blocks) in a document layout
/// against the current canonical cascade on commit (Code Apply, AI,
/// Properties, Behavior, Duplicate, etc.). Refuses atomically if any aligned
/// box has non-uniform sides, an authored outline, responsive border rules,
/// or an incomplete/tampered alignment marker.
pub(crate) fn reconcile_box_stroke_alignments(source:&SharedPageCode,width:f64)->Result<(String,String)>{
    if !source.html.contains(BOX_ALIGN)
        && !source.html.contains(BOX_OWNED)
        && !source.css.contains(BOX_CSS_START_PREFIX)
        && !source.css.contains(BOX_CSS_END_PREFIX)
    {
        return Ok((source.html.clone(),source.css.clone()));
    }
    let clean_css=strip_all_box_align_css_blocks(&source.css)?;
    let doc=Document::from(source.html.as_str());
    let mut targets:Vec<(Uuid,String)>=Vec::new();
    for node in doc.select(&format!("[{BOX_ALIGN}]")).nodes(){
        let id=node.attr("data-d").or_else(||node.attr("data-desegnos-id"))
            .and_then(|v|Uuid::parse_str(&v).ok())
            .ok_or_else(||unsupported("A box stroke alignment attribute is on an untracked element. Remove data-d-stroke-box-align in Code."))?;
        let align=node.attr(BOX_ALIGN).map(|v|v.to_string()).unwrap_or_default();
        choice(&align,&["inside","center","outside"])?;
        targets.push((id,align));
    }
    let mut working:PageCode=(**source).clone();
    working.css=clean_css;
    for (id,align) in targets{
        working=set_box_stroke_align_inner(&working,id,width,&align,false)?;
    }
    if working.html.contains(BOX_OWNED){
        let final_doc=Document::from(working.html.as_str());
        for node in final_doc.select("[style]").nodes(){
            if node.attr("style").is_some_and(|s|s.contains(BOX_OWNED)){
                let owned_by_self=node.has_attr(BOX_ALIGN);
                let owned_by_parent=node.parent().is_some_and(|p|p.has_attr(BOX_ALIGN)&&wrapped_control_child(p).is_some_and(|c|c.id==node.id));
                if !owned_by_self&&!owned_by_parent{
                    return Err(unsupported("The managed box stroke alignment was removed incompletely. Remove the /* desegnos:stroke-align */ inline style too, or switch Align to Inside."));
                }
            }
        }
    }
    Ok((working.html,working.css))
}

fn stroke_width_for_controls(code:&SharedPageCode,id:Uuid,width:f64)->Option<f64>{
    let contexts=code.cached_vector_paint_contexts(width);
    let context=contexts.get(&id)?;
    if context.managed_align{
        return Some(document_pen_paint(code,id).ok().flatten()?.stroke_width.as_deref().and_then(number).unwrap_or(1.));
    }
    number(&context.bindings.get("stroke-width")?.resolved)
}

pub fn set_document_stroke(code:&PageCode,id:Uuid,width:f64,rect:Rect,edit:DocumentStrokeEdit<'_>)->Result<PageCode>{
    let doc=Document::from(code.html.as_str());let owner=layer(&doc,id)?.ok_or_else(invalid)?;check_editable(owner)?;
    let Some(svg)=pen_svg(owner)else{
        return match edit{DocumentStrokeEdit::Align(v)=>set_box_stroke_align(code,id,width,v),_=>Err(unsupported("Caps, joins, dashes and arrowheads are available on vector lines and paths."))};
    };
    let Some(node)=pen_path(svg)else{
        return match edit{DocumentStrokeEdit::Align(v)=>set_box_stroke_align(code,id,width,v),_=>Err(invalid())};
    };
    match edit{
        DocumentStrokeEdit::Align(v)=>{
            if v!="center"{
                let shared=SharedPageCode::new(code.clone());
                crate::validation::ensure(!document_stroke_geometry_for_width(&shared,id,width).is_some_and(|g|g.authored.contains("align")),
                    "This shape inherits SVG paint or has path-level opacity. Use explicit fully opaque path paint in Code before changing stroke alignment.")?;
            }
            set_vector_align(code,id,rect,v)
        },
        DocumentStrokeEdit::Start(v)=>set_marker(code,id,rect,"start",v),
        DocumentStrokeEdit::End(v)=>set_marker(code,id,rect,"end",v),
        DocumentStrokeEdit::Cap(v)=>{choice(v,&["butt","round","square"])?;require_presentation(code,&doc,node,&["stroke-linecap"])?;patch_path(code,id,&[("stroke-linecap",Some(v))])},
        DocumentStrokeEdit::Join(v)=>{choice(v,&["miter","round","bevel"])?;require_presentation(code,&doc,node,&["stroke-linejoin"])?;patch_path(code,id,&[("stroke-linejoin",Some(v))])},
        DocumentStrokeEdit::LineStyle(v)=>{
            choice(v,&["solid","dashed","dotted"])?;require_presentation(code,&doc,node,&["stroke-dasharray"])?;
            let shared=SharedPageCode::new(code.clone());
            let w=if v=="solid"{1.}else{stroke_width_for_controls(&shared,id,width).ok_or_else(||unsupported("Use a numeric stroke width before changing line style."))?.max(0.1)};
            let value=match v{"solid"=>"none".to_owned(),"dashed"=>format!("{} {}",w*3.,w*2.),_=>format!("0 {}",w*2.)};
            let mut next=patch_path(code,id,&[("stroke-dasharray",Some(&value)),("data-d-stroke-line-style",Some(v))])?;
            if v=="dotted"{require_presentation(code,&doc,node,&["stroke-linecap"])?;next=patch_path(&next,id,&[("stroke-linecap",Some("round"))])?;}
            Ok(next)
        }
        DocumentStrokeEdit::Dash(v)|DocumentStrokeEdit::Gap(v)=>{
            crate::validation::ensure(v.is_finite()&&(0. ..=8192.).contains(&v),"Use a dash or gap from 0 to 8192 pixels.")?;
            require_presentation(code,&doc,node,&["stroke-dasharray"])?;
            let shared=SharedPageCode::new(code.clone());
            let w=stroke_width_for_controls(&shared,id,width).ok_or_else(||unsupported("Use a numeric stroke width before changing dashes."))?.max(0.1);
            let geometry=document_stroke_geometry_for_width(&shared,id,width).ok_or_else(invalid)?;
            crate::validation::ensure(!geometry.authored_owns(&["stroke-dasharray"]),"This dash pattern is controlled by authored SVG/CSS. Edit it in Code.")?;
            let (mut dash,mut gap)=geometry.dash.zip(geometry.gap).unwrap_or((w*3.,w*2.));
            if matches!(edit,DocumentStrokeEdit::Dash(_)){dash=v;}else{gap=v;}
            crate::validation::ensure(dash+gap>0.,"Dash and gap cannot both be zero.")?;
            let value=format!("{dash} {gap}");
            patch_path(code,id,&[("stroke-dasharray",Some(&value)),("data-d-stroke-line-style",Some("dashed"))])
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn rect()->Rect{Rect{x:0.,y:0.,width:300.,height:100.}}
    #[test]
    fn svg_stroke_controls_preserve_geometry_and_owned_marker_references(){
        let id=Uuid::from_u128(44);
        let code=PageCode{html:format!("<main><div data-d='{id}' data-d-kind='path'><svg width='100%' height='100%' viewBox='0 0 1000 1000' preserveAspectRatio='none' style='overflow:visible'><path d='M0 500 L1000 500' fill='none' stroke='var(--colour-red)' stroke-width='8' vector-effect='non-scaling-stroke'/></svg></div></main>"),css:":root{--colour-red:#f00}".into(),js:String::new()};
        let mut next=code.clone();
        for edit in [DocumentStrokeEdit::Cap("square"),DocumentStrokeEdit::Join("bevel"),DocumentStrokeEdit::Dash(12.),DocumentStrokeEdit::Gap(7.),DocumentStrokeEdit::Start("arrow"),DocumentStrokeEdit::End("triangle")]{next=set_document_stroke(&next,id,900.,rect(),edit).unwrap_or_else(|e|panic!("{edit:?}: {e}"));}
        let g=document_stroke_geometry(&next,id).unwrap();assert_eq!((g.cap.as_str(),g.join.as_str(),g.dash,g.gap,g.start.as_str(),g.end.as_str()),("square","bevel",Some(12.),Some(7.),"arrow","triangle"));
        assert!(next.html.contains("context-stroke")&&next.html.contains("matrix(")&&next.html.contains("var(--colour-red)"));
        assert_eq!(document_vector_path(&code,id,DocumentVector::Pen).unwrap(),document_vector_path(&next,id,DocumentVector::Pen).unwrap());
        let updated=update_document_pen_paint(&next,id,DocumentPenPaintEdit::StrokeWidth(14.)).unwrap();assert!(updated.html.contains("stroke-width=\"14\""));
        let updated=refresh_vector_stroke_width(&updated,id).unwrap();
        let defs=|code:&PageCode|{let doc=Document::from(code.html.as_str());doc.select("defs[data-d-stroke-def]").nodes().iter().map(|n|n.html()).collect::<Vec<_>>()};
        assert_eq!(defs(&next),defs(&updated),"width-only edit cannot drop measured correction");
        let resized=refresh_vector_markers(&updated,id,Rect{width:420.,height:160.,..rect()}).unwrap();
        assert_ne!(defs(&resized),defs(&updated),"geometry change recomputes correction");
        let cleared=set_document_stroke(&updated,id,900.,rect(),DocumentStrokeEdit::Start("none")).unwrap();assert!(!cleared.html.contains("data-d-stroke-start")&&cleared.html.contains("data-d-stroke-end"));
    }
    #[test]
    fn generated_helpers_isolate_paint_and_refuse_source_selector_changes(){
        let id=Uuid::from_u128(57);
        let mut code=PageCode{html:format!("<div data-d='{id}' id='art'><svg viewBox='0 0 100 100' preserveAspectRatio='none'><path d='M0 0 L100 100' stroke='red' stroke-width='16' vector-effect='non-scaling-stroke'/></svg></div><div id='peer'></div>"),css:"#art svg *{stroke:green!important;stroke-width:22px!important;fill:none!important}".into(),js:String::new()};
        let marked=set_document_stroke(&code,id,900.,rect(),DocumentStrokeEdit::Start("circle")).unwrap();
        let marked=set_document_stroke(&marked,id,900.,rect(),DocumentStrokeEdit::End("arrow")).unwrap();
        assert_eq!(marked.css,code.css);
        assert!(marked.html.contains("all:initial!important;cx:3px!important;cy:3px!important;r:2.5px!important;fill:context-stroke!important;stroke:none!important;"));
        assert!(marked.html.contains("stroke-width:0.85px!important;stroke-linecap:round!important;"));
        assert!(marked.html.contains("transform:matrix("));
        code.css="#art svg>path:last-child{stroke:green}".into();
        assert!(set_document_stroke(&code,id,900.,rect(),DocumentStrokeEdit::End("triangle")).unwrap_err().to_string().contains("structural CSS"));
        code.css="body:has(marker) #peer{opacity:.5}".into();
        assert!(set_document_stroke(&code,id,900.,rect(),DocumentStrokeEdit::End("triangle")).is_err());
        code.css="#art svg:first-child{color:blue}".into();
        assert!(set_document_stroke(&code,id,900.,rect(),DocumentStrokeEdit::End("triangle")).is_ok());
    }
    #[test]
    fn authored_cap_join_are_identified_before_an_edit() {
        let id=Uuid::from_u128(48);
        let code=PageCode{html:format!("<div data-d='{id}' data-d-kind='path'><svg viewBox='0 0 100 100'><path d='M0 0 L100 100' stroke='red' stroke-width='8' stroke-linecap='butt' stroke-linejoin='miter'/></svg></div>"),css:"@layer author {path{stroke-linecap:square!important;stroke-linejoin:bevel!important}}".into(),js:String::new()};
        let g=document_stroke_geometry(&code,id).unwrap();
        assert!(g.authored_owns(&["stroke-linecap"])&&g.authored_owns(&["stroke-linejoin"]));
        assert!(!g.authored_owns(&["stroke-dasharray"]));
        assert!(set_document_stroke(&code,id,900.,rect(),DocumentStrokeEdit::Cap("round")).is_err());
    }
    #[test]
    fn vector_projection_resolves_arbitrary_css_paint_context_without_rewriting_token(){
        let id=Uuid::from_u128(49);
        let code=PageCode{html:format!("<div data-d='{id}' data-d-kind='path'><svg viewBox='0 0 100 100' class='local'><path d='M0 0 L100 100' fill='none' stroke='VAR(--project-stroke)' stroke-width='var(--line-width)'/></svg></div>"),
            css:":root{--project-stroke:#ed4367;--line-width:16}.local{--project-stroke:#13bf85}".into(),js:String::new()};
        let mut project=crate::Project::new("Vector paint".into(),crate::Viewport{width:900,height:600},crate::Appearance::Light).unwrap();
        let page=project.home_page_id;let size=project.pages[0].base_size_id();
        project.pages[0].sizes[0].replace_file_code(Some(code.clone().into()));
        let layer=crate::document_layer_projection(&project,page,size,id).unwrap();
        assert_eq!(layer.style.stroke.color.as_deref(),Some("#13bf85"));
        assert_eq!(layer.style.stroke.width,16.);
        let next=set_document_stroke(&code,id,900.,rect(),DocumentStrokeEdit::End("circle")).unwrap();
        assert!(next.html.contains("VAR(--project-stroke)")&&next.html.contains("var(--line-width)"));
    }
    #[test]
    fn canonical_project_pin_remains_an_editable_binding_without_materialized_css(){
        let id=Uuid::from_u128(55);let pin=Uuid::from_u128(56);
        let code=SharedPageCode::new(PageCode{html:format!("<div data-d='{id}' data-d-kind='path'><svg viewBox='0 0 100 100'><path d='M0 0 L100 100' fill='none' stroke='var(--colour-{pin})' stroke-width='16'/></svg></div>"),css:String::new(),js:String::new()});
        let geometry=document_stroke_geometry_for_width(&code,id,900.).unwrap();
        assert!(!geometry.authored_owns(&["stroke"]),"project palette bindings are runtime materialized and editable");
        let css_only=SharedPageCode::new(PageCode{html:code.html.clone(),css:format!("path{{stroke:var(--colour-{pin})!important}}"),js:String::new()});
        assert!(document_stroke_geometry_for_width(&css_only,id,900.).unwrap().authored_owns(&["stroke"]));
    }
    #[test]
    fn stylesheet_only_and_inherited_svg_paint_readback_keep_field_ownership(){
        let ids=[Uuid::from_u128(51),Uuid::from_u128(52),Uuid::from_u128(53),Uuid::from_u128(54)];
        let layer=|i:usize,attrs:&str|format!("<div id='v{i}' data-d='{}' data-d-kind='path'><svg viewBox='0 0 100 100'><path d='M0 0 L100 100' fill='none' {attrs}/></svg></div>",ids[i]);
        let code=PageCode{html:format!("{}{}{}{}",layer(0,""),layer(1,"stroke='#111111' stroke-width='2'"),layer(2,"stroke-width='9'"),layer(3,"style='stroke:#31b1e2!important' stroke-width='6'")),css:
            ":root{--ink:#ed4367}#v0 path{stroke:var(--ink);stroke-width:16px}@layer author{#v1 path{stroke:#13bf85!important;stroke-width:24px!important;stroke-dasharray:5 7!important}}#v2 svg{stroke:var(--ink);stroke-width:12px;stroke-dasharray:11 7;stroke-linecap:round}#v3 path{stroke:red;stroke-width:10px}".into(),js:String::new()};
        let mut project=crate::Project::new("Stylesheet vector".into(),crate::Viewport{width:900,height:600},crate::Appearance::Light).unwrap();
        let page=project.home_page_id;let size=project.pages[0].base_size_id();
        project.pages[0].sizes[0].replace_file_code(Some(code.clone().into()));
        let projection=|project:&crate::Project,id|crate::document_layer_projection(project,page,size,id).unwrap();
        for (i,expected,width) in [(0,"#ed4367",16.),(1,"#13bf85",24.),(2,"#ed4367",9.),(3,"#31b1e2",10.)]{
            let stroke=projection(&project,ids[i]).style.stroke;
            assert_eq!(stroke.color.as_deref(),Some(expected),"paint {i}");
            assert_eq!(stroke.width,width,"width {i}");
        }
        let shared=SharedPageCode::new(code.clone());
        let a=document_stroke_geometry_for_width(&shared,ids[0],900.).unwrap();
        assert!(a.authored_owns(&["stroke"])&&a.authored_owns(&["stroke-width"]));
        assert!(!a.authored_owns(&["stroke-linecap"]));
        let b=document_stroke_geometry_for_width(&shared,ids[1],900.).unwrap();
        assert!(b.authored_owns(&["stroke-dasharray"]));
        let c=document_stroke_geometry_for_width(&shared,ids[2],900.).unwrap();
        assert_eq!((c.cap.as_str(),c.dash,c.gap),("round",Some(11.),Some(7.)));
        assert!(!c.authored_owns(&["stroke"]));assert!(!c.authored_owns(&["stroke-width"]));
        assert!(update_document_pen_paint(&code,ids[0],DocumentPenPaintEdit::Stroke(Some("#123456"))).is_err());
        assert!(update_document_pen_paint(&code,ids[0],DocumentPenPaintEdit::StrokeWidth(25.)).is_err());
        let dash=set_document_stroke(&code,ids[2],900.,rect(),DocumentStrokeEdit::Dash(20.)).unwrap();
        assert!(dash.html.contains("stroke-dasharray=\"20 7\""));assert_eq!(dash.css,code.css);
        let dashed=set_document_stroke(&code,ids[0],900.,rect(),DocumentStrokeEdit::LineStyle("dashed")).unwrap();
        assert!(dashed.html.contains("stroke-dasharray=\"48 32\""));assert_eq!(dashed.css,code.css);
        let marker=set_document_stroke(&code,ids[0],900.,rect(),DocumentStrokeEdit::End("circle")).unwrap();
        assert_eq!(marker.css,code.css);assert!(marker.html.contains("context-stroke"));
        let mut changed=marker.clone();changed.css=changed.css.replace("#ed4367","#2060ef");
        project.pages[0].sizes[0].replace_file_code(Some(changed.into()));
        assert_eq!(projection(&project,ids[0]).style.stroke.color.as_deref(),Some("#2060ef"));
        assert_eq!(projection(&project,ids[2]).style.stroke.color.as_deref(),Some("#2060ef"));
    }
    #[test]
    fn aligned_vector_retains_original_fill_width_and_references_geometry(){
        let id=Uuid::from_u128(45);
        let code=PageCode{html:format!("<div data-d='{id}'><svg width='100%' height='100%' viewBox='0 0 1 1' preserveAspectRatio='none' style='overflow:visible'><path d='M0 0 L1 0 L1 1 L0 1 Z' fill='#37b545' stroke='#e52321' stroke-width='10' vector-effect='non-scaling-stroke'/></svg></div>"),css:String::new(),js:String::new()};
        let inside=set_document_stroke(&code,id,900.,rect(),DocumentStrokeEdit::Align("inside")).unwrap();
        assert!(inside.html.contains("clipPath")&&inside.html.contains("data-d-stroke-decoration"));
        assert_eq!(document_pen_paint(&inside,id).unwrap(),document_pen_paint(&code,id).unwrap());
        let outside=set_document_stroke(&inside,id,900.,rect(),DocumentStrokeEdit::Align("outside")).unwrap();
        assert!(outside.html.contains("maskUnits")&&!outside.html.contains("clipPath"));
        let wider=update_document_pen_paint(&outside,id,DocumentPenPaintEdit::StrokeWidth(18.)).unwrap();
        let wider=refresh_vector_stroke_width(&wider,id).unwrap();
        let painted=update_document_pen_paint(&wider,id,DocumentPenPaintEdit::Stroke(Some("#4433ff"))).unwrap();
        let g=document_pen_paint(&painted,id).unwrap().unwrap();assert_eq!(g.stroke.as_deref(),Some("#4433ff"));assert_eq!(g.stroke_width.as_deref(),Some("18"));
        let center=set_document_stroke(&painted,id,900.,rect(),DocumentStrokeEdit::Align("center")).unwrap();
        assert!(!center.html.contains("data-d-stroke-")&&!center.html.contains("desegnos-stroke-visible"));
        assert_eq!(document_pen_paint(&center,id).unwrap().unwrap(),g);
    }
    #[test]
    fn box_stroke_align_keeps_border_binding_and_layout_declarations(){
        let id=Uuid::from_u128(46);
        let code=PageCode{html:format!("<div data-d='{id}' style='color:blue'></div>"),css:format!("[data-d='{id}']{{width:120px;height:80px;border:8px solid #aa3344;border-radius:14px;box-sizing:border-box}}"),js:String::new()};
        let center=set_box_stroke_align(&code,id,900.,"center").unwrap();assert!(center.html.contains("outline-offset:-4px")&&center.html.contains("border-color:transparent"));
        let outside=set_box_stroke_align(&center,id,900.,"outside").unwrap();assert!(outside.html.contains("outline-offset:0px"));
        let restored=set_box_stroke_align(&outside,id,900.,"inside").unwrap();assert_eq!(restored.css,code.css);assert!(!restored.html.contains("desegnos:stroke-align")&&restored.html.contains("color:blue"));
    }

    #[test]
    fn des325_box_stroke_align_reconciles_on_code_apply_center_outside_double_vars_and_wrapped() {
        let id = Uuid::from_u128(0x3253_0001);
        let wrapped_id = Uuid::from_u128(0x3253_0002);
        let mut project = crate::Project::new(
            "DES-325 V3 Box Align".into(),
            crate::Viewport { width: 1280, height: 800 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page = project.home_page_id;
        let size = project.pages[0].base_size_id();
        let initial_css = format!(
            "@layer desegnos-override {{\n\
             [data-d=\"{id}\"] {{ border: calc(12 * var(--desegnos-unit, 1px)) dotted #264d83 !important; }}\n\
             }}\n\
             .cta-btn {{ border: 6px solid #264d83; }}\n"
        );
        project.pages[0].sizes[0]
            .install_document_source(
                PageCode {
                    html: format!(
                        "<main>\
                         <div data-d=\"{id}\" style=\"color:blue\"></div>\
                         <div data-d=\"{wrapped_id}\"><button class=\"cta-btn\">Go</button></div>\
                         </main>"
                    ),
                    css: initial_css,
                    js: String::new(),
                }
                .into(),
            )
            .unwrap();

        let mut session = crate::Session::new(project).unwrap();
        let code_of = |s: &crate::Session| -> PageCode {
            (**s.project().page(page).unwrap().size(size).unwrap().document_source().unwrap()).clone()
        };
        let run = |s: &mut crate::Session, cmd: crate::Command| -> Result<()> {
            let rev = s.project().revision;
            s.execute(rev, cmd)
        };

        // 1. Align Outside on rectangle -> outline matches 12px dotted #264d83 with live --desegnos-unit.
        let aligned = set_box_stroke_align(&code_of(&session), id, 1280., "outside").unwrap();
        run(&mut session, crate::Command::SetLayoutCode { page_id: page, size_id: size, code: aligned })
            .unwrap();
        let after_outside = code_of(&session);
        assert!(after_outside.html.contains("data-d-stroke-box-align=\"outside\""));
        assert!(
            after_outside
                .html
                .contains("outline:calc(12 * var(--desegnos-unit, 1px)) dotted #264d83!important;outline-offset:0px!important;"),
            "html: {}",
            after_outside.html
        );

        // 2. Code Apply: dotted -> solid reconciles managed outline atomically.
        let css_solid = after_outside.css.replace("dotted", "solid");
        let draft_solid = crate::LayoutCodeDraft {
            page_id: page,
            size_id: size,
            html: None,
            css: Some(crate::CodeDraft { expected: after_outside.css.clone(), text: css_solid }),
            js: None,
        };
        run(&mut session, crate::Command::ApplyCodeDrafts { layouts: vec![draft_solid] })
            .unwrap();
        let after_solid = code_of(&session);
        assert!(
            after_solid
                .html
                .contains("outline:calc(12 * var(--desegnos-unit, 1px)) solid #264d83!important;"),
            "Code Apply dotted->solid must reconcile managed outline: {}",
            after_solid.html
        );
        let proj_solid = crate::document_layer_projection(session.project(), page, size, id).unwrap();
        assert_eq!(proj_solid.style.stroke.style, crate::StrokeStyle::Solid);

        // 3. Code Apply: solid -> double reconciles managed outline to double (authored style).
        let css_double = after_solid.css.replace("solid #264d83", "double #264d83");
        run(&mut session, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft { expected: after_solid.css.clone(), text: css_double }),
                js: None,
            }],
        })
        .unwrap();
        let after_double = code_of(&session);
        assert!(
            after_double
                .html
                .contains("outline:calc(12 * var(--desegnos-unit, 1px)) double #264d83!important;"),
            "Code Apply solid->double must reconcile managed outline: {}",
            after_double.html
        );

        // 4. Code Apply: 12 -> 20, double -> solid, #264d83 -> #c44020.
        let css_red = after_double
            .css
            .replace("calc(12 * var(--desegnos-unit, 1px)) double #264d83", "calc(20 * var(--desegnos-unit, 1px)) solid #c44020");
        run(&mut session, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft { expected: after_double.css.clone(), text: css_red }),
                js: None,
            }],
        })
        .unwrap();
        let after_red = code_of(&session);
        assert!(
            after_red
                .html
                .contains("outline:calc(20 * var(--desegnos-unit, 1px)) solid #c44020!important;"),
            "Code Apply 20px solid #c44020 must reconcile managed outline: {}",
            after_red.html
        );
        let proj_red = crate::document_layer_projection(session.project(), page, size, id).unwrap();
        assert_eq!(proj_red.style.stroke.width, 20.0);
        assert_eq!(proj_red.style.stroke.color.as_deref(), Some("#c44020"));
        assert_eq!(proj_red.style.stroke.style, crate::StrokeStyle::Solid);

        // CanvasDocument compile / export parity check:
        let compiled = crate::CanvasDocument::for_editor_layout(session.project(), page, size).unwrap();
        assert!(compiled.html.contains("outline:calc(20 * var(--desegnos-unit, 1px)) solid #c44020!important;"));

        // 5. Undo / Redo restores both CSS and HTML outline atomically in 1 step.
        session.undo().unwrap();
        let undone = code_of(&session);
        assert!(undone.html.contains("outline:calc(12 * var(--desegnos-unit, 1px)) double #264d83!important;"));
        session.redo().unwrap();
        let redone = code_of(&session);
        assert!(redone.html.contains("outline:calc(20 * var(--desegnos-unit, 1px)) solid #c44020!important;"));

        // 6. Switch Outside -> Center preserves live --desegnos-unit offset expression.
        let centered = set_box_stroke_align(&redone, id, 1280., "center").unwrap();
        run(&mut session, crate::Command::SetLayoutCode { page_id: page, size_id: size, code: centered })
            .unwrap();
        let after_center = code_of(&session);
        assert!(
            after_center
                .html
                .contains("outline-offset:calc((20 * var(--desegnos-unit, 1px)) * -0.5)!important;"),
            "Center offset must stay bound to --desegnos-unit: {}",
            after_center.html
        );

        // 7. CSS variables + shorthand overriding lower-priority longhand!
        let css_vars = format!(
            ":root {{ --bw: 10px; --brand: #112233; }}\n\
             [data-d=\"{id}\"] {{ border-style: dotted; }}\n\
             @layer desegnos-override {{\n\
             [data-d=\"{id}\"] {{ border: var(--bw) dashed var(--brand) !important; }}\n\
             }}\n\
             .cta-btn {{ border: 6px solid #264d83; }}\n"
        );
        run(&mut session, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft { expected: after_center.css.clone(), text: css_vars }),
                js: None,
            }],
        })
        .unwrap();
        let after_vars = code_of(&session);
        assert!(
            after_vars
                .html
                .contains("outline:var(--bw) dashed var(--brand)!important;outline-offset:calc(var(--bw) * -0.5)!important;"),
            "CSS vars & shorthand priority must reconcile live: {}",
            after_vars.html
        );
        let proj_vars = crate::document_layer_projection(session.project(), page, size, id).unwrap();
        assert_eq!(proj_vars.style.stroke.style, crate::StrokeStyle::Dashed);
        assert_eq!(proj_vars.style.stroke.width, 10.0);
        assert_eq!(proj_vars.style.stroke.color.as_deref(), Some("#112233"));

        // 8. Removing border in CSS cleanly removes data-d-stroke-box-align and managed outline.
        let css_removed = ".cta-btn { border: 6px solid #264d83; }\n".to_owned();
        run(&mut session, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft { expected: after_vars.css.clone(), text: css_removed }),
                js: None,
            }],
        })
        .unwrap();
        let after_removed = code_of(&session);
        assert!(!after_removed.html.contains("data-d-stroke-box-align"));
        assert!(!after_removed.html.contains("desegnos:stroke-align"));

        // 9. Wrapped control (<div data-d><button>) puts managed outline on inner <button> and reconciles on Code Apply.
        let wrapped_outside = set_box_stroke_align(&after_removed, wrapped_id, 1280., "outside").unwrap();
        run(&mut session, crate::Command::SetLayoutCode { page_id: page, size_id: size, code: wrapped_outside })
            .unwrap();
        let w1 = code_of(&session);
        assert!(w1.html.contains(&format!("data-d=\"{wrapped_id}\" data-d-stroke-box-align=\"outside\"")));
        assert!(
            w1.html.contains("<button class=\"cta-btn\" style=\";/* desegnos:stroke-align */border-color:transparent!important;outline:6px solid #264d83!important;outline-offset:0px!important;\">"),
            "Wrapped button must receive managed outline on inner child: {}",
            w1.html
        );
        let w_css_dashed = ".cta-btn { border: 10px dashed #cc3344; }\n".to_owned();
        run(&mut session, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft { expected: w1.css.clone(), text: w_css_dashed }),
                js: None,
            }],
        })
        .unwrap();
        let w2 = code_of(&session);
        assert!(
            w2.html.contains("outline:10px dashed #cc3344!important;outline-offset:0px!important;"),
            "Wrapped button outline must reconcile on Code Apply: {}",
            w2.html
        );
        let w_inside = set_box_stroke_align(&w2, wrapped_id, 1280., "inside").unwrap();
        assert!(!w_inside.html.contains("data-d-stroke-box-align") && !w_inside.html.contains("desegnos:stroke-align"));
    }

    #[test]
    fn des325_box_stroke_align_refuses_nonuniform_authored_outline_responsive_and_tampered() {
        let id = Uuid::from_u128(0x3253_0010);
        let locked_id = Uuid::from_u128(0x3253_0011);
        let peer_id = Uuid::from_u128(0x3253_0012);
        let mut project = crate::Project::new(
            "DES-325 V3 Refusals".into(),
            crate::Viewport { width: 1280, height: 800 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page = project.home_page_id;
        let size = project.pages[0].base_size_id();
        let base_code = PageCode {
            html: format!(
                "<main>\
                 <div data-d=\"{id}\"></div>\
                 <div data-d=\"{locked_id}\" data-d-locked=\"true\"></div>\
                 <div data-d=\"{peer_id}\"></div>\
                 </main>"
            ),
            css: format!(
                "[data-d=\"{id}\"] {{ border: 8px solid #264d83; }}\n\
                 [data-d=\"{locked_id}\"] {{ border: 4px solid #445566; }}\n\
                 [data-d=\"{peer_id}\"] {{ background: #eeeeee; }}\n"
            ),
            js: String::new(),
        };
        // Align both id and locked_id (locked_id before locking via inner setup).
        let aligned = set_box_stroke_align(&base_code, id, 1280., "outside").unwrap();
        let aligned = set_box_stroke_align_inner(&aligned, locked_id, 1280., "outside", false).unwrap();
        project.pages[0].sizes[0].install_document_source(aligned.into()).unwrap();
        let mut session = crate::Session::new(project).unwrap();
        let rev_before = session.project().revision;
        let code_before = (**session.project().page(page).unwrap().size(size).unwrap().document_source().unwrap()).clone();

        // 1. Non-uniform per-side border edit on Outside box -> atomic refusal.
        let err = session.execute(rev_before, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft {
                    expected: code_before.css.clone(),
                    text: format!(
                        "[data-d=\"{id}\"] {{ border: 8px solid #264d83; border-bottom-style: dashed; }}\n\
                         [data-d=\"{locked_id}\"] {{ border: 4px solid #445566; }}\n\
                         [data-d=\"{peer_id}\"] {{ background: #eeeeee; }}\n"
                    ),
                }),
                js: None,
            }],
        });
        assert!(err.is_err(), "Non-uniform border on Outside box must be refused");
        assert_eq!(session.project().revision, rev_before);

        // 2. Independently authored outline added in CSS -> atomic refusal (never overwrites).
        let err = session.execute(rev_before, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft {
                    expected: code_before.css.clone(),
                    text: format!(
                        "[data-d=\"{id}\"] {{ border: 8px solid #264d83; outline: 3px solid #00aa44; }}\n\
                         [data-d=\"{locked_id}\"] {{ border: 4px solid #445566; }}\n\
                         [data-d=\"{peer_id}\"] {{ background: #eeeeee; }}\n"
                    ),
                }),
                js: None,
            }],
        });
        assert!(err.unwrap_err().to_string().contains("authored outline"));
        assert_eq!(session.project().revision, rev_before);

        // 3. Responsive @media border rule on Outside box -> atomic refusal.
        let err = session.execute(rev_before, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft {
                    expected: code_before.css.clone(),
                    text: format!(
                        "[data-d=\"{id}\"] {{ border: 8px solid #264d83; }}\n\
                         @media (max-width: 600px) {{ [data-d=\"{id}\"] {{ border: 4px dashed #c44020; }} }}\n\
                         [data-d=\"{locked_id}\"] {{ border: 4px solid #445566; }}\n\
                         [data-d=\"{peer_id}\"] {{ background: #eeeeee; }}\n"
                    ),
                }),
                js: None,
            }],
        });
        assert!(err.unwrap_err().to_string().contains("viewport or container size"));
        assert_eq!(session.project().revision, rev_before);

        // 4. Tampered inline style after /* desegnos:stroke-align */ or orphaned marker -> atomic refusal.
        let tampered_html = code_before.html.replace(
            "outline-offset:0px!important;",
            "outline-offset:0px!important;background:red;",
        );
        let err = session.execute(rev_before, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: Some(crate::CodeDraft { expected: code_before.html.clone(), text: tampered_html }),
                css: None,
                js: None,
            }],
        });
        assert!(err.is_err(), "Tampered managed inline style must be refused");
        assert_eq!(session.project().revision, rev_before);

        let orphaned_html = code_before.html.replacen(" data-d-stroke-box-align=\"outside\"", "", 1);
        let err = session.execute(rev_before, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: Some(crate::CodeDraft { expected: code_before.html.clone(), text: orphaned_html }),
                css: None,
                js: None,
            }],
        });
        assert!(err.unwrap_err().to_string().contains("removed incompletely"));
        assert_eq!(session.project().revision, rev_before);

        // 5. Locked aligned sibling does NOT block editing an unrelated unlocked peer layer!
        session
            .execute(rev_before, crate::Command::ApplyCodeDrafts {
                layouts: vec![crate::LayoutCodeDraft {
                    page_id: page,
                    size_id: size,
                    html: None,
                    css: Some(crate::CodeDraft {
                        expected: code_before.css.clone(),
                        text: code_before.css.replace("#eeeeee", "#dddddd"),
                    }),
                    js: None,
                }],
            })
            .expect("Editing unrelated unlocked peer must succeed even when a locked sibling has Outside alignment");
        assert!(session.project().revision > rev_before);
    }

    #[test]
    fn des325_v4_interactive_states_reconcile_hover_active_focus_combined_center_wrapped_and_refusals() {
        let card_id = Uuid::from_u128(0x3254_0001);
        let sibling_id = Uuid::from_u128(0x3254_0002);
        let wrapped_id = Uuid::from_u128(0x3254_0003);
        let card_s = card_id.simple().to_string();
        let wrapped_s = wrapped_id.simple().to_string();

        let mut project = crate::Project::new(
            "DES-325 V4 States".into(),
            crate::Viewport { width: 1280, height: 800 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page = project.home_page_id;
        let size = project.pages[0].base_size_id();
        project.pages[0].sizes[0]
            .install_document_source(
                PageCode {
                    html: format!(
                        "<main>\
                         <div data-d=\"{card_id}\" class=\"control\"></div>\
                         <div data-d=\"{sibling_id}\" class=\"control\"></div>\
                         <div data-d=\"{wrapped_id}\" class=\"wrap\"><button class=\"cta\">Go</button></div>\
                         </main>"
                    ),
                    css: ".control { border: 12px dotted #264d83; }\n\
                          .cta { border: 6px solid #264d83; }\n"
                        .into(),
                    js: String::new(),
                }
                .into(),
            )
            .unwrap();

        let mut session = crate::Session::new(project).unwrap();
        let code_of = |s: &crate::Session| -> PageCode {
            (**s.project().page(page).unwrap().size(size).unwrap().document_source().unwrap()).clone()
        };
        let run = |s: &mut crate::Session, cmd: crate::Command| -> Result<()> {
            let rev = s.project().revision;
            s.execute(rev, cmd)
        };

        // 1. Align card_id Outside (sibling_id stays Inside).
        let aligned = set_box_stroke_align(&code_of(&session), card_id, 1280., "outside").unwrap();
        run(&mut session, crate::Command::SetLayoutCode { page_id: page, size_id: size, code: aligned }).unwrap();
        let after_outside = code_of(&session);
        assert!(!after_outside.css.contains(BOX_CSS_START_PREFIX));

        // 2. Codex V3 exact repro: append `.control:hover { border-color: #c44020; background-color: #f2cbe4; }`
        let css_hover = format!(
            "{}\n.control:hover {{ border-color: #c44020; background-color: #f2cbe4; }}\n",
            after_outside.css
        );
        run(&mut session, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft { expected: after_outside.css.clone(), text: css_hover }),
                js: None,
            }],
        })
        .unwrap();
        let after_hover = code_of(&session);
        assert!(
            after_hover.html.contains(&format!(
                "outline:var(--d-sa-{card_s}-w,12px) var(--d-sa-{card_s}-s,dotted) var(--d-sa-{card_s}-c,#264d83)!important;outline-offset:var(--d-sa-{card_s}-o,0px)!important;"
            )),
            "html: {}",
            after_hover.html
        );
        assert!(
            after_hover.css.contains(&format!(
                ":is(.control:hover):where([data-d=\"{card_id}\"],[data-desegnos-id=\"{card_id}\"]){{--d-sa-{card_s}-c:#c44020;}}"
            )),
            "css: {}",
            after_hover.css
        );
        assert!(!after_hover.css.contains(&sibling_id.to_string()), "Unaligned sibling must not receive managed state rule");

        // Verify document_box_stroke_base lets CascadeLens see Hover border-color (for Behavior panel!).
        let shared_hover = SharedPageCode::new(after_hover.clone());
        let base_hover = document_box_stroke_base(&shared_hover, card_id).unwrap();
        let hover_decls = crate::CascadeLens::from_shared(&base_hover, 1280.)
            .declarations(card_id, crate::CascadeState::Hover);
        assert_eq!(hover_decls.get("border-color").map(|d| d.resolved_value.as_str()), Some("#c44020"));
        assert_eq!(hover_decls.get("background-color").map(|d| d.resolved_value.as_str()), Some("#f2cbe4"));

        // 3. Switch to Center + add :active (width+style+color) and combined :hover:focus-visible + state-scoped var!
        let centered = set_box_stroke_align(&after_hover, card_id, 1280., "center").unwrap();
        run(&mut session, crate::Command::SetLayoutCode { page_id: page, size_id: size, code: centered }).unwrap();
        let after_center = code_of(&session);
        assert!(after_center.html.contains(&format!("outline-offset:var(--d-sa-{card_s}-o,-6px)!important;")));

        let css_multi_state = format!(
            "{}\n\
             .control:active {{ border: 20px solid #112233; }}\n\
             .control:hover:focus-visible {{ --hv-ink: #009966; border-color: var(--hv-ink); border-style: dashed; }}\n",
            after_center.css
        );
        run(&mut session, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft { expected: after_center.css.clone(), text: css_multi_state }),
                js: None,
            }],
        })
        .unwrap();
        let after_multi = code_of(&session);
        assert!(
            after_multi.css.contains(&format!(
                ":is(.control:active):where([data-d=\"{card_id}\"],[data-desegnos-id=\"{card_id}\"]){{--d-sa-{card_s}-w:20px;--d-sa-{card_s}-o:-10px;--d-sa-{card_s}-s:solid;--d-sa-{card_s}-c:#112233;}}"
            )),
            "Center :active must sync width, -width/2 offset, style, and color: {}",
            after_multi.css
        );
        assert!(
            after_multi.css.contains(&format!(
                ":is(.control:hover:focus-visible):where([data-d=\"{card_id}\"],[data-desegnos-id=\"{card_id}\"]){{--d-sa-{card_s}-s:dashed;--d-sa-{card_s}-c:var(--hv-ink);}}"
            )),
            "Combined state + state-scoped var must bind cleanly: {}",
            after_multi.css
        );

        // Standalone CanvasDocument compile includes the state-aware managed CSS block!
        let compiled = crate::CanvasDocument::for_editor_layout(session.project(), page, size).unwrap();
        assert!(compiled.css.contains(&format!("--d-sa-{card_s}-o:-10px;")));

        // 4. Undo / Redo restores both HTML and state CSS atomically in 1 step.
        session.undo().unwrap();
        assert!(!code_of(&session).css.contains(".control:active"));
        session.redo().unwrap();
        assert!(code_of(&session).css.contains(&format!("--d-sa-{card_s}-o:-10px;")));

        // 5. Refusals: direct :focus authored outline, non-uniform :hover border, malformed managed CSS block.
        let rev_before = session.project().revision;
        let cur = code_of(&session);
        let err_outline = run(&mut session, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft {
                    expected: cur.css.clone(),
                    text: format!("{}\n.control:focus {{ outline: 4px solid #0055ff; }}\n", cur.css),
                }),
                js: None,
            }],
        });
        assert!(err_outline.unwrap_err().to_string().contains("authored outline"));
        assert_eq!(session.project().revision, rev_before);

        let err_nonuniform = run(&mut session, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft {
                    expected: cur.css.clone(),
                    text: format!("{}\n.control:hover {{ border-bottom-color: #ff0000; }}\n", cur.css),
                }),
                js: None,
            }],
        });
        assert!(err_nonuniform.unwrap_err().to_string().contains("four sides"));
        assert_eq!(session.project().revision, rev_before);

        let broken_marker = cur.css.replace(BOX_CSS_END_PREFIX, "/* broken:");
        let err_marker = run(&mut session, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft { expected: cur.css.clone(), text: broken_marker }),
                js: None,
            }],
        });
        assert!(err_marker.unwrap_err().to_string().contains("edited incompletely"));
        assert_eq!(session.project().revision, rev_before);

        // 6. Wrapped button with pre-existing :hover border -> Align Outside binds on inner <button> cleanly;
        //    and adding .wrap button:focus { outline: 4px solid #0055ff; } is explicitly refused!
        let cur = code_of(&session);
        let with_btn_hover = format!("{}\n.cta:hover {{ border-color: #c44020; border-width: 10px; }}\n", cur.css);
        run(&mut session, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft { expected: cur.css.clone(), text: with_btn_hover }),
                js: None,
            }],
        })
        .unwrap();
        let w_aligned = set_box_stroke_align(&code_of(&session), wrapped_id, 1280., "outside").unwrap();
        run(&mut session, crate::Command::SetLayoutCode { page_id: page, size_id: size, code: w_aligned }).unwrap();
        let w_cur = code_of(&session);
        assert!(
            w_cur.css.contains(&format!(
                ":is(.cta:hover):where([data-d=\"{wrapped_id}\"] > button,[data-desegnos-id=\"{wrapped_id}\"] > button){{--d-sa-{wrapped_s}-w:10px;--d-sa-{wrapped_s}-o:0px;--d-sa-{wrapped_s}-c:#c44020;}}"
            )),
            "Wrapped button state rule must target inner button child: {}",
            w_cur.css
        );
        let err_wrap_focus = run(&mut session, crate::Command::ApplyCodeDrafts {
            layouts: vec![crate::LayoutCodeDraft {
                page_id: page,
                size_id: size,
                html: None,
                css: Some(crate::CodeDraft {
                    expected: w_cur.css.clone(),
                    text: format!("{}\n.wrap button:focus {{ outline: 4px solid #0055ff; outline-offset: 14px; }}\n", w_cur.css),
                }),
                js: None,
            }],
        });
        assert!(err_wrap_focus.unwrap_err().to_string().contains("authored outline"));

        // 7. Switching card_id Align -> Inside cleanly removes card_id's HTML & CSS markers while keeping wrapped_id intact.
        let card_inside = set_box_stroke_align(&code_of(&session), card_id, 1280., "inside").unwrap();
        run(&mut session, crate::Command::SetLayoutCode { page_id: page, size_id: size, code: card_inside }).unwrap();
        let final_code = code_of(&session);
        assert!(!final_code.css.contains(&format!("{BOX_CSS_START_PREFIX}{card_id} */")));
        assert!(final_code.css.contains(&format!("{BOX_CSS_START_PREFIX}{wrapped_id} */")));
    }
}
