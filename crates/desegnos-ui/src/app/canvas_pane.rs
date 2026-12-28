use super::canvas_worker::{self, Asset, Event, Paint, Viewport, Worker};
use super::*;
use super::code_drawer::DomScope;
use desegnos_core::{CanvasDocument, EditorCanvasCompiler};

const HOST: &str = "/__editor_canvas__";
const BRIDGE: &str = "/__editor_bridge__.js";
const RESIZE_QUIET: Duration = Duration::from_millis(72);
// Known model-only hits can start a drag promptly. Authored geometry may not
// match the model, so leave enough time for busy renderers (even under loaded
// software-GL / parallel test runs) to answer through the live DOM.
const DRAG_PICK_WAIT: Duration = Duration::from_millis(40);
const CLICK_PICK_WAIT: Duration = Duration::from_millis(520);
const STALE_CLICK_PICK_WAIT: Duration = Duration::from_millis(1500);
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
    play_session:Option<Uuid>,
}

impl DocumentKey {
    fn playing(self) -> bool { self.play_session.is_some() }

    fn layout(self) -> (Uuid, Uuid, Uuid) {
        (self.project, self.page, self.size)
    }

    /// An old layout frame may be given the current project's content stamp
    /// only when both document keys describe that same project snapshot.
    fn same_scene_revision(self, other: Self) -> bool {
        self.project == other.project && self.revision == other.revision && self.preview == other.preview
            && self.play_session==other.play_session
    }
}

/// Decides `(new_scene, should_compile)` for `update_cef_canvas`.
/// Must NOT re-trigger `new_scene` or wipe `reply` once `requested == Some(key)`
/// while `pane.doc.key` is still on the previous project awaiting `reload_warm`.
fn cef_scene_compile_decision(
    requested: Option<DocumentKey>,
    pane_key: Option<DocumentKey>,
    compile_in_flight: bool,
    reply_key: Option<DocumentKey>,
    key: DocumentKey,
) -> (bool, bool) {
    let switching_project = requested.is_some_and(|previous| previous.project != key.project);
    let has_reply_for_key = reply_key == Some(key);
    let new_scene = switching_project
        || (pane_key.is_some_and(|pane| pane.project != key.project) && requested != Some(key));
    let should_compile = switching_project
        || (requested != Some(key) && !compile_in_flight && !has_reply_for_key);
    (new_scene, should_compile)
}

#[derive(Clone,PartialEq,serde::Serialize)]
struct PlayMutation {
    show: Vec<Uuid>,
    swap: Vec<Uuid>,
    script: String,
    #[serde(skip)]
    author_bytes: usize,
}

struct DocumentReply {
    key: DocumentKey,
    play_sources: Vec<Uuid>,
    play_mutation: Option<PlayMutation>,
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
    reload_generation: u64,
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
    hover_pick: Option<(u64, (f64, f64), Option<Uuid>, u64)>,
    play_focus: bool,
    play_keys: BTreeMap<String, Keystroke>,
    last_hover_query: Option<(i32, i32)>,
}

struct Pick {
    request: u64,
    project_id: Option<Uuid>,
    tab_epoch: u64,
    event: MouseDownEvent,
    sent: Instant,
    fast_drag_fallback: bool,
    motion: Option<MouseMoveEvent>,
    release: Option<MouseUpEvent>,
    selection_actions: Vec<(String, String)>,
    expected_revision: u64,
    await_revision: bool,
    was_stale: bool,
}

impl Pick {
    fn moved_past_slop(&self, position: Point<Pixels>) -> bool {
        let delta = position - self.event.position;
        f64::from(delta.x).abs() + f64::from(delta.y).abs() > 2.
    }

    fn movement(&mut self, event: &MouseMoveEvent) {
        if self.release.is_none()
            && (event.dragging() || event.pressed_button == Some(MouseButton::Left))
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

    fn defer_selection_action(&mut self, action: &str, key: &str) -> bool {
        if !matches!(action, "copy" | "cut" | "delete" | "duplicate"
            | "forward" | "backward" | "front" | "back" | "booleanUnion"|"booleanSubtract"|"booleanIntersect"|"booleanExclude"
            | "bold"|"italic"|"underline"|"fontSizeUp"|"fontSizeDown"|"eyedropper"
            | "nudge"|"nudgeFar"|"renameLayer"|"requestFromShape"|"askAI"|"selectChild"|"selectParent"|"copyStyle"|"pasteStyle"|"paintFormat"
            | "group"|"ungroup"|"wrapInStack"|"link"|"unlink"|"toggleHidden"|"toggleLocked"|"flipHorizontal"|"flipVertical"
            | "alignLeft"|"alignCentre"|"alignRight"|"alignTop"|"alignMiddle"|"alignBottom"|"distributeHorizontal"|"distributeVertical") && !action.starts_with("opacity") {
            return false;
        }
        let Some(release) = self.release.as_ref() else { return false };
        if self.moved_past_slop(release.position) || self.motion.is_some() {
            return false;
        }
        if self.selection_actions.len() < 8 {
            self.selection_actions.push((action.to_owned(), key.to_owned()));
        }
        true
    }

    fn needs_fallback(&self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.sent);
        elapsed >= if self.was_stale { STALE_CLICK_PICK_WAIT } else { CLICK_PICK_WAIT }
            || self.fast_drag_fallback && self.motion.is_some() && elapsed >= DRAG_PICK_WAIT
    }

    fn accept_reply_revision(&mut self, revision: Option<u64>) -> bool {
        if revision.is_some_and(|revision| revision < self.expected_revision) {
            self.await_revision = true;
            self.was_stale = true;
            return false;
        }
        true
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all="camelCase")]
struct PlayInputReply { token:String, play_input:PlayInput }
#[derive(serde::Deserialize)]
#[serde(tag="kind",rename_all="camelCase")]
enum PlayInput{
    Focus{focused:bool},
    Click{#[serde(default)]ids:Vec<String>,href:Option<String>},
}
#[derive(serde::Deserialize)]
struct CanvasNavigationReply{event:String,token:String,url:String}

#[derive(serde::Deserialize)]
struct HitReply {
    token: String,
    request: u64,
    ids: Vec<String>,
    #[serde(default)]
    passive: bool,
    #[serde(default)]
    bounds: BTreeMap<String, [f64; 4]>,
    revision: Option<u64>,
}

#[derive(serde::Deserialize)]
struct BoundsReply {
    token: String,
    bounds: BTreeMap<String, [f64; 4]>,
    #[serde(default)]
    sizes: BTreeMap<String, [f64; 2]>,
    #[serde(default)]
    quads: Option<BTreeMap<String, Vec<f64>>>,
    #[serde(default, rename = "stackFlows")]
    stack_flows: BTreeMap<String, Value>,
    #[serde(default, rename = "hiddenParentBases")]
    hidden_parent_bases: BTreeMap<String, [f64; 4]>,
    #[serde(default)]
    hidden: Vec<String>,
    #[serde(default)]
    invisible: Vec<String>,
    #[serde(default, rename = "animatedGeometry")]
    animated_geometry: Vec<String>,
    #[serde(default)]
    rev: Option<u64>,
    #[serde(default, rename = "pageId")]
    page_id: Option<String>,
    #[serde(default, rename = "sizeId")]
    size_id: Option<String>,
}

// A full bounds packet can still omit layers after its 2,048-box budget.
// Only explicit painted or hidden/invisible receipts describe visibility;
// absent IDs must fall back to source eligibility rather than become hidden.
fn scroll_paint_receipts(reply: &BoundsReply) -> BTreeMap<Uuid,bool> {
    let mut measured = BTreeMap::new();
    for (raw, rect) in &reply.bounds {
        if let Ok(id) = Uuid::parse_str(raw) {
            measured.insert(id, rect.iter().all(|v|v.is_finite()) && rect[2]>0. && rect[3]>0.);
        }
    }
    // The JS measures visibility before it skips animated geometry.
    for raw in &reply.animated_geometry {
        if let Ok(id)=Uuid::parse_str(raw) { measured.insert(id,true); }
    }
    for raw in reply.hidden.iter().chain(&reply.invisible) {
        if let Ok(id)=Uuid::parse_str(raw) { measured.insert(id,false); }
    }
    measured
}

pub(super) fn bounds_scope_matches(
    artboard: (Uuid, Uuid),
    revision: u64,
    reply_page: Option<&str>,
    reply_size: Option<&str>,
    reply_rev: Option<u64>,
) -> bool {
    if reply_rev.is_some_and(|rev| rev != revision) {
        return false;
    }
    if let Some(raw) = reply_page
        && Uuid::parse_str(raw).ok() != Some(artboard.0)
    {
        return false;
    }
    if let Some(raw) = reply_size
        && Uuid::parse_str(raw).ok() != Some(artboard.1)
    {
        return false;
    }
    true
}

pub(super) fn apply_live_quads(
    live_quads: &mut BTreeMap<(Uuid, Uuid), BTreeMap<Uuid, super::scene_quad::SceneQuad>>,
    artboard: (Uuid, Uuid),
    artwork_world: Rect,
    quads: BTreeMap<String, Vec<f64>>,
    hidden: &[String],
) -> bool {
    let mut world_quads = BTreeMap::new();
    for (id_str, raw) in quads {
        let Ok(id) = Uuid::parse_str(&id_str) else {
            continue;
        };
        if raw.len() < 12 || !raw.iter().all(|n| n.is_finite()) || raw[0] <= 0. || raw[1] <= 0. {
            continue;
        }
        let local_size = (raw[0], raw[1]);
        let corners = [
            (artwork_world.x + raw[2], artwork_world.y + raw[3]),
            (artwork_world.x + raw[4], artwork_world.y + raw[5]),
            (artwork_world.x + raw[6], artwork_world.y + raw[7]),
            (artwork_world.x + raw[8], artwork_world.y + raw[9]),
        ];
        let eligibility = if raw[10] >= 0.5 {
            super::scene_quad::PickEligibility::PassiveArtwork
        } else {
            super::scene_quad::PickEligibility::Pickable
        };
        let paint_rank = raw[11].max(0.) as u32;
        let mut quad = super::scene_quad::SceneQuad::from_corners(
            corners,
            local_size,
            eligibility,
            paint_rank,
        );
        if raw.len() >= 16 {
            quad = quad.with_self_linear([raw[12], raw[13], raw[14], raw[15]]);
        }
        if raw.len() >= 18 {
            quad = quad.with_origin_frac((raw[16], raw[17]));
        }
        if raw.len() >= 21 {
            quad = quad.with_document_metrics(raw[18] >= 0.5, (raw[19], raw[20]));
        } else {
            quad.basis_exact = false;
        }
        if let Some(&group) = raw.get(21)
            && group >= 1. && group <= 2048. && group.fract() == 0.
        {
            quad.free_sibling_group = Some(group as u32);
        }
        if raw.len()>=24{quad.own_origin_shift=Some((raw[22],raw[23]));}
        if raw.len()>=26{quad.containing_origin=Some((artwork_world.x+raw[24],artwork_world.y+raw[25]));}
        world_quads.insert(id, quad);
    }
    for id_str in hidden {
        if let Ok(id) = Uuid::parse_str(id_str) {
            world_quads.remove(&id);
        }
    }
    let changed = live_quads.get(&artboard) != Some(&world_quads);
    if changed {
        live_quads.insert(artboard, world_quads);
    }
    changed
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
    #[serde(default)]
    rich: Option<InlineRichCommit>,
    #[serde(default)]
    stale: bool,
    #[serde(default, rename="exitPick")]
    exit_pick: Option<InlineExitPick>,
}
#[derive(serde::Deserialize)]
struct InlineExitPick {
    hits:Vec<InlineExitHit>,
    passive:bool,
}
#[derive(serde::Deserialize)]
struct InlineExitHit { id:String,delta:[f64;2] }
#[derive(serde::Deserialize)]
struct InlineRichCommit { expected:String, html:String }

#[derive(serde::Deserialize)]
struct InlineFormatReply {
    token:String,
    #[serde(rename="inlineFormat")]
    inline_format:super::inline_text::InlineFormat,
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
    #[serde(default)]
    palette: BTreeMap<String,String>,
    #[serde(default)]
    containers: Option<desegnos_core::BrowserLayerContainers>,
    #[serde(default)]
    layout_display: String,
    #[serde(default)]
    layout_parent_display: String,
    #[serde(default)]
    layout_parent_id: String,
    #[serde(default)]
    layout_aspect_ratio: String,
    #[serde(default)]
    layout_css_width: String,
    #[serde(default)]
    layout_css_height: String,
    #[serde(default)]
    layout_align_self: String,
    #[serde(default)]
    layout_justify_self: String,
    #[serde(default)]
    layout_parent_align_items: String,
    #[serde(default)]
    layout_parent_justify_items: String,
    #[serde(default)]
    layout_parent_flex_direction: String,
    #[serde(default)]
    layout_stack_pin: String,
    #[serde(default)]
    layout_position: String,
    #[serde(default)]
    layout_columns: String,
    #[serde(default)]
    layout_rows: String,
    #[serde(default)]
    layout_row_gap: String,
    #[serde(default)]
    layout_column_gap: String,
    #[serde(default)]
    layout_column_start: String,
    #[serde(default)]
    layout_column_end: String,
    #[serde(default)]
    layout_row_start: String,
    #[serde(default)]
    layout_row_end: String,
    #[serde(default)]
    layout_text_wrap_mode: String,
    #[serde(default)]
    layout_text_wrap_style: String,
    #[serde(default)]
    layout_max_lines: String,
    #[serde(default)]
    layout_paragraph_spacing: String,
    #[serde(default)]
    layout_numeric_variant: String,
    #[serde(default)]
    layout_numeric_features: String,
    #[serde(default)]
    layout_writing_mode: String,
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
    #[serde(default)]
    border_right_style: String,
    #[serde(default)]
    border_right_width: String,
    #[serde(default)]
    border_right_color: String,
    #[serde(default)]
    border_bottom_style: String,
    #[serde(default)]
    border_bottom_width: String,
    #[serde(default)]
    border_bottom_color: String,
    #[serde(default)]
    border_left_style: String,
    #[serde(default)]
    border_left_width: String,
    #[serde(default)]
    border_left_color: String,
    #[serde(default)]
    border_radius: String,
    border_top_left_radius: String,
    #[serde(default)]
    border_top_right_radius: String,
    #[serde(default)]
    border_bottom_right_radius: String,
    #[serde(default)]
    border_bottom_left_radius: String,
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
        for (id,value) in &self.palette {
            if Uuid::parse_str(id).is_ok()&&!value.is_empty(){
                map.insert(format!("--desegnos-inspected-colour-{id}"),value.clone());
            }
        }
        // Layout fields belong to the tagged element, not an inner visual
        // control chosen for paint inspection. Reserved keys are read-only
        // measured metadata and never committed to the document.
        for (key, value) in [
            ("display", &self.layout_display), ("parent-display", &self.layout_parent_display),
            ("parent-id", &self.layout_parent_id), ("stack-pin", &self.layout_stack_pin),
            ("aspect-ratio", &self.layout_aspect_ratio),
            ("css-width", &self.layout_css_width),
            ("css-height", &self.layout_css_height),
            ("align-self", &self.layout_align_self),
            ("justify-self", &self.layout_justify_self),
            ("parent-align-items", &self.layout_parent_align_items),
            ("parent-justify-items", &self.layout_parent_justify_items),
            ("parent-flex-direction", &self.layout_parent_flex_direction),

            ("position", &self.layout_position), ("columns", &self.layout_columns),
            ("rows", &self.layout_rows), ("row-gap", &self.layout_row_gap),
            ("column-gap", &self.layout_column_gap), ("column-start", &self.layout_column_start),
            ("column-end", &self.layout_column_end), ("row-start", &self.layout_row_start),
            ("row-end", &self.layout_row_end),
            ("text-wrap-mode", &self.layout_text_wrap_mode), ("text-wrap-style", &self.layout_text_wrap_style),
            ("max-lines", &self.layout_max_lines), ("paragraph-spacing", &self.layout_paragraph_spacing),
            ("numeric-variant", &self.layout_numeric_variant), ("numeric-features", &self.layout_numeric_features), ("writing-mode", &self.layout_writing_mode),
        ] {
            if !value.is_empty() { map.insert(format!("--desegnos-inspected-layout-{key}"), value.clone()); }
        }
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
        let has_other_sides = !self.border_right_style.is_empty()
            || !self.border_bottom_style.is_empty()
            || !self.border_left_style.is_empty();
        let all_sides: [(&str, &str, &str, &str); 4] = [
            ("top", &self.border_top_style, &self.border_top_width, &self.border_top_color),
            ("right", &self.border_right_style, &self.border_right_width, &self.border_right_color),
            ("bottom", &self.border_bottom_style, &self.border_bottom_width, &self.border_bottom_color),
            ("left", &self.border_left_style, &self.border_left_width, &self.border_left_color),
        ];
        for (side, style, width, color) in all_sides {
            if !style.is_empty() {
                map.insert(format!("border-{side}-style"), style.to_owned());
            }
            if !width.is_empty() {
                map.insert(format!("border-{side}-width"), width.to_owned());
            }
            if !color.is_empty() {
                map.insert(format!("border-{side}-color"), color.to_owned());
            }
        }
        let side_is_active = |style: &str, width: &str| {
            !style.is_empty()
                && !matches!(style, "none" | "hidden")
                && width
                    .trim()
                    .trim_end_matches("px")
                    .parse::<f64>()
                    .is_ok_and(|w| w > 0.0)
        };
        let active_sides: Vec<(&str, &str, &str)> = if has_other_sides {
            all_sides
                .into_iter()
                .filter(|(_, style, width, _)| side_is_active(style, width))
                .map(|(_, style, width, color)| (style, width, color))
                .collect()
        } else if side_is_active(&self.border_top_style, &self.border_top_width) {
            vec![(&self.border_top_style, &self.border_top_width, &self.border_top_color)]
        } else {
            Vec::new()
        };
        if active_sides.is_empty() {
            map.insert("border".into(), "none".into());
        } else {
            let (first_style, first_width, first_color) = active_sides[0];
            if active_sides.iter().all(|(s, _, _)| *s == first_style) && !first_style.is_empty() {
                map.insert("border-style".into(), first_style.to_owned());
            }
            if active_sides.iter().all(|(_, w, _)| *w == first_width) && !first_width.is_empty() {
                map.insert("border-width".into(), first_width.to_owned());
            }
            if active_sides.iter().all(|(_, _, c)| *c == first_color) && !first_color.is_empty() {
                map.insert("border-color".into(), first_color.to_owned());
            }
        }
        if !self.border_radius.is_empty() {
            map.insert("border-radius".into(), self.border_radius.clone());
        }
        for (property, value) in [
            ("border-top-left-radius", &self.border_top_left_radius),
            ("border-top-right-radius", &self.border_top_right_radius),
            ("border-bottom-right-radius", &self.border_bottom_right_radius),
            ("border-bottom-left-radius", &self.border_bottom_left_radius),
        ] {
            if !value.is_empty() { map.insert(property.into(), value.clone()); }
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

#[derive(Clone, Default)]
struct InspectedStyles {
    scope: Option<InspectedScope>,
    request: u64,
    styles: BTreeMap<Uuid, BTreeMap<String, String>>,
    containers: BTreeMap<Uuid, desegnos_core::BrowserLayerContainers>,
}

impl InspectedStyles {
    fn clear(&mut self) {
        self.scope = None;
        self.styles.clear();
        self.containers.clear();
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
        self.containers.clear();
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
        self.containers.clear();
        for style in reply.styles {
            if let Ok(id) = Uuid::parse_str(&style.id) {
                self.styles.insert(id, style.to_declarations());
                if let Some(containers) = style.containers {
                    self.containers.insert(id, containers);
                }
            }
        }
        true
    }

    fn get(
        &self,
        session: Uuid,
        doc_generation: u64,
        artboard: Artboard,
        revision: u64,
        id: Uuid,
    ) -> Option<&BTreeMap<String, String>> {
        self.scope.as_ref().filter(|scope| {
            scope.session == session
                && scope.doc_generation == doc_generation
                && scope.artboard == artboard
                && scope.revision == revision
        })?;
        self.styles.get(&id)
    }
}

#[derive(Clone)]
pub(super) struct BrowserImage {
    pub image: Arc<RenderImage>,
    pub patches: Vec<canvas_worker::DirtyPatch>,
    pub dimensions: [usize; 2],
    pub artwork: Rect,
    pub crop: Rect,
}

fn browser_axis(origin: f64, start: f64, extent: f64, zoom: f64, scale: f64) -> Option<(f32, f32)> {
    let edge = |v: f64| ((origin + v * zoom) * scale).round();
    let first = edge(start);
    let last = edge(start + extent);
    // GPUI floors the origin and ceils the size after converting back to
    // device pixels. Tiny interior offsets only protect those two roundings.
    (last > first).then(|| {
        (
            ((first + 0.125) / scale) as f32,
            ((last - first - 0.001) / scale) as f32,
        )
    })
}

fn browser_patch_axis(origin: f64, start: f64, extent: f64, zoom: f64, scale: f64) -> (f32, f32) {
    let edge = |v: f64| ((origin + v * zoom) * scale).round();
    let first = edge(start);
    let last = edge(start + extent).max(first + 1.);
    (
        ((first + 0.125) / scale) as f32,
        ((last - first - 0.001) / scale) as f32,
    )
}

pub(super) fn paint_browser_layers(
    cached_overviews: Vec<BrowserImage>,
    browser_images: [Option<BrowserImage>; 2],
    offset: [f64; 2],
    zoom: f64,
) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let scale = f64::from(window.scale_factor());
            let x = f64::from(bounds.origin.x) + offset[0];
            let y = f64::from(bounds.origin.y) + offset[1];
            let paint_browser = |window: &mut Window, browser: BrowserImage| {
                let rect = browser.crop;
                let Some((left, width)) = browser_axis(x, rect.x, rect.width, zoom, scale) else {
                    return;
                };
                let Some((top, height)) = browser_axis(y, rect.y, rect.height, zoom, scale) else {
                    return;
                };
                let target = Bounds::new(point(px(left), px(top)), size(px(width), px(height)));
                let clip = browser.artwork;
                let clip = Bounds::new(
                    point(px((x + clip.x * zoom) as f32), px((y + clip.y * zoom) as f32)),
                    size(px((clip.width * zoom) as f32), px((clip.height * zoom) as f32)),
                );
                window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
                    let _ = window.paint_image(target, Corners::default(), browser.image, 0, false);
                    let [fw, fh] = browser.dimensions;
                    if fw > 0 && fh > 0 {
                        for patch in browser.patches {
                            let [px_i, py_i, pw_i, ph_i] = patch.rect;
                            if pw_i == 0 || ph_i == 0 {
                                continue;
                            }
                            let patch_rect = Rect {
                                x: rect.x + rect.width * (px_i as f64 / fw as f64),
                                y: rect.y + rect.height * (py_i as f64 / fh as f64),
                                width: rect.width * (pw_i as f64 / fw as f64),
                                height: rect.height * (ph_i as f64 / fh as f64),
                            };
                            let (pl, pw) =
                                browser_patch_axis(x, patch_rect.x, patch_rect.width, zoom, scale);
                            let (pt, ph) =
                                browser_patch_axis(y, patch_rect.y, patch_rect.height, zoom, scale);
                            let patch_target =
                                Bounds::new(point(px(pl), px(pt)), size(px(pw), px(ph)));
                            let _ = window.paint_image(
                                patch_target,
                                Corners::default(),
                                patch.image,
                                0,
                                false,
                            );
                        }
                    }
                });
            };
            for overview in cached_overviews {
                paint_browser(window, overview);
            }
            for browser in browser_images.into_iter().flatten() {
                paint_browser(window, browser);
            }
        },
    )
    .absolute()
    .left_0()
    .top_0()
    .size_full()
}

pub(super) fn paint_presentation_slide_layer(
    stage_clip: Option<Rect>,
    slide_backdrop: Option<(Rect, Hsla)>,
    browser_images: [Option<BrowserImage>; 2],
    offset: [f64; 2],
    zoom: f64,
) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let scale = f64::from(window.scale_factor());
            let ox = f64::from(bounds.origin.x);
            let oy = f64::from(bounds.origin.y);
            let x = ox + offset[0];
            let y = oy + offset[1];
            let outer_mask = stage_clip.map(|clip| gpui::ContentMask {
                bounds: Bounds::new(
                    point(px((ox + clip.x) as f32), px((oy + clip.y) as f32)),
                    size(px(clip.width as f32), px(clip.height as f32)),
                ),
            });
            window.with_content_mask(outer_mask, |window| {
                if let Some((rect, fill_color)) = slide_backdrop {
                    let slide_bounds = Bounds::new(
                        point(px((x + rect.x * zoom) as f32), px((y + rect.y * zoom) as f32)),
                        size(
                            px((rect.width * zoom) as f32),
                            px((rect.height * zoom) as f32),
                        ),
                    );
                    window.paint_quad(gpui::fill(slide_bounds, fill_color));
                }
                for browser in browser_images.into_iter().flatten() {
                    let rect = browser.crop;
                    let Some((left, width)) = browser_axis(x, rect.x, rect.width, zoom, scale)
                    else {
                        continue;
                    };
                    let Some((top, height)) = browser_axis(y, rect.y, rect.height, zoom, scale)
                    else {
                        continue;
                    };
                    let target = Bounds::new(point(px(left), px(top)), size(px(width), px(height)));
                    let clip = browser.artwork;
                    let clip = Bounds::new(
                        point(px((x + clip.x * zoom) as f32), px((y + clip.y * zoom) as f32)),
                        size(
                            px((clip.width * zoom) as f32),
                            px((clip.height * zoom) as f32),
                        ),
                    );
                    window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
                        let _ = window.paint_image(
                            target,
                            Corners::default(),
                            browser.image,
                            0,
                            false,
                        );
                        let [fw, fh] = browser.dimensions;
                        if fw > 0 && fh > 0 {
                            for patch in browser.patches {
                                let [px_i, py_i, pw_i, ph_i] = patch.rect;
                                if pw_i == 0 || ph_i == 0 {
                                    continue;
                                }
                                let patch_rect = Rect {
                                    x: rect.x + rect.width * (px_i as f64 / fw as f64),
                                    y: rect.y + rect.height * (py_i as f64 / fh as f64),
                                    width: rect.width * (pw_i as f64 / fw as f64),
                                    height: rect.height * (ph_i as f64 / fh as f64),
                                };
                                let (pl, pw) = browser_patch_axis(
                                    x,
                                    patch_rect.x,
                                    patch_rect.width,
                                    zoom,
                                    scale,
                                );
                                let (pt, ph) = browser_patch_axis(
                                    y,
                                    patch_rect.y,
                                    patch_rect.height,
                                    zoom,
                                    scale,
                                );
                                let patch_target =
                                    Bounds::new(point(px(pl), px(pt)), size(px(pw), px(ph)));
                                let _ = window.paint_image(
                                    patch_target,
                                    Corners::default(),
                                    patch.image,
                                    0,
                                    false,
                                );
                            }
                        }
                    });
                }
            });
        },
    )
    .absolute()
    .left_0()
    .top_0()
    .size_full()
}

fn contains_point(rect: Rect, x: f64, y: f64) -> bool {
    x >= rect.x && y >= rect.y && x < rect.x + rect.width && y < rect.y + rect.height
}

fn sample_bgra(image: &RenderImage, rect: Rect, x: f64, y: f64) -> Option<[u8; 4]> {
    if !contains_point(rect, x, y) {
        return None;
    }
    let bytes = image.as_bytes(0)?;
    let size = image.size(0);
    let w = usize::try_from(size.width.0).ok()?;
    let h = usize::try_from(size.height.0).ok()?;
    let px = (((x - rect.x) / rect.width * w as f64) as usize).min(w.checked_sub(1)?);
    let py = (((y - rect.y) / rect.height * h as f64) as usize).min(h.checked_sub(1)?);
    let offset = py.checked_mul(w)?.checked_add(px)?.checked_mul(4)?;
    bytes.get(offset..)?.first_chunk().copied()
}

fn bgra_hex([b, g, r, _]: [u8; 4]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn sample_browser_frame_hex(frame: &BrowserImage, x: f64, y: f64) -> Option<String> {
    if !contains_point(frame.artwork, x, y) {
        return None;
    }
    let sample = {
        let [fw, fh] = frame.dimensions;
        let from_patch = if fw > 0 && fh > 0 {
            frame.patches.iter().rev().find_map(|patch| {
                let [px_i, py_i, pw_i, ph_i] = patch.rect;
                if pw_i == 0 || ph_i == 0 {
                    return None;
                }
                let patch_rect = Rect {
                    x: frame.crop.x + frame.crop.width * (px_i as f64 / fw as f64),
                    y: frame.crop.y + frame.crop.height * (py_i as f64 / fh as f64),
                    width: frame.crop.width * (pw_i as f64 / fw as f64),
                    height: frame.crop.height * (ph_i as f64 / fh as f64),
                };
                sample_bgra(&patch.image, patch_rect, x, y)
            })
        } else {
            None
        };
        from_patch.or_else(|| sample_bgra(&frame.image, frame.crop, x, y))
    };
    let [b, g, r, a] = sample?;
    // CEF frames are converted to straight BGRA upon arrival in canvas_worker,
    // matching GPUI's RenderImage contract without a second unpremultiply pass.
    if a == 0 {
        None
    } else {
        Some(bgra_hex([b, g, r, a]))
    }
}

fn sample_browser_hex(frames: [Option<BrowserImage>; 2], x: f64, y: f64) -> Option<String> {
    // Sample in reverse paint order: the high-density crop sits above the
    // overview, and neither contributes pixels outside the artboard clip.
    frames
        .into_iter()
        .rev()
        .flatten()
        .find_map(|frame| sample_browser_frame_hex(&frame, x, y))
}

fn artboard_overview_stamp(
    project: &Project,
    page: &desegnos_core::Page,
    size: &desegnos_core::PageSize,
    dark: bool,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    project.id.hash(&mut h);
    page.id.hash(&mut h);
    size.id.hash(&mut h);
    size.width.hash(&mut h);
    size.height.hash(&mut h);
    page.background.hash(&mut h);
    std::mem::discriminant(&page.appearance).hash(&mut h);
    std::mem::discriminant(&page.output).hash(&mut h);
    dark.hash(&mut h);
    for colour in project.styles.colours.iter().chain(project.styles.tokens.dark_colours.iter()){
        colour.id.hash(&mut h);colour.name.hash(&mut h);colour.value.hash(&mut h);
    }
    size.elements().as_ptr().hash(&mut h);
    size.elements().len().hash(&mut h);
    if let Some(code) = &size.code() {
        code.html.len().hash(&mut h);
        code.css.len().hash(&mut h);
        code.js.len().hash(&mut h);
        code.html.as_ptr().hash(&mut h);
        code.css.as_ptr().hash(&mut h);
    }
    if page.output == OutputType::Slide {
        project.styles.slide_deck.show_slide_numbers.hash(&mut h);
        project.styles.slide_deck.master_page_id.hash(&mut h);
        if let Some(master_id) = project.styles.slide_deck.master_page_id
            && let Ok(master) = project.page(master_id)
            && let Some(msize) = master.sizes.first()
        {
            master.background.hash(&mut h);
            msize.width.hash(&mut h);
            msize.height.hash(&mut h);
            msize.elements().as_ptr().hash(&mut h);
            msize.elements().len().hash(&mut h);
            if let Some(mcode) = &msize.code() {
                mcode.html.as_ptr().hash(&mut h);
                mcode.css.as_ptr().hash(&mut h);
            }
        }
    }
    h.finish()
}

struct OverviewCaptureJob {
    project_id: Uuid,
    stamps: Vec<((Uuid, Uuid), u64)>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
}

/// A released direct click on an inactive artboard. The InputRouter owned
/// its pointer gesture; only the asynchronous, revision-fenced DOM result
/// remains. Never infer a leaf from fallback geometry of another layout.
#[derive(Clone)]
pub(super) struct DeepLayoutPick {
    pub(super) generation: Uuid,
    pub(super) artboard: Artboard,
    pub(super) world: (f64,f64),
    pub(super) project: Uuid,
    pub(super) revision: u64,
    pub(super) epoch: u64,
    pub(super) request: Option<u64>,
    pub(super) shift: bool,
    pub(super) previous: Vec<(Uuid,Uuid,Uuid)>,
}

/// A real outside click while a rich draft is still owned by its CEF
/// document. Do not activate a different layout/worker until the old
/// document has acknowledged its commit. Capture release/motion meanwhile.
struct PendingInlineExit {
    generation:Uuid,
    project:Uuid,
    epoch:u64,
    action:InlineExitAction,
}

pub(super) enum InlineExitAction {
    Canvas{down:MouseDownEvent,motion:Option<MouseMoveEvent>,release:Option<MouseUpEvent>},
    Context(MouseDownEvent),
    Layer{page:Uuid,size:Uuid,id:Uuid,additive:bool,range:bool},
    Boundary{page:Uuid,size:Uuid},
    BoundaryMenu{page:Uuid,size:Uuid,event:MouseDownEvent},
    LayerMenu{page:Uuid,size:Uuid,id:Uuid,event:MouseDownEvent},
}

#[derive(Default)]
pub(super) struct CefCanvas {
    pane: Option<Pane>,
    pending_deep_layout: Option<DeepLayoutPick>,
    pending_inline_exit: Option<PendingInlineExit>,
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
    // Presentation-only baseline for a synthetic preview. Native mutations
    // continue to require the strict current inspection.
    property_preview_inspection: Option<(DocumentKey, InspectedStyles)>,
    // Presentation-only last committed inspection for the same project/artboard
    // while CEF compiles and re-inspects a newly committed revision, avoiding
    // transient 1-5 frame sidebar fallbacks without authorizing stale mutations.
    last_committed_inspection: Option<(DocumentKey, InspectedStyles)>,
    live_rects: BTreeMap<(Uuid, Uuid), BTreeMap<Uuid, Rect>>,
    live_unrotated_sizes: BTreeMap<(Uuid, Uuid), BTreeMap<Uuid, (f64, f64)>>,
    live_quads: BTreeMap<(Uuid, Uuid), BTreeMap<Uuid, super::scene_quad::SceneQuad>>,
    stack_flows: BTreeMap<(Uuid, Uuid), (u64, BTreeMap<Uuid, desegnos_core::StackFlow>)>,
    hidden_parent_bases: BTreeMap<(Uuid, Uuid), BTreeMap<Uuid, [f64; 4]>>,
    last_known_live_rects: BTreeMap<(Uuid, Uuid), BTreeMap<Uuid, Rect>>,
    hidden_in_dom: BTreeMap<(Uuid, Uuid), std::collections::BTreeSet<Uuid>>,
    invisible_in_dom: BTreeMap<(Uuid, Uuid), std::collections::BTreeSet<Uuid>>,
    // Whole-document visibility packet, not the smaller click-pick bounds reply.
    scroll_paint_snapshot: Option<(DocumentKey, u64, BTreeMap<Uuid,bool>)>,
    animated_geometry: BTreeMap<(Uuid, Uuid), std::collections::BTreeSet<Uuid>>,
    projected_revision: Option<(Uuid, u64)>,
    cached_overviews: BTreeMap<(Uuid, Uuid), (u64, DisplayFrame)>,
    overview_capture: Option<OverviewCaptureJob>,
}

impl CefCanvas {
    pub(super) fn sync_reduced_motion(&mut self, preference: Option<bool>) {
        if let Some(pane) = &mut self.pane {
            pane.worker.sync_reduced_motion(preference);
        }
    }
}

fn script_html(html:&str,play:Option<(&[Uuid],Option<&PlayMutation>,&str)>)->Vec<u8>{
    let config=play.map(|(sources,mutation,receipt)|json!({"sources":sources,"mutation":mutation,"receipt":receipt})).unwrap_or(Value::Null);
    // Generated swaps can carry author text. Never embed an unescaped HTML
    // closing script token into the initial browser-only configuration.
    let config=config.to_string().replace('<',"\\u003c");
    let tag = format!(
        "<script>window.__desegnosCanvasPlay={};document.currentScript.remove();</script><script src=\"{}{BRIDGE}\"></script>",
        config,
        CanvasDocument::ORIGIN
    );
    // Inside `<iframe sandbox="allow-scripts">` (opaque origin), external `<link rel="stylesheet">`
    // tags need `crossorigin="anonymous"` so Blink permits CSSOM `sheet.cssRules` reads (used by
    // Play `Show` cascade resolution) against the `Access-Control-Allow-Origin: *` worker mount.
    let patched = html
        .replace(
            "<link rel=\"stylesheet\" href=",
            "<link rel=\"stylesheet\" crossorigin=\"anonymous\" href=",
        )
        .replace(
            "<link rel='stylesheet' href=",
            "<link rel='stylesheet' crossorigin='anonymous' href=",
        );
    // Preserve standards mode and place the editor hooks before page scripts.
    let insertion = if patched
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("<!doctype")
    {
        patched.find('>').map_or(0, |index| index + 1)
    } else {
        0
    };
    let mut bytes = Vec::with_capacity(patched.len() + tag.len());
    bytes.extend_from_slice(&patched.as_bytes()[..insertion]);
    bytes.extend_from_slice(tag.as_bytes());
    bytes.extend_from_slice(&patched.as_bytes()[insertion..]);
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
    let scope = json!({
        "pageId": reply.key.page.to_string(),
        "sizeId": reply.key.size.to_string(),
        "rev": reply.key.revision,
    });
    let host = format!(
        r#"<!doctype html><meta charset="utf-8"><title>Canvas</title>
<style>html,body{{margin:0;overflow:hidden;background:{bg}}} iframe{{position:absolute;left:0;top:0;border:0;transform-origin:top left;background:{bg}}}</style>
<iframe sandbox="{}" title="Canvas page"></iframe>
<script src="{BRIDGE}"></script><script>window.startCanvasHost({},{},{},{});</script>"#,
        if reply.key.playing(){"allow-scripts allow-forms"}else{"allow-scripts"},
        json!(nonce),
        json!(url),
        json!(placement),
        scope
    );
    let mut files = BTreeMap::new();
    let page_script=CanvasDocument::page_script(reply.key.page);
    for (path, bytes) in &reply.doc.assets {
        let bytes = if path.ends_with(".html") {
            let Ok(html) = std::str::from_utf8(bytes) else {
                continue;
            };
            Arc::new(script_html(html, None))
        } else if path==&page_script
            && let Some(mutation)=reply.play_mutation.as_ref()
            && mutation.author_bytes<=bytes.len(){
            Arc::new(bytes[..mutation.author_bytes].to_vec())
        } else {
            bytes.clone()
        };
        files.insert(path.clone(), bytes);
    }
    files.insert(reply.path.clone(), Arc::new(script_html(&reply.doc.html, reply.key.playing().then_some((reply.play_sources.as_slice(),reply.play_mutation.as_ref(),nonce)))));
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
    fn set_overlay(&mut self, overlay: canvas_overlay::Overlay) {
        let active = !overlay.draft.is_empty() || overlay.preview_css.is_some() || !overlay.tint_preview.is_empty();
        let next = active.then_some(overlay);
        if next != self.overlay {
            let payload = next.as_ref().map_or_else(
                || json!({"draft":[],"preview_css":null,"tint_preview":[]}),
                |overlay| json!(overlay),
            );
            self.worker.script(format!("window.overlayCanvas({payload})"));
            self.overlay = next;
        }
    }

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
        self.clear_play_input();
        self.pick = None;
        self.overlay = None;
        self.nonce = Uuid::new_v4().to_string();
        self.reload_generation = 0;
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
        self.configure_play_navigation();
        self.worker
            .files(assets(&self.doc, &self.nonce, layout.placement(), &self.background));
        self.worker
            .send(warm_load_command(layout.viewport, dark, generation));
    }

    fn patch(&mut self, next: DocumentReply, background: &str, dragging: bool) -> bool {
        let script_path=CanvasDocument::page_script(next.key.page);
        let generated_link=format!("<script src=\"{script_path}\" defer></script>");
        let same_play_html=next.doc.html==self.doc.doc.html
            || (next.play_mutation.as_ref().is_some_and(|m|m.author_bytes==0)
                && self.doc.play_mutation.as_ref().is_some_and(|m|m.author_bytes==0)
                && next.doc.html.replace(&generated_link,"")==self.doc.doc.html.replace(&generated_link,""));
        let live_play_patch=next.key.playing() && self.doc.key.playing()
            && next.key.layout()==self.doc.key.layout()&&next.key.revision==self.doc.key.revision
            && next.key.play_session==self.doc.key.play_session
            && next.doc.js==self.doc.doc.js
            && next.play_mutation.is_some()&&self.doc.play_mutation.is_some()
            && next.doc.assets.iter().filter(|(p,_)|*p!=&script_path&&!p.contains("desegnos-logical-visibility-"))
                .eq(self.doc.doc.assets.iter().filter(|(p,_)|*p!=&script_path&&!p.contains("desegnos-logical-visibility-")));
        let html_changed=next.doc.html!=self.doc.doc.html&&!(live_play_patch&&same_play_html);
        let mutation_changed=live_play_patch&&(next.play_mutation!=self.doc.play_mutation||next.doc.css!=self.doc.doc.css||html_changed);
        let reload = next.key.playing() != self.doc.key.playing()
            || next.doc.js != self.doc.doc.js || (!live_play_patch&&next.doc.assets != self.doc.doc.assets);
        let css_changed = next.doc.css != self.doc.doc.css;
        let (next_html, current_html) = if html_changed && !reload {
            (json!(&next.doc.html), json!(&self.doc.doc.html))
        } else {
            (Value::Null, Value::Null)
        };
        let background_changed = background != self.background;
        if background_changed {
            self.background = background.into();
        }
        let changed = css_changed || html_changed || reload || background_changed || mutation_changed;
        if changed {
            if reload {
                self.reload_generation = self.reload_generation.wrapping_add(1).max(1);
                self.loaded = false;
                self.reloading = true;
                self.pick = None;
                self.clear_play_input();
                self.hover_pick = None;
                self.clear_pointer();
            }
            if html_changed || reload {
                self.worker.files(assets(
                    &next,
                    &self.nonce,
                    self.active_view.layout.placement(),
                    &self.background,
                ));
            }
            let sent_draft = self.overlay.as_mut().is_some_and(|overlay| {
                !std::mem::take(&mut overlay.draft).is_empty()
            });
            // The wrapper and iframe receive messages asynchronously. A
            // committed document (including Undo/Redo) must explicitly
            // clear the iframe draft even if the wrapper cache is empty.
            let clear_draft = sent_draft || !dragging;
            let css = if css_changed { json!(&next.doc.css) } else { Value::Null };
            let backdrop = json!(background_changed.then(|| canvas_background(background)));
            let rev = next.key.revision;
            let page_id = json!(next.key.page.to_string());
            let size_id = json!(next.key.size.to_string());
            let reload_gen = if reload { json!(self.reload_generation) } else { Value::Null };
            let mutation=if mutation_changed{json!(next.play_mutation)}else{Value::Null};
            self.worker.script(format!(
                "window.patchCanvas({css},{next_html},{current_html},{clear_draft},{reload},{backdrop},{rev},{page_id},{size_id},{reload_gen},{mutation})"
            ));
        }
        if !changed && next.key.revision != self.doc.key.revision {
            self.worker.script(format!("window.reviseCanvasScope({},{},{})",
                next.key.revision, json!(next.key.page.to_string()), json!(next.key.size.to_string())));
        }
        self.doc = next;
        changed
    }

    fn configure_play_navigation(&self) {
        self.worker.send(json!({"cmd":"play-input","token":if self.doc.key.playing(){self.nonce.as_str()}else{""},
            "path":self.doc.path}));
    }

    fn clear_play_input(&mut self) {
        self.clear_pointer();
        if self.doc.key.playing() {
            for (_,key) in std::mem::take(&mut self.play_keys) {
                send_cef_key(&self.worker,&key,true);
            }
            self.worker.send(json!({"cmd":"focus","focused":false}));
        }
        self.play_focus=false;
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
        let point = self.input_layout().and_then(|layout|{
            layout.local(camera,position).or_else(||{
                (self.doc.key.playing()&&self.pressed!=0).then(||{
                    let [cx,cy,zoom]=camera;
                    let x=((f64::from(position.x)-cx)/zoom-layout.world.x)*layout.scale-f64::from(layout.offset[0]);
                    let y=((f64::from(position.y)-cy)/zoom-layout.world.y)*layout.scale-f64::from(layout.offset[1]);
                    [x.floor() as i32,y.floor() as i32]
                })
            })
        });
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

pub(super) fn send_cef_key(worker: &canvas_worker::Worker, key: &Keystroke, up: bool) {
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
    let native: i32 = {
        #[cfg(target_os = "linux")]
        {
            match key.key.as_str() {
                "escape" => 9,
                "backspace" => 22,
                "tab" => 23,
                "enter" | "return" => 36,
                "space" => 65,
                "home" => 110,
                "up" => 111,
                "pageup" => 112,
                "left" => 113,
                "right" => 114,
                "end" => 115,
                "down" => 116,
                "pagedown" => 117,
                "delete" => 119,
                _ => 0,
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            0
        }
    };
    let modifiers = cef_modifiers(key.modifiers);
    let char_code = if matches!(code, 9 | 13 | 32) { code } else { 0 };
    worker.send(json!({
        "cmd": "key",
        "kind": if up { "up" } else { "down" },
        "code": code,
        "native": native,
        "character": char_code,
        "modifiers": modifiers,
    }));
    if !up {
        if let Some(text) = &key.key_char {
            if !(key.modifiers.control || key.modifiers.platform || key.modifiers.alt) {
                for character in text.encode_utf16() {
                    worker.send(json!({
                        "cmd": "key",
                        "kind": "char",
                        "code": character,
                        "native": native,
                        "character": character,
                        "modifiers": modifiers,
                    }));
                }
            }
        } else if matches!(code, 9 | 13 | 32) {
            worker.send(json!({
                "cmd": "key",
                "kind": "char",
                "code": code,
                "native": native,
                "character": code,
                "modifiers": modifiers,
            }));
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
            .get(pane.session, self.doc_generation, artboard, pane.doc.key.revision, id)
    }

    /// Capture only a fully validated committed inspection before switching
    /// to synthetic preview revisions. This keeps unrelated inspector rows
    /// stable when CEF invalidates/replies on every drag sample.
    pub(super) fn capture_property_preview_inspection(&mut self, project: Uuid, revision: u64) {
        self.property_preview_inspection = self.pane.as_ref().and_then(|pane| {
            let key = pane.doc.key;
            if key.project != project || key.revision != revision || key.preview != 0 || key.playing() {
                return None;
            }
            let scope = self.inspected.scope.as_ref()?;
            let id = *scope.ids.first()?;
            self.inspected_style(pane.artboard, id)?;
            Some((key, self.inspected.clone()))
        });
    }

    fn property_preview_readback(
        &self, project: Uuid, revision: u64, artboard: Artboard, id: Uuid,
    ) -> Option<&InspectedStyles> {
        let (key, readback) = self.property_preview_inspection.as_ref()?;
        if key.project != project || key.revision != revision || (key.page, key.size) != artboard {
            return None;
        }
        readback.styles.contains_key(&id).then_some(readback)
    }

    fn committed_presentation_readback(
        &self, project: Uuid, artboard: Artboard, id: Uuid,
    ) -> Option<&InspectedStyles> {
        let (key, readback) = self.last_committed_inspection.as_ref()?;
        if key.project != project
            || (key.page, key.size) != artboard
            || key.preview != 0
            || key.playing()
        {
            return None;
        }
        let pane = self.pane.as_ref()?;
        if pane.doc.key.project != project || pane.artboard != artboard {
            return None;
        }
        readback.styles.contains_key(&id).then_some(readback)
    }

    /// The actual materialized stylesheet for a current, measured artboard.
    /// Used when detaching a project token without losing a scoped CSS value.
    pub(super) fn inspected_document(
        &self, artboard: Artboard, id: Uuid, revision: u64,
    ) -> Option<&CanvasDocument> {
        let pane = self.pane.as_ref()?;
        if pane.doc.key.revision != revision { return None; }
        self.inspected_style(artboard, id)?;
        Some(&pane.doc.doc)
    }

    pub(super) fn inspected_containers(
        &self, artboard: Artboard, id: Uuid, revision: u64,
    ) -> Option<&desegnos_core::BrowserLayerContainers> {
        if self.pane.as_ref()?.doc.key.revision != revision {
            return None;
        }
        self.inspected_style(artboard, id)?;
        self.inspected.containers.get(&id)
    }

    pub(super) fn live_rect(&self, key: (Uuid, Uuid), id: Uuid) -> Option<Rect> {
        self.live_rects.get(&key)?.get(&id).copied()
    }

    pub(super) fn stack_flow(&self,key:(Uuid,Uuid),id:Uuid,revision:u64)->Option<&desegnos_core::StackFlow>{
        let (rev,flows)=self.stack_flows.get(&key)?;
        (*rev==revision).then(||flows.get(&id)).flatten()
    }

    pub(super) fn live_quad(
        &self,
        key: (Uuid, Uuid),
        id: Uuid,
    ) -> Option<super::scene_quad::SceneQuad> {
        self.live_quads.get(&key)?.get(&id).copied()
    }

    fn update_animated_geometry(known: &mut BTreeMap<(Uuid, Uuid), std::collections::BTreeSet<Uuid>>, key: (Uuid, Uuid), raw: &[String]) -> bool {
        let animated: std::collections::BTreeSet<Uuid> =
            raw.iter().filter_map(|id| Uuid::parse_str(id).ok()).collect();
        if animated.is_empty() {
            known.remove(&key).is_some()
        } else if known.get(&key) != Some(&animated) {
            known.insert(key, animated);
            true
        } else {
            false
        }
    }

    pub(super) fn has_unmeasurable_animation(&self, key: (Uuid, Uuid), id: Uuid) -> bool {
        self.animated_geometry.get(&key).is_some_and(|ids| ids.contains(&id))
    }

    pub(super) fn hidden_parent_basis(&self, key: (Uuid, Uuid), id: Uuid) -> Option<[f64; 4]> {
        self.hidden_parent_bases.get(&key)?.get(&id).copied()
            .filter(|_| self.is_hidden_in_dom(key, id))
    }

    pub(super) fn has_pending_pick(&self) -> bool {
        self.pane.as_ref().is_some_and(|pane| pane.pick.is_some())
    }

    pub(super) fn defer_canvas_selection_action(&mut self, action: &str, key: &str) -> bool {
        self.pane.as_mut().and_then(|pane| pane.pick.as_mut())
            .is_some_and(|pick| pick.defer_selection_action(action, key))
    }

    pub(super) fn cancel_deep_layout_pick(&mut self) -> bool {
        self.pending_deep_layout.take().is_some()
    }

    pub(super) fn clear_pending_picks(&mut self) {
        self.cancel_deep_layout_pick();
        self.pending_inline_exit=None;
        if let Some(pane) = self.pane.as_mut() {
            pane.pick = None;
            pane.hover_pick = None;
            pane.clear_play_input();
            pane.last_hover_query = None;
            pane.clear_pointer();
        }
    }

    pub(super) fn apply_cached_live_bounds(&self, hits: &mut [Hit]) {
        for hit in hits {
            let artboard = (hit.page, hit.size);
            if self
                .hidden_in_dom
                .get(&artboard)
                .is_some_and(|hidden| hidden.contains(&hit.element.id))
            {
                hit.painted = false;
                continue;
            }
            if let Some(rect) = self.live_rect(artboard, hit.element.id) {
                hit.rect = rect;
            }
        }
    }

    pub(super) fn last_known_live_rect(&self, key: (Uuid, Uuid), id: Uuid) -> Option<Rect> {
        self.last_known_live_rects.get(&key)?.get(&id).copied()
    }

    pub(super) fn is_hidden_in_dom(&self, key: (Uuid, Uuid), id: Uuid) -> bool {
        self.hidden_in_dom
            .get(&key)
            .is_some_and(|ids| ids.contains(&id))
    }

    pub(super) fn is_invisible_in_dom(&self, key: (Uuid, Uuid), id: Uuid) -> bool {
        self.invisible_in_dom
            .get(&key)
            .is_some_and(|ids| ids.contains(&id))
    }

    /// Only use a full Blink visibility packet from this exact document
    /// generation. A stale/optimistic geometry projection is not eligibility.
    pub(super) fn scroll_painted_now(
        &self, project: Uuid, key: Artboard, revision: u64, id: Uuid,
    ) -> Option<bool> {
        let pane=self.pane.as_ref()?;
        let (stamp,generation,painted)=self.scroll_paint_snapshot.as_ref()?;
        if pane.doc.key!=*stamp || pane.doc_generation!=*generation ||
            !pane.loaded || pane.reloading || !pane.visible ||
            stamp.project!=project || (stamp.page,stamp.size)!=key ||
            stamp.revision!=revision || stamp.play_session.is_some() {
            return None;
        }
        painted.get(&id).copied()
    }

    /// Shift or resize cached CEF live rects to match an optimistically
    /// committed geometry preview so the selection outline stays at the
    /// dropped position/size until CEF posts fresh DOM bounds.
    pub(super) fn project_live_rects(&mut self, before: &Project, after: &Project) {
        fn collect(
            elements: &[Element],
            parent: Option<Uuid>,
            out: &mut BTreeMap<Uuid, (Option<Uuid>, Rect, f64)>,
        ) {
            for element in elements {
                out.insert(element.id, (parent, element.rect, element.rotation));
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
            if let Some(index) = after_size.document_source().and_then(|code| code.layer_index().ok()) {
                // Browser-owned geometry has no model rect to diff. Retain
                // the last real paint for surviving hooks until the fresh
                // document reports bounds; never replace it with zeros.
                rects.retain(|id, _| index.get(*id).is_some());
                if let Some(quads) = self.live_quads.get_mut(&(page_id, size_id)) {
                    quads.retain(|id, _| index.get(*id).is_some());
                    // CSS/HTML changes can alter positioning or real parents.
                    // A fresh coherent browser packet will reclassify them;
                    // speculative bounds remain usable for ordinary geometry.
                    if before_size.document_source() != after_size.document_source() {
                        for quad in quads.values_mut() { quad.free_sibling_group = None; }
                    }
                }
                continue;
            }
            let mut old_rects = BTreeMap::new();
            let mut new_rects = BTreeMap::new();
            collect(&before_size.elements(), None, &mut old_rects);
            collect(&after_size.elements(), None, &mut new_rects);
            rects.retain(|id, live| {
                let Some(&(after_parent, after_rect, after_rot)) = new_rects.get(id) else {
                    return false;
                };
                if let Some(&(before_parent, before_rect, before_rot)) = old_rects.get(id)
                    && before_parent == after_parent
                {
                    let rect_changed = before_rect != after_rect;
                    let rot_delta = after_rot - before_rot;
                    let rot_changed = rot_delta.abs() > 1e-6;
                    if rect_changed {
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
                        if let Some(quads) = self.live_quads.get_mut(&(page_id, size_id))
                            && let Some(quad) = quads.get_mut(id)
                        {
                            let resized = (after_rect.width - before_rect.width).abs() > 1e-6
                                || (after_rect.height - before_rect.height).abs() > 1e-6;
                            *quad = quad.projected_by_parent_delta(
                                dx,
                                dy,
                                resized.then_some((after_rect.width, after_rect.height)),
                            );
                        }
                    }
                    if rot_changed
                        && let Some(quads) = self.live_quads.get_mut(&(page_id, size_id))
                        && let Some(quad) = quads.get_mut(id)
                    {
                        *quad = quad.rotated_about_center(rot_delta);
                    }
                }
                true
            });
            if let Some(quads) = self.live_quads.get_mut(&(page_id, size_id)) {
                quads.retain(|id, _| new_rects.contains_key(id));
            }
        }
        self.projected_revision = Some((after.id, after.revision));
    }

    /// Keep the last document draft's measured geometry on release, without
    /// manufacturing an Element tree. Native adoption and the next CEF paint
    /// are asynchronous; a selected group must keep all its descendant bounds.
    pub(super) fn project_document_placements(
        &mut self,
        artboard: (Uuid, Uuid),
        index: &desegnos_core::LayerIndex,
        placements: &[desegnos_core::DocumentPlacement],
    ) {
        let Some(quads) = self.live_quads.get_mut(&artboard) else { return; };
        let rects = self.live_rects.entry(artboard).or_default();
        let remembered = self.last_known_live_rects.entry(artboard).or_default();
        let sizes = self.live_unrotated_sizes.entry(artboard).or_default();
        let roots: BTreeSet<_> = placements.iter().map(|placement| placement.id).collect();
        for placement in placements {
            let Some(before) = quads.get(&placement.id).copied().filter(|quad| quad.basis_exact) else {
                continue;
            };
            let resized = placement.before.width != placement.after.width
                || placement.before.height != placement.after.height;
            let after = before.projected_by_parent_delta(
                placement.after.x - placement.before.x,
                placement.after.y - placement.before.y,
                resized.then_some((placement.after.width, placement.after.height)),
            );
            quads.insert(placement.id, after);
            rects.insert(placement.id, after.aabb());
            remembered.insert(placement.id, after.aabb());
            sizes.insert(placement.id, after.local_size);
            if resized { continue; } // Child reflow will come from Chromium.
            let dx = after.matrix[4] - before.matrix[4];
            let dy = after.matrix[5] - before.matrix[5];
            let mut queue = index.get(placement.id).map_or_else(Vec::new, |layer| layer.children.clone());
            while let Some(child) = queue.pop() {
                if roots.contains(&child) { continue; }
                if let Some(quad) = quads.get_mut(&child) {
                    *quad = quad.translated(dx, dy);
                }
                for rect in [rects.get_mut(&child), remembered.get_mut(&child)].into_iter().flatten() {
                    rect.x += dx;
                    rect.y += dy;
                }
                if let Some(next) = index.get(child) {
                    queue.extend(next.children.iter().copied());
                }
            }
        }
    }

    /// Synchronize cached CEF live rects when the authoritative project changes
    /// (Undo/Redo, Nudge, Properties, Align, Code/AI edits), without double-shifting
    /// edits already projected optimistically by `commit_canvas_gesture`.
    pub(super) fn sync_live_rects_for_transition(&mut self, before: &Project, after: &Project) {
        // Unlike visible projected quads, hidden parent bases cannot be
        // projected across source edits without a fresh DOM measurement.
        self.hidden_parent_bases.clear();
        // The running-animation omission is a browser fact, not projected
        // geometry. Keep it through Save and unrelated same-document edits;
        // the next scoped packet (or a reload) replaces/clears it.
        if before.id != after.id {
            self.live_rects.clear();
            self.live_unrotated_sizes.clear();
            self.live_quads.clear();
            self.stack_flows.clear();
            self.hidden_parent_bases.clear();
            self.last_known_live_rects.clear();
            self.hidden_in_dom.clear();
            self.invisible_in_dom.clear();
            self.scroll_paint_snapshot=None;
            self.animated_geometry.clear();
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
            self.live_quads.clear();
            self.stack_flows.clear();
            self.hidden_parent_bases.clear();
            self.last_known_live_rects.clear();
            self.hidden_in_dom.clear();
            self.invisible_in_dom.clear();
            self.scroll_paint_snapshot=None;
            self.animated_geometry.clear();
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
        self.property_preview_inspection = None;
        self.last_committed_inspection = None;
        self.live_rects.clear();
        self.live_unrotated_sizes.clear();
        self.live_quads.clear();
            self.stack_flows.clear();
        self.hidden_parent_bases.clear();
        self.last_known_live_rects.clear();
        self.hidden_in_dom.clear();
        self.invisible_in_dom.clear();
            self.scroll_paint_snapshot=None;
        self.animated_geometry.clear();
        self.projected_revision = None;
    }

    pub(super) fn cancel_overview_capture(&mut self) {
        if let Some(job) = self.overview_capture.take() {
            job.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    pub(super) fn clear_cached_overviews(&mut self, window: &mut Window) {
        self.cancel_overview_capture();
        for (_, (_, frame)) in std::mem::take(&mut self.cached_overviews) {
            frame.drop_images(window);
        }
    }

    pub(super) fn close(&mut self, window: &mut Window) -> bool {
        let had_pane = self.pane.is_some();
        if let Some(mut pane) = self.pane.take() {
            pane.clear_images(window);
            self.retire_pane(pane);
        }
        self.clear_cached_overviews(window);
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

    pub(super) fn set_active(&mut self, active: bool) {
        if let Some(pane) = &mut self.pane {
            if !active&&pane.doc.key.playing(){pane.clear_play_input();}
            pane.worker.set_active(active && pane.visible);
        }
    }

    pub(super) fn shutdown(&mut self) {
        self.cancel_overview_capture();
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

    pub(super) fn images(&self) -> [Option<BrowserImage>; 2] {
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
                .map(|frame| BrowserImage {
                    image: frame.image.clone(),
                    patches: frame.patches.clone(),
                    dimensions: frame.dimensions,
                    artwork: frame.layout.world,
                    crop: frame.crop_world,
                })
        })
    }

    pub(super) fn current_artboard(&self) -> Option<(Uuid, Uuid)> {
        self.pane
            .as_ref()
            .filter(|p| p.visible && (p.loaded || p.reloading))
            .map(|p| p.artboard)
    }

    pub(super) fn cached_overview_for(
        &self,
        project: &Project,
        page_id: Uuid,
        size_id: Uuid,
    ) -> Option<BrowserImage> {
        let size = project.page(page_id).ok()?.size(size_id)?;
        let (_, frame) = self.cached_overviews.get(&(page_id, size_id))?;
        let world = size.rect();
        if (frame.layout.world.width - world.width).abs() >= 0.5
            || (frame.layout.world.height - world.height).abs() >= 0.5
        {
            return None;
        }
        let dx = world.x - frame.layout.world.x;
        let dy = world.y - frame.layout.world.y;
        Some(BrowserImage {
            image: frame.image.clone(),
            patches: frame.patches.clone(),
            dimensions: frame.dimensions,
            artwork: world,
            crop: Rect {
                x: frame.crop_world.x + dx,
                y: frame.crop_world.y + dy,
                width: frame.crop_world.width,
                height: frame.crop_world.height,
            },
        })
    }

    pub(super) fn cached_overview_images(&self, project: &Project) -> Vec<BrowserImage> {
        let active = self.live_layout();
        let mut out = Vec::new();
        for page in &project.pages {
            for size in &page.sizes {
                let key = (page.id, size.id);
                if active == Some(key) {
                    continue;
                }
                if let Some((_, frame)) = self.cached_overviews.get(&key) {
                    let world = size.rect();
                    if (frame.layout.world.width - world.width).abs() < 0.5
                        && (frame.layout.world.height - world.height).abs() < 0.5
                    {
                        let dx = world.x - frame.layout.world.x;
                        let dy = world.y - frame.layout.world.y;
                        let crop = Rect {
                            x: frame.crop_world.x + dx,
                            y: frame.crop_world.y + dy,
                            width: frame.crop_world.width,
                            height: frame.crop_world.height,
                        };
                        out.push(BrowserImage {
                            image: frame.image.clone(),
                            patches: frame.patches.clone(),
                            dimensions: frame.dimensions,
                            artwork: world,
                            crop,
                        });
                    }
                }
            }
        }
        out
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

    pub(super) fn sample_canvas_hex(&self, position: Point<Pixels>) -> Option<String> {
        let (x, y) = super::transform::camera_world(self.camera, position);
        if let Some(hex) = sample_browser_hex(self.cef_canvas.images(), x, y) {
            return Some(hex);
        }
        let project = self.canvas_project();
        for overview in self.cef_canvas.cached_overview_images(project) {
            if let Some(hex) = sample_browser_frame_hex(&overview, x, y) {
                return Some(hex);
            }
        }
        for page in &project.pages {
            for size in &page.sizes {
                if contains_point(size.rect(), x, y) {
                    return super::property_colour::colour_hex(&page.background);
                }
            }
        }
        None
    }

    pub(super) fn sync_cef_canvas(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Uuid, Uuid)> {
        let (left, top, right, bottom) = self.canvas_bounds.get();
        let aperture = Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        };
        self.sync_cef_canvas_in(aperture, window, cx)
    }

    pub(super) fn sync_cef_canvas_in(
        &mut self,
        aperture: Rect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Uuid, Uuid)> {
        #[cfg(test)]
        if self.backend.is_mock() {
            return None;
        }
        let binary = canvas_worker::executable()?;
        // The released geometry preview moves the native selection immediately.
        // Keep CEF on the drag overlay until the backend confirms the edit.
        let project = if self.released_geometry_preview.is_some() {
            self.session.project()
        } else {
            self.canvas_project()
        };
        let target = if let Some(play) = &self.play {
            project
                .page(play.boundary)
                .ok()
                .and_then(|page| page.size(play.size).map(|size| (page, size)))
        } else {
            let preview_layout = self.width_preview.and_then(|(page_id, size_id, _)| {
                let page = project.page(page_id).ok()?;
                Some((page, page.size(size_id)?))
            });
            preview_layout.or_else(|| self.active_layout_in(project))
        };
        let Some((page, size)) = target else {
            self.cef_canvas.close(window);
            return None;
        };
        let key = DocumentKey {
            project: project.id,
            page: page.id,
            size: size.id,
            revision: project.revision,
            play_session:self.play.as_ref().map(|p|p.id),
            preview: if let Some(play) = &self.play {
                play.generation | (1u64 << 63)
            } else if self.display_project.is_some() && self.released_geometry_preview.is_none() {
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
        let background = project.styles.page_backgrounds.get(&page.id)
            .and_then(|id|project.styles.colour_value(*id,dark)).unwrap_or(&page.background).to_owned();
        let world = size.rect();
        let dpr = window.scale_factor();
        let zoom = self.camera[2];
        let visible = Layout::visible(world, aperture, self.camera);
        let target_layout =
            visible.map(|visible| Layout::target(world, visible, aperture, dpr, zoom));
        let blocked = self.preview_open();
        let (new_scene, should_compile) = cef_scene_compile_decision(
            self.cef_canvas.requested,
            self.cef_canvas.pane.as_ref().map(|pane| pane.doc.key),
            self.cef_canvas.compile.is_some(),
            self.cef_canvas.reply.as_ref().map(|reply| reply.key),
            key,
        );
        let prev_artboard_stamp = self.cef_canvas.pane.as_ref().and_then(|pane| {
            let p = project.page(pane.artboard.0).ok()?;
            let s = p.size(pane.artboard.1)?;
            let d = p
                .appearance
                .map(|v| v == Appearance::Dark)
                .unwrap_or_else(|| {
                    gpui_component::Theme::global(cx).mode == gpui_component::ThemeMode::Dark
                });
            Some((pane.artboard, artboard_overview_stamp(project, p, s, d)))
        });
        let play_mutation=if should_compile {
            self.play.as_ref().and_then(|play|size.code().map(|code|(
                code.js.clone(),
                play.hidden.iter().filter_map(|(id,hidden)|(!hidden).then_some(*id)).collect::<Vec<_>>(),
                play.swaps.keys().copied().collect::<Vec<_>>()
            )))
        }else{None};
        let compile = should_compile.then(|| {
            if let Some(play) = &self.play {
                super::play::project_with_play_state(project, play)
            } else {
                project.clone()
            }
        });
        if !(self.cef_accepts_input() || self.cef_inline_editing() || self.cef_play_input())
            && let Some(pane) = &mut self.cef_canvas.pane
        {
            pane.clear_pointer();
        }
        if !(self.cef_can_pick() || self.cef_inline_editing())
            && let Some(pane) = &mut self.cef_canvas.pane
        {
            pane.pick = None;
        }
        if new_scene {
            self.cef_canvas.failed = None;
            self.cef_canvas.doc_generation = self.cef_canvas.doc_generation.wrapping_add(1);
            self.cef_canvas.inspected.clear();
            self.cef_canvas.last_committed_inspection = None;
            self.cef_canvas.clear_cached_overviews(window);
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
                let play_sources=if key.playing(){super::play::native_play_sources(&project,key.page,key.size)}else{Vec::new()};
                let reply = project
                    .page(key.page)
                    .ok()
                    .map(|page| desegnos_core::page_file(page).to_lowercase())
                    .and_then(|path| {
                        compiler.compile_layout(project,key.page,key.size).ok().map(|doc|{
                            let play_mutation=play_mutation.and_then(|(author,show,swap)|{
                                let bytes=doc.assets.get(&CanvasDocument::page_script(key.page)).map(|b|b.as_slice()).unwrap_or_default();
                                let source=std::str::from_utf8(bytes).ok()?;
                                let script=source.strip_prefix(&author)?.to_owned();
                                Some(PlayMutation{show,swap,script,author_bytes:author.len()})
                            });
                            DocumentReply{key,path,doc,play_sources,play_mutation}
                        })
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
        let dragging = self.input_router.canvas_drag().is_some()
            || self.input_router.artwork_drag().is_some()
            || self.input_router.select_rotate_drag().is_some();
        let needs_draft = dragging
            || self.web_preview_css.is_some()
            || !self.web_tint_preview.is_empty()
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
        let zooming = self.input_router.canvas_drag().is_some_and(|d| d.zoom)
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
                if reply.key.layout() != pane.doc.key.layout()
                    || reply.key.play_session != pane.doc.key.play_session
                    || reply.path != pane.doc.path
                    || (pane.loaded && pane.image.is_none())
                {
                    // A cross-layout edit can make the departing frame
                    // obsolete before the active layout changes. Never bless
                    // those old pixels with the new project's content stamp.
                    if pane.doc.key.same_scene_revision(reply.key) && pane.artboard != artboard
                        && pane.overlay.is_none()
                    {
                        let stash = pane
                            .overview
                            .take()
                            .or_else(|| pane.image.take().filter(|frame| frame.layout.full));
                        if let Some(frame) = stash {
                            let stamp = prev_artboard_stamp
                                .and_then(|(ab, st)| (ab == pane.artboard).then_some(st))
                                .unwrap_or(0);
                            if let Some((_, old)) = state
                                .cached_overviews
                                .insert(pane.artboard, (stamp, frame))
                            {
                                old.drop_images(window);
                            }
                        }
                    }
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
                } else if pane.loaded || (pane.reloading && pane.reload_generation > 0) {
                    let patched = pane.patch(reply, &background, dragging);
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
            let has_artwork = artwork.is_some();
            if let Some(overlay) = requested_overlay {
                let awaiting_patch = state.compile.is_some() && pane.doc.key != key;
                // The native edit and the document compilation finish separately.
                // Releasing the mouse must not clear the overlay between them.
                let hold = !dragging
                    && overlay.draft.is_empty()
                    && (committing || awaiting_patch)
                    && pane.overlay.as_ref().is_some_and(|overlay| !overlay.draft.is_empty());
                if !hold {
                    pane.set_overlay(overlay);
                }
            }
            if !pane.visible {
                pane.worker.set_active(window.is_window_active());
            }
            pane.visible = true;
            let ready_artboard =
                ((pane.loaded || pane.reloading) && has_artwork).then_some(artboard);
            if pane.loaded && has_artwork && self.play.is_none() {
                self.sync_inactive_artboard_overviews(binary, aperture, artboard, dpr, window, cx);
            }
            return ready_artboard;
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
        worker.send(json!({"cmd":"play-input","token":if reply.key.playing(){nonce.as_str()}else{""},"path":reply.path}));
        worker.send(json!({"cmd":"load","url":format!("{}{HOST}",CanvasDocument::ORIGIN)}));
        state.doc_generation = state.doc_generation.wrapping_add(1);
        state.inspected.clear();
        state.pane = Some(Pane {
            session,
            nonce,
            reload_generation: 0,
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
            hover_pick: None,
            play_focus: false,
            play_keys: BTreeMap::new(),
            last_hover_query: None,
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

    /// Send swatch motion to a ready canvas before GPUI lays out the
    /// Properties dock. The regular render path uses the same overlay state,
    /// so it cannot enqueue an identical update or resurrect a cleared tint.
    pub(super) fn sync_tint_preview_now(&mut self) -> bool {
        if self.display_project.is_some() || self.cef_canvas.compile.is_some()
            || self.preview_open() || self.play.is_some() || self.width_preview.is_some()
        {
            return false;
        }
        let Some(pane) = self.cef_canvas.pane.as_ref().filter(|pane| {
            pane.loaded && pane.visible && !pane.reloading
                && pane.doc.key.project == self.session.project().id
                && pane.doc.key.revision == self.session.project().revision
                && self.cef_canvas.requested == Some(pane.doc.key)
                && pane.overlay.as_ref().is_none_or(|overlay| overlay.draft.is_empty())
        }) else { return false; };
        let artboard = pane.artboard;
        if !self.web_tint_preview.is_empty()
            && !self.web_tint_preview.iter().any(|(layout, _)| *layout == artboard)
        {
            return false;
        }
        let overlay = self.web_overlay(artboard);
        if let Some(pane) = self.cef_canvas.pane.as_mut() {
            pane.set_overlay(overlay);
            true
        } else {
            false
        }
    }

    // Only inspector presentation uses the frozen preview baseline or the
    // last committed inspection on the same project/artboard while CEF
    // re-inspects a newly committed revision. The ordinary CEF accessors
    // stay strictly fenced for edits and picking.
    pub(super) fn inspector_style(&self, artboard: Artboard, id: Uuid) -> Option<&BTreeMap<String, String>> {
        let project = self.session.project();
        if self.fields.presenting_properties && self.width_preview.is_none() && self.play.is_none() {
            if self.display_project.is_some() {
                return self.cef_canvas.property_preview_readback(project.id, project.revision, artboard, id)?.styles.get(&id);
            }
            if self.cef_canvas.inspected_document(artboard, id, project.revision).is_some()
                && let Some(live) = self.cef_canvas.inspected_style(artboard, id)
            {
                return Some(live);
            }
            return self.cef_canvas.committed_presentation_readback(project.id, artboard, id)?.styles.get(&id);
        }
        self.cef_canvas.inspected_document(artboard, id, project.revision)?;
        self.cef_canvas.inspected_style(artboard, id)
    }

    pub(super) fn inspector_containers(&self, artboard: Artboard, id: Uuid) -> Option<&desegnos_core::BrowserLayerContainers> {
        let project = self.session.project();
        if self.fields.presenting_properties && self.width_preview.is_none() && self.play.is_none() {
            if self.display_project.is_some() {
                return self.cef_canvas.property_preview_readback(project.id, project.revision, artboard, id)?.containers.get(&id);
            }
            if let Some(live) = self.cef_canvas.inspected_containers(artboard, id, project.revision) {
                return Some(live);
            }
            return self.cef_canvas.committed_presentation_readback(project.id, artboard, id)?.containers.get(&id);
        }
        self.cef_canvas.inspected_containers(artboard, id, project.revision)
    }

    pub(super) fn inspector_stack_flow(
        &self,
        artboard: Artboard,
        id: Uuid,
    ) -> Option<&desegnos_core::StackFlow> {
        let project = self.session.project();
        if let Some(live) = self.cef_canvas.stack_flow(artboard, id, project.revision) {
            return Some(live);
        }
        if self.fields.presenting_properties
            && self.width_preview.is_none()
            && self.play.is_none()
            && self.cef_canvas.pane.as_ref().is_some_and(|pane| {
                pane.doc.key.project == project.id && pane.artboard == artboard
            })
        {
            return self
                .cef_canvas
                .stack_flows
                .get(&artboard)
                .and_then(|(_, flows)| flows.get(&id));
        }
        None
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
                pane.worker.script("window.inspectStyle(0,[],false)".into());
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
        let measure_containers = self.session.project().page(pane.artboard.0).ok()
            .and_then(|page| page.size(pane.artboard.1)).and_then(|layout| layout.code())
            .is_some_and(|code| code.has_container_queries());
        let project=self.session.project();
        let palette:Vec<_>=project.styles.colours.iter()
            .filter(|c|project.styles.dark_colour_style(c.id).is_some())
            .map(|c|c.id.to_string()).collect();
        pane.worker.script(format!(
            "window.inspectStyle({},{},{},{})",
            req,
            json!(id_strings),
            measure_containers,
            json!(palette),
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
        let interactive = self.cef_accepts_input() || self.cef_inline_editing() || self.cef_play_input();
        let Some(pane) = self
            .cef_canvas
            .pane
            .as_mut()
            .filter(|p| p.session == session)
        else {
            return false;
        };
        let mut changed = false;
        let mut measured_style_changed = false;
        let mut finished_reload = false;
        let mut hit = None;
        let mut stack_hit: Option<(u64,Artboard,Option<u64>,Vec<String>)> = None;
        let mut deep_hit: Option<(u64,Artboard,Option<u64>,Vec<String>)> = None;
        let mut hover_hit: Option<((f64, f64), Vec<String>, bool)> = None;
        let mut play_events: Vec<(Uuid,Artboard,Vec<String>,Option<String>)> = Vec::new();
        let mut inline_commit: Option<((Uuid,Uuid,Uuid), InlineTextPayload)> = None;
        let mut inline_stale=false;
        let mut inline_finished=false;
        let mut inline_exit_pick:Option<(Artboard,InlineExitPick)>=None;
        for event in events {
            match event {
                Event::Ready => {}
                Event::Error(message) => eprintln!("CEF canvas: {message}"),
                Event::Ipc(message) => {
                    let is_current_ready = if pane.reload_generation == 0 {
                        message == pane.nonce
                    } else {
                        message
                            .strip_prefix(&pane.nonce)
                            .and_then(|s| s.strip_prefix(":ready:"))
                            .and_then(|g| g.parse::<u64>().ok())
                            == Some(pane.reload_generation)
                    };
                    let reload_tag = message
                        .strip_prefix(&pane.nonce)
                        .and_then(|s| s.strip_prefix(":reload"))
                        .map(|rest| {
                            rest.strip_prefix(':')
                                .and_then(|g| g.parse::<u64>().ok())
                                .unwrap_or(pane.reload_generation)
                        });
                    if is_current_ready {
                        if pane.reloading {
                            finished_reload = true;
                        }
                        pane.loaded = true;
                        pane.reloading = false;
                        if self.canvas_paused&&!pane.doc.key.playing() {
                            pane.worker.script("window.pauseCanvas(true)".into());
                        }
                        if finished_reload || (pane.image.is_none() && paint.is_none()) {
                            pane.worker.send(json!({"cmd": "invalidate"}));
                        }
                        changed = true;
                    } else if reload_tag == Some(pane.reload_generation) {
                        pane.loaded = false;
                        pane.reloading = true;
                        pane.pick = None;
                        pane.clear_pointer();
                        self.cef_canvas.inspected.clear();
                        self.cef_canvas.hidden_in_dom.remove(&pane.artboard);
                        self.cef_canvas.hidden_parent_bases.remove(&pane.artboard);
                        self.cef_canvas.invisible_in_dom.remove(&pane.artboard);
                        self.cef_canvas.animated_geometry.remove(&pane.artboard);
                        changed = true;
                    } else if reload_tag.is_some()
                        || (pane.reload_generation > 0
                            && (message == pane.nonce
                                || message
                                    .strip_prefix(&pane.nonce)
                                    .is_some_and(|s| s.starts_with(":ready:"))))
                    {
                        // Ignore stale ready/reload IPC from a superseded patchCanvas reload.
                    } else if message.contains("\"playInput\"")
                        && let Ok(reply)=serde_json::from_str::<PlayInputReply>(&message)
                        && reply.token==pane.nonce && pane.doc.key.playing()
                        && self.modal.is_none()&&self.panel.is_none()
                        && self.play.as_ref().is_some_and(|p|(p.boundary,p.size)==pane.artboard&&Some(p.id)==pane.doc.key.play_session)
                        && pane.doc.key.project==self.session.project().id {
                        match reply.play_input {
                            PlayInput::Focus{focused}=>pane.play_focus=focused,
                            PlayInput::Click{ids,href} if pane.loaded&&!pane.reloading=>play_events.push((pane.doc.key.play_session.expect("Play scope"),pane.artboard,ids,href)),
                            _=>{},
                        }
                    } else if message.contains("\"canvas-navigation\"")
                        && let Ok(reply)=serde_json::from_str::<CanvasNavigationReply>(&message)
                        && reply.event=="canvas-navigation" && reply.token==pane.nonce && pane.doc.key.playing()
                        && pane.loaded && !pane.reloading && pane.doc.key.project==self.session.project().id
                        && self.play.as_ref().is_some_and(|p|(p.boundary,p.size)==pane.artboard&&Some(p.id)==pane.doc.key.play_session) {
                        play_events.push((pane.doc.key.play_session.expect("Play scope"),pane.artboard,Vec::new(),Some(reply.url)));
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
                        if pane.doc.key.preview == 0 && !pane.doc.key.playing() {
                            self.cef_canvas.last_committed_inspection =
                                Some((pane.doc.key, self.cef_canvas.inspected.clone()));
                        }
                        changed = true;
                        measured_style_changed |= !self.cef_canvas.inspected.containers.is_empty();
                    } else if message.len() <= canvas_worker::MAX_IPC_BYTES
                        && let Ok(reply) = serde_json::from_str::<HitReply>(&message)
                        && reply.token == pane.nonce
                    {
                        if !reply.bounds.is_empty()
                            && self.input_router.canvas_drag().is_none()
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
                        if self.cef_canvas.pending_deep_layout.as_ref().is_some_and(|p|
                            p.request==Some(reply.request) && p.artboard==pane.artboard) {
                            deep_hit=Some((reply.request,pane.artboard,reply.revision,reply.ids));
                        } else if self.input_router.overlays.canvas_context_menu().and_then(|m|m.stack.as_ref())
                            .is_some_and(|s|s.loading && s.request == Some(reply.request) && s.artboard == pane.artboard) {
                            stack_hit = Some((reply.request,pane.artboard,reply.revision,reply.ids));
                        } else if let Some(pick) = pane.pick.as_mut().filter(|pick| pick.request == reply.request) {
                            // A held resize preview can already be on screen
                            // while Chromium still has the old DOM.
                            if pick.accept_reply_revision(reply.revision) {
                                hit = Some((reply.ids, reply.passive));
                            } else if std::env::var_os("DESEGNOS_FRAME_TIMING").is_some() {
                                eprintln!("desegnos-cef-pick-stale {} wanted={} actual={:?}",
                                    reply.request, pick.expected_revision, reply.revision);
                            }
                        } else if pane
                            .hover_pick
                            .as_ref()
                            .is_some_and(|(req, ..)| *req == reply.request)
                        {
                            let active_project = (!self.home).then(|| self.session.project().id);
                            if let Some((_, world, pick_project, pick_epoch)) =
                                pane.hover_pick.take()
                                && self.input_router.is_current_tab(
                                    pick_project,
                                    pick_epoch,
                                    active_project,
                                )
                            {
                                hover_hit = Some((world, reply.ids, reply.passive));
                            }
                        }
                    } else if message.len() <= canvas_worker::MAX_IPC_BYTES
                        && let Ok(reply) = serde_json::from_str::<InlineCopyReply>(&message)
                        && reply.token == pane.nonce
                    {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            reply.inline_copy.text,
                        ));
                    } else if message.len() <= canvas_worker::MAX_IPC_BYTES
                        && let Ok(reply) = serde_json::from_str::<InlineFormatReply>(&message)
                        && reply.token == pane.nonce
                        && self.inline_rich_expected.is_some()
                        && self.inline_text==Some((pane.artboard.0, reply.inline_format.id,pane.artboard.1))
                    {
                        self.inline_format=reply.inline_format.rect.is_some().then_some(reply.inline_format);
                        if self.inline_format.is_none(){self.inline_format_panel=None;}
                        changed=true;
                    } else if message.len() <= canvas_worker::MAX_IPC_BYTES
                        && let Ok(mut reply) = serde_json::from_str::<InlineTextReply>(&message)
                        && reply.token == pane.nonce
                    {
                        if let Ok(id)=Uuid::parse_str(&reply.inline_text.id)
                            && self.inline_text==Some((pane.artboard.0,id,pane.artboard.1)) {
                            inline_exit_pick=reply.inline_text.exit_pick.take().map(|pick|(pane.artboard,pick));
                            if reply.inline_text.commit {
                                inline_commit=Some(((pane.artboard.0,id,pane.artboard.1),reply.inline_text));
                            } else {
                                inline_stale=reply.inline_text.stale;
                                inline_finished=true;
                                self.inline_text=None;
                                self.inline_format=None;
                                self.inline_format_panel=None;
                                self.inline_rich_expected=None;
                                changed=true;
                            }
                        }
                    } else if message.len() <= canvas_worker::MAX_IPC_BYTES
                        && pane.loaded
                        && !pane.reloading
                        && self.input_router.canvas_drag().is_none()
                        && self.released_selection.is_none()
                        && pane.doc.key.revision == self.session.project().revision
                        && let Ok(reply) = serde_json::from_str::<BoundsReply>(&message)
                        && reply.token == pane.nonce
                        && bounds_scope_matches(
                            pane.artboard,
                            self.session.project().revision,
                            reply.page_id.as_deref(),
                            reply.size_id.as_deref(),
                            reply.rev,
                        )
                    {
                        self.cef_canvas.projected_revision = None;
                        let painted = scroll_paint_receipts(&reply);
                        let snapshot=(pane.doc.key,pane.doc_generation,painted);
                        if self.cef_canvas.scroll_paint_snapshot.as_ref()!=Some(&snapshot) {
                            self.cef_canvas.scroll_paint_snapshot=Some(snapshot);
                            changed=true;
                        }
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
                        let stack_next=(self.session.project().revision,reply.stack_flows.into_iter().filter_map(|(id,flow)|Some((Uuid::parse_str(&id).ok()?,serde_json::from_value::<desegnos_core::StackFlow>(flow).ok()?))).collect());
                        let stacks_changed=self.cef_canvas.stack_flows.get(&pane.artboard)!=Some(&stack_next);
                        self.cef_canvas.stack_flows.insert(pane.artboard,stack_next);
                        let quads_changed = reply.quads.is_some_and(|quads| apply_live_quads(
                                &mut self.cef_canvas.live_quads,
                                pane.artboard,
                                pane.artwork_world,
                                quads,
                                &reply.hidden,
                            ));
                        let bases: BTreeMap<_, _> = reply.hidden_parent_bases.into_iter()
                            .filter_map(|(id, basis)| {
                                let id = Uuid::parse_str(&id).ok()?;
                                let [a,b,c,d] = basis;
                                (basis.iter().all(|v| v.is_finite()) && (a*d-b*c).abs() > 1e-9
                                    && reply.hidden.iter().any(|raw| Uuid::parse_str(raw).ok() == Some(id)))
                                    .then_some((id,basis))
                            }).collect();
                        let bases_changed = self.cef_canvas.hidden_parent_bases.get(&pane.artboard) != Some(&bases);
                        self.cef_canvas.hidden_parent_bases.insert(pane.artboard, bases);
                        let next_invisible: std::collections::BTreeSet<Uuid> = reply
                            .invisible
                            .iter()
                            .filter_map(|raw| Uuid::parse_str(raw).ok())
                            .collect();
                        let invisible_changed = if next_invisible.is_empty() {
                            self.cef_canvas.invisible_in_dom.remove(&pane.artboard).is_some()
                        } else if self.cef_canvas.invisible_in_dom.get(&pane.artboard) != Some(&next_invisible) {
                            self.cef_canvas.invisible_in_dom.insert(pane.artboard, next_invisible);
                            true
                        } else {
                            false
                        };
                        let animation_changed = CefCanvas::update_animated_geometry(
                            &mut self.cef_canvas.animated_geometry, pane.artboard, &reply.animated_geometry);
                        if apply_live_bounds(
                            &mut self.cef_canvas.live_rects,
                            &mut self.cef_canvas.last_known_live_rects,
                            &mut self.cef_canvas.hidden_in_dom,
                            &mut self.hits,
                            pane.artboard,
                            pane.artwork_world,
                            reply.bounds,
                            reply.hidden,
                        ) || stacks_changed || sizes_changed || quads_changed || invisible_changed || bases_changed || animation_changed {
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
                    && self.input_router.canvas_drag().is_none()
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
        if let Some((request,artboard,revision,ids)) = deep_hit {
            self.finish_deep_layout_pick(request,artboard,revision,ids,window,cx);
            changed=true;
        }
        if let Some((request,artboard,revision,ids)) = stack_hit {
            self.finish_layer_stack(request,artboard,revision,ids,cx);
            changed = true;
        }
        if let Some((ids, passive)) = hit {
            self.finish_cef_pick(Some((ids, passive)), window, cx);
        }
        for (session,artboard,ids,href) in play_events {
            if self.play.as_ref().is_some_and(|p|p.id==session&&(p.boundary,p.size)==artboard) {
                self.play_click_resolved(&ids,href.as_deref(),window,cx);
            }
            changed=true;
        }
        if let Some((world, ids, _passive)) = hover_hit {
            if let Some(pane) = &self.cef_canvas.pane {
                let (page, size) = pane.artboard;
                let dom_hit = ids
                    .iter()
                    .filter_map(|raw| Uuid::parse_str(raw.strip_prefix("d-").unwrap_or(raw)).ok())
                    .find(|id| {
                        self.hits.iter().any(|h| {
                            h.page == page
                                && h.size == size
                                && h.element.id == *id
                                && h.editable
                                && h.painted
                        })
                    })
                    .map(|id| (page, id, size));
                let resolved = self.resolve_hit_target(world, Some(dom_hit));
                if resolved != self.hovered_layer {
                    self.hovered_layer = resolved;
                    changed = true;
                }
            }
        }
        if inline_stale {self.set_notice("This text changed in the page. Reopen text editing or edit it in Code.",false,cx);}
        let mut inline_outcome = properties::InlineCommitOutcome::Refused;
        if let Some((target, payload)) = inline_commit
            && self.inline_text==Some(target)
        {
            self.inline_text=None;
            inline_finished=true;
            let expected=self.inline_rich_expected.clone();
            self.clear_inline_format();
            self.refresh();
            if let Some(rich)=payload.rich {
                let next=self.session.project().page(target.0).ok().and_then(|page|page.size(target.2))
                    .and_then(|layout|layout.document_source())
                    .filter(|_| expected.as_deref()==Some(rich.expected.as_str()))
                    .filter(|_|!self.request_locks_layer(target.0,target.2,target.1))
                    .map(|code|desegnos_core::patch_rich_inline_html(code,target.1,&rich.expected,&rich.html));
                match next {
                    Some(Ok(code))=>{
                        if self.commit_layout_modifier_checked(target.0,target.2,code,cx) {
                            inline_outcome = properties::InlineCommitOutcome::QueuedEdit;
                        }
                    }
                    Some(Err(error))=>{
                        self.cef_canvas.invalidate_document();
                        self.refresh();
                        self.set_notice(&error.0,false,cx);
                    }
                    None=>{
                        self.cef_canvas.invalidate_document();
                        self.refresh();
                        self.set_notice("This text layer changed or is locked. No text was saved.",false,cx);
                    }
                }
            } else if expected.is_none() {
                inline_outcome = self.commit_property(target,"/text",&Value::Null,&payload.text,cx);
            }
            changed=true;
        }
        if inline_finished {
            // ContentEditable may temporarily change real layout or style
            // without a document revision (including Cancel). Never retain
            // a measurement of that ephemeral edit as the committed inspector
            // snapshot; the next render requests a fresh scoped inspection.
            self.cef_canvas.inspected.clear();
            let deferred=self.inline_deferred_native.take();
            let deferred_mode = self.inline_deferred_mode.take();
            let exit=self.cef_canvas.pending_inline_exit.take();
            let replay=deferred.as_ref().is_none_or(|(command,_,_)|
                matches!(command.as_str(),"save_project_checked"|"save_untitled_project"|"save_project_copy"));
            if let Some((command,args,owner))=deferred && owner==self.session.project().id {
                self.invoke(&command,args,cx);
            }
            if let Some((mode, owner)) = deferred_mode
                && owner == self.session.project().id
            {
                match inline_outcome {
                    properties::InlineCommitOutcome::QueuedEdit => {
                        // Do not enter Play/Preview until the backend accepts the queued edit_project.
                        self.deferred_mode_after_edit = Some((mode, owner));
                    }
                    properties::InlineCommitOutcome::UnchangedNoop => {
                        if self.has_pending_edit_project() {
                            self.deferred_mode_after_edit = Some((mode, owner));
                        } else {
                            match mode {
                                "play" => self.toggle_play(window, cx),
                                "preview" => self.preview(window, cx),
                                _ => {}
                            }
                        }
                    }
                    properties::InlineCommitOutcome::Refused => {}
                }
            }
            if replay && let Some(exit)=exit &&
                self.input_router.is_current_tab(Some(exit.project),exit.epoch,self.active_project_id()) && window.is_window_active() {
                match exit.action {
                    InlineExitAction::Canvas{down,motion,release}=>{
                        if let Some((artboard,pick))=inline_exit_pick.take(){
                            let (hit,ordinary,_)=self.resolve_inline_exit_pick(artboard,pick);
                            // Preserve physical pointer origin and movement
                            // delta, including motion arriving after replay.
                            // The captured DOM identity selects the reflowed
                            // layer even though the original point no longer
                            // intersects its restored box.
                            self.down_at(&down,Some(hit),ordinary,true,window,cx);
                            if let Some(release)=release{self.finish_canvas_mouse_up(&release,window,cx);}
                            else if let Some(motion)=motion{self.canvas_movement(&motion,window,cx);}
                        }else{
                            self.down(&down,window,cx);
                            if let Some(motion)=motion{self.movement(&motion,window,cx);}
                            if let Some(release)=release{self.up(&release,window,cx);}
                        }
                    }
                    InlineExitAction::Context(mut event)=>{
                        if let Some((artboard,pick))=inline_exit_pick.take(){
                            let (_,_,delta)=self.resolve_inline_exit_pick(artboard,pick);
                            event.position=event.position+point(px((delta[0]*self.camera[2]) as f32),px((delta[1]*self.camera[2]) as f32));
                        }
                        self.context_click(&event,window,cx);
                    },
                    InlineExitAction::Layer{page,size,id,additive,range}=>{
                        if range{self.select_layer_range(page,size,id,additive,window,cx);}
                        else{self.select_element(page,size,id,additive,window,cx);}
                    }
                    InlineExitAction::Boundary{page,size}=>self.select_layer_boundary(page,size,cx),
                    InlineExitAction::BoundaryMenu{page,size,event}=>{
                        self.select_layer_boundary(page,size,cx);
                        self.open_layer_menu(&event,window,cx);
                    }
                    InlineExitAction::LayerMenu{page,size,id,event}=>{
                        let target=(page,id,size);
                        if self.selected!=Some(target)&&!self.additional.contains(&target){
                            self.set_layer_select_anchor(page,size,id);
                            self.select_element(page,size,id,false,window,cx);
                        }
                        self.open_layer_menu(&event,window,cx);
                    }
                }
                changed=true;
            }
        }
        if measured_style_changed && self.interaction_state() != "default" {
            self.refresh_measured_state_preview();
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

    fn cef_can_pick(&self) -> bool {
        !self.preview_open()
            && self.play.is_none()
            && self.tool == "select"
            && self.width_preview.is_none()
            && !self.hold_pan
            && !self.hold_zoom
            && self.inline_text.is_none()
            && self.text_draft.is_none()
            && self.layer_field.is_none()
            && self.eyedropper.is_none()
            && self.request_draft.is_none()
            && self.input_router.overlays.open_element_request().is_none()
            && !self.input_router.overlays.is_palette_open()
            && self.modal.is_none()
            && self.panel.is_none()
            && self.cef_canvas.pane.as_ref().is_some_and(|pane| {
                let project = self.canvas_project();
                self.active_layout_in(project).is_some_and(|(page, size)| {
                    !pane.doc.key.playing()&&pane.doc.key.layout() == (project.id, page.id, size.id)
                })
            })
    }

    fn cef_accepts_input(&self) -> bool {
        !self.canvas_paused && self.cef_can_pick()
            && !self.input_router.overlays.canvas_context_menu().is_some_and(|m|m.stack.is_some())
    }

    fn cef_play_input(&self)->bool {
        !self.preview_open() && self.modal.is_none() && self.panel.is_none()
            && self.play.as_ref().is_some_and(|play|self.cef_canvas.pane.as_ref().is_some_and(|pane|
                pane.doc.key.play_session==Some(play.id) && pane.doc.key.project==self.session.project().id
                    && pane.artboard==(play.boundary,play.size) && pane.loaded && pane.visible && !pane.reloading))
    }

    pub(super) fn cef_play_focused_control(&self)->bool{
        self.cef_play_input()&&self.cef_canvas.pane.as_ref().is_some_and(|p|p.play_focus)
    }

    fn play_canvas_point(&self,position:Point<Pixels>)->bool{
        let(l,t,r,b)=self.canvas_bounds.get();
        (l..r).contains(&f64::from(position.x))&&(t..b).contains(&f64::from(position.y))
    }

    pub(super) fn cef_play_mouse_down(&mut self,e:&MouseDownEvent,window:&mut Window)->bool{
        if !self.cef_play_input() || !self.play_canvas_point(e.position){return false;}
        let Some(pane)=self.cef_canvas.pane.as_mut() else{return false};
        if pane.input_layout().and_then(|layout|layout.local(self.camera,e.position)).is_none(){return false;}
        window.focus(&self.focus);
        pane.worker.send(json!({"cmd":"focus","focused":true}));
        pane.pointer(self.camera,e.position,e.modifiers,Some((e.button,false,e.click_count)));
        true
    }

    pub(super) fn cef_cancel_play_pointer(&mut self){
        if let Some(pane)=self.cef_canvas.pane.as_mut().filter(|p|p.doc.key.playing()){
            pane.clear_pointer();
        }
    }

    pub(super) fn cef_cancel_play_input(&mut self){
        if let Some(pane)=self.cef_canvas.pane.as_mut().filter(|p|p.doc.key.playing()){
            pane.clear_play_input();
        }
    }

    pub(super) fn begin_deep_layout_pick(&mut self,pick:DeepLayoutPick,window:&mut Window,cx:&mut Context<Self>) {
        let generation=pick.generation;
        self.cef_canvas.pending_deep_layout=Some(pick);
        self.request_deep_layout_pick(window);
        cx.spawn_in(window,async move |app,cx| {
            for _ in 0..100 {
                Timer::after(Duration::from_millis(30)).await;
                let active=app.update_in(cx,|view,window,_| {
                    let active=view.cef_canvas.pending_deep_layout.as_ref().is_some_and(|p|p.generation==generation);
                    if active {view.request_deep_layout_pick(window);}
                    active
                });
                if !matches!(active,Ok(true)) {return;}
            }
            let _=app.update_in(cx,|view,_,cx| {
                if view.cef_canvas.pending_deep_layout.as_ref().is_some_and(|p|p.generation==generation) {
                    view.cef_canvas.cancel_deep_layout_pick();
                    view.set_notice("Canvas is still updating. Try the click again.",false,cx);
                }
            });
        }).detach();
    }

    fn request_deep_layout_pick(&mut self,window:&Window) {
        let Some(pick)=self.cef_canvas.pending_deep_layout.as_ref() else {return;};
        if self.tool!="select" || !self.focus.is_focused(window) || self.panel.is_some()
            || self.modal.is_some() || !self.input_router.overlays.is_empty()
            || pick.project!=self.session.project().id || pick.epoch!=self.input_router.tab_epoch() || pick.revision!=self.session.project().revision
            || self.input_router.has_active_gesture()
            || self.active_layout_in(self.canvas_project()).map(|(p,s)|(p.id,s.id))!=Some(pick.artboard)
        {self.cef_canvas.cancel_deep_layout_pick();return;}
        if pick.request.is_some() {return;}
        let artboard=pick.artboard;let world=pick.world;let revision=pick.revision;
        let Some(pane)=self.cef_canvas.pane.as_mut().filter(|pane|pane.artboard==artboard
            && pane.loaded && !pane.reloading && pane.visible && pane.doc.key.revision==revision) else {return;};
        let x=world.0-pane.artwork_world.x;let y=world.1-pane.artwork_world.y;
        self.cef_canvas.request+=1;let request=self.cef_canvas.request;
        if let Some(pick)=self.cef_canvas.pending_deep_layout.as_mut() {pick.request=Some(request);}
        pane.worker.script(format!("window.pickCanvas({request},{x},{y},null,false,true)"));
    }

    fn finish_deep_layout_pick(&mut self,request:u64,artboard:Artboard,revision:Option<u64>,ids:Vec<String>,window:&Window,cx:&mut Context<Self>) {
        let Some(pick)=self.cef_canvas.pending_deep_layout.take() else{return;};
        if pick.request!=Some(request) || pick.artboard!=artboard || pick.project!=self.session.project().id
            || pick.epoch!=self.input_router.tab_epoch() || pick.revision!=self.session.project().revision
            || self.tool!="select" || self.input_router.has_active_gesture() || !self.focus.is_focused(window)
            || self.panel.is_some() || self.modal.is_some() || !self.input_router.overlays.is_empty()
            || self.active_layout_in(self.canvas_project()).map(|(p,s)|(p.id,s.id))!=Some(artboard)
        {return;}
        if revision.is_some_and(|r|r!=pick.revision) {
            self.cef_canvas.pending_deep_layout=Some(DeepLayoutPick{request:None,..pick});return;
        }
        let target=ids.iter().filter_map(|raw|Uuid::parse_str(raw.strip_prefix("d-").unwrap_or(raw)).ok())
            .map(|id|(artboard.0,id,artboard.1))
            .find(|target|self.hit_for_target(*target).is_some_and(|h|h.editable));
        if pick.shift {
            let mut prior=pick.previous;
            if let Some(target)=target {
                if let Some(i)=prior.iter().position(|p|*p==target) {prior.remove(i);}
                else {prior.insert(0,target);}
            }
            self.replace_selected(prior.first().copied());
            self.additional.extend(prior.into_iter().skip(1));
            if let Some((page,_,size))=self.selected {self.boundary=Some((page,size));}
        } else {
            self.replace_selected(target);
            self.boundary=Some(artboard);
        }
        self.clear_links();
        cx.notify();
    }

    pub(super) fn cef_request_layer_stack(&mut self) {
        let Some(stack)=self.input_router.overlays.canvas_context_menu().and_then(|m|m.stack.as_ref()) else {return;};
        if !stack.loading || stack.request.is_some() || stack.project != self.session.project().id
            || stack.epoch != self.input_router.tab_epoch() || stack.revision != self.session.project().revision {
            return;
        }
        let artboard=stack.artboard;
        let world=stack.world;
        let revision=stack.revision;
        let Some(pane)=self.cef_canvas.pane.as_mut().filter(|pane|
            pane.artboard==artboard && pane.loaded && !pane.reloading && pane.visible
            && pane.doc.key.revision==revision) else {return;};
        let x=world.0-pane.artwork_world.x;
        let y=world.1-pane.artwork_world.y;
        if !(x>=0. && y>=0. && x<=pane.artwork_world.width && y<=pane.artwork_world.height) {return;}
        pane.clear_pointer();
        self.cef_canvas.request+=1;
        let request=self.cef_canvas.request;
        if let Some(stack)=self.input_router.overlays.canvas_context_menu_mut().and_then(|m|m.stack.as_mut()) {
            stack.request=Some(request);
        }
        pane.worker.script(format!("window.pickCanvas({request},{x},{y},null,true)"));
    }

    pub(super) fn cef_request_hover_pick(
        &mut self,
        position: Point<Pixels>,
        world: (f64, f64),
    ) -> bool {
        if !self.cef_can_pick() || self.input_router.canvas_drag().is_some()
            || self.input_router.overlays.canvas_context_menu().is_some_and(|m|m.stack.is_some()) {
            return false;
        }
        let active_project = self.active_project_id();
        let tab_epoch = self.input_router.tab_epoch();
        let Some(pane) = self.cef_canvas.pane.as_mut() else {
            return false;
        };
        if !pane.loaded || pane.reloading || !pane.visible {
            return false;
        }
        let Some([x, y]) = pane
            .input_layout()
            .and_then(|layout| layout.document_point(self.camera, position))
        else {
            pane.hover_pick = None;
            pane.last_hover_query = None;
            return false;
        };
        let key = (x.round() as i32, y.round() as i32);
        if pane.last_hover_query == Some(key) {
            return true;
        }
        pane.last_hover_query = Some(key);
        self.cef_canvas.request += 1;
        let request = self.cef_canvas.request;
        pane.hover_pick = Some((request, world, active_project, tab_epoch));
        pane.worker
            .script(format!("window.pickCanvas({request},{x},{y},null)"));
        true
    }

    fn sync_inactive_artboard_overviews(
        &mut self,
        binary: &'static std::path::Path,
        aperture: Rect,
        active_artboard: (Uuid, Uuid),
        dpr: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.home || self.preview_open() || self.play.is_some() {
            return;
        }
        let project = self.canvas_project();
        let project_id = project.id;
        let revision = project.revision;
        let default_dark =
            gpui_component::Theme::global(cx).mode == gpui_component::ThemeMode::Dark;
        let mut missing = Vec::new();
        for page in &project.pages {
            let dark = page
                .appearance
                .map(|value| value == Appearance::Dark)
                .unwrap_or(default_dark);
            for size in &page.sizes {
                let artboard = (page.id, size.id);
                if artboard == active_artboard {
                    continue;
                }
                let world = size.rect();
                if Layout::visible(world, aperture, self.camera).is_none() {
                    continue;
                }
                let stamp = artboard_overview_stamp(project, page, size, dark);
                let cached = self
                    .cef_canvas
                    .cached_overviews
                    .get(&artboard)
                    .is_some_and(|(cached_stamp, frame)| {
                        *cached_stamp == stamp
                            && (frame.layout.world.width - world.width).abs() < 0.5
                            && (frame.layout.world.height - world.height).abs() < 0.5
                    });
                if !cached {
                    missing.push((artboard, world, dark, project.styles.page_backgrounds.get(&page.id).and_then(|id|project.styles.colour_value(*id,dark)).unwrap_or(&page.background).to_owned(), stamp));
                }
            }
        }
        if missing.is_empty() {
            return;
        }
        let target_stamps: Vec<((Uuid, Uuid), u64)> =
            missing.iter().map(|(ab, .., stamp)| (*ab, *stamp)).collect();
        let capture_pending = self.cef_canvas.overview_capture.as_ref()
            .is_some_and(|job| job.project_id == project_id && job.stamps == target_stamps);
        let project_clone = (!capture_pending).then(|| project.clone());
        // A replacement is asynchronous. Do not keep painting an invalid
        // inactive frame (or sampling its colors) until the capture arrives.
        for (artboard, ..) in &missing {
            if let Some((_, stale)) = self.cef_canvas.cached_overviews.remove(artboard) {
                stale.drop_images(window);
            }
        }
        let Some(project_clone) = project_clone else { return; };
        self.cef_canvas.cancel_overview_capture();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.cef_canvas.overview_capture = Some(OverviewCaptureJob {
            project_id,
            stamps: target_stamps,
            cancel: cancel.clone(),
        });
        let zoom = self.camera[2].min(1.0);
        cx.spawn_in(window, async move |entity, cx| {
            let compiled = cx
                .background_executor()
                .spawn(async move {
                    let mut compiler = EditorCanvasCompiler::default();
                    let mut items = Vec::with_capacity(missing.len());
                    for (artboard @ (page_id, size_id), world, dark, background, stamp) in missing {
                        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                            break;
                        }
                        let Some(path) = project_clone
                            .page(page_id)
                            .ok()
                            .map(|p| desegnos_core::page_file(p).to_lowercase())
                        else {
                            continue;
                        };
                        let Ok(doc) = compiler.compile_layout(project_clone.clone(), page_id, size_id)
                        else {
                            continue;
                        };
                        let key = DocumentKey {
                            project: project_id,
                            page: page_id,
                            size: size_id,
                            revision,
                            preview: 0, play_session:None,
                        };
                        let layout = Layout::overview(world, dpr, zoom);
                        items.push((
                            artboard,
                            layout,
                            dark,
                            background,
                            stamp,
                            DocumentReply { key, path, doc, play_sources: Vec::new(),play_mutation:None },
                        ));
                    }
                    (items, cancel)
                })
                .await;
            let (items, cancel) = compiled;
            if items.is_empty() || cancel.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            let first_viewport = items[0].1.viewport;
            let first_dark = items[0].2;
            let Ok((mut worker, inbox)) = Worker::start(binary, first_viewport, first_dark, true)
            else {
                return;
            };
            let mut generation: i32 = 0;
            for (index, (artboard, layout, dark, background, stamp, reply)) in
                items.into_iter().enumerate()
            {
                if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                let nonce = Uuid::new_v4().to_string();
                worker.files(assets(&reply, &nonce, layout.placement(), &background));
                if index == 0 {
                    worker.send(json!({
                        "cmd": "load",
                        "url": format!("{}{HOST}", CanvasDocument::ORIGIN),
                    }));
                } else {
                    generation += 1;
                    worker.send(warm_load_command(layout.viewport, dark, generation));
                }
                let mut ready = false;
                let mut invalidated = false;
                let mut captured: Option<(Arc<RenderImage>, [usize; 2])> = None;
                let deadline = Instant::now() + Duration::from_secs(5);
                while let Some((events, paint)) = inbox.next().await {
                    if cancel.load(std::sync::atomic::Ordering::SeqCst) || Instant::now() >= deadline {
                        break;
                    }
                    let mut failed = false;
                    for event in events {
                        match event {
                            Event::Ipc(msg) if msg == nonce => {
                                if !ready {
                                    ready = true;
                                }
                            }
                            Event::Error(_) => failed = true,
                            _ => {}
                        }
                    }
                    if failed {
                        break;
                    }
                    if ready && !invalidated {
                        invalidated = true;
                        // Give Chromium one frame to commit the iframe compositor tree
                        // before forcing a clean post-ready full paint.
                        Timer::after(Duration::from_millis(60)).await;
                        worker.send(json!({"cmd": "invalidate"}));
                        continue;
                    }
                    if ready
                        && invalidated
                        && let Some(paint) = paint
                        && coherent_paint(generation, layout.viewport, paint.generation, paint.dimensions)
                        && let canvas_worker::PaintContent::Full(image) = paint.content
                    {
                        captured = Some((image, paint.dimensions));
                        break;
                    }
                }
                if let Some((image, dimensions)) = captured {
                    let frame = DisplayFrame {
                        artboard,
                        layout,
                        crop_world: layout.crop_world(),
                        dimensions,
                        image,
                        patches: Vec::new(),
                    };
                    let still_alive = entity
                        .update_in(cx, |app, window, cx| {
                            if app.home || app.session.project().id != project_id {
                                frame.drop_images(window);
                                return false;
                            }
                            if let Some((_, old)) = app
                                .cef_canvas
                                .cached_overviews
                                .insert(artboard, (stamp, frame))
                            {
                                old.drop_images(window);
                            }
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !still_alive {
                        break;
                    }
                }
            }
            let _ = entity.update_in(cx, |app, _, cx| {
                if app
                    .cef_canvas
                    .overview_capture
                    .as_ref()
                    .is_some_and(|job| Arc::ptr_eq(&job.cancel, &cancel))
                {
                    app.cef_canvas.overview_capture = None;
                    cx.notify();
                }
            });
            if let Some(join) = worker.close() {
                cx.background_executor()
                    .spawn(async move {
                        let _ = join.join();
                    })
                    .detach();
            }
        })
        .detach();
    }

    pub(super) fn cef_mouse_move(
        &mut self,
        e: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.play.is_some(){
            if self.cef_play_input()&&self.play_canvas_point(e.position){
                if let Some(pane)=self.cef_canvas.pane.as_mut(){pane.pointer(self.camera,e.position,e.modifiers,None);}
            }else if let Some(pane)=self.cef_canvas.pane.as_mut(){pane.clear_pointer();}

            return true;
        }

        if let Some(InlineExitAction::Canvas{down,motion,release})=self.cef_canvas.pending_inline_exit.as_mut().map(|exit|&mut exit.action){
            if release.is_none(){
                if e.pressed_button==Some(MouseButton::Left){*motion=Some(e.clone());}
                else if e.pressed_button.is_none(){*release=Some(MouseUpEvent{button:MouseButton::Left,position:e.position,modifiers:e.modifiers,click_count:down.click_count});}
            }
            return true;
        }
        let over_toolbar = self.input_router.canvas_drag().is_none()
            && self.pointer_over_floating_toolbar(e.position);
        let rich_camera=self.inline_rich_expected.is_some()&&self.input_router.canvas_drag().is_some_and(|d|d.pan||d.zoom);
        let interactive = (self.cef_accepts_input() || self.cef_inline_editing()) && !over_toolbar&&!rich_camera;
        let picking = (self.cef_can_pick() || self.cef_inline_editing()) && !over_toolbar&&!rich_camera;
        if let Some(pane) = &mut self.cef_canvas.pane {
            if interactive {
                pane.pointer(self.camera, e.position, e.modifiers, None);
            } else {
                pane.clear_pointer();
            }
            if picking && let Some(pick) = &mut pane.pick {
                pick.movement(e);
                if pick.needs_fallback(Instant::now()) {
                    self.finish_cef_pick(None, window, cx);
                    return true;
                }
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
        if self.play.is_some(){
            let bit=match e.button{MouseButton::Left=>16,MouseButton::Middle=>32,MouseButton::Right=>64,_=>return false};
            // An outside-canvas capture listener sees every chrome release.
            // Only the actual browser press owns a matching release.
            if !self.cef_canvas.pane.as_ref().is_some_and(|pane|pane.doc.key.playing()&&pane.pressed&bit!=0){return false;}
            if self.cef_play_input()&&self.play_canvas_point(e.position){
                if let Some(pane)=self.cef_canvas.pane.as_mut(){pane.pointer(self.camera,e.position,e.modifiers,Some((e.button,true,e.click_count)));}
            }else{self.cef_cancel_play_pointer();}
            return true;
        }

        if e.button==MouseButton::Left && let Some(InlineExitAction::Canvas{release,..})=self.cef_canvas.pending_inline_exit.as_mut().map(|exit|&mut exit.action){
            *release=Some(e.clone());
            return true;
        }
        let can_pick = self.cef_can_pick() || self.cef_inline_editing();
        if !can_pick {
            if let Some(pane) = &mut self.cef_canvas.pane {
                pane.pick = None;
                pane.clear_pointer();
            }
            return false;
        }
        let inline_editing = self.cef_inline_editing();
        let rich_camera=inline_editing&&self.inline_rich_expected.is_some()
            && (e.button==MouseButton::Middle||self.input_router.canvas_drag().is_some_and(|d|d.pan||d.zoom));
        let forward_pointer = (self.cef_accepts_input() || inline_editing)&&!rich_camera;
        let Some(pane) = &mut self.cef_canvas.pane else {
            return false;
        };
        if forward_pointer {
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
        }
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
        if !self.cef_can_pick() || e.button != MouseButton::Left {
            return false;
        }
        self.finish_cef_pick(None, window, cx);
        let world = transform::camera_world(self.camera, e.position);
        let fast_drag_fallback = self.active_layout_in(self.canvas_project())
            .is_some_and(|(page, size)| {
                size.code().is_none_or(|code| code.html.trim().is_empty())
                    && self.hits.iter().any(|hit| {
                        hit.page == page.id && hit.size == size.id && hit.editable && hit.contains_world(world)
                    })
            });
        let forward_pointer = self.cef_accepts_input() && !e.modifiers.control && !e.modifiers.platform;
        let expected_revision = self.canvas_project().revision;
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
        if forward_pointer {
            pane.worker.send(json!({"cmd":"focus","focused":true}));
            pane.pointer(
                self.camera,
                e.position,
                e.modifiers,
                Some((e.button, false, cef_forwarded_click_count(false, e.click_count))),
            );
        }
        let active_project = (!self.home).then(|| self.session.project().id);
        let tab_epoch = self.input_router.tab_epoch();
        self.cef_canvas.request += 1;
        let request = self.cef_canvas.request;
        pane.pick = Some(Pick {
            request,
            project_id: active_project,
            tab_epoch,
            event: e.clone(),
            sent: Instant::now(),
            fast_drag_fallback,
            motion: None,
            release: None,
            selection_actions: vec![],
            expected_revision,
            await_revision: false,
            was_stale: pane.doc.key.revision < expected_revision,
        });
        let selected = self.selected
            .filter(|(page, _, size)| (*page, *size) == pane.artboard)
            .filter(|_| !e.modifiers.shift && !e.modifiers.control && !e.modifiers.platform)
            .map(|(_, id, _)| id);
        let deep = e.modifiers.control || e.modifiers.platform;
        let script = format!("window.pickCanvas({request},{x},{y},{},false,{deep})", json!(selected));
        pane.worker.script(script.clone());
        cx.spawn_in(window, async move |app, cx| {
            loop {
                Timer::after(DRAG_PICK_WAIT).await;
                let pending = app.update_in(cx, |view, window, cx| {
                    let Some(pane) = view.cef_canvas.pane.as_mut() else { return false };
                    let Some(pick) = pane.pick.as_mut()
                        .filter(|pick| pick.request == request)
                    else {
                        return false;
                    };
                    if pick.needs_fallback(Instant::now()) {
                        view.finish_cef_pick(None, window, cx);
                        false
                    } else {
                        if pick.await_revision && pane.loaded && !pane.reloading
                            && pane.doc.key.revision >= pick.expected_revision
                        {
                            pick.await_revision = false;
                            pane.worker.script(script.clone());
                        }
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
        let interactive = self.cef_can_pick() || self.cef_inline_editing();
        let active_project = (!self.home).then(|| self.session.project().id);
        let Some(pane) = &mut self.cef_canvas.pane else {
            return;
        };
        let Some(pick) = pane.pick.take() else { return };
        if !self.input_router.is_current_tab(
            pick.project_id,
            pick.tab_epoch,
            active_project,
        ) {
            pane.clear_pointer();
            return;
        }
        if !interactive {
            pane.clear_pointer();
            return;
        }
        if picked.is_none() && pick.was_stale {
            pane.clear_pointer();
            self.set_notice("Canvas is still updating. Try the click again.", false, cx);
            return;
        }
        let (page, size) = pane.artboard;
        let (hit, ordinary_hit) = match picked {
            None => (None, None),
            Some((ids, passive)) => {
                let mut editable_ids = ids
                    .iter()
                    .filter_map(|raw| Uuid::parse_str(raw.strip_prefix("d-").unwrap_or(raw)).ok())
                    .filter(|id| {
                        self.hits.iter().any(|h| {
                            h.page == page && h.size == size && h.element.id == *id && h.editable
                        })
                    })
                    .map(|id| (page, id, size));
                let first = editable_ids.next();
                let ordinary = if passive && first.is_some() && self.selected == first {
                    editable_ids.next()
                } else {
                    None
                };
                (Some(first), ordinary)
            }
        };
        if let Some(Some((_, id, _))) = hit
            && std::env::var_os("DESEGNOS_FRAME_TIMING").is_some()
        {
            eprintln!("desegnos-cef-pick {id}");
        }
        let routed_selection = hit.flatten().map(|target| {
            let modifiers = pick.event.modifiers;
            if self.tool == "select" && pick.event.click_count == 1
                && !modifiers.shift && !modifiers.control && !modifiers.platform
            {
                self.editor_group_pick(target)
            } else {
                target
            }
        });
        self.down_at(&pick.event, hit, ordinary_hit, false, window, cx);
        if let Some(release) = pick.release {
            self.finish_canvas_mouse_up(&release, window, cx);
            // Only replay against the accepted DOM selection. A timeout,
            // empty canvas or new focus owner must not operate on a stale layer.
            if routed_selection.is_some_and(|target|
                self.selected == Some(target) || self.additional.contains(&target))
                && self.focus.is_focused(window) && self.inline_text.is_none()
            {
                for (action, key) in pick.selection_actions {
                    self.perform(&action, &key, window, cx);
                }
            } else if hit.is_none() && !pick.selection_actions.is_empty() {
                self.set_notice("Canvas selection is still catching up. Try the shortcut again.", false, cx);
            }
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
        pane.worker.script(format!("window.startInlineEdit({},{})", json!(id.to_string()),json!(self.inline_rich_expected)));
        true
    }

    fn resolve_inline_exit_pick(&self,artboard:Artboard,pick:InlineExitPick)
        ->(Option<(Uuid,Uuid,Uuid)>,Option<(Uuid,Uuid,Uuid)>,[f64;2])
    {
        let mut hits=pick.hits.into_iter().take(24).filter_map(|hit|{
            let id=Uuid::parse_str(hit.id.strip_prefix("d-").unwrap_or(&hit.id)).ok()?;
            let key=(artboard.0,id,artboard.1);
            if hit.delta.iter().any(|v|!v.is_finite()||v.abs()>1_000_000.)
                ||!self.hit_for_target(key).is_some_and(|h|h.editable){return None;}
            Some((key,hit.delta))
        });
        let Some((target,delta))=hits.next() else{return (None,None,[0.;2]);};
        let ordinary=if pick.passive&&self.selected==Some(target){hits.next().map(|(key,_)|key)}else{None};
        (Some(target),ordinary,delta)
    }

    pub(super) fn commit_cef_inline_edit(&self) {
        if let Some(pane) = self.cef_canvas.pane.as_ref().filter(|p| p.loaded && p.visible) {
            // The iframe captures paint-order hit identity before collapsing an
            // editing-expanded layer. Other artboards deliberately stay on
            // the existing deferred coordinate path.
            let exit_point=self.cef_canvas.pending_inline_exit.as_ref().filter(|_|self.tool=="select").and_then(|exit|{
                let event=match &exit.action{
                    InlineExitAction::Canvas{down,..}=>down,
                    InlineExitAction::Context(event)=>event,
                    _=>return None,
                };
                let [x,y]=pane.input_layout()?.document_point(self.camera,event.position)?;
                Some(json!({"x":x,"y":y,"deep":event.modifiers.control||event.modifiers.platform}))
            });
            pane.worker.script(format!("window.commitInlineEdit({})",json!(exit_point)));
        }
    }

    pub(super) fn cef_inline_format(&self, action:&str,value:Option<&str>){
        if self.inline_rich_expected.is_none(){return;}
        if let Some(pane)=self.cef_canvas.pane.as_ref().filter(|p|p.loaded&&p.visible){
            pane.worker.script(format!("window.formatInline({},{})",json!(action),json!(value)));
        }
    }

    pub(super) fn cancel_cef_inline_edit(&self){
        if let Some(pane)=self.cef_canvas.pane.as_ref().filter(|p|p.loaded&&p.visible){
            pane.worker.script("window.cancelInlineEdit()".into());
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

    pub(super) fn defer_inline_exit(&mut self,action:InlineExitAction,cx:&mut Context<Self>)->bool{
        if !self.cef_inline_editing()||self.inline_rich_expected.is_none(){return false;}
        let generation=Uuid::new_v4();
        self.cef_canvas.pending_inline_exit=Some(PendingInlineExit{generation,project:self.session.project().id,
            epoch:self.input_router.tab_epoch(),action});
        self.commit_inline_text(cx);
        let timer=cx.background_executor().timer(Duration::from_millis(1500));
        cx.spawn(async move|entity,cx|{
            timer.await;
            let _=entity.update(cx,|app,cx|{
                if app.cef_canvas.pending_inline_exit.as_ref().is_some_and(|exit|exit.generation==generation){
                    app.cef_canvas.pending_inline_exit=None;
                    app.set_notice("Text is still finishing. Try the click again.",false,cx);
                }
            });
        }).detach();
        true
    }

    pub(super) fn cef_inline_mouse_down(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.inline_text else {
            return false;
        };
        if !self.cef_inline_editing() || e.button != MouseButton::Left
            || self.inline_rich_expected.is_some()&&(self.hold_pan||self.hold_zoom||self.tool=="pan") {
            return false;
        }
        let world = transform::camera_world(self.camera, e.position);
        let inside = self
            .hit_for_target(target)
            .is_some_and(|hit| {
                let r = self.effective_hit_rect(hit);
                world.0 >= r.x && world.0 <= r.x + r.width && world.1 >= r.y && world.1 <= r.y + r.height
            });
        if !inside || self.cef_canvas.pending_inline_exit.is_some() {
            if self.defer_inline_exit(InlineExitAction::Canvas{down:e.clone(),motion:None,release:None},cx){return true;}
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

    pub(super) fn cef_key(&mut self,key:&Keystroke,up:bool,window:&Window) {
        if self.play.is_some(){
            if !self.focus.is_focused(window)||!self.cef_play_input(){return;}
            let Some(pane)=self.cef_canvas.pane.as_mut()else{return};
            let identity=key.key.to_ascii_lowercase();
            if up{
                if pane.play_keys.remove(&identity).is_some(){send_cef_key(&pane.worker,key,true);}
            }else{
                pane.worker.send(json!({"cmd":"focus","focused":true}));
                pane.play_keys.insert(identity,key.clone());
                send_cef_key(&pane.worker,key,false);
            }
            return;
        }
        if !self.cef_inline_editing()||!self.focus.is_focused(window){return;}
        if let Some(pane)=self.cef_canvas.pane.as_ref().filter(|p|p.loaded&&p.visible){
            send_cef_key(&pane.worker,key,up);
        }
    }

    pub(super) fn cef_wheel(&self,e:&ScrollWheelEvent)->bool{
        if e.modifiers.control||!self.cef_play_input(){return false;}
        let Some(pane)=self.cef_canvas.pane.as_ref()else{return false};
        if let Some([x,y])=pane.input_layout().and_then(|layout|layout.local(self.camera,e.position)){
            let delta=e.delta.pixel_delta(px(20.));
            pane.worker.send(json!({"cmd":"wheel","x":x,"y":y,"modifiers":cef_modifiers(e.modifiers),
                "dx":f32::from(delta.x).round() as i32,"dy":f32::from(delta.y).round() as i32}));
            true
        }else{false}
    }

}

#[cfg(test)]
mod viewport_tests {
    #[test]
    fn scroll_visibility_packet_omission_is_not_hidden() {
        let [painted, hidden, invisible, animated, omitted] = [1,2,3,4,2049].map(uuid::Uuid::from_u128);
        let reply: super::BoundsReply = serde_json::from_value(serde_json::json!({
            "token":"test",
            "bounds": {(painted.to_string()): [0.,0.,20.,20.], (invisible.to_string()): [0.,0.,20.,20.]},
            "hidden": [hidden.to_string()],
            "invisible":[invisible.to_string()],
            "animatedGeometry":[animated.to_string()],
        })).unwrap();
        let measured = super::scroll_paint_receipts(&reply);
        assert_eq!(measured.get(&painted),Some(&true));
        assert_eq!(measured.get(&hidden),Some(&false));
        assert_eq!(measured.get(&invisible),Some(&false));
        assert_eq!(measured.get(&animated),Some(&true));
        assert_eq!(measured.get(&omitted),None,"unmeasured layer beyond packet budget is unknown, not hidden");
    }

    use super::{
        Artboard, CLICK_PICK_WAIT, CefCanvas, DRAG_PICK_WAIT, DisplayFrame, DocumentKey,
        DocumentReply, InspectReply, InspectedScope, InspectedStyle, Layout, MAX_OSR_PIXELS, Pane,
        Pick, Rect, Viewport, ViewportPlacement, coherent_paint, next_view_generation,
        store_display_frame, warm_load_command, cef_scene_compile_decision,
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
    fn switching_projects_does_not_wipe_completed_compile_reply_before_reload_warm() {
        let key_a = DocumentKey {
            project: Uuid::new_v4(),
            page: Uuid::new_v4(),
            size: Uuid::new_v4(),
            revision: 1,
            preview: 0, play_session:None,
        };
        let key_b = DocumentKey {
            project: Uuid::new_v4(),
            page: Uuid::new_v4(),
            size: Uuid::new_v4(),
            revision: 1,
            preview: 0, play_session:None,
        };
        // Frame 1: switching from B to A starts a new scene and compile.
        assert_eq!(
            cef_scene_compile_decision(Some(key_b), Some(key_b), false, None, key_a),
            (true, true)
        );
        // Frame 2: compile of A finished (reply_key == Some(key_a)) while pane still holds B.
        // Must NOT re-trigger new_scene or recompile (which would wipe reply_a before reload_warm).
        assert_eq!(
            cef_scene_compile_decision(Some(key_a), Some(key_b), false, Some(key_a), key_a),
            (false, false)
        );
        // While compile of A is in flight, must NOT restart compile.
        assert_eq!(
            cef_scene_compile_decision(Some(key_a), Some(key_b), true, None, key_a),
            (false, false)
        );
    }

    #[test]
    fn stationary_pick_survives_fast_release_and_the_drag_deadline() {
        let start = point(px(12.), px(46.));
        let sent = Instant::now();
        let mut pick = Pick {
            request: 1,
            project_id: None,
            tab_epoch: 0,
            event: MouseDownEvent { button: MouseButton::Left, position: start, ..Default::default() },
            sent,
            fast_drag_fallback: true,
            motion: None,
            release: None,
            selection_actions: vec![],
            expected_revision: 4,
            await_revision: false,
            was_stale: false,
        };
        let release = MouseUpEvent { button: MouseButton::Left, position: start, ..Default::default() };
        assert!(!pick.defer_selection_action("copy", "c"));
        assert!(pick.defer_release(&release));
        assert!(!pick.defer_selection_action("paste", "v"));
        assert!(pick.defer_selection_action("copy", "c"));
        assert!(pick.defer_selection_action("delete", "delete"));
        assert_eq!(pick.selection_actions, vec![("copy".into(), "c".into()), ("delete".into(), "delete".into())]);
        pick.movement(&MouseMoveEvent {
            pressed_button: None, position: point(px(85.), px(46.)), ..Default::default()
        });
        assert!(!pick.needs_fallback(sent + DRAG_PICK_WAIT));
        assert!(pick.needs_fallback(sent + CLICK_PICK_WAIT));
        assert!(!pick.accept_reply_revision(Some(3)));
        assert!(pick.await_revision);
        assert!(!pick.needs_fallback(sent + CLICK_PICK_WAIT));
        assert!(pick.accept_reply_revision(Some(4)));
        assert_eq!(pick.release.unwrap().position, start);
    }

    #[test]
    fn known_model_hit_falls_back_at_drag_deadline_without_delaying_release() {
        let start = point(px(12.), px(46.));
        let sent = Instant::now();
        let mut pick = Pick {
            request: 1,
            project_id: None,
            tab_epoch: 0,
            event: MouseDownEvent { button: MouseButton::Left, position: start, ..Default::default() },
            sent,
            fast_drag_fallback: true,
            motion: None,
            release: None,
            selection_actions: vec![],
            expected_revision: 4,
            await_revision: false,
            was_stale: false,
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
            project_id: None,
            tab_epoch: 0,
            event: MouseDownEvent { button: MouseButton::Left, position: start, ..Default::default() },
            sent,
            fast_drag_fallback: false,
            motion: None,
            release: None,
            selection_actions: vec![],
            expected_revision: 4,
            await_revision: false,
            was_stale: false,
        };
        pick.movement(&MouseMoveEvent {
            pressed_button: Some(MouseButton::Left), position: destination, ..Default::default()
        });
        assert!(!pick.needs_fallback(sent + DRAG_PICK_WAIT));
        assert_eq!(pick.motion.as_ref().unwrap().position, destination);
        assert!(pick.defer_release(&MouseUpEvent {
            button: MouseButton::Left, position: destination, ..Default::default()
        }));
        assert!(!pick.defer_selection_action("copy", "c"));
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
            palette:Default::default(),
            containers: None,
            layout_display: String::new(),
            layout_parent_display: String::new(),
            layout_parent_id: String::new(),
            layout_aspect_ratio: String::new(),
            layout_css_width: String::new(),
            layout_css_height: String::new(),
            layout_align_self: String::new(),
            layout_justify_self: String::new(),
            layout_parent_align_items: String::new(),
            layout_parent_justify_items: String::new(),
            layout_parent_flex_direction: String::new(),

            layout_stack_pin: String::new(),
            layout_position: String::new(),
            layout_columns: String::new(),
            layout_rows: String::new(),
            layout_row_gap: String::new(),
            layout_column_gap: String::new(),
            layout_column_start: String::new(),
            layout_column_end: String::new(),
            layout_row_start: String::new(),
            layout_row_end: String::new(),
            layout_text_wrap_mode: String::new(), layout_text_wrap_style: String::new(),
            layout_max_lines: String::new(), layout_paragraph_spacing: String::new(),
            layout_numeric_variant: String::new(), layout_numeric_features: String::new(), layout_writing_mode: String::new(),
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
            border_right_style: String::new(),
            border_right_width: String::new(),
            border_right_color: String::new(),
            border_bottom_style: String::new(),
            border_bottom_width: String::new(),
            border_bottom_color: String::new(),
            border_left_style: String::new(),
            border_left_width: String::new(),
            border_left_color: String::new(),
            border_radius: String::new(),
            border_top_left_radius: String::new(),
            border_top_right_radius: String::new(),
            border_bottom_right_radius: String::new(),
            border_bottom_left_radius: String::new(),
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

    #[test]
    fn overview_frame_reuse_requires_the_same_project_revision_and_preview() {
        let from = DocumentKey {
            project: Uuid::new_v4(), page: Uuid::new_v4(), size: Uuid::new_v4(),
            revision: 15, preview: 0, play_session:None,
        };
        let other_layout = DocumentKey { size: Uuid::new_v4(), ..from };
        assert!(from.same_scene_revision(other_layout));
        assert!(!from.same_scene_revision(DocumentKey { revision: 16, ..other_layout }));
        assert!(!from.same_scene_revision(DocumentKey { preview: 2, ..other_layout }));
        assert!(!from.same_scene_revision(DocumentKey { project: Uuid::new_v4(), ..other_layout }));
        // A rapid Stop→Play may repeat the generation counter, but cannot
        // reuse paint or click receipts from the old browser realm.
        let first_play=DocumentKey{preview:1u64<<63,play_session:Some(Uuid::new_v4()),..from};
        let next_play=DocumentKey{play_session:Some(Uuid::new_v4()),..first_play};
        assert!(!first_play.same_scene_revision(next_play));
        assert!(!from.same_scene_revision(first_play));
        assert_eq!(cef_scene_compile_decision(Some(first_play),Some(first_play),false,None,next_play),(false,true));

    }

    fn dummy_pane(session: Uuid, nonce: &str, key: DocumentKey, doc_generation: u64) -> Pane {
        let layout = Layout::full_page(ARTBOARD, 1.0, 1.0);
        Pane {
            session,
            nonce: nonce.into(),
            reload_generation: 0,
            doc_generation,
            worker: Worker::dummy(),
            doc: DocumentReply {
                key,
                play_sources: Vec::new(),
                play_mutation:None,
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
            hover_pick: None,
            play_focus: false,
            play_keys:Default::default(),
            last_hover_query: None,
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
            preview: 0, play_session:None,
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
        let mut measured = inspected_style_with_opacity(element, "0.25");
        measured.border_top_left_radius = "8px 12px".into();
        measured.border_top_right_radius = "6px 12px".into();
        measured.layout_display = "grid".into();
        measured.layout_columns = "100px 200px".into();
        measured.layout_aspect_ratio = "16 / 9".into();
        measured.layout_text_wrap_style = "balance".into();
        measured.layout_paragraph_spacing = "18px".into();
        measured.font_size = "24px".into();
        measured.filter = "invert(0.25)".into();
        measured.box_shadow = "0px 2px 4px rgb(0, 0, 0)".into();
        let palette_id = Uuid::new_v4();
        measured.palette.insert(palette_id.to_string(), "rgb(10, 20, 30)".into());
        measured.containers = Some(desegnos_core::BrowserLayerContainers {
            outer: vec![desegnos_core::BrowserContainer { names: vec![], width: 600.0 }],
            child: None,
        });
        assert!(cef.inspected.accept(
            session,
            "nonce-1",
            1,
            true,
            cef.doc_generation,
            InspectReply {
                token: "nonce-1".into(),
                inspect: main_req,
                styles: vec![measured],
            },
        ));
        assert_eq!(
            cef.inspected_style((page, size), element)
                .and_then(|s| s.get("opacity"))
                .map(String::as_str),
            Some("0.25")
        );

        assert_eq!(cef.inspected_containers((page, size), element, 7).unwrap().outer[0].width, 600.0);
        assert!(cef.inspected_containers((page, size), element, 8).is_none());
        assert!(cef.inspected_containers((page, Uuid::new_v4()), element, 7).is_none());

        // A property drag invalidates live CEF inspection on each synthetic
        // revision. Presentation can keep committed CSS/geometry without
        // allowing stale values through the strict mutation accessor.
        cef.last_committed_inspection = Some((key, cef.inspected.clone()));
        cef.capture_property_preview_inspection(project, 7);
        for generation in 2..5 {
            cef.doc_generation = generation;
            cef.inspected.clear();
            assert!(cef.inspected_style((page, size), element).is_none());
            let baseline = cef.property_preview_readback(project, 7, (page, size), element).unwrap();
            assert_eq!(baseline.styles[&element]["opacity"], "0.25");
            let values = &baseline.styles[&element];
            for (key, value) in [
                ("border-top-left-radius", "8px 12px"),
                ("border-top-right-radius", "6px 12px"),
                ("--desegnos-inspected-layout-display", "grid"),
                ("--desegnos-inspected-layout-columns", "100px 200px"),
                ("--desegnos-inspected-layout-aspect-ratio", "16 / 9"),
                ("--desegnos-inspected-layout-text-wrap-style", "balance"),
                ("--desegnos-inspected-layout-paragraph-spacing", "18px"),
                ("font-size", "24px"),
                ("filter", "invert(0.25)"),
                ("box-shadow", "0px 2px 4px rgb(0, 0, 0)"),
            ] { assert_eq!(values[key], value, "stable committed readback for {key}"); }
            assert_eq!(values[&format!("--desegnos-inspected-colour-{palette_id}")], "rgb(10, 20, 30)");
            assert_eq!(baseline.containers[&element].outer[0].width, 600.0);
        }
        assert!(cef.property_preview_readback(project, 8, (page, size), element).is_none());
        assert!(cef.property_preview_readback(Uuid::new_v4(), 7, (page, size), element).is_none());
        assert!(cef.property_preview_readback(project, 7, (page, Uuid::new_v4()), element).is_none());
        assert!(cef.property_preview_readback(project, 7, (page, size), Uuid::new_v4()).is_none());

        // DES-325 post-commit transition: while revision 8 is compiling/re-inspecting on the same
        // project/artboard, strict mutation accessors remain None, while committed_presentation_readback
        // prevents sidebar controls/CSS fallbacks from blinking until live rev 8 arrives.
        assert!(cef.inspected_containers((page, size), element, 8).is_none());
        let post_commit = cef.committed_presentation_readback(project, (page, size), element).unwrap();
        assert_eq!(post_commit.styles[&element]["border-top-left-radius"], "8px 12px");
        assert_eq!(post_commit.containers[&element].outer[0].width, 600.0);
        assert!(cef.committed_presentation_readback(Uuid::new_v4(), (page, size), element).is_none());
        assert!(cef.committed_presentation_readback(project, (page, Uuid::new_v4()), element).is_none());
        assert!(cef.committed_presentation_readback(project, (page, size), Uuid::new_v4()).is_none());

        // Alternative switch to Staging keeps the same project/page/size/revision/element.
        cef.invalidate_document();
        assert!(cef.property_preview_readback(project, 7, (page, size), element).is_none());
        assert!(cef.committed_presentation_readback(project, (page, size), element).is_none());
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
    fn des325_inspected_style_emits_four_side_border_measurements() {
        let id = Uuid::new_v4();
        let mut dashed = inspected_style_with_opacity(id, "1");
        dashed.border_top_style = "dashed".into();
        dashed.border_top_width = "8px".into();
        dashed.border_top_color = "rgb(210, 210, 210)".into();
        dashed.border_right_style = "dashed".into();
        dashed.border_right_width = "8px".into();
        dashed.border_right_color = "rgb(210, 210, 210)".into();
        dashed.border_bottom_style = "dashed".into();
        dashed.border_bottom_width = "8px".into();
        dashed.border_bottom_color = "rgb(210, 210, 210)".into();
        dashed.border_left_style = "dashed".into();
        dashed.border_left_width = "8px".into();
        dashed.border_left_color = "rgb(210, 210, 210)".into();
        let decls = dashed.to_declarations();
        assert_eq!(decls.get("border-style").map(String::as_str), Some("dashed"));
        assert_eq!(decls.get("border-width").map(String::as_str), Some("8px"));
        assert_eq!(decls.get("border-top-style").map(String::as_str), Some("dashed"));
        assert_eq!(decls.get("border-bottom-style").map(String::as_str), Some("dashed"));

        // Mixed per-side borders (solid top, dashed bottom, none left/right) must emit
        // distinct per-side styles and omit the uniform `border-style` summary.
        let mut mixed = inspected_style_with_opacity(id, "1");
        mixed.border_top_style = "solid".into();
        mixed.border_top_width = "4px".into();
        mixed.border_top_color = "rgb(0, 0, 0)".into();
        mixed.border_right_style = "none".into();
        mixed.border_right_width = "0px".into();
        mixed.border_bottom_style = "dashed".into();
        mixed.border_bottom_width = "4px".into();
        mixed.border_bottom_color = "rgb(0, 0, 0)".into();
        mixed.border_left_style = "none".into();
        mixed.border_left_width = "0px".into();
        let mixed_decls = mixed.to_declarations();
        assert_eq!(mixed_decls.get("border-top-style").map(String::as_str), Some("solid"));
        assert_eq!(mixed_decls.get("border-bottom-style").map(String::as_str), Some("dashed"));
        assert!(!mixed_decls.contains_key("border-style"), "mixed borders must not claim a single border-style");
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
            preview: 0, play_session:None,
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
        before.pages[0].sizes[0].legacy_elements_mut().push(el.clone());

        let mut after = before.clone();
        after.revision += 1;
        el.rect = Rect {
            x: 185.,
            y: 160.,
            width: 310.,
            height: 115.,
        };
        after.pages[0].sizes[0].legacy_elements_mut()[0] = el;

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
    fn mask_packet_keeps_transform_shift_and_absolute_containing_origin_separate(){
        use super::apply_live_quads;
        use std::collections::BTreeMap;
        let id=Uuid::new_v4();let key=(Uuid::new_v4(),Uuid::new_v4());
        let artwork=Rect{x:1000.,y:500.,width:900.,height:650.};
        // Rotated box, own shift and a nonzero untagged containing block.
        let packet=vec![40.,20., 100.,200., 100.,240., 80.,240., 80.,200., 0.,1.,
            0.,1.,-1.,0.,0.5,0.5,1.,0.,0.,1., 30.,-10., 50.,60.];
        let mut quads=BTreeMap::new();
        assert!(apply_live_quads(&mut quads,key,artwork,BTreeMap::from([(id.to_string(),packet)]),&[]));
        let quad=quads[&key][&id];
        assert_eq!(quad.own_origin_shift,Some((30.,-10.)));
        assert_eq!(quad.containing_origin,Some((1050.,560.)));
        assert_eq!(quad.matrix[4]-quad.own_origin_shift.unwrap().0-quad.containing_origin.unwrap().0,20.);
        assert_eq!(quad.matrix[5]-quad.own_origin_shift.unwrap().1-quad.containing_origin.unwrap().1,150.);
    }

    #[test]
    fn document_release_projects_group_and_child_until_the_dom_reports_new_bounds() {
        use crate::app::scene_quad::{PickEligibility, SceneQuad};
        let parent = Uuid::new_v4();
        let child = Uuid::new_v4();
        let other = Uuid::new_v4();
        let artboard = (Uuid::new_v4(), Uuid::new_v4());
        let code = desegnos_core::SharedPageCode::new(desegnos_core::PageCode {
            html: format!("<main data-d='{parent}'><span data-d='{child}'></span></main><aside data-d='{other}'></aside>"),
            ..Default::default()
        });
        let index = code.layer_index().unwrap();
        let root = Rect { x:30., y:40., width:250., height:90. };
        let kid = Rect { x:65., y:55., width:125., height:30. };
        let untouched = Rect { x:300., y:420., width:60., height:40. };
        let bounds = std::collections::BTreeMap::from([(parent, root), (child, kid), (other, untouched)]);
        let mut cef = CefCanvas::default();
        cef.live_rects.insert(artboard, bounds.clone());
        cef.last_known_live_rects.insert(artboard, bounds.clone());
        cef.live_quads.insert(artboard, bounds.into_iter().map(|(id, rect)| (
            id, SceneQuad::from_rect(rect, PickEligibility::Pickable, 0),
        )).collect());
        let before = Rect { x:0., y:0., width:root.width, height:root.height };
        cef.project_document_placements(artboard, &index, &[desegnos_core::DocumentPlacement {
            id:parent, before, after:Rect {x:85., y:-20., ..before},
        }]);
        assert_eq!(cef.live_rect(artboard,parent),Some(Rect {x:115.,y:20., ..root}));
        let child_after = Rect {x:150.,y:35., ..kid};
        assert_eq!(cef.live_quad(artboard,child).unwrap().aabb(),child_after);
        assert_eq!(cef.last_known_live_rects[&artboard][&child],child_after);
        assert_eq!(cef.live_rect(artboard,other),Some(untouched));
        cef.project_document_placements(artboard, &index, &[desegnos_core::DocumentPlacement {
            id:parent, before, after:Rect {x:5., y:0.,width:300.,height:120.},
        }]);
        assert_eq!(cef.live_rect(artboard,parent),Some(Rect {x:120.,y:20.,width:300.,height:120.}));
        assert_eq!(cef.live_unrotated_sizes[&artboard][&parent],(300.,120.));
        assert_eq!(cef.live_rect(artboard,child),Some(child_after),
            "Children are remeasured by the DOM after resize reflow");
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

    #[test]
    fn apply_cached_live_bounds_preserves_live_rects_and_hidden_in_dom_across_refresh() {
        let page = Uuid::new_v4();
        let size = Uuid::new_v4();
        let artboard = (page, size);
        let visible_id = Uuid::new_v4();
        let hidden_id = Uuid::new_v4();
        let mut cef = CefCanvas::default();
        let live_rect = Rect {
            x: 240.0,
            y: 120.0,
            width: 400.0,
            height: 300.0,
        };
        cef.live_rects
            .entry(artboard)
            .or_default()
            .insert(visible_id, live_rect);
        cef.hidden_in_dom
            .entry(artboard)
            .or_default()
            .insert(hidden_id);

        let make_hit = |id: Uuid| {
            let mut el = desegnos_core::empty_element(
                desegnos_core::ElementKind::Box,
                Rect {
                    x: 10.0,
                    y: 10.0,
                    width: 50.0,
                    height: 50.0,
                },
            );
            el.id = id;
            crate::app::Hit {
                page,
                size,
                index: 0,
                rect: el.rect,
                visual: None,
                element: crate::app::ElementHandle::owned(el),
                parent: None,
                painted: true,
                editable: true,
            }
        };
        let mut refreshed_hits = vec![make_hit(visible_id), make_hit(hidden_id)];
        cef.apply_cached_live_bounds(&mut refreshed_hits);
        assert_eq!(refreshed_hits[0].rect, live_rect);
        assert!(refreshed_hits[0].painted);
        assert!(!refreshed_hits[1].painted);
    }

    #[test]
    fn animation_bounds_reply_refusal_is_layer_and_artboard_scoped_and_clears() {
        let page=Uuid::new_v4();
        let size=Uuid::new_v4();
        let other=(page,Uuid::new_v4());
        let id=Uuid::new_v4();
        let peer=Uuid::new_v4();
        let key=(page,size);
        let payload=serde_json::json!({"token":"test","bounds":{},"animatedGeometry":[id.to_string(),"invalid"]});
        let reply:super::BoundsReply=serde_json::from_value(payload).unwrap();
        let mut cef=super::CefCanvas::default();
        assert!(super::CefCanvas::update_animated_geometry(&mut cef.animated_geometry,key,&reply.animated_geometry));
        assert!(cef.has_unmeasurable_animation(key,id));
        assert!(!cef.has_unmeasurable_animation(key,peer));
        assert!(!cef.has_unmeasurable_animation(other,id));
        assert!(!super::CefCanvas::update_animated_geometry(&mut cef.animated_geometry,key,&reply.animated_geometry));
        let settled:super::BoundsReply=serde_json::from_value(serde_json::json!({"token":"test","bounds":{}})).unwrap();
        assert!(super::CefCanvas::update_animated_geometry(&mut cef.animated_geometry,key,&settled.animated_geometry));
        assert!(!cef.has_unmeasurable_animation(key,id));
    }

    #[test]
    fn bounds_scope_rejects_stale_page_size_and_revision_replies() {
        let page_a = Uuid::new_v4();
        let page_b = Uuid::new_v4();
        let size_a = Uuid::new_v4();
        let size_b = Uuid::new_v4();
        let artboard = (page_a, size_a);
        assert!(super::bounds_scope_matches(
            artboard,
            7,
            Some(&page_a.to_string()),
            Some(&size_a.to_string()),
            Some(7),
        ));
        assert!(!super::bounds_scope_matches(
            artboard,
            7,
            Some(&page_b.to_string()),
            Some(&size_a.to_string()),
            Some(7),
        ));
        assert!(!super::bounds_scope_matches(
            artboard,
            7,
            Some(&page_a.to_string()),
            Some(&size_b.to_string()),
            Some(7),
        ));
        assert!(!super::bounds_scope_matches(
            artboard,
            7,
            Some(&page_a.to_string()),
            Some(&size_a.to_string()),
            Some(6),
        ));
    }

    #[test]
    fn apply_live_quads_records_world_corners_eligibility_and_drops_hidden() {
        let mut live_quads = std::collections::BTreeMap::new();
        let artboard = (Uuid::new_v4(), Uuid::new_v4());
        let artwork_world = Rect {
            x: 100.0,
            y: 50.0,
            width: 1200.0,
            height: 800.0,
        };
        let visible_id = Uuid::new_v4();
        let passive_id = Uuid::new_v4();
        let hidden_id = Uuid::new_v4();
        let mut quads = std::collections::BTreeMap::new();
        quads.insert(
            visible_id.to_string(),
            vec![
                200., 100., 10., 20., 210., 20., 210., 120., 10., 120., 0., 1.,
                1., 0., 0., 1., 0.5, 0.5, 1., 7.25, -3.5, 7.,
            ],
        );
        quads.insert(
            passive_id.to_string(),
            vec![50.0, 50.0, 0.0, 0.0, 50.0, 0.0, 50.0, 50.0, 0.0, 50.0, 1.0, 2.0],
        );
        quads.insert(
            hidden_id.to_string(),
            vec![40.0, 40.0, 0.0, 0.0, 40.0, 0.0, 40.0, 40.0, 0.0, 40.0, 0.0, 3.0],
        );
        assert!(super::apply_live_quads(
            &mut live_quads,
            artboard,
            artwork_world,
            quads,
            &[hidden_id.to_string()],
        ));
        let map = live_quads.get(&artboard).unwrap();
        let vis = map.get(&visible_id).unwrap();
        assert_eq!(vis.local_size, (200.0, 100.0));
        assert_eq!(vis.corners[0], (110.0, 70.0));
        assert_eq!(vis.corners[2], (310.0, 170.0));
        assert_eq!(vis.eligibility, crate::app::scene_quad::PickEligibility::Pickable);
        assert_eq!(vis.paint_rank, 1);
        assert!(vis.basis_exact);
        assert_eq!(vis.inner_origin_offset, Some((7.25, -3.5)));
        assert_eq!(vis.free_sibling_group, Some(7));
        let pas = map.get(&passive_id).unwrap();
        assert!(!pas.basis_exact);
        assert!(pas.inner_origin_offset.is_none());
        assert!(pas.free_sibling_group.is_none());
        assert_eq!(
            pas.eligibility,
            crate::app::scene_quad::PickEligibility::PassiveArtwork
        );
        assert!(!map.contains_key(&hidden_id));
    }

    #[test]
    fn eyedropper_samples_crop_at_its_world_offset_then_falls_back_to_the_overview() {
        let artwork = Rect {
            x: 20.,
            y: 30.,
            width: 4.,
            height: 4.,
        };
        let crop = Rect {
            x: 23.5,
            y: 32.,
            width: 1.,
            height: 0.5,
        };
        let frame = |width, bytes, crop| super::BrowserImage {
            artwork,
            crop,
            patches: Vec::new(),
            dimensions: [width as usize, 1],
            image: Arc::new(RenderImage::new([image::Frame::new(
                image::RgbaImage::from_raw(width, 1, bytes).unwrap(),
            )])),
        };
        let sample = |x, y| {
            super::sample_browser_hex(
                [
                    Some(frame(1, vec![30, 20, 10, 255], artwork)),
                    Some(frame(
                        4,
                        vec![68, 34, 17, 255, 15, 220, 55, 255, 8, 7, 6, 255, 9, 9, 9, 255],
                        crop,
                    )),
                ],
                x,
                y,
            )
        };
        assert_eq!(sample(23.6, 32.25).as_deref(), Some("#112244"));
        assert_eq!(sample(23.8, 32.25).as_deref(), Some("#37dc0f"));
        assert_eq!(sample(23.8, 32.5).as_deref(), Some("#0a141e"));
        assert_eq!(sample(24.1, 32.25), None, "Clip the crop to the artboard");
    }

    #[test]
    fn des335_eyedropper_reads_straight_translucent_bgra_without_double_unpremultiply() {
        let artwork = Rect { x: 0., y: 0., width: 2., height: 1. };
        // Straight BGRA from canvas_worker: pixel 0 is #f2e9cf at 54% alpha (138), pixel 1 is transparent (0).
        let frame = super::BrowserImage {
            artwork,
            crop: artwork,
            patches: Vec::new(),
            dimensions: [2, 1],
            image: Arc::new(RenderImage::new([image::Frame::new(
                image::RgbaImage::from_raw(2, 1, vec![207, 233, 242, 138, 0, 0, 0, 0]).unwrap(),
            )])),
        };
        assert_eq!(
            super::sample_browser_frame_hex(&frame, 0.25, 0.5).as_deref(),
            Some("#f2e9cf")
        );
        assert_eq!(super::sample_browser_frame_hex(&frame, 1.25, 0.5), None);
    }
}
