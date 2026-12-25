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

    fn stroke_outset(self) -> f64 {
        match self {
            Self::Path {
                stroke_width: Some(w),
                ..
            } => w / 2.0,
            _ => 0.0,
        }
    }
}

fn path_bounds(path: &Path) -> Option<Rect> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut touch = |p: Point| {
        if p.x.is_finite() && p.y.is_finite() {
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }
    };
    for seg in &path.segments {
        match *seg {
            Segment::Move(p) | Segment::Line(p) => touch(p),
            Segment::Quad(c, p) => {
                touch(c);
                touch(p);
            }
            Segment::Cubic(c1, c2, p) => {
                touch(c1);
                touch(c2);
                touch(p);
            }
            Segment::Close => {}
        }
    }
    (min_x.is_finite() && min_y.is_finite()).then_some(Rect {
        x: min_x,
        y: min_y,
        width: (max_x - min_x).max(0.0),
        height: (max_y - min_y).max(0.0),
    })
}

fn union_aabb(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    match (a, b) {
        (Some(ra), Some(rb)) => {
            let x = ra.x.min(rb.x);
            let y = ra.y.min(rb.y);
            let right = (ra.x + ra.width).max(rb.x + rb.width);
            let bottom = (ra.y + ra.height).max(rb.y + rb.height);
            Some(Rect {
                x,
                y,
                width: (right - x).max(0.0),
                height: (bottom - y).max(0.0),
            })
        }
        (Some(r), None) | (None, Some(r)) => Some(r),
        (None, None) => None,
    }
}

fn transform_aabb(rect: Rect, transform: LayerTransform) -> Rect {
    let corners = [
        (rect.x, rect.y),
        (rect.x + rect.width, rect.y),
        (rect.x + rect.width, rect.y + rect.height),
        (rect.x, rect.y + rect.height),
    ];
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    if let Some((art, basis)) = transform.projection {
        for (px, py) in corners {
            let ux = if basis.width.abs() > 1e-6 {
                (px - basis.x) / basis.width
            } else {
                0.0
            };
            let uy = if basis.height.abs() > 1e-6 {
                (py - basis.y) / basis.height
            } else {
                0.0
            };
            let (rx, ry) = art.point((ux, uy));
            let nx = basis.x + rx * basis.width;
            let ny = basis.y + ry * basis.height;
            min_x = min_x.min(nx);
            min_y = min_y.min(ny);
            max_x = max_x.max(nx);
            max_y = max_y.max(ny);
        }
    } else {
        use crate::LayerAffine as Affine;
        let matrix = Affine::translate(transform.tx, transform.ty).compose(
            Affine::rotate(transform.degrees)
                .compose(Affine::scale(transform.sx, transform.sy))
                .compose(transform.extra.unwrap_or(Affine::IDENTITY))
                .about((transform.cx, transform.cy)),
        );
        for (px, py) in corners {
            let (nx, ny) = matrix.point((px, py));
            min_x = min_x.min(nx);
            min_y = min_y.min(ny);
            max_x = max_x.max(nx);
            max_y = max_y.max(ny);
        }
    }
    Rect {
        x: min_x,
        y: min_y,
        width: (max_x - min_x).max(0.0),
        height: (max_y - min_y).max(0.0),
    }
}

fn items_visual_bounds(
    scene: &Scene,
    extras: &SvgExtras,
    items: &[Item],
    group_cursor: &mut usize,
) -> Option<Rect> {
    let mut acc: Option<Rect> = None;
    for item in items {
        let item_rect = match item {
            Item::Shape(shape) => scene.paths.get(shape.path_ref).and_then(path_bounds).map(|r| {
                let pad = shape.stroke.map_or(0.0, |(_, w)| w / 2.0 + 1.0);
                if pad > 0.0 { inflate(r, pad) } else { r }
            }),
            Item::Picture(pic) => Some(Rect {
                x: pic.x,
                y: pic.y,
                width: pic.width,
                height: pic.height,
            }),
            Item::Shadow(shadow) => {
                let blur_pad = if shadow.blur > 0.01 {
                    (shadow.blur / 2.0) * 3.0 + 1.0
                } else {
                    0.0
                };
                let pad = blur_pad + shadow.shape.stroke_outset();
                let base = shadow.shape.bounds();
                Some(if pad > 0.0 { inflate(base, pad) } else { base })
            }
            Item::Group(group) => {
                let post_order_id = *group_cursor + count_groups(&group.items);
                let mut inner = items_visual_bounds(scene, extras, &group.items, group_cursor);
                if let Some(effect) = extras.group_effects.get(&post_order_id)
                    && effect.layer_blur > 0.01
                {
                    let sigma = effect.layer_blur / 2.0;
                    inner = union_aabb(inner, Some(inflate(effect.blur_region, sigma * 3.0 + 1.0)));
                }
                *group_cursor += 1;
                inner.map(|rect| match group.transform {
                    Some(tr) => transform_aabb(rect, tr),
                    None => rect,
                })
            }
        };
        acc = union_aabb(acc, item_rect);
    }
    acc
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

pub fn boundary_svg(project: &Project, page: &Page, size_id: uuid::Uuid) -> Result<String> {
    let mut render = RenderPage::new(project, page, size_id)?;
    if let Some(size) = page.size(size_id)
        && let Some(code) = size.code().filter(|c| !c.html.trim().is_empty())
    {
        let bounds = canvas_layout_bounds(project, page, size, &render.elements);
        for el in &mut render.elements {
            let resolved = bounds.get(&el.id).copied().unwrap_or(el.rect);
            normalize_authored_subtree_for_export(
                el,
                &code.html,
                &code.css,
                f64::from(size.width),
                resolved,
            );
        }
    }
    Ok(boundary_svg_for_render(project, &render))
}

#[derive(Clone)]
struct GradientDef {
    gradient: crate::elements::CssGradient,
    bounds: Rect,
}

#[derive(Default)]
struct SvgExtras {
    gradients: Vec<GradientDef>,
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
    fn push_gradient(&mut self, gradient: crate::elements::CssGradient, bounds: Rect) -> usize {
        let index = self.gradients.len();
        self.gradients.push(GradientDef { gradient, bounds });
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
    let mut single = target.clone();
    single.visible = true;
    if let Some(code) = size.code().filter(|c| !c.html.trim().is_empty()) {
        normalize_authored_subtree_for_export(
            &mut single,
            &code.html,
            &code.css,
            f64::from(size.width),
            resolved,
        );
    }
    let paint_single = |at_rect: Rect, scene_w: f64, scene_h: f64| {
        let mut scene = Scene {
            width: scene_w,
            height: scene_h,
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
                (at_rect, at_rect.width),
                &mut items,
                &stack,
            );
        });
        scene.items = items;
        (scene, extras)
    };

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
    let (scene, extras) = paint_single(at, width, height);
    let mut cursor = 0usize;
    if let Some(vis) = items_visual_bounds(&scene, &extras, &scene.items, &mut cursor) {
        let pad_left = (-vis.x).max(0.0).ceil();
        let pad_top = (-vis.y).max(0.0).ceil();
        let right = (vis.x + vis.width).max(width);
        let bottom = (vis.y + vis.height).max(height);
        let padded_w = (right + pad_left).ceil().max(width);
        let padded_h = (bottom + pad_top).ceil().max(height);
        if pad_left > 0.0 || pad_top > 0.0 || padded_w > width || padded_h > height {
            return Ok(paint_single(
                Rect {
                    x: pad_left,
                    y: pad_top,
                    ..at
                },
                padded_w,
                padded_h,
            ));
        }
    }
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
        crate::authored_geometry::apply_authored_export_overrides(
            html,
            css,
            el,
            viewport_width,
            el.rect,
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

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomClipRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub radii: [f64; 4],
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomBoxShadow {
    pub color: String,
    pub offset_x: f64,
    pub offset_y: f64,
    pub blur: f64,
    pub spread: f64,
    #[serde(default)]
    pub inset: bool,
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomBorderSide {
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub color: Option<String>,
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomTextRun {
    pub text: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub font_family: Option<String>,
    #[serde(default)]
    pub font_size: f64,
    #[serde(default)]
    pub font_weight: Option<String>,
    #[serde(default)]
    pub font_style: Option<String>,
    #[serde(default)]
    pub letter_spacing: Option<String>,
    #[serde(default)]
    pub word_spacing: Option<String>,
    #[serde(default)]
    pub preserve_spaces: bool,
    #[serde(default)]
    pub text_decoration: Option<String>,
    #[serde(default)]
    pub text_decoration_color: Option<String>,
    #[serde(default)]
    pub text_decoration_thickness: Option<String>,
    #[serde(default)]
    pub text_decoration_style: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomPaintNode {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub background_color: Option<String>,
    #[serde(default)]
    pub background_image: Option<String>,
    #[serde(default)]
    pub background_image_href: Option<String>,
    #[serde(default)]
    pub background_image_natural: Option<[f64; 2]>,
    #[serde(default)]
    pub background_size: Option<String>,
    #[serde(default)]
    pub background_position: Option<String>,
    #[serde(default)]
    pub background_origin: Option<String>,
    #[serde(default)]
    pub background_clip: Option<String>,
    #[serde(default)]
    pub padding_sides: Option<[f64; 4]>,
    #[serde(default = "default_one")]
    pub opacity: f64,
    #[serde(default)]
    pub border_radii: [f64; 4],
    #[serde(default)]
    pub clip_path: Option<String>,
    #[serde(default)]
    pub filter: Option<String>,
    #[serde(default)]
    pub transform: Option<String>,
    #[serde(default)]
    pub transform_origin: Option<[f64; 2]>,
    #[serde(default)]
    pub border_sides: Option<[DomBorderSide; 4]>,
    #[serde(default)]
    pub border_color: Option<String>,
    #[serde(default)]
    pub border_width: f64,
    #[serde(default)]
    pub box_shadows: Vec<DomBoxShadow>,
    #[serde(default)]
    pub image_href: Option<String>,
    #[serde(default)]
    pub image_natural: Option<[f64; 2]>,
    #[serde(default)]
    pub object_fit: Option<String>,
    #[serde(default)]
    pub object_position: Option<String>,
    #[serde(default)]
    pub inline_svg: Option<String>,
    #[serde(default)]
    pub text_runs: Vec<DomTextRun>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub font_family: Option<String>,
    #[serde(default)]
    pub font_size: f64,
    #[serde(default)]
    pub font_weight: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub text_x: f64,
    #[serde(default)]
    pub text_y: f64,
    #[serde(default)]
    pub ancestor_clips: Vec<DomClipRect>,
    #[serde(default)]
    pub overflow_clip: Option<DomClipRect>,
    #[serde(default)]
    pub children: Vec<DomPaintNode>,
}

fn svg_preserve_aspect_align(
    raw: Option<&str>,
    default_xy: (&'static str, &'static str),
) -> String {
    let (fx, fy) = parse_cardinal_position_fractions(raw, default_xy);
    let x = if fx <= 0.25 {
        "xMin"
    } else if fx >= 0.75 {
        "xMax"
    } else {
        "xMid"
    };
    let y = if fy <= 0.25 {
        "YMin"
    } else if fy >= 0.75 {
        "YMax"
    } else {
        "YMid"
    };
    format!("{x}{y}")
}

fn parse_cardinal_position_fractions(
    raw: Option<&str>,
    default_xy: (&'static str, &'static str),
) -> (f64, f64) {
    let frac_of = |tag: &str| match tag {
        "xMin" | "YMin" => 0.0,
        "xMax" | "YMax" => 1.0,
        _ => 0.5,
    };
    let parse_x = |tok: &str| -> Option<f64> {
        match tok.to_ascii_lowercase().as_str() {
            "0%" | "0" | "0px" | "left" => Some(0.0),
            "50%" | "center" => Some(0.5),
            "100%" | "right" => Some(1.0),
            _ => None,
        }
    };
    let parse_y = |tok: &str| -> Option<f64> {
        match tok.to_ascii_lowercase().as_str() {
            "0%" | "0" | "0px" | "top" => Some(0.0),
            "50%" | "center" => Some(0.5),
            "100%" | "bottom" => Some(1.0),
            _ => None,
        }
    };
    let def = (frac_of(default_xy.0), frac_of(default_xy.1));
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return def;
    };
    let parts: Vec<&str> = s.split_whitespace().collect();
    match parts.as_slice() {
        [only] => {
            if let Some(xv) = parse_x(only) {
                (xv, 0.5)
            } else if let Some(yv) = parse_y(only) {
                (0.5, yv)
            } else {
                def
            }
        }
        [px, py] => (parse_x(px).unwrap_or(def.0), parse_y(py).unwrap_or(def.1)),
        _ => def,
    }
}

fn round_half_away_from_zero(v: f64) -> f64 {
    if v >= 0.0 {
        (v + 0.5).floor()
    } else {
        -((-v + 0.5).floor())
    }
}

fn blink_snapped_contain_rect(
    bounds: Rect,
    natural: [f64; 2],
    pos_fracs: (f64, f64),
    is_replaced_img: bool,
) -> Option<Rect> {
    let [nw, nh] = natural;
    if !(nw > 0.0 && nh > 0.0 && bounds.width > 0.0 && bounds.height > 0.0) {
        return None;
    }
    let scale = (bounds.width / nw).min(bounds.height / nh);
    let dw = nw * scale;
    let dh = nh * scale;
    if is_replaced_img {
        let x0 = bounds.x + (bounds.width - dw) * pos_fracs.0;
        let y0 = bounds.y + (bounds.height - dh) * pos_fracs.1;
        let lx = round_half_away_from_zero(x0);
        let ty = round_half_away_from_zero(y0);
        let rw = (round_half_away_from_zero(x0 + dw) - lx).max(0.0);
        let rh = (round_half_away_from_zero(y0 + dh) - ty).max(0.0);
        Some(Rect {
            x: lx,
            y: ty,
            width: rw,
            height: rh,
        })
    } else {
        let lu_floor = |v: f64| ((v * 64.0).floor()) / 64.0;
        let tw = round_half_away_from_zero(lu_floor(dw)).max(0.0);
        let th = round_half_away_from_zero(lu_floor(dh)).max(0.0);
        let ox = round_half_away_from_zero((bounds.width - tw) * pos_fracs.0);
        let oy = round_half_away_from_zero((bounds.height - th) * pos_fracs.1);
        Some(Rect {
            x: bounds.x + ox,
            y: bounds.y + oy,
            width: tw,
            height: th,
        })
    }
}

fn blink_cover_rect(bounds: Rect, natural: [f64; 2], pos_fracs: (f64, f64)) -> Option<Rect> {
    let [nw, nh] = natural;
    if !(nw > 0.0 && nh > 0.0 && bounds.width > 0.0 && bounds.height > 0.0) {
        return None;
    }
    let lu_floor = |v: f64| ((v * 64.0).floor()) / 64.0;
    let scale = (bounds.width / nw).max(bounds.height / nh);
    let dw = lu_floor(nw * scale);
    let dh = lu_floor(nh * scale);
    Some(Rect {
        x: bounds.x + lu_floor((bounds.width - dw) * pos_fracs.0),
        y: bounds.y + lu_floor((bounds.height - dh) * pos_fracs.1),
        width: dw,
        height: dh,
    })
}

fn inset_clip_rect(base: &DomClipRect, insets: [f64; 4]) -> DomClipRect {
    let [t, r, b, l] = insets;
    DomClipRect {
        x: base.x + l,
        y: base.y + t,
        width: (base.width - l - r).max(0.0),
        height: (base.height - t - b).max(0.0),
        radii: [
            (base.radii[0] - t.max(l)).max(0.0),
            (base.radii[1] - t.max(r)).max(0.0),
            (base.radii[2] - b.max(r)).max(0.0),
            (base.radii[3] - b.max(l)).max(0.0),
        ],
    }
}

fn dom_node_boxes(node: &DomPaintNode, bounds: Rect) -> (DomClipRect, DomClipRect, DomClipRect) {
    // CSS Backgrounds & Borders Level 3 §4.5: normalize overlapping outer corner radii
    // on the border box BEFORE subtracting border and padding insets.
    let border_box = DomClipRect {
        x: bounds.x,
        y: bounds.y,
        width: bounds.width,
        height: bounds.height,
        radii: clamp_corner_radii(bounds.width, bounds.height, node.border_radii),
    };
    let bw = match &node.border_sides {
        Some(s) => [s[0].width, s[1].width, s[2].width, s[3].width],
        None => [node.border_width; 4],
    };
    let padding_box = inset_clip_rect(&border_box, bw);
    let pw = node.padding_sides.unwrap_or([0.0; 4]);
    let content_box = inset_clip_rect(&padding_box, pw);
    (border_box, padding_box, content_box)
}

fn select_css_box<'a>(
    mode: Option<&str>,
    default_mode: &str,
    border_box: &'a DomClipRect,
    padding_box: &'a DomClipRect,
    content_box: &'a DomClipRect,
) -> &'a DomClipRect {
    match mode.map(str::trim).unwrap_or(default_mode) {
        "content-box" => content_box,
        "padding-box" => padding_box,
        _ => border_box,
    }
}

fn clip_rect_bounds(c: &DomClipRect) -> Rect {
    Rect {
        x: c.x,
        y: c.y,
        width: c.width,
        height: c.height,
    }
}

fn clip_rects_differ(a: &DomClipRect, b: &DomClipRect) -> bool {
    (a.x - b.x).abs() > 0.01
        || (a.y - b.y).abs() > 0.01
        || (a.width - b.width).abs() > 0.01
        || (a.height - b.height).abs() > 0.01
        || a.radii
            .iter()
            .zip(b.radii.iter())
            .any(|(ra, rb)| (ra - rb).abs() > 0.01)
}

fn default_one() -> f64 {
    1.0
}

fn parse_css_rgba_str(raw: &str) -> Option<(String, f64)> {
    use lightningcss::traits::Parse as _;
    use lightningcss::values::color::{CssColor, RGBA};

    let trimmed = raw.trim();
    if let Ok(color) = CssColor::parse_string(trimmed)
        && let Ok(rgba) = RGBA::try_from(&color)
    {
        let alpha = f64::from(rgba.alpha) / 255.0;
        if alpha <= 0.001 {
            return None;
        }
        return Some((
            format!("#{:02x}{:02x}{:02x}", rgba.red, rgba.green, rgba.blue),
            alpha,
        ));
    }
    let rgba = Rgba::parse(trimmed)?;
    if rgba.a <= 0.001 {
        return None;
    }
    Some((format!("#{:02x}{:02x}{:02x}", rgba.r, rgba.g, rgba.b), rgba.a))
}

fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn clamp_corner_radii(w: f64, h: f64, raw: [f64; 4]) -> [f64; 4] {
    let mut r = [
        raw[0].max(0.0),
        raw[1].max(0.0),
        raw[2].max(0.0),
        raw[3].max(0.0),
    ];
    let mut f = 1.0_f64;
    for (sum, side) in [
        (r[0] + r[1], w),
        (r[3] + r[2], w),
        (r[0] + r[3], h),
        (r[1] + r[2], h),
    ] {
        if sum > side && sum > 0.0 {
            f = f.min(side / sum);
        }
    }
    for v in &mut r {
        *v *= f;
    }
    r
}

fn rounded_box_svg_element(
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    radii: [f64; 4],
    attrs: &str,
) -> String {
    let [tl, tr, br, bl] = clamp_corner_radii(w, h, radii);
    if tl <= 0.01 && tr <= 0.01 && br <= 0.01 && bl <= 0.01 {
        return format!(
            "<rect x=\"{x:.3}\" y=\"{y:.3}\" width=\"{w:.3}\" height=\"{h:.3}\"{attrs}/>"
        );
    }
    if (tl - tr).abs() <= 0.01 && (tr - br).abs() <= 0.01 && (br - bl).abs() <= 0.01 {
        return format!(
            "<rect x=\"{x:.3}\" y=\"{y:.3}\" width=\"{w:.3}\" height=\"{h:.3}\" rx=\"{tl:.3}\" ry=\"{tl:.3}\"{attrs}/>"
        );
    }
    let mut d = format!("M {:.3} {:.3}", x + tl, y);
    d.push_str(&format!(" H {:.3}", x + w - tr));
    if tr > 0.01 {
        d.push_str(&format!(
            " A {tr:.3} {tr:.3} 0 0 1 {:.3} {:.3}",
            x + w,
            y + tr
        ));
    }
    d.push_str(&format!(" V {:.3}", y + h - br));
    if br > 0.01 {
        d.push_str(&format!(
            " A {br:.3} {br:.3} 0 0 1 {:.3} {:.3}",
            x + w - br,
            y + h
        ));
    }
    d.push_str(&format!(" H {:.3}", x + bl));
    if bl > 0.01 {
        d.push_str(&format!(
            " A {bl:.3} {bl:.3} 0 0 1 {:.3} {:.3}",
            x,
            y + h - bl
        ));
    }
    d.push_str(&format!(" V {:.3}", y + tl));
    if tl > 0.01 {
        d.push_str(&format!(
            " A {tl:.3} {tl:.3} 0 0 1 {:.3} {:.3}",
            x + tl,
            y
        ));
    }
    d.push_str(" Z");
    format!("<path d=\"{d}\"{attrs}/>")
}

struct DomSvgCtx {
    defs: String,
    body: String,
    grad_idx: usize,
    clip_idx: usize,
    filter_idx: usize,
    mask_idx: usize,
}

impl DomSvgCtx {
    fn emit_clip_rect(&mut self, clip: &DomClipRect) -> usize {
        let id = self.clip_idx;
        self.clip_idx += 1;
        let shape = rounded_box_svg_element(clip.x, clip.y, clip.width, clip.height, clip.radii, "");
        self.defs.push_str(&format!(
            "<clipPath id=\"clip{id}\" clipPathUnits=\"userSpaceOnUse\">{shape}</clipPath>"
        ));
        id
    }

    fn emit_node(&mut self, node: &DomPaintNode) {
        if node.opacity <= 0.001 {
            return;
        }
        let has_box = node.width.is_finite()
            && node.height.is_finite()
            && node.width > 0.0
            && node.height > 0.0;
        if !has_box && node.children.is_empty() && node.inline_svg.is_none() {
            return;
        }
        let bounds = Rect {
            x: node.x,
            y: node.y,
            width: node.width.max(0.0),
            height: node.height.max(0.0),
        };

        for clip in &node.ancestor_clips {
            if clip.width > 0.0 && clip.height > 0.0 {
                let cid = self.emit_clip_rect(clip);
                self.body
                    .push_str(&format!("<g clip-path=\"url(#clip{cid})\">"));
            }
        }

        let mut group_g_attrs = String::new();
        if node.opacity < 0.999 {
            group_g_attrs.push_str(&format!(" opacity=\"{:.3}\"", node.opacity.clamp(0.0, 1.0)));
        }
        if let Some(raw_filter) = node.filter.as_deref().map(str::trim)
            && let Some(inner) = raw_filter
                .strip_prefix("grayscale(")
                .and_then(|s| s.strip_suffix(')'))
        {
            let trimmed = inner.trim();
            let amt = if let Some(pct) = trimmed.strip_suffix('%') {
                pct.trim().parse::<f64>().ok().map(|v| v / 100.0)
            } else {
                trimmed.parse::<f64>().ok()
            }
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
            let sat = (1.0 - amt).clamp(0.0, 1.0);
            let fid = self.filter_idx;
            self.filter_idx += 1;
            self.defs.push_str(&format!(
                "<filter id=\"flt{fid}\" color-interpolation-filters=\"sRGB\"><feColorMatrix type=\"saturate\" values=\"{sat:.3}\"/></filter>"
            ));
            group_g_attrs.push_str(&format!(" filter=\"url(#flt{fid})\""));
        }
        let mut own_g_attrs = String::new();
        if has_box
            && let Some(clip) = node.clip_path.as_deref()
            && let Some(shape_xml) = crate::authored_geometry::svg_clip_shape_element(
                clip,
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
            )
        {
            let cid = self.clip_idx;
            self.clip_idx += 1;
            self.defs.push_str(&format!(
                "<clipPath id=\"clip{cid}\" clipPathUnits=\"userSpaceOnUse\">{shape_xml}</clipPath>"
            ));
            // CSS clip-path clips all descendants. The only nodes carrying
            // their own matrix are synthetic, childless pseudo-elements;
            // keep those clips inside their translated coordinate space.
            let attrs = if node.children.is_empty() && node.transform.is_some() {
                &mut own_g_attrs
            } else {
                &mut group_g_attrs
            };
            attrs.push_str(&format!(" clip-path=\"url(#clip{cid})\""));
        }
        let open_group = !group_g_attrs.is_empty();
        if open_group {
            self.body.push_str(&format!("<g{group_g_attrs}>"));
        }
        if has_box
            && let Some(tf) = node.transform.as_deref().map(str::trim)
            && !tf.is_empty()
            && tf != "none"
            && let Some(inner) = tf
                .strip_prefix("matrix(")
                .and_then(|s| s.strip_suffix(')'))
        {
            let [ox_rel, oy_rel] = node
                .transform_origin
                .unwrap_or([bounds.width / 2.0, bounds.height / 2.0]);
            let ox = bounds.x + ox_rel;
            let oy = bounds.y + oy_rel;
            own_g_attrs.push_str(&format!(
                " transform=\"translate({ox:.3} {oy:.3}) matrix({inner}) translate({:.3} {:.3})\"",
                -ox, -oy
            ));
        }

        let open_own_g = !own_g_attrs.is_empty();
        if open_own_g {
            self.body.push_str(&format!("<g{own_g_attrs}>"));
        }

        if has_box {
            let bg_is_opaque = node
                .background_color
                .as_deref()
                .and_then(parse_css_rgba_str)
                .is_some_and(|(_, a)| a >= 0.999)
                || node.background_image.is_some();
            for shadow in node.box_shadows.iter().rev() {
                if shadow.inset {
                    continue;
                }
                let Some((hex, alpha)) = parse_css_rgba_str(&shadow.color) else {
                    continue;
                };
                let sx = bounds.x + shadow.offset_x - shadow.spread;
                let sy = bounds.y + shadow.offset_y - shadow.spread;
                let sw = (bounds.width + shadow.spread * 2.0).max(0.0);
                let sh = (bounds.height + shadow.spread * 2.0).max(0.0);
                if sw <= 0.0 || sh <= 0.0 {
                    continue;
                }
                let sr = [
                    if node.border_radii[0] > 0.01 {
                        (node.border_radii[0] + shadow.spread).max(0.0)
                    } else {
                        shadow.spread.max(0.0)
                    },
                    if node.border_radii[1] > 0.01 {
                        (node.border_radii[1] + shadow.spread).max(0.0)
                    } else {
                        shadow.spread.max(0.0)
                    },
                    if node.border_radii[2] > 0.01 {
                        (node.border_radii[2] + shadow.spread).max(0.0)
                    } else {
                        shadow.spread.max(0.0)
                    },
                    if node.border_radii[3] > 0.01 {
                        (node.border_radii[3] + shadow.spread).max(0.0)
                    } else {
                        shadow.spread.max(0.0)
                    },
                ];
                let mut sattrs = format!(" fill=\"{hex}\"");
                if alpha < 0.999 {
                    sattrs.push_str(&format!(" fill-opacity=\"{alpha:.3}\""));
                }
                if shadow.blur > 0.01 {
                    let sigma = shadow.blur / 2.0;
                    let pad = sigma * 3.0 + 4.0;
                    let fid = self.filter_idx;
                    self.filter_idx += 1;
                    self.defs.push_str(&format!(
                        "<filter id=\"sh{fid}\" filterUnits=\"userSpaceOnUse\" x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\"><feGaussianBlur stdDeviation=\"{sigma:.3}\"/></filter>",
                        sx - pad,
                        sy - pad,
                        sw + pad * 2.0,
                        sh + pad * 2.0
                    ));
                    sattrs.push_str(&format!(" filter=\"url(#sh{fid})\""));
                }
                if !bg_is_opaque {
                    let mid = self.mask_idx;
                    self.mask_idx += 1;
                    let pad = shadow.blur * 3.0
                        + shadow.spread.abs()
                        + shadow.offset_x.abs()
                        + shadow.offset_y.abs()
                        + 8.0;
                    let hole = rounded_box_svg_element(
                        bounds.x,
                        bounds.y,
                        bounds.width,
                        bounds.height,
                        node.border_radii,
                        " fill=\"black\"",
                    );
                    self.defs.push_str(&format!(
                        "<mask id=\"sm{mid}\" maskUnits=\"userSpaceOnUse\" x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\"><rect x=\"{:.3}\" y=\"{:.3}\" width=\"{:.3}\" height=\"{:.3}\" fill=\"white\"/>{hole}</mask>",
                        bounds.x - pad,
                        bounds.y - pad,
                        bounds.width + pad * 2.0,
                        bounds.height + pad * 2.0,
                        bounds.x - pad,
                        bounds.y - pad,
                        bounds.width + pad * 2.0,
                        bounds.height + pad * 2.0
                    ));
                    sattrs.push_str(&format!(" mask=\"url(#sm{mid})\""));
                }
                self.body
                    .push_str(&rounded_box_svg_element(sx, sy, sw, sh, sr, &sattrs));
            }

            let (border_box, padding_box, content_box) = dom_node_boxes(node, bounds);
            let bg_clip_box = select_css_box(
                node.background_clip.as_deref(),
                "border-box",
                &border_box,
                &padding_box,
                &content_box,
            );
            let bg_origin_box = select_css_box(
                node.background_origin.as_deref(),
                "padding-box",
                &border_box,
                &padding_box,
                &content_box,
            );

            if let Some(bg) = node.background_color.as_deref()
                && let Some((hex, alpha)) = parse_css_rgba_str(bg)
                && bg_clip_box.width > 0.0
                && bg_clip_box.height > 0.0
            {
                let mut attrs = format!(" fill=\"{hex}\"");
                if alpha < 0.999 {
                    attrs.push_str(&format!(" fill-opacity=\"{alpha:.3}\""));
                }
                self.body.push_str(&rounded_box_svg_element(
                    bg_clip_box.x,
                    bg_clip_box.y,
                    bg_clip_box.width,
                    bg_clip_box.height,
                    bg_clip_box.radii,
                    &attrs,
                ));
            }

            if let Some(bg_img) = node.background_image.as_deref()
                && let Some(grad) = crate::elements::CssGradient::parse(bg_img)
                && bg_clip_box.width > 0.0
                && bg_clip_box.height > 0.0
            {
                let gid = self.grad_idx;
                self.grad_idx += 1;
                let def = GradientDef {
                    gradient: grad,
                    bounds: clip_rect_bounds(bg_origin_box),
                };
                self.defs.push_str(&gradient_svg(gid, &def));
                let attrs = format!(" fill=\"url(#grad{gid})\"");
                self.body.push_str(&rounded_box_svg_element(
                    bg_clip_box.x,
                    bg_clip_box.y,
                    bg_clip_box.width,
                    bg_clip_box.height,
                    bg_clip_box.radii,
                    &attrs,
                ));
            }

            if let Some(bg_href) = node.background_image_href.as_deref().filter(|s| !s.is_empty())
                && bg_clip_box.width > 0.0
                && bg_clip_box.height > 0.0
                && bg_origin_box.width > 0.0
                && bg_origin_box.height > 0.0
            {
                let escaped = escape_xml_text(bg_href);
                let align = svg_preserve_aspect_align(
                    node.background_position.as_deref(),
                    ("xMin", "YMin"),
                );
                let origin_bounds = clip_rect_bounds(bg_origin_box);
                let size_mode = node.background_size.as_deref().map(str::trim);
                let pos_fracs = parse_cardinal_position_fractions(
                    node.background_position.as_deref(),
                    ("xMin", "YMin"),
                );
                let (dest, par, force_clip) = if size_mode == Some("contain")
                    && let Some(nat) = node.background_image_natural
                    && let Some(snapped) =
                        blink_snapped_contain_rect(origin_bounds, nat, pos_fracs, false)
                {
                    (snapped, "none".to_owned(), false)
                } else if size_mode == Some("cover")
                    && let Some(nat) = node.background_image_natural
                    && let Some(cov) = blink_cover_rect(origin_bounds, nat, pos_fracs)
                {
                    (cov, "none".to_owned(), true)
                } else {
                    let par = match size_mode {
                        Some("contain") => format!("{align} meet"),
                        Some("cover") => format!("{align} slice"),
                        _ => "none".to_owned(),
                    };
                    (origin_bounds, par, false)
                };
                let needs_clip = force_clip
                    || bg_clip_box.radii.iter().any(|&r| r > 0.01)
                    || clip_rects_differ(bg_clip_box, bg_origin_box);
                if needs_clip {
                    let cid = self.emit_clip_rect(bg_clip_box);
                    self.body.push_str(&format!(
                        "<g clip-path=\"url(#clip{cid})\"><image x=\"{:.5}\" y=\"{:.5}\" width=\"{:.5}\" height=\"{:.5}\" href=\"{escaped}\" preserveAspectRatio=\"{par}\"/></g>",
                        dest.x, dest.y, dest.width, dest.height
                    ));
                } else {
                    self.body.push_str(&format!(
                        "<image x=\"{:.5}\" y=\"{:.5}\" width=\"{:.5}\" height=\"{:.5}\" href=\"{escaped}\" preserveAspectRatio=\"{par}\"/>",
                        dest.x, dest.y, dest.width, dest.height
                    ));
                }
            }

            if let Some(href) = node.image_href.as_deref().filter(|s| !s.is_empty())
                && content_box.width > 0.0
                && content_box.height > 0.0
            {
                let escaped = escape_xml_text(href);
                let align = svg_preserve_aspect_align(
                    node.object_position.as_deref(),
                    ("xMid", "YMid"),
                );
                let content_bounds = clip_rect_bounds(&content_box);
                let fit_mode = node.object_fit.as_deref().map(str::trim);
                let pos_fracs = parse_cardinal_position_fractions(
                    node.object_position.as_deref(),
                    ("xMid", "YMid"),
                );
                let (dest, par, force_clip) = if fit_mode == Some("contain")
                    && let Some(nat) = node.image_natural
                    && let Some(snapped) =
                        blink_snapped_contain_rect(content_bounds, nat, pos_fracs, true)
                {
                    (snapped, "none".to_owned(), false)
                } else if fit_mode == Some("cover")
                    && let Some(nat) = node.image_natural
                    && let Some(cov) = blink_cover_rect(content_bounds, nat, pos_fracs)
                {
                    (cov, "none".to_owned(), true)
                } else {
                    let par = match fit_mode {
                        Some("contain") => format!("{align} meet"),
                        Some("fill") | None => "none".to_owned(),
                        _ => format!("{align} slice"),
                    };
                    (content_bounds, par, false)
                };
                let has_radius = force_clip || content_box.radii.iter().any(|&r| r > 0.01);
                if has_radius {
                    let cid = self.emit_clip_rect(&content_box);
                    self.body.push_str(&format!(
                        "<g clip-path=\"url(#clip{cid})\"><image x=\"{:.5}\" y=\"{:.5}\" width=\"{:.5}\" height=\"{:.5}\" href=\"{escaped}\" preserveAspectRatio=\"{par}\"/></g>",
                        dest.x, dest.y, dest.width, dest.height
                    ));
                } else {
                    self.body.push_str(&format!(
                        "<image x=\"{:.5}\" y=\"{:.5}\" width=\"{:.5}\" height=\"{:.5}\" href=\"{escaped}\" preserveAspectRatio=\"{par}\"/>",
                        dest.x, dest.y, dest.width, dest.height
                    ));
                }
            }

            if let Some(inline_svg) = node.inline_svg.as_deref().filter(|s| !s.is_empty()) {
                self.body.push_str(inline_svg);
            }

            // Inset CSS box-shadows painted inside the element's border box.
            for shadow in node.box_shadows.iter().rev() {
                if !shadow.inset {
                    continue;
                }
                let Some((hex, alpha)) = parse_css_rgba_str(&shadow.color) else {
                    continue;
                };
                let cid = self.emit_clip_rect(&DomClipRect {
                    x: bounds.x,
                    y: bounds.y,
                    width: bounds.width,
                    height: bounds.height,
                    radii: node.border_radii,
                });
                let pad = shadow.blur * 3.0
                    + shadow.spread.abs()
                    + shadow.offset_x.abs()
                    + shadow.offset_y.abs()
                    + 20.0;
                let ox = bounds.x - pad;
                let oy = bounds.y - pad;
                let ow = bounds.width + pad * 2.0;
                let oh = bounds.height + pad * 2.0;
                let ix = bounds.x + shadow.offset_x + shadow.spread;
                let iy = bounds.y + shadow.offset_y + shadow.spread;
                let iw = (bounds.width - shadow.spread * 2.0).max(0.0);
                let ih = (bounds.height - shadow.spread * 2.0).max(0.0);
                let mut d = format!(
                    "M {ox:.3} {oy:.3} H {:.3} V {:.3} H {ox:.3} Z",
                    ox + ow,
                    oy + oh
                );
                if iw > 0.0 && ih > 0.0 {
                    d.push_str(&format!(
                        " M {ix:.3} {iy:.3} H {:.3} V {:.3} H {ix:.3} Z",
                        ix + iw,
                        iy + ih
                    ));
                }
                let mut sattrs = format!(" fill=\"{hex}\" fill-rule=\"evenodd\"");
                if alpha < 0.999 {
                    sattrs.push_str(&format!(" fill-opacity=\"{alpha:.3}\""));
                }
                if shadow.blur > 0.01 {
                    let sigma = shadow.blur / 2.0;
                    let fid = self.filter_idx;
                    self.filter_idx += 1;
                    self.defs.push_str(&format!(
                        "<filter id=\"sh{fid}\" filterUnits=\"userSpaceOnUse\" x=\"{ox:.3}\" y=\"{oy:.3}\" width=\"{ow:.3}\" height=\"{oh:.3}\"><feGaussianBlur stdDeviation=\"{sigma:.3}\"/></filter>"
                    ));
                    sattrs.push_str(&format!(" filter=\"url(#sh{fid})\""));
                }
                self.body.push_str(&format!(
                    "<g clip-path=\"url(#clip{cid})\"><path d=\"{d}\"{sattrs}/></g>"
                ));
            }

            let mut drew_per_side_border = false;
            if let Some(sides) = &node.border_sides {
                let uniform = (sides[0].width - sides[1].width).abs() <= 0.01
                    && (sides[1].width - sides[2].width).abs() <= 0.01
                    && (sides[2].width - sides[3].width).abs() <= 0.01
                    && sides[0].color == sides[1].color
                    && sides[1].color == sides[2].color
                    && sides[2].color == sides[3].color;
                if !uniform {
                    drew_per_side_border = true;
                    let coords = [
                        (bounds.x, bounds.y + sides[0].width / 2.0, bounds.x + bounds.width, bounds.y + sides[0].width / 2.0),
                        (bounds.x + bounds.width - sides[1].width / 2.0, bounds.y, bounds.x + bounds.width - sides[1].width / 2.0, bounds.y + bounds.height),
                        (bounds.x, bounds.y + bounds.height - sides[2].width / 2.0, bounds.x + bounds.width, bounds.y + bounds.height - sides[2].width / 2.0),
                        (bounds.x + sides[3].width / 2.0, bounds.y, bounds.x + sides[3].width / 2.0, bounds.y + bounds.height),
                    ];
                    for (side, (x1, y1, x2, y2)) in sides.iter().zip(coords) {
                        if side.width > 0.01
                            && let Some(bc) = side.color.as_deref()
                            && let Some((hex, alpha)) = parse_css_rgba_str(bc)
                        {
                            let op = if alpha < 0.999 {
                                format!(" stroke-opacity=\"{alpha:.3}\"")
                            } else {
                                String::new()
                            };
                            self.body.push_str(&format!(
                                "<line x1=\"{x1:.3}\" y1=\"{y1:.3}\" x2=\"{x2:.3}\" y2=\"{y2:.3}\" stroke=\"{hex}\" stroke-width=\"{:.3}\"{op}/>",
                                side.width
                            ));
                        }
                    }
                }
            }
            if !drew_per_side_border
                && node.border_width > 0.01
                && let Some(bc) = node.border_color.as_deref()
                && let Some((hex, alpha)) = parse_css_rgba_str(bc)
            {
                let mut attrs = format!(
                    " fill=\"none\" stroke=\"{hex}\" stroke-width=\"{:.3}\"",
                    node.border_width
                );
                if alpha < 0.999 {
                    attrs.push_str(&format!(" stroke-opacity=\"{alpha:.3}\""));
                }
                let inset = node.border_width / 2.0;
                let inner_radii = [
                    (border_box.radii[0] - inset).max(0.0),
                    (border_box.radii[1] - inset).max(0.0),
                    (border_box.radii[2] - inset).max(0.0),
                    (border_box.radii[3] - inset).max(0.0),
                ];
                self.body.push_str(&rounded_box_svg_element(
                    bounds.x + inset,
                    bounds.y + inset,
                    (bounds.width - node.border_width).max(0.0),
                    (bounds.height - node.border_width).max(0.0),
                    inner_radii,
                    &attrs,
                ));
            }

            if !node.text_runs.is_empty() {
                for run in &node.text_runs {
                    let display_text = if run.preserve_spaces {
                        run.text.as_str()
                    } else {
                        run.text.trim()
                    };
                    if display_text.is_empty() {
                        continue;
                    }
                    let (fill_hex, fill_alpha) = run
                        .color
                        .as_deref()
                        .or(node.color.as_deref())
                        .and_then(parse_css_rgba_str)
                        .unwrap_or_else(|| ("#000000".into(), 1.0));
                    let op = if fill_alpha < 0.999 {
                        format!(" fill-opacity=\"{fill_alpha:.3}\"")
                    } else {
                        String::new()
                    };
                    let font_size = if run.font_size > 0.0 {
                        run.font_size
                    } else if node.font_size > 0.0 {
                        node.font_size
                    } else {
                        16.0
                    };
                    let family = escape_xml_text(
                        run.font_family
                            .as_deref()
                            .or(node.font_family.as_deref())
                            .unwrap_or("system-ui, sans-serif"),
                    );
                    let weight = run
                        .font_weight
                        .as_deref()
                        .or(node.font_weight.as_deref())
                        .unwrap_or("400");
                    let style_attr = match run.font_style.as_deref() {
                        Some(s) if !s.is_empty() && s != "normal" => {
                            format!(" font-style=\"{}\"", escape_xml_text(s))
                        }
                        _ => String::new(),
                    };
                    let letter_spacing_attr = match run.letter_spacing.as_deref().map(str::trim) {
                        Some(s) if !s.is_empty() && s != "normal" && s != "0px" && s != "0" => {
                            format!(" letter-spacing=\"{}\"", escape_xml_text(s))
                        }
                        _ => String::new(),
                    };
                    let word_spacing_attr = match run.word_spacing.as_deref().map(str::trim) {
                        Some(s) if !s.is_empty() && s != "normal" && s != "0px" && s != "0" => {
                            format!(" word-spacing=\"{}\"", escape_xml_text(s))
                        }
                        _ => String::new(),
                    };
                    let space_attr = if run.preserve_spaces {
                        " xml:space=\"preserve\""
                    } else {
                        ""
                    };
                    let raw_deco = run.text_decoration.as_deref().map(str::trim).unwrap_or("");
                    let has_underline = raw_deco.split_whitespace().any(|t| t == "underline");
                    let custom_deco_color = run
                        .text_decoration_color
                        .as_deref()
                        .and_then(parse_css_rgba_str)
                        .filter(|(dh, da)| *dh != fill_hex || (*da - fill_alpha).abs() > 0.01);
                    let custom_deco_thick = run
                        .text_decoration_thickness
                        .as_deref()
                        .map(str::trim)
                        .and_then(|s| s.strip_suffix("px"))
                        .and_then(|s| s.parse::<f64>().ok())
                        .filter(|&v| v > 0.01);
                    let draw_custom_underline = has_underline
                        && run.width > 0.0
                        && (custom_deco_color.is_some() || custom_deco_thick.is_some());
                    let filtered_deco: String = raw_deco
                        .split_whitespace()
                        .filter(|&t| !(draw_custom_underline && t == "underline"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let deco_attr = if !filtered_deco.is_empty() && filtered_deco != "none" {
                        format!(" text-decoration=\"{}\"", escape_xml_text(&filtered_deco))
                    } else {
                        String::new()
                    };
                    self.body.push_str(&format!(
                        "<text x=\"{:.3}\" y=\"{:.3}\" font-family=\"{family}\" font-size=\"{font_size:.2}\" font-weight=\"{weight}\"{style_attr}{letter_spacing_attr}{word_spacing_attr}{space_attr}{deco_attr} fill=\"{fill_hex}\"{op}>{}</text>",
                        run.x,
                        run.y,
                        escape_xml_text(display_text)
                    ));
                    if draw_custom_underline {
                        let (uh, ua) = custom_deco_color.unwrap_or((fill_hex, fill_alpha));
                        let thick = custom_deco_thick.unwrap_or_else(|| (font_size * 0.08).max(1.0));
                        let uy = run.y + (font_size * 0.09).max(2.0) + thick / 2.0;
                        let uop = if ua < 0.999 {
                            format!(" stroke-opacity=\"{ua:.3}\"")
                        } else {
                            String::new()
                        };
                        self.body.push_str(&format!(
                            "<line x1=\"{:.3}\" y1=\"{uy:.3}\" x2=\"{:.3}\" y2=\"{uy:.3}\" stroke=\"{uh}\" stroke-width=\"{thick:.3}\"{uop}/>",
                            run.x,
                            run.x + run.width
                        ));
                    }
                }
            } else if let Some(text) = node.text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let (fill_hex, fill_alpha) = node
                    .color
                    .as_deref()
                    .and_then(parse_css_rgba_str)
                    .unwrap_or_else(|| ("#000000".into(), 1.0));
                let op = if fill_alpha < 0.999 {
                    format!(" fill-opacity=\"{fill_alpha:.3}\"")
                } else {
                    String::new()
                };
                let font_size = if node.font_size > 0.0 {
                    node.font_size
                } else {
                    16.0
                };
                let family = escape_xml_text(
                    node.font_family
                        .as_deref()
                        .unwrap_or("system-ui, sans-serif"),
                );
                let weight = node.font_weight.as_deref().unwrap_or("400");
                let tx = if node.text_x > 0.0 {
                    node.text_x
                } else {
                    bounds.x
                };
                let ty = if node.text_y > 0.0 {
                    node.text_y
                } else {
                    bounds.y + font_size
                };
                self.body.push_str(&format!(
                    "<text x=\"{tx:.3}\" y=\"{ty:.3}\" font-family=\"{family}\" font-size=\"{font_size:.2}\" font-weight=\"{weight}\" fill=\"{fill_hex}\"{op}>{}</text>",
                    escape_xml_text(text)
                ));
            }
        }

        if open_own_g {
            self.body.push_str("</g>");
        }

        if !node.children.is_empty() {
            let open_overflow_g = if let Some(oc) = &node.overflow_clip
                && oc.width > 0.0
                && oc.height > 0.0
            {
                let cid = self.emit_clip_rect(oc);
                self.body
                    .push_str(&format!("<g clip-path=\"url(#clip{cid})\">"));
                true
            } else {
                false
            };
            for child in &node.children {
                self.emit_node(child);
            }
            if open_overflow_g {
                self.body.push_str("</g>");
            }
        }

        if open_group {
            self.body.push_str("</g>");
        }
        for clip in &node.ancestor_clips {
            if clip.width > 0.0 && clip.height > 0.0 {
                self.body.push_str("</g>");
            }
        }
    }
}

/// Renders a Chromium paint-order tree of DOM nodes into a self-contained vector
/// SVG with `<defs>` (`<linearGradient>`, `<radialGradient>`, `<clipPath>`, `<filter>`),
/// preserving CSS stacking contexts, group opacity, overflow clipping, inline SVGs,
/// pseudo-elements, box shadows, per-corner radii, and 2D transforms.
pub fn render_dom_paint_nodes_to_svg(
    width: u32,
    height: u32,
    background: &str,
    nodes: &[DomPaintNode],
) -> String {
    render_dom_paint_nodes_to_svg_with_fonts(width, height, background, &[], nodes)
}

pub fn render_dom_paint_nodes_to_svg_with_fonts(
    width: u32,
    height: u32,
    background: &str,
    font_faces: &[String],
    nodes: &[DomPaintNode],
) -> String {
    let mut ctx = DomSvgCtx {
        defs: String::new(),
        body: String::new(),
        grad_idx: 0,
        clip_idx: 0,
        filter_idx: 0,
        mask_idx: 0,
    };

    if !font_faces.is_empty() {
        ctx.defs.push_str("<style><![CDATA[");
        for rule in font_faces {
            ctx.defs.push_str(rule);
        }
        ctx.defs.push_str("]]></style>");
    }

    if let Some((hex, alpha)) = parse_css_rgba_str(background) {
        let op = if alpha < 0.999 {
            format!(" fill-opacity=\"{alpha:.3}\"")
        } else {
            String::new()
        };
        ctx.body.push_str(&format!(
            "<rect width=\"{width}\" height=\"{height}\" fill=\"{hex}\"{op}/>"
        ));
    }

    for node in nodes {
        ctx.emit_node(node);
    }

    let defs_xml = if ctx.defs.is_empty() {
        String::new()
    } else {
        format!("<defs>{}</defs>", ctx.defs)
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">{defs_xml}{}</svg>",
        ctx.body
    )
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
    if let Some(code)=size.document_source() {
        let target=crate::document_layers::editor_document_layer(project,size,element_id)?;
        let mut declarations=crate::authored_geometry::direct_layer_declarations(code,f64::from(size.width));
        let decls=declarations.remove(&element_id).unwrap_or_default();
        let mut out=format!("{} {{\n",css_selector_for_element(&target));
        for (property,value) in decls {
            use std::fmt::Write;
            let _=writeln!(out,"  {property}: {value};");
        }
        out.push('}');
        return Ok(out);
    }
    let elements = crate::elements::resolve_layout_elements(project, page, size_id);
    let target = crate::elements::find_element(&elements, element_id)
        .ok_or_else(|| Error("This layer no longer exists.".into()))?;
    let bounds = canvas_layout_bounds(project, page, size, &elements);
    let rect = bounds.get(&element_id).copied().unwrap_or(target.rect);
    let resolved_style;
    let style = if let Some(code) = size.code().filter(|c| !c.html.trim().is_empty()) {
        resolved_style = crate::authored_geometry::resolve_element_style_from_shared_code_for_width(
            code,
            element_id,
            &target.style,
            f64::from(size.width),
        );
        &resolved_style
    } else {
        &target.style
    };
    let decls = crate::web_codegen::element_css_snippet_declarations(target, rect, style);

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
                    let grad_id = extras.push_gradient(grad, at);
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
        let grad_bounds = path_bounds(&path).unwrap_or(Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        });
        let path_ref = scene.push_path(path);
        if let Some(grad) = fill_str.and_then(crate::elements::CssGradient::parse) {
            let grad_id = extras.push_gradient(grad, grad_bounds);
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
                let grad_id = extras.push_gradient(grad, at);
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
        let grad_id = extras.push_gradient(grad, at);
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
    let boxed = layout.boxed;
    let align = layout.align;
    let box_width = layout.box_width;
    let height = layout.line_height;
    let total_height = layout.total_height;
    let text_gradient = crate::elements::CssGradient::parse(&style.color).map(|grad| {
        extras.push_gradient(
            grad,
            Rect {
                x: boxed.x,
                y: boxed.y,
                width: box_width,
                height: total_height,
            },
        )
    });
    let colour = fallback_paint_rgba(&style.color).unwrap_or_else(|| {
        Rgba::parse(&ElementTextStyle::default().color).expect("default text colour")
    });
    let run = Run::of(style);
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

fn format_svg_stop(offset_pct: f64, r: u8, g: u8, b: u8, a: f64) -> String {
    let color = format!("#{:02x}{:02x}{:02x}", r, g, b);
    let opacity_attr = if a <= 1e-4 {
        " stop-opacity=\"0\"".to_owned()
    } else if a < 1.0 - 1e-4 {
        let formatted = format!("{:.4}", a)
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned();
        format!(" stop-opacity=\"{formatted}\"")
    } else {
        String::new()
    };
    let offset = format!("{:.3}", offset_pct.clamp(0.0, 100.0))
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned();
    format!("<stop offset=\"{offset}%\" stop-color=\"{color}\"{opacity_attr}/>")
}

/// Emits SVG `<stop>` elements that reproduce CSS premultiplied-sRGB gradient
/// interpolation inside unpremultiplied SVG 1.1 / `resvg` gradients.
pub(crate) fn svg_gradient_stops(grad: &crate::elements::CssGradient) -> String {
    let parsed: Vec<(f64, Rgba)> = grad
        .stops
        .iter()
        .map(|stop| {
            let rgba = Rgba::parse(&stop.color).unwrap_or(Rgba {
                r: 0,
                g: 0,
                b: 0,
                a: 1.0,
            });
            (stop.position.clamp(0.0, 100.0), rgba)
        })
        .collect();
    if parsed.is_empty() {
        return String::new();
    }
    if parsed.len() == 1 {
        let (pos, c) = parsed[0];
        return format_svg_stop(pos, c.r, c.g, c.b, c.a);
    }

    let mut emitted: Vec<(f64, u8, u8, u8, f64)> = Vec::with_capacity(parsed.len());
    let push_stop = |out: &mut Vec<(f64, u8, u8, u8, f64)>,
                     pos: f64,
                     r: u8,
                     g: u8,
                     b: u8,
                     a: f64| {
        if let Some(&(lp, lr, lg, lb, la)) = out.last() {
            if (lp - pos).abs() <= 1e-6
                && lr == r
                && lg == g
                && lb == b
                && (la - a).abs() <= 1e-5
            {
                return;
            }
        }
        out.push((pos, r, g, b, a));
    };

    for pair in parsed.windows(2) {
        let (p0, s0) = pair[0];
        let (p1, s1) = pair[1];
        if p1 <= p0 + 1e-6 || (s0.a - s1.a).abs() <= 1e-4 {
            push_stop(&mut emitted, p0, s0.r, s0.g, s0.b, s0.a);
            push_stop(&mut emitted, p1, s1.r, s1.g, s1.b, s1.a);
        } else if s0.a <= 1e-4 {
            // Transparent -> visible: premultiplied CSS keeps the visible stop's RGB across the span.
            push_stop(&mut emitted, p0, s1.r, s1.g, s1.b, 0.0);
            push_stop(&mut emitted, p1, s1.r, s1.g, s1.b, s1.a);
        } else if s1.a <= 1e-4 {
            // Visible -> transparent: premultiplied CSS keeps the visible stop's RGB across the span.
            push_stop(&mut emitted, p0, s0.r, s0.g, s0.b, s0.a);
            push_stop(&mut emitted, p1, s0.r, s0.g, s0.b, 0.0);
        } else {
            // Unequal non-zero alphas: adaptively sample the exact CSS premultiplied curve
            // until max premultiplied channel error |c_a - c_b| * |a_a - a_b| / 4 <= 0.25/255.
            let c0 = [f64::from(s0.r), f64::from(s0.g), f64::from(s0.b)];
            let c1 = [f64::from(s1.r), f64::from(s1.g), f64::from(s1.b)];
            let eval = |t: f64| -> ([f64; 3], f64) {
                let a = s0.a + (s1.a - s0.a) * t;
                let w0 = s0.a * (1.0 - t);
                let w1 = s1.a * t;
                let rgb = [
                    ((c0[0] * w0 + c1[0] * w1) / a).clamp(0.0, 255.0),
                    ((c0[1] * w0 + c1[1] * w1) / a).clamp(0.0, 255.0),
                    ((c0[2] * w0 + c1[2] * w1) / a).clamp(0.0, 255.0),
                ];
                (rgb, a)
            };
            fn subdivide(
                p0: f64,
                p1: f64,
                t0: f64,
                ca: [f64; 3],
                aa: f64,
                t1: f64,
                cb: [f64; 3],
                ab: f64,
                depth: u8,
                eval: &impl Fn(f64) -> ([f64; 3], f64),
                out: &mut Vec<(f64, u8, u8, u8, f64)>,
            ) {
                let max_dc = (ca[0] - cb[0])
                    .abs()
                    .max((ca[1] - cb[1]).abs())
                    .max((ca[2] - cb[2]).abs());
                let max_premul_err = max_dc * (aa - ab).abs() / 4.0;
                if max_premul_err > 0.25 && depth < 6 {
                    let tm = 0.5 * (t0 + t1);
                    let (cm, am) = eval(tm);
                    subdivide(p0, p1, t0, ca, aa, tm, cm, am, depth + 1, eval, out);
                    subdivide(p0, p1, tm, cm, am, t1, cb, ab, depth + 1, eval, out);
                } else {
                    let pos = p0 + (p1 - p0) * t1;
                    let r = cb[0].round().clamp(0.0, 255.0) as u8;
                    let g = cb[1].round().clamp(0.0, 255.0) as u8;
                    let b = cb[2].round().clamp(0.0, 255.0) as u8;
                    out.push((pos, r, g, b, ab));
                }
            }

            push_stop(&mut emitted, p0, s0.r, s0.g, s0.b, s0.a);
            subdivide(
                p0,
                p1,
                0.0,
                c0,
                s0.a,
                1.0,
                c1,
                s1.a,
                0,
                &eval,
                &mut emitted,
            );
        }
    }

    let mut stops = String::new();
    for (pos, r, g, b, a) in emitted {
        stops.push_str(&format_svg_stop(pos, r, g, b, a));
    }
    stops
}

pub(crate) fn css_linear_gradient_line(
    grad: &crate::elements::CssGradient,
    bounds: Rect,
) -> (f64, f64, f64, f64) {
    let angle_deg = grad.resolved_angle(bounds.width, bounds.height);
    let rad = angle_deg.to_radians();
    let ux = rad.sin();
    let uy = -rad.cos();
    let w = bounds.width.max(0.0);
    let h = bounds.height.max(0.0);
    let half_len = (w * ux.abs() + h * uy.abs()) / 2.0;
    let cx = bounds.x + w / 2.0;
    let cy = bounds.y + h / 2.0;
    (
        cx - half_len * ux,
        cy - half_len * uy,
        cx + half_len * ux,
        cy + half_len * uy,
    )
}

fn gradient_svg(index: usize, def: &GradientDef) -> String {
    let grad = &def.gradient;
    let stops = svg_gradient_stops(grad);
    match grad.kind {
        crate::elements::GradientKind::Linear => {
            let (x1, y1, x2, y2) = css_linear_gradient_line(grad, def.bounds);
            format!(
                "<linearGradient id=\"grad{index}\" gradientUnits=\"userSpaceOnUse\" x1=\"{x1:.3}\" y1=\"{y1:.3}\" x2=\"{x2:.3}\" y2=\"{y2:.3}\">{stops}</linearGradient>"
            )
        }
        crate::elements::GradientKind::Radial => {
            let bounds = def.bounds;
            let w = bounds.width.max(0.0);
            let h = bounds.height.max(0.0);
            let cx = bounds.x + w / 2.0;
            let cy = bounds.y + h / 2.0;
            let rx = ((w / 2.0) * std::f64::consts::SQRT_2).max(1e-3);
            let ry = ((h / 2.0) * std::f64::consts::SQRT_2).max(1e-3);
            format!(
                "<radialGradient id=\"grad{index}\" gradientUnits=\"userSpaceOnUse\" cx=\"0\" cy=\"0\" r=\"1\" gradientTransform=\"translate({cx:.3} {cy:.3}) scale({rx:.3} {ry:.3})\">{stops}</radialGradient>"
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
            project.pages[0].sizes[0].legacy_elements_mut().push(image);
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
                    size: crate::model::StoredPageSize {
                        elements: Default::default(),
                        code: None,
                        id: uuid::Uuid::new_v4(),
                        label: "Desktop".into(),
                        width: 800,
                        height: 600,
                        kind: crate::model::BoundaryKind::Page,
                        x: 0.0,
                        y: 1000.0,
                    }.into(),
                    moves: vec![],
                    reference: vec![],
                },
            )
            .unwrap();
        let mut framed =
            crate::element_edit::empty_element(ElementKind::Text, rect(20.0, 20.0, 200.0, 40.0));
        framed.text = "Framed".into();
        project.pages[1].sizes[0].replace_legacy_elements(vec![framed].into());
        let mut embed =
            crate::element_edit::empty_element(ElementKind::Embed, rect(10.0, 10.0, 200.0, 100.0));
        embed.url = Some("/about".into());
        project.pages[0].sizes[0].replace_legacy_elements(vec![embed.clone()].into());
        let page = &project.pages[0];
        let svg = boundary_svg(&project, page, page.base_size_id()).unwrap();
        assert!(svg.matches("<path").count() > 1, "{svg}");
        assert!(svg.contains("scale(0.25 0.25)"), "{svg}");
        embed.url = Some(project.pages[0].path.clone());
        project.pages[0].sizes[0].replace_legacy_elements(vec![embed].into());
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
        project.pages[0].sizes[0].replace_legacy_elements(elements.clone().into());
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
        project.pages[0].sizes[0].legacy_elements_mut().push(line);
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
        project.pages[0].sizes[0].replace_legacy_elements(vec![heading].into());
        assert!(sync_layout_fit_rects(&original, &mut project));
        let heading = &project.pages[0].sizes[0].elements()[0];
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
        fixed_project.pages[0].sizes[0].legacy_elements_mut()[0].style.sizing.width = crate::elements::SizingMode::Fixed;
        fixed_project.pages[0].sizes[0].legacy_elements_mut()[0].style.sizing.height = crate::elements::SizingMode::Fixed;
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
        parent.children = project.pages[0].sizes[0].elements().to_vec();
        project.pages[0].sizes[0].replace_legacy_elements(vec![parent].into());
        assert!(sync_layout_fit_rects(&before, &mut project));
        assert_eq!(project.pages[0].sizes[0].elements()[0].children[0].rect.width, 136.0);
        let before = project.clone();
        project.pages[0].sizes[0].legacy_elements_mut()[0].layout = ElementLayout::Stack {
            direction: crate::elements::StackDirection::Column,
            gap: 0.0,
            padding: 20.0,
            align: StackAlign::Start,
            justify: StackJustify::Start,
            wrap: false,
        };
        assert!(sync_layout_fit_rects(&before, &mut project));
        assert_eq!(project.pages[0].sizes[0].elements()[0].children[0].rect.width, 200.0);

        let before = project.clone();
        project.pages[0].sizes[0].legacy_elements_mut()[0].style.sizing.width = crate::elements::SizingMode::Fit;
        project.pages[0].sizes[0].legacy_elements_mut()[0].style.sizing.height = crate::elements::SizingMode::Fit;
        project.pages[0].sizes[0].legacy_elements_mut()[0].style.sizing.max_width = Some(160.0);
        assert!(sync_layout_fit_rects(&before, &mut project));
        let parent = &project.pages[0].sizes[0].elements()[0];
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
            let mut control = project.pages[0].sizes[0].elements()[0].children[0].clone();
            control.kind = kind;
            let measured = sized_in(&mut fonts, &control, rect(0.0, 0.0, 390.0, 844.0));
            assert_eq!(measured.width, 286.0);
            assert_eq!(
                measured.height,
                line_height(&control.style.text_style).ceil() + 1.0
            );
        }
        let mut fixed = project.pages[0].sizes[0].elements()[0].children[0].clone();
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
        project.pages[0].sizes[0].replace_legacy_elements(vec![swatch].into());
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
        page.sizes[0].legacy_elements_mut().push(element);
        let original_code = crate::generate_layout_code(&project, page_id, size_id).unwrap();
        project.pages[0].sizes[0].replace_file_code(Some(original_code.clone().into()));

        let mut session = Session::new(project).unwrap();
        session.execute(session.project().revision, Command::UpdateElements {
            page_id,
            patches: vec![ElementPatch { id, size_id: Some(size_id), style: Some(style), ..Default::default() }],
        }).unwrap();
        let project = session.project();
        let page = project.page(page_id).unwrap();
        let layout = page.size(size_id).unwrap();
        assert_eq!(layout.elements()[0].image, Some(picture));
        assert_eq!(project.picture_uri(picture).as_deref(), Some(uri.as_str()));
        let code = layout.code().unwrap();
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
            session.project().page(page_id).unwrap().size(size_id).unwrap().code().map(|source| source.as_ref()),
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

        project.pages[0].sizes[0].replace_legacy_elements(vec![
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
        .into());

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
        project.pages[0].sizes[0].legacy_elements_mut().push(element);

        let page = &project.pages[0];
        let size = &page.sizes[0];
        let pdf = slide_pdf(
            &project,
            &[RenderPage {
                page,
                width: f64::from(size.width),
                height: f64::from(size.height),
                elements: size.elements().to_vec(),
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
        project.pages[0].sizes[0].legacy_elements_mut().push(card);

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
        project.pages[0].sizes[0].legacy_elements_mut().push(group);
        project.pages[0].sizes[0].replace_file_code(Some(
            crate::PageCode {
                html: format!(
                    "<div data-d=\"{group_id}\" class=\"grp\"></div>\
                     <div data-d=\"{cyan_id}\" class=\"cyan\"></div>"
                ),
                css: ".cyan { background-color: #00ffff; }".into(),
                js: String::new(),
            }
            .into(),
        ));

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
        project.pages[0].sizes[0].legacy_elements_mut().push(card);
        project.pages[0].sizes[0].replace_file_code(Some(
            crate::PageCode {
                html: format!("<div data-d=\"{card_id}\" class=\"grad-card\"></div>"),
                css: ".grad-card { background: linear-gradient(to right, #ff0055, rgb(0, 26, 255)); }".into(),
                js: String::new(),
            }
            .into(),
        ));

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
        project.pages[0].sizes[0].legacy_elements_mut().push(rect_el);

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
        project.pages[0].sizes[0].legacy_elements_mut().push(button);

        let css = element_css_snippet(&project, page_id, size_id, button_id).unwrap();
        assert!(css.starts_with(".primary-cta {"));
        assert!(css.contains("width: 180px;"));
        assert!(css.contains("height: 44px;"));
        assert!(css.contains("background-color: #111827;"));
        assert!(css.contains("border-radius: 8px;"));
        assert!(css.contains("color: #ffffff;"));
        assert!(css.contains("font-weight: 600;"));
    }

    #[test]
    fn element_css_snippet_matches_web_codegen_for_effects_radii_and_borders() {
        let mut project = Project::new(
            "SnippetParity".into(),
            crate::model::Viewport { width: 800, height: 600 },
            crate::model::Appearance::Light,
        )
        .unwrap();
        let mut card = crate::element_edit::empty_element(
            ElementKind::Box,
            Rect { x: 20.0, y: 20.0, width: 240.0, height: 140.0 },
        );
        card.name = Some("Glass Card".into());
        card.rotation = 12.0;
        card.style.fill = Some("linear-gradient(135deg, #0d99ff 0%, #6366f1 100%)".into());
        card.style.corner_radii = Some(crate::elements::CornerRadii {
            top_left: 12.0,
            top_right: 24.0,
            bottom_right: 8.0,
            bottom_left: 16.0,
        });
        card.style.stroke.width = 2.0;
        card.style.stroke.style = crate::elements::StrokeStyle::Dashed;
        card.style.stroke.color = Some("#112233".into());
        card.style.stroke.sides = crate::elements::StrokeSides {
            top: true,
            right: false,
            bottom: true,
            left: false,
        };
        card.style.backdrop_blur = 8.0;
        card.style.blend_mode = crate::elements::BlendMode::Multiply;
        card.style.shadow.color = Some("#00000040".into());
        card.style.shadow.y = 8.0;
        card.style.shadow.blur = 20.0;
        card.style.shadows.push(crate::elements::ElementShadow {
            inset: true,
            x: 0.0,
            y: 1.0,
            blur: 2.0,
            spread: 0.0,
            color: Some("#ffffff66".into()),
            color_style: None,
        });
        let card_id = card.id;
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        project.pages[0].sizes[0].legacy_elements_mut().push(card);

        let css = element_css_snippet(&project, page_id, size_id, card_id).unwrap();
        assert!(css.starts_with(".glass-card {"));
        assert!(css.contains("background: linear-gradient(135deg, #0d99ff 0%, #6366f1 100%);"), "{css}");
        assert!(css.contains("border-top: 2px dashed #112233;"), "{css}");
        assert!(css.contains("border-bottom: 2px dashed #112233;"), "{css}");
        assert!(!css.contains("border-left:"), "{css}");
        assert!(css.contains("border-radius: 12px 24px 8px 16px;"), "{css}");
        assert!(css.contains("backdrop-filter: blur(8px);"), "{css}");
        assert!(css.contains("mix-blend-mode: multiply;"), "{css}");
        assert!(css.contains("rotate(12deg)"), "{css}");
        assert!(css.contains("box-shadow: 0px 8px 20px #00000040, inset 0px 1px 2px 0px #ffffff66;"), "{css}");
        assert!(!css.contains("opacity: 1;"), "{css}");
        assert!(!css.contains("filter: none;"), "{css}");
    }
}
