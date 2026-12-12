use super::canvas_worker::{self, Asset, Event, Paint, Viewport, Worker};
use super::*;
use super::code_drawer::DomScope;
use desegnos_core::{CanvasDocument, EditorCanvasCompiler};

const HOST: &str = "/__editor_canvas__";
const BRIDGE: &str = "/__editor_bridge__.js";
const RESIZE_QUIET: Duration = Duration::from_millis(72);
// A drag needs geometry promptly; a still click can wait for the actual DOM
// even when a large OSR paint is already in flight.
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
    layout: Layout,
    crop_world: Rect,
    artboard: Artboard,
}

impl DisplayFrame {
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
    visible: bool,
    dark: bool,
    hover_inside: bool,
    pressed: u32,
    draft: Option<Value>,
    held_revision: Option<u64>,
    background: String,
    pick: Option<Pick>,
}

struct Pick {
    request: u64,
    event: MouseDownEvent,
    sent: Instant,
    moved: bool,
    release: Option<MouseUpEvent>,
}

impl Pick {
    fn moved_past_slop(&self, position: Point<Pixels>) -> bool {
        let delta = position - self.event.position;
        f64::from(delta.x).abs() + f64::from(delta.y).abs() > 2.
    }

    fn movement(&mut self, event: &MouseMoveEvent) {
        if self.release.is_none() && event.dragging() {
            self.moved |= self.moved_past_slop(event.position);
        }
    }

    fn defer_release(&mut self, event: &MouseUpEvent) -> bool {
        if event.button != MouseButton::Left
            || self.release.is_some()
            || self.moved
            || self.moved_past_slop(event.position)
        {
            return false;
        }
        self.release = Some(event.clone());
        true
    }

    fn needs_fallback(&self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.sent);
        elapsed >= CLICK_PICK_WAIT || self.moved && elapsed >= DRAG_PICK_WAIT
    }
}

#[derive(serde::Deserialize)]
struct HitReply {
    token: String,
    request: u64,
    ids: Vec<String>,
}

#[derive(serde::Deserialize)]
struct HighlightReply {
    token: String,
    highlight: u64,
    rects: Vec<[f64; 4]>,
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
    resize_timer: Option<Uuid>,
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

fn assets(reply: &DocumentReply, nonce: &str, placement: [f64; 5], background: &str) -> Vec<Asset> {
    let bg =
        if background.starts_with('#') && background[1..].chars().all(|c| c.is_ascii_hexdigit()) {
            background
        } else {
            "#ffffff"
        };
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

impl Pane {
    fn clear_images(&mut self, window: &mut Window) {
        for frame in [self.overview.take(), self.image.take()]
            .into_iter()
            .flatten()
        {
            let _ = window.drop_image(frame.image);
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

    fn patch(&mut self, next: DocumentReply) {
        let current = &self.doc.doc;
        let html_changed = next.doc.html != current.html || next.doc.assets != current.assets;
        let script = next.doc.patch_script(next.key.page);
        let script_changed = script != current.patch_script(next.key.page);
        let css_changed = next.doc.css != current.css;
        if css_changed || html_changed || script_changed {
            self.worker.files(assets(
                &next,
                &self.nonce,
                self.active_view.layout.placement(),
                &self.background,
            ));
            let clear_draft = self.held_revision.take().is_some();
            self.worker.script(format!(
                "window.patchCanvas({},{},{},{clear_draft},{script_changed})",
                css_changed
                    .then(|| json!(&next.doc.css))
                    .unwrap_or(Value::Null),
                (html_changed || script_changed)
                    .then(|| json!(&next.doc.html))
                    .unwrap_or(Value::Null),
                (html_changed || script_changed)
                    .then(|| json!(script))
                    .unwrap_or(Value::Null)
            ));
            if clear_draft {
                self.draft = None;
            }
        }
        self.doc = next;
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

    pub(super) fn close(&mut self, window: &mut Window) -> bool {
        let had_pane = self.pane.is_some();
        if let Some(mut pane) = self.pane.take() {
            pane.clear_images(window);
            self.retire_pane(pane);
        }
        self.requested = None;
        self.reply = None;
        self.compile = None;
        self.compiler = EditorCanvasCompiler::default();
        self.failed = None;
        self.resize_timer = None;
        had_pane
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
            pane.worker.set_active(active);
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
            pane.visible = false;
            pane.clear_pointer();
            pane.pick = None;
        }
    }

    pub(super) fn images(&self) -> [Option<canvas_tiles::BrowserImage>; 2] {
        let Some(pane) = self.pane.as_ref().filter(|p| p.visible && p.loaded) else {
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
            let Some(frame) = frame else {
                return None;
            };
            frame
                .as_ref()
                .filter(|frame| frame.matches(pane.artboard, pane.artwork_world))
                .map(|frame| canvas_tiles::BrowserImage {
                    image: frame.image.clone(),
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
        let project = self.canvas_project();
        let Some((page, size)) = self.active_layout_in(project) else {
            self.cef_canvas.close(window);
            return None;
        };
        if page.output != OutputType::Webpage {
            if self.cef_canvas.requested.is_some() {
                self.cef_canvas.close(window);
            }
            return None;
        }
        let key = DocumentKey {
            project: project.id,
            page: page.id,
            size: size.id,
            revision: project.revision,
            preview: if self.display_project.is_some() {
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
        let blocked = self.preview_open() || self.width_preview.is_some() || self.eyedropper.is_some();
        let new_scene = self
            .cef_canvas
            .requested
            .is_some_and(|previous| previous.project != key.project);
        let compile = (new_scene
            || (self.cef_canvas.requested != Some(key) && self.cef_canvas.compile.is_none()))
        .then(|| project.clone());
        if !self.cef_accepts_input()
            && let Some(pane) = &mut self.cef_canvas.pane
        {
            pane.clear_pointer();
            pane.pick = None;
        }
        if new_scene {
            self.cef_canvas.close(window);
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
        let needs_draft = self.drag.is_some()
            || self.artwork_drag.is_some()
            || self.web_preview_css.is_some()
            || self
                .cef_canvas
                .pane
                .as_ref()
                .is_some_and(|pane| pane.draft.is_some());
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
        if reply
            .as_ref()
            .zip(state.pane.as_ref())
            .is_some_and(|(reply, pane)| {
                reply.key.layout() != pane.doc.key.layout() || reply.path != pane.doc.path
            })
        {
            if let Some(mut old) = state.pane.take() {
                old.clear_images(window);
                state.retire_pane(old);
            }
        }
        if let Some(pane) = state.pane.as_mut() {
            if let Some(reply) = reply {
                if pane.loaded {
                    pane.patch(reply);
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
                if !overlay.draft.is_empty() {
                    pane.held_revision = Some(key.revision);
                }
                let keep = overlay.draft.is_empty()
                    && pane.held_revision == Some(key.revision)
                    && committing;
                if !keep {
                    let active = !overlay.draft.is_empty() || overlay.preview_css.is_some();
                    let value = active
                        .then(|| json!({"draft":overlay.draft,"preview_css":overlay.preview_css}));
                    if value != pane.draft {
                        pane.worker.script(format!(
                            "window.overlayCanvas({})",
                            value
                                .as_ref()
                                .cloned()
                                .unwrap_or_else(|| json!({"draft":[],"preview_css":null}))
                        ));
                        pane.draft = value;
                    }
                }
            }
            pane.visible = true;
            return (pane.loaded && artwork.is_some()).then_some(artboard);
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
        let (worker, inbox) = match Worker::start(&binary, layout.viewport, dark, active) {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("Could not start CEF canvas: {err}");
                state.failed = Some(key.layout());
                return None;
            }
        };
        worker.files(assets(&reply, &nonce, layout.placement(), &background));
        worker.send(json!({"cmd":"load","url":format!("{}{HOST}",CanvasDocument::ORIGIN)}));
        state.pane = Some(Pane {
            session,
            nonce,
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
            visible: true,
            dark,
            hover_inside: false,
            pressed: 0,
            draft: None,
            held_revision: None,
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
            .filter(|_| self.wants_code_dom(window))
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

    fn receive_cef(
        &mut self,
        session: Uuid,
        events: VecDeque<Event>,
        paint: Option<Paint>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(pane) = self
            .cef_canvas
            .pane
            .as_mut()
            .filter(|p| p.session == session)
        else {
            return false;
        };
        let mut changed = false;
        let mut hit = None;
        for event in events {
            match event {
                Event::Ready => {}
                Event::Error(message) => eprintln!("CEF canvas: {message}"),
                Event::Ipc(message) => {
                    if message == pane.nonce {
                        pane.loaded = true;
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
                    } else if message.len() <= 2048
                        && let Ok(reply) = serde_json::from_str::<HitReply>(&message)
                        && reply.token == pane.nonce
                    {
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
                            hit = Some(reply.ids);
                        }
                    }
                }
            }
        }
        if let Some(paint) = paint {
            let view = pane.pending_view.unwrap_or(pane.active_view);
            if coherent_paint(
                view.generation,
                view.layout.viewport,
                paint.generation,
                paint.dimensions,
            ) {
                let reflow = pane.pending_view.take().is_some();
                pane.active_view = view;
                let frame = DisplayFrame {
                    image: paint.image,
                    layout: view.layout,
                    crop_world: view.layout.crop_world(),
                    artboard: view.artboard,
                };
                let retired =
                    store_display_frame(&mut pane.image, &mut pane.overview, frame, view.warmup);
                for old in retired.into_iter().flatten() {
                    window.on_next_frame(move |window, _| {
                        let _ = window.drop_image(old.image);
                    });
                }
                let cursor = window.mouse_position();
                let (left, top, right, bottom) = self.canvas_bounds.get();
                if reflow
                    && self.tool == "select"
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
                changed |= pane.loaded;
            }
        }
        if let Some(ids) = hit {
            self.finish_cef_pick(Some(ids), window, cx);
        }
        if changed {
            cx.notify();
        }
        true
    }

    fn cef_accepts_input(&self) -> bool {
        self.tool == "select"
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
    ) {
        let interactive = self.cef_accepts_input();
        if let Some(pane) = &mut self.cef_canvas.pane {
            if interactive {
                pane.pointer(self.camera, e.position, e.modifiers, None);
                if let Some(pick) = &mut pane.pick {
                    pick.movement(e);
                    if pick.needs_fallback(Instant::now()) {
                        self.finish_cef_pick(None, window, cx);
                    }
                }
            } else {
                pane.clear_pointer();
            }
        }
    }

    /// Forward the live pointer release immediately. For a stationary click,
    /// defer only the editor's selection until its DOM result arrives.
    pub(super) fn cef_mouse_up(
        &mut self,
        e: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.cef_accepts_input() {
            if let Some(pane) = &mut self.cef_canvas.pane {
                pane.pick = None;
                pane.clear_pointer();
            }
            return false;
        }
        let Some(pane) = &mut self.cef_canvas.pane else {
            return false;
        };
        pane.pointer(
            self.camera,
            e.position,
            e.modifiers,
            Some((e.button, true, e.click_count)),
        );
        if e.button != MouseButton::Left {
            return false;
        }
        if pane.pick.as_mut().is_some_and(|pick| pick.defer_release(e)) {
            return true;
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
        let Some(pane) = self
            .cef_canvas
            .pane
            .as_mut()
            .filter(|p| p.loaded && p.visible)
        else {
            return false;
        };
        let Some([x, y]) = pane.input_layout().and_then(|layout| {
            // Chromium receives physical pointer motion in the crop, but DOM
            // picks use iframe coordinates so a pending placement cannot
            // reinterpret them under a different crop origin.
            layout.viewport_point(self.camera, e.position)?;
            layout.document_point(self.camera, e.position)
        }) else {
            return false;
        };
        pane.worker.send(json!({"cmd":"focus","focused":true}));
        pane.pointer(
            self.camera,
            e.position,
            e.modifiers,
            Some((e.button, false, e.click_count)),
        );
        self.cef_canvas.request += 1;
        let request = self.cef_canvas.request;
        pane.pick = Some(Pick {
            request,
            event: e.clone(),
            sent: Instant::now(),
            moved: false,
            release: None,
        });
        pane.worker
            .script(format!("window.pickCanvas({request},{x},{y})"));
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
        ids: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let interactive = self.cef_accepts_input();
        let Some(pane) = &mut self.cef_canvas.pane else {
            return;
        };
        let Some(pick) = pane.pick.take() else { return };
        if !interactive {
            pane.clear_pointer();
            return;
        }
        let (page, size) = pane.artboard;
        let hit = ids.map(|ids| {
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
        self.down_at(&pick.event, hit, window, cx);
        if let Some(release) = pick.release {
            self.finish_canvas_mouse_up(&release, window, cx);
        }
    }

    pub(super) fn cef_key(&self, key: &Keystroke, up: bool, window: &Window) {
        if !self.focus.is_focused(window)
            || !self.cef_accepts_input()
            || key.modifiers.control
            || key.modifiers.platform
        {
            return;
        }
        let Some(pane) = self
            .cef_canvas
            .pane
            .as_ref()
            .filter(|p| p.loaded && p.visible && p.hover_inside)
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
            text if text.len() == 1 => i32::from(text.as_bytes()[0].to_ascii_uppercase()),
            _ => return,
        };
        let modifiers = cef_modifiers(key.modifiers);
        pane.worker.send(json!({"cmd":"key","kind":if up {"up"} else {"down"},"code":code,"modifiers":modifiers}));
        if !up && let Some(text) = &key.key_char {
            for character in text.encode_utf16() {
                pane.worker
                    .send(json!({"cmd":"key","kind":"char","code":character,
                    "character":character,"modifiers":modifiers}));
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
        Artboard, CLICK_PICK_WAIT, DRAG_PICK_WAIT, DisplayFrame, Layout, MAX_OSR_PIXELS, Pick,
        Rect, Viewport, coherent_paint, store_display_frame,
    };
    use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, RenderImage, point, px};
    use std::{sync::Arc, time::Instant};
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
            moved: false,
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
    fn moving_pick_falls_back_at_drag_deadline_without_delaying_release() {
        let start = point(px(12.), px(46.));
        let sent = Instant::now();
        let mut pick = Pick {
            request: 1,
            event: MouseDownEvent { button: MouseButton::Left, position: start, ..Default::default() },
            sent,
            moved: false,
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
}
