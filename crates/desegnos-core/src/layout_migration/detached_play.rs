//! Transient document paint for migrated native Play swaps across artboards.
//! This reader does not construct Elements or modify either source document.
use crate::SharedPageCode;
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(serde::Serialize)]
pub struct DetachedNativePlay {
    paint: Vec<(String, String)>,
    leading: String,
    children: Vec<DetachedPlayChild>,
}

#[derive(serde::Serialize)]
struct DetachedPlayChild {
    tag: String,
    attributes: Vec<(String,String)>,
    text: Option<String>,
    declarations: Vec<(String, String)>,
    leading: String,
    trailing: String,
    children: Vec<Self>,
    svg: Option<DetachedPlaySvg>,
}

// Carry the original simple native SVG shape, not a reconstructed vector.
// No IDs, definitions, event attributes, external references or animations.
#[derive(serde::Serialize)]
struct DetachedPlaySvg {
    attributes: Vec<(String,String)>,
    leaf_tag: String,
    leaf_attributes: Vec<(String,String)>,
}

fn recipient_value(value: &str, donor_width: u32) -> String {
    let value = value.trim_end();
    value.strip_suffix("!important").unwrap_or(value).trim()
        .replace(&format!("calc(100cqw / {donor_width})"), "var(--desegnos-unit)")
}

/// Detached text can use the same installed generic font families. A
/// bundled/site face would need its original font asset and loading contract.
pub(super) fn portable_play_font(value: &str) -> bool {
    value.split(',').all(|family| matches!(
        family.trim().to_ascii_lowercase().as_str(),
        "system-ui" | "sans-serif" | "serif" | "monospace" | "cursive" | "fantasy"
        | "ui-sans-serif" | "ui-serif" | "ui-monospace" | "ui-rounded"
    ))
}

/// A checked, paint-only tree. Native local asset references and static
/// SVG primitives may cross artboards; interaction, IDs, arbitrary markup,
/// external resources and author script never do.
pub fn detached_native_play(
    code: &SharedPageCode, root: Uuid, width: u32, project: Option<&crate::Project>,
) -> Option<DetachedNativePlay> {
    fn native_tag(node: dom_query::NodeRef<'_>) -> Option<String> {
        let tag=node.node_name()?.to_string();
        let kind=node.attr("data-d-kind")?;
        let valid=match kind.as_ref() {
            "box"|"group"|"ellipse"|"text"|"line"|"path" => tag=="div",
            "button" => tag=="button"&&node.attr("type").as_deref()==Some("button"),
            "image" => tag=="img",
            _ => false,
        };
        if !valid || !node.attrs().iter().all(|attr| matches!(attr.name.local.as_ref(),
            "data-d"|"data-desegnos-id"|"data-d-kind"|"class"|"style"|"hidden"|"data-d-visible"
            |"data-d-locked"|"data-d-name"|"data-desegnos-native-swap-paint"|"data-desegnos-layer")
            || tag=="button"&&attr.name.local.as_ref()=="type"
            || tag=="img"&&matches!(attr.name.local.as_ref(),"src"|"alt"))
        { return None; }
        let children:Vec<_>=node.children_it(false).filter(|child|child.is_element()).collect();
        match kind.as_ref() {
            "text"|"button"|"image"|"ellipse" if !children.is_empty() => return None,
            "line"|"path" if children.len()!=1 => return None,
            _ => {}
        }
        if !matches!(kind.as_ref(),"text"|"button")&&node.children_it(false)
            .any(|child|child.is_text()&&!child.text().trim().is_empty()) {return None;}
        Some(tag)
    }

    fn native_svg(node: dom_query::NodeRef<'_>, role:&str) -> Option<DetachedPlaySvg> {
        let mut children=node.children_it(false).filter(|child|child.is_element());
        let svg=children.next()?;
        if children.next().is_some()||svg.node_name().as_deref()!=Some("svg"){return None;}
        let mut leaves=svg.children_it(false).filter(|child|child.is_element());
        let leaf=leaves.next()?;
        if leaves.next().is_some()||leaf.node_name().as_deref()!=Some(role)
            ||leaf.children_it(false).any(|child|child.is_element()||child.is_text()&&!child.text().trim().is_empty())
        {return None;}
        let mut attributes=Vec::new();
        for attr in svg.attrs() {
            let key=attr.name.local.to_string();
            let value=attr.value.to_string();
            if !matches!(key.as_str(),"width"|"height"|"viewBox"|"preserveAspectRatio"|"aria-hidden"|"style")
                ||key=="style"&&value!="display:block;overflow:visible"
            {return None;}
            attributes.push((key,value));
        }
        let mut leaf_attributes=Vec::new();
        for attr in leaf.attrs() {
            let key=attr.name.local.to_string();
            let value=attr.value.to_string();
            // Native editing receipts don't participate in transient paint.
            if matches!(key.as_str(),"data-d-pen-end-handles"|"data-d-pen-corners"|"data-d-pen-closed-fill"){
                continue;
            }
            if !matches!(key.as_str(),"d"|"fill"|"stroke"|"stroke-width"|"x1"|"y1"|"x2"|"y2"
                |"vector-effect"|"stroke-linecap"|"stroke-linejoin"|"stroke-dasharray")
                ||value.to_ascii_lowercase().contains("url(")
            {return None;}
            leaf_attributes.push((key,value));
        }
        Some(DetachedPlaySvg{attributes,leaf_tag:role.into(),leaf_attributes})
    }

    fn local_image(node:dom_query::NodeRef<'_>,project:Option<&crate::Project>)->Option<String>{
        let src=node.attr("src")?;
        // The native exporter uses reserved project picture paths. Validate
        // the actual asset again after Code edits; never fetch remote URLs.
        let basename=src.strip_prefix("assets/")?;
        let (stem,ext)=basename.split_once('.')?;
        if stem.len()!=32 {return None;}
        let id=Uuid::parse_str(stem).ok()?;
        let asset=project?.pictures.get(&id)?;
        if !matches!((ext,asset.mime()),("png","image/png")|("jpg","image/jpeg"))
            ||asset.mime()=="image/png"&&asset.bytes().windows(4).any(|signature|signature==b"acTL")
        {return None;}
        Some(src.to_string())
    }

    fn scoped_values(properties: &BTreeMap<String, String>) -> bool {
        properties.iter().all(|(name, value)| {
            let value = value.to_ascii_lowercase();
            name != "all" && !name.starts_with("animation") && !name.starts_with("transition")
                && !name.starts_with("container") && !value.contains("url(") && !value.contains("attr(")
        })
    }

    fn children(
        node: dom_query::NodeRef<'_>, declarations: &BTreeMap<Uuid, BTreeMap<String, String>>,
        width: u32, depth: usize, remaining: &mut usize, project: Option<&crate::Project>,
    ) -> Option<(String,Vec<DetachedPlayChild>)> {
        if depth > 6 { return None; }
        let mut leading=String::new();
        let mut result:Vec<DetachedPlayChild>=Vec::new();
        for child in node.children_it(false) {
            if child.is_text(){
                let text=child.text();
                if !text.trim().is_empty(){return None;}
                if let Some(previous)=result.last_mut(){previous.trailing.push_str(&text);}
                else{leading.push_str(&text);}
                continue;
            }
            if !child.is_element(){continue;}
            *remaining = remaining.checked_sub(1)?;
            let tag=native_tag(child)?;
            if child.has_attr("hidden"){return None;}
            let id=crate::layer_index::layer_hook(&child).ok()??;
            let properties=declarations.get(&id)?;
            if !scoped_values(properties){return None;}
            let role=child.attr("data-d-kind")?;
            let mut attributes=Vec::new();
            let text=if matches!(role.as_ref(),"text"|"button"){
                let font=properties.get("font-family")?;
                if !portable_play_font(font){return None;}
                Some(child.text().to_string())
            }else{None};
            if role.as_ref()=="button"{attributes.push(("type".into(),"button".into()));}
            if role.as_ref()=="image"{
                attributes.push(("src".into(),local_image(child,project)?));
                if let Some(alt)=child.attr("alt"){attributes.push(("alt".into(),alt.to_string()));}
            }
            let svg=if matches!(role.as_ref(),"line"|"path"){
                Some(native_svg(child,role.as_ref())?)
            }else{None};
            let (child_leading,descendants)=if svg.is_some()||text.is_some(){(String::new(),Vec::new())}
                else{children(child,declarations,width,depth+1,remaining,project)?};
            result.push(DetachedPlayChild{
                tag,attributes,text,
                declarations:properties.iter().map(|(key,value)|
                    (key.clone(),recipient_value(value,width))).collect(),
                leading:child_leading,trailing:String::new(),children:descendants,svg,
            });
        }
        Some((leading,result))
    }

    if !code.layer_index().ok()?.get(root)?.native_swap_paint { return None; }
    let dom = dom_query::Document::from(code.html.as_str());
    let query = dom.select(&format!(r#"[data-d="{root}"],[data-desegnos-id="{root}"]"#));
    let [node] = query.nodes() else { return None; };
    if native_tag(*node)?.as_str()!="div" || !matches!(node.attr("data-d-kind").as_deref(),Some("box"|"group")){
        return None;
    }
    let declarations = crate::authored_geometry::detached_play_declarations(code, width);
    let (leading,children) = children(*node, &declarations, width, 0, &mut 64, project)?;
    let properties = declarations.get(&root)?;
    if !scoped_values(properties) { return None; }
    // Rebind the donor's responsive unit to the receiving artboard. Reset
    // broader paint families first; individual sides then win independently.
    let paint = [
        ("background",Some("transparent")),("background-color",None),("background-image",None),
        ("background-size",None),("background-position",None),("background-repeat",None),
        ("background-origin",None),("background-clip",None),
        ("border",Some("0 solid transparent")),("border-top",None),("border-right",None),
        ("border-bottom",None),("border-left",None),("border-width",None),
        ("border-style",None),("border-color",None),("border-radius",Some("0")),
        ("border-top-left-radius",None),("border-top-right-radius",None),
        ("border-bottom-left-radius",None),("border-bottom-right-radius",None),
        ("box-shadow",Some("none")),("opacity",Some("1")),
    ].into_iter().filter_map(|(key,fallback)| {
        let value = properties.get(key).map(|value| recipient_value(value,width))
            .or_else(|| fallback.map(str::to_owned))?;
        Some((key.to_owned(),value))
    }).collect();
    Some(DetachedNativePlay { paint, leading, children })
}

/// Distinguish an ordinary Swap from a migrated remote Swap whose attached
/// source can no longer be transferred. Never replace it with partial paint.
pub fn detached_native_play_swap(
    project: &crate::Project, target: Uuid, donor: Uuid,
) -> crate::Result<Option<DetachedNativePlay>> {
    let owner = project.layout_owner(target);
    let source = project.layout_owner(donor);
    if owner == source { return Ok(None); }
    let layout = |scope: Option<(Uuid,Uuid)>| {
        let (page,size)=scope?;
        project.page(page).ok()?.size(size)
    };
    let target_layout = layout(owner);
    let donor_layout = layout(source);
    let marked = |layout: Option<&crate::PageSize>, id| layout.and_then(crate::PageSize::document_source)
        .and_then(|code| code.layer_index().ok())
        .is_some_and(|index| index.get(id).is_some_and(|layer| layer.native_swap_paint));
    if !marked(target_layout,target) && !marked(donor_layout,donor) { return Ok(None); }
    let prepare = |layout: Option<&crate::PageSize>, id| {
        let layout=layout?;
        detached_native_play(layout.document_source()?,id,layout.width,Some(project))
    };
    prepare(target_layout,target).and_then(|_| prepare(donor_layout,donor)).map(Some)
        .ok_or_else(|| crate::Error(
            "Swap can’t copy this artwork from another layout. Its original appearance is unchanged.".into()
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detached_typography_retains_receiving_artboard_units_but_not_literal_pixels() {
        let root = Uuid::from_u128(42);
        let responsive = Uuid::from_u128(68);
        let fixed = Uuid::from_u128(69);
        let inherited = Uuid::from_u128(70);
        let relative = Uuid::from_u128(71);
        let code = SharedPageCode::new(crate::PageCode {
            html: format!(r#"<main><div data-d="{root}" data-d-kind="group" data-desegnos-native-swap-paint="box">
            <div data-d="{responsive}" data-d-kind="text">Responsive</div>
            <div data-d="{fixed}" data-d-kind="text">Literal</div>
            <div data-d="{inherited}" data-d-kind="text">Inherited</div>
            <div data-d="{relative}" data-d-kind="text">Relative</div></div></main>"#),
            css: format!(r#":root{{--desegnos-unit:calc(100cqw / 390);--direct:calc(16 * var(--desegnos-unit))}}
                [data-d="{root}"]{{background-color:#223344;font-family:sans-serif;--body:calc(28 * var(--desegnos-unit));font-size:var(--body);line-height:150%}}
                [data-d="{responsive}"]{{font-family:sans-serif;font-size:var(--direct);line-height:calc(20 * var(--desegnos-unit))}}
                [data-d="{fixed}"]{{font-family:sans-serif;font-size:16px;line-height:1.4}}
                [data-d="{inherited}"]{{--body:calc(40 * var(--desegnos-unit));font-size:inherit;line-height:inherit}}
                [data-d="{relative}"]{{font-size:125%;line-height:1.2em}}"#),
            js: String::new(),
        });
        let transfer = detached_native_play(&code, root, 390, None).unwrap();
        let text = |index: usize, property: &str| transfer.children[index].declarations.iter()
            .find(|(key, _)| key == property).unwrap().1.as_str();
        assert_eq!(text(0,"font-size"), "calc(16 * var(--desegnos-unit))");
        assert_eq!(text(0,"line-height"), "calc(20 * var(--desegnos-unit))");
        assert_eq!(text(1,"font-size"), "16px");
        assert_eq!(text(1,"line-height"), "1.4");
        assert_eq!(text(2,"font-size"), "calc(28 * var(--desegnos-unit))");
        assert_eq!(text(2,"line-height"), "calc(1.5 * (calc(28 * var(--desegnos-unit))))");
        assert_eq!(text(3,"font-size"), "calc(1.25 * (calc(28 * var(--desegnos-unit))))");
        assert_eq!(text(3,"line-height"), "calc(1.2 * (calc(1.25 * (calc(28 * var(--desegnos-unit))))))");
    }

    #[test]
    fn detached_paint_revalidates_live_source_and_resources() {
        let root = Uuid::from_u128(42);
        let child = Uuid::from_u128(68);
        let code = SharedPageCode::new(crate::PageCode {
            html: format!(r#"<main><div data-d="{root}" data-d-kind="group" data-desegnos-native-swap-paint="box">
            <div data-d="{child}" data-d-kind="box"></div></div></main>"#),
            css: format!(r#"[data-d="{root}"]{{background-color:#223344}}
                [data-d="{child}"]{{position:absolute;left:calc(8 * var(--desegnos-unit));width:60px;background:#36a576}}"#),
            js: String::new(),
        });
        let transfer = detached_native_play(&code,root,390,None).unwrap();
        assert_eq!(transfer.children.len(),1);
        assert!(transfer.children[0].declarations.iter().any(|(key,value)|
            key == "left" && value.contains("var(--desegnos-unit)")));

        for id in [root,child] {
            let mut edited = code.clone();
            edited.css.push_str(&format!(r#"[data-d="{id}"]{{background-image:url("asset.png")}}"#));
            assert!(detached_native_play(&edited,root,390,None).is_none());
        }
        let mut changed_child = code.clone();
        changed_child.html = changed_child.html.replace(
            &format!(r#"<div data-d="{child}" data-d-kind="box"></div>"#),
            &format!(r#"<input data-d="{child}" data-d-kind="input" value="ordinary control">"#),
        );
        assert!(detached_native_play(&changed_child,root,390,None).is_none());
        assert_eq!(code.layer_index().unwrap().document_order(),[root,child]);
    }
}
