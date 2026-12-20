mod pdf;
use crate::element_style::{padding as effective_padding, text_of, wraps};

use crate::geometry::Rgba;
use crate::geometry::*;
#[cfg(test)]
use crate::text_layout::resolve_font;
use crate::text_layout::*;
use crate::{
    Error, Result, elements::Element, elements::ElementKind, elements::ElementLayout,
    elements::ElementStyle, elements::ElementTextStyle, elements::StackAlign,
    elements::StackJustify, elements::TextAlign, model::Page, model::Project, model::Rect,
};

use crate::limits::{MAX_RENDER_EDGE, MAX_RENDER_PIXELS};

#[derive(Debug, Clone, Copy)]
pub(crate) struct Shape {
    pub path_ref: usize,
    pub fill: Option<Rgba>,
    pub stroke: Option<(Rgba, f64)>,
}

#[derive(Debug, Clone)]
pub(crate) struct Picture {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub data: crate::PictureData,
    pub exact: bool,
}

impl Picture {
    fn fits_inside(&self) -> bool {
        self.data.mime() == "image/svg+xml"
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Clip {
    pub rect: Rect,
    pub radius: f64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct LayerTransform {
    pub extra: Option<crate::LayerAffine>,
    pub projection: Option<(crate::ArtworkTransform, Rect)>,
    pub sx: f64,
    pub sy: f64,
    pub degrees: f64,
    pub cx: f64,
    pub cy: f64,
    pub tx: f64,
    pub ty: f64,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ShadowShape {
    Rect { rect: Rect, radius: f64 },
    Ellipse(Rect),
    Path {
        rect: Rect,
        path_ref: usize,
        stroke_width: Option<f64>,
    },
}

impl ShadowShape {
    fn bounds(self) -> Rect {
        match self {
            Self::Rect { rect, .. } | Self::Ellipse(rect) | Self::Path { rect, .. } => rect,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Shadow {
    pub shape: ShadowShape,
    pub fill: Rgba,
    pub blur: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct Group {
    pub clip: Option<Clip>,
    pub transform: Option<LayerTransform>,
    pub alpha: f64,
    pub color_filter: Option<crate::elements::ColorFilter>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub(crate) enum Item {
    Shape(Shape),
    Picture(Picture),
    Shadow(Shadow),
    Group(Group),
}

#[derive(Debug, Clone)]
pub struct Scene {
    pub width: f64,
    pub height: f64,
    pub background: Rgba,
    pub(crate) paths: Vec<Path>,
    pub(crate) items: Vec<Item>,
    editor_badges: bool,
    bounds: std::collections::BTreeMap<uuid::Uuid, Rect>,
}

impl Scene {
    fn push_path(&mut self, path: Path) -> usize {
        self.paths.push(path);
        self.paths.len() - 1
    }
}

pub struct RenderPage<'a> {
    pub page: &'a Page,
    pub width: f64,
    pub height: f64,
    pub elements: Vec<Element>,
}

impl<'a> RenderPage<'a> {
    pub fn new(project: &Project, page: &'a Page, size_id: uuid::Uuid) -> Result<Self> {
        let size = page
            .size(size_id)
            .ok_or_else(|| Error("This size no longer exists.".into()))?;
        Ok(Self {
            page,
            width: f64::from(size.width),
            height: f64::from(size.height),
            elements: crate::elements::resolve_layout_elements(project, page, size_id),
        })
    }
}

#[cfg(test)]
pub fn boundary_svg(project: &Project, page: &Page, size_id: uuid::Uuid) -> Result<String> {
    let render = RenderPage::new(project, page, size_id)?;
    Ok(boundary_svg_for_render(project, &render))
}

#[derive(Default)]
struct SvgExtras {
    gradients: Vec<crate::elements::CssGradient>,
    path_gradient: std::collections::BTreeMap<usize, usize>,
    path_dash: std::collections::BTreeMap<usize, crate::elements::StrokeStyle>,
    clip_radii: std::collections::BTreeMap<[u64; 4], crate::elements::CornerRadii>,
    clip_vector: std::collections::BTreeMap<[u64; 4], crate::elements::VectorPath>,
    group_counter: usize,
    group_effects: std::collections::BTreeMap<usize, GroupEffect>,
}

#[derive(Clone, Copy)]
struct GroupEffect {
    layer_blur: f64,
    blur_region: Rect,
    blend_mode: crate::elements::BlendMode,
}

impl SvgExtras {
    fn push_gradient(&mut self, gradient: crate::elements::CssGradient) -> usize {
        let index = self.gradients.len();
        self.gradients.push(gradient);
        index
    }

    fn next_group_id(&mut self) -> usize {
        let id = self.group_counter;
        self.group_counter += 1;
        id
    }

    fn record_clip_radii(&mut self, rect: Rect, radii: crate::elements::CornerRadii) {
        if radii.is_uniform().is_none() {
            self.clip_radii.insert(rect_bits(rect), radii);
        }
    }

    fn record_clip_vector(&mut self, rect: Rect, path: &crate::elements::VectorPath) {
        self.clip_vector.insert(rect_bits(rect), path.clone());
    }
}

fn rect_bits(rect: Rect) -> [u64; 4] {
    [
        rect.x.to_bits(),
        rect.y.to_bits(),
        rect.width.to_bits(),
        rect.height.to_bits(),
    ]
}

fn rect_with_radii(rect: Rect, radii: crate::elements::CornerRadii) -> Path {
    if let Some(uniform) = radii.is_uniform() {
        return Path::rect(rect, uniform);
    }
    let mut path = Path::default();
    let x = rect.x;
    let y = rect.y;
    let w = rect.width.max(0.0);
    let h = rect.height.max(0.0);
    let [mut tl, mut tr, mut br, mut bl] = radii.as_array();
    if (tl <= 0.01 && tr <= 0.01 && br <= 0.01 && bl <= 0.01) || w <= 0.02 || h <= 0.02 {
        path.move_to(Point { x, y })
            .line_to(Point { x: x + w, y })
            .line_to(Point { x: x + w, y: y + h })
            .line_to(Point { x, y: y + h })
            .close();
        return path;
    }
    let mut scale = 1.0_f64;
    for (sum, side) in [(tl + tr, w), (bl + br, w), (tl + bl, h), (tr + br, h)] {
        if sum > 0.0 {
            scale = scale.min(side / sum);
        }
    }
    tl *= scale;
    tr *= scale;
    br *= scale;
    bl *= scale;
    path.move_to(Point { x: x + tl, y })
        .line_to(Point { x: x + w - tr, y });
    if tr > 0.01 {
        path.quad_to(Point { x: x + w, y }, Point { x: x + w, y: y + tr });
    }
    path.line_to(Point { x: x + w, y: y + h - br });
    if br > 0.01 {
        path.quad_to(Point { x: x + w, y: y + h }, Point { x: x + w - br, y: y + h });
    }
    path.line_to(Point { x: x + bl, y: y + h });
    if bl > 0.01 {
        path.quad_to(Point { x, y: y + h }, Point { x, y: y + h - bl });
    }
    path.line_to(Point { x, y: y + tl });
    if tl > 0.01 {
        path.quad_to(Point { x, y }, Point { x: x + tl, y });
    }
    path.close();
    path
}

fn fallback_paint_rgba(value: &str) -> Option<Rgba> {
    if let Some(rgba) = crate::element_style::visible_colour(value) {
        return Some(rgba);
    }
    let grad = crate::elements::CssGradient::parse(value)?;
    grad.stops
        .first()
        .and_then(|s| Rgba::parse(&s.color))
        .or(Some(Rgba::BLACK))
}

pub(crate) fn boundary_svg_for_render(project: &Project, render: &RenderPage<'_>) -> String {
    let (scene, extras) = build_scene_with_extras(project, render, false);
    scene_svg_with_extras(&scene, &extras, None)
}

pub struct CanvasSnapshot {
    pub svg: String,
    pub bounds: std::collections::BTreeMap<uuid::Uuid, Rect>,
}

pub fn canvas_snapshot(project:&Project,page_id:uuid::Uuid,size_id:uuid::Uuid)->Result<CanvasSnapshot> {
    let page=project.pages.iter().find(|page|page.id==page_id).ok_or_else(||Error("This boundary no longer exists.".into()))?;
    canvas_snapshot_for_elements(project,page_id,size_id,crate::elements::resolve_layout_elements(project,page,size_id))
}

fn canvas(
    project: &Project,
    page: &Page,
    width: f64,
    height: f64,
    elements: &[Element],
) -> CanvasSnapshot {
    let (scene, extras) = build_scene_elements_with_extras(project, page, width, height, elements, true);
    CanvasSnapshot {
        svg: scene_svg_with_extras(&scene, &extras, page.appearance),
        bounds: scene.bounds,
    }
}

pub fn canvas_snapshot_for_elements(project:&Project,page_id:uuid::Uuid,size_id:uuid::Uuid,elements:Vec<Element>)->Result<CanvasSnapshot>{
    canvas_snapshot_for_elements_borrowed(project,page_id,size_id,&elements)
}

pub fn canvas_snapshot_for_elements_borrowed(project:&Project,page_id:uuid::Uuid,size_id:uuid::Uuid,elements:&[Element])->Result<CanvasSnapshot>{
    let page=project.page(page_id)?;
    let size=page.size(size_id).ok_or_else(||Error("This size no longer exists.".into()))?;
    Ok(canvas(project,page,size.width as f64,size.height as f64,elements))
}

/// The same page-local layout rectangles used for editor hit regions,
/// without serializing a second SVG or outlining glyphs just to obtain the rectangles.
pub fn canvas_layout_bounds(
    _project: &Project,
    _page: &Page,
    size: &crate::PageSize,
    elements: &[Element],
) -> std::collections::BTreeMap<uuid::Uuid, Rect> {
    let width = f64::from(size.width);
    let height = f64::from(size.height);
    let mut bounds = std::collections::BTreeMap::new();
    with_render_fonts(|fonts| {
        let mut auto_size = AutoSizeCache::default();
        let page_rect = Rect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        for element in elements {
            let rect = sized_in_cached(fonts, &mut auto_size, element, page_rect);
            collect_element_bounds(
                fonts,
                &mut auto_size,
                element,
                rect,
                (width - element.rect.x).max(0.0),
                &mut bounds,
            );
        }
    });
    bounds
}

fn collect_element_bounds(
    fonts: &mut FontSet,
    auto_size: &mut AutoSizeCache,
    element: &Element,
    at: Rect,
    available: f64,
    bounds: &mut std::collections::BTreeMap<uuid::Uuid, Rect>,
) {
    if !element.visible {
        return;
    }
    if element.style.opacity.clamp(0.0, 1.0) <= 0.0 {
        return;
    }
    let at = resolve_auto_size_cached(fonts, auto_size, element, at, at.width);
    if at.width <= 0.0 || (at.height <= 0.0 && element.kind != ElementKind::Line) {
        return;
    }
    let content = inset(at, crate::element_style::border_width(element));
    let element_bounds = if element.kind == ElementKind::Text
        && (element.style.sizing.width == crate::elements::SizingMode::Fit
            || element.style.sizing.height == crate::elements::SizingMode::Fit)
    {
        match measure_text_layout(fonts, element, content, available) {
            Some(layout) => Rect {
                x: at.x,
                y: at.y,
                width: if element.style.sizing.width == crate::elements::SizingMode::Fit {
                    layout.box_width
                } else {
                    at.width
                },
                height: if element.style.sizing.height == crate::elements::SizingMode::Fit {
                    layout.total_height
                } else {
                    at.height
                },
            },
            None => at,
        }
    } else {
        at
    };
    bounds.insert(element.id, element_bounds);
    layout_children(
        fonts,
        auto_size,
        element,
        content,
        |fonts, auto_size, child, rect, child_available| {
            collect_element_bounds(fonts, auto_size, child, rect, child_available, bounds);
        },
    );
}

pub fn reference_canvas_snapshot(project: &Project, item_id: uuid::Uuid) -> Result<CanvasSnapshot> {
    let item = project.reference.iter().find(|item| item.id == item_id)
        .ok_or_else(|| Error("This reference no longer exists.".into()))?;
    let crate::ReferenceKind::Element { element } = &item.kind else {
        return Err(Error("This reference is not a design tree.".into()));
    };
    let mut elements = [crate::elements::resolve_element(project, element)];
    crate::elements::resolve_shared_styles(project, &mut elements);
    elements[0].rect = Rect { x: 0., y: 0., width: item.rect.width, height: item.rect.height };
    let page = Page {
        id: item.id,
        name: String::new(),
        path: "/".into(),
        included: false,
        output: crate::OutputType::Image,
        sizes: crate::SharedSizes::new(),
        background: "transparent".into(),
        appearance: None,
    };
    Ok(canvas(project, &page, item.rect.width, item.rect.height, &elements))
}

pub fn boundary_png(project: &Project, page: &Page, size_id: uuid::Uuid) -> Result<Vec<u8>> {
    let render = RenderPage::new(project, page, size_id)?;
    boundary_image(project, &render).map(|(_, png)| png)
}

fn element_scene(
    project: &Project,
    page_id: uuid::Uuid,
    size_id: uuid::Uuid,
    element_id: uuid::Uuid,
) -> Result<(Scene, SvgExtras)> {
    let page = project.page(page_id)?;
    let size = page
        .size(size_id)
        .ok_or_else(|| Error("This size no longer exists.".into()))?;
    let elements = crate::elements::resolve_layout_elements(project, page, size_id);
    let target = crate::elements::find_element(&elements, element_id)
        .ok_or_else(|| Error("This layer no longer exists.".into()))?;
    let bounds = canvas_layout_bounds(project, page, size, &elements);
    let resolved = bounds.get(&element_id).copied().unwrap_or(target.rect);
    let width = resolved.width.ceil().max(1.0);
    let height = if target.kind == ElementKind::Line && resolved.height < 1.0 {
        target.style.stroke.width.ceil().max(2.0)
    } else {
        resolved.height.ceil().max(1.0)
    };
    let mut scene = Scene {
        width,
        height,
        background: Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 0.0,
        },
        paths: Vec::new(),
        items: Vec::new(),
        editor_badges: false,
        bounds: Default::default(),
    };
    let mut extras = SvgExtras::default();
    let mut items = Vec::new();
    let mut single = target.clone();
    single.visible = true;
    if let Some(code) = size.code.as_ref().filter(|c| !c.html.trim().is_empty()) {
        normalize_authored_subtree_for_export(
            &mut single,
            &code.html,
            &code.css,
            f64::from(size.width),
            resolved,
        );
    }
    let at = Rect {
        x: 0.0,
        y: 0.0,
        width: resolved.width.max(1.0),
        height: if target.kind == ElementKind::Line && resolved.height < 1.0 {
            height
        } else {
            resolved.height.max(1.0)
        },
    };
    let stack = [page.id];
    with_render_fonts(|fonts| {
        let mut auto_size = AutoSizeCache::default();
        paint_element(
            project,
            &mut scene,
            &mut extras,
            fonts,
            &mut auto_size,
            &single,
            (at, at.width),
            &mut items,
            &stack,
        );
    });
    scene.items = items;
    Ok((scene, extras))
}

fn normalize_authored_subtree_for_export(
    root: &mut Element,
    html: &str,
    css: &str,
    viewport_width: f64,
    root_page_rect: Rect,
) {
    let doc = dom_query::Document::from(html);
    let node_uuid = |node: dom_query::Node<'_>| {
        node.attr("data-d")
            .or_else(|| node.attr("data-desegnos-id"))
            .and_then(|v| uuid::Uuid::parse_str(&v).ok())
    };
    let mut dom_ancestors: std::collections::HashMap<uuid::Uuid, Vec<uuid::Uuid>> =
        std::collections::HashMap::new();
    for node in doc.select("[data-d],[data-desegnos-id]").nodes() {
        let Some(id) = node_uuid(*node) else {
            continue;
        };
        let mut ancestors = Vec::new();
        let mut cur = node.parent();
        while let Some(parent) = cur {
            if let Some(pid) = node_uuid(parent) {
                ancestors.push(pid);
            }
            cur = parent.parent();
        }
        dom_ancestors.insert(id, ancestors);
    }

    fn walk(
        el: &mut Element,
        html: &str,
        css: &str,
        viewport_width: f64,
        parent_page_origin: (f64, f64),
        dom_ancestors: &std::collections::HashMap<uuid::Uuid, Vec<uuid::Uuid>>,
    ) {
        el.style = crate::authored_geometry::resolve_element_style_from_code_for_width(
            html,
            css,
            el.id,
            &el.style,
            viewport_width,
        );
        let parent_id = el.id;
        for child in &mut el.children {
            let child_is_dom_descendant = dom_ancestors
                .get(&child.id)
                .is_some_and(|anc| anc.contains(&parent_id));
            let child_page_origin = if !child_is_dom_descendant && dom_ancestors.contains_key(&child.id) {
                let page_origin = (child.rect.x, child.rect.y);
                child.rect.x -= parent_page_origin.0;
                child.rect.y -= parent_page_origin.1;
                page_origin
            } else {
                (
                    parent_page_origin.0 + child.rect.x,
                    parent_page_origin.1 + child.rect.y,
                )
            };
            walk(
                child,
                html,
                css,
                viewport_width,
                child_page_origin,
                dom_ancestors,
            );
        }
    }

    walk(
        root,
        html,
        css,
        viewport_width,
        (root_page_rect.x, root_page_rect.y),
        &dom_ancestors,
    );
}

fn standalone_scene_svg(scene: &Scene, extras: &SvgExtras, scale: u8) -> String {
    let scale = f64::from(scale.clamp(1, 3));
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{:.0}\" height=\"{:.0}\" viewBox=\"0 0 {:.0} {:.0}\">",
        scene.width * scale,
        scene.height * scale,
        scene.width,
        scene.height
    );
    write_defs(&mut svg, &scene.items, extras);
    let mut ids = SvgIds {
        clip: 0,
        blur: 0,
        color_filter: 0,
        group_cursor: 0,
    };
    write_items(&mut svg, scene, extras, &scene.items, &mut ids);
    svg.push_str("</svg>");
    svg
}

pub fn element_svg(
    project: &Project,
    page_id: uuid::Uuid,
    size_id: uuid::Uuid,
    element_id: uuid::Uuid,
) -> Result<String> {
    element_svg_scaled(project, page_id, size_id, element_id, 1)
}

pub fn element_svg_scaled(
    project: &Project,
    page_id: uuid::Uuid,
    size_id: uuid::Uuid,
    element_id: uuid::Uuid,
    scale: u8,
) -> Result<String> {
    let (scene, extras) = element_scene(project, page_id, size_id, element_id)?;
    Ok(standalone_scene_svg(&scene, &extras, scale))
}

pub fn element_png(
    project: &Project,
    page_id: uuid::Uuid,
    size_id: uuid::Uuid,
    element_id: uuid::Uuid,
    scale: u8,
) -> Result<Vec<u8>> {
    let scale = scale.clamp(1, 3);
    let (scene, extras) = element_scene(project, page_id, size_id, element_id)?;
    let svg = standalone_scene_svg(&scene, &extras, 1);
    rasterize_scaled(&svg, scene.width, scene.height, scale)
}

fn fmt_css_num(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    if (rounded - rounded.round()).abs() < 1e-6 {
        format!("{}", rounded.round() as i64)
    } else {
        let s = format!("{rounded:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

fn fmt_css_px(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    if rounded.abs() < 1e-6 {
        "0".to_owned()
    } else {
        format!("{}px", fmt_css_num(rounded))
    }
}

fn css_selector_for_element(element: &Element) -> String {
    let raw = element
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| element.kind.label());
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        ".layer".to_owned()
    } else if slug.as_bytes()[0].is_ascii_digit() {
        format!(".layer-{slug}")
    } else {
        format!(".{slug}")
    }
}

pub fn element_css_snippet(
    project: &Project,
    page_id: uuid::Uuid,
    size_id: uuid::Uuid,
    element_id: uuid::Uuid,
) -> Result<String> {
    let page = project.page(page_id)?;
    let size = page
        .size(size_id)
        .ok_or_else(|| Error("This size no longer exists.".into()))?;
    let elements = crate::elements::resolve_layout_elements(project, page, size_id);
    let target = crate::elements::find_element(&elements, element_id)
        .ok_or_else(|| Error("This layer no longer exists.".into()))?;
    let bounds = canvas_layout_bounds(project, page, size, &elements);
    let rect = bounds.get(&element_id).copied().unwrap_or(target.rect);
    let resolved_style;
    let style = if let Some(code) = size.code.as_ref().filter(|c| !c.html.trim().is_empty()) {
        resolved_style = crate::authored_geometry::resolve_element_style_from_code_for_width(
            &code.html,
            &code.css,
            element_id,
            &target.style,
            f64::from(size.width),
        );
        &resolved_style
    } else {
        &target.style
    };
    let mut decls: Vec<String> = Vec::new();

    match &target.layout {
        ElementLayout::Free => {}
        ElementLayout::Stack {
            direction,
            gap,
            align,
            justify,
            wrap,
            ..
        } => {
            decls.push("display: flex;".to_owned());
            decls.push(format!(
                "flex-direction: {};",
                match direction {
                    crate::elements::StackDirection::Row => "row",
                    crate::elements::StackDirection::Column => "column",
                }
            ));
            decls.push(format!(
                "align-items: {};",
                match align {
                    StackAlign::Start => "flex-start",
                    StackAlign::Center => "center",
                    StackAlign::End => "flex-end",
                    StackAlign::Stretch => "stretch",
                }
            ));
            decls.push(format!(
                "justify-content: {};",
                match justify {
                    StackJustify::Start => "flex-start",
                    StackJustify::Center => "center",
                    StackJustify::End => "flex-end",
                    StackJustify::SpaceBetween => "space-between",
                }
            ));
            if *wrap {
                decls.push("flex-wrap: wrap;".to_owned());
            }
            if *gap > 0.0 {
                decls.push(format!("gap: {};", fmt_css_px(*gap)));
            }
        }
        ElementLayout::Grid { columns, gap, .. } => {
            decls.push("display: grid;".to_owned());
            decls.push(format!(
                "grid-template-columns: repeat({columns}, minmax(0, 1fr));"
            ));
            if *gap > 0.0 {
                decls.push(format!("gap: {};", fmt_css_px(*gap)));
            }
        }
    }

    decls.push(format!("width: {};", fmt_css_px(rect.width)));
    if target.kind != ElementKind::Line {
        decls.push(format!("height: {};", fmt_css_px(rect.height)));
    }
    if let Some(min_w) = style.sizing.min_width {
        decls.push(format!("min-width: {};", fmt_css_px(min_w)));
    }
    if let Some(max_w) = style.sizing.max_width {
        decls.push(format!("max-width: {};", fmt_css_px(max_w)));
    }
    if let Some(min_h) = style.sizing.min_height {
        decls.push(format!("min-height: {};", fmt_css_px(min_h)));
    }
    if let Some(max_h) = style.sizing.max_height {
        decls.push(format!("max-height: {};", fmt_css_px(max_h)));
    }

    let pad = effective_padding(target);
    if pad.top > 0.0 || pad.right > 0.0 || pad.bottom > 0.0 || pad.left > 0.0 {
        let padding_value = if (pad.top - pad.right).abs() < 1e-6
            && (pad.right - pad.bottom).abs() < 1e-6
            && (pad.bottom - pad.left).abs() < 1e-6
        {
            fmt_css_px(pad.top)
        } else if (pad.top - pad.bottom).abs() < 1e-6 && (pad.left - pad.right).abs() < 1e-6 {
            format!("{} {}", fmt_css_px(pad.top), fmt_css_px(pad.right))
        } else {
            format!(
                "{} {} {} {}",
                fmt_css_px(pad.top),
                fmt_css_px(pad.right),
                fmt_css_px(pad.bottom),
                fmt_css_px(pad.left)
            )
        };
        decls.push(format!("padding: {padding_value};"));
    }

    if let Some(fill) = style
        .fill
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("transparent"))
    {
        if fill.to_ascii_lowercase().contains("gradient(") {
            decls.push(format!("background: {fill};"));
        } else {
            decls.push(format!("background-color: {fill};"));
        }
    }

    if style.stroke.width > 0.0
        && let Some(color) = style
            .stroke
            .color
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("transparent"))
        && style.stroke.sides.any()
    {
        let width_str = fmt_css_px(style.stroke.width);
        let stroke_style = style.stroke.style.as_str();
        if style.stroke.sides.is_all() {
            decls.push(format!("border: {width_str} {stroke_style} {color};"));
        } else {
            for (enabled, prop) in [
                (style.stroke.sides.top, "border-top"),
                (style.stroke.sides.right, "border-right"),
                (style.stroke.sides.bottom, "border-bottom"),
                (style.stroke.sides.left, "border-left"),
            ] {
                if enabled {
                    decls.push(format!("{prop}: {width_str} {stroke_style} {color};"));
                }
            }
        }
    }

    if target.kind == ElementKind::Ellipse {
        decls.push("border-radius: 50%;".to_owned());
    } else if let Some(radii) = style.corner_radii
        && radii.max_radius() > 0.0
    {
        if let Some(uniform) = radii.is_uniform() {
            decls.push(format!("border-radius: {};", fmt_css_px(uniform)));
        } else {
            decls.push(format!(
                "border-radius: {} {} {} {};",
                fmt_css_px(radii.top_left),
                fmt_css_px(radii.top_right),
                fmt_css_px(radii.bottom_right),
                fmt_css_px(radii.bottom_left),
            ));
        }
    } else if style.radius > 0.0 {
        decls.push(format!("border-radius: {};", fmt_css_px(style.radius)));
    }

    if (style.opacity - 1.0).abs() > 0.001 {
        decls.push(format!(
            "opacity: {};",
            fmt_css_num(style.opacity.clamp(0.0, 1.0))
        ));
    }

    let mut shadow_parts: Vec<String> = Vec::new();
    for shadow in std::iter::once(&style.shadow).chain(style.shadows.iter()) {
        if let Some(color) = shadow
            .color
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("transparent"))
        {
            let inset = if shadow.inset { "inset " } else { "" };
            if shadow.spread.abs() > 1e-6 {
                shadow_parts.push(format!(
                    "{inset}{} {} {} {} {color}",
                    fmt_css_px(shadow.x),
                    fmt_css_px(shadow.y),
                    fmt_css_px(shadow.blur),
                    fmt_css_px(shadow.spread),
                ));
            } else {
                shadow_parts.push(format!(
                    "{inset}{} {} {} {color}",
                    fmt_css_px(shadow.x),
                    fmt_css_px(shadow.y),
                    fmt_css_px(shadow.blur),
                ));
            }
        }
    }
    if !shadow_parts.is_empty() {
        decls.push(format!("box-shadow: {};", shadow_parts.join(", ")));
    }

    if !style.overflow.is_visible() {
        decls.push(format!("overflow: {};", style.overflow.as_css()));
    }
    if !style.blend_mode.is_normal() {
        decls.push(format!("mix-blend-mode: {};", style.blend_mode.as_str()));
    }
    if style.layer_blur > 0.01 {
        decls.push(format!("filter: blur({});", fmt_css_px(style.layer_blur)));
    }
    if style.backdrop_blur > 0.01 {
        decls.push(format!(
            "backdrop-filter: blur({});",
            fmt_css_px(style.backdrop_blur)
        ));
    }

    let mut transforms = Vec::new();
    let rotation = target.rotation % 360.0;
    if rotation.abs() > 0.01 {
        transforms.push(format!("rotate({}deg)", fmt_css_num(rotation)));
    }
    if style.flip_x {
        transforms.push("scaleX(-1)".to_owned());
    }
    if style.flip_y {
        transforms.push("scaleY(-1)".to_owned());
    }
    if !transforms.is_empty() {
        decls.push(format!("transform: {};", transforms.join(" ")));
    }

    let has_text = matches!(
        target.kind,
        ElementKind::Text
            | ElementKind::Button
            | ElementKind::Link
            | ElementKind::Input { .. }
            | ElementKind::Textarea
            | ElementKind::Select { .. }
            | ElementKind::Checkbox
            | ElementKind::Radio
    ) || !target.text.trim().is_empty();
    if has_text {
        let ts = &style.text_style;
        decls.push(format!("color: {};", ts.color));
        decls.push(format!("font-family: {};", ts.font_family));
        decls.push(format!("font-size: {};", fmt_css_px(ts.size)));
        decls.push(format!("font-weight: {};", ts.weight));
        if ts.italic {
            decls.push("font-style: italic;".to_owned());
        }
        decls.push(format!("line-height: {};", fmt_css_num(ts.line_height)));
        if ts.letter_spacing.abs() > 0.001 {
            decls.push(format!("letter-spacing: {};", fmt_css_px(ts.letter_spacing)));
        }
        match ts.align {
            TextAlign::Left => {}
            TextAlign::Center => decls.push("text-align: center;".to_owned()),
            TextAlign::Right => decls.push("text-align: right;".to_owned()),
        }
        match ts.decoration {
            Some(crate::elements::TextDecoration::Underline) => {
                decls.push("text-decoration: underline;".to_owned());
            }
            Some(crate::elements::TextDecoration::LineThrough) => {
                decls.push("text-decoration: line-through;".to_owned());
            }
            Some(crate::elements::TextDecoration::None) | None => {}
        }
    }

    let selector = css_selector_for_element(target);
    let mut out = format!("{selector} {{\n");
    for decl in decls {
        out.push_str("  ");
        out.push_str(&decl);
        out.push('\n');
    }
    out.push('}');
    Ok(out)
}

pub(crate) fn boundary_image(project: &Project, render: &RenderPage<'_>) -> Result<(String, Vec<u8>)> {
    let (scene, extras) = build_scene_with_extras(project, render, false);
    let svg = scene_svg_with_extras(&scene, &extras, None);
    let png = rasterize(&svg, scene.width, scene.height)?;
    Ok((svg, png))
}

pub fn slide_pdf(project: &Project, slides: &[RenderPage<'_>]) -> Result<Vec<u8>> {
    if slides.is_empty() {
        return Err(Error("No slide boundaries are included.".into()));
    }
    let mut scenes = Vec::with_capacity(slides.len());
    for slide in slides {
        scenes.push(build_scene(project, slide, false));
    }
    pdf::deck(&scenes)
}

fn rasterize(svg: &str, width: f64, height: f64) -> Result<Vec<u8>> {
    rasterize_scaled(svg, width, height, 1)
}

fn rasterize_scaled(svg: &str, width: f64, height: f64, scale: u8) -> Result<Vec<u8>> {
    let scale = scale.clamp(1, 3);
    let width = width.max(1.0) * f64::from(scale);
    let height = height.max(1.0) * f64::from(scale);
    let edge = width.max(height);
    if edge > f64::from(MAX_RENDER_EDGE) || width * height > MAX_RENDER_PIXELS as f64 {
        return Err(Error(
            "This boundary is too large to render as one picture.".into(),
        ));
    }
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_str(svg, &options)
        .map_err(|_| Error("This design could not be drawn as a picture.".into()))?;
    let base = tree.size().to_int_size();
    let px_w = base.width().saturating_mul(u32::from(scale)).max(1);
    let px_h = base.height().saturating_mul(u32::from(scale)).max(1);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px_w, px_h)
        .ok_or_else(|| Error("This design could not be drawn as a picture.".into()))?;
    let factor = f32::from(scale);
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(factor, factor),
        &mut pixmap.as_mut(),
    );
    pixmap
        .encode_png()
        .map_err(|_| Error("This design could not be written as a PNG.".into()))
}


fn build_scene(project: &Project, page: &RenderPage<'_>, editor: bool) -> Scene {
    build_scene_elements_with_extras(project, page.page, page.width, page.height, &page.elements, editor).0
}

fn build_scene_with_extras(project: &Project, page: &RenderPage<'_>, editor: bool) -> (Scene, SvgExtras) {
    build_scene_elements_with_extras(project, page.page, page.width, page.height, &page.elements, editor)
}

#[cfg(test)]
fn build_scene_elements(
    project: &Project,
    page: &Page,
    width: f64,
    height: f64,
    elements: &[Element],
    editor: bool,
) -> Scene {
    build_scene_elements_with_extras(project, page, width, height, elements, editor).0
}

fn build_scene_elements_with_extras(
    project: &Project,
    page: &Page,
    width: f64,
    height: f64,
    elements: &[Element],
    editor: bool,
) -> (Scene, SvgExtras) {
    let background = Rgba::parse(&page.background).expect("validated boundary background");
    let mut scene = Scene {
        width,
        height,
        background,
        paths: Vec::new(),
        items: Vec::new(),
        editor_badges: editor,
        bounds: Default::default(),
    };
    let mut extras = SvgExtras::default();
    let mut items = Vec::new();
    let stack = [page.id];
    with_render_fonts(|fonts| {
        let mut auto_size = AutoSizeCache::default();
        for element in elements {
            let rect = sized_in_cached(
                fonts,
                &mut auto_size,
                element,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width,
                    height,
                },
            );
            paint_element(
                project,
                &mut scene,
                &mut extras,
                fonts,
                &mut auto_size,
                element,
                (rect, (width - element.rect.x).max(0.0)),
                &mut items,
                &stack,
            );
        }
    });
    extras.next_group_id();
    scene.items.push(Item::Group(Group {
        clip: Some(Clip {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width,
                height,
            },
            radius: 0.0,
        }),
        transform: None,
        alpha: 1.0,
        color_filter: None,
        items,
    }));
    (scene, extras)
}

#[allow(clippy::too_many_arguments)]
fn paint_element(
    project: &Project,
    scene: &mut Scene,
    extras: &mut SvgExtras,
    fonts: &mut FontSet,
    auto_size: &mut AutoSizeCache,
    element: &Element,
    (at, available): (Rect, f64),
    out: &mut Vec<Item>,
    stack: &[uuid::Uuid],
) {
    if !element.visible {
        return;
    }
    let style = &element.style;
    let opacity = style.opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return;
    }
    let at = resolve_auto_size_cached(fonts, auto_size, element, at, at.width);
    if at.width <= 0.0 || (at.height <= 0.0 && element.kind != ElementKind::Line) {
        return;
    }
    let radii = layer_radii(element);
    let radius = radii.max_radius();
    let stroke = stroke_of(style);
    let content = inset(at, crate::element_style::border_width(element));
    let mut items: Vec<Item> = Vec::new();
    for shadow in outer_shadows_of(scene, style, &element.kind, at, radii) {
        items.push(shadow);
    }
    let mut own: Vec<Item> = Vec::new();
    match element.kind {
        ElementKind::Group => {
            if let Some(fill_str) = style.fill.as_deref()
                && let Some(fill) = fallback_paint_rgba(fill_str)
            {
                let path_ref = scene.push_path(rect_with_radii(at, radii));
                if let Some(grad) = crate::elements::CssGradient::parse(fill_str) {
                    let grad_id = extras.push_gradient(grad);
                    extras.path_gradient.insert(path_ref, grad_id);
                }
                own.push(Item::Shape(Shape {
                    path_ref,
                    fill: Some(fill),
                    stroke: None,
                }));
            }
        }
        ElementKind::Line => paint_line(scene, extras, style, at, &mut own),
        ElementKind::Ellipse => paint_ellipse(scene, extras, style, at, &mut own),
        ElementKind::Path { ref path } => {
            paint_vector_path(scene, extras, style, at, radii, path, &mut own)
        }
        ElementKind::Image => paint_picture(project, element, at, &mut own),
        ElementKind::Box if element.image.is_some() => {
            paint_surface(scene, extras, style, at, radii, &mut own);
            paint_picture(project, element, at, &mut own);
        }
        _ => paint_surface(scene, extras, style, at, radii, &mut own),
    }
    let has_inner_shadow =
        paint_inner_shadows(scene, extras, style, &element.kind, at, radii, &mut own);
    if !own.is_empty() {
        let clip = ((stroke.is_some()
            && !matches!(element.kind, ElementKind::Line | ElementKind::Path { .. }))
            || element.kind == ElementKind::Image
            || (element.kind == ElementKind::Box && element.image.is_some())
            || (has_inner_shadow && !matches!(element.kind, ElementKind::Path { .. })))
            .then(|| {
                extras.record_clip_radii(at, radii);
                Clip { rect: at, radius }
            });
        extras.next_group_id();
        items.push(Item::Group(Group {
            clip,
            transform: None,
            alpha: 1.0,
            color_filter: None,
            items: own,
        }));
    }
    let mut content_items: Vec<Item> = Vec::new();
    if scene.editor_badges && let Some(label) = badge_label(element) {
        paint_badge(scene, fonts, content, &label, &mut content_items);
    }
    let text_content = if scene.editor_badges && matches!(element.kind, ElementKind::Code { .. }) {
        let height = badge_height();
        Rect {
            y: content.y + height,
            height: (content.height - height).max(1.0),
            ..content
        }
    } else {
        content
    };
    let painted = paint_text(
        scene,
        extras,
        fonts,
        element,
        text_content,
        available,
        &mut content_items,
    );
    if stack.len() == 1 {
        let bounds = match painted {
            Some(box_) if element.kind == ElementKind::Text => Rect {
                x: at.x,
                y: at.y,
                width: if element.style.sizing.width == crate::elements::SizingMode::Fit {
                    box_.width
                } else {
                    at.width
                },
                height: if element.style.sizing.height == crate::elements::SizingMode::Fit {
                    box_.height
                } else {
                    at.height
                },
            },
            _ => at,
        };
        scene.bounds.insert(element.id, bounds);
    }
    paint_children(
        project,
        scene,
        extras,
        fonts,
        auto_size,
        element,
        content,
        &mut content_items,
        stack,
    );
    if element.kind == ElementKind::Embed {
        let live = paint_embedded_page(
            project,
            scene,
            extras,
            fonts,
            element,
            content,
            stack,
            &mut content_items,
        );
        if scene.editor_badges && !live {
            paint_badge(scene, fonts, content, "EMBED", &mut content_items);
        }
    }
    if !content_items.is_empty() {
        let clip = crate::element_style::element_clips_content(element).then(|| {
            extras.record_clip_radii(at, radii);
            Clip { rect: at, radius }
        });
        extras.next_group_id();
        items.push(Item::Group(Group {
            clip,
            transform: None,
            alpha: 1.0,
            color_filter: None,
            items: content_items,
        }));
    }
    if items.is_empty() {
        return;
    }
    let degrees = element.rotation % 360.0;
    let transform = crate::element_style::transformed(element).then_some(LayerTransform {
        extra: element.style.artwork_transform.and_then(crate::ArtworkTransform::affine),
        projection: element.style.artwork_transform.filter(|m| m.affine().is_none()).map(|_| (element.artwork_transform(), at)),
        sx: if element.style.flip_x { -1.0 } else { 1.0 },
        sy: if element.style.flip_y { -1.0 } else { 1.0 },
        degrees,
        cx: at.x + at.width / 2.0,
        cy: at.y + at.height / 2.0,
        tx: 0.0,
        ty: 0.0,
    });
    let color_filter = element
        .style
        .color_filter
        .filter(|filter| filter.strength > 0.001);
    let group_id = extras.next_group_id();
    if style.layer_blur > 0.01 || !style.blend_mode.is_normal() {
        extras.group_effects.insert(
            group_id,
            GroupEffect {
                layer_blur: style.layer_blur.max(0.0),
                blur_region: at,
                blend_mode: style.blend_mode,
            },
        );
    }
    let custom_clip = element.style.clip_path.as_ref().map(|vp| {
        extras.record_clip_vector(at, vp);
        Clip {
            rect: at,
            radius: 0.0,
        }
    });
    out.push(Item::Group(Group {
        clip: custom_clip,
        transform,
        alpha: opacity,
        color_filter,
        items,
    }));
}

#[allow(clippy::too_many_arguments)]
fn paint_embedded_page(
    project: &Project,
    scene: &mut Scene,
    extras: &mut SvgExtras,
    fonts: &mut FontSet,
    element: &Element,
    at: Rect,
    stack: &[uuid::Uuid],
    out: &mut Vec<Item>,
) -> bool {
    let Some(page) = element
        .url
        .as_deref()
        .and_then(|url| project.pages.iter().find(|page| page.path == url))
    else {
        return false;
    };
    if stack.len() >= crate::limits::MAX_EMBED_DEPTH || stack.contains(&page.id) {
        return false;
    }
    let size = page
        .sizes
        .iter()
        .filter(|size| f64::from(size.width) <= at.width)
        .max_by_key(|size| size.width)
        .or_else(|| page.sizes.iter().min_by_key(|size| size.width));
    let Some(size) = size else { return false };
    let scale = at.width / f64::from(size.width).max(1.0);
    if !scale.is_finite() || scale <= 0.0 {
        return false;
    }
    let page_rect = Rect {
        x: 0.0,
        y: 0.0,
        width: f64::from(size.width),
        height: f64::from(size.height),
    };
    let mut items: Vec<Item> = Vec::new();
    if let Some(background) = crate::element_style::visible_colour(&page.background) {
        let path_ref = scene.push_path(Path::rect(page_rect, 0.0));
        items.push(Item::Shape(Shape {
            path_ref,
            fill: Some(background),
            stroke: None,
        }));
    }
    let mut next = stack.to_vec();
    next.push(page.id);
    let mut embedded_auto_size = AutoSizeCache::default();
    for child in crate::elements::resolve_layout_elements(project, page, size.id) {
        let rect = sized_in_cached(fonts, &mut embedded_auto_size, &child, page_rect);
        paint_element(
            project,
            scene,
            extras,
            fonts,
            &mut embedded_auto_size,
            &child,
            (rect, (page_rect.width - child.rect.x).max(0.0)),
            &mut items,
            &next,
        );
    }
    extras.next_group_id();
    out.push(Item::Group(Group {
        clip: None,
        transform: Some(LayerTransform {
            extra: None,
            projection: None,
            sx: scale,
            sy: scale,
            degrees: 0.0,
            cx: 0.0,
            cy: 0.0,
            tx: at.x,
            ty: at.y,
        }),
        alpha: 1.0,
        color_filter: None,
        items,
    }));
    true
}

fn layer_radii(element: &Element) -> crate::elements::CornerRadii {
    if element.kind == ElementKind::Ellipse {
        crate::elements::CornerRadii::uniform(0.0)
    } else {
        element.style.effective_radii()
    }
}

fn outer_shadows_of(
    scene: &mut Scene,
    style: &ElementStyle,
    kind: &ElementKind,
    at: Rect,
    radii: crate::elements::CornerRadii,
) -> Vec<Item> {
    let is_path = matches!(kind, ElementKind::Path { .. });
    if !crate::element_style::draws_border(kind) && !is_path {
        return Vec::new();
    }
    let radius = radii.max_radius();
    let mut out = Vec::new();
    for shadow in style.all_shadows() {
        if shadow.inset {
            continue;
        }
        let Some(colour) = shadow.color.as_deref().and_then(Rgba::parse) else {
            continue;
        };
        if colour.a <= 0.0 {
            continue;
        }
        let spread = shadow.spread;
        let rect = Rect {
            x: at.x + shadow.x - spread,
            y: at.y + shadow.y - spread,
            width: (at.width + spread * 2.0).max(0.0),
            height: (at.height + spread * 2.0).max(0.0),
        };
        let shadow_radius = if radius > 0.0 {
            (radius + spread).max(0.0)
        } else {
            0.0
        };
        let shape = match kind {
            ElementKind::Ellipse => ShadowShape::Ellipse(rect),
            ElementKind::Path { path } => {
                let effective_vp = path.rounded(rect.width, rect.height, radii);
                let render_path = vector_path_to_render_path(rect, &effective_vp);
                let path_ref = scene.push_path(render_path);
                let stroke_width = (!effective_vp.closed)
                    .then(|| if style.stroke.width > 0.0 { style.stroke.width } else { 2.0 });
                ShadowShape::Path {
                    rect,
                    path_ref,
                    stroke_width,
                }
            }
            _ => ShadowShape::Rect {
                rect,
                radius: shadow_radius,
            },
        };
        out.push(Item::Shadow(Shadow {
            shape,
            fill: colour,
            blur: shadow.blur.max(0.0),
        }));
    }
    out
}

fn paint_inner_shadows(
    scene: &mut Scene,
    extras: &mut SvgExtras,
    style: &ElementStyle,
    kind: &ElementKind,
    at: Rect,
    radii: crate::elements::CornerRadii,
    out: &mut Vec<Item>,
) -> bool {
    let closed_path = match kind {
        ElementKind::Path { path } if path.closed => Some(path.rounded(at.width, at.height, radii)),
        _ => None,
    };
    if !crate::element_style::draws_border(kind) && closed_path.is_none() {
        return false;
    }
    let mut path_shadows: Vec<Item> = Vec::new();
    let mut painted = false;
    for shadow in style.all_shadows() {
        if !shadow.inset {
            continue;
        }
        let Some(colour) = shadow.color.as_deref().and_then(Rgba::parse) else {
            continue;
        };
        if colour.a <= 0.0 {
            continue;
        }
        let stroke_w = (shadow.blur.max(0.0) * 0.5 + shadow.spread.max(0.0)).max(1.0);
        let inset_rect = Rect {
            x: at.x + shadow.x,
            y: at.y + shadow.y,
            width: at.width,
            height: at.height,
        };
        let path = if let Some(ref vp) = closed_path {
            vector_path_to_render_path(inset_rect, vp)
        } else if matches!(kind, ElementKind::Ellipse) {
            Path::ellipse(inset_rect)
        } else {
            rect_with_radii(inset_rect, radii)
        };
        let path_ref = scene.push_path(path);
        let item = Item::Shape(Shape {
            path_ref,
            fill: None,
            stroke: Some((colour, stroke_w * 2.0)),
        });
        if closed_path.is_some() {
            path_shadows.push(item);
        } else {
            out.push(item);
        }
        painted = true;
    }
    if let Some(vp) = closed_path
        && !path_shadows.is_empty()
    {
        extras.clip_vector.insert(rect_bits(at), vp);
        extras.next_group_id();
        out.push(Item::Group(Group {
            clip: Some(Clip {
                rect: at,
                radius: 0.0,
            }),
            transform: None,
            alpha: 1.0,
            color_filter: None,
            items: path_shadows,
        }));
    }
    painted
}

fn paint_line(
    scene: &mut Scene,
    extras: &mut SvgExtras,
    style: &ElementStyle,
    at: Rect,
    out: &mut Vec<Item>,
) {
    let middle = at.y + at.height.max(1.0) / 2.0;
    let mut path = Path::default();
    path.move_to(Point { x: at.x, y: middle }).line_to(Point {
        x: at.x + at.width.max(1.0),
        y: middle,
    });
    let path_ref = scene.push_path(path);
    if !style.stroke.style.is_solid() {
        extras.path_dash.insert(path_ref, style.stroke.style);
    }
    let colour = style
        .stroke
        .color
        .as_deref()
        .and_then(Rgba::parse)
        .or_else(|| Rgba::parse(&style.text_style.color))
        .unwrap_or(Rgba::BLACK);
    out.push(Item::Shape(Shape {
        path_ref,
        fill: None,
        stroke: Some((colour, crate::element_style::line_width(style.stroke.width))),
    }));
}

fn paint_picture(project: &Project, element: &Element, at: Rect, out: &mut Vec<Item>) {
    let Some(data) = element.image.and_then(|id| project.picture_data(id)) else {
        return;
    };
    out.push(Item::Picture(Picture {
        exact: false,
        x: at.x,
        y: at.y,
        width: at.width,
        height: at.height,
        data,
    }));
}

pub(crate) fn stroke_of(style: &ElementStyle) -> Option<(Rgba, f64)> {
    style
        .stroke
        .color
        .as_deref()
        .and_then(crate::element_style::visible_colour)
        .filter(|_| style.stroke.width > 0.0 && style.stroke.sides.any())
        .map(|colour| (colour, style.stroke.width))
}

fn paint_shape(
    scene: &mut Scene,
    extras: &mut SvgExtras,
    style: &ElementStyle,
    path: Path,
    out: &mut Vec<Item>,
) {
    let fill_str = style.fill.as_deref();
    let fill = fill_str.and_then(fallback_paint_rgba);
    let stroke = stroke_of(style);
    if fill.is_some() || stroke.is_some() {
        let path_ref = scene.push_path(path);
        if let Some(grad) = fill_str.and_then(crate::elements::CssGradient::parse) {
            let grad_id = extras.push_gradient(grad);
            extras.path_gradient.insert(path_ref, grad_id);
        }
        if stroke.is_some() && !style.stroke.style.is_solid() {
            extras.path_dash.insert(path_ref, style.stroke.style);
        }
        out.push(Item::Shape(Shape {
            path_ref,
            fill,
            stroke,
        }));
    }
}

fn paint_surface(
    scene: &mut Scene,
    extras: &mut SvgExtras,
    style: &ElementStyle,
    at: Rect,
    radii: crate::elements::CornerRadii,
    out: &mut Vec<Item>,
) {
    let stroke = stroke_of(style);
    if stroke.is_some() && !style.stroke.sides.is_all() {
        let fill_str = style.fill.as_deref();
        if let Some(fill) = fill_str.and_then(fallback_paint_rgba) {
            let path_ref = scene.push_path(rect_with_radii(at, radii));
            if let Some(grad) = fill_str.and_then(crate::elements::CssGradient::parse) {
                let grad_id = extras.push_gradient(grad);
                extras.path_gradient.insert(path_ref, grad_id);
            }
            out.push(Item::Shape(Shape {
                path_ref,
                fill: Some(fill),
                stroke: None,
            }));
        }
        if let Some((colour, width)) = stroke {
            let half = width / 2.0;
            let sides = style.stroke.sides;
            let segments = [
                (
                    sides.top,
                    Point { x: at.x, y: at.y + half },
                    Point { x: at.x + at.width, y: at.y + half },
                ),
                (
                    sides.right,
                    Point { x: at.x + at.width - half, y: at.y },
                    Point { x: at.x + at.width - half, y: at.y + at.height },
                ),
                (
                    sides.bottom,
                    Point { x: at.x, y: at.y + at.height - half },
                    Point { x: at.x + at.width, y: at.y + at.height - half },
                ),
                (
                    sides.left,
                    Point { x: at.x + half, y: at.y },
                    Point { x: at.x + half, y: at.y + at.height },
                ),
            ];
            for (enabled, start, end) in segments {
                if !enabled {
                    continue;
                }
                let mut side_path = Path::default();
                side_path.move_to(start).line_to(end);
                let path_ref = scene.push_path(side_path);
                if !style.stroke.style.is_solid() {
                    extras.path_dash.insert(path_ref, style.stroke.style);
                }
                out.push(Item::Shape(Shape {
                    path_ref,
                    fill: None,
                    stroke: Some((colour, width)),
                }));
            }
        }
        return;
    }
    paint_shape(scene, extras, style, rect_with_radii(at, radii), out);
}

fn paint_ellipse(
    scene: &mut Scene,
    extras: &mut SvgExtras,
    style: &ElementStyle,
    at: Rect,
    out: &mut Vec<Item>,
) {
    paint_shape(scene, extras, style, Path::ellipse(at), out);
}

fn vector_path_to_render_path(rect: Rect, vp: &crate::elements::VectorPath) -> Path {
    let mut path = Path::default();
    if vp.nodes.is_empty() {
        return path;
    }
    let map = |x: f64, y: f64| Point {
        x: rect.x + x * rect.width,
        y: rect.y + y * rect.height,
    };
    let first = vp.nodes[0];
    path.move_to(map(first.x, first.y));
    let seg_count = if vp.closed {
        vp.nodes.len()
    } else {
        vp.nodes.len().saturating_sub(1)
    };
    for i in 0..seg_count {
        let a = vp.nodes[i];
        let b = vp.nodes[(i + 1) % vp.nodes.len()];
        let bp = map(b.x, b.y);
        if a.out_handle.is_some() || b.in_handle.is_some() {
            let c1 = a.out_handle.unwrap_or([a.x, a.y]);
            let c2 = b.in_handle.unwrap_or([b.x, b.y]);
            path.cubic_to(map(c1[0], c1[1]), map(c2[0], c2[1]), bp);
        } else {
            path.line_to(bp);
        }
    }
    if vp.closed {
        path.close();
    }
    path
}

fn paint_vector_path(
    scene: &mut Scene,
    extras: &mut SvgExtras,
    style: &ElementStyle,
    at: Rect,
    radii: crate::elements::CornerRadii,
    vp: &crate::elements::VectorPath,
    out: &mut Vec<Item>,
) {
    let effective_vp = vp.rounded(at.width, at.height, radii);
    let render_path = vector_path_to_render_path(at, &effective_vp);
    let fill = if vp.closed {
        style.fill.as_deref().and_then(fallback_paint_rgba)
    } else {
        None
    };
    let stroke = stroke_of(style).or_else(|| {
        (!vp.closed).then(|| {
            let color =
                crate::element_style::visible_colour(&style.text_style.color).unwrap_or(Rgba {
                    r: 17,
                    g: 17,
                    b: 17,
                    a: 1.0,
                });
            let width = if style.stroke.width > 0.0 {
                style.stroke.width
            } else {
                2.0
            };
            (color, width)
        })
    });
    if fill.is_none() && stroke.is_none() {
        return;
    }
    let path_ref = scene.push_path(render_path);
    if fill.is_some()
        && let Some(fill_str) = style.fill.as_deref()
        && let Some(grad) = crate::elements::CssGradient::parse(fill_str)
    {
        let grad_id = extras.push_gradient(grad);
        extras.path_gradient.insert(path_ref, grad_id);
    }
    if stroke.is_some() && !style.stroke.style.is_solid() {
        extras.path_dash.insert(path_ref, style.stroke.style);
    }
    out.push(Item::Shape(Shape {
        path_ref,
        fill,
        stroke,
    }));
}

#[allow(clippy::too_many_arguments)]
fn paint_children(
    project: &Project,
    scene: &mut Scene,
    extras: &mut SvgExtras,
    fonts: &mut FontSet,
    auto_size: &mut AutoSizeCache,
    element: &Element,
    content: Rect,
    out: &mut Vec<Item>,
    stack: &[uuid::Uuid],
) {
    layout_children(
        fonts,
        auto_size,
        element,
        content,
        |fonts, auto_size, child, rect, available| {
            paint_element(
                project,
                scene,
                extras,
                fonts,
                auto_size,
                child,
                (rect, available),
                out,
                stack,
            );
        },
    );
}

fn layout_children(
    fonts: &mut FontSet,
    auto_size: &mut AutoSizeCache,
    element: &Element,
    content: Rect,
    mut visit: impl FnMut(&mut FontSet, &mut AutoSizeCache, &Element, Rect, f64),
) {
    let children: Vec<_> = element
        .children
        .iter()
        .filter(|child| child.visible)
        .collect();
    if children.is_empty() {
        return;
    }
    match &element.layout {
        ElementLayout::Free => {
            for child in children {
                let rect = sized_in_cached(fonts, auto_size, child, content);
                let available = (content.width - child.rect.x).max(0.0);
                visit(fonts, auto_size, child, offset(content, rect), available);
            }
        }
        ElementLayout::Stack {
            direction,
            gap,
            padding: _,
            align,
            justify,
            wrap,
        } => {
            let row = matches!(direction, crate::elements::StackDirection::Row);
            let inner = inset_sides(content, effective_padding(element));
            let extent = if row { inner.width } else { inner.height };
            let cross_extent = if row { inner.height } else { inner.width };
            let mut rects: Vec<_> = children
                .iter()
                .map(|child| resolve_auto_size_cached(fonts, auto_size, child, child.rect, inner.width))
                .collect();
            let fill = |index: usize| if row { children[index].style.sizing.width } else { children[index].style.sizing.height } == crate::elements::SizingMode::Fill;
            let main = |rect: Rect| if row { rect.width } else { rect.height };
            let mut lines = vec![vec![]];
            let mut used = 0.0;
            for (i, rect) in rects.iter().enumerate() {
                let size = if fill(i) { 0.0 } else { main(*rect) };
                let line = lines.last_mut().expect("one line");
                if *wrap && !line.is_empty() && used + gap + size > extent {
                    lines.push(vec![i]);
                    used = size;
                } else {
                    used += if line.is_empty() { size } else { gap + size };
                    line.push(i);
                }
            }
            let mut cross = 0.0;
            for line in lines {
                let gaps = gap * line.len().saturating_sub(1) as f64;
                let fixed: f64 = line
                    .iter()
                    .filter(|i| !fill(**i))
                    .map(|i| main(rects[*i]))
                    .sum();
                let mut remaining = (extent - gaps - fixed).max(0.0);
                let mut active: Vec<_> = line.iter().copied().filter(|i| fill(*i)).collect();
                while !active.is_empty() {
                    let share = remaining / active.len() as f64;
                    let mut frozen = Vec::new();
                    for &i in &active {
                        let sizing = &children[i].style.sizing;
                        let (w, h) = sizing.constrain(
                            if row { share } else { rects[i].width },
                            if row { rects[i].height } else { share },
                        );
                        let value = if row { w } else { h };
                        if row {
                            rects[i].width = value;
                        } else {
                            rects[i].height = value;
                        }
                        if (value - share).abs() > 0.001 {
                            frozen.push(i);
                            remaining = (remaining - value).max(0.0);
                        }
                    }
                    if frozen.is_empty() {
                        break;
                    }
                    active.retain(|i| !frozen.contains(i));
                }
                let total: f64 = line.iter().map(|i| main(rects[*i])).sum::<f64>() + gaps;
                let extra = (extent - total).max(0.0);
                let mut cursor = match justify {
                    StackJustify::Center => extra / 2.0,
                    StackJustify::End => extra,
                    _ => 0.0,
                };
                let between = if *justify == StackJustify::SpaceBetween && line.len() > 1 {
                    extra / (line.len() - 1) as f64
                } else {
                    0.0
                };
                let line_cross = if !wrap {
                    cross_extent
                } else {
                    line.iter()
                        .map(|i| {
                            if row {
                                rects[*i].height
                            } else {
                                rects[*i].width
                            }
                        })
                        .fold(0.0_f64, f64::max)
                };
                for i in line {
                    let child = children[i];
                    let mut rect = rects[i];
                    let cross_fill = if row {
                        child.style.sizing.height
                    } else {
                        child.style.sizing.width
                    } == crate::elements::SizingMode::Fill;
                    if cross_fill {
                        if row {
                            rect.height = line_cross;
                        } else {
                            rect.width = line_cross;
                        }
                    }
                    (rect.width, rect.height) =
                        child.style.sizing.constrain(rect.width, rect.height);
                    let cross_size = if row { rect.height } else { rect.width };
                    let cross_offset = match align {
                        StackAlign::Center => (line_cross - cross_size) / 2.0,
                        StackAlign::End => line_cross - cross_size,
                        _ => 0.0,
                    };
                    rect.x = inner.x + if row { cursor } else { cross + cross_offset } + child.rect.x;
                    rect.y = inner.y + if row { cross + cross_offset } else { cursor } + child.rect.y;
                    visit(fonts, auto_size, child, rect, inner.width);
                    cursor += main(rect) + gap + between;
                }
                cross += line_cross + gap;
            }
        }
        ElementLayout::Grid {
            columns,
            gap,
            padding: _,
        } => {
            let inner = inset_sides(content, effective_padding(element));
            let columns = *columns as usize;
            let width = crate::element_style::grid_column_width(inner.width, columns as u32, *gap);
            let natural: Vec<f64> = children
                .chunks(columns)
                .map(|row| {
                    row.iter()
                        .filter(|child| {
                            child.style.sizing.height != crate::elements::SizingMode::Fill
                        })
                        .map(|child| {
                            resolve_auto_size_cached(fonts, auto_size, child, child.rect, width)
                                .height
                        })
                        .fold(0.0_f64, f64::max)
                })
                .collect();
            let extra = ((inner.height
                - natural.iter().sum::<f64>()
                - gap * natural.len().saturating_sub(1) as f64)
                / natural.len() as f64)
                .max(0.0);
            let mut y = inner.y;
            for (row_index, row) in children.chunks(columns).enumerate() {
                let rects: Vec<_> = row
                    .iter()
                    .map(|child| {
                        resolve_auto_size_cached(fonts, auto_size, child, child.rect, width)
                    })
                    .collect();
                let height = natural[row_index] + extra;
                for (column, (child, mut rect)) in row.iter().zip(rects).enumerate() {
                    if child.style.sizing.width == crate::elements::SizingMode::Fill {
                        rect.width = width;
                    }
                    if child.style.sizing.height == crate::elements::SizingMode::Fill {
                        rect.height = height;
                    }
                    (rect.width, rect.height) =
                        child.style.sizing.constrain(rect.width, rect.height);
                    rect.x = inner.x + column as f64 * (width + gap) + child.rect.x;
                    rect.y = y + child.rect.y;
                    visit(fonts, auto_size, child, rect, width);
                }
                y += height + gap;
            }
        }
    }
}


const BADGE_FONT_SIZE: f64 = 11.0;
const BADGE_PADDING_X: f64 = 8.0;
const BADGE_PADDING_Y: f64 = 4.0;

fn badge_height() -> f64 {
    BADGE_PADDING_Y * 2.0 + BADGE_FONT_SIZE * 1.2
}

fn badge_label(element: &Element) -> Option<String> {
    match &element.kind {
        ElementKind::Audio => Some("AUDIO".into()),
        ElementKind::Video => Some("VIDEO".into()),
        ElementKind::Code { language, .. } => {
            let language = language.trim();
            Some(if language.is_empty() {
                "CODE".into()
            } else {
                language.to_uppercase()
            })
        }
        _ => None,
    }
}

fn paint_badge(
    scene: &mut Scene,
    fonts: &mut FontSet,
    content: Rect,
    label: &str,
    out: &mut Vec<Item>,
) {
    let at = Rect {
        x: content.x + BADGE_PADDING_X,
        y: content.y + BADGE_PADDING_Y,
        width: (content.width - BADGE_PADDING_X * 2.0).max(1.0),
        height: (content.height - BADGE_PADDING_Y * 2.0).max(1.0),
    };
    let mut badge = crate::element_edit::empty_element(ElementKind::Text, at);
    badge.text = label.to_owned();
    badge.style.text_style = ElementTextStyle {
        font_family: "system-ui".into(),
        size: BADGE_FONT_SIZE,
        weight: 600,
        line_height: 1.2,
        letter_spacing: BADGE_FONT_SIZE * 0.04,
        color: "#8a8a8a".into(),
        ..Default::default()
    };
    let mut badge_extras = SvgExtras::default();
    paint_text(scene, &mut badge_extras, fonts, &badge, at, at.width, out);
}

struct TextLayout {
    boxed: Rect,
    align: TextAlign,
    box_width: f64,
    line_height: f64,
    total_height: f64,
    lines: Vec<String>,
}

fn measure_text_layout(
    fonts: &mut FontSet,
    element: &Element,
    content: Rect,
    available: f64,
) -> Option<TextLayout> {
    let text = text_of(element)?;
    if text.trim().is_empty() {
        return None;
    }
    let style = &element.style.text_style;
    let (boxed, align) = text_box(element, content);
    let plain = element.kind == ElementKind::Text
        && element.style.sizing.width == crate::elements::SizingMode::Fit;
    let space = element
        .style
        .sizing
        .max_width
        .map_or(available, |max| max.min(available))
        .max(1.0);
    let natural = plain.then(|| {
        text.split('\n')
            .map(|line| line_width(fonts, line, style))
            .fold(0.0, f64::max)
    });
    let (box_width, lines) = match natural {
        Some(natural) if natural <= space => (
            natural
                .max(element.style.sizing.min_width.unwrap_or(0.0))
                .min(space)
                .max(1.0),
            text.split('\n').map(str::to_owned).collect(),
        ),
        Some(_) => (
            space,
            wrap_text(fonts, text, style, space, wraps(&element.kind)),
        ),
        None => (
            boxed.width,
            wrap_text(fonts, text, style, boxed.width, wraps(&element.kind)),
        ),
    };
    let height = line_height(style);
    let total_height = lines.len() as f64 * height;
    Some(TextLayout {
        boxed,
        align,
        box_width,
        line_height: height,
        total_height,
        lines,
    })
}

fn paint_text(
    scene: &mut Scene,
    extras: &mut SvgExtras,
    fonts: &mut FontSet,
    element: &Element,
    content: Rect,
    available: f64,
    out: &mut Vec<Item>,
) -> Option<Rect> {
    let layout = measure_text_layout(fonts, element, content, available)?;
    let style = &element.style.text_style;
    let text_gradient = crate::elements::CssGradient::parse(&style.color)
        .map(|grad| extras.push_gradient(grad));
    let colour = fallback_paint_rgba(&style.color).unwrap_or_else(|| {
        Rgba::parse(&ElementTextStyle::default().color).expect("default text colour")
    });
    let run = Run::of(style);
    let boxed = layout.boxed;
    let align = layout.align;
    let box_width = layout.box_width;
    let height = layout.line_height;
    let total_height = layout.total_height;
    let lines = layout.lines;
    let (ascent, font_height) = fonts.line_metrics(run);
    let baseline_offset = (height - font_height) / 2.0 + ascent;
    let vertical_offset = if element.kind == ElementKind::Text
        && element.style.sizing.height != crate::elements::SizingMode::Fit
    {
        match style.vertical_align {
            crate::elements::VerticalAlign::Top => 0.0,
            crate::elements::VerticalAlign::Middle => ((boxed.height - total_height) / 2.0).max(0.0),
            crate::elements::VerticalAlign::Bottom => (boxed.height - total_height).max(0.0),
        }
    } else {
        0.0
    };
    for (index, line) in lines.iter().enumerate() {
        let width = line_width(fonts, line, style);
        let offset = match align {
            TextAlign::Left => 0.0,
            TextAlign::Center => (box_width - width) / 2.0,
            TextAlign::Right => box_width - width,
        };
        let baseline = boxed.y + vertical_offset + baseline_offset + index as f64 * height;
        let decoration_y = match style.decoration {
            Some(crate::elements::TextDecoration::Underline) => Some(baseline + style.size * 0.1),
            Some(crate::elements::TextDecoration::LineThrough) => Some(baseline - style.size * 0.3),
            _ => None,
        };
        if let Some(y) = decoration_y {
            let path_ref = scene.push_path(Path::rect(
                Rect {
                    x: boxed.x + offset,
                    y,
                    width,
                    height: (style.size / 16.0).max(1.0),
                },
                0.0,
            ));
            if let Some(grad_id) = text_gradient {
                extras.path_gradient.insert(path_ref, grad_id);
            }
            out.push(Item::Shape(Shape {
                path_ref,
                fill: Some(colour),
                stroke: None,
            }));
        }
        let mut pen = boxed.x + offset;
        for character in line.chars() {
            let (advance, outline) = fonts.glyph(run, character, pen, baseline);
            if let Some(path) = outline {
                let path_ref = scene.push_path(path);
                if let Some(grad_id) = text_gradient {
                    extras.path_gradient.insert(path_ref, grad_id);
                }
                out.push(Item::Shape(Shape {
                    path_ref,
                    fill: Some(colour),
                    stroke: None,
                }));
            }
            pen += advance + style.letter_spacing;
        }
    }
    Some(Rect {
        x: boxed.x,
        y: boxed.y,
        width: box_width,
        height: total_height,
    })
}

struct Blur {
    region: Rect,
    sigma: f64,
}

struct SvgIds {
    clip: usize,
    blur: usize,
    color_filter: usize,
    group_cursor: usize,
}

#[cfg(test)]
fn scene_svg(scene: &Scene) -> String {
    scene_svg_with_extras(scene, &SvgExtras::default(), None)
}

fn scene_svg_with_extras(
    scene: &Scene,
    extras: &SvgExtras,
    appearance: Option<crate::Appearance>,
) -> String {
    let mut svg = match appearance {
        Some(crate::Appearance::Dark) => "<!--desegnos-appearance:dark-->".to_owned(),
        Some(crate::Appearance::Light) => "<!--desegnos-appearance:light-->".to_owned(),
        None => String::new(),
    };
    svg.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{:.0}\" height=\"{:.0}\" viewBox=\"0 0 {:.0} {:.0}\">",
        scene.width, scene.height, scene.width, scene.height
    ));
    write_defs(&mut svg, &scene.items, extras);
    svg.push_str(&format!(
        "<rect width=\"100%\" height=\"100%\" fill=\"{}\"/>",
        scene.background.svg_colour()
    ));
    let mut ids = SvgIds {
        clip: 0,
        blur: 0,
        color_filter: 0,
        group_cursor: 0,
    };
    write_items(&mut svg, scene, extras, &scene.items, &mut ids);
    svg.push_str("</svg>");
    svg
}

fn gradient_svg(index: usize, grad: &crate::elements::CssGradient) -> String {
    let mut stops = String::new();
    for stop in &grad.stops {
        let color = Rgba::parse(&stop.color)
            .map(|c| c.svg_colour())
            .unwrap_or_else(|| stop.color.clone());
        stops.push_str(&format!(
            "<stop offset=\"{:.2}%\" stop-color=\"{color}\"/>",
            stop.position.clamp(0.0, 100.0)
        ));
    }
    match grad.kind {
        crate::elements::GradientKind::Linear => {
            let rad = grad.angle.to_radians();
            let dx = rad.sin();
            let dy = -rad.cos();
            let x1 = (0.5 - 0.5 * dx) * 100.0;
            let y1 = (0.5 - 0.5 * dy) * 100.0;
            let x2 = (0.5 + 0.5 * dx) * 100.0;
            let y2 = (0.5 + 0.5 * dy) * 100.0;
            format!(
                "<linearGradient id=\"grad{index}\" x1=\"{x1:.2}%\" y1=\"{y1:.2}%\" x2=\"{x2:.2}%\" y2=\"{y2:.2}%\">{stops}</linearGradient>"
            )
        }
        crate::elements::GradientKind::Radial => {
            format!(
                "<radialGradient id=\"grad{index}\" cx=\"50%\" cy=\"50%\" r=\"50%\">{stops}</radialGradient>"
            )
        }
    }
}

fn write_defs(svg: &mut String, items: &[Item], extras: &SvgExtras) {
    let mut clips = Vec::new();
    let mut blurs = Vec::new();
    let mut color_filters = Vec::new();
    collect_defs(items, &mut clips, &mut blurs, &mut color_filters);
    let has_layer_blurs = extras.group_effects.values().any(|e| e.layer_blur > 0.01);
    if !clips.is_empty()
        || !blurs.is_empty()
        || !color_filters.is_empty()
        || !extras.gradients.is_empty()
        || has_layer_blurs
    {
        svg.push_str("<defs>");
        for (index, grad) in extras.gradients.iter().enumerate() {
            svg.push_str(&gradient_svg(index, grad));
        }
        for (index, clip) in clips.iter().enumerate() {
            svg.push_str(&clip_svg(index, clip, extras));
        }
        for (index, blur) in blurs.iter().enumerate() {
            svg.push_str(&format!(
                "<filter id=\"blur{index}\" filterUnits=\"userSpaceOnUse\" x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\"><feGaussianBlur stdDeviation=\"{:.3}\"/></filter>",
                blur.region.x,
                blur.region.y,
                blur.region.width.max(0.0),
                blur.region.height.max(0.0),
                blur.sigma
            ));
        }
        for (group_id, effect) in &extras.group_effects {
            if effect.layer_blur > 0.01 {
                let sigma = effect.layer_blur / 2.0;
                let region = inflate(effect.blur_region, sigma * 3.0);
                svg.push_str(&format!(
                    "<filter id=\"lblur{group_id}\" filterUnits=\"userSpaceOnUse\" x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\"><feGaussianBlur stdDeviation=\"{:.3}\"/></filter>",
                    region.x,
                    region.y,
                    region.width.max(0.0),
                    region.height.max(0.0),
                    sigma
                ));
            }
        }
        for (index, filter) in color_filters.iter().enumerate() {
            svg.push_str(&filter.svg_definition(&format!("cf{index}")));
        }
        svg.push_str("</defs>");
    }
}

fn count_groups(items: &[Item]) -> usize {
    let mut total = 0;
    for item in items {
        if let Item::Group(group) = item {
            total += 1 + count_groups(&group.items);
        }
    }
    total
}

fn collect_defs(
    items: &[Item],
    clips: &mut Vec<Clip>,
    blurs: &mut Vec<Blur>,
    color_filters: &mut Vec<crate::elements::ColorFilter>,
) {
    for item in items {
        match item {
            Item::Group(group) => {
                if let Some(clip) = group.clip {
                    clips.push(clip);
                }
                if let Some(filter) = group.color_filter {
                    color_filters.push(filter);
                }
                collect_defs(&group.items, clips, blurs, color_filters);
            }
            Item::Shadow(shadow) if shadow.blur > 0.01 => {
                let sigma = shadow.blur / 2.0;
                blurs.push(Blur {
                    region: inflate(shadow.shape.bounds(), sigma * 3.0),
                    sigma,
                });
            }
            _ => {}
        }
    }
}

fn clip_svg(index: usize, clip: &Clip, extras: &SvgExtras) -> String {
    let rect = clip.rect;
    if let Some(vp) = extras.clip_vector.get(&rect_bits(rect)) {
        let data = vp.to_svg_path_data(rect.width.max(0.0), rect.height.max(0.0), rect.x, rect.y);
        return format!(
            "<clipPath id=\"clip{index}\" clipPathUnits=\"userSpaceOnUse\"><path d=\"{data}\"/></clipPath>"
        );
    }
    if let Some(&radii) = extras.clip_radii.get(&rect_bits(rect)) {
        let data = rect_with_radii(rect, radii).svg_data();
        return format!(
            "<clipPath id=\"clip{index}\" clipPathUnits=\"userSpaceOnUse\"><path d=\"{data}\"/></clipPath>"
        );
    }
    let radius = clamp_radius(rect, clip.radius);
    let corners = if radius > 0.01 {
        format!(" rx=\"{radius:.3}\" ry=\"{radius:.3}\"")
    } else {
        String::new()
    };
    format!(
        "<clipPath id=\"clip{index}\" clipPathUnits=\"userSpaceOnUse\"><rect x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\"{corners}/></clipPath>",
        rect.x,
        rect.y,
        rect.width.max(0.0),
        rect.height.max(0.0)
    )
}

fn shadow_svg(scene: &Scene, shadow: &Shadow, blur: Option<usize>) -> String {
    let filter = blur.map_or_else(String::new, |index| {
        format!(" filter=\"url(#blur{index})\"")
    });
    let fill = shadow.fill.svg_colour();
    match shadow.shape {
        ShadowShape::Rect { rect, radius } => {
            let radius = clamp_radius(rect, radius);
            let corners = if radius > 0.01 {
                format!(" rx=\"{radius:.3}\" ry=\"{radius:.3}\"")
            } else {
                String::new()
            };
            format!(
                "<rect x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\"{corners} fill=\"{fill}\"{filter}/>",
                rect.x,
                rect.y,
                rect.width.max(0.0),
                rect.height.max(0.0)
            )
        }
        ShadowShape::Ellipse(rect) => format!(
            "<ellipse cx=\"{:.3}\" cy=\"{:.3}\" rx=\"{:.3}\" ry=\"{:.3}\" fill=\"{fill}\"{filter}/>",
            rect.x + rect.width / 2.0,
            rect.y + rect.height / 2.0,
            rect.width.max(0.0) / 2.0,
            rect.height.max(0.0) / 2.0
        ),
        ShadowShape::Path {
            path_ref,
            stroke_width,
            ..
        } => {
            let data = scene
                .paths
                .get(path_ref)
                .map(Path::svg_data)
                .unwrap_or_default();
            if let Some(sw) = stroke_width {
                format!(
                    "<path d=\"{data}\" fill=\"none\" stroke=\"{fill}\" stroke-width=\"{sw:.3}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"{filter}/>"
                )
            } else {
                format!("<path d=\"{data}\" fill=\"{fill}\"{filter}/>")
            }
        }
    }
}

// SVG and PDF have affine drawing primitives. Rasterize only the projected
// group, from its own bounded surface, then inverse-map premultiplied pixels.
fn projected_picture(
    scene: &Scene,
    items: &[Item],
    matrix: crate::ArtworkTransform,
    rect: Rect,
) -> Option<Picture> {
    use resvg::tiny_skia::{Pixmap, PremultipliedColorU8, Transform};
    if rect.width <= 0. || rect.height <= 0. || !matrix.fits(rect.width, rect.height) {
        return None;
    }
    let center = (rect.x + rect.width / 2., rect.y + rect.height / 2.);
    let pad = (rect.width.min(rect.height) * 0.06).min(64.);
    let expanded = inflate(rect, pad);
    let source = if matrix.fits(expanded.width, expanded.height) { expanded } else { rect };
    let matrix = matrix.about(center);
    let inverse = matrix.inverse()?;
    let corners = [
        (source.x, source.y),
        (source.x + source.width, source.y),
        (source.x + source.width, source.y + source.height),
        (source.x, source.y + source.height),
    ].map(|point| matrix.point(point));
    let (mut x, mut y, mut r, mut b) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (u, v) in corners {
        if !(u.is_finite() && v.is_finite()) { return None; }
        (x, y, r, b) = (x.min(u), y.min(v), r.max(u), b.max(v));
    }
    let (width, height) = (r - x, b - y);
    if width <= 0. || height <= 0. { return None; }
    let dimensions = |w: f64, h: f64| {
        let scale = 2.0_f64.min((2_000_000. / (w * h)).sqrt()).min(4096. / w.max(h));
        ((w * scale).floor().max(1.) as u32, (h * scale).floor().max(1.) as u32)
    };
    let (sw, sh) = dimensions(source.width, source.height);
    let (dw, dh) = dimensions(width, height);
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{sw}\" height=\"{sh}\" viewBox=\"{} {} {} {}\" preserveAspectRatio=\"none\">",
        source.x, source.y, source.width, source.height,
    );
    let empty_extras = SvgExtras::default();
    write_defs(&mut svg, items, &empty_extras);
    write_items(
        &mut svg,
        scene,
        &empty_extras,
        items,
        &mut SvgIds {
            clip: 0,
            blur: 0,
            color_filter: 0,
            group_cursor: 0,
        },
    );
    svg.push_str("</svg>");
    let tree = resvg::usvg::Tree::from_str(&svg, &Default::default()).ok()?;
    let mut image = Pixmap::new(sw, sh)?;
    resvg::render(&tree, Transform::identity(), &mut image.as_mut());
    let mut out = Pixmap::new(dw, dh)?;
    for (i, pixel) in out.pixels_mut().iter_mut().enumerate() {
        let (sx, sy) = inverse.point((
            x + (i % dw as usize) as f64 * width / f64::from(dw) + width / f64::from(dw) / 2.,
            y + (i / dw as usize) as f64 * height / f64::from(dh) + height / f64::from(dh) / 2.,
        ));
        let u = (sx - source.x) * f64::from(sw) / source.width - 0.5;
        let v = (sy - source.y) * f64::from(sh) / source.height - 0.5;
        if !(-1. ..f64::from(sw)).contains(&u) || !(-1. ..f64::from(sh)).contains(&v) {
            continue;
        }
        let (a, b) = (u.floor(), v.floor());
        let (fx, fy) = (u - a, v - b);
        let (mut r, mut g, mut c, mut alpha) = (0., 0., 0., 0.);
        for (ox, oy, weight) in [
            (0, 0, (1. - fx) * (1. - fy)), (1, 0, fx * (1. - fy)),
            (0, 1, (1. - fx) * fy), (1, 1, fx * fy),
        ] {
            let (sx, sy) = ((a as i32 + ox) as u32, (b as i32 + oy) as u32);
            if sx < sw && sy < sh && let Some(p) = image.pixel(sx, sy) {
                r += f64::from(p.red()) * weight;
                g += f64::from(p.green()) * weight;
                c += f64::from(p.blue()) * weight;
                alpha += f64::from(p.alpha()) * weight;
            }
        }
        let alpha = alpha.round() as u8;
        *pixel = PremultipliedColorU8::from_rgba(
            (r.round() as u8).min(alpha), (g.round() as u8).min(alpha),
            (c.round() as u8).min(alpha), alpha,
        )?;
    }
    let png = out.encode_png().ok()?;
    let data = crate::PictureData::from_bytes("image/png", png).ok()?;
    // Keep the encoded pixel aspect from applying another crop in PDF/SVG.
    Some(Picture {
        x, y, width, height,
        data,
        exact: true,
    })
}

fn write_items(
    svg: &mut String,
    scene: &Scene,
    extras: &SvgExtras,
    items: &[Item],
    ids: &mut SvgIds,
) {
    for item in items {
        match item {
            Item::Shape(shape) => {
                let Some(path) = scene.paths.get(shape.path_ref) else {
                    continue;
                };
                let data = path.svg_data();
                if data.is_empty() {
                    continue;
                }
                let mut attributes = String::new();
                if let Some(&grad_id) = extras.path_gradient.get(&shape.path_ref) {
                    attributes.push_str(&format!(" fill=\"url(#grad{grad_id})\""));
                } else {
                    match shape.fill {
                        Some(fill) => attributes.push_str(&format!(" fill=\"{}\"", fill.svg_colour())),
                        None => attributes.push_str(" fill=\"none\""),
                    }
                }
                if let Some((stroke, width)) = shape.stroke {
                    attributes.push_str(&format!(
                        " stroke=\"{}\" stroke-width=\"{:.3}\"",
                        stroke.svg_colour(),
                        width
                    ));
                    if let Some(&stroke_style) = extras.path_dash.get(&shape.path_ref) {
                        match stroke_style {
                            crate::elements::StrokeStyle::Solid => {}
                            crate::elements::StrokeStyle::Dashed => {
                                attributes.push_str(&format!(
                                    " stroke-dasharray=\"{:.3} {:.3}\"",
                                    width * 3.0,
                                    width * 2.0
                                ));
                            }
                            crate::elements::StrokeStyle::Dotted => {
                                attributes.push_str(&format!(
                                    " stroke-dasharray=\"{:.3} {:.3}\" stroke-linecap=\"round\"",
                                    width, width
                                ));
                            }
                        }
                    }
                }
                svg.push_str(&format!("<path d=\"{data}\"{attributes}/>"));
            }
            Item::Picture(picture) => {
                let fit = if picture.exact { "none" } else if picture.fits_inside() { "xMidYMid meet" } else { "xMidYMid slice" };
                svg.push_str(&format!(
                    "<image x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\" preserveAspectRatio=\"{fit}\" href=\"{}\"/>",
                    picture.x,
                    picture.y,
                    picture.width,
                    picture.height,
                    picture.data.data_uri()
                ));
            }
            Item::Shadow(shadow) => {
                let blurred = shadow.blur > 0.01;
                let blur = blurred.then_some(ids.blur);
                if blurred {
                    ids.blur += 1;
                }
                svg.push_str(&shadow_svg(scene, shadow, blur));
            }
            Item::Group(group) => {
                let post_order_id = ids.group_cursor + count_groups(&group.items);
                let mut attributes = String::new();
                if group.alpha < 0.999 {
                    attributes.push_str(&format!(" opacity=\"{:.3}\"", group.alpha));
                }
                if let Some(transform) = group.transform.filter(|t| t.projection.is_none()) {
                    if let Some(extra) = transform.extra {
                        use crate::LayerAffine as Affine;
                        let [a, b, c, d, e, f] = Affine::translate(transform.tx, transform.ty)
                            .compose(Affine::rotate(transform.degrees).compose(Affine::scale(transform.sx, transform.sy))
                                .compose(extra).about((transform.cx, transform.cy))).0;
                        attributes.push_str(&format!(
                            " transform=\"matrix({a:.8} {b:.8} {c:.8} {d:.8} {e:.5} {f:.5})\""
                        ));
                    } else {
                        let reflection = if transform.sx == 1.0 && transform.sy == 1.0 {
                            String::new()
                        } else {
                            format!(
                                " translate({:.3} {:.3}) scale({} {}) translate({:.3} {:.3})",
                                transform.cx,
                                transform.cy,
                                transform.sx,
                                transform.sy,
                                -transform.cx,
                                -transform.cy
                            )
                        };
                        let shift = if transform.tx == 0.0 && transform.ty == 0.0 {
                            String::new()
                        } else {
                            format!("translate({:.3} {:.3}) ", transform.tx, transform.ty)
                        };
                        attributes.push_str(&format!(
                            " transform=\"{shift}rotate({:.4} {:.3} {:.3}){}\"",
                            transform.degrees, transform.cx, transform.cy, reflection
                        ));
                    }
                }
                if group.clip.is_some() {
                    attributes.push_str(&format!(" clip-path=\"url(#clip{})\"", ids.clip));
                    ids.clip += 1;
                }
                let mut filters = Vec::new();
                if group.color_filter.is_some() {
                    filters.push(format!("url(#cf{})", ids.color_filter));
                    ids.color_filter += 1;
                }
                if let Some(effect) = extras.group_effects.get(&post_order_id) {
                    if effect.layer_blur > 0.01 {
                        filters.push(format!("url(#lblur{post_order_id})"));
                    }
                    if !effect.blend_mode.is_normal() {
                        attributes.push_str(&format!(
                            " style=\"mix-blend-mode:{}\"",
                            effect.blend_mode.as_str()
                        ));
                    }
                }
                if !filters.is_empty() {
                    attributes.push_str(&format!(" filter=\"{}\"", filters.join(" ")));
                }
                svg.push_str(&format!("<g{attributes}>"));
                if let Some((matrix, rect)) = group.transform.and_then(|t| t.projection) {
                    if let Some(image) = projected_picture(scene, &group.items, matrix, rect) {
                        write_items(svg, scene, extras, &[Item::Picture(image)], ids);
                        let (mut clips, mut blurs, mut filters) = (vec![], vec![], vec![]);
                        collect_defs(&group.items, &mut clips, &mut blurs, &mut filters);
                        ids.clip += clips.len();
                        ids.blur += blurs.len();
                        ids.color_filter += filters.len();
                        ids.group_cursor += count_groups(&group.items);
                    } else {
                        write_items(svg, scene, extras, &group.items, ids);
                    }
                } else {
                    write_items(svg, scene, extras, &group.items, ids);
                }
                ids.group_cursor += 1;
                svg.push_str("</g>");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fontdb::{Family, Query, Stretch, Style, Weight};
    use ttf_parser::Face;
    const ARCHIVO: &[u8] = include_bytes!("../assets/Archivo-variable.ttf");

    #[test]
    fn boundary_background_is_painted_in_svg_png_and_pdf() {
        let mut project = Project::new(
            "Background".into(),
            crate::model::Viewport {
                width: 16,
                height: 16,
            },
            crate::model::Appearance::Dark,
        )
        .unwrap();
        assert_eq!(project.pages[0].background, "#ffffff");
        project.pages[0].background = "#123456".into();
        let page = &project.pages[0];
        let svg = boundary_svg(&project, page, page.base_size_id()).unwrap();
        assert!(svg.contains("<rect width=\"100%\" height=\"100%\" fill=\"#123456\"/>"));
        let png = boundary_png(&project, page, page.base_size_id()).unwrap();
        let pixels = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(pixels.get_pixel(0, 0).0, [18, 52, 86, 255]);
        let rendered = RenderPage::new(&project, page, page.base_size_id()).unwrap();
        let pdf = slide_pdf(&project, &[rendered]).unwrap();
        let pdf = String::from_utf8_lossy(&pdf);
        assert!(pdf.contains("0.071 0.204 0.337 rg 0 0 12.000 12.000 re f"));
    }

    #[test]
    fn svg_picture_keeps_its_edges_in_a_mismatched_frame() {
        let mut project = Project::new(
            "Picture fit".into(),
            crate::model::Viewport {
                width: 150,
                height: 160,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="20">
            <rect width="100" height="20" fill="#0000ff"/>
            <rect width="10" height="20" fill="#ff0000"/>
            <rect x="90" width="10" height="20" fill="#00ff00"/>
        </svg>"##;
        let mut png = std::io::Cursor::new(Vec::new());
        let raster = image::RgbImage::from_fn(100, 20, |x, _| {
            image::Rgb(if x < 10 {
                [255, 0, 0]
            } else if x >= 90 {
                [0, 255, 0]
            } else {
                [0, 0, 255]
            })
        });
        raster.write_to(&mut png, image::ImageFormat::Png).unwrap();
        for (mime, bytes, y) in [
            ("image/svg+xml", svg.as_slice(), 10.0),
            ("image/png", png.get_ref().as_slice(), 85.0),
        ] {
            let uri = crate::limits::image_data_uri(mime, bytes);
            let (id, uri) = Project::prepare_picture(&uri, 100).unwrap();
            project
                .pictures
                .insert(id, crate::PictureData::from_data_uri(&uri).unwrap());
            let mut image = crate::element_edit::empty_element(
                ElementKind::Image,
                rect(10.0, y, 100.0, 60.0),
            );
            image.image = Some(id);
            project.pages[0].sizes[0].elements.push(image);
        }
        let page = &project.pages[0];
        let png = boundary_png(&project, page, page.base_size_id()).unwrap();
        let pixels = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(pixels.get_pixel(15, 40).0, [255, 0, 0]);
        assert_eq!(pixels.get_pixel(105, 40).0, [0, 255, 0]);
        assert_eq!(pixels.get_pixel(15, 20).0, [255, 255, 255]);
        assert_eq!(pixels.get_pixel(15, 95).0, [0, 0, 255]);

        let render = RenderPage::new(&project, page, page.base_size_id()).unwrap();
        let pdf = slide_pdf(&project, &[render]).unwrap();
        let pdf = String::from_utf8_lossy(&pdf);
        assert!(pdf.contains("75.000 0 0 15.000 7.500 82.500 cm\n/Im0 Do"));
        assert!(pdf.contains("225.000 0 0 45.000 -67.500 11.250 cm\n/Im1 Do"));
    }

    #[test]
    fn an_embed_draws_the_framed_page_and_never_the_page_it_sits_on() {
        let project = Project::new(
            "Frames".into(),
            crate::model::Viewport {
                width: 400,
                height: 300,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let mut project = project
            .apply(
                project.revision,
                crate::commands::Command::AddCanvasPage {
                    name: "About".into(),
                    path: "/about".into(),
                    size: crate::model::PageSize {
                        elements: Default::default(),
                        code: None,
                        id: uuid::Uuid::new_v4(),
                        label: "Desktop".into(),
                        width: 800,
                        height: 600,
                        kind: crate::model::BoundaryKind::Page,
                        x: 0.0,
                        y: 1000.0,
                    },
                    moves: vec![],
                    reference: vec![],
                },
            )
            .unwrap();
        let mut framed =
            crate::element_edit::empty_element(ElementKind::Text, rect(20.0, 20.0, 200.0, 40.0));
        framed.text = "Framed".into();
        project.pages[1].sizes[0].elements = vec![framed].into();
        let mut embed =
            crate::element_edit::empty_element(ElementKind::Embed, rect(10.0, 10.0, 200.0, 100.0));
        embed.url = Some("/about".into());
        project.pages[0].sizes[0].elements = vec![embed.clone()].into();
        let page = &project.pages[0];
        let svg = boundary_svg(&project, page, page.base_size_id()).unwrap();
        assert!(svg.matches("<path").count() > 1, "{svg}");
        assert!(svg.contains("scale(0.25 0.25)"), "{svg}");
        embed.url = Some(project.pages[0].path.clone());
        project.pages[0].sizes[0].elements = vec![embed].into();
        let page = &project.pages[0];
        let svg = boundary_svg(&project, page, page.base_size_id()).unwrap();
        assert!(!svg.contains("scale("), "{svg}");
        assert!(svg.matches("<path").count() <= 1, "{svg}");
    }

    fn first_badge_glyph(element: &Element, label: &str) -> String {
        let mut fonts = FontSet::new();
        let mut target = scene();
        let mut items = Vec::new();
        paint_badge(&mut target, &mut fonts, element.rect, label, &mut items);
        items
            .iter()
            .find_map(|item| match item {
                Item::Shape(Shape { path_ref, .. }) => Some(target.paths[*path_ref].svg_data()),
                _ => None,
            })
            .expect("badge glyph outline")
    }

    #[test]
    fn canvas_snapshots_paint_card_badges_but_exports_do_not() {
        let mut project = Project::new(
            "Cards".into(),
            crate::model::Viewport {
                width: 400,
                height: 600,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let mut elements = vec![
            crate::element_edit::empty_element(
                ElementKind::Code {
                    language: "Rust".into(),
                    source: String::new(),
                },
                rect(10.0, 10.0, 200.0, 100.0),
            ),
            crate::element_edit::empty_element(
                ElementKind::Video,
                rect(10.0, 130.0, 200.0, 100.0),
            ),
            crate::element_edit::empty_element(
                ElementKind::Audio,
                rect(10.0, 250.0, 200.0, 100.0),
            ),
            crate::element_edit::empty_element(
                ElementKind::Embed,
                rect(10.0, 370.0, 200.0, 100.0),
            ),
        ];
        for element in &mut elements {
            element.style.fill = None;
            element.style.stroke.color = None;
        }
        elements[3].url = Some("https://example.com/embed".into());
        project.pages[0].sizes[0].elements = elements.clone().into();
        let page = &project.pages[0];
        let canvas = canvas_snapshot_for_elements(
            &project,
            page.id,
            page.base_size_id(),
            elements.clone(),
        )
        .unwrap()
        .svg;
        let export = boundary_svg(&project, page, page.base_size_id()).unwrap();
        for (element, label) in elements.iter().zip(["RUST", "VIDEO", "AUDIO", "EMBED"]) {
            let glyph = first_badge_glyph(element, label);
            assert!(canvas.contains(&glyph), "{label} badge glyph in canvas");
            assert!(!export.contains(&glyph), "{label} badge stays editor-only");
        }
    }

    #[test]
    fn boundary_png_zero_height_line_preserves_six_pixel_stroke() {
        let mut project = Project::new(
            "Line".into(),
            crate::model::Viewport {
                width: 40,
                height: 40,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let mut line =
            crate::element_edit::empty_element(ElementKind::Line, rect(5.0, 20.0, 30.0, 0.0));
        line.style.stroke.width = 6.0;
        line.style.stroke.color = Some("#000000".into());
        project.pages[0].sizes[0].elements.push(line);
        let page = &project.pages[0];
        let png = boundary_png(&project, page, page.base_size_id()).unwrap();
        let pixels = image::load_from_memory(&png).unwrap().to_rgba8();
        let painted: Vec<_> = (0..pixels.height())
            .filter(|y| pixels.get_pixel(20, *y)[0] < 200)
            .collect();
        assert!(
            (6..=7).contains(&painted.len()),
            "painted rows: {painted:?}"
        );
        assert!(painted.first().unwrap() < &20 && painted.last().unwrap() > &20);
    }

    const INK: Rgba = Rgba {
        r: 0,
        g: 0,
        b: 0,
        a: 1.0,
    };

    fn scene() -> Scene {
        Scene {
            width: 200.0,
            height: 100.0,
            background: Rgba {
                r: 255,
                g: 255,
                b: 255,
                a: 1.0,
            },
            paths: Vec::new(),
            items: Vec::new(),
            editor_badges: false,
            bounds: Default::default(),
        }
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn boxed(scene: &mut Scene, at: Rect) -> Item {
        let path_ref = scene.push_path(Path::rect(at, 0.0));
        Item::Shape(Shape {
            path_ref,
            fill: Some(INK),
            stroke: None,
        })
    }

    fn group(transform: Option<LayerTransform>, alpha: f64, items: Vec<Item>) -> Item {
        Item::Group(Group {
            clip: None,
            transform,
            alpha,
            color_filter: None,
            items,
        })
    }

    #[test]
    fn perspective_software_render_warps_pixels_and_keeps_empty_corners_clear() {
        let mut scene = scene();
        let rect = rect(30., 10., 120., 80.);
        let item = boxed(&mut scene, rect);
        let matrix = crate::ArtworkTransform::for_quad(
            rect, [(55., 10.), (125., 10.), (150., 90.), (30., 90.)],
        ).unwrap().about((-90., -50.)).centered().unwrap();
        scene.items.push(group(Some(LayerTransform {
            projection: Some((matrix, rect)),
            extra: None,
            sx: 1., sy: 1., degrees: 0., cx: 90., cy: 50., tx: 0., ty: 0.,
        }), 1., vec![item]));
        let png = rasterize(&scene_svg(&scene), scene.width, scene.height).unwrap();
        let image = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(image.get_pixel(39, 15).0, [255, 255, 255, 255]);
        for (x, y) in [(90, 15), (90, 50), (39, 84)] {
            assert_eq!(image.get_pixel(x, y).0, [INK.r, INK.g, INK.b, 255]);
        }
        let pdf = pdf::deck(&[scene]).unwrap();
        assert!(pdf.windows(b"/Subtype /Image".len()).any(|w| w == b"/Subtype /Image"));
    }

    #[test]
    fn a_rotated_layer_turns_about_its_centre_with_its_children() {
        let mut upright = scene();
        let plain = boxed(&mut upright, rect(10.0, 10.0, 20.0, 20.0));
        upright.items.push(plain);
        let mut turned = scene();
        let child = boxed(&mut turned, rect(10.0, 10.0, 20.0, 20.0));
        turned.items.push(group(
            Some(LayerTransform {
                extra: None,
            projection: None,
                sx: 1.0,
                sy: 1.0,
                degrees: 45.0,
                cx: 50.0,
                cy: 25.0,
                tx: 0.0,
                ty: 0.0,
            }),
            1.0,
            vec![child],
        ));
        let turned_svg = scene_svg(&turned);
        assert!(
            turned_svg.contains("transform=\"rotate(45.0000 50.000 25.000)\""),
            "{turned_svg}"
        );
        assert_ne!(scene_svg(&upright), turned_svg);
    }

    #[test]
    fn reflection_moves_a_child_about_the_layer_centre_in_svg_and_png() {
        let mut reflected = scene();
        let child = boxed(&mut reflected, rect(10.0, 10.0, 20.0, 20.0));
        reflected.items.push(group(
            Some(LayerTransform {
                extra: None,
            projection: None,
                sx: -1.0,
                sy: 1.0,
                degrees: 0.0,
                cx: 50.0,
                cy: 25.0,
                tx: 0.0,
                ty: 0.0,
            }),
            1.0,
            vec![child],
        ));
        let mut expected = scene();
        let child = boxed(&mut expected, rect(70.0, 10.0, 20.0, 20.0));
        expected.items.push(child);
        let svg = scene_svg(&reflected);
        assert!(svg.contains("scale(-1 1)"), "{svg}");
        assert_eq!(
            rasterize(&svg, reflected.width, reflected.height).unwrap(),
            rasterize(&scene_svg(&expected), expected.width, expected.height).unwrap()
        );
    }

    #[test]
    fn artwork_scale_and_offset_are_identical_to_explicit_svg_geometry() {
        let mut actual = scene();
        let item = boxed(&mut actual, rect(10., 20., 20., 10.));
        actual.items.push(group(Some(LayerTransform {
            extra: Some(crate::LayerAffine([2., 0., 0., 1., 7., 4.])),
            projection: None,
            sx: 1., sy: 1., degrees: 0., cx: 10., cy: 20., tx: 0., ty: 0.,
        }), 1., vec![item]));
        let mut expected = scene();
        let item = boxed(&mut expected, rect(17., 24., 40., 10.));
        expected.items.push(item);
        assert_eq!(
            rasterize(&scene_svg(&actual), actual.width, actual.height).unwrap(),
            rasterize(&scene_svg(&expected), expected.width, expected.height).unwrap(),
        );
    }

    #[test]
    fn shadow_blur_is_a_gaussian_of_half_its_css_radius() {
        let hard = Shadow {
            shape: ShadowShape::Rect {
                rect: rect(20.0, 20.0, 60.0, 40.0),
                radius: 4.0,
            },
            fill: INK,
            blur: 0.0,
        };
        let soft = Shadow {
            blur: 20.0,
            ..hard.clone()
        };
        let mut sharp_scene = scene();
        sharp_scene.items.push(Item::Shadow(hard));
        let mut blurred_scene = scene();
        blurred_scene.items.push(Item::Shadow(soft));
        let sharp_svg = scene_svg(&sharp_scene);
        let blurred_svg = scene_svg(&blurred_scene);
        assert!(!sharp_svg.contains("feGaussianBlur"), "{sharp_svg}");
        assert!(
            blurred_svg.contains("<feGaussianBlur stdDeviation=\"10.000\"/>"),
            "{blurred_svg}"
        );
        assert_ne!(sharp_svg, blurred_svg);
    }

    #[test]
    fn a_pdf_embeds_a_blurred_shadow_and_carries_rotation() {
        let mut page = scene();
        let child = boxed(&mut page, rect(20.0, 20.0, 60.0, 40.0));
        page.items.push(Item::Shadow(Shadow {
            shape: ShadowShape::Ellipse(rect(20.0, 20.0, 60.0, 40.0)),
            fill: Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 0.4,
            },
            blur: 20.0,
        }));
        page.items.push(Item::Group(Group {
            clip: Some(Clip {
                rect: rect(20.0, 20.0, 60.0, 40.0),
                radius: 8.0,
            }),
            transform: Some(LayerTransform {
                extra: None,
            projection: None,
                sx: 1.0,
                sy: 1.0,
                degrees: 30.0,
                cx: 50.0,
                cy: 40.0,
                tx: 0.0,
                ty: 0.0,
            }),
            alpha: 0.5,
            color_filter: None,
            items: vec![child],
        }));
        let pdf = pdf::deck(&[page]).unwrap();
        assert!(pdf.starts_with(b"%PDF-1."));
        assert!(pdf.windows(6).any(|window| window == b"%%EOF\n"));
        let content = String::from_utf8_lossy(&pdf);
        assert!(content.contains("/ExtGState"), "opacity states are listed");
        assert!(content.contains(" cm\n"), "the rotation is a matrix");
        assert!(
            content.contains("/Subtype /Image"),
            "the blurred shadow is embedded"
        );
        assert!(content.contains("/SMask"), "the blur has a soft alpha mask");
    }

    #[test]
    fn opacity_multiplies_down_the_tree() {
        let mut outer = scene();
        let child = boxed(&mut outer, rect(10.0, 10.0, 20.0, 20.0));
        outer
            .items
            .push(group(None, 0.5, vec![group(None, 0.5, vec![child])]));
        let svg = scene_svg(&outer);
        assert_eq!(svg.matches("opacity=\"0.500\"").count(), 2, "{svg}");
    }

    #[test]
    fn resolver_uses_archivo_only_when_requested_or_missing() {
        let explicit = resolve_font(" 'Archivo' ", 700, true);
        let missing = resolve_font("Desegnos nonexistent font 987654", 700, true);
        assert!(explicit.bundled && !explicit.fell_back);
        assert!(missing.bundled && missing.fell_back);
        assert_eq!(explicit.id, missing.id);
        assert_eq!(explicit.bytes.as_slice(), ARCHIVO);
        let list = resolve_font("Desegnos nonexistent font 987654, Archivo", 400, false);
        assert!(!list.fell_back);
        assert_eq!(list.id, explicit.id);
    }

    #[test]
    fn a_missing_serif_family_keeps_a_serif_look() {
        let generic = resolve_font("serif", 400, false);
        let missing = resolve_font("Desegnos missing Times 987654", 400, false);
        if !generic.bundled {
            assert_eq!(missing.id, generic.id);
        }
        let sans = resolve_font("Desegnos missing font 987654", 400, false);
        assert!(sans.bundled && sans.fell_back);
    }

    #[test]
    fn generic_families_resolve_to_faces_that_draw_latin_text() {
        for family in [
            "serif",
            "sans-serif",
            "monospace",
            "cursive",
            "fantasy",
            "Georgia, serif",
        ] {
            let resolved = resolve_font(family, 400, false);
            let face = Face::parse(&resolved.bytes, resolved.index).unwrap();
            let glyph = face
                .glyph_index('a')
                .unwrap_or_else(|| panic!("{family} has no glyph for 'a'"));
            if let Some(name) = face.glyph_name(glyph) {
                assert_eq!(name, "a", "{family} draws 'a' with the glyph {name}");
            }
        }
    }

    #[test]
    fn resolver_matches_fontdb_style_selection() {
        let database = system_fonts();
        let query = Query {
            families: &[Family::SansSerif],
            weight: Weight(700),
            stretch: Stretch::Normal,
            style: Style::Italic,
        };
        if let Some(id) = database.query(&query) {
            let resolved = resolve_font("system-ui", 700, true);
            assert!(!resolved.fell_back);
            database
                .with_face_data(id, |bytes, index| {
                    assert_eq!(resolved.bytes.as_slice(), bytes);
                    assert_eq!(resolved.index, index);
                })
                .unwrap();
            let alias = resolve_font("sans-serif", 700, true);
            assert_eq!(resolved.id, alias.id);
            assert!(std::sync::Arc::ptr_eq(&resolved.bytes, &alias.bytes));
        }
    }

    #[test]
    fn a_generic_family_maps_to_its_system_face() {
        assert!(matches!(generic_family("Sans-Serif"), Family::SansSerif));
        assert!(matches!(generic_family("system-ui"), Family::SansSerif));
        assert!(matches!(generic_family("serif"), Family::Serif));
        assert!(matches!(generic_family("monospace"), Family::Monospace));
        assert!(matches!(generic_family("'Archivo'"), Family::Name(name) if name == "'Archivo'"));

        let mut fonts = FontSet::new();
        assert_eq!(fonts.primary("Archivo", 400, false), 0, "the bundled face");
        assert_eq!(
            fonts.primary("No Such Family, Anywhere", 400, false),
            0,
            "the last resort"
        );
        assert!(fonts.primary("system-ui, sans-serif", 400, false) != 0);
    }

    fn distinct_monospace_and_serif() -> bool {
        let mut fonts = FontSet::new();
        let monospace = fonts.primary("monospace", 400, false);
        let serif = fonts.primary("serif", 400, false);
        monospace != 0 && serif != 0 && monospace != serif
    }

    fn text_element(family: &str) -> Element {
        let mut element =
            crate::element_edit::empty_element(ElementKind::Text, rect(0.0, 0.0, 120.0, 40.0));
        element.text = "Handgloves 123".into();
        element.style.text_style.font_family = family.into();
        element
    }

    #[test]
    fn text_controls_use_stored_alignment_and_decoration() {
        for kind in [
            ElementKind::Text,
            ElementKind::Button,
            ElementKind::Link,
            ElementKind::Input {
                input_type: crate::elements::InputType::Text,
            },
            ElementKind::Textarea,
            ElementKind::Select { options: vec![] },
            ElementKind::Checkbox,
            ElementKind::Radio,
        ] {
            let mut element = text_element("Archivo");
            element.kind = kind;
            for align in [TextAlign::Left, TextAlign::Center, TextAlign::Right] {
                element.style.text_style.align = align;
                assert_eq!(text_box(&element, element.rect).1, align);
            }
            let mut fonts = FontSet::new();
            let mut target = scene();
            let mut extras = SvgExtras::default();
            let mut plain = Vec::new();
            paint_text(
                &mut target,
                &mut extras,
                &mut fonts,
                &element,
                element.rect,
                element.rect.width,
                &mut plain,
            );
            for decoration in [
                crate::elements::TextDecoration::Underline,
                crate::elements::TextDecoration::LineThrough,
            ] {
                element.style.text_style.decoration = Some(decoration);
                let mut decorated = Vec::new();
                paint_text(
                    &mut target,
                    &mut extras,
                    &mut fonts,
                    &element,
                    element.rect,
                    element.rect.width,
                    &mut decorated,
                );
                let (boxed, _) = text_box(&element, element.rect);
                let lines = wrap_text(
                    &mut fonts,
                    &element.text,
                    &element.style.text_style,
                    boxed.width,
                    wraps(&element.kind),
                )
                .len();
                assert_eq!(decorated.len(), plain.len() + lines);
            }
        }
    }

    fn text_svg(family: &str) -> String {
        let element = text_element(family);
        let mut fonts = FontSet::new();
        let mut target = scene();
        let mut extras = SvgExtras::default();
        let mut items = Vec::new();
        paint_text(
            &mut target,
            &mut extras,
            &mut fonts,
            &element,
            element.rect,
            element.rect.width,
            &mut items,
        );
        target.items.extend(items);
        scene_svg(&target)
    }

    #[test]
    fn the_font_family_changes_the_outlines() {
        if !distinct_monospace_and_serif() {
            return;
        }
        let monospace = text_svg("monospace");
        let serif = text_svg("serif");
        assert!(monospace.contains("<path"), "text is outlines, not a font");
        assert_ne!(monospace, serif);
    }

    #[test]
    fn text_wraps_at_its_width_and_never_in_a_single_line_control() {
        let mut fonts = FontSet::new();
        let element = text_element("Archivo");
        let style = &element.style.text_style;
        assert!(wrap_text(&mut fonts, "one two three four five six", style, 60.0, true).len() > 1);
        assert_eq!(
            wrap_text(
                &mut fonts,
                "one two three four five six",
                style,
                60.0,
                false
            )
            .len(),
            1
        );
        assert!(!wraps(&ElementKind::Button));
        assert!(wraps(&ElementKind::Text));
    }

    #[test]
    fn fit_text_wraps_at_boundary_and_syncs_the_painted_size() {
        let mut project = Project::new(
            "Phone".into(),
            crate::model::Viewport {
                width: 390,
                height: 844,
            },
            crate::model::Appearance::Dark,
        )
        .unwrap();
        use crate::text_layout::sync_layout_fit_rects;

        let original = project.clone();
        let mut heading = text_element("Archivo");
        heading.rect = rect(104.0, 0.0, 800.0, 60.0);
        heading.text = "A heading that wraps inside the phone boundary".into();
        heading.style.text_style.size = 48.0;
        heading.style.sizing.width = crate::elements::SizingMode::Fit;
        heading.style.sizing.height = crate::elements::SizingMode::Fit;
        project.pages[0].sizes[0].elements = vec![heading].into();
        assert!(sync_layout_fit_rects(&original, &mut project));
        let heading = &project.pages[0].sizes[0].elements[0];
        assert_eq!(heading.rect.width, 286.0);
        let mut fonts = FontSet::new();
        let lines = wrap_text(
            &mut fonts,
            &heading.text,
            &heading.style.text_style,
            286.0,
            true,
        );
        assert!(lines.len() > 1);
        assert_eq!(
            heading.rect.height,
            (lines.len() as f64 * line_height(&heading.style.text_style)).ceil() + 1.0
        );
        let painted = sized_in(&mut fonts, heading, rect(0.0, 0.0, 390.0, 844.0));
        assert_eq!(painted, heading.rect);
        assert_eq!(
            resolve_auto_size(&mut fonts, heading, painted, painted.width),
            painted
        );
        let page = &project.pages[0];
        let svg = boundary_svg(&project, page, page.base_size_id()).unwrap();
        let mut fixed_project = project.clone();
        fixed_project.pages[0].sizes[0].elements[0].style.sizing.width = crate::elements::SizingMode::Fixed;
        fixed_project.pages[0].sizes[0].elements[0].style.sizing.height = crate::elements::SizingMode::Fixed;
        let page = &fixed_project.pages[0];
        assert_eq!(
            svg,
            boundary_svg(&fixed_project, page, page.base_size_id()).unwrap()
        );
        let before = project.clone();
        assert!(!sync_layout_fit_rects(&before, &mut project));
        assert_eq!(project.pages[0], before.pages[0]);

        let mut parent =
            crate::element_edit::empty_element(ElementKind::Box, rect(0.0, 0.0, 240.0, 600.0));
        let before = project.clone();
        parent.children = project.pages[0].sizes[0].elements.to_vec();
        project.pages[0].sizes[0].elements = vec![parent].into();
        assert!(sync_layout_fit_rects(&before, &mut project));
        assert_eq!(project.pages[0].sizes[0].elements[0].children[0].rect.width, 136.0);
        let before = project.clone();
        project.pages[0].sizes[0].elements[0].layout = ElementLayout::Stack {
            direction: crate::elements::StackDirection::Column,
            gap: 0.0,
            padding: 20.0,
            align: StackAlign::Start,
            justify: StackJustify::Start,
            wrap: false,
        };
        assert!(sync_layout_fit_rects(&before, &mut project));
        assert_eq!(project.pages[0].sizes[0].elements[0].children[0].rect.width, 200.0);

        let before = project.clone();
        project.pages[0].sizes[0].elements[0].style.sizing.width = crate::elements::SizingMode::Fit;
        project.pages[0].sizes[0].elements[0].style.sizing.height = crate::elements::SizingMode::Fit;
        project.pages[0].sizes[0].elements[0].style.sizing.max_width = Some(160.0);
        assert!(sync_layout_fit_rects(&before, &mut project));
        let parent = &project.pages[0].sizes[0].elements[0];
        assert_eq!(parent.rect.width, 160.0);
        assert_eq!(parent.children[0].rect.width, 120.0);
        assert_eq!(parent.rect.height, parent.children[0].rect.height + 40.0);

        for kind in [
            ElementKind::Button,
            ElementKind::Link,
            ElementKind::Input {
                input_type: crate::elements::InputType::Text,
            },
        ] {
            let mut control = project.pages[0].sizes[0].elements[0].children[0].clone();
            control.kind = kind;
            let measured = sized_in(&mut fonts, &control, rect(0.0, 0.0, 390.0, 844.0));
            assert_eq!(measured.width, 286.0);
            assert_eq!(
                measured.height,
                line_height(&control.style.text_style).ceil() + 1.0
            );
        }
        let mut fixed = project.pages[0].sizes[0].elements[0].children[0].clone();
        fixed.style.sizing.width = crate::elements::SizingMode::Fixed;
        fixed.rect.width = 800.0;
        assert_eq!(
            sized_in(&mut fonts, &fixed, rect(0.0, 0.0, 390.0, 844.0)).width,
            800.0
        );
    }

    #[test]
    fn fill_reaches_parent_edge_and_hug_uses_child_bounds_with_limits() {
        let mut fonts = FontSet::new();
        let mut child =
            crate::element_edit::empty_element(ElementKind::Box, rect(20.0, 10.0, 40.0, 30.0));
        child.style.sizing.width = crate::elements::SizingMode::Fill;
        child.style.sizing.height = crate::elements::SizingMode::Fill;
        child.style.sizing.max_width = Some(70.0);
        let filled = sized_in(&mut fonts, &child, rect(0.0, 0.0, 100.0, 90.0));
        assert_eq!((filled.width, filled.height), (70.0, 80.0));
        let mut parent =
            crate::element_edit::empty_element(ElementKind::Box, rect(0.0, 0.0, 200.0, 200.0));
        parent.style.sizing.width = crate::elements::SizingMode::Fit;
        parent.style.sizing.height = crate::elements::SizingMode::Fit;
        parent.children.push(child);
        let hugged = resolve_auto_size(&mut fonts, &parent, parent.rect, f64::INFINITY);
        assert_eq!((hugged.width, hugged.height), (60.0, 40.0));
        parent.layout = ElementLayout::Stack {
            direction: crate::elements::StackDirection::Row,
            gap: 8.0,
            padding: 4.0,
            align: StackAlign::Start,
            justify: StackJustify::Start,
            wrap: false,
        };
        let hugged = resolve_auto_size(&mut fonts, &parent, parent.rect, f64::INFINITY);
        assert_eq!((hugged.width, hugged.height), (48.0, 38.0));
    }

    fn painted_boxes(scene: &Scene, items: &[Item]) -> Vec<Rect> {
        let mut boxes = Vec::new();
        for item in items {
            match item {
                Item::Shape(Shape { path_ref, .. }) => {
                    let point = |index: usize| match scene.paths[*path_ref].segments[index] {
                        Segment::Move(point) | Segment::Line(point) => point,
                        _ => panic!("a box outline starts with two corners"),
                    };
                    let (origin, across, down) = (point(0), point(1), point(2));
                    boxes.push(rect(
                        origin.x,
                        origin.y,
                        across.x - origin.x,
                        down.y - origin.y,
                    ));
                }
                Item::Group(group) => boxes.extend(painted_boxes(scene, &group.items)),
                _ => {}
            }
        }
        boxes
    }

    #[test]
    fn uneven_padding_insets_children_and_hug_on_each_named_side() {
        let mut fonts = FontSet::new();
        let mut parent =
            crate::element_edit::empty_element(ElementKind::Box, rect(0.0, 0.0, 200.0, 200.0));
        parent.style.sizing.width = crate::elements::SizingMode::Fit;
        parent.style.sizing.height = crate::elements::SizingMode::Fit;
        parent.style.padding = Some(crate::elements::ElementPadding {
            top: 8.0,
            right: 16.0,
            bottom: 4.0,
            left: 24.0,
        });
        parent.layout = ElementLayout::Stack {
            direction: crate::elements::StackDirection::Column,
            gap: 6.0,
            padding: 2.0,
            align: StackAlign::Start,
            justify: StackJustify::Start,
            wrap: false,
        };
        let mut first =
            crate::element_edit::empty_element(ElementKind::Box, rect(0.0, 0.0, 40.0, 20.0));
        let mut second =
            crate::element_edit::empty_element(ElementKind::Box, rect(0.0, 0.0, 30.0, 10.0));
        for child in [&mut first, &mut second] {
            child.style.fill = Some("#000000".into());
        }
        parent.children = vec![first, second];
        let hugged = resolve_auto_size(&mut fonts, &parent, parent.rect, f64::INFINITY);
        assert_eq!(
            (hugged.width, hugged.height),
            (80.0, 48.0),
            "40 wide + 24 left + 16 right, 20 + 6 + 10 tall + 8 top + 4 bottom"
        );

        let project = Project::new(
            "Padding".into(),
            crate::model::Viewport {
                width: 200,
                height: 200,
            },
            crate::model::Appearance::Dark,
        )
        .unwrap();
        let mut target = scene();
        let mut extras = SvgExtras::default();
        let mut items = Vec::new();
        let mut auto_size = AutoSizeCache::default();
        paint_children(
            &project,
            &mut target,
            &mut extras,
            &mut fonts,
            &mut auto_size,
            &parent,
            parent.rect,
            &mut items,
            &[],
        );
        assert_eq!(
            painted_boxes(&target, &items),
            vec![rect(24.0, 8.0, 40.0, 20.0), rect(24.0, 34.0, 30.0, 10.0)]
        );

        parent.style.padding = None;
        let uniform = resolve_auto_size(&mut fonts, &parent, parent.rect, f64::INFINITY);
        assert_eq!(
            (uniform.width, uniform.height),
            (44.0, 40.0),
            "the layout's all-sides padding remains the fallback"
        );
    }

    #[test]
    fn a_text_layer_without_a_size_takes_the_size_of_its_text() {
        let mut fonts = FontSet::new();
        let mut element = text_element("Archivo");
        element.rect = rect(0.0, 0.0, 0.0, 0.0);
        let at = resolve_auto_size(&mut fonts, &element, element.rect, f64::INFINITY);
        assert!(at.width > 1.0, "{at:?}");
        assert!(at.height > element.style.text_style.size, "{at:?}");
    }

    #[test]
    fn color_filter_grayscale_desaturates_rendered_png() {
        let mut project = Project::new(
            "Filter".into(),
            crate::model::Viewport {
                width: 100,
                height: 100,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let mut swatch =
            crate::element_edit::empty_element(ElementKind::Box, rect(0.0, 0.0, 40.0, 40.0));
        swatch.style.fill = Some("#e03020".into());
        swatch.style.color_filter = Some(crate::elements::ColorFilter {
            kind: crate::elements::ColorFilterKind::Grayscale,
            strength: 1.0,
        });
        project.pages[0].sizes[0].elements = vec![swatch].into();
        let page = &project.pages[0];
        let png = boundary_png(&project, page, page.base_size_id()).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        let pixel = img.get_pixel(20, 20);
        assert!(
            (pixel[0] as i16 - pixel[1] as i16).abs() <= 2
                && (pixel[1] as i16 - pixel[2] as i16).abs() <= 2,
            "expected grayscale pixel, got {pixel:?}"
        );
    }

    #[test]
    fn imported_artwork_tint_matches_website_filter_without_replacing_source() {
        use crate::{
            Command, ElementPatch, Session,
            elements::{ColorFilter, ColorFilterKind},
        };

        let mut project = Project::new(
            "Tint".into(),
            crate::model::Viewport { width: 100, height: 100 },
            crate::model::Appearance::Light,
        ).unwrap();
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="80"><rect width="40" height="80" fill="#f02040"/></svg>"##;
        let uri = crate::limits::image_data_uri("image/svg+xml", svg);
        let (picture, uri) = Project::prepare_picture(&uri, 100).unwrap();
        project
            .pictures
            .insert(picture, crate::PictureData::from_data_uri(&uri).unwrap());
        let mut element =
            crate::element_edit::empty_element(ElementKind::Image, rect(0., 0., 80., 80.));
        element.image = Some(picture);
        let id = element.id;
        let mut style = element.style.clone();
        let filter = ColorFilter {
            kind: ColorFilterKind::tint_from_hex("#20a060").unwrap(),
            strength: 0.5,
        };
        style.color_filter = Some(filter);
        let page = &mut project.pages[0];
        let (page_id, size_id) = (page.id, page.base_size_id());
        page.sizes[0].elements.push(element);
        let original_code = crate::generate_layout_code(&project, page_id, size_id).unwrap();
        project.pages[0].sizes[0].code = Some(original_code.clone().into());

        let mut session = Session::new(project).unwrap();
        session.execute(session.project().revision, Command::UpdateElements {
            page_id,
            patches: vec![ElementPatch { id, size_id: Some(size_id), style: Some(style), ..Default::default() }],
        }).unwrap();
        let project = session.project();
        let page = project.page(page_id).unwrap();
        let layout = page.size(size_id).unwrap();
        assert_eq!(layout.elements[0].image, Some(picture));
        assert_eq!(project.picture_uri(picture).as_deref(), Some(uri.as_str()));
        let code = layout.code.as_ref().unwrap();
        assert_eq!(code.html, original_code.html);
        let filter_id = filter.tint_id().unwrap();
        assert!(code.css.contains(&format!("filter: url(#{filter_id})")));
        assert!(!code.css.contains("/* desegnos-properties */"));
        let compiled = crate::CanvasDocument::for_editor_layout(project, page_id, size_id).unwrap();
        // HTML serializes an empty SVG node as start/end tags, not XML shorthand.
        let document = dom_query::Document::from(compiled.html.as_str());
        let selector = format!("[data-desegnos-tint-defs] #{filter_id} > [type='matrix']");
        let matrix = document.select(&selector).attr("values").unwrap();
        let coefficients: Vec<f64> = matrix.split_whitespace().map(|value| value.parse().unwrap()).collect();
        assert_eq!(coefficients.len(), 20);
        assert!(coefficients.iter().zip(filter.matrix()).all(|(actual, expected)| {
            (actual - expected).abs() < 0.0001
        }));
        assert!(compiled.css.contains(&format!("url(#{filter_id})")));
        let png = boundary_png(project, page, size_id).unwrap();
        let image = image::load_from_memory(&png).unwrap().to_rgb8();
        let blended = image.get_pixel(20, 20).0;
        assert!(
            blended.into_iter().zip([136, 96, 80]).all(|(actual, expected)| actual.abs_diff(expected) <= 1),
            "expected the exact half-strength tint within one raster rounding step, got {blended:?}"
        );
        assert_eq!(image.get_pixel(60, 20).0, [255, 255, 255], "transparent source stays transparent");

        session.undo().unwrap();
        assert_eq!(
            session.project().page(page_id).unwrap().size(size_id).unwrap().code.as_deref(),
            Some(&original_code)
        );
    }

    #[test]
    fn canvas_layout_bounds_matches_full_scene_bounds_across_layouts() {
        use crate::elements::{ElementPadding, SizingMode, StackDirection};

        let mut project = Project::new(
            "BoundsParity".into(),
            crate::model::Viewport {
                width: 640,
                height: 480,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();

        let mut fit_text = text_element("Auto-sized heading\nsecond line");
        fit_text.rect = rect(12.0, 16.0, 0.0, 0.0);
        fit_text.style.sizing.width = SizingMode::Fit;
        fit_text.style.sizing.height = SizingMode::Fit;

        let mut fixed_text = text_element("Fixed box text that wraps across lines");
        fixed_text.rect = rect(12.0, 80.0, 120.0, 48.0);

        let mut empty_text = text_element("   ");
        empty_text.rect = rect(12.0, 140.0, 60.0, 20.0);
        empty_text.style.sizing.width = SizingMode::Fit;
        empty_text.style.sizing.height = SizingMode::Fit;

        let mut line = crate::element_edit::empty_element(ElementKind::Line, rect(10.0, 180.0, 200.0, 0.0));
        line.style.stroke.color = Some("#111111".into());

        let mut hidden = crate::element_edit::empty_element(ElementKind::Box, rect(0.0, 0.0, 50.0, 50.0));
        hidden.visible = false;

        let mut transparent = crate::element_edit::empty_element(ElementKind::Box, rect(0.0, 0.0, 50.0, 50.0));
        transparent.style.opacity = 0.0;

        let mut stack_child_a = text_element("Chip A");
        stack_child_a.style.sizing.width = SizingMode::Fit;
        stack_child_a.style.sizing.height = SizingMode::Fit;
        let mut stack_child_b = crate::element_edit::empty_element(ElementKind::Box, rect(0.0, 0.0, 40.0, 24.0));
        stack_child_b.style.sizing.width = SizingMode::Fill;
        let mut stack = crate::element_edit::empty_element(ElementKind::Box, rect(20.0, 200.0, 300.0, 0.0));
        stack.style.sizing.height = SizingMode::Fit;
        stack.layout = ElementLayout::Stack {
            direction: StackDirection::Row,
            gap: 8.0,
            padding: 6.0,
            align: StackAlign::Center,
            justify: StackJustify::SpaceBetween,
            wrap: false,
        };
        stack.style.padding = Some(ElementPadding {
            top: 4.0,
            right: 8.0,
            bottom: 6.0,
            left: 10.0,
        });
        stack.children = vec![stack_child_a, stack_child_b];

        let mut grid_a = text_element("Cell 1");
        grid_a.style.sizing.height = SizingMode::Fit;
        let mut grid_b = crate::element_edit::empty_element(ElementKind::Box, rect(0.0, 0.0, 40.0, 30.0));
        grid_b.style.sizing.width = SizingMode::Fill;
        grid_b.style.sizing.height = SizingMode::Fill;
        let mut grid = crate::element_edit::empty_element(ElementKind::Box, rect(20.0, 280.0, 260.0, 120.0));
        grid.layout = ElementLayout::Grid {
            columns: 2,
            gap: 10.0,
            padding: 8.0,
        };
        grid.children = vec![grid_a, grid_b];

        let mut embed = crate::element_edit::empty_element(ElementKind::Embed, rect(360.0, 20.0, 200.0, 120.0));
        embed.url = Some("/".into());

        project.pages[0].sizes[0].elements = vec![
            fit_text,
            fixed_text,
            empty_text,
            line,
            hidden,
            transparent,
            stack,
            grid,
            embed,
        ]
        .into();

        let page = &project.pages[0];
        let size = &page.sizes[0];
        let resolved = crate::elements::resolve_layout_elements(&project, page, size.id);
        let fast_bounds = canvas_layout_bounds(&project, page, size, &resolved);
        let full_bounds = build_scene_elements(
            &project,
            page,
            f64::from(size.width),
            f64::from(size.height),
            &resolved,
            true,
        )
        .bounds;

        assert_eq!(fast_bounds, full_bounds);
        assert!(fast_bounds.len() >= 10);
    }

    #[test]
    fn pdf_export_reads_picture_bytes_without_lazy_data_uri_encoding() {
        let mut project = Project::new(
            "PdfDirectPicture".into(),
            crate::model::Viewport {
                width: 400,
                height: 300,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        let img = image::RgbaImage::from_raw(2, 2, vec![255, 0, 0, 255].repeat(4)).unwrap();
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let picture = crate::PictureData::from_bytes("image/png", png.into_inner()).unwrap();
        let pic_id = picture.content_id();
        project.pictures.insert(pic_id, picture);

        let mut element = crate::element_edit::empty_element(
            ElementKind::Image,
            Rect {
                x: 10.0,
                y: 20.0,
                width: 100.0,
                height: 80.0,
            },
        );
        element.image = Some(pic_id);
        project.pages[0].sizes[0].elements.push(element);

        let page = &project.pages[0];
        let size = &page.sizes[0];
        let pdf = slide_pdf(
            &project,
            &[RenderPage {
                page,
                width: f64::from(size.width),
                height: f64::from(size.height),
                elements: size.elements.to_vec(),
            }],
        )
        .unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(
            !project.pictures[&pic_id].has_cached_data_uri(),
            "PDF export must read PictureData bytes directly without triggering lazy data_uri encoding"
        );
    }

    #[test]
    fn element_svg_and_png_scale_tightly_to_bounds() {
        let mut project = Project::new(
            "ElementExport".into(),
            crate::model::Viewport {
                width: 800,
                height: 600,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let mut card = crate::element_edit::empty_element(
            ElementKind::Box,
            Rect {
                x: 120.0,
                y: 80.0,
                width: 160.0,
                height: 90.0,
            },
        );
        card.name = Some("Hero Card".into());
        card.style.fill = Some("#1f2937".into());
        card.style.radius = 12.0;
        let card_id = card.id;
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        project.pages[0].sizes[0].elements.push(card);

        let svg = element_svg(&project, page_id, size_id, card_id).unwrap();
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("width=\"160\" height=\"90\""));
        assert!(svg.contains("viewBox=\"0 0 160 90\""));
        assert!(!svg.contains("width=\"100%\" height=\"100%\""));

        let svg2 = element_svg_scaled(&project, page_id, size_id, card_id, 2).unwrap();
        assert!(svg2.starts_with("<svg "));
        assert!(svg2.contains("width=\"320\" height=\"180\""));
        assert!(svg2.contains("viewBox=\"0 0 160 90\""));

        let svg3 = element_svg_scaled(&project, page_id, size_id, card_id, 3).unwrap();
        assert!(svg3.starts_with("<svg "));
        assert!(svg3.contains("width=\"480\" height=\"270\""));
        assert!(svg3.contains("viewBox=\"0 0 160 90\""));

        let svg_clamped_low = element_svg_scaled(&project, page_id, size_id, card_id, 0).unwrap();
        assert!(svg_clamped_low.contains("width=\"160\" height=\"90\""));
        assert!(svg_clamped_low.contains("viewBox=\"0 0 160 90\""));

        let svg_clamped_high = element_svg_scaled(&project, page_id, size_id, card_id, 5).unwrap();
        assert!(svg_clamped_high.contains("width=\"480\" height=\"270\""));
        assert!(svg_clamped_high.contains("viewBox=\"0 0 160 90\""));

        let png1 = element_png(&project, page_id, size_id, card_id, 1).unwrap();
        let png2 = element_png(&project, page_id, size_id, card_id, 2).unwrap();
        let png3 = element_png(&project, page_id, size_id, card_id, 3).unwrap();
        let img1 = image::load_from_memory(&png1).unwrap();
        let img2 = image::load_from_memory(&png2).unwrap();
        let img3 = image::load_from_memory(&png3).unwrap();
        assert_eq!((img1.width(), img1.height()), (160, 90));
        assert_eq!((img2.width(), img2.height()), (320, 180));
        assert_eq!((img3.width(), img3.height()), (480, 270));
    }

    #[test]
    fn element_export_translates_authored_sibling_dom_children_into_group_viewbox() {
        let mut project = Project::new(
            "SiblingGroupExport".into(),
            crate::model::Viewport { width: 1200, height: 800 },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let mut group = crate::element_edit::empty_element(
            ElementKind::Group,
            Rect { x: 260.0, y: 220.0, width: 240.0, height: 185.0 },
        );
        let mut cyan = crate::element_edit::empty_element(
            ElementKind::Box,
            Rect { x: 298.0, y: 260.0, width: 80.0, height: 50.0 },
        );
        cyan.style.fill = Some("#00ffff".into());
        let group_id = group.id;
        let cyan_id = cyan.id;
        group.children.push(cyan);
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        project.pages[0].sizes[0].elements.push(group);
        project.pages[0].sizes[0].code = Some(
            crate::PageCode {
                html: format!(
                    "<div data-d=\"{group_id}\" class=\"grp\"></div>\
                     <div data-d=\"{cyan_id}\" class=\"cyan\"></div>"
                ),
                css: ".cyan { background-color: #00ffff; }".into(),
                js: String::new(),
            }
            .into(),
        );

        let svg3 = element_svg_scaled(&project, page_id, size_id, group_id, 3).unwrap();
        assert!(svg3.contains("width=\"720\" height=\"555\""), "{svg3}");
        assert!(svg3.contains("viewBox=\"0 0 240 185\""), "{svg3}");
        assert!(svg3.contains("M38.000 40.000"), "child must be translated to (38, 40) inside viewBox:\n{svg3}");

        let png3 = element_png(&project, page_id, size_id, group_id, 3).unwrap();
        let img = image::load_from_memory(&png3).unwrap().to_rgba8();
        assert_eq!((img.width(), img.height()), (720, 555));
        // Sample center of cyan child at (38 + 40, 40 + 25) * 3 = (234, 195)
        let px = img.get_pixel(234, 195).0;
        assert_eq!(px, [0, 255, 255, 255], "expected visible cyan child pixel, got {px:?}");
    }

    #[test]
    fn des186_authored_gradient_exports_both_stops_in_png_svg_and_copy_css() {
        let mut project = Project::new(
            "GradientExport".into(),
            crate::model::Viewport { width: 800, height: 600 },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let card = crate::element_edit::empty_element(
            ElementKind::Box,
            Rect { x: 40.0, y: 40.0, width: 200.0, height: 100.0 },
        );
        let card_id = card.id;
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        project.pages[0].sizes[0].elements.push(card);
        project.pages[0].sizes[0].code = Some(
            crate::PageCode {
                html: format!("<div data-d=\"{card_id}\" class=\"grad-card\"></div>"),
                css: ".grad-card { background: linear-gradient(to right, #ff0055, rgb(0, 26, 255)); }".into(),
                js: String::new(),
            }
            .into(),
        );

        let svg = element_svg(&project, page_id, size_id, card_id).unwrap();
        assert!(svg.contains("<linearGradient"), "SVG must contain <linearGradient>:\n{svg}");
        assert!(svg.contains("#ff0055"), "SVG must contain magenta stop:\n{svg}");
        assert!(svg.contains("#001aff"), "SVG must contain blue stop:\n{svg}");

        let png = element_png(&project, page_id, size_id, card_id, 1).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        let left = img.get_pixel(5, 50).0;
        let right = img.get_pixel(195, 50).0;
        assert!(left[0] > 200 && left[2] < 120, "left pixel should be magenta-ish, got {left:?}");
        assert!(right[2] > 200 && right[0] < 80, "right pixel should be blue-ish, got {right:?}");

        let css = element_css_snippet(&project, page_id, size_id, card_id).unwrap();
        assert!(
            css.contains("background: linear-gradient(90deg, #ff0055 0%, #001aff 100%);"),
            "Copy CSS must retain gradient declaration:\n{css}"
        );
    }

    #[test]
    fn des119_box_with_dropped_image_renders_picture_over_fill_and_exports_background_image() {
        let mut project = Project::new(
            "BoxImage".into(),
            crate::model::Viewport { width: 800, height: 600 },
            crate::model::Appearance::Light,
        )
        .unwrap();
        // Solid teal 4x4 PNG
        let mut img = image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 180, 180, 255]));
        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(std::mem::take(&mut img))
            .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();
        let uri = crate::limits::image_data_uri("image/png", &png_bytes);
        let (pic_id, prepared) = Project::prepare_picture(&uri, 400).unwrap();
        project
            .pictures
            .insert(pic_id, crate::PictureData::from_data_uri(&prepared).unwrap());

        let mut rect_el = crate::element_edit::empty_element(
            ElementKind::Box,
            Rect { x: 40.0, y: 40.0, width: 260.0, height: 190.0 },
        );
        rect_el.style.fill = Some("#f7ad32".into());
        rect_el.style.radius = 8.0;
        rect_el.image = Some(pic_id);
        let rect_id = rect_el.id;
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        project.pages[0].sizes[0].elements.push(rect_el);

        // Native PNG render must show teal pixels (not solid orange #f7ad32).
        let png = element_png(&project, page_id, size_id, rect_id, 1).unwrap();
        let rendered = image::load_from_memory(&png).unwrap().to_rgba8();
        let center = rendered.get_pixel(130, 95).0;
        assert!(center[0] < 30 && center[1] > 150 && center[2] > 150, "expected teal pixel, got {center:?}");

        // Editor CEF canvas CSS must emit background-image: url(...) for the Box.
        let doc = crate::CanvasDocument::for_editor_layout(&project, page_id, size_id).unwrap();
        assert!(
            doc.css.contains("background-image:url(\"assets/"),
            "editor CSS must include Box background-image:\n{}",
            doc.css
        );
    }

    #[test]
    fn element_css_snippet_emits_layout_surface_and_text_rules() {
        let mut project = Project::new(
            "CssExport".into(),
            crate::model::Viewport {
                width: 800,
                height: 600,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let mut button = crate::element_edit::empty_element(
            ElementKind::Button,
            Rect {
                x: 40.0,
                y: 40.0,
                width: 180.0,
                height: 44.0,
            },
        );
        button.name = Some("Primary CTA".into());
        button.text = "Get started".into();
        button.style.fill = Some("#111827".into());
        button.style.radius = 8.0;
        button.style.text_style.color = "#ffffff".into();
        button.style.text_style.weight = 600;
        let button_id = button.id;
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        project.pages[0].sizes[0].elements.push(button);

        let css = element_css_snippet(&project, page_id, size_id, button_id).unwrap();
        assert!(css.starts_with(".primary-cta {"));
        assert!(css.contains("width: 180px;"));
        assert!(css.contains("height: 44px;"));
        assert!(css.contains("background-color: #111827;"));
        assert!(css.contains("border-radius: 8px;"));
        assert!(css.contains("color: #ffffff;"));
        assert!(css.contains("font-weight: 600;"));
    }
}
