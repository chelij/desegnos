use super::*;

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct DocumentIconOwnership{
    pub fill:bool,
    pub stroke:bool,
    pub width:bool,
}
fn icon_root<'a>(doc:&'a Document,id:Uuid)->Result<Option<NodeRef<'a>>>{
    Ok(layer(doc,id)?.filter(|node| {
        if !is_tag(node, "svg") {
            return false;
        }
        if node.attr("data-d-icon").is_some_and(|v| v.starts_with("lucide:")) {
            return true;
        }
        !node.has_attr("data-d-compound")
            && !node.has_attr("data-d-vector")
            && !node.has_attr("data-d-shape")
            && !matches!(
                node.attr("data-d-kind").as_deref(),
                Some("path" | "line" | "polygon" | "star")
            )
            && !node
                .descendants_it()
                .any(|child| child.has_attr("data-d") || child.has_attr("data-desegnos-id"))
    }))
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum LeafPaint {
    None,
    Color(String),
    Uneditable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SvgChannelAnalysis {
    AllNone {
        has_explicit_child_none: bool,
        css_controlled: bool,
    },
    Uniform {
        color: String,
        css_controlled: bool,
        has_child_attrs: bool,
        uses_current_color: bool,
    },
    Mixed,
}

fn is_svg_paintable_leaf(node: &NodeRef<'_>) -> bool {
    let Some(name) = node.node_name() else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if !matches!(
        lower.as_str(),
        "path" | "circle" | "ellipse" | "rect" | "polygon" | "polyline" | "line" | "text"
    ) {
        return false;
    }
    !node.ancestors_it(None).any(|anc| {
        anc.node_name().is_some_and(|n| {
            matches!(
                n.to_ascii_lowercase().as_str(),
                "defs" | "clippath" | "mask" | "symbol" | "lineargradient" | "radialgradient" | "pattern"
            )
        })
    })
}

fn parse_inline_style_prop(node: &NodeRef<'_>, prop: &str) -> Option<String> {
    let style_attr = node.attr("style")?;
    let mut found = None;
    for (k, v) in crate::page_code::parse_declarations(&style_attr) {
        if k.eq_ignore_ascii_case(prop) {
            found = Some(crate::css_ast::strip_css_important(&v).trim().to_owned());
        }
    }
    found
}

fn css_rule_prop_for_node(
    doc: &Document,
    css_ast: &crate::css_ast::CssDocument,
    node: NodeRef<'_>,
    prop: &str,
) -> Option<(String, bool)> {
    let mut best: Option<((bool, u32, usize), String)> = None;
    for (order, rule) in css_ast.rules.iter().enumerate() {
        let Some(decl) = rule
            .declarations
            .iter()
            .rev()
            .find(|d| d.property.eq_ignore_ascii_case(prop))
        else {
            continue;
        };
        let mut matched_spec: Option<u32> = None;
        for arm in &rule.selectors {
            if !arm.states.is_empty() || arm.has_non_base_pseudo {
                continue;
            }
            if let Ok(matcher) = dom_query::Matcher::new(&arm.base_selector)
                && doc
                    .select_matcher(&matcher)
                    .nodes()
                    .iter()
                    .any(|n| n.id == node.id)
            {
                let spec = arm.specificity;
                let packed = (spec.0 as u32) << 20 | (spec.1 as u32) << 10 | (spec.2 as u32);
                matched_spec = Some(matched_spec.map_or(packed, |cur| cur.max(packed)));
            }
        }
        if let Some(spec) = matched_spec {
            let key = (decl.important, spec, order);
            if best.as_ref().is_none_or(|(k, _)| key >= *k) {
                best = Some((
                    key,
                    crate::css_ast::strip_css_important(&decl.value)
                        .trim()
                        .to_owned(),
                ));
            }
        }
    }
    best.map(|((imp, _, _), val)| (val, imp))
}

fn effective_svg_color_for_node(
    doc: &Document,
    css_ast: &crate::css_ast::CssDocument,
    node: NodeRef<'_>,
    root: NodeRef<'_>,
) -> String {
    let mut cur = Some(node);
    while let Some(n) = cur {
        let raw = parse_inline_style_prop(&n, "color")
            .or_else(|| css_rule_prop_for_node(doc, css_ast, n, "color").map(|(v, _)| v))
            .or_else(|| n.attr("color").map(|v| v.trim().to_owned()));
        if let Some(raw) = raw {
            let trimmed = raw.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case("inherit")
                && !trimmed.eq_ignore_ascii_case("currentcolor")
            {
                if let Some(Some(hex)) = crate::authored_geometry::parse_css_color(trimmed) {
                    return hex.to_ascii_lowercase();
                }
                return trimmed.to_ascii_lowercase();
            }
        }
        if n.id == root.id {
            break;
        }
        cur = n.parent();
    }
    "#000000".to_owned()
}

fn resolve_svg_leaf_channel(
    doc: &Document,
    css_ast: &crate::css_ast::CssDocument,
    leaf: NodeRef<'_>,
    root: NodeRef<'_>,
    channel: &str,
) -> (LeafPaint, bool, bool) {
    let mut cur = Some(leaf);
    let mut raw_found: Option<(String, bool)> = None;
    while let Some(n) = cur {
        if let Some(v) = parse_inline_style_prop(&n, channel)
            && !v.eq_ignore_ascii_case("inherit")
        {
            raw_found = Some((v, true));
            break;
        }
        if let Some((v, _)) = css_rule_prop_for_node(doc, css_ast, n, channel)
            && !v.eq_ignore_ascii_case("inherit")
        {
            raw_found = Some((v, true));
            break;
        }
        if let Some(v) = n.attr(channel) {
            let trimmed = v.trim();
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("inherit") {
                raw_found = Some((trimmed.to_owned(), false));
                break;
            }
        }
        if n.id == root.id {
            break;
        }
        cur = n.parent();
    }
    let Some((raw, from_css)) = raw_found else {
        return if channel == "fill" {
            (LeafPaint::Color("#000000".to_owned()), false, false)
        } else {
            (LeafPaint::None, false, false)
        };
    };
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == "none" || lower == "transparent" {
        return (LeafPaint::None, from_css, false);
    }
    if lower == "currentcolor" {
        let resolved = effective_svg_color_for_node(doc, css_ast, leaf, root);
        return (LeafPaint::Color(resolved), from_css, true);
    }
    if lower.starts_with("url(") || lower.contains("var(") {
        return (LeafPaint::Uneditable, from_css, false);
    }
    if let Some(Some(hex)) = crate::authored_geometry::parse_css_color(&raw) {
        return (LeafPaint::Color(hex.to_ascii_lowercase()), from_css, false);
    }
    (LeafPaint::Uneditable, from_css, false)
}

fn analyze_svg_channel(
    code: &PageCode,
    doc: &Document,
    root: NodeRef<'_>,
    channel: &str,
) -> SvgChannelAnalysis {
    let mut combined_css = code.css.clone();
    if let Some(inline_css) = crate::authored_geometry::inline_style_css(&code.html) {
        combined_css.push('\n');
        combined_css.push_str(&inline_css);
    }
    let css_ast = crate::css_ast::CssDocument::parse(&combined_css);
    let leaves: Vec<NodeRef<'_>> = root
        .descendants_it()
        .filter(|n| n.is_element() && n.id != root.id && is_svg_paintable_leaf(n))
        .collect();
    if leaves.is_empty() {
        let (paint, from_css, via_cc) = resolve_svg_leaf_channel(doc, &css_ast, root, root, channel);
        return match paint {
            LeafPaint::None => SvgChannelAnalysis::AllNone {
                has_explicit_child_none: false,
                css_controlled: from_css,
            },
            LeafPaint::Color(color) => SvgChannelAnalysis::Uniform {
                color,
                css_controlled: from_css,
                has_child_attrs: false,
                uses_current_color: via_cc,
            },
            LeafPaint::Uneditable => SvgChannelAnalysis::Mixed,
        };
    }

    let mut distinct_color: Option<String> = None;
    let mut any_none = false;
    let mut any_css = false;
    let mut any_current_color = false;
    let mut any_explicit_child_attr = false;
    let mut any_explicit_child_none = false;
    let mut any_explicit_child_color = false;
    for &leaf in &leaves {
        if let Some(raw_attr) = leaf.attr(channel) {
            any_explicit_child_attr = true;
            let lower = raw_attr.trim().to_ascii_lowercase();
            if lower == "none" || lower == "transparent" {
                any_explicit_child_none = true;
            } else {
                any_explicit_child_color = true;
            }
        }
        let (paint, from_css, via_cc) =
            resolve_svg_leaf_channel(doc, &css_ast, leaf, root, channel);
        any_css |= from_css;
        any_current_color |= via_cc;
        match paint {
            LeafPaint::Uneditable => return SvgChannelAnalysis::Mixed,
            LeafPaint::None => {
                any_none = true;
            }
            LeafPaint::Color(hex) => match &distinct_color {
                None => distinct_color = Some(hex),
                Some(prev) if prev == &hex => {}
                Some(_) => return SvgChannelAnalysis::Mixed,
            },
        }
    }
    let is_lucide = root
        .attr("data-d-icon")
        .is_some_and(|v| v.starts_with("lucide:"));
    match distinct_color {
        None => SvgChannelAnalysis::AllNone {
            has_explicit_child_none: any_explicit_child_none,
            css_controlled: any_css,
        },
        Some(color) => {
            let _ = (any_none, any_explicit_child_color, is_lucide);
            SvgChannelAnalysis::Uniform {
                color,
                css_controlled: any_css,
                has_child_attrs: any_explicit_child_attr,
                uses_current_color: any_current_color,
            }
        }
    }
}

fn ownership(code:&PageCode,doc:&Document,root:NodeRef<'_>)->DocumentIconOwnership{
    let is_lucide = root
        .attr("data-d-icon")
        .is_some_and(|v| v.starts_with("lucide:"));
    let mut nodes=vec![root];
    nodes.extend(root.descendants_it().filter(|node|node.is_element()));
    let author=stroke::svg_owned_properties_for_nodes(code,doc,&nodes);
    let all=author.contains("all");
    if is_lucide {
        let dots=nodes.iter().skip(1).any(|node|node.attr("fill").as_deref()==Some("currentColor"));
        return DocumentIconOwnership{
            fill:all||author.contains("fill"),
            stroke:all||author.contains("stroke")||(dots&&author.contains("color")),
            width:all||author.contains("stroke-width")||nodes.iter().skip(1).any(|n|n.has_attr("stroke-width")),
        };
    }
    let fill_analysis = analyze_svg_channel(code, doc, root, "fill");
    let stroke_analysis = analyze_svg_channel(code, doc, root, "stroke");
    DocumentIconOwnership{
        fill: all || matches!(fill_analysis, SvgChannelAnalysis::Mixed),
        stroke: all || matches!(stroke_analysis, SvgChannelAnalysis::Mixed),
        width: all || author.contains("stroke-width") || nodes.iter().skip(1).any(|n|n.has_attr("stroke-width")),
    }
}
pub fn document_icon_ownership(code:&PageCode,id:Uuid)->Option<DocumentIconOwnership>{
    if !code.html.contains("<svg") && !code.html.contains("<SVG") {
        return None;
    }
    let doc=crate::page_code::cached_dom_for_html(code.html.as_str());
    let root=icon_root(&doc,id).ok().flatten()?;
    Some(ownership(code,&doc,root))
}

pub(crate) fn document_icon_uniform_paint(
    code: &PageCode,
    id: Uuid,
) -> Option<(Option<String>, Option<String>)> {
    if !code.html.contains("<svg") && !code.html.contains("<SVG") {
        return None;
    }
    let doc = crate::page_code::cached_dom_for_html(code.html.as_str());
    let root = icon_root(&doc, id).ok().flatten()?;
    let is_lucide = root
        .attr("data-d-icon")
        .is_some_and(|v| v.starts_with("lucide:"));
    if is_lucide {
        return None;
    }
    let read = |channel: &str| match analyze_svg_channel(code, &doc, root, channel) {
        SvgChannelAnalysis::Uniform { color, .. } => Some(color),
        SvgChannelAnalysis::AllNone { .. } | SvgChannelAnalysis::Mixed => None,
    };
    Some((read("fill"), read("stroke")))
}

pub fn insert_document_icon(code:&PageCode,id:Uuid,slug:&str,rect:Rect,stroke:&str)->Result<PageCode>{
    crate::elements::validate_element_rect(&rect)?;
    let icon=crate::lucide_icon(slug).ok_or_else(||Error("Choose a bundled UI icon.".into()))?;
    let doc=Document::from(code.html.as_str());
    crate::validation::ensure(!id.is_nil()&&layer(&doc,id)?.is_none(),"This icon layer ID is already used.")?;
    validate_svg_paint(stroke)?;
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
    let ink=if key=="stroke"{
        Some(if value!="none"{value}else if prior_fill!="none"{prior_fill.as_str()}else{"transparent"})
    }else if key=="fill"&&prior_stroke=="none"{Some(if value!="none"{value}else{"transparent"})}else{None};
    if let Some(ink)=ink{edits.push(("color",Some(ink)));}
    let mut updated=code.clone();
    let is_lucide = root
        .attr("data-d-icon")
        .is_some_and(|v| v.starts_with("lucide:"));
    let apply_css_svg_paint = |base_code: &PageCode, prop: &str, val: &str| -> Result<PageCode> {
        let prefix = crate::css_ast::managed_selector_prefix(&base_code.html, id);
        let base_sel = format!("{prefix}{id}{}", crate::page_code::SVG_PAINT_LEAF_SUFFIX);
        let hi_sel = format!("{base_sel}:not(#_):not(#_):not(#_)");
        let expected_hex = crate::authored_geometry::parse_css_color(val)
            .flatten()
            .map(|h| h.to_ascii_lowercase());
        let matches_target = |cand: &PageCode| -> bool {
            let cand_doc = Document::from(cand.html.as_str());
            let Some(cand_root) = icon_root(&cand_doc, id).ok().flatten() else {
                return false;
            };
            match analyze_svg_channel(cand, &cand_doc, cand_root, prop) {
                SvgChannelAnalysis::AllNone { .. } => {
                    val.eq_ignore_ascii_case("none") || val.eq_ignore_ascii_case("transparent")
                }
                SvgChannelAnalysis::Uniform { color, .. } => {
                    expected_hex.as_deref() == Some(color.as_str())
                }
                SvgChannelAnalysis::Mixed => false,
            }
        };
        let mut clear = std::collections::BTreeMap::new();
        clear.insert(prop.to_owned(), None);
        let cleaned = crate::patch_managed_css(
            &crate::patch_managed_css(&base_code.css, &base_sel, None, &clear),
            &hi_sel,
            None,
            &clear,
        );
        for (sel, css_val) in [
            (&base_sel, val.to_owned()),
            (&base_sel, format!("{val} !important")),
            (&hi_sel, format!("{val} !important")),
        ] {
            let mut patch = std::collections::BTreeMap::new();
            patch.insert(prop.to_owned(), Some(css_val));
            let mut cand = base_code.clone();
            cand.css = crate::patch_managed_css(&cleaned, sel, None, &patch);
            if matches_target(&cand) {
                return Ok(cand);
            }
        }
        Err(Error(format!(
            "A stronger CSS rule controls this SVG's {prop}. Edit it in Code."
        )))
    };
    if !is_lucide && matches!(key, "fill" | "stroke") {
        let analysis = analyze_svg_channel(code, &doc, root, key);
        match analysis {
            SvgChannelAnalysis::Uniform {
                css_controlled,
                has_child_attrs,
                uses_current_color,
                ..
            } => {
                if css_controlled {
                    return apply_css_svg_paint(code, key, value);
                }
                if has_child_attrs {
                    let mut html = code.html.clone();
                    let children_to_patch: Vec<NodeRef<'_>> = root
                        .descendants_it()
                        .filter(|n| {
                            n.is_element()
                                && n.id != root.id
                                && is_svg_paintable_leaf(n)
                                && n.has_attr(key)
                        })
                        .collect();
                    for child in children_to_patch {
                        let scope = layer_range(&html, id)?;
                        html = patch_svg_attrs(&html, scope, &doc, child, None, &[(key, Some(value))])?;
                    }
                    if root.has_attr(key) || (uses_current_color && root.has_attr("color")) {
                        let scope = layer_range(&html, id)?;
                        html = patch_svg_attrs(&html, scope, &doc, root, None, &edits)?;
                    }
                    updated.html = html;
                    return Ok(updated);
                }
                if uses_current_color {
                    let scope = layer_range(&code.html, id)?;
                    let cc_edits = vec![(key, Some(value)), ("color", Some(if value == "none" { "transparent" } else { value }))];
                    updated.html = patch_svg_attrs(&code.html, scope, &doc, root, None, &cc_edits)?;
                    return Ok(updated);
                }
            }
            SvgChannelAnalysis::AllNone {
                has_explicit_child_none,
                css_controlled,
            } => {
                if css_controlled {
                    return apply_css_svg_paint(code, key, value);
                }
                if has_explicit_child_none {
                    let mut html = code.html.clone();
                    let children_to_patch: Vec<NodeRef<'_>> = root
                        .descendants_it()
                        .filter(|n| {
                            n.is_element()
                                && n.id != root.id
                                && is_svg_paintable_leaf(n)
                                && n.has_attr(key)
                        })
                        .collect();
                    for child in children_to_patch {
                        let scope = layer_range(&html, id)?;
                        html = patch_svg_attrs(&html, scope, &doc, child, None, &[(key, Some(value))])?;
                    }
                    if root.has_attr(key) {
                        let scope = layer_range(&html, id)?;
                        html = patch_svg_attrs(&html, scope, &doc, root, None, &edits)?;
                    }
                    updated.html = html;
                    return Ok(updated);
                }
            }
            SvgChannelAnalysis::Mixed => {}
        }
    }
    updated.html=patch_svg_attrs(&code.html,layer_range(&code.html,id)?,&doc,root,None,&edits)?;
    Ok(updated)
}
