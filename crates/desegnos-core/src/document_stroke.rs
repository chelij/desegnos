//! Canonical SVG stroke controls. The source path remains the sole geometry;
//! aligned paint is a reference to that same path, never a second editable path.
use super::*;
use crate::SharedPageCode;

const BOX_ALIGN:&str="data-d-stroke-box-align";
const BOX_OWNED:&str=";/* desegnos:stroke-align */";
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

fn clear_box_owned(code:&PageCode,id:Uuid)->Result<PageCode>{
    let doc=Document::from(code.html.as_str());let node=layer(&doc,id)?.ok_or_else(invalid)?;
    if !node.has_attr(BOX_ALIGN){return Ok(code.clone());}
    let style=node.attr("style").map(|v|v.to_string()).unwrap_or_default();
    let base=style.split_once(BOX_OWNED).map(|(v,_)|v).ok_or_else(||unsupported("The box stroke alignment was changed in Code."))?;
    let mut next=code.clone();next.html=crate::code_index::patch_layer_attributes(&code.html,id,&[(BOX_ALIGN,None),("style",(!base.is_empty()).then_some(base))])?;Ok(next)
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
pub(crate) fn set_box_stroke_align(code:&PageCode,id:Uuid,width:f64,align:&str)->Result<PageCode>{
    choice(align,&["inside","center","outside"])?;
    let base=clear_box_owned(code,id)?;
    if align=="inside"{return Ok(base);}
    let doc=Document::from(base.html.as_str());let node=layer(&doc,id)?.ok_or_else(invalid)?;check_editable(node)?;
    let lens=crate::CascadeLens::new(&base.html,&base.css,width);
    let read=|key:&str|lens.get(id,crate::CascadeState::Default,key);
    crate::validation::ensure(read("outline-style").is_none_or(|d|d.resolved_value=="none")&&read("outline").is_none_or(|d|d.resolved_value=="none"),"This box already has an authored outline. Edit stroke alignment in Code.")?;
    let mut sides=Vec::new();
    let parse_border=|raw:&str|{
        let tokens=crate::authored_geometry::split_css_tokens(raw);
        let w=tokens.iter().find_map(|v|number(v)).unwrap_or_default();
        let line=tokens.iter().find(|&&v|matches!(v,"solid"|"dashed"|"dotted"|"none"|"hidden"|"double"|"ridge"|"groove"|"inset"|"outset")).copied().unwrap_or("none").to_owned();
        let paint=tokens.iter().find(|&&v|number(v).is_none()&&v!=line&& !matches!(v,"thin"|"medium"|"thick")).copied().unwrap_or("transparent").to_owned();
        (w,line,paint)
    };
    let shorthand=read("border");
    for side in ["top","right","bottom","left"]{
        let one=read(&format!("border-{side}")).or_else(||shorthand.clone());
        let (w,line,paint)=one.as_ref().map(|d|parse_border(&d.resolved_value)).unwrap_or((0.,"none".into(),"transparent".into()));
        let w=read(&format!("border-{side}-width")).or_else(||read("border-width")).and_then(|d|number(&d.resolved_value)).unwrap_or(w);
        let line=read(&format!("border-{side}-style")).or_else(||read("border-style")).map(|d|d.resolved_value).unwrap_or(line);
        let raw_paint=one.as_ref().map(|d|parse_border(&d.raw_value).2).filter(|v|v.starts_with("var("));
        let colour=read(&format!("border-{side}-color")).or_else(||read("border-color")).map(|d|{
            if d.raw_value.trim().starts_with("var("){d.raw_value}else{raw_paint.clone().unwrap_or(d.resolved_value)}
        }).or(raw_paint).unwrap_or(paint);
        sides.push((w,line,colour));
    }
    if sides.iter().all(|(w,s,_)|*w==0.||s=="none"){return Ok(base);}
    let (w,line,paint)=&sides[0];
    crate::validation::ensure(*w>0.&&matches!(line.as_str(),"solid"|"dotted"|"dashed")&&sides.iter().all(|s|s==&sides[0]),
        "Use the same stroke on all four sides before choosing Center or Outside.")?;
    let offset=if align=="center"{-*w/2.}else{0.};
    let prior=node.attr("style").map(|v|v.to_string()).unwrap_or_default();
    let style=format!("{prior}{BOX_OWNED}border-color:transparent!important;outline:{w}px {line} {paint}!important;outline-offset:{offset}px!important;");
    let mut next=base.clone();next.html=crate::code_index::patch_layer_attributes(&base.html,id,&[(BOX_ALIGN,Some(align)),("style",Some(&style))])?;Ok(next)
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
}
