//! Canonical multi-shape UI icons. Geometry remains the real upstream SVG;
//! root paint is edited directly without converting it to a synthetic path.
use super::*;

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct DocumentIconOwnership{
    pub fill:bool,
    pub stroke:bool,
    pub width:bool,
}
fn icon_root<'a>(doc:&'a Document,id:Uuid)->Result<Option<NodeRef<'a>>>{
    Ok(layer(doc,id)?.filter(|node|is_tag(node,"svg")&&node.attr("data-d-icon").is_some_and(|v|v.starts_with("lucide:"))))
}
fn ownership(code:&PageCode,doc:&Document,root:NodeRef<'_>)->DocumentIconOwnership{
    let mut nodes=vec![root];
    nodes.extend(root.descendants_it().filter(|node|node.is_element()));
    let author=stroke::svg_owned_properties_for_nodes(code,doc,&nodes);
    let all=author.contains("all");
    let dots=nodes.iter().skip(1).any(|node|node.attr("fill").as_deref()==Some("currentColor"));
    DocumentIconOwnership{
        fill:all||author.contains("fill")||nodes.iter().skip(1).any(|n|n.attr("fill").is_some_and(|v|&*v!="currentColor")),
        stroke:all||author.contains("stroke")||(dots&&author.contains("color"))||nodes.iter().skip(1).any(|n|n.has_attr("stroke")),
        width:all||author.contains("stroke-width")||nodes.iter().skip(1).any(|n|n.has_attr("stroke-width")),
    }
}
pub fn document_icon_ownership(code:&PageCode,id:Uuid)->Option<DocumentIconOwnership>{
    let doc=Document::from(code.html.as_str());
    let root=icon_root(&doc,id).ok().flatten()?;
    Some(ownership(code,&doc,root))
}

/// Place only geometry from the pinned bundled catalog, no arbitrary SVG
/// imports or runtime fetches. All artwork is in the active layout's source.
pub fn insert_document_icon(code:&PageCode,id:Uuid,slug:&str,rect:Rect,stroke:&str)->Result<PageCode>{
    crate::elements::validate_element_rect(&rect)?;
    let icon=crate::lucide_icon(slug).ok_or_else(||Error("Choose a bundled UI icon.".into()))?;
    let doc=Document::from(code.html.as_str());
    crate::validation::ensure(!id.is_nil()&&layer(&doc,id)?.is_none(),"This icon layer ID is already used.")?;
    validate_svg_paint(stroke)?;
    // Lucide's 2-unit outline is retained as a directly editable CSS-pixel
    // stroke, consistent with other Desegnos vector artwork. Resizing changes
    // the viewport, not the outline weight. Official filled dots stay tied to ink.
    let body=icon.body.replace("/>"," vector-effect=\"non-scaling-stroke\"/>");
    let name=attr(&icon.label());
    let stroke=attr(stroke);
    let notice=crate::lucide_icons::lucide_svg_notice();
    let markup=format!("<svg xmlns=\"http://www.w3.org/2000/svg\" data-d=\"{id}\" data-d-kind=\"icon\" data-d-icon=\"lucide:{slug}\" data-d-name=\"{name}\" viewBox=\"0 0 24 24\" preserveAspectRatio=\"xMidYMid meet\" fill=\"none\" stroke=\"{stroke}\" color=\"{stroke}\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\" style=\"display:block;overflow:visible\"><!-- {notice} -->{body}</svg>");
    let mut draft=code.clone();
    draft.html=append_markup(&code.html,&markup,true)?;
    let declarations=[
        ("position".into(),Some("absolute".into())),
        ("left".into(),Some(format!("{}px",rect.x))),
        ("top".into(),Some(format!("{}px",rect.y))),
        ("width".into(),Some(format!("{}px",rect.width))),
        ("height".into(),Some(format!("{}px",rect.height))),
    ].into_iter().collect();
    draft.css=crate::patch_managed_css(&code.css,&id.to_string(),None,&declarations);
    Ok(draft)
}
pub fn update_document_icon_paint(code:&PageCode,id:Uuid,edit:DocumentPenPaintEdit<'_>)->Result<PageCode>{
    let doc=Document::from(code.html.as_str());
    let root=icon_root(&doc,id)?.ok_or_else(invalid)?;
    check_editable(root)?;
    let owned=ownership(code,&doc,root);
    let refused=match edit{
        DocumentPenPaintEdit::Fill(_)=>owned.fill,
        DocumentPenPaintEdit::Stroke(_)=>owned.stroke,
        DocumentPenPaintEdit::StrokeWidth(_)=>owned.width,
    };
    crate::validation::ensure(!refused,"This icon paint is controlled by authored CSS or child paint. Edit it in Code.")?;
    let width;
    let (key,value)=match edit{
        DocumentPenPaintEdit::Fill(value)=>{let value=value.unwrap_or("none").trim();validate_svg_paint(value)?;("fill",value)},
        DocumentPenPaintEdit::Stroke(value)=>{let value=value.unwrap_or("none").trim();validate_svg_paint(value)?;("stroke",value)},
        DocumentPenPaintEdit::StrokeWidth(value)=>{
            crate::validation::ensure(value.is_finite()&&(0. ..=8192.).contains(&value),"Stroke width must be between 0 and 8192 pixels.")?;
            width=value.to_string();("stroke-width",width.as_str())
        },
    };
    let mut edits=vec![(key,Some(value))];
    let prior_stroke=root.attr("stroke").map(|s|s.to_string()).unwrap_or_else(||"none".into());
    let prior_fill=root.attr("fill").map(|s|s.to_string()).unwrap_or_else(||"none".into());
    // Official dots use currentColor (the outline ink). When the stroke is
    // cleared, a remaining fill supplies that ink; otherwise they are clear.
    let ink=if key=="stroke"{
        Some(if value!="none"{value}else if prior_fill!="none"{prior_fill.as_str()}else{"transparent"})
    }else if key=="fill"&&prior_stroke=="none"{Some(if value!="none"{value}else{"transparent"})}else{None};
    if let Some(ink)=ink{edits.push(("color",Some(ink)));}
    let mut updated=code.clone();
    updated.html=patch_svg_attrs(&code.html,layer_range(&code.html,id)?,&doc,root,None,&edits)?;
    Ok(updated)
}
