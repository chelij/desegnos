//! Boolean operations on the actual canonical SVG contours, using cubic
//! intersections rather than a raster mask or a second stored shape model.
use super::*;
use flo_curves::{Coord2, bezier::path::{BezierPath,SimpleBezierPath,path_add,path_sub,path_intersect,path_full_intersect},geo::Bounds};
use std::collections::{BTreeMap,BTreeSet};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum BooleanCombine {Union,Subtract,Intersect,Exclude}
impl BooleanCombine {
    pub fn label(self)->&'static str{ match self{Self::Union=>"Union",Self::Subtract=>"Subtract",Self::Intersect=>"Intersect",Self::Exclude=>"Exclude"} }
}
#[derive(Clone,Copy,Debug)]
pub struct BooleanOperand {pub id:Uuid,pub local_size:[f64;2],pub matrix:[f64;6]}
#[derive(Clone,Debug)]
pub struct BooleanPaint {pub fill:String,pub stroke:Option<String>,pub stroke_width:f64,pub opacity:f64,pub z_index:i32}

fn failure(reason:&str)->Error{Error(reason.into())}
pub(super) fn parse_contours(d:&str,units:Units)->Result<Vec<VectorPath>>{
    let d=d.trim();
    if !d.starts_with('M'){return Err(invalid())}
    let offsets=d.match_indices('M').map(|(i,_)|i).chain(std::iter::once(d.len())).collect::<Vec<_>>();
    let paths=offsets.windows(2).map(|r|parse_d(d[r[0]..r[1]].trim(),units)).collect::<Result<Vec<_>>>()?;
    if paths.len()>64||paths.iter().map(|p|p.nodes.len()).sum::<usize>()>2048{return Err(failure("The vector has too many contours or points."))}
    Ok(paths)
}
pub fn document_compound_paths(code:&PageCode,id:Uuid)->Result<Option<Vec<VectorPath>>>{
    let doc=Document::from(code.html.as_str());
    let Some(owner)=layer(&doc,id)? else{return Ok(None)};
    if !owner.has_attr("data-d-compound"){return Ok(None)}
    let svg=pen_svg(owner).ok_or_else(invalid)?;
    let node=pen_path(svg).ok_or_else(invalid)?;
    Ok(Some(parse_contours(&node.attr("d").ok_or_else(invalid)?,Units::from_viewbox(svg)?)?))
}
fn cubic(path:&VectorPath,map:impl Fn([f64;2])->[f64;2])->SimpleBezierPath{
    let coord=|p|{let [x,y]=map(p);Coord2(x,y)};
    let mut edges=Vec::with_capacity(path.nodes.len());
    for i in 0..path.nodes.len(){
        let a=&path.nodes[i];let b=&path.nodes[(i+1)%path.nodes.len()];
        let ap=[a.x,a.y];let bp=[b.x,b.y];
        let affine=|t:f64|[ap[0]+(bp[0]-ap[0])*t,ap[1]+(bp[1]-ap[1])*t];
        let (h1,h2)=if a.out_handle.is_none()&&b.in_handle.is_none(){(affine(1./3.),affine(2./3.))}
            else{(a.out_handle.unwrap_or(ap),b.in_handle.unwrap_or(bp))};
        edges.push((coord(h1),coord(h2),coord(bp)));
    }
    (coord([path.nodes[0].x,path.nodes[0].y]),edges)
}
fn normalize_curves(curves:&[SimpleBezierPath])->Result<(Rect,Vec<VectorPath>)>{
    if curves.is_empty(){return Err(failure("The shapes have no area after combining. Nothing changed."))}
    let mut lo=[f64::INFINITY;2];let mut hi=[f64::NEG_INFINITY;2];
    for curve in curves{
        let Bounds(Coord2(x,y),Coord2(r,b))=curve.bounding_box::<Bounds<Coord2>>();
        lo[0]=lo[0].min(x);lo[1]=lo[1].min(y);hi[0]=hi[0].max(r);hi[1]=hi[1].max(b);
    }
    let rect=Rect{x:lo[0],y:lo[1],width:hi[0]-lo[0],height:hi[1]-lo[1]};
    crate::elements::validate_element_rect(&rect)?;
    if rect.width<0.001||rect.height<0.001{return Err(failure("The result has no measurable area."))}
    let norm=|Coord2(x,y)|[(x-rect.x)/rect.width,(y-rect.y)/rect.height];
    let mut paths=Vec::new();
    for (start,edges) in curves{
        if edges.len()<2{continue}
        let [x,y]=norm(*start);
        let mut nodes=vec![PathNode::corner(x,y)];
        let mut previous=*start;
        for (i,(h1,h2,end)) in edges.iter().enumerate(){
            let [ax,ay]=norm(previous);let [bx,by]=norm(*end);
            let h1=norm(*h1);let h2=norm(*h2);
            let dx=bx-ax;let dy=by-ay;
            let line=(dx*(h1[1]-ay)-dy*(h1[0]-ax)).abs()<1e-6
                &&(dx*(h2[1]-ay)-dy*(h2[0]-ax)).abs()<1e-6
                &&[h1,h2].iter().all(|h|h[0]>=ax.min(bx)-1e-6&&h[0]<=ax.max(bx)+1e-6&&h[1]>=ay.min(by)-1e-6&&h[1]<=ay.max(by)+1e-6);
            if !line{nodes.last_mut().unwrap().out_handle=Some(h1);}
            if i+1==edges.len()&&(bx-x).abs()+(by-y).abs()<0.00001{
                if !line{nodes[0].in_handle=Some(h2);}
            }else{
                nodes.push(PathNode{x:bx,y:by,in_handle:(!line).then_some(h2),out_handle:None});
            }
            previous=*end;
        }
        let path=VectorPath{nodes,closed:true};path.validate()?;paths.push(path);
    }
    if paths.is_empty()||paths.len()>64||paths.iter().map(|p|p.nodes.len()).sum::<usize>()>2048{return Err(failure("The result is empty or has too many vector points."))}
    Ok((rect,paths))
}
/// Normalize all contours together; the inputs are in a common local pixel plane.
pub fn normalize_compound_paths(paths:&[VectorPath])->Result<(Rect,Vec<VectorPath>)>{
    if paths.iter().any(|p|!p.closed||p.nodes.len()<2){return Err(invalid())}
    normalize_curves(&paths.iter().map(|p|cubic(p,|p|p)).collect::<Vec<_>>())
}
fn calculate(mut curves:Vec<Vec<SimpleBezierPath>>,op:BooleanCombine)->Result<(Rect,Vec<VectorPath>)>{
    let mut result=curves.remove(0);
    for next in curves{
        let accuracy=0.001;
        if result.is_empty(){match op{BooleanCombine::Union|BooleanCombine::Exclude=>result=next,_=>break};continue}
        result=match op{
            BooleanCombine::Union=>path_add::<SimpleBezierPath>(&result,&next,accuracy),
            BooleanCombine::Subtract=>path_sub::<SimpleBezierPath>(&result,&next,accuracy),
            BooleanCombine::Intersect=>path_intersect::<SimpleBezierPath>(&result,&next,accuracy),
            BooleanCombine::Exclude=>path_full_intersect::<SimpleBezierPath>(&result,&next,accuracy).exterior_paths.into_iter().flatten().collect(),
        };
    }
    normalize_curves(&result)
}
// Assign a stable address to each surviving element in the DOM with the
// operands/result omitted. A positional path in the unfiltered tree is not
// identity: removing an earlier sibling shifts every later node's address.
fn excluded_root(node:NodeRef<'_>,excluded:&BTreeSet<Uuid>)->bool{
    ["data-d","data-desegnos-id"].iter().any(|key|node.attr(key).and_then(|v|Uuid::parse_str(&v).ok()).is_some_and(|id|excluded.contains(&id)))
}
fn surviving_address(mut node:NodeRef<'_>,excluded:&BTreeSet<Uuid>)->Option<Vec<usize>>{
    if excluded_root(node,excluded)||node.ancestors_it(None).any(|n|excluded_root(n,excluded)){return None}
    let mut address=Vec::new();
    while let Some(parent)=node.parent(){
        let pos=parent.children().into_iter().filter(|n|n.is_element()&&!excluded_root(*n,excluded)).position(|n|n.id==node.id)?;
        address.push(pos);node=parent;
    }
    address.reverse();Some(address)
}
fn selector_query(base:&str)->&str{
    // A generated pseudo has no DOM NodeRef of its own; its host is the
    // surviving address whose paint changes when a pseudo rule starts/stops matching.
    base.split("::").next().unwrap_or(base).trim()
}
fn selector_addresses(doc:&Document,rule:&crate::css_ast::CssRuleEntry,query:&str,excluded:&BTreeSet<Uuid>)->Option<BTreeSet<Vec<usize>>>{
    crate::authored_geometry::document_rule_matches(doc,rule,query).map(|m|m.into_iter().filter_map(|n|surviving_address(n,excluded)).collect())
}
fn structural_selector(query:&str)->bool{
    let lower=query.to_ascii_lowercase();
    [":has(",":nth-",":first-",":last-",":only-",":empty","+","~"].iter().any(|part|lower.contains(part))
}
/// Check both the structural match changes and the actual post-cleanup
/// stylesheet match sets. Comparing only the HTML cannot detect a sibling
/// being restyled by #removed ~ #peer or a deleted shared selector arm.
fn verify_surviving_selectors(before:&crate::SharedPageCode,after:&PageCode,removed:&BTreeSet<Uuid>,result_id:Uuid)->Result<()>{
    let first=Document::from(before.html.as_str());let second=Document::from(after.html.as_str());
    let added=BTreeSet::from([result_id]);
    let after_shared=crate::SharedPageCode::from(after.clone());
    let first_ast=before.combined_css_ast();let second_ast=after_shared.combined_css_ast();
    let error=|selector:&str|failure(&format!("Edit structural CSS '{selector}' in Code: unrelated artwork would change."));
    // Test original structural selectors even if cleanup removed the rule.
    // Test the actual matching host, including inactive responsive/state rules,
    // rather than rejecting just because a structural selector exists.
    for rule in first_ast.rules.iter().chain(second_ast.rules.iter()){
        for selector in &rule.selectors{
            let query=selector_query(&selector.base_selector);
            if !structural_selector(query)||query.is_empty(){continue}
            match (selector_addresses(&first,rule,query,removed),selector_addresses(&second,rule,query,&added)){
                (Some(a),Some(b)) if a==b=>{},
                _=>return Err(error(&selector.full_selector)),
            }
        }
    }
    // Rule signatures intentionally use individual arms, so removing only the
    // consumed arm of a shared rule doesn't reject its unchanged peer arm.
    // Preserve declaration order for each surviving address, even if cleanup
    // rewrites the containing selector list.
    let matches=|ast:&crate::CssDocument,doc:&Document,excluded:&BTreeSet<Uuid>|{
        let mut map:BTreeMap<Vec<usize>,Vec<(String,String)>>=BTreeMap::new();
        for rule in &ast.rules{
            let declarations=format!("{:?}",rule.declarations);
            for selector in &rule.selectors{
                let query=selector_query(&selector.base_selector);
                if query.is_empty(){continue}
                if let Some(addresses)=selector_addresses(doc,rule,query,excluded){
                    for address in addresses{
                        map.entry(address).or_default().push((selector.full_selector.clone(),declarations.clone()));
                    }
                }
            }
        }
        map
    };
    let a=matches(&first_ast,&first,removed);let b=matches(&second_ast,&second,&added);
    if a!=b{
        let selector=a.keys().chain(b.keys()).find_map(|address|{
            let old=a.get(address);let next=b.get(address);
            if old==next{return None}
            old.into_iter().flatten().find(|x|next.is_none_or(|v|!v.contains(x))).or_else(||next.into_iter().flatten().find(|x|old.is_none_or(|v|!v.contains(x)))).map(|(selector,_)|selector.clone())
        }).unwrap_or_else(||"shared CSS rule".into());
        return Err(error(&selector))
    }
    Ok(())
}
/// Result wrapper and SVG viewport must not acquire author geometry or paint
/// that the new SVG does not encode. This is intentionally a pre-commit
/// refusal, not a broad reset that also destroys editable author semantics.
fn verify_result_style(before:&crate::SharedPageCode,after:&PageCode,id:Uuid,base_id:Uuid,rect:Rect,paint:&BooleanPaint,width:f64)->Result<()>{
    let doc=Document::from(after.html.as_str());
    let root=layer(&doc,id)?.ok_or_else(invalid)?;
    let svg=pen_svg(root).ok_or_else(invalid)?;let path=pen_path(svg).ok_or_else(invalid)?;
    let draft=crate::SharedPageCode::from(after.clone());
    let lens=crate::CascadeLens::from_shared(&draft,width);
    let bad=|prop:&str|failure(&format!("Edit shared CSS '{prop}' in Code: combined paint or bounds would change."));
    // Compare the exact generated declaration with the actual winning value
    // through the same CSS parser. Lightning CSS stores lengths as f32, so a
    // decimal reprint is not bit-identical to the measured f64 Bézier bounds.
    // A competing declaration still has to canonicalize to the same value;
    // a tolerance alone would accept a genuine authored override.
    let managed=crate::page_code::read_managed_css(&after.css,&id.to_string(),None);
    let winning=|prop:&str,expected:&str|{
        let generated=managed.get(prop)?;
        if generated.trim()!=expected{return None}
        let actual=lens.get(id,crate::CascadeState::Default,prop)?;
        crate::css_ast::css_values_equivalent(prop,generated,&actual.resolved_value).then_some(actual.resolved_value)
    };
    if winning("position","absolute").is_none(){return Err(bad("position"))}
    for (prop,expected) in [("left",rect.x),("top",rect.y),("width",rect.width),("height",rect.height),("opacity",paint.opacity),("z-index",f64::from(paint.z_index))]{
        let length=matches!(prop,"left"|"top"|"width"|"height");
        let serialized=if length{format!("{expected}px")}else{expected.to_string()};
        // Bound any parser normalization to Blink's 1/64 CSS px layout unit.
        // Unitless opacity and integral z-index retain their own exactness.
        let tolerance=if length{1./64.}else if prop=="opacity"{1e-6}else{0.};
        let correct=winning(prop,&serialized).and_then(|v|v.trim().trim_end_matches("px").parse::<f64>().ok())
            .is_some_and(|n|n.is_finite()&&(n-expected).abs()<=tolerance);
        if !correct{return Err(bad(prop))}
    }
    let neutral=|prop:&str,raw:&str,node:NodeRef<'_>|{
        let v=raw.trim().to_ascii_lowercase();
        let zero=|v:&str|matches!(v,"0"|"0px"|"0%"|"0em"|"0rem");
        let zero_list=||v.split_whitespace().all(zero);
        if prop=="all"{return false}
        if matches!(v.as_str(),"initial"|"unset"|"revert"|"revert-layer"){return true}
        match prop{
            "all"=>false,
            "position" if node.id==root.id=>v=="absolute",
            "position"=>v=="static",
            "left"|"top"|"inset"|"inset-inline"|"inset-block" =>v=="auto",
            "width"|"height" if node.id==root.id=>false,
            "width"|"height" if node.id==path.id=>v=="auto",
            "scale"=>v=="none"||v.split_whitespace().all(|v|v=="1"),
            "rotate"=>matches!(v.as_str(),"none"|"0deg"|"0turn"|"0rad"),
            "translate"=>v=="none"||zero_list(),
            "width"|"height" if node.id==svg.id=>v=="100%",
            "display"=>v=="block"||node.id==path.id&&v=="inline",
            "overflow"|"overflow-x"|"overflow-y"=>v=="visible",
            "box-sizing"=>matches!(v.as_str(),"border-box"|"content-box"),
            "visibility"=>v=="visible",
            "opacity" if node.id==root.id=>v.parse::<f64>().ok().is_some_and(|n|(n-paint.opacity).abs()<1e-8),
            "opacity"=>v=="1",
            "z-index"|"order"=>matches!(v.as_str(),"auto"|"normal")||zero(&v),
            "right"|"bottom"|"aspect-ratio"=>v=="auto",
            "min-width"|"min-height"=>v=="auto"||zero(&v),
            "max-width"|"max-height"=>v=="none",
            "zoom"=>v=="normal"||v=="1"||v=="100%",
            "content-visibility"=>v=="visible",
            "fill-rule"|"clip-rule"=>v=="evenodd",
            "vector-effect"=>v=="non-scaling-stroke"||paint.stroke.is_none()&&v=="none",
            "animation-duration"|"transition-duration"|"animation-delay"|"transition-delay"=>v.split(',').all(|v|matches!(v.trim(),"0s"|"0ms"|"0")),

            "pointer-events"=>matches!(v.as_str(),"auto"|"visiblepainted"),
            "mix-blend-mode"|"isolation"|"writing-mode"=>matches!(v.as_str(),"normal"|"auto"|"horizontal-tb"),
            "background"|"background-color"=>matches!(v.as_str(),"none"|"transparent")||crate::authored_geometry::parse_css_color(&v)==Some(None),
            "border"|"outline"=>matches!(v.as_str(),"none"|"0"|"0px"),
            "content"=>matches!(v.as_str(),"none"|"normal"),
            p if p.starts_with("border-")||p.starts_with("outline-")=>matches!(v.as_str(),"none"|"transparent")||zero_list(),
            p if p.starts_with("padding")||p.starts_with("margin")=>zero_list(),
            "transform"|"perspective"|"filter"|"backdrop-filter"|"clip-path"|"mask"|"mask-image"|"box-shadow"|"background-image"|"animation"|"animation-name"|"transition"|"transition-property"|"contain"|"container-type"=>matches!(v.as_str(),"none"|"normal")||zero(&v),
            _=>true,
        }
    };
    let sensitive=|p:&str|matches!(p,
        "all"|"position"|"width"|"height"|"left"|"right"|"top"|"bottom"|"min-width"|"max-width"|"min-height"|"max-height"|"aspect-ratio"|"inset"|"inset-inline"|"inset-block"|
        "display"|"overflow"|"overflow-x"|"overflow-y"|"box-sizing"|"visibility"|"opacity"|"content-visibility"|"zoom"|"fill-rule"|"clip-rule"|"vector-effect"|"z-index"|"order"|"pointer-events"|"mix-blend-mode"|"isolation"|"writing-mode"|
        "transform"|"rotate"|"translate"|"scale"|"perspective"|"filter"|"backdrop-filter"|"clip-path"|"mask"|"box-shadow"|"background"|"outline"|"content"|"contain"|"container-type")
        ||["background-","border-","padding","margin","outline-","mask-","animation","transition"].iter().any(|prefix|p.starts_with(prefix));
    for rule in &before.combined_css_ast().rules{
        for selector in &rule.selectors{
            let query=selector_query(&selector.base_selector);
            let Some(m)=crate::authored_geometry::document_rule_matches(&doc,rule,query) else{continue};
            for node in m.iter().filter(|n|[root.id,svg.id,path.id].contains(&n.id)){
                for decl in &rule.declarations{
                    let p=decl.property.as_str();
                    if node.id!=root.id && (matches!(p,"fill"|"fill-opacity"|"d"|"stroke")||p.starts_with("stroke-")||p.starts_with("marker-")){
                        return Err(bad(p))
                    }
                    if !sensitive(p){continue}
                    // Root placement is the measured managed rule checked above.
                    // State/media/container variants cannot be proved by that
                    // one resting cascade, so require neutral behavior there.
                    if node.id==root.id&&matches!(p,"position"|"left"|"top"|"width"|"height"|"opacity"|"z-index")
                        &&!rule.has_responsive_condition()&&!rule.has_scopes()&&selector.states.is_empty()&&!selector.has_non_base_pseudo{continue}
                    if !neutral(p,&decl.value,*node){return Err(bad(p))}
                }
            }
        }
    }
    // The result owns its explicit fill/stroke, but a shared custom-property
    // rule could resolve a pinned token differently on the new wrapper.
    if let Some(context)=draft.cached_vector_paint_contexts(width).get(&id){
        for (prop,expected) in [("fill",Some(paint.fill.as_str())),("stroke",paint.stroke.as_deref())]{
            let binding=context.bindings.get(prop).ok_or_else(invalid)?;
            if let Some(raw)=expected.filter(|v|crate::authored_geometry::parse_colour_var(v).is_some()){
                if binding.raw!=raw{return Err(bad(prop))}
                if let Some(old)=before.cached_vector_paint_contexts(width).get(&base_id).and_then(|c|c.bindings.get(prop).filter(|b|b.raw==raw).map(|b|b.resolved.clone())){
                    if crate::authored_geometry::parse_css_color(&old)!=crate::authored_geometry::parse_css_color(&binding.resolved){return Err(bad(prop))}
                }
            }else if crate::authored_geometry::parse_css_color(&binding.resolved)!=crate::authored_geometry::parse_css_color(expected.unwrap_or("none")){
                return Err(bad(prop))
            }
        }
    }
    Ok(())
}
/// Operands are ordered back-to-front in the same measured positioning plane.
pub fn combine_document_vectors(code:&crate::SharedPageCode,operands:&[BooleanOperand],result_id:Uuid,op:BooleanCombine,paint:&BooleanPaint,width:f64)->Result<PageCode>{
    if !(2..=32).contains(&operands.len()){return Err(failure("Select two to 32 closed shapes to combine."))}
    let doc=Document::from(code.html.as_str());
    if result_id.is_nil()||layer(&doc,result_id)?.is_some(){return Err(invalid())}
    let index=code.layer_index()?;
    let lens=crate::CascadeLens::from_shared(code,width);
    let mut ranges=Vec::new();let mut removed=BTreeSet::new();let mut curves=Vec::new();let mut parent=None;
    for operand in operands{
        let id=operand.id;
        if !removed.insert(id){return Err(invalid())}
        let owner=layer(&doc,id)?.ok_or_else(invalid)?;check_editable(owner)?;
        let entry=index.get(id).ok_or_else(invalid)?;
        let p=owner.parent().map(|p|p.id);
        if parent.is_none(){parent=Some(p)}else if parent!=Some(p){return Err(failure("Combine shapes sharing the same parent."))}
        if entry.ui_icon||entry.mask_frame||!entry.children.is_empty()||!entry.text.trim().is_empty()||entry.url.is_some()||entry.image_source.is_some()||index.logical_members(id).is_some()
          ||owner.has_attr(crate::DOCUMENT_COMPONENT_ATTR)||owner.attr("id").is_some_and(|v|code.js.contains(v.as_ref())||code.html.contains(&format!("href=\"#{v}\"")))||owner.attrs().iter().any(|a|a.name.local.starts_with("on")){
            return Err(failure("Combine plain closed shapes, not text, icons, components, links, groups or scripted elements."));
        }
        let css=|prop:&str|lens.get(id,crate::CascadeState::Default,prop).map(|v|v.resolved_value);
        if code.js.contains(&id.to_string()){return Err(failure("A script refers to this shape. Detach the scripted interaction before combining."));}
        if css("position").as_deref()!=Some("absolute"){return Err(failure("Combine absolutely positioned sibling shapes."))}
        for prop in ["filter","backdrop-filter","clip-path","mask-image","box-shadow","background-image","mix-blend-mode","animation-name"]{
            if css(prop).is_some_and(|v|!matches!(v.trim(),"none"|"normal"|"initial"|"transparent")){return Err(failure("Remove effects, gradients or masks before combining these shapes."))}
        }
        let [w,h]=operand.local_size;let [a,b,c,d,e,f]=operand.matrix;
        if ![w,h,a,b,c,d,e,f].iter().all(|v|v.is_finite())||w<=0.||h<=0.||(a*d-b*c).abs()<1e-9{return Err(failure("Wait for measurable vector geometry before combining."))}
        let rect=Rect{x:0.,y:0.,width:w,height:h};
        if let Some(svg)=pen_svg(owner) && let Some(path)=pen_path(svg){
            if path.attr("fill-rule").as_deref()==Some("nonzero")&&owner.has_attr("data-d-compound"){return Err(failure("This compound uses a nonzero fill rule. Edit its geometry in Code."));}
            if ["filter","clip-path","mask","marker-start","marker-end"].iter().any(|prop|path.attr(prop).is_some_and(|v|v.trim()!="none")){return Err(failure("Remove special vector stroke decorations and effects before combining."))}
            if ["opacity","fill-opacity","stroke-opacity"].iter().any(|prop|path.attr(prop).is_some_and(|v|v.trim()!="1")){return Err(failure("Apply opacity on the layer instead of its inner SVG path before combining."))}
        }
        let contours=if let Some(paths)=document_vector_contours(code,id,rect,width)?{paths}
            else if matches!(entry.editor_kind.as_deref(),Some("ellipse"|"box"|"rectangle")|None)&&entry.tag=="div"&&owner.children().iter().all(|n|!n.is_element()){
                vec![crate::document_mask_rectangle(code,id,width,rect,entry.editor_kind.as_deref()==Some("ellipse"))?]
            }else{return Err(failure("Only closed rectangle, ellipse, polygon, star and Pen paths can be combined."))};
        if contours.iter().any(|p|!p.closed){return Err(failure("Close every path before combining."))}
        // Compound output is even-odd. Reject arbitrary compound nonzero sources.
        if contours.len()>1&&!owner.has_attr("data-d-compound"){return Err(failure("This authored multi-contour fill rule needs Code."))}
        let map=|[x,y]:[f64;2]|[a*x*w+c*y*h+e,b*x*w+d*y*h+f];
        curves.push(contours.iter().map(|path|cubic(path,map)).collect());
        ranges.push((layer_range(&code.html,id)?,id));
    }
    // Use the actual SVG path's winning paint, not the wrapper fallback.
    // Keep global project pin identity; resolve other variables since the
    // original layer-local declaration is removed with its operand.
    let mut paint=paint.clone();
    let base_id=operands[0].id;
    let geometry=stroke::document_stroke_geometry_for_width(code,base_id,width);
    if let Some(context)=code.cached_vector_paint_contexts(width).get(&base_id){
        if !context.managed_align{
            let color=|prop:&str|->Result<Option<String>>{
                let binding=context.bindings.get(prop).ok_or_else(invalid)?;
                if crate::authored_geometry::parse_colour_var(&binding.raw).is_some(){return Ok(Some(binding.raw.clone()))}
                crate::authored_geometry::parse_css_color(&binding.resolved).ok_or_else(||failure("Use solid vector paint before combining. SVG paint servers cannot be transferred safely."))
            };
            paint.fill=color("fill")?.unwrap_or_else(||"none".into());paint.stroke=color("stroke")?;
            if paint.stroke.is_some(){
                paint.stroke_width=context.bindings.get("stroke-width").and_then(|v|v.resolved.trim().trim_end_matches("px").parse().ok())
                    .ok_or_else(||failure("Use a numeric stroke width before combining."))?;
            }
        }
    }
    validate_svg_paint(&paint.fill)?;
    if let Some(stroke)=&paint.stroke{validate_svg_paint(stroke)?;}
    if !paint.stroke_width.is_finite()||paint.stroke_width<0.||!paint.opacity.is_finite()||!(0.0..=1.0).contains(&paint.opacity){return Err(invalid())}
    let (rect,paths)=calculate(curves,op)?;
    let d=paths.iter().map(|p|svg_d(p,Units::NORMALIZED)).collect::<Vec<_>>().join(" ");
    let stroke=paint.stroke.as_ref().map_or_else(||" stroke=\"none\"".into(),|s|format!(" stroke=\"{}\" stroke-width=\"{}\" vector-effect=\"non-scaling-stroke\"",attr(s),paint.stroke_width));
    let stroke_details=geometry.as_ref().filter(|_|paint.stroke.is_some()).map_or_else(String::new,|g|{
        let dash=g.dash.zip(g.gap).map_or_else(String::new,|(a,b)|format!(" stroke-dasharray=\"{a} {b}\""));
        format!(" stroke-linecap=\"{}\" stroke-linejoin=\"{}\"{dash}",attr(&g.cap),attr(&g.join))
    });
    let markup=format!("<div data-d=\"{result_id}\" data-d-name=\"{}\" data-d-kind=\"path\" data-d-compound=\"true\"><svg width=\"100%\" height=\"100%\" viewBox=\"0 0 1 1\" preserveAspectRatio=\"none\" style=\"display:block;overflow:visible\"><path d=\"{d}\" fill=\"{}\" fill-rule=\"evenodd\" clip-rule=\"evenodd\"{stroke}{stroke_details}/></svg></div>",op.label(),attr(&paint.fill));
    let mut html=code.html.clone();ranges.sort_by_key(|(range,_)|std::cmp::Reverse(range.start));
    for (range,id) in ranges{html.replace_range(range,if id==operands[0].id{&markup}else{""});}
    let mut draft=crate::code_index::clean_removed_code(code,Some(html),&removed).ok_or_else(invalid)?;
    let css=BTreeMap::from([
        ("position".into(),Some("absolute".into())),("left".into(),Some(format!("{}px",rect.x))),("top".into(),Some(format!("{}px",rect.y))),
        ("width".into(),Some(format!("{}px",rect.width))),("height".into(),Some(format!("{}px",rect.height))),("opacity".into(),Some(paint.opacity.to_string())),("z-index".into(),Some(paint.z_index.to_string())),
    ]);
    draft.css=crate::patch_managed_css(&draft.css,&result_id.to_string(),None,&css);
    verify_result_style(code,&draft,result_id,base_id,rect,&paint,width)?;
    if paint.stroke.is_some()&&paint.stroke_width>0.&&let Some(g)=geometry&&g.align!="center"{
        draft=stroke::set_document_stroke(&draft,result_id,width,rect,stroke::DocumentStrokeEdit::Align(&g.align))?;
    }
    verify_surviving_selectors(code,&draft,&removed,result_id)?;
    Ok(draft)
}
pub fn update_document_compound(code:&PageCode,id:Uuid,before:Rect,after:Rect,paths:&[VectorPath],width:f64)->Result<PageCode>{
    let doc=Document::from(code.html.as_str());let owner=layer(&doc,id)?.ok_or_else(invalid)?;
    check_editable(owner)?;
    if !owner.has_attr("data-d-compound"){return Err(invalid())}
    if paths.is_empty()||paths.len()>64||paths.iter().map(|p|p.nodes.len()).sum::<usize>()>2048{return Err(invalid())}
    for p in paths{p.validate()?;if !p.closed{return Err(invalid())}}
    let svg=pen_svg(owner).ok_or_else(invalid)?;let node=pen_path(svg).ok_or_else(invalid)?;
    let units=Units::from_viewbox(svg)?;
    let d=paths.iter().map(|p|svg_d(p,units)).collect::<Vec<_>>().join(" ");
    let mut draft=code.clone();draft.html=patch_svg_attrs(&code.html,layer_range(&code.html,id)?,&doc,node,None,&[("d",Some(&d))])?;
    crate::authored_geometry::place_in_document(&mut draft,id,before,after,width,true)?;
    refresh_vector_markers(&draft,id,after)
}
#[cfg(test)]
mod tests{
    use super::*;
    fn rectangle(x:f64,y:f64,w:f64,h:f64)->SimpleBezierPath{
        cubic(&VectorPath{closed:true,nodes:vec![PathNode::corner(0.,0.),PathNode::corner(1.,0.),PathNode::corner(1.,1.),PathNode::corner(0.,1.)]},|[u,v]|[x+u*w,y+v*h])
    }
    #[test]
    fn overlapping_disjoint_and_nested_bezier_boolean_contours(){
        let pair=||vec![vec![rectangle(0.,0.,100.,100.)],vec![rectangle(50.,0.,100.,100.)]];
        let (r,p)=calculate(pair(),BooleanCombine::Union).unwrap();assert_eq!(p.len(),1);assert!((r.width-150.).abs()<0.01);
        let (r,p)=calculate(pair(),BooleanCombine::Intersect).unwrap();assert_eq!(p.len(),1);assert!((r.width-50.).abs()<0.01);
        let (r,p)=calculate(pair(),BooleanCombine::Subtract).unwrap();assert_eq!(p.len(),1);assert!((r.width-50.).abs()<0.01);
        let (_,p)=calculate(pair(),BooleanCombine::Exclude).unwrap();assert_eq!(p.len(),2);
        let nested=||vec![vec![rectangle(0.,0.,100.,100.)],vec![rectangle(25.,25.,50.,50.)]];
        let (_,p)=calculate(nested(),BooleanCombine::Subtract).unwrap();assert_eq!(p.len(),2);
        let disjoint=||vec![vec![rectangle(0.,0.,100.,100.)],vec![rectangle(150.,0.,100.,100.)]];
        let (_,p)=calculate(disjoint(),BooleanCombine::Union).unwrap();assert_eq!(p.len(),2);
        assert!(calculate(disjoint(),BooleanCombine::Intersect).is_err());
        assert!(calculate(vec![vec![rectangle(0.,0.,100.,100.)],vec![rectangle(0.,0.,100.,100.)]],BooleanCombine::Subtract).is_err());
    }
    #[test]
    fn authored_svg_winning_paint_and_transformed_contours(){
        let a=Uuid::new_v4();let b=Uuid::new_v4();let result=Uuid::new_v4();
        let code=crate::SharedPageCode::from(PageCode{
            html:format!(r#"<svg data-d="{a}" data-d-kind="path" viewBox="0 0 1 1" preserveAspectRatio="none"><path d="M 0 0 L 1 0 L 1 1 L 0 1 Z" fill="blue" stroke="red" stroke-width="2" vector-effect="non-scaling-stroke"/></svg><div data-d="{b}"></div>"#),
            css:format!(r#"[data-d="{a}"]{{position:absolute;width:100px;height:100px;transform:rotate(90deg)}} [data-d="{a}"] path{{fill:#22aa66;stroke:#2555bb;stroke-width:5;stroke-linejoin:round}} [data-d="{b}"]{{position:absolute;width:100px;height:100px}}"#),
            js:String::new(),
        });
        let operands=[BooleanOperand{id:a,local_size:[100.,100.],matrix:[0.,1.,-1.,0.,100.,0.]},BooleanOperand{id:b,local_size:[100.,100.],matrix:[1.,0.,0.,1.,50.,50.]}];
        let paint=BooleanPaint{fill:"black".into(),stroke:None,stroke_width:0.,opacity:1.,z_index:0};
        let output=combine_document_vectors(&code,&operands,result,BooleanCombine::Intersect,&paint,1000.).unwrap();
        assert!(output.html.contains("fill=\"#22aa66\"")&&output.html.contains("stroke=\"#2555bb\"")&&output.html.contains("stroke-width=\"5\"")&&output.html.contains("stroke-linejoin=\"round\""));
        assert_eq!(document_compound_paths(&output,result).unwrap().unwrap().len(),1);
    }
    #[test]
    fn refuses_wrapper_css_and_untouched_structural_matches_but_allows_unrelated_rules(){
        let [a,b,peer,parent]=[Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4()];
        let result=Uuid::new_v4();
        let html=format!(r#"<section id="box" data-d="{parent}"><svg id="first" data-d="{a}" data-d-kind="path" viewBox="0 0 1 1" preserveAspectRatio="none"><path d="M 0 0 L 1 0 L 1 1 L 0 1 Z" fill="red"/></svg><svg id="second" data-d="{b}" data-d-kind="path" viewBox="0 0 1 1" preserveAspectRatio="none"><path d="M 0 0 L 1 0 L 1 1 L 0 1 Z" fill="blue"/></svg><div id="peer" data-d="{peer}"></div></section><aside><i>Unrelated</i></aside>"#);
        let common="#box{position:relative}#first,#second{position:absolute;width:100px;height:100px}#peer{background:#113344}";
        let operands=[BooleanOperand{id:a,local_size:[100.,100.],matrix:[1.,0.,0.,1.,0.,0.]},BooleanOperand{id:b,local_size:[100.,100.],matrix:[1.,0.,0.,1.,50.,50.]}];
        let paint=BooleanPaint{fill:"red".into(),stroke:None,stroke_width:0.,opacity:1.,z_index:0};
        let run=|extra:&str|combine_document_vectors(&crate::SharedPageCode::from(PageCode{html:html.clone(),css:format!("{common}{extra}"),js:String::new()}),&operands,result,BooleanCombine::Union,&paint,1000.);
        for rule in [
            "div[data-d-kind=path]{background:#803a14!important;border:12px solid #db8029!important;transform:translate(11px,7px)!important}",
            "div[data-d-kind=path] svg{width:75%!important;overflow:hidden}",
            "div[data-d-kind=path] path{fill:green}",
            "div[data-d-kind=path]{max-width:0}",
            "div[data-d-kind=path]{zoom:2}",
            "div[data-d-kind=path] path{fill-rule:nonzero}",

            "#first ~ #peer{background:#eaa319}",
            "#second + #peer{background:#eaa319}",
            "#peer:nth-child(3){background:#eaa319}",
            "#box:has(> #first){background:#eaa319}",
            "section:has(#second) > #peer{background:#eaa319}",
        ]{
            let error=run(rule).expect_err(rule).to_string();
            assert!(error.contains("shared CSS")||error.contains("unrelated artwork"),"{rule}: {error}");
        }
        let output=run("aside > i:first-child{color:purple} div[data-d-kind=path]{box-sizing:border-box} svg{display:block} @scope (aside){div[data-d-kind=path]{background:orange} path{fill:purple}}").unwrap();
        assert!(output.html.contains("Unrelated")&&output.css.contains("aside > i:first-child"));
        assert_eq!(document_compound_paths(&output,result).unwrap().unwrap().len(),1);
    }
    #[test]
    fn harmless_nested_parent_and_svg_reset_do_not_block_box_combination(){
        let [anchor,a,b,c,d,peer]=[Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4()];
        let result=Uuid::new_v4();
        let code=crate::SharedPageCode::from(PageCode{
            html:format!(r#"<!doctype html><html><body><div data-d="{anchor}" data-d-kind="box"></div><div data-d="{a}" data-d-kind="box"></div><div data-d="{b}" data-d-kind="ellipse"></div><section style="position:absolute;left:600px;top:40px;width:600px;height:500px"><div data-d="{c}" data-d-kind="box"></div><div data-d="{d}" data-d-kind="box"></div><div data-d="{peer}" data-d-kind="box"></div></section></body></html>"#),
            css:format!(r#"html,body{{margin:0;background:#f2f4f5}} [data-d="{anchor}"]{{position:absolute;left:40px;top:40px;width:100px;height:80px;background:#a51fe5}} [data-d="{a}"]{{position:absolute;left:230px;top:130px;width:320px;height:280px;background:#ef521c}} [data-d="{b}"]{{position:absolute;left:310px;top:190px;width:160px;height:160px;background:#165edc;border-radius:50%}} [data-d="{c}"]{{position:absolute;left:40px;top:140px;width:200px;height:180px;background:#ef881c}} [data-d="{d}"]{{position:absolute;left:170px;top:240px;width:180px;height:180px;background:#aa22cc}} [data-d="{peer}"]{{position:absolute;left:350px;top:20px;width:100px;height:90px;background:#16a3ee}} aside i:first-child{{color:#fff}} section{{box-sizing:border-box}} svg{{display:block}}"#),
            js:String::new(),
        });
        let operands=[BooleanOperand{id:a,local_size:[320.,280.],matrix:[1.,0.,0.,1.,230.,130.]},BooleanOperand{id:b,local_size:[160.,160.],matrix:[1.,0.,0.,1.,310.,190.]}];
        let paint=BooleanPaint{fill:"#ef521c".into(),stroke:None,stroke_width:0.,opacity:1.,z_index:0};
        let output=combine_document_vectors(&code,&operands,result,BooleanCombine::Subtract,&paint,1440.).unwrap();
        assert_eq!(document_compound_paths(&output,result).unwrap().unwrap().len(),2);
        let nested=crate::SharedPageCode::from(output);
        let result2=Uuid::new_v4();let inputs=[BooleanOperand{id:c,local_size:[200.,180.],matrix:[1.,0.,0.,1.,40.,140.]},BooleanOperand{id:d,local_size:[180.,180.],matrix:[1.,0.,0.,1.,170.,240.]}];
        let output=combine_document_vectors(&nested,&inputs,result2,BooleanCombine::Union,&paint,1440.).unwrap();
        let doc=Document::from(output.html.as_str());assert_eq!(layer(&doc,result2).unwrap().unwrap().parent().unwrap().node_name().as_deref(),Some("section"));
    }
    #[test]
    fn fractional_rotated_boolean_placement_uses_canonical_winning_css_not_f64_reprint(){
        let ids=[Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4()];let result=Uuid::new_v4();
        let paint=BooleanPaint{fill:"#dc376c".into(),stroke:None,stroke_width:0.,opacity:1.,z_index:0};
        let rects=[[240.,240.,380.,250.],[440.,300.,280.,240.],[510.,240.,270.,210.]];
        let angles=[17_f64,-23.,9.];
        let op=[BooleanCombine::Union,BooleanCombine::Subtract,BooleanCombine::Intersect,BooleanCombine::Exclude];
        for frac in [0.,0.375]{
            let html=format!(r#"<div id="first" data-d="{}" data-d-kind="box"></div><div id="second" data-d="{}" data-d-kind="ellipse"></div><div id="third" data-d="{}" data-d-kind="ellipse"></div><p>Unrelated</p>"#,ids[0],ids[1],ids[2]);
            let css=rects.iter().zip(angles).zip(["first","second","third"]).enumerate().map(|(i,(([x,y,w,h],angle),name))|
                format!("#{name}{{position:absolute;left:{}px;top:{}px;width:{w}px;height:{h}px;border-radius:{};transform:rotate({angle}deg)}}",x+frac,y+frac,if i==0{"40px"}else{"50%"})).collect::<String>();
            let operands=rects.iter().zip(angles).zip(ids).map(|(([x,y,w,h],angle),id)|{
                let (s,c)=angle.to_radians().sin_cos();let x=x+frac;let y=y+frac;
                BooleanOperand{id,local_size:[*w,*h],matrix:[c,s,-s,c,x+w*0.5-c*w*0.5+s*h*0.5,y+h*0.5-s*w*0.5-c*h*0.5]}
            }).collect::<Vec<_>>();
            for n in [2,3]{for operation in op{
                let code=crate::SharedPageCode::from(PageCode{html:html.clone(),css:css.clone(),js:String::new()});
                let output=combine_document_vectors(&code,&operands[..n],result,operation,&paint,1440.).unwrap_or_else(|e|panic!("{operation:?} {n} frac {frac}: {e}"));
                let paths=document_compound_paths(&output,result).unwrap().unwrap();assert!(!paths.is_empty());
                assert!(output.html.contains("Unrelated"));
                for operand in &operands[..n]{assert!(!output.html.contains(&operand.id.to_string()));}
                let managed=crate::page_code::read_managed_css(&output.css,&result.to_string(),None);
                assert!(["left","top","width","height"].iter().all(|p|managed[*p].ends_with("px")));
            }}
            let conflict=crate::SharedPageCode::from(PageCode{html:html.clone(),css:format!("{css} div[data-d-kind=path]{{left:1000px!important}}"),js:String::new()});
            assert!(combine_document_vectors(&conflict,&operands[..2],result,BooleanCombine::Union,&paint,1440.).unwrap_err().to_string().contains("'left'"));
        }
        // A different winner is refused even when its difference is smaller
        // than the layout tolerance; the canonical declaration must match.
        let code=crate::SharedPageCode::from(PageCode{
            html:format!(r#"<div data-d="{}"></div><div data-d="{}"></div>"#,ids[0],ids[1]),
            css:format!(r#"[data-d="{}"]{{position:absolute;width:100px;height:100px;left:240px;top:0}} [data-d="{}"]{{position:absolute;width:100px;height:100px;left:290px;top:0}} div[data-d-kind=path]{{left:240.005px!important}}"#,ids[0],ids[1]),
            js:String::new(),
        });
        let operands=[BooleanOperand{id:ids[0],local_size:[100.,100.],matrix:[1.,0.,0.,1.,240.,0.]},BooleanOperand{id:ids[1],local_size:[100.,100.],matrix:[1.,0.,0.,1.,290.,0.]}];
        assert!(combine_document_vectors(&code,&operands,result,BooleanCombine::Union,&paint,1440.).unwrap_err().to_string().contains("'left'"));
    }
    #[test]
    fn canonical_combination_replaces_only_operands_and_preserves_hole(){
        let ids=[Uuid::new_v4(),Uuid::new_v4(),Uuid::new_v4()];let result=Uuid::new_v4();
        let code=crate::SharedPageCode::from(PageCode{
            html:format!("<div data-d=\"{}\"></div><div data-d=\"{}\"></div><p data-d=\"{}\">Peer</p>",ids[0],ids[1],ids[2]),
            css:format!("[data-d=\"{}\"]{{position:absolute;left:0;top:0;width:100px;height:100px;background:red}} [data-d=\"{}\"]{{position:absolute;left:25px;top:25px;width:50px;height:50px;background:blue}} p{{color:magenta}}",ids[0],ids[1]),
            js:String::new(),
        });
        let operands=[BooleanOperand{id:ids[0],local_size:[100.,100.],matrix:[1.,0.,0.,1.,0.,0.]},BooleanOperand{id:ids[1],local_size:[50.,50.],matrix:[1.,0.,0.,1.,25.,25.]}];
        let paint=BooleanPaint{fill:"#ff0000".into(),stroke:None,stroke_width:0.,opacity:1.,z_index:0};
        let output=combine_document_vectors(&code,&operands,result,BooleanCombine::Subtract,&paint,1000.).unwrap();
        assert!(output.html.contains("Peer")&&output.css.contains("p{color:magenta}"));
        assert!(!output.html.contains(&ids[0].to_string()));
        assert!(output.html.contains("fill-rule=\"evenodd\""));
        let paths=document_compound_paths(&output,result).unwrap().unwrap();assert_eq!(paths.len(),2);
        let changed=update_document_pen_paint(&output,result,DocumentPenPaintEdit::Fill(Some("#00ff00"))).unwrap();
        assert_eq!(document_compound_paths(&changed,result).unwrap().unwrap(),paths);
    }
}
