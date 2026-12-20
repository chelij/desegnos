use super::canvas_worker::{self, Asset, Event, Paint, Viewport, Worker};
use super::*;
use super::code_drawer::DomScope;
use desegnos_core::{CanvasDocument, EditorCanvasCompiler};

const HOST: &str = "/__editor_canvas__";
const BRIDGE: &str = "/__editor_bridge__.js";
const RESIZE_QUIET: Duration = Duration::from_millis(72);
// Known model-only hits can start a drag promptly. Authored geometry may not
// match the model, so leave it time to resolve through the live DOM.
const DRAG_PICK_WAIT: Duration = Duration::from_millis(40);
const CLICK_PICK_WAIT: Duration = Duration::from_millis(240);
const MAX_OSR_PIXELS: usize = 3_700_000;
const MAX_OSR_AXIS: usize = 3800;
const OVERVIEW_PIXELS: usize = 1_000_000;
const OVERSCAN: f64 = 0.225;

#[derive(Clone, Copy, PartialEq, Eq)]
struct DocumentKey {
    project: Uuid,
    page: Uuid,
    size: Uuid,
    revision: u64,
    preview: u64,
}

impl DocumentKey {
    fn layout(self) -> (Uuid, Uuid, Uuid) {
        (self.project, self.page, self.size)
    }
}

struct DocumentReply {
    key: DocumentKey,
    path: String,
    doc: CanvasDocument,
}

#[derive(Clone, Copy, PartialEq)]
struct Layout {
    world: Rect,
    viewport: Viewport,
    scale: f64,
    offset: [u32; 2], // Chromium view origin, in CSS pixels after scaling.
    full: bool,
}

impl Layout {
    fn full_page(world: Rect, dpr: f32, scale: f64) -> Self {
        Self {
            world,
            viewport: Viewport {
                width: (world.width * scale).ceil().max(1.) as u32,
                height: (world.height * scale).ceil().max(1.) as u32,
                dpr,
            },
            scale,
            offset: [0, 0],
            full: true,
        }
    }

    fn within(self, budget: usize) -> bool {
        let [width, height] = self.viewport.pixels();
        width <= MAX_OSR_AXIS && height <= MAX_OSR_AXIS && width * height <= budget
    }

    fn overview(world: Rect, dpr: f32, zoom: f64) -> Self {
        largest_fit(zoom, |scale| {
            Self::full_page(world, dpr, scale).within(OVERVIEW_PIXELS)
        })
        .map(|scale| Self::full_page(world, dpr, scale))
        .expect("a one-DIP overview fits")
    }

    fn visible(world: Rect, aperture: Rect, [x, y, zoom]: [f64; 3]) -> Option<Rect> {
        let left = ((aperture.x - x) / zoom).max(world.x);
        let top = ((aperture.y - y) / zoom).max(world.y);
        let right = ((aperture.x + aperture.width - x) / zoom).min(world.x + world.width);
        let bottom = ((aperture.y + aperture.height - y) / zoom).min(world.y + world.height);
        (right > left && bottom > top).then_some(Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
    }

    fn target(world: Rect, visible: Rect, aperture: Rect, dpr: f32, zoom: f64) -> Self {
        let full = Self::full_page(world, dpr, zoom);
        if full.within(MAX_OSR_PIXELS) {
            return full;
        }
        let crop =
            |scale, overscan| Self::slice(world, visible, aperture, dpr, scale, zoom, overscan);
        // Spend the pixel budget on the visible area first. Only lower the
        // raster scale if the visible area alone cannot fit a single surface.
        let scale = largest_fit(zoom, |scale| crop(scale, 0.).within(MAX_OSR_PIXELS))
            .expect("a one-DIP crop fits");
        let overscan =
            largest_fit(1., |amount| crop(scale, amount).within(MAX_OSR_PIXELS)).unwrap_or(0.);
        crop(scale, overscan)
    }

    fn slice(
        world: Rect,
        visible: Rect,
        aperture: Rect,
        dpr: f32,
        scale: f64,
        zoom: f64,
        overscan: f64,
    ) -> Self {
        let axis = |start: f64, total: f64, shown: f64, extent: f64, aperture: f64| {
            let margin = aperture * (scale / zoom) * OVERSCAN * overscan;
            let first = ((shown - start) * scale - margin).floor().max(0.) as u32;
            let last =
                (((shown - start + extent) * scale + margin).min(total * scale)).ceil() as u32;
            (first, last.saturating_sub(first).max(1))
        };
        let (x, width) = axis(
            world.x,
            world.width,
            visible.x,
            visible.width,
            aperture.width,
        );
        let (y, height) = axis(
            world.y,
            world.height,
            visible.y,
            visible.height,
            aperture.height,
        );
        Self {
            world,
            viewport: Viewport { width, height, dpr },
            scale,
            offset: [x, y],
            full: false,
        }
    }

    fn placement(self) -> [f64; 5] {
        [
            -f64::from(self.offset[0]),
            -f64::from(self.offset[1]),
            self.world.width,
            self.world.height,
            self.scale,
        ]
    }

    fn density(self) -> f64 {
        self.scale * self.viewport.scale()
    }

    fn crop_world(self) -> Rect {
        let [width, height] = self.viewport.pixels();
        let density = self.density();
        Rect {
            x: self.world.x + f64::from(self.offset[0]) / self.scale,
            y: self.world.y + f64::from(self.offset[1]) / self.scale,
            width: width as f64 / density,
            height: height as f64 / density,
        }
    }

    fn covers(self, visible: Rect) -> bool {
        let crop = self.crop_world();
        const EPSILON: f64 = 1e-8;
        crop.x <= visible.x + EPSILON
            && crop.y <= visible.y + EPSILON
            && crop.x + crop.width + EPSILON >= visible.x + visible.width
            && crop.y + crop.height + EPSILON >= visible.y + visible.height
    }

    fn same_viewport(self, other: Self) -> bool {
        self.viewport == other.viewport && self.placement() == other.placement()
    }

    fn document_point(self, [x, y, zoom]: [f64; 3], position: Point<Pixels>) -> Option<[f64; 2]> {
        let x = (f64::from(position.x) - x) / zoom - self.world.x;
        let y = (f64::from(position.y) - y) / zoom - self.world.y;
        (x >= 0. && x < self.world.width && y >= 0. && y < self.world.height).then_some([x, y])
    }

    fn viewport_point(self, camera: [f64; 3], position: Point<Pixels>) -> Option<[f64; 2]> {
        let [x, y] = self.document_point(camera, position)?;
        let [left, top] = self.offset.map(f64::from);
        let [px, py] = [x * self.scale - left, y * self.scale - top];
        (px >= 0.
            && px < f64::from(self.viewport.width)
            && py >= 0.
            && py < f64::from(self.viewport.height))
        .then_some([px, py])
    }

    fn local(self, camera: [f64; 3], position: Point<Pixels>) -> Option<[i32; 2]> {
        self.viewport_point(camera, position)
            .map(|point| point.map(|v| v.floor() as i32))
    }
}

// Preserve the requested scale exactly whenever it fits. The boundary is
// quantized to Chromium DIPs, so verify actual rounded pixel dimensions.
fn largest_fit(max: f64, fits: impl Fn(f64) -> bool) -> Option<f64> {
    if fits(max) {
        return Some(max);
    }
    let (mut low, mut high) = (0., max);
    for _ in 0..18 {
        let middle = (low + high) * 0.5;
        if fits(middle) {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low > 0.).then_some(low)
}

type Artboard = (Uuid, Uuid);

struct DisplayFrame {
    image: Arc<RenderImage>,
    patches: Vec<canvas_worker::DirtyPatch>,
    dimensions: [usize; 2],
    layout: Layout,
    crop_world: Rect,
    artboard: Artboard,
}

impl DisplayFrame {
    fn drop_images(self, window: &mut Window) {
        let _ = window.drop_image(self.image);
        for patch in self.patches {
            let _ = window.drop_image(patch.image);
        }
    }

    fn apply_patches(
        &mut self,
        incoming: Vec<canvas_worker::DirtyPatch>,
        window: &mut Window,
    ) {
        let mut retired = Vec::new();
        for patch in incoming {
            let [nx, ny, nw, nh] = patch.rect;
            let mut i = 0;
            while i < self.patches.len() {
                let [ox, oy, ow, oh] = self.patches[i].rect;
                if ox >= nx && oy >= ny && ox + ow <= nx + nw && oy + oh <= ny + nh {
                    retired.push(self.patches.remove(i).image);
                } else {
                    i += 1;
                }
            }
            self.patches.push(patch);
        }
        if !retired.is_empty() {
            window.on_next_frame(move |window, _| {
                for image in retired {
                    let _ = window.drop_image(image);
                }
            });
        }
    }
    fn relocate(&mut self, world: Rect) {
        self.layout.world = world;
        self.crop_world = self.layout.crop_world();
    }

    fn matches(&self, artboard: Artboard, world: Rect) -> bool {
        self.artboard == artboard
            && self.layout.world.width == world.width
            && self.layout.world.height == world.height
    }
}

fn store_display_frame(
    image: &mut Option<DisplayFrame>,
    overview: &mut Option<DisplayFrame>,
    frame: DisplayFrame,
    warmup: bool,
) -> [Option<DisplayFrame>; 2] {
    if warmup
        && image.as_ref().is_some_and(|visible| {
            visible.matches(frame.artboard, frame.layout.world)
                && visible.layout.density() > frame.layout.density()
        })
    {
        // Keep the sharp texture in front, including on subsequent paints
        // from this warmup generation before CEF returns to the crop.
        return [overview.replace(frame), None];
    }

    let layout = frame.layout;
    let artboard = frame.artboard;
    let previous = image.replace(frame);
    if layout.full {
        [previous, overview.take()]
    } else if previous
        .as_ref()
        .is_some_and(|frame| frame.layout.full && frame.matches(artboard, layout.world))
    {
        [std::mem::replace(overview, previous), None]
    } else {
        [previous, None]
    }
}

#[derive(Clone, Copy)]
struct ViewportPlacement {
    generation: i32,
    layout: Layout,
    artboard: Artboard,
    warmup: bool,
}

impl ViewportPlacement {
    fn matches(&self, artboard: Artboard, world: Rect) -> bool {
        self.artboard == artboard
            && self.layout.world.width == world.width
            && self.layout.world.height == world.height
    }
}

struct Pane {
    session: Uuid,
    nonce: String,
    doc_generation: u64,
    worker: Worker,
    doc: DocumentReply,
    active_view: ViewportPlacement,
    pending_view: Option<ViewportPlacement>,
    artboard: Artboard,
    artwork_world: Rect,
    visible_world: Option<Rect>,
    image: Option<DisplayFrame>,
    overview: Option<DisplayFrame>,
    loaded: bool,
    reloading: bool,
    visible: bool,
    dark: bool,
    hover_inside: bool,
    pressed: u32,
    overlay: Option<canvas_overlay::Overlay>,
    background: String,
    pick: Option<Pick>,
}

struct Pick {
    request: u64,
    event: MouseDownEvent,
    sent: Instant,
    fast_drag_fallback: bool,
    motion: Option<MouseMoveEvent>,
    release: Option<MouseUpEvent>,
}

impl Pick {
    fn moved_past_slop(&self, position: Point<Pixels>) -> bool {
        let delta = position - self.event.position;
        f64::from(delta.x).abs() + f64::from(delta.y).abs() > 2.
    }

    fn movement(&mut self, event: &MouseMoveEvent) {
        if self.release.is_none()
            && event.dragging()
            && (self.motion.is_some() || self.moved_past_slop(event.position))
        {
            self.motion = Some(event.clone());
        }
    }

    fn defer_release(&mut self, event: &MouseUpEvent) -> bool {
        if event.button != MouseButton::Left
            || self.release.is_some()
            || self.fast_drag_fallback
                && (self.motion.is_some() || self.moved_past_slop(event.position))
        {
            return false;
        }
        self.release = Some(event.clone());
        true
    }

    fn needs_fallback(&self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.sent);
        elapsed >= CLICK_PICK_WAIT
            || self.fast_drag_fallback && self.motion.is_some() && elapsed >= DRAG_PICK_WAIT
    }
}

#[derive(serde::Deserialize)]
struct HitReply {
    token: String,
    request: u64,
    ids: Vec<String>,
    #[serde(default)]
    passive: bool,
    #[serde(default)]
    bounds: BTreeMap<String, [f64; 4]>,
}

#[derive(serde::Deserialize)]
struct BoundsReply {
    token: String,
    bounds: BTreeMap<String, [f64; 4]>,
    #[serde(default)]
    sizes: BTreeMap<String, [f64; 2]>,
    #[serde(default)]
    hidden: Vec<String>,
    #[serde(default)]
    rev: Option<u64>,
}

pub(super) fn apply_live_bounds(
    live_rects: &mut BTreeMap<(Uuid, Uuid), BTreeMap<Uuid, Rect>>,
    last_known_live_rects: &mut BTreeMap<(Uuid, Uuid), BTreeMap<Uuid, Rect>>,
    hidden_in_dom: &mut BTreeMap<(Uuid, Uuid), std::collections::BTreeSet<Uuid>>,
    hits: &mut [Hit],
    artboard: (Uuid, Uuid),
    artwork_world: Rect,
    bounds: BTreeMap<String, [f64; 4]>,
    hidden: Vec<String>,
) -> bool {
    let mut world_rects = BTreeMap::new();
    for (id_str, [x, y, width, height]) in bounds {
        let Ok(id) = Uuid::parse_str(&id_str) else {
            continue;
        };
        if ![x, y, width, height].iter().all(|n| n.is_finite()) || width <= 0. || height <= 0. {
            continue;
        }
        world_rects.insert(
            id,
            Rect {
                x: artwork_world.x + x,
                y: artwork_world.y + y,
                width,
                height,
            },
        );
    }
    let mut hidden_ids = std::collections::BTreeSet::new();
    for id_str in hidden {
        if let Ok(id) = Uuid::parse_str(&id_str) {
            world_rects.remove(&id);
            hidden_ids.insert(id);
        }
    }
    if !world_rects.is_empty() {
        let remembered = last_known_live_rects.entry(artboard).or_default();
        for (&id, &rect) in &world_rects {
            remembered.insert(id, rect);
        }
    }
    let mut hits_changed = false;
    for hit in hits {
        if (hit.page, hit.size) != artboard {
            continue;
        }
        let next_painted = hit.element.visible && !hidden_ids.contains(&hit.element.id);
        if hit.painted != next_painted {
            hit.painted = next_painted;
            hits_changed = true;
        }
        if let Some(&rect) = world_rects.get(&hit.element.id)
            && hit.rect != rect
        {
            hit.rect = rect;
            hits_changed = true;
        }
    }
    let map_changed = live_rects.get(&artboard) != Some(&world_rects);
    if map_changed {
        live_rects.insert(artboard, world_rects);
    }
    let hidden_changed = if hidden_ids.is_empty() {
        hidden_in_dom.remove(&artboard).is_some()
    } else if hidden_in_dom.get(&artboard) != Some(&hidden_ids) {
        hidden_in_dom.insert(artboard, hidden_ids);
        true
    } else {
        false
    };
    map_changed || hidden_changed || hits_changed
}

#[derive(serde::Deserialize)]
struct InlineTextPayload {
    id: String,
    text: String,
    commit: bool,
}

#[derive(serde::Deserialize)]
struct InlineTextReply {
    token: String,
    #[serde(rename = "inlineText")]
    inline_text: InlineTextPayload,
}

#[derive(serde::Deserialize)]
struct InlineCopyPayload {
    text: String,
}

#[derive(serde::Deserialize)]
struct InlineCopyReply {
    token: String,
    #[serde(rename = "inlineCopy")]
    inline_copy: InlineCopyPayload,
}

#[derive(serde::Deserialize)]
struct HighlightReply {
    token: String,
    highlight: u64,
    rects: Vec<[f64; 4]>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct InspectedStyle {
    id: String,
    background_color: String,
    background_image: String,
    color: String,
    font_family: String,
    font_size: String,
    font_weight: String,
    font_style: String,
    line_height: String,
    letter_spacing: String,
    text_align: String,
    text_decoration_line: String,
    border_top_style: String,
    border_top_width: String,
    border_top_color: String,
    border_top_left_radius: String,
    box_shadow: String,
    filter: String,
    #[serde(default)]
    backdrop_filter: String,
    opacity: String,
    #[serde(default)]
    gap: String,
    #[serde(default)]
    row_gap: String,
    #[serde(default)]
    column_gap: String,
    #[serde(default)]
    padding_top: String,
    #[serde(default)]
    padding_right: String,
    #[serde(default)]
    padding_bottom: String,
    #[serde(default)]
    padding_left: String,
}

impl InspectedStyle {
    fn to_declarations(&self) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        let bg_transparent = self.background_color == "rgba(0, 0, 0, 0)"
            || self.background_color.eq_ignore_ascii_case("transparent");
        if !bg_transparent && !self.background_color.is_empty() {
            map.insert("background-color".into(), self.background_color.clone());
        } else if self.background_image != "none" && !self.background_image.is_empty() {
            map.insert("background".into(), self.background_image.clone());
        } else {
            map.insert("background-color".into(), "transparent".into());
        }
        if !self.color.is_empty() {
            map.insert("color".into(), self.color.clone());
        }
        if !self.font_family.is_empty() {
            map.insert("font-family".into(), self.font_family.clone());
        }
        if !self.font_size.is_empty() {
            map.insert("font-size".into(), self.font_size.clone());
        }
        if !self.font_weight.is_empty() {
            map.insert("font-weight".into(), self.font_weight.clone());
        }
        if !self.font_style.is_empty() {
            map.insert("font-style".into(), self.font_style.clone());
        }
        if !self.line_height.is_empty() && self.line_height != "normal" {
            map.insert("line-height".into(), self.line_height.clone());
        }
        if !self.letter_spacing.is_empty() && self.letter_spacing != "normal" {
            map.insert("letter-spacing".into(), self.letter_spacing.clone());
        }
        if !self.text_align.is_empty() {
            map.insert("text-align".into(), self.text_align.clone());
        }
        if !self.text_decoration_line.is_empty() {
            map.insert("text-decoration".into(), self.text_decoration_line.clone());
        }
        if self.border_top_style == "none" || self.border_top_width == "0px" {
            map.insert("border".into(), "none".into());
        } else {
            if !self.border_top_width.is_empty() {
                map.insert("border-width".into(), self.border_top_width.clone());
            }
            if !self.border_top_color.is_empty() {
                map.insert("border-color".into(), self.border_top_color.clone());
            }
        }
        if !self.border_top_left_radius.is_empty() {
            map.insert("border-radius".into(), self.border_top_left_radius.clone());
        }
        if !self.box_shadow.is_empty() {
            map.insert("box-shadow".into(), self.box_shadow.clone());
        }
        if !self.filter.is_empty() {
            map.insert("filter".into(), self.filter.clone());
        }
        if !self.backdrop_filter.is_empty() {
            map.insert("backdrop-filter".into(), self.backdrop_filter.clone());
        }
        if !self.opacity.is_empty() {
            map.insert("opacity".into(), self.opacity.clone());
        }
        if !self.gap.is_empty() && self.gap != "normal" {
            map.insert("gap".into(), self.gap.clone());
        }
        if !self.row_gap.is_empty() && self.row_gap != "normal" {
            map.insert("row-gap".into(), self.row_gap.clone());
        }
        if !self.column_gap.is_empty() && self.column_gap != "normal" {
            map.insert("column-gap".into(), self.column_gap.clone());
        }
        if !self.padding_top.is_empty() {
            map.insert("padding-top".into(), self.padding_top.clone());
        }
        if !self.padding_right.is_empty() {
            map.insert("padding-right".into(), self.padding_right.clone());
        }
        if !self.padding_bottom.is_empty() {
            map.insert("padding-bottom".into(), self.padding_bottom.clone());
        }
        if !self.padding_left.is_empty() {
            map.insert("padding-left".into(), self.padding_left.clone());
        }
        map
    }
}

#[derive(serde::Deserialize)]
struct InspectReply {
    token: String,
    inspect: u64,
    styles: Vec<InspectedStyle>,
}

#[derive(Clone, PartialEq, Eq)]
struct InspectedScope {
    session: Uuid,
    doc_generation: u64,
    artboard: Artboard,
    revision: u64,
    ids: Vec<Uuid>,
}

#[derive(Default)]
struct InspectedStyles {
    scope: Option<InspectedScope>,
    request: u64,
    styles: BTreeMap<Uuid, BTreeMap<String, String>>,
}

impl InspectedStyles {
    fn clear(&mut self) {
        self.scope = None;
        self.styles.clear();
        self.request = self.request.wrapping_add(1);
    }

    fn has_state(&self) -> bool {
        self.scope.is_some() || !self.styles.is_empty()
    }

    fn begin(&mut self, scope: InspectedScope) -> Option<u64> {
        if self.scope.as_ref() == Some(&scope) {
            return None;
        }
        self.styles.clear();
        self.request = self.request.wrapping_add(1);
        self.scope = Some(scope);
        Some(self.request)
    }

    fn accept(
        &mut self,
        session: Uuid,
        pane_nonce: &str,
        pane_doc_generation: u64,
        pane_ready: bool,
        current_doc_generation: u64,
        reply: InspectReply,
    ) -> bool {
        if !pane_ready
            || pane_doc_generation != current_doc_generation
            || reply.inspect != self.request
            || reply.token != pane_nonce
        {
            return false;
        }
        let Some(scope) = self.scope.as_ref() else {
            return false;
        };
        if scope.session != session || scope.doc_generation != current_doc_generation {
            return false;
        }
        self.styles.clear();
        for style in reply.styles {
            if let Ok(id) = Uuid::parse_str(&style.id) {
                self.styles.insert(id, style.to_declarations());
            }
        }
        true
    }

    fn get(
        &self,
        session: Uuid,
        doc_generation: u64,
        artboard: Artboard,
        id: Uuid,
    ) -> Option<&BTreeMap<String, String>> {
        self.scope.as_ref().filter(|scope| {
            scope.session == session
                && scope.doc_generation == doc_generation
                && scope.artboard == artboard
        })?;
        self.styles.get(&id)
    }
}

#[derive(Default)]
pub(super) struct CefCanvas {
    pane: Option<Pane>,
    retiring: Vec<std::thread::JoinHandle<()>>,
    requested: Option<DocumentKey>,
    compiler: EditorCanvasCompiler,
    compile: Option<Uuid>,
    reply: Option<DocumentReply>,
    failed: Option<(Uuid, Uuid, Uuid)>,
    request: u64,
    doc_generation: u64,
    resize_timer: Option<Uuid>,
    inspected: InspectedStyles,
    live_rects: BTreeMap<(Uuid, Uuid), BTreeMap<Uuid, Rect>>,
    live_unrotated_sizes: BTreeMap<(Uuid, Uuid), BTreeMap<Uuid, (f64, f64)>>,
    last_known_live_rects: BTreeMap<(Uuid, Uuid), BTreeMap<Uuid, Rect>>,
    hidden_in_dom: BTreeMap<(Uuid, Uuid), std::collections::BTreeSet<Uuid>>,
    projected_revision: Option<(Uuid, u64)>,
}

fn script_html(html: &str) -> Vec<u8> {
    let tag = format!(
        "<script src=\"{}{BRIDGE}\"></script>",
        CanvasDocument::ORIGIN
    );
    // Preserve standards mode and place the editor hooks before page scripts.
    let insertion = if html
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("<!doctype")
    {
        html.find('>').map_or(0, |index| index + 1)
    } else {
        0
    };
    let mut bytes = Vec::with_capacity(html.len() + tag.len());
    bytes.extend_from_slice(&html.as_bytes()[..insertion]);
    bytes.extend_from_slice(tag.as_bytes());
    bytes.extend_from_slice(&html.as_bytes()[insertion..]);
    bytes
}

fn canvas_background(background: &str) -> &str {
    if background == "transparent" || desegnos_core::limits::is_hex_colour(background) {
        background
    } else {
        "#ffffff"
    }
}

fn assets(reply: &DocumentReply, nonce: &str, placement: [f64; 5], background: &str) -> Vec<Asset> {
    let bg = canvas_background(background);
    let url = format!("{}/{}", CanvasDocument::ORIGIN, reply.path);
    let host = format!(
        r#"<!doctype html><meta charset="utf-8"><title>Canvas</title>
<style>html,body{{margin:0;overflow:hidden;background:{bg}}} iframe{{position:absolute;left:0;top:0;border:0;transform-origin:top left;background:{bg}}}</style>
<iframe sandbox="allow-scripts" title="Canvas page"></iframe>
<script src="{BRIDGE}"></script><script>window.startCanvasHost({},{},{});</script>"#,
        json!(nonce),
        json!(url),
        json!(placement)
    );
    let mut files = BTreeMap::new();
    for (path, bytes) in &reply.doc.assets {
        let bytes = if path.ends_with(".html") {
            let Ok(html) = std::str::from_utf8(bytes) else {
                continue;
            };
            Arc::new(script_html(html))
        } else {
            bytes.clone()
        };
        files.insert(path.clone(), bytes);
    }
    files.insert(reply.path.clone(), Arc::new(script_html(&reply.doc.html)));
    files.insert(
        reply.path.replace(".html", ".css"),
        Arc::new(reply.doc.css.as_bytes().to_vec()),
    );
    files.insert(
        "behaviours.js".into(),
        Arc::new(reply.doc.js.as_bytes().to_vec()),
    );
    files.insert(
        HOST.trim_start_matches('/').into(),
        Arc::new(host.into_bytes()),
    );
    files.insert(
        BRIDGE.trim_start_matches('/').into(),
        Arc::new(include_bytes!("canvas_pane.js").to_vec()),
    );
    files
        .into_iter()
        .map(|(path, bytes)| Asset {
            mime: if path == HOST.trim_start_matches('/') {
                "text/html; charset=utf-8"
            } else {
                CanvasDocument::content_type(&path)
            },
            path: format!("/{path}"),
            bytes,
        })
        .collect()
}

fn next_view_generation(active: i32, pending: Option<i32>) -> i32 {
    pending
        .map_or(active, |generation| generation.max(active))
        .checked_add(1)
        .unwrap_or(1)
}

fn warm_load_command(viewport: Viewport, dark: bool, generation: i32) -> Value {
    json!({
        "cmd": "load",
        "url": format!("{}{HOST}", CanvasDocument::ORIGIN),
        "width": viewport.width,
        "height": viewport.height,
        "scale": viewport.scale(),
        "dark": dark,
        "generation": generation,
    })
}

impl Pane {
    fn clear_images(&mut self, window: &mut Window) {
        for frame in [self.overview.take(), self.image.take()]
            .into_iter()
            .flatten()
        {
            frame.drop_images(window);
        }
    }

    fn input_layout(&self) -> Option<Layout> {
        self.image
            .as_ref()
            .filter(|frame| frame.matches(self.artboard, self.artwork_world))?;
        let view = self.pending_view.unwrap_or(self.active_view);
        view.matches(self.artboard, self.artwork_world)
            .then_some(view.layout)
    }

    #[allow(clippy::too_many_arguments)]
    fn reload_warm(
        &mut self,
        reply: DocumentReply,
        doc_generation: u64,
        artboard: (Uuid, Uuid),
        world: Rect,
        visible: Option<Rect>,
        layout: Layout,
        dark: bool,
        background: String,
        window: &mut Window,
    ) {
        let generation = next_view_generation(
            self.active_view.generation,
            self.pending_view.map(|view| view.generation),
        );
        self.clear_images(window);
        self.clear_pointer();
        self.pick = None;
        self.overlay = None;
        self.nonce = Uuid::new_v4().to_string();
        self.doc_generation = doc_generation;
        self.doc = reply;
        self.active_view = ViewportPlacement {
            generation,
            layout,
            artboard,
            warmup: false,
        };
        self.pending_view = None;
        self.artboard = artboard;
        self.artwork_world = world;
        self.visible_world = visible;
        self.loaded = false;
        self.reloading = true;
        self.visible = true;
        self.dark = dark;
        self.background = background;
        self.worker
            .files(assets(&self.doc, &self.nonce, layout.placement(), &self.background));
        self.worker
            .send(warm_load_command(layout.viewport, dark, generation));
    }

    fn patch(&mut self, next: DocumentReply, background: &str) -> bool {
        let current = &self.doc.doc;
        let html_changed = next.doc.html != current.html;
        let reload = next.doc.js != current.js || next.doc.assets != current.assets;
        let css_changed = next.doc.css != current.css;
        let background_changed = background != self.background;
        if background_changed {
            self.background = background.into();
        }
        let changed = css_changed || html_changed || reload || background_changed;
        if changed {
            if html_changed || reload {
                self.worker.files(assets(
                    &next,
                    &self.nonce,
                    self.active_view.layout.placement(),
                    &self.background,
                ));
            }
            let clear_draft = self.overlay.as_mut().is_some_and(|overlay| {
                !std::mem::take(&mut overlay.draft).is_empty()
            });
            let css = if css_changed { json!(&next.doc.css) } else { Value::Null };
            let (next_html, current_html) = if html_changed && !reload {
                (json!(&next.doc.html), json!(&current.html))
            } else {
                (Value::Null, Value::Null)
            };
            let backdrop = json!(background_changed.then(|| canvas_background(background)));
            let rev = next.key.revision;
            self.worker.script(format!(
                "window.patchCanvas({css},{next_html},{current_html},{clear_draft},{reload},{backdrop},{rev})"
            ));
        }
        self.doc = next;
        changed
    }

    fn clear_pointer(&mut self) {
        if std::mem::take(&mut self.pressed) != 0 {
            self.worker.send(json!({"cmd":"capture-lost"}));
        }
        if std::mem::take(&mut self.hover_inside) {
            self.worker.send(json!({"cmd":"move","x":0,"y":0,"leave":true}));
        }
    }

    fn pointer(
        &mut self,
        camera: [f64; 3],
        position: Point<Pixels>,
        modifiers: Modifiers,
        button: Option<(MouseButton, bool, usize)>,
    ) {
        if !self.loaded || !self.visible {
            return;
        }
        let point = self
            .input_layout()
            .and_then(|layout| layout.local(camera, position));
        if let Some([x, y]) = point {
            let modifiers = cef_modifiers(modifiers) | self.pressed;
            if let Some((button, up, count)) = button {
                let (name, bit) = match button {
                    MouseButton::Left => ("left", 16),
                    MouseButton::Middle => ("middle", 32),
                    MouseButton::Right => ("right", 64),
                    _ => return,
                };
                if up {
                    if self.pressed & bit == 0 {
                        return;
                    }
                    self.pressed &= !bit;
                } else {
                    self.pressed |= bit;
                }
                self.hover_inside = true;
                self.worker.send(json!({"cmd":"button","x":x,"y":y,"modifiers":modifiers,"button":name,"up":up,"count":count}));
            } else {
                self.hover_inside = true;
                self.worker
                    .send(json!({"cmd":"move","x":x,"y":y,"modifiers":modifiers}));
            }
        } else {
            if self.hover_inside {
                self.hover_inside = false;
                self.worker
                    .send(json!({"cmd":"move","x":0,"y":0,"leave":true}));
            }
            if let Some((button, true, count)) = button {
                let (name, bit) = match button {
                    MouseButton::Left => ("left", 16),
                    MouseButton::Middle => ("middle", 32),
                    MouseButton::Right => ("right", 64),
                    _ => return,
                };
                if self.pressed & bit != 0 {
                    self.pressed &= !bit;
                    self.worker.send(
                        json!({"cmd":"button","button":name,"up":true,"x":0,"y":0,"count":count}),
                    );
                }
            }
        }
    }
}

fn cef_modifiers(m: Modifiers) -> u32 {
    (u32::from(m.shift) << 1)
        | (u32::from(m.control) << 2)
        | (u32::from(m.alt) << 3)
        | (u32::from(m.platform) << 7)
}

impl CefCanvas {
    fn retire_pane(&mut self, mut pane: Pane) {
        self.retiring.retain(|task| !task.is_finished());
        self.retiring.extend(pane.worker.close());
    }

    #[cfg(test)]
    pub(super) fn needs_close(&self) -> bool {
        self.pane.is_some()
            || self.requested.is_some()
            || self.compile.is_some()
            || self.reply.is_some()
    }

    pub(super) fn inspected_style(
        &self,
        artboard: Artboard,
        id: Uuid,
    ) -> Option<&BTreeMap<String, String>> {
        let pane = self.pane.as_ref()?;
        if !pane.loaded
            || pane.reloading
            || pane.artboard != artboard
            || pane.doc_generation != self.doc_generation
            || self.compile.is_some()
            || self.requested != Some(pane.doc.key)
        {
            return None;
        }
        self.inspected
            .get(pane.session, self.doc_generation, artboard, id)
    }

    pub(super) fn live_rect(&self, key: (Uuid, Uuid), id: Uuid) -> Option<Rect> {
        self.live_rects.get(&key)?.get(&id).copied()
    }

    pub(super) fn live_unrotated_size(&self, key: (Uuid, Uuid), id: Uuid) -> Option<(f64, f64)> {
        self.live_unrotated_sizes.get(&key)?.get(&id).copied()
    }

    pub(super) fn last_known_live_rect(&self, key: (Uuid, Uuid), id: Uuid) -> Option<Rect> {
        self.last_known_live_rects.get(&key)?.get(&id).copied()
    }

    pub(super) fn is_hidden_in_dom(&self, key: (Uuid, Uuid), id: Uuid) -> bool {
        self.hidden_in_dom
            .get(&key)
            .is_some_and(|ids| ids.contains(&id))
    }

    /// Shift or resize cached CEF live rects to match an optimistically
    /// committed geometry preview so the selection outline stays at the
    /// dropped position/size until CEF posts fresh DOM bounds.
    pub(super) fn project_live_rects(&mut self, before: &Project, after: &Project) {
        fn collect(
            elements: &[Element],
            parent: Option<Uuid>,
            out: &mut BTreeMap<Uuid, (Option<Uuid>, Rect)>,
        ) {
            for element in elements {
                out.insert(element.id, (parent, element.rect));
                collect(&element.children, Some(element.id), out);
            }
        }
        for (&(page_id, size_id), rects) in &mut self.live_rects {
            let Some(before_size) = before.page(page_id).ok().and_then(|p| p.size(size_id)) else {
                continue;
            };
            let Some(after_size) = after.page(page_id).ok().and_then(|p| p.size(size_id)) else {
                continue;
            };
            let mut old_rects = BTreeMap::new();
            let mut new_rects = BTreeMap::new();
            collect(&before_size.elements, None, &mut old_rects);
            collect(&after_size.elements, None, &mut new_rects);
            rects.retain(|id, live| {
                let Some(&(after_parent, after_rect)) = new_rects.get(id) else {
                    return false;
                };
                if let Some(&(before_parent, before_rect)) = old_rects.get(id)
                    && before_parent == after_parent
                    && before_rect != after_rect
                {
                    let dx = after_rect.x - before_rect.x;
                    let dy = after_rect.y - before_rect.y;
                    live.x += dx;
                    live.y += dy;
                    if after_rect.width != before_rect.width {
                        live.width = after_rect.width;
                    }
                    if after_rect.height != before_rect.height {
                        live.height = after_rect.height;
                    }
                    if let Some(sizes) = self.live_unrotated_sizes.get_mut(&(page_id, size_id))
                        && let Some((uw, uh)) = sizes.get_mut(id)
                    {
                        if after_rect.width != before_rect.width {
                            *uw = after_rect.width;
                        }
                        if after_rect.height != before_rect.height {
                            *uh = after_rect.height;
                        }
                    }
                }
                true
            });
        }
        self.projected_revision = Some((after.id, after.revision));
    }

    /// Synchronize cached CEF live rects when the authoritative project changes
    /// (Undo/Redo, Nudge, Properties, Align, Code/AI edits), without double-shifting
    /// edits already projected optimistically by `commit_canvas_gesture`.
    pub(super) fn sync_live_rects_for_transition(&mut self, before: &Project, after: &Project) {
        if before.id != after.id {
            self.live_rects.clear();
            self.live_unrotated_sizes.clear();
            self.last_known_live_rects.clear();
            self.hidden_in_dom.clear();
            self.projected_revision = None;
            return;
        }
        if self.projected_revision == Some((after.id, after.revision)) {
            self.projected_revision = None;
            return;
        }
        self.project_live_rects(before, after);
        self.projected_revision = None;
    }

    pub(super) fn clear_live_rects_on_failed_commit(&mut self) {
        if self.projected_revision.take().is_some() {
            self.live_rects.clear();
            self.live_unrotated_sizes.clear();
            self.last_known_live_rects.clear();
            self.hidden_in_dom.clear();
        }
    }

    #[cfg(test)]
    pub(super) fn record_live_bounds(
        &mut self,
        hits: &mut [Hit],
        artboard: (Uuid, Uuid),
        artwork_world: Rect,
        bounds: BTreeMap<String, [f64; 4]>,
    ) -> bool {
        apply_live_bounds(
            &mut self.live_rects,
            &mut self.last_known_live_rects,
            &mut self.hidden_in_dom,
            hits,
            artboard,
            artwork_world,
            bounds,
            Vec::new(),
        )
    }

    pub(super) fn invalidate_document(&mut self) {
        self.requested = None;
        self.reply = None;
        self.compile = None;
        self.compiler = EditorCanvasCompiler::default();
        self.failed = None;
        self.doc_generation = self.doc_generation.wrapping_add(1);
        self.inspected.clear();
        self.live_rects.clear();
        self.live_unrotated_sizes.clear();
        self.last_known_live_rects.clear();
        self.hidden_in_dom.clear();
        self.projected_revision = None;
    }

    pub(super) fn close(&mut self, window: &mut Window) -> bool {
        let had_pane = self.pane.is_some();
        if let Some(mut pane) = self.pane.take() {
            pane.clear_images(window);
            self.retire_pane(pane);
        }
        self.invalidate_document();
        self.resize_timer = None;
        had_pane
    }

    pub(super) fn live_layout(&self) -> Option<(Uuid, Uuid)> {
        self.pane
            .as_ref()
            .filter(|pane| pane.visible)
            .map(|pane| (pane.doc.key.page, pane.doc.key.size))
    }

    pub(super) fn can_preview(&self, drag: &Drag) -> bool {
        self.pane.as_ref().is_some_and(|pane| {
            pane.loaded
                && pane.visible
                && drag.item.is_none()
                && !drag.modifiers.alt
                && !drag.origins.is_empty()
                && drag.references.is_empty()
                && drag
                    .origins
                    .iter()
                    .all(|hit| pane.artboard == (hit.page, hit.size))
        })
    }

    pub(super) fn set_active(&self, active: bool) {
        if let Some(pane) = &self.pane {
            pane.worker.set_active(active && pane.visible);
        }
    }

    pub(super) fn shutdown(&mut self) {
        if let Some(pane) = self.pane.take() {
            self.retire_pane(pane);
        }
        for task in self.retiring.drain(..) {
            let _ = task.join();
        }
    }

    pub(super) fn hide(&mut self) {
        if let Some(pane) = &mut self.pane {
            if pane.visible {
                pane.visible = false;
                pane.worker.set_active(false);
            }
            pane.clear_pointer();
            pane.pick = None;
        }
    }

    pub(super) fn failed_layout(&self) -> Option<(Uuid, Uuid, Uuid)> {
        self.failed
    }

    pub(super) fn images(&self) -> [Option<canvas_tiles::BrowserImage>; 2] {
        let Some(pane) = self
            .pane
            .as_ref()
            .filter(|p| p.visible && (p.loaded || p.reloading))
        else {
            return [None, None];
        };
        let Some(visible) = pane.visible_world else {
            return [None, None];
        };
        let uncovered = pane.image.as_ref().is_none_or(|frame| {
            !frame.matches(pane.artboard, pane.artwork_world) || !frame.layout.covers(visible)
        });
        [
            if uncovered {
                Some(&pane.overview)
            } else {
                None
            },
            Some(&pane.image),
        ]
        .map(|frame| {
            let frame = frame?;
            frame
                .as_ref()
                .filter(|frame| frame.matches(pane.artboard, pane.artwork_world))
                .map(|frame| canvas_tiles::BrowserImage {
                    image: frame.image.clone(),
                    patches: frame.patches.clone(),
                    dimensions: frame.dimensions,
                    artwork: frame.layout.world,
                    crop: frame.crop_world,
                })
        })
    }
}

fn coherent_paint(
    expected_generation: i32,
    expected_view: Viewport,
    generation: i32,
    pixels: [usize; 2],
) -> bool {
    generation == expected_generation && pixels == expected_view.pixels()
}

fn cef_forwarded_click_count(inline_editing: bool, click_count: usize) -> usize {
    if inline_editing { click_count.max(1) } else { 1 }
}

impl AppView {
    fn cef_resize_deadline(&self) -> Option<Instant> {
        match self.detail_motion {
            Some(DetailMotion::Zoom(deadline) | DetailMotion::Pan(deadline)) => {
                Some(deadline + (RESIZE_QUIET - DetailMotion::QUIET))
            }
            _ => None,
        }
    }

    fn wait_for_cef_motion(
        &mut self,
        mut deadline: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cef_canvas.resize_timer.is_some() {
            return;
        }
        let token = Uuid::new_v4();
        self.cef_canvas.resize_timer = Some(token);
        cx.spawn_in(window, async move |entity, cx| {
            loop {
                Timer::after(deadline.saturating_duration_since(Instant::now())).await;
                let Ok(Some(next)) = entity.update_in(cx, |app, _, cx| {
                    if app.cef_canvas.resize_timer != Some(token) {
                        return None;
                    }
                    if let Some(next) = app.cef_resize_deadline()
                        && next > Instant::now()
                    {
                        return Some(next);
                    }
                    app.cef_canvas.resize_timer = None;
                    cx.notify();
                    None
                }) else {
                    break;
                };
                deadline = next;
            }
        })
        .detach();
    }

    pub(super) fn sync_cef_canvas(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Uuid, Uuid)> {
        let binary = canvas_worker::executable()?;
        // The released geometry preview moves the native selection immediately.
        // Keep CEF on the drag overlay until the backend confirms the edit.
        let project = if self.released_geometry_preview.is_some() {
            self.session.project()
        } else {
            self.canvas_project()
        };
        let preview_layout = self.width_preview.and_then(|(page_id, size_id, _)| {
            let page = project.page(page_id).ok()?;
            Some((page, page.size(size_id)?))
        });
        let Some((page, size)) = preview_layout.or_else(|| self.active_layout_in(project)) else {
            self.cef_canvas.close(window);
            return None;
        };
        if page.output != OutputType::Webpage {
            // Park the warm CEF worker instead of cold-killing Chromium so switching
            // back to a Webpage layout is instantaneous.
            self.cef_canvas.hide();
            return None;
        }
        let key = DocumentKey {
            project: project.id,
            page: page.id,
            size: size.id,
            revision: project.revision,
            preview: if self.display_project.is_some() && self.released_geometry_preview.is_none() {
                self.preview_generation
            } else {
                0
            },
        };
        let artboard = (page.id, size.id);
        let dark = page
            .appearance
            .map(|value| value == Appearance::Dark)
            .unwrap_or_else(|| {
                gpui_component::Theme::global(cx).mode == gpui_component::ThemeMode::Dark
            });
        let background = page.background.clone();
        let world = size.rect();
        let (left, top, right, bottom) = self.canvas_bounds.get();
        let aperture = Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        };
        let dpr = window.scale_factor();
        let zoom = self.camera[2];
        let visible = Layout::visible(world, aperture, self.camera);
        let target_layout =
            visible.map(|visible| Layout::target(world, visible, aperture, dpr, zoom));
        let blocked = self.preview_open();
        let new_scene = self
            .cef_canvas
            .requested
            .is_some_and(|previous| previous.project != key.project)
            || self
                .cef_canvas
                .pane
                .as_ref()
                .is_some_and(|pane| pane.doc.key.project != key.project);
        let compile = (new_scene
            || (self.cef_canvas.requested != Some(key) && self.cef_canvas.compile.is_none()))
        .then(|| project.clone());
        if !(self.cef_accepts_input() || self.cef_inline_editing())
            && let Some(pane) = &mut self.cef_canvas.pane
        {
            pane.clear_pointer();
            pane.pick = None;
        }
        if new_scene {
            self.cef_canvas.failed = None;
            self.cef_canvas.doc_generation = self.cef_canvas.doc_generation.wrapping_add(1);
            self.cef_canvas.inspected.clear();
            if let Some(pane) = self.cef_canvas.pane.as_mut() {
                pane.visible = false;
                pane.clear_pointer();
                pane.pick = None;
                pane.clear_images(window);
            }
        }
        if let Some(project) = compile {
            let mut compiler = std::mem::take(&mut self.cef_canvas.compiler);
            let task_id = Uuid::new_v4();
            self.cef_canvas.requested = Some(key);
            self.cef_canvas.compile = Some(task_id);
            self.cef_canvas.reply = None;
            let task = cx.background_executor().spawn(async move {
                let reply = project
                    .page(key.page)
                    .ok()
                    .map(|page| desegnos_core::page_file(page).to_lowercase())
                    .and_then(|path| {
                        compiler
                            .compile_layout(project, key.page, key.size)
                            .ok()
                            .map(|doc| DocumentReply { key, path, doc })
                    });
                (compiler, reply)
            });
            cx.spawn(async move |entity, cx| {
                let (compiler, reply) = task.await;
                let _ = entity.update(cx, |app, cx| {
                    if app.cef_canvas.compile == Some(task_id) {
                        app.cef_canvas.compile = None;
                        app.cef_canvas.compiler = compiler;
                        app.cef_canvas.reply = reply;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if blocked {
            self.cef_canvas.hide();
            return None;
        }
        let dragging = self.drag.is_some()
            || self.artwork_drag.is_some()
            || self.cache.contains_key("select-rotate-drag");
        let needs_draft = dragging
            || self.web_preview_css.is_some()
            || self.inline_text.is_some()
            || self
                .cef_canvas
                .pane
                .as_ref()
                .is_some_and(|pane| pane.overlay.is_some());
        let requested_overlay = needs_draft.then(|| self.web_overlay(artboard));
        let committing = self.pending.iter().any(|job| job.command == "edit_project")
            || self
                .native_queue
                .iter()
                .any(|(name, _, _)| *name == "edit_project");
        let zooming = self.drag.as_ref().is_some_and(|d| d.zoom)
            || matches!(self.detail_motion, Some(DetailMotion::Zoom(at))
                if at + (RESIZE_QUIET - DetailMotion::QUIET) > Instant::now());
        let deadline = self.cef_resize_deadline().filter(|at| *at > Instant::now());
        if let Some(deadline) = deadline
            && self.cef_canvas.pane.as_ref().is_some_and(|p| {
                target_layout.is_some_and(|layout| {
                    p.active_view.warmup
                        || !p.active_view.matches(artboard, world)
                        || !layout.same_viewport(p.active_view.layout)
                })
            })
        {
            self.wait_for_cef_motion(deadline, window, cx);
        }
        let state = &mut self.cef_canvas;
        let reply = state.reply.take().filter(|doc| doc.key == key);
        if let Some(pane) = state.pane.as_mut() {
            if let Some(reply) = reply {
                if reply.key.layout() != pane.doc.key.layout() || reply.path != pane.doc.path {
                    let layout = target_layout
                        .filter(|layout| layout.full)
                        .unwrap_or_else(|| Layout::overview(world, dpr, zoom));
                    state.doc_generation = state.doc_generation.wrapping_add(1);
                    pane.reload_warm(
                        reply,
                        state.doc_generation,
                        artboard,
                        world,
                        visible,
                        layout,
                        dark,
                        background.clone(),
                        window,
                    );
                    state.inspected.clear();
                    return None;
                } else if pane.loaded {
                    let patched = pane.patch(reply, &background);
                    if patched || pane.doc_generation != state.doc_generation {
                        if patched {
                            state.doc_generation = state.doc_generation.wrapping_add(1);
                        }
                        pane.doc_generation = state.doc_generation;
                        state.inspected.clear();
                    }
                } else {
                    state.reply = Some(reply);
                }
            }
            if pane.doc.key.layout() != key.layout() {
                pane.visible = false;
                pane.clear_pointer();
                pane.pick = None;
                return None;
            }
            pane.artboard = artboard;
            pane.artwork_world = world;
            pane.visible_world = visible;
            // Moving the artboard moves its whole set of textures without
            // asking Chromium to produce another frame.
            for frame in [&mut pane.image, &mut pane.overview].into_iter().flatten() {
                if frame.matches(artboard, world) {
                    frame.relocate(world);
                }
            }
            for view in [Some(&mut pane.active_view), pane.pending_view.as_mut()]
                .into_iter()
                .flatten()
            {
                if view.matches(artboard, world) {
                    view.layout.world = world;
                }
            }
            let artwork = pane
                .image
                .as_ref()
                .filter(|frame| frame.matches(artboard, world));
            let warm = artwork.is_some_and(|frame| frame.layout.full)
                || pane
                    .overview
                    .as_ref()
                    .is_some_and(|frame| frame.matches(artboard, world));
            if let Some(mut layout) = target_layout
                && pane.loaded
                && pane.image.is_some()
            {
                let warmup = !layout.full && !warm;
                if warmup {
                    layout = Layout::overview(world, dpr, zoom);
                }
                let escaped = artwork.is_some_and(|frame| {
                    !frame.layout.full
                        && visible.is_some_and(|visible| !frame.layout.covers(visible))
                });
                let settled = !zooming && deadline.is_none();
                let needs_layout = !pane.active_view.matches(artboard, world)
                    || !pane.active_view.layout.same_viewport(layout)
                    || pane.active_view.warmup != warmup;
                if needs_layout
                    && pane.pending_view.is_none()
                    && (artwork.is_none() || settled || (escaped && !zooming))
                {
                    let generation = pane.active_view.generation.checked_add(1).unwrap_or(1);
                    pane.worker
                        .place(layout.viewport, layout.placement(), generation);
                    pane.pending_view = Some(ViewportPlacement {
                        generation,
                        layout,
                        artboard,
                        warmup,
                    });
                    if std::env::var_os("DESEGNOS_FRAME_TIMING").is_some() {
                        eprintln!(
                            "desegnos-cef-view {}",
                            serde_json::json!({
                                "zoom": zoom, "scale": layout.scale, "dpr": layout.viewport.dpr,
                                "full": layout.full, "pixels": layout.viewport.pixels(),
                                "crop": layout.crop_world(),
                            })
                        );
                    }
                }
            }
            if pane.dark != dark {
                pane.worker.send(json!({"cmd":"appearance","dark":dark}));
                pane.dark = dark;
            }
            if let Some(overlay) = requested_overlay {
                let awaiting_patch = state.compile.is_some() && pane.doc.key != key;
                // The native edit and the document compilation finish separately.
                // Releasing the mouse must not clear the overlay between them.
                let hold = !dragging
                    && overlay.draft.is_empty()
                    && (committing || awaiting_patch)
                    && pane.overlay.as_ref().is_some_and(|overlay| !overlay.draft.is_empty());
                if !hold {
                    let active = !overlay.draft.is_empty() || overlay.preview_css.is_some();
                    let next = active.then_some(overlay);
                    if next != pane.overlay {
                        let payload = next.as_ref().map_or_else(
                            || json!({"draft":[],"preview_css":null}),
                            |overlay| json!(overlay),
                        );
                        pane.worker.script(format!("window.overlayCanvas({payload})"));
                        pane.overlay = next;
                    }
                }
            }
            if !pane.visible {
                pane.worker.set_active(window.is_window_active());
            }
            pane.visible = true;
            return ((pane.loaded || pane.reloading) && artwork.is_some()).then_some(artboard);
        }
        if state.failed == Some(key.layout()) {
            return None;
        }
        let reply = reply?;
        // Always capture a full frame before switching to a slice, including
        // when opening into a restored high zoom.
        let layout = target_layout
            .filter(|layout| layout.full)
            .unwrap_or_else(|| Layout::overview(world, dpr, zoom));
        let session = Uuid::new_v4();
        let nonce = Uuid::new_v4().to_string();
        let active = window.is_window_active();
        let (worker, inbox) = match Worker::start(binary, layout.viewport, dark, active) {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("Could not start CEF canvas: {err}");
                state.failed = Some(key.layout());
                return None;
            }
        };
        worker.files(assets(&reply, &nonce, layout.placement(), &background));
        worker.send(json!({"cmd":"load","url":format!("{}{HOST}",CanvasDocument::ORIGIN)}));
        state.doc_generation = state.doc_generation.wrapping_add(1);
        state.inspected.clear();
        state.pane = Some(Pane {
            session,
            nonce,
            doc_generation: state.doc_generation,
            worker,
            doc: reply,
            active_view: ViewportPlacement {
                generation: 0,
                layout,
                artboard,
                warmup: false,
            },
            pending_view: None,
            artboard,
            artwork_world: world,
            visible_world: visible,
            image: None,
            overview: None,
            loaded: false,
            reloading: true,
            visible: true,
            dark,
            hover_inside: false,
            pressed: 0,
            overlay: None,
            background,
            pick: None,
        });
        cx.spawn_in(window, async move |entity, cx| {
            while let Some((events, image)) = inbox.next().await {
                if !entity
                    .update_in(cx, |app, window, cx| {
                        app.receive_cef(session, events, image, window, cx)
                    })
                    .unwrap_or(false)
                {
                    break;
                }
                super::preview_cef::yield_to_event_loop().await;
            }
            let _ = entity.update_in(cx, |app, window, cx| {
                if app
                    .cef_canvas
                    .pane
                    .as_ref()
                    .is_some_and(|p| p.session == session)
                {
                    if let Some(mut pane) = app.cef_canvas.pane.take() {
                        app.cef_canvas.failed = Some(pane.doc.key.layout());
                        pane.clear_images(window);
                        app.cef_canvas.retire_pane(pane);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        None
    }

    pub(super) fn sync_cef_code_highlights(
        &mut self,
        artwork: Option<(Uuid, Uuid)>,
        window: &Window,
    ) {
        let pane = artwork
            .filter(|_| self.width_preview.is_none() && self.wants_code_dom(window))
            .and_then(|artboard| self.cef_canvas.pane.as_ref().filter(|p| {
                p.loaded && p.visible && p.artboard == artboard
            }));
        let Some(pane) = pane else {
            if self.code.dom_scope.is_some() {
                self.code.clear_dom();
            }
            return;
        };
        let scope = DomScope {
            session: pane.session,
            artboard: pane.artboard,
            revision: pane.doc.key.revision,
        };
        if self.code.dom_scope == Some(scope) {
            return;
        }
        let selectors = self.code_selectors(scope.artboard);
        self.code.clear_dom();
        self.code.dom_scope = Some(scope);
        if !selectors.is_empty() {
            // The values are JSON string literals, never executable page code.
            pane.worker.script(format!("window.highlightSelector({},{})", self.code.request, json!(selectors)));
        }
    }

    pub(super) fn sync_cef_inspected_styles(&mut self, artwork: Option<(Uuid, Uuid)>) {
        let pane = artwork
            .filter(|_| self.width_preview.is_none() && self.cef_canvas.compile.is_none())
            .and_then(|artboard| {
                self.cef_canvas.pane.as_ref().filter(|p| {
                    p.loaded
                        && !p.reloading
                        && p.visible
                        && p.artboard == artboard
                        && p.doc_generation == self.cef_canvas.doc_generation
                        && self.cef_canvas.requested == Some(p.doc.key)
                })
            });
        let Some(pane) = pane else {
            if self.cef_canvas.inspected.has_state() {
                self.cef_canvas.inspected.clear();
            }
            return;
        };
        let mut ids: Vec<Uuid> = self
            .selection()
            .into_iter()
            .filter(|hit| (hit.page, hit.size) == pane.artboard)
            .map(|hit| hit.element.id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            if self.cef_canvas.inspected.has_state() {
                self.cef_canvas.inspected.clear();
            }
            return;
        }
        let scope = InspectedScope {
            session: pane.session,
            doc_generation: pane.doc_generation,
            artboard: pane.artboard,
            revision: pane.doc.key.revision,
            ids: ids.clone(),
        };
        let Some(req) = self.cef_canvas.inspected.begin(scope) else {
            return;
        };
        let id_strings: Vec<String> = ids.iter().map(Uuid::to_string).collect();
        pane.worker.script(format!(
            "window.inspectStyle({},{})",
            req,
            json!(id_strings)
        ));
    }

    fn receive_cef(
        &mut self,
        session: Uuid,
        events: VecDeque<Event>,
        paint: Option<Paint>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let interactive = self.cef_accepts_input() || self.cef_inline_editing();
        let Some(pane) = self
            .cef_canvas
            .pane
            .as_mut()
            .filter(|p| p.session == session)
        else {
            return false;
        };
        let mut changed = false;
        let mut finished_reload = false;
        let mut hit = None;
        let mut inline_commit: Option<(Uuid, String)> = None;
        for event in events {
            match event {
                Event::Ready => {}
                Event::Error(message) => eprintln!("CEF canvas: {message}"),
                Event::Ipc(message) => {
                    if message == pane.nonce {
                        if pane.reloading {
                            finished_reload = true;
                        }
                        pane.loaded = true;
                        pane.reloading = false;
                        if self.canvas_paused {
                            pane.worker.script("window.pauseCanvas(true)".into());
                        }
                        if finished_reload || (pane.image.is_none() && paint.is_none()) {
                            pane.worker.send(json!({"cmd": "invalidate"}));
                        }
                        changed = true;
                    } else if message.strip_suffix(":reload") == Some(pane.nonce.as_str()) {
                        pane.loaded = false;
                        pane.reloading = true;
                        pane.pick = None;
                        pane.clear_pointer();
                        self.cef_canvas.inspected.clear();
                        self.cef_canvas.live_rects.remove(&pane.artboard);
                        self.cef_canvas.hidden_in_dom.remove(&pane.artboard);
                        changed = true;
                    } else if self.code.dom_scope.is_some_and(|scope| scope.session == session
                        && scope.artboard == pane.artboard && scope.revision == pane.doc.key.revision)
                        && message.len() <= 65_536
                        && let Ok(reply) = serde_json::from_str::<HighlightReply>(&message)
                        && reply.highlight == self.code.request
                        && reply.token == pane.nonce
                        && reply.rects.len() <= 256
                    {
                        let remaining = 8192usize.saturating_sub(self.code.dom_rects.len());
                        self.code.dom_rects.extend(reply.rects.into_iter()
                            .filter(|[x, y, w, h]| {
                                [*x, *y, *w, *h].iter().all(|n| n.is_finite())
                                    && *x >= 0. && *y >= 0. && *w > 0. && *h > 0.
                                    && x + w <= pane.artwork_world.width + 1.
                                    && y + h <= pane.artwork_world.height + 1.
                            })
                            .take(remaining)
                            .map(|[x, y, width, height]| Rect { x, y, width, height }));
                        changed = true;
                    } else if message.len() <= 65_536
                        && let Ok(reply) = serde_json::from_str::<InspectReply>(&message)
                        && self.cef_canvas.inspected.accept(
                            session,
                            &pane.nonce,
                            pane.doc_generation,
                            pane.loaded && !pane.reloading,
                            self.cef_canvas.doc_generation,
                            reply,
                        )
                    {
                        changed = true;
                    } else if message.len() <= 65_536
                        && let Ok(reply) = serde_json::from_str::<HitReply>(&message)
                        && reply.token == pane.nonce
                    {
                        if !reply.bounds.is_empty()
                            && self.drag.is_none()
                            && self.released_selection.is_none()
                            && pane.doc.key.revision == self.session.project().revision
                            && apply_live_bounds(
                                &mut self.cef_canvas.live_rects,
                                &mut self.cef_canvas.last_known_live_rects,
                                &mut self.cef_canvas.hidden_in_dom,
                                &mut self.hits,
                                pane.artboard,
                                pane.artwork_world,
                                reply.bounds,
                                Vec::new(),
                            )
                        {
                            changed = true;
                        }
                        let waiting = pane.pick.as_ref().filter(|pick| pick.request == reply.request);
                        if std::env::var_os("DESEGNOS_FRAME_TIMING").is_some() {
                            eprintln!(
                                "desegnos-cef-pick-reply {} {} {} {} {}",
                                reply.request,
                                reply.ids.len(),
                                waiting.is_some(),
                                waiting.map_or(0, |pick| pick.sent.elapsed().as_millis()),
                                waiting.is_some_and(|pick| pick.release.is_some()),
                            );
                        }
                        if waiting.is_some() {
                            hit = Some((reply.ids, reply.passive));
                        }
                    } else if message.len() <= 262_144
                        && let Ok(reply) = serde_json::from_str::<InlineCopyReply>(&message)
                        && reply.token == pane.nonce
                    {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            reply.inline_copy.text,
                        ));
                    } else if message.len() <= 262_144
                        && let Ok(reply) = serde_json::from_str::<InlineTextReply>(&message)
                        && reply.token == pane.nonce
                    {
                        if let Ok(id) = Uuid::parse_str(&reply.inline_text.id) {
                            if reply.inline_text.commit {
                                inline_commit = Some((id, reply.inline_text.text));
                            } else if self.inline_text.is_some_and(|(_, cur, _)| cur == id) {
                                self.inline_text = None;
                                changed = true;
                            }
                        }
                    } else if message.len() <= 262_144
                        && pane.loaded
                        && !pane.reloading
                        && self.drag.is_none()
                        && self.released_selection.is_none()
                        && pane.doc.key.revision == self.session.project().revision
                        && let Ok(reply) = serde_json::from_str::<BoundsReply>(&message)
                        && reply.token == pane.nonce
                        && reply.rev.is_none_or(|rev| rev == self.session.project().revision)
                    {
                        self.cef_canvas.projected_revision = None;
                        let mut sizes_changed = false;
                        if !reply.sizes.is_empty() {
                            let entry = self
                                .cef_canvas
                                .live_unrotated_sizes
                                .entry(pane.artboard)
                                .or_default();
                            let mut next_sizes = BTreeMap::new();
                            for (raw_id, [w, h]) in reply.sizes {
                                if let Ok(id) = Uuid::parse_str(&raw_id)
                                    && w.is_finite()
                                    && h.is_finite()
                                    && w > 0.
                                    && h > 0.
                                {
                                    next_sizes.insert(id, (w, h));
                                }
                            }
                            if *entry != next_sizes {
                                *entry = next_sizes;
                                sizes_changed = true;
                            }
                        }
                        if apply_live_bounds(
                            &mut self.cef_canvas.live_rects,
                            &mut self.cef_canvas.last_known_live_rects,
                            &mut self.cef_canvas.hidden_in_dom,
                            &mut self.hits,
                            pane.artboard,
                            pane.artwork_world,
                            reply.bounds,
                            reply.hidden,
                        ) || sizes_changed {
                            changed = true;
                        }
                    }
                }
            }
        }
        if let Some(paint) = paint {
            let view = pane.pending_view.unwrap_or(pane.active_view);
            if !pane.reloading
                && !finished_reload
                && coherent_paint(
                    view.generation,
                    view.layout.viewport,
                    paint.generation,
                    paint.dimensions,
                )
            {
                let reflow = pane.pending_view.take().is_some();
                pane.active_view = view;
                match paint.content {
                    canvas_worker::PaintContent::Full(image) => {
                        let frame = DisplayFrame {
                            image,
                            patches: Vec::new(),
                            dimensions: paint.dimensions,
                            layout: view.layout,
                            crop_world: view.layout.crop_world(),
                            artboard: view.artboard,
                        };
                        let retired = store_display_frame(
                            &mut pane.image,
                            &mut pane.overview,
                            frame,
                            view.warmup,
                        );
                        for old in retired.into_iter().flatten() {
                            window.on_next_frame(move |window, _| {
                                old.drop_images(window);
                            });
                        }
                    }
                    canvas_worker::PaintContent::Patches(patches) => {
                        if let Some(target) = pane
                            .image
                            .as_mut()
                            .filter(|f| {
                                f.dimensions == paint.dimensions
                                    && f.matches(view.artboard, view.layout.world)
                            })
                            .or_else(|| {
                                pane.overview.as_mut().filter(|f| {
                                    f.dimensions == paint.dimensions
                                        && f.matches(view.artboard, view.layout.world)
                                })
                            })
                        {
                            target.apply_patches(patches, window);
                        } else {
                            window.on_next_frame(move |window, _| {
                                for patch in patches {
                                    let _ = window.drop_image(patch.image);
                                }
                            });
                        }
                    }
                }
                let cursor = window.mouse_position();
                let (left, top, right, bottom) = self.canvas_bounds.get();
                if reflow
                    && interactive
                    && self.drag.is_none()
                    && (left..right).contains(&f64::from(cursor.x))
                    && (top..bottom).contains(&f64::from(cursor.y))
                {
                    pane.pointer(
                        self.camera,
                        window.mouse_position(),
                        window.modifiers(),
                        None,
                    );
                }
                changed |= pane.loaded && pane.visible;
            }
        }
        if let Some((ids, passive)) = hit {
            self.finish_cef_pick(Some((ids, passive)), window, cx);
        }
        if let Some((id, text)) = inline_commit
            && let Some(target) = self.inline_text.filter(|(_, cur, _)| *cur == id)
        {
            self.inline_text = None;
            self.refresh();
            self.commit_property(target, "/text", &Value::Null, &text, cx);
            changed = true;
        }
        if changed {
            cx.notify();
        }
        true
    }

    pub(super) fn toggle_canvas_pause(&mut self, cx: &mut Context<Self>) {
        self.canvas_paused = !self.canvas_paused;
        if let Some(pane) = &mut self.cef_canvas.pane {
            if self.canvas_paused {
                pane.pick = None;
                pane.clear_pointer();
            }
            if pane.loaded {
                pane.worker
                    .script(format!("window.pauseCanvas({})", self.canvas_paused));
            }
        }
        cx.notify();
    }

    fn cef_accepts_input(&self) -> bool {
        !self.canvas_paused
            && self.tool == "select"
            && self.width_preview.is_none()
            && !self.hold_pan
            && !self.hold_zoom
            && self.inline_text.is_none()
            && self.text_draft.is_none()
            && self.layer_field.is_none()
            && self.eyedropper.is_none()
            && self.request_draft.is_none()
            && self.open_element_request.is_none()
            && !self.palette_open
            && self.modal.is_none()
            && self.panel.is_none()
            && self.cef_canvas.pane.as_ref().is_some_and(|pane| {
                let project = self.canvas_project();
                self.active_layout_in(project).is_some_and(|(page, size)| {
                    pane.doc.key.layout() == (project.id, page.id, size.id)
                })
            })
    }

    pub(super) fn cef_mouse_move(
        &mut self,
        e: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let interactive = (self.cef_accepts_input() || self.cef_inline_editing())
            && !(self.drag.is_none() && self.pointer_over_floating_toolbar(e.position));
        if let Some(pane) = &mut self.cef_canvas.pane {
            if interactive {
                pane.pointer(self.camera, e.position, e.modifiers, None);
                if let Some(pick) = &mut pane.pick {
                    pick.movement(e);
                    if pick.needs_fallback(Instant::now()) {
                        self.finish_cef_pick(None, window, cx);
                        return true;
                    }
                }
            } else {
                pane.clear_pointer();
            }
        }
        false
    }

    /// Release the webpage pointer immediately. Keep an unresolved editor
    /// gesture intact until its DOM hit arrives, even if the mouse is now up.
    pub(super) fn cef_mouse_up(
        &mut self,
        e: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !(self.cef_accepts_input() || self.cef_inline_editing()) {
            if let Some(pane) = &mut self.cef_canvas.pane {
                pane.pick = None;
                pane.clear_pointer();
            }
            return false;
        }
        let inline_editing = self.cef_inline_editing();
        let Some(pane) = &mut self.cef_canvas.pane else {
            return false;
        };
        pane.pointer(
            self.camera,
            e.position,
            e.modifiers,
            Some((
                e.button,
                true,
                cef_forwarded_click_count(inline_editing, e.click_count),
            )),
        );
        if e.button != MouseButton::Left {
            return false;
        }
        if let Some(pick) = &mut pane.pick {
            if pick.release.is_some() || pick.defer_release(e) {
                return true;
            }
        }
        self.finish_cef_pick(None, window, cx);
        false
    }
    pub(super) fn cef_mouse_down(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.cef_accepts_input() || e.button != MouseButton::Left {
            return false;
        }
        self.finish_cef_pick(None, window, cx);
        let world = transform::camera_world(self.camera, e.position);
        let fast_drag_fallback = self.active_layout_in(self.canvas_project())
            .is_some_and(|(page, size)| {
                size.code.as_ref().is_none_or(|code| code.html.trim().is_empty())
                    && self.hits.iter().any(|hit| {
                        hit.page == page.id && hit.size == size.id && hit.editable && hit.contains_world(world)
                    })
            });
        let Some(pane) = self
            .cef_canvas
            .pane
            .as_mut()
            .filter(|p| p.loaded && p.visible)
        else {
            return false;
        };
        // DOM hits use page coordinates even for the overview visible beyond
        // a pending crop. Pointer delivery itself stays clipped to the crop.
        let Some([x, y]) = pane.input_layout()
            .and_then(|layout| layout.document_point(self.camera, e.position))
        else {
            return false;
        };
        pane.worker.send(json!({"cmd":"focus","focused":true}));
        pane.pointer(
            self.camera,
            e.position,
            e.modifiers,
            Some((e.button, false, cef_forwarded_click_count(false, e.click_count))),
        );
        self.cef_canvas.request += 1;
        let request = self.cef_canvas.request;
        pane.pick = Some(Pick {
            request,
            event: e.clone(),
            sent: Instant::now(),
            fast_drag_fallback,
            motion: None,
            release: None,
        });
        let selected = self.selected
            .filter(|(page, _, size)| (*page, *size) == pane.artboard)
            .filter(|_| !e.modifiers.shift && !e.modifiers.control && !e.modifiers.platform)
            .map(|(_, id, _)| id);
        pane.worker
            .script(format!("window.pickCanvas({request},{x},{y},{})", json!(selected)));
        cx.spawn_in(window, async move |app, cx| {
            for delay in [DRAG_PICK_WAIT, CLICK_PICK_WAIT - DRAG_PICK_WAIT] {
                Timer::after(delay).await;
                let pending = app.update_in(cx, |view, window, cx| {
                    let Some(pick) = view.cef_canvas.pane.as_ref()
                        .and_then(|pane| pane.pick.as_ref())
                        .filter(|pick| pick.request == request)
                    else {
                        return false;
                    };
                    if pick.needs_fallback(Instant::now()) {
                        view.finish_cef_pick(None, window, cx);
                        false
                    } else {
                        true
                    }
                });
                if !matches!(pending, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        true
    }
    fn finish_cef_pick(
        &mut self,
        picked: Option<(Vec<String>, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let interactive = self.cef_accepts_input() || self.cef_inline_editing();
        let Some(pane) = &mut self.cef_canvas.pane else {
            return;
        };
        let Some(pick) = pane.pick.take() else { return };
        if !interactive {
            pane.clear_pointer();
            return;
        }
        let (page, size) = pane.artboard;
        let browser_hit_passive = picked.as_ref().is_some_and(|(_, passive)| *passive);
        let hit = picked.map(|(ids, _)| {
            ids.iter()
                .filter_map(|raw| Uuid::parse_str(raw.strip_prefix("d-").unwrap_or(raw)).ok())
                .find(|id| {
                    self.hits.iter().any(|h| {
                        h.page == page && h.size == size && h.element.id == *id && h.editable
                    })
                })
                .map(|id| (page, id, size))
        });
        if let Some(Some((_, id, _))) = hit
            && std::env::var_os("DESEGNOS_FRAME_TIMING").is_some()
        {
            eprintln!("desegnos-cef-pick {id}");
        }
        self.down_at(&pick.event, hit, browser_hit_passive, window, cx);
        if let Some(release) = pick.release {
            self.finish_canvas_mouse_up(&release, window, cx);
        } else if let Some(motion) = pick.motion {
            self.canvas_movement(&motion, window, cx);
        }
    }

    pub(super) fn cef_inline_editing(&self) -> bool {
        let Some((page, _, size)) = self.inline_text else {
            return false;
        };
        self.cef_canvas.pane.as_ref().is_some_and(|pane| {
            pane.loaded
                && pane.visible
                && pane.artboard == (page, size)
        })
    }

    pub(super) fn start_cef_inline_edit(&mut self, id: Uuid) -> bool {
        let Some(pane) = self.cef_canvas.pane.as_ref().filter(|p| p.loaded && p.visible) else {
            return false;
        };
        pane.worker.send(json!({"cmd":"focus","focused":true}));
        pane.worker.script(format!("window.startInlineEdit({})", json!(id.to_string())));
        true
    }

    pub(super) fn commit_cef_inline_edit(&self) {
        if let Some(pane) = self.cef_canvas.pane.as_ref().filter(|p| p.loaded && p.visible) {
            pane.worker.script("window.commitInlineEdit()".to_owned());
        }
    }

    pub(super) fn cef_inline_copy(&self, cut: bool) {
        if let Some(pane) = self.cef_canvas.pane.as_ref().filter(|p| p.loaded && p.visible) {
            pane.worker.script(format!("window.copyInlineSelection({cut})"));
        }
    }

    pub(super) fn cef_inline_paste(&self, text: &str) {
        if let Some(pane) = self.cef_canvas.pane.as_ref().filter(|p| p.loaded && p.visible) {
            pane.worker.script(format!("window.pasteInlineText({})", json!(text)));
        }
    }

    pub(super) fn cef_inline_mouse_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.inline_text else {
            return false;
        };
        if !self.cef_inline_editing() || e.button != MouseButton::Left {
            return false;
        }
        let world = transform::camera_world(self.camera, e.position);
        let inside = self
            .hit_for_target(target)
            .is_some_and(|hit| {
                let r = self.effective_hit_rect(hit);
                world.0 >= r.x && world.0 <= r.x + r.width && world.1 >= r.y && world.1 <= r.y + r.height
            });
        if !inside {
            self.commit_inline_text(cx);
            return false;
        }
        if let Some(pane) = self.cef_canvas.pane.as_mut().filter(|p| p.loaded && p.visible) {
            pane.worker.send(json!({"cmd":"focus","focused":true}));
            pane.pointer(
                self.camera,
                e.position,
                e.modifiers,
                Some((e.button, false, e.click_count)),
            );
            return true;
        }
        false
    }

    pub(super) fn cef_key(&self, key: &Keystroke, up: bool, window: &Window) {
        let inline = self.cef_inline_editing();
        if !self.focus.is_focused(window)
            || (!inline
                && (!self.cef_accepts_input()
                    || key.modifiers.control
                    || key.modifiers.platform))
        {
            return;
        }
        let Some(pane) = self
            .cef_canvas
            .pane
            .as_ref()
            .filter(|p| p.loaded && p.visible && (inline || p.hover_inside))
        else {
            return;
        };
        let code = match key.key.as_str() {
            "backspace" => 8,
            "tab" => 9,
            "enter" | "return" => 13,
            "escape" => 27,
            "space" => 32,
            "pageup" => 33,
            "pagedown" => 34,
            "end" => 35,
            "home" => 36,
            "left" => 37,
            "up" => 38,
            "right" => 39,
            "down" => 40,
            "delete" => 46,
            text if text.len() == 1 => match text.as_bytes()[0] {
                b'0'..=b'9' => i32::from(text.as_bytes()[0]),
                b'a'..=b'z' | b'A'..=b'Z' => i32::from(text.as_bytes()[0].to_ascii_uppercase()),
                b')' => 0x30,
                b'!' => 0x31,
                b'@' => 0x32,
                b'#' => 0x33,
                b'$' => 0x34,
                b'%' => 0x35,
                b'^' => 0x36,
                b'&' => 0x37,
                b'*' => 0x38,
                b'(' => 0x39,
                b';' | b':' => 0xBA,
                b'=' | b'+' => 0xBB,
                b',' | b'<' => 0xBC,
                b'-' | b'_' => 0xBD,
                b'.' | b'>' => 0xBE,
                b'/' | b'?' => 0xBF,
                b'`' | b'~' => 0xC0,
                b'[' | b'{' => 0xDB,
                b'\\' | b'|' => 0xDC,
                b']' | b'}' => 0xDD,
                b'\'' | b'"' => 0xDE,
                _ => 0,
            },
            _ => return,
        };
        let modifiers = cef_modifiers(key.modifiers);
        pane.worker.send(json!({"cmd":"key","kind":if up {"up"} else {"down"},"code":code,"modifiers":modifiers}));
        if !up {
            if let Some(text) = &key.key_char {
                for character in text.encode_utf16() {
                    pane.worker
                        .send(json!({"cmd":"key","kind":"char","code":character,
                        "character":character,"modifiers":modifiers}));
                }
            } else if code == 32 || code == 13 {
                pane.worker
                    .send(json!({"cmd":"key","kind":"char","code":code,
                    "character":code,"modifiers":modifiers}));
            }
        }
    }

    pub(super) fn cef_wheel(&self, e: &ScrollWheelEvent) {
        if e.modifiers.control || !self.cef_accepts_input() {
            return;
        }
        let Some(pane) = self
            .cef_canvas
            .pane
            .as_ref()
            .filter(|p| p.loaded && p.visible)
        else {
            return;
        };
        if let Some([x, y]) = pane
            .input_layout()
            .and_then(|layout| layout.local(self.camera, e.position))
        {
            let delta = e.delta.pixel_delta(px(20.));
            pane.worker.send(
                json!({"cmd":"wheel","x":x,"y":y,"modifiers":cef_modifiers(e.modifiers),
                "dx":f32::from(delta.x).round() as i32,"dy":f32::from(delta.y).round() as i32}),
            );
        }
    }
}

#[cfg(test)]
mod viewport_tests {
    use super::{
        Artboard, CLICK_PICK_WAIT, CefCanvas, DRAG_PICK_WAIT, DisplayFrame, DocumentKey,
        DocumentReply, InspectReply, InspectedScope, InspectedStyle, Layout, MAX_OSR_PIXELS, Pane,
        Pick, Rect, Viewport, ViewportPlacement, coherent_paint, next_view_generation,
        store_display_frame, warm_load_command,
    };
    use super::super::canvas_worker::Worker;
    use desegnos_core::CanvasDocument;
    use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, RenderImage, point, px};
    use std::{sync::Arc, time::{Duration, Instant}};
    use uuid::Uuid;

    const ARTBOARD: Rect = Rect {
        x: 0.,
        y: 0.,
        width: 1440.,
        height: 3200.,
    };
    const APERTURE: Rect = Rect {
        x: 58.,
        y: 48.,
        width: 1150.,
        height: 770.,
    };

    #[test]
    fn stationary_pick_survives_fast_release_and_the_drag_deadline() {
        let start = point(px(12.), px(46.));
        let sent = Instant::now();
        let mut pick = Pick {
            request: 1,
            event: MouseDownEvent { button: MouseButton::Left, position: start, ..Default::default() },
            sent,
            fast_drag_fallback: true,
            motion: None,
            release: None,
        };
        let release = MouseUpEvent { button: MouseButton::Left, position: start, ..Default::default() };
        assert!(pick.defer_release(&release));
        pick.movement(&MouseMoveEvent {
            pressed_button: None, position: point(px(85.), px(46.)), ..Default::default()
        });
        assert!(!pick.needs_fallback(sent + DRAG_PICK_WAIT));
        assert!(pick.needs_fallback(sent + CLICK_PICK_WAIT));
        assert_eq!(pick.release.unwrap().position, start);
    }

    #[test]
    fn known_model_hit_falls_back_at_drag_deadline_without_delaying_release() {
        let start = point(px(12.), px(46.));
        let sent = Instant::now();
        let mut pick = Pick {
            request: 1,
            event: MouseDownEvent { button: MouseButton::Left, position: start, ..Default::default() },
            sent,
            fast_drag_fallback: true,
            motion: None,
            release: None,
        };
        pick.movement(&MouseMoveEvent {
            pressed_button: Some(MouseButton::Left), position: point(px(15.), px(46.)), ..Default::default()
        });
        assert!(!pick.needs_fallback(sent));
        assert!(pick.needs_fallback(sent + DRAG_PICK_WAIT));
        assert!(!pick.defer_release(&MouseUpEvent {
            button: MouseButton::Left, position: start, ..Default::default()
        }));
    }

    #[test]
    fn unresolved_dom_drag_keeps_motion_and_release_until_the_dom_deadline() {
        let start = point(px(12.), px(46.));
        let destination = point(px(85.), px(52.));
        let sent = Instant::now();
        let mut pick = Pick {
            request: 1,
            event: MouseDownEvent { button: MouseButton::Left, position: start, ..Default::default() },
            sent,
            fast_drag_fallback: false,
            motion: None,
            release: None,
        };
        pick.movement(&MouseMoveEvent {
            pressed_button: Some(MouseButton::Left), position: destination, ..Default::default()
        });
        assert!(!pick.needs_fallback(sent + DRAG_PICK_WAIT));
        assert_eq!(pick.motion.as_ref().unwrap().position, destination);
        assert!(pick.defer_release(&MouseUpEvent {
            button: MouseButton::Left, position: destination, ..Default::default()
        }));
        assert!(!pick.needs_fallback(sent + CLICK_PICK_WAIT - Duration::from_millis(1)));
        assert!(pick.needs_fallback(sent + CLICK_PICK_WAIT));
        assert_eq!(pick.release.unwrap().position, destination);
    }

    #[test]
    fn tall_page_switches_to_a_native_density_crop_with_overscan() {
        let visible = Layout::visible(ARTBOARD, APERTURE, [58., 48., 0.35]).unwrap();
        let full = Layout::target(ARTBOARD, visible, APERTURE, 1.5, 0.35);
        assert!(full.full);
        assert_eq!(full.placement(), [0., 0., 1440., 3200., 0.35]);
        for zoom in [2., 4.] {
            for dpr in [1., 1.25, 1.5, 2.] {
                let camera = [-1250., -1470., zoom];
                let visible = Layout::visible(ARTBOARD, APERTURE, camera).unwrap();
                let crop = Layout::target(ARTBOARD, visible, APERTURE, dpr, zoom);
                assert!(!crop.full);
                assert_eq!(crop.scale, zoom);
                assert!(crop.within(MAX_OSR_PIXELS));
                assert!(crop.covers(visible));
                assert!(crop.crop_world().y < visible.y);
                let [x, y] = crop
                    .viewport_point(camera, point(px(330.25), px(411.5)))
                    .unwrap();
                let [dx, dy, _, _, scale] = crop.placement();
                assert!(((x - dx) / scale - (330.25 - camera[0]) / zoom).abs() < 1e-8);
                assert!(((y - dy) / scale - (411.5 - camera[1]) / zoom).abs() < 1e-8);
                assert!(crop.local(camera, point(px(330.25), px(411.5))).is_some());
                let [w, h] = crop.viewport.pixels();
                let world = crop.crop_world();
                assert!((world.width * zoom * f64::from(dpr) - w as f64).abs() < 1e-8);
                assert!((world.height * zoom * f64::from(dpr) - h as f64).abs() < 1e-8);
            }
        }
    }

    #[test]
    fn fast_pan_can_escape_the_crop_without_escaping_the_full_overview() {
        let first = Layout::visible(ARTBOARD, APERTURE, [-400., -600., 4.]).unwrap();
        let next = Layout::visible(ARTBOARD, APERTURE, [-400., -3900., 4.]).unwrap();
        let crop = Layout::target(ARTBOARD, first, APERTURE, 1.5, 4.);
        assert!(!crop.covers(next));
        assert!(Layout::overview(ARTBOARD, 1.5, 4.).covers(next));
        assert!(Layout::target(ARTBOARD, next, APERTURE, 1.5, 4.).covers(next));
    }

    #[test]
    fn a_viewport_larger_than_the_budget_keeps_coverage_at_the_best_scale() {
        let aperture = Rect {
            width: 3840.,
            height: 2160.,
            ..APERTURE
        };
        let visible = Layout::visible(ARTBOARD, aperture, [50., 35., 4.]).unwrap();
        let crop = Layout::target(ARTBOARD, visible, aperture, 2., 4.);
        assert!(crop.within(MAX_OSR_PIXELS));
        assert!(crop.covers(visible));
        assert!(crop.scale < 4.);
    }

    fn frame(artboard: Artboard, layout: Layout) -> DisplayFrame {
        let pixels = image::RgbaImage::new(1, 1);
        DisplayFrame {
            image: Arc::new(RenderImage::new([image::Frame::new(pixels)])),
            patches: Vec::new(),
            dimensions: [1, 1],
            layout,
            crop_world: layout.crop_world(),
            artboard,
        }
    }

    #[test]
    fn overview_warmup_never_replaces_the_sharp_frame_for_the_same_artboard() {
        let artboard = (Uuid::new_v4(), Uuid::new_v4());
        let visible = Layout::visible(ARTBOARD, APERTURE, [-400., -600., 4.]).unwrap();
        let crop = Layout::target(ARTBOARD, visible, APERTURE, 1.5, 4.);
        let low_res = Layout::overview(ARTBOARD, 1.5, 4.);
        assert!(!crop.full && low_res.full && crop.density() > low_res.density());
        let mut image = Some(frame(artboard, crop));
        let sharp = image.as_ref().unwrap().image.clone();
        let mut overview = None;

        // More than one paint may arrive for the warmup generation.
        for _ in 0..2 {
            let incoming = frame(artboard, low_res);
            let warmed = incoming.image.clone();
            let retired = store_display_frame(&mut image, &mut overview, incoming, true);
            assert!(Arc::ptr_eq(&image.as_ref().unwrap().image, &sharp));
            assert!(Arc::ptr_eq(&overview.as_ref().unwrap().image, &warmed));
            assert!(
                retired
                    .iter()
                    .flatten()
                    .all(|old| !Arc::ptr_eq(&old.image, &sharp))
            );
        }

        let replacement = frame(artboard, crop);
        let texture = replacement.image.clone();
        let retired = store_display_frame(&mut image, &mut overview, replacement, false);
        assert!(Arc::ptr_eq(&image.as_ref().unwrap().image, &texture));
        assert!(Arc::ptr_eq(&retired[0].as_ref().unwrap().image, &sharp));
        assert!(overview.is_some());
    }

    #[test]
    fn a_real_full_page_transition_can_still_replace_a_sharper_crop() {
        let artboard = (Uuid::new_v4(), Uuid::new_v4());
        let visible = Layout::visible(ARTBOARD, APERTURE, [-400., -600., 4.]).unwrap();
        let mut image = Some(frame(
            artboard,
            Layout::target(ARTBOARD, visible, APERTURE, 1.5, 4.),
        ));
        let low_res = Layout::overview(ARTBOARD, 1.5, 4.);
        let mut overview = Some(frame(artboard, low_res));
        let incoming = frame(artboard, low_res);
        let full = incoming.image.clone();

        // Warming a different artboard must not keep the old artboard on screen.
        let incoming = DisplayFrame {
            artboard: (artboard.0, Uuid::new_v4()),
            ..incoming
        };
        let retired = store_display_frame(&mut image, &mut overview, incoming, true);
        assert!(Arc::ptr_eq(&image.as_ref().unwrap().image, &full));
        assert!(overview.is_none());
        assert!(retired.iter().all(Option::is_some));

        let mut image = Some(frame(
            artboard,
            Layout::target(ARTBOARD, visible, APERTURE, 1.5, 4.),
        ));
        let incoming = frame(artboard, low_res);
        let full = incoming.image.clone();
        let _ = store_display_frame(&mut image, &mut overview, incoming, false);
        assert!(Arc::ptr_eq(&image.as_ref().unwrap().image, &full));
    }

    #[test]
    fn cef_keeps_only_matching_viewport_generations_and_physical_sizes() {
        let view = Viewport {
            width: 101,
            height: 77,
            dpr: 1.5,
        };
        assert!(coherent_paint(12, view, 12, [152, 116]));
        assert!(!coherent_paint(12, view, 11, [152, 116]));
        assert!(!coherent_paint(12, view, 12, [101, 77]));
        assert!(!coherent_paint(12, view, 12, [151, 116]));
    }

    fn inspected_style_with_opacity(id: Uuid, opacity: &str) -> InspectedStyle {
        InspectedStyle {
            id: id.to_string(),
            background_color: "rgba(0, 0, 0, 0)".into(),
            background_image: "none".into(),
            color: String::new(),
            font_family: String::new(),
            font_size: String::new(),
            font_weight: String::new(),
            font_style: String::new(),
            line_height: String::new(),
            letter_spacing: String::new(),
            text_align: String::new(),
            text_decoration_line: String::new(),
            border_top_style: "none".into(),
            border_top_width: "0px".into(),
            border_top_color: String::new(),
            border_top_left_radius: String::new(),
            box_shadow: String::new(),
            filter: "none".into(),
            backdrop_filter: "none".into(),
            opacity: opacity.into(),
            gap: String::new(),
            row_gap: String::new(),
            column_gap: String::new(),
            padding_top: String::new(),
            padding_right: String::new(),
            padding_bottom: String::new(),
            padding_left: String::new(),
        }
    }

    fn dummy_pane(session: Uuid, nonce: &str, key: DocumentKey, doc_generation: u64) -> Pane {
        let layout = Layout::full_page(ARTBOARD, 1.0, 1.0);
        Pane {
            session,
            nonce: nonce.into(),
            doc_generation,
            worker: Worker::dummy(),
            doc: DocumentReply {
                key,
                path: "index.html".into(),
                doc: CanvasDocument {
                    html: String::new(),
                    css: String::new(),
                    js: String::new(),
                    assets: Default::default(),
                },
            },
            active_view: ViewportPlacement {
                generation: 0,
                layout,
                artboard: (key.page, key.size),
                warmup: false,
            },
            pending_view: None,
            artboard: (key.page, key.size),
            artwork_world: ARTBOARD,
            visible_world: Some(ARTBOARD),
            image: None,
            overview: None,
            loaded: true,
            reloading: false,
            visible: true,
            dark: false,
            hover_inside: false,
            pressed: 0,
            overlay: None,
            background: "#ffffff".into(),
            pick: None,
        }
    }

    #[test]
    fn inspected_styles_fence_and_invalidate_across_alternative_switch_same_revision() {
        let session = Uuid::new_v4();
        let project = Uuid::new_v4();
        let page = Uuid::new_v4();
        let size = Uuid::new_v4();
        let element = Uuid::new_v4();
        let key = DocumentKey {
            project,
            page,
            size,
            revision: 7,
            preview: 0,
        };
        let mut cef = CefCanvas::default();
        cef.requested = Some(key);
        cef.doc_generation = 1;
        cef.pane = Some(dummy_pane(session, "nonce-1", key, 1));

        // Main alternative inspects the layer and gets opacity 0.25.
        let main_scope = InspectedScope {
            session,
            doc_generation: 1,
            artboard: (page, size),
            revision: 7,
            ids: vec![element],
        };
        let main_req = cef.inspected.begin(main_scope).unwrap();
        assert!(cef.inspected.accept(
            session,
            "nonce-1",
            1,
            true,
            cef.doc_generation,
            InspectReply {
                token: "nonce-1".into(),
                inspect: main_req,
                styles: vec![inspected_style_with_opacity(element, "0.25")],
            },
        ));
        assert_eq!(
            cef.inspected_style((page, size), element)
                .and_then(|s| s.get("opacity"))
                .map(String::as_str),
            Some("0.25")
        );

        // Alternative switch to Staging keeps the same project/page/size/revision/element.
        cef.invalidate_document();
        assert!(cef.doc_generation > 1);
        assert!(cef.inspected_style((page, size), element).is_none());

        // A late in-flight Main reply must be rejected even with the same nonce.
        assert!(!cef.inspected.accept(
            session,
            "nonce-1",
            1,
            true,
            cef.doc_generation,
            InspectReply {
                token: "nonce-1".into(),
                inspect: main_req,
                styles: vec![inspected_style_with_opacity(element, "0.25")],
            },
        ));
        assert!(cef.inspected_style((page, size), element).is_none());

        // Once Staging compiles and patches the pane at the new doc_generation, re-inspection succeeds.
        cef.requested = Some(key);
        let staging_gen = cef.doc_generation;
        cef.pane.as_mut().unwrap().doc_generation = staging_gen;
        let staging_scope = InspectedScope {
            session,
            doc_generation: staging_gen,
            artboard: (page, size),
            revision: 7,
            ids: vec![element],
        };
        let staging_req = cef.inspected.begin(staging_scope).unwrap();
        assert_ne!(staging_req, main_req);
        assert!(cef.inspected.accept(
            session,
            "nonce-1",
            staging_gen,
            true,
            cef.doc_generation,
            InspectReply {
                token: "nonce-1".into(),
                inspect: staging_req,
                styles: vec![inspected_style_with_opacity(element, "0.75")],
            },
        ));
        assert_eq!(
            cef.inspected_style((page, size), element)
                .and_then(|s| s.get("opacity"))
                .map(String::as_str),
            Some("0.75")
        );
    }

    #[test]
    fn warm_load_payload_uses_scale_and_monotonic_generation() {
        let view = Viewport {
            width: 96,
            height: 64,
            dpr: 1.5,
        };
        let gen1 = next_view_generation(0, None);
        assert_eq!(gen1, 1);
        let gen2 = next_view_generation(gen1, Some(4));
        assert_eq!(gen2, 5);
        assert_eq!(next_view_generation(i32::MAX, None), 1);

        let payload = warm_load_command(view, true, gen2);
        assert_eq!(payload["cmd"], "load");
        assert_eq!(payload["width"], 96);
        assert_eq!(payload["height"], 64);
        assert_eq!(payload["scale"], 1.5);
        assert!(payload.get("dpr").is_none());
        assert_eq!(payload["dark"], true);
        assert_eq!(payload["generation"], 5);

        // Old same-size frame from generation 0 or 4 cannot be accepted for generation 5.
        assert!(!coherent_paint(gen2, view, 0, view.pixels()));
        assert!(!coherent_paint(gen2, view, 4, view.pixels()));
        assert!(coherent_paint(gen2, view, gen2, view.pixels()));
    }

    #[test]
    fn non_webpage_close_guard_stays_true_after_invalidate_document() {
        let key = DocumentKey {
            project: Uuid::new_v4(),
            page: Uuid::new_v4(),
            size: Uuid::new_v4(),
            revision: 1,
            preview: 0,
        };
        let mut cef = CefCanvas::default();
        assert!(!cef.needs_close());

        cef.requested = Some(key);
        cef.pane = Some(dummy_pane(Uuid::new_v4(), "nonce-a", key, 1));
        assert!(cef.needs_close());

        // Workspace replacement calls invalidate_document() before sync_cef_canvas runs.
        cef.invalidate_document();
        assert!(cef.requested.is_none());
        assert!(
            cef.needs_close(),
            "live CEF pane must still be closed when switching to a non-Webpage document"
        );
    }

    #[test]
    fn project_live_rects_tracks_optimistic_move_and_resize_without_snapping_back() {
        let mut before = desegnos_core::Project::new(
            "Move and resize".into(),
            desegnos_core::Viewport { width: 1440, height: 900 },
            desegnos_core::Appearance::Light,
        )
        .unwrap();
        let page_id = before.pages[0].id;
        let size_id = before.pages[0].sizes[0].id;
        let rect_before = Rect {
            x: 100.,
            y: 120.,
            width: 240.,
            height: 80.,
        };
        let mut el = desegnos_core::empty_element(desegnos_core::ElementKind::Box, rect_before);
        let el_id = el.id;
        before.pages[0].sizes[0].elements.push(el.clone());

        let mut after = before.clone();
        after.revision += 1;
        el.rect = Rect {
            x: 185.,
            y: 160.,
            width: 310.,
            height: 115.,
        };
        after.pages[0].sizes[0].elements[0] = el;

        let mut cef = CefCanvas::default();
        let artboard = (page_id, size_id);
        let artwork_world = before.pages[0].sizes[0].rect();
        let mut hits = vec![];
        let mut bounds = std::collections::BTreeMap::new();
        bounds.insert(el_id.to_string(), [104., 122., 240., 80.]);
        assert!(cef.record_live_bounds(&mut hits, artboard, artwork_world, bounds));

        cef.project_live_rects(&before, &after);
        let projected = cef
            .live_rect(artboard, el_id)
            .expect("projected live rect must remain cached");
        assert_eq!(projected.x, artwork_world.x + 189.);
        assert_eq!(projected.y, artwork_world.y + 162.);
        assert_eq!(projected.width, 310.);
        assert_eq!(projected.height, 115.);

        // Authoritative reply for the same revision must not double-shift.
        cef.sync_live_rects_for_transition(&before, &after);
        let after_reply = cef.live_rect(artboard, el_id).unwrap();
        assert_eq!(after_reply, projected);

        // Undo (Ctrl+Z) transitions back to `before` and must immediately move the bounding box back.
        let mut undone = before.clone();
        undone.revision = after.revision + 1;
        cef.sync_live_rects_for_transition(&after, &undone);
        let after_undo = cef.live_rect(artboard, el_id).unwrap();
        assert_eq!(after_undo.x, artwork_world.x + 104.);
        assert_eq!(after_undo.y, artwork_world.y + 122.);
        assert_eq!(after_undo.width, 240.);
        assert_eq!(after_undo.height, 80.);
    }

    #[test]
    fn apply_live_bounds_tracks_hidden_dom_elements_and_restores_when_visible() {
        let page_id = Uuid::new_v4();
        let size_id = Uuid::new_v4();
        let artboard = (page_id, size_id);
        let artwork_world = Rect {
            x: 100.,
            y: 50.,
            width: 1440.,
            height: 900.,
        };
        let saved_rect = Rect {
            x: 160.,
            y: 9.,
            width: 800.,
            height: 500.,
        };
        let el = desegnos_core::empty_element(desegnos_core::ElementKind::Box, saved_rect);
        let el_id = el.id;
        let mut hits = vec![super::Hit {
            page: page_id,
            size: size_id,
            element: super::ElementHandle::owned(el),
            rect: Rect {
                x: artwork_world.x + saved_rect.x,
                y: artwork_world.y + saved_rect.y,
                width: saved_rect.width,
                height: saved_rect.height,
            },
            parent: None,
            index: 0,
            painted: true,
            editable: true,
            visual: None,
        }];
        let mut cef = CefCanvas::default();

        // When an inactive panel is display: none in DOM on cold open (no prior
        // live rect), it must be marked hidden with no stale live or last-known rect.
        assert!(super::apply_live_bounds(
            &mut cef.live_rects,
            &mut cef.last_known_live_rects,
            &mut cef.hidden_in_dom,
            &mut hits,
            artboard,
            artwork_world,
            std::collections::BTreeMap::new(),
            vec![el_id.to_string()],
        ));
        assert!(cef.is_hidden_in_dom(artboard, el_id));
        assert!(cef.live_rect(artboard, el_id).is_none());
        assert!(cef.last_known_live_rect(artboard, el_id).is_none());
        assert!(!hits[0].painted);

        // When the panel becomes active (or has an opacity:0 layout box at 0,0),
        // live bounds restore painted and align hit.rect to the authored DOM box.
        let mut bounds = std::collections::BTreeMap::new();
        bounds.insert(el_id.to_string(), [0., 0., 800., 500.]);
        assert!(super::apply_live_bounds(
            &mut cef.live_rects,
            &mut cef.last_known_live_rects,
            &mut cef.hidden_in_dom,
            &mut hits,
            artboard,
            artwork_world,
            bounds,
            Vec::new(),
        ));
        assert!(!cef.is_hidden_in_dom(artboard, el_id));
        assert!(hits[0].painted);
        assert_eq!(hits[0].rect.x, artwork_world.x);
        assert_eq!(hits[0].rect.y, artwork_world.y);

        // Hiding the element again (display: none) preserves its last_known_live_rect
        // so attached pointer anchors do not jump to the stale saved rect.
        assert!(super::apply_live_bounds(
            &mut cef.live_rects,
            &mut cef.last_known_live_rects,
            &mut cef.hidden_in_dom,
            &mut hits,
            artboard,
            artwork_world,
            std::collections::BTreeMap::new(),
            vec![el_id.to_string()],
        ));
        assert!(cef.is_hidden_in_dom(artboard, el_id));
        assert!(cef.live_rect(artboard, el_id).is_none());
        let remembered = cef
            .last_known_live_rect(artboard, el_id)
            .expect("hiding must preserve the last known DOM anchor");
        assert_eq!(remembered.x, artwork_world.x);
        assert_eq!(remembered.y, artwork_world.y);
    }

    #[test]
    fn rapid_canvas_clicks_clamp_cef_click_count_outside_inline_edit() {
        assert_eq!(super::cef_forwarded_click_count(false, 1), 1);
        assert_eq!(super::cef_forwarded_click_count(false, 2), 1);
        assert_eq!(super::cef_forwarded_click_count(false, 3), 1);
        assert_eq!(super::cef_forwarded_click_count(true, 1), 1);
        assert_eq!(super::cef_forwarded_click_count(true, 2), 2);
        assert_eq!(super::cef_forwarded_click_count(true, 3), 3);
    }

    #[test]
    fn inline_copy_reply_deserializes_token_and_selected_text() {
        let raw = r#"{"token":"tok-1","inlineCopy":{"text":"RAPID SELECT CANVAS"}}"#;
        let reply: super::InlineCopyReply = serde_json::from_str(raw).expect("inlineCopy reply");
        assert_eq!(reply.token, "tok-1");
        assert_eq!(reply.inline_copy.text, "RAPID SELECT CANVAS");
    }
}
