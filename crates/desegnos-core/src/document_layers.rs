use crate::{Element, ElementKind, ElementLayout, LayerIndex, Page, PageSize, Project, Rect};
use uuid::Uuid;

pub fn editor_layout_elements(project: &Project, page: &Page, size: Uuid) -> Vec<Element> {
    let Some(layout) = page.size(size) else { return vec![] };
    let Some(code) = layout.document_source() else {
        return crate::resolve_layout_elements(project, page, size);
    };
    let Ok(index) = code.layer_index() else { return vec![] };
    let components = crate::DocumentComponentIndex::from_code(project, code).ok();
    let width = f64::from(layout.width);
    let base_fills = crate::CascadeLens::document_base_fills(code, width);
    let lens = crate::CascadeLens::for_project(project, code, width);
    let mut projected: Vec<_> = index.roots().iter().copied()
        .filter(|&id| index.editor_parent(id).is_none())
        .filter_map(|id| read_layer(project, layout, code, &index, id, &base_fills, &lens)).collect();
    fn attach_bindings(nodes: &mut [Element], components: &crate::DocumentComponentIndex) {
        for node in nodes {
            if let Some(instance) = components.instance(node.id) {
                node.link = Some(instance.definition);
                node.meta.component_overrides = instance.overrides.clone();
            }
            attach_bindings(&mut node.children, components);
        }
    }
    if let Some(components) = components { attach_bindings(&mut projected, &components); }
    insert_recovered_children(project, layout, code, None, &mut projected);
    projected
}

pub fn with_editor_layout_elements<R>(
    project: &Project, page: &Page, size: Uuid, read: impl FnOnce(&[Element]) -> R,
) -> R {
    match page.size(size).map(PageSize::artwork) {
        Some(crate::LayoutArtwork::Document(_)) => read(&editor_layout_elements(project,page,size)),
        Some(crate::LayoutArtwork::Compatibility { roots, .. }) => read(roots),
        None => read(&[]),
    }
}

fn insert_recovered_children(
    project: &Project, layout: &PageSize, code: &crate::SharedPageCode,
    parent: Option<Uuid>, children: &mut Vec<Element>,
) {
    let mut dormant: Vec<_> = code.dormant_layers().iter()
        .filter(|(_, source)| source.parent == parent).collect();
    dormant.sort_by_key(|(_, source)| source.order);
    for (&id, source) in dormant {
        if let Some(layer) = read_dormant_layer(project, layout, source, id) {
            children.insert(source.order.min(children.len()), layer);
        }
    }
}

pub(crate) fn parse_transform_rotation_deg(raw: &str) -> Option<f64> {
    let lower = raw.to_ascii_lowercase();
    let mut sum = 0.0_f64;
    let mut found_rot = false;
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && bytes[i] != b'(' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let fn_name = lower[name_start..i].trim();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'(' {
            i += 1;
            continue;
        }
        let mut depth = 1usize;
        let arg_start = i + 1;
        i += 1;
        while i < bytes.len() && depth > 0 {
            if bytes[i] == b'(' {
                depth += 1;
            } else if bytes[i] == b')' {
                depth -= 1;
            }
            i += 1;
        }
        if depth != 0 {
            break;
        }
        let arg = raw[arg_start..i - 1].trim();
        if matches!(fn_name, "rotate" | "rotatez")
            && let Some(deg) = crate::authored_geometry::parse_css_angle_deg(arg)
        {
            sum += deg;
            found_rot = true;
        }
    }
    if found_rot {
        return Some(sum);
    }
    if let Some(idx) = lower.find("matrix(")
        && let Some(end) = raw[idx + "matrix(".len()..].find(')')
    {
        let args: Vec<f64> = raw[idx + "matrix(".len()..idx + "matrix(".len() + end]
            .split(',')
            .filter_map(|s| s.trim().parse::<f64>().ok())
            .collect();
        if args.len() == 6 && args.iter().all(|v| v.is_finite()) {
            let deg = args[1].atan2(args[0]).to_degrees();
            if deg.is_finite() {
                return Some(deg);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_transform_rotation_deg_handles_rotate_and_matrix() {
        assert!((parse_transform_rotation_deg("rotate(30deg)").unwrap() - 30.0).abs() < 1e-6);
        let rad = 45.0_f64.to_radians();
        let mat = format!(
            "matrix({:.8},{:.8},{:.8},{:.8},0.00000,0.00000)",
            rad.cos(),
            rad.sin(),
            -rad.sin(),
            rad.cos()
        );
        assert!((parse_transform_rotation_deg(&mat).unwrap() - 45.0).abs() < 1e-4);
        assert_eq!(parse_transform_rotation_deg("none"), None);
    }
}

pub fn document_layer_projection(project: &Project, page: Uuid, size: Uuid, id: Uuid) -> crate::Result<Element> {
    let layout = project.page(page)?.size(size)
        .filter(|layout| layout.document_source().is_some())
        .ok_or_else(|| crate::Error("This layout does not have document artwork.".into()))?;
    editor_document_layer(project, layout, id)
}

pub(crate) fn editor_document_layer(project: &Project, layout: &PageSize, id: Uuid) -> Result<Element, crate::Error> {
    let code = layout.document_source()
        .ok_or_else(|| crate::Error("This layout has no document.".into()))?;
    let index = code.layer_index()?;
    let width = f64::from(layout.width);
    let base_fills = crate::CascadeLens::document_base_fills(code, width);
    let lens = crate::CascadeLens::for_project(project, code, width);
    read_layer(project, layout, code, &index, id, &base_fills, &lens)
        .or_else(|| code.dormant_layers().values().find_map(|source| read_dormant_layer(project, layout, source, id)))
        .ok_or_else(|| crate::Error("This layer no longer exists in the selected layout.".into()))
}

fn read_dormant_layer(
    project: &Project, layout: &PageSize, source: &crate::DormantLayerSource, id: Uuid,
) -> Option<Element> {
    let fragment = crate::SharedPageCode::new(crate::PageCode {
        html: source.html.clone(), css: source.css.clone(), js: String::new(),
    });
    let index = fragment.layer_index().ok()?;
    let width = f64::from(layout.width);
    let base_fills = crate::CascadeLens::document_base_fills(&fragment, width);
    let lens = crate::CascadeLens::for_project(project, &fragment, width);
    let mut layer = read_layer(project, layout, &fragment, &index, id, &base_fills, &lens)?;
    layer.visible = false;
    Some(layer)
}

fn read_layer(
    project: &Project, layout: &PageSize, code: &crate::SharedPageCode, index: &LayerIndex, id: Uuid,
    base_fills: &std::collections::BTreeMap<Uuid, crate::document_fills::BaseFillProjection>,
    lens: &crate::CascadeLens<'_>,
) -> Option<Element> {
    let layer = index.get(id)?;
    let kind = match (layer.editor_kind.as_deref(), layer.tag.as_str()) {
        (Some("ellipse"), _) => ElementKind::Ellipse,
        (Some("line"), _) => ElementKind::Line,
        (Some("path"), _) => layer.compound_vector.then(||crate::document_compound_paths(code,id).ok().flatten()).flatten().and_then(|p|p.into_iter().next()).or_else(||crate::document_vector_path(code, id, crate::DocumentVector::Pen).ok().flatten()).map_or(ElementKind::Box, |path| ElementKind::Path { path }),
        (Some("button"), _) => ElementKind::Button,
        (Some("link"), _) => ElementKind::Link,
        (Some("image"), _) => ElementKind::Image,
        (Some("checkbox"), _) => ElementKind::Checkbox,
        (Some("radio"), _) => ElementKind::Radio,
        (Some("input"), _) => ElementKind::Input {
            input_type:crate::InputType::from_html_keyword(layer.input_type.as_deref().unwrap_or("text")),
        },
        (Some("select"), _) => ElementKind::Select { options:layer.options.clone() },
        (Some("textarea"), _) => ElementKind::Textarea,
        (Some("audio"), _) if layer.owned_media.as_deref() == Some("audio") => ElementKind::Audio,
        (Some("video"), _) if layer.owned_media.as_deref() == Some("video") => ElementKind::Video,
        (Some("embed"), _) if layer.direct_remote_embed || layer.inline_sandboxed_embed => ElementKind::Embed,
        (Some("code"), _) | (_, "pre") if layer.code_language.is_some() => ElementKind::Code {
            language:layer.code_language.clone()?,
            source:layer.text.clone(),
        },
        (Some("group"), _) if !layer.mask_frame && layer.children.is_empty() && index.logical_members(id).is_none()
            && !code.dormant_layers().values().any(|dormant| dormant.parent == Some(id)) => {
            ElementKind::Box
        }
        (Some("group" | "stack" | "grid"), _) => ElementKind::Group,
        (Some("text"), _) => ElementKind::Text,
        (_, _) if !layer.children.is_empty() => ElementKind::Box,
        (_, "img") => ElementKind::Image,
        (_, "picture") if layer.image_source.is_some() => ElementKind::Image,
        (_, "a") => ElementKind::Link,
        (_, "button") => ElementKind::Button,
        (_, "input") => match layer.input_type.as_deref() {
            Some("checkbox") => ElementKind::Checkbox,
            Some("radio") => ElementKind::Radio,
            other => ElementKind::Input { input_type: crate::InputType::from_html_keyword(other.unwrap_or("text")) },
        },
        (_, "select") => ElementKind::Select { options: layer.options.clone() },
        (_, "textarea") => ElementKind::Textarea,
        (_, "video") => ElementKind::Video,
        (_, "audio") => ElementKind::Audio,
        (_, "iframe") => ElementKind::Embed,
        (_, "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "span" | "label") => ElementKind::Text,
        _ => ElementKind::Box,
    };
    let rect = Rect { x: 0., y: 0., width: 0., height: 0. };
    let mut element = crate::empty_element(kind, rect);
    element.id = id;
    element.style.fill = None;
    element.name = layer.name.clone();
    element.text = layer.text.clone();
    element.url = layer.embed_page.and_then(|id| project.page(id).ok()).map(|page| page.path.clone())
        .or_else(|| layer.url.clone());
    element.meta.alt_text = layer.alt_text.clone();
    element.meta.document_icon = layer.ui_icon
        || (layer.tag == "svg"
            && layer.children.is_empty()
            && !layer.compound_vector
            && !matches!(element.kind, ElementKind::Path { .. } | ElementKind::Line));
    element.meta.document_compound=layer.compound_vector;
    element.meta.document_parametric=layer.parametric_shape.as_deref().and_then(|value|serde_json::from_str(value).ok());
    element.meta.link_new_tab = layer.link_new_tab;
    element.meta.html_tag = crate::elements::valid_semantic_html_tag(&layer.tag).map(str::to_owned);
    if let Some(notes) = project.document_layer_notes.get(&layout.id).and_then(|notes| notes.get(&id)) {
        element.meta.requests = notes.requests.clone();
        element.meta.context = notes.context.clone();
        element.meta.image_source = notes.image_source.clone();
    }
    element.locked = layer.editor_locked == Some(true);
    element.visible = !layer.html_hidden;
    element.meta.aspect_ratio_locked = layer.aspect_ratio_locked;
    if layer.virtual_group {
        element.children = index.logical_members(id).unwrap_or(&layer.children).iter().copied()
            .filter(|&child| index.editor_parent(child) == Some(id))
            .filter_map(|child| read_layer(project, layout, code, index, child, base_fills, lens)).collect();
        return Some(element);
    }
    element.image = layer.image_source.as_deref().and_then(|src| {
        let filename = src.split(['?', '#']).next()?.rsplit('/').next()?;
        let (stem, _) = filename.rsplit_once('.')?;
        Uuid::parse_str(stem).ok().filter(|&picture| project.has_picture(picture))
    });
    let width = f64::from(layout.width);
    let rotate_prop = lens
        .get(id, crate::CascadeState::Default, "rotate")
        .and_then(|d| crate::authored_geometry::parse_css_angle_deg(&d.resolved_value))
        .unwrap_or(0.);
    let transform_rot = lens
        .get(id, crate::CascadeState::Default, "transform")
        .and_then(|d| parse_transform_rotation_deg(&d.resolved_value))
        .unwrap_or(0.);
    element.rotation = if (rotate_prop + transform_rot).is_finite() {
        rotate_prop + transform_rot
    } else {
        0.
    };
    element.style = crate::resolve_element_style_from_shared_code_for_width(
        code, id, &element.style, width,
    );
    let stroke_base = layer
        .stroke_box_align
        .then(|| crate::document_box_stroke_base(code, id))
        .flatten();
    if let Some(ref base) = stroke_base {
        let underlying = crate::resolve_element_style_from_shared_code_for_width(
            base,
            id,
            &element.style,
            width,
        );
        element.style.stroke = underlying.stroke;
        element.style.references.stroke = underlying.references.stroke;
        let base_lens = crate::CascadeLens::from_shared(base, width);
        let sides = crate::resolve_border_sides_from_cascade(&base_lens, id);
        element.meta.border_line_style = crate::classify_border_line_style(&sides);
    } else {
        let sides = crate::resolve_border_sides_from_cascade(lens, id);
        element.meta.border_line_style = crate::classify_border_line_style(&sides);
    }
    if let Some(projection)=base_fills.get(&id){projection.apply(&mut element.style);}
    if element.meta.document_icon {
        let contexts=code.cached_vector_paint_contexts(width);
        if let Some(context)=contexts.get(&id){
            for (key,paint,pin) in [("fill",&mut element.style.fill,&mut element.style.references.fill),
                ("stroke",&mut element.style.stroke.color,&mut element.style.references.stroke)]{
                if let Some(value)=context.bindings.get(key){
                    *pin=crate::authored_geometry::parse_colour_var(&value.raw);
                    *paint=crate::authored_geometry::parse_css_color(&value.resolved).flatten()
                        .or_else(||pin.and_then(|id|project.styles.colours.iter().find(|c|c.id==id).map(|c|c.value.clone())));
                }
            }
            element.style.stroke.width=context.bindings.get("stroke-width").and_then(|value|value.resolved.trim().trim_end_matches("px").parse::<f64>().ok())
                .filter(|n|n.is_finite()&&*n>=0.).unwrap_or(0.);
        }
        if let Some((uniform_fill, uniform_stroke)) = crate::document_vector::document_icon_uniform_paint(code, id) {
            if element.style.fill.is_none() && let Some(fill) = uniform_fill {
                element.style.references.fill = crate::authored_geometry::parse_colour_var(&fill);
                element.style.fill = crate::authored_geometry::parse_css_color(&fill)
                    .flatten()
                    .or(Some(fill));
            }
            if element.style.stroke.color.is_none() && let Some(stroke) = uniform_stroke {
                element.style.references.stroke = crate::authored_geometry::parse_colour_var(&stroke);
                element.style.stroke.color = crate::authored_geometry::parse_css_color(&stroke)
                    .flatten()
                    .or(Some(stroke));
            }
        }
    }else if matches!(element.kind, ElementKind::Path { .. } | ElementKind::Line)
        && let Ok(Some(paint)) = crate::document_pen_paint(code, id)
    {
        let reference=crate::authored_geometry::parse_colour_var;
        let contexts=code.cached_vector_paint_contexts(width);
        let context=contexts.get(&id);
        let resolve=|raw:&str| {
            let value=context.map_or_else(||raw.to_owned(),|c|crate::authored_geometry::resolve_css_vars(raw,&c.vars));
            if value.eq_ignore_ascii_case("currentcolor"){
                context.and_then(|c|c.vars.get("color")).cloned().unwrap_or_else(||"black".into())
            }else{value}
        };
        if let Some(fill) = paint.fill.as_deref() {
            element.style.references.fill = reference(fill);
            element.style.fill = crate::authored_geometry::parse_css_color(&resolve(fill)).flatten();
        }
        let binding=|prop:&str,raw:Option<&str>| {
            if let Some(context)=context.filter(|c|!c.managed_align)
                && let Some(value)=context.bindings.get(prop){
                return Some((value.raw.clone(),value.resolved.clone()));
            }
            raw.map(|raw|(raw.to_owned(),resolve(raw)))
        };
        if let Some((raw,computed))=binding("stroke",paint.stroke.as_deref()){
            element.style.references.stroke=reference(&raw);
            element.style.stroke.color=crate::authored_geometry::parse_css_color(&computed).flatten()
                .or_else(||element.style.references.stroke.and_then(|id|project.styles.colours.iter().find(|c|c.id==id).map(|c|c.value.clone())));
        }
        if let Some((_,computed))=binding("stroke-width",paint.stroke_width.as_deref()){
            element.style.stroke.width=computed.trim().trim_end_matches("px").parse::<f64>().ok().filter(|n|n.is_finite()).unwrap_or(0.).max(0.);
        }
        let style=context.and_then(|c|c.bindings.get("stroke-dasharray")).map(|dash|{
            if dash.resolved.eq_ignore_ascii_case("none"){"solid"}
            else if dash.resolved.split([',',' ']).next().and_then(|v|v.parse::<f64>().ok())==Some(0.)
                && context.and_then(|c|c.bindings.get("stroke-linecap")).is_some_and(|cap|cap.resolved=="round"){"dotted"}
            else{"dashed"}
        }).unwrap_or(&paint.line_style);
        element.style.stroke.style=crate::StrokeStyle::parse(style).unwrap_or_default();
    }
    let filter = crate::resolve_element_css_property_from_shared_code_for_width(
        code, id, "filter", width,
    ).unwrap_or_default();
    if let Some((filter, pin)) = crate::document_effects::read_document_filter(project, &code.html, id, &filter) {
        element.style.color_filter = Some(filter);
        element.style.references.tint = pin;
    }
    if let Some(scale) = crate::resolve_element_css_property_from_shared_code_for_width(
        code, id, "scale", width,
    ) {
        let mut axes = scale.split_ascii_whitespace().filter_map(|value| value.parse::<f64>().ok());
        if let Some(x) = axes.next() {
            element.style.flip_x = x < 0.;
            element.style.flip_y = axes.next().unwrap_or(x) < 0.;
        }
    }
    if code.css.contains(&format!("#d-clip-{id}")) {
        element.style.clip_path = crate::document_vector_path(code, id, crate::DocumentVector::Clip).ok().flatten();
    }
    if element.kind.holds_children() {
        element.layout = crate::resolve_element_layout_from_shared_code_for_width(
            code, id, &element.style, &ElementLayout::Free, width,
        );
    }
    element.children = index.logical_members(id).unwrap_or(&layer.children).iter().copied()
        .filter(|&child| index.editor_parent(child) == Some(id))
        .filter_map(|child| read_layer(project, layout, code, index, child, base_fills, lens)).collect();
    if !code.dormant_layers().is_empty() {
        insert_recovered_children(project, layout, code, Some(id), &mut element.children);
    }
    Some(element)
}

pub(crate) fn detach_boundary_artwork(
    code: &mut crate::PageCode, selected: &std::collections::BTreeSet<Uuid>,
) -> crate::Result<()> {
    use dom_query::NodeRef;
    use std::collections::HashSet;
    let doc = dom_query::Document::from(code.html.as_str());
    if !selected.is_empty() {
        let mut ancestors = HashSet::new();
        let mut keep_entire_subtree = HashSet::new();
        let mut seen = std::collections::BTreeSet::new();
        for node in doc.select("body [data-d],body [data-desegnos-id]").nodes() {
            if let Some(id) = crate::layer_index::layer_hook(node)?
                && selected.contains(&id)
            {
                seen.insert(id);
                keep_entire_subtree.insert(node.id);
                ancestors.extend(node.ancestors_it(None).map(|ancestor| ancestor.id));
            }
        }
        crate::validation::ensure(seen == *selected, "A selected layer is missing from the copied artwork.")?;
        fn keep_resources(node: &NodeRef<'_>) -> bool {
            matches!(node.node_name().as_deref(), Some("style" | "script" | "link"))
                || node.has_attr("data-desegnos-tint-defs") || node.has_attr("data-d-vector-clip")
        }
        fn prune(
            parent: NodeRef<'_>, ancestors: &HashSet<dom_query::NodeId>,
            keep: &HashSet<dom_query::NodeId>,
        ) {
            for child in parent.children() {
                if keep.contains(&child.id) || keep_resources(&child) { continue; }
                if ancestors.contains(&child.id) { prune(child, ancestors, keep); }
                else if child.is_element() || child.is_text() && !child.text().trim().is_empty() {
                    child.remove_from_parent();
                }
            }
        }
        if let Some(body) = doc.select("body").nodes().first() {
            prune(*body, &ancestors, &keep_entire_subtree);
        }
    }
    let mut detached = false;
    for node in doc.select("[data-d-component],[data-d-component-overrides]").nodes() {
        detached = true;
        for attr in [crate::DOCUMENT_COMPONENT_ATTR, crate::DOCUMENT_COMPONENT_OVERRIDE_ATTR] {
            node.remove_attr(attr);
        }
    }
    if detached || !selected.is_empty() {
        code.html = doc.html().to_string();
    }
    Ok(())
}
