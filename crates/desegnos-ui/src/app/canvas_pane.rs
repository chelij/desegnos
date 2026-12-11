use super::*;
use std::borrow::Cow;
use std::sync::{Arc, RwLock};

use wry::http::{Method, Response, StatusCode, Uri};

use desegnos_core::{CanvasDocument, EditorCanvasCompiler};
use super::canvas_overlay::Overlay;

fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let h = hex.trim().strip_prefix('#')?;
    if h.len() == 3 {
        let r = u8::from_str_radix(&h[0..1], 16).ok()?;
        let g = u8::from_str_radix(&h[1..2], 16).ok()?;
        let b = u8::from_str_radix(&h[2..3], 16).ok()?;
        return Some((r * 17, g * 17, b * 17));
    }
    if h.len() >= 6 {
        let r = u8::from_str_radix(&h[0..2], 16).ok()?;
        let g = u8::from_str_radix(&h[2..4], 16).ok()?;
        let b = u8::from_str_radix(&h[4..6], 16).ok()?;
        return Some((r, g, b));
    }
    None
}

const SCHEME: &str = CanvasDocument::SCHEME;
const ORIGIN: &str = CanvasDocument::ORIGIN;
const HOST: &str = "/__editor_canvas__";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DocumentKey {
    project: Uuid,
    page: Uuid,
    revision: u64,
    preview: u64,
}

struct DocumentReply {
    key: DocumentKey,
    path: String,
    document: CanvasDocument,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    // Keep the browser backing surface fixed as the artwork crosses a canvas edge.
    host: [i32; 4],
    viewport: [i32; 4],
    artwork: Rect,
    zoom: f64,
    scale: f64,
}

impl Layout {
    fn bounds(self) -> wry::Rect {
        let [left, top, width, height] = self.host;
        wry::Rect {
            position: wry::dpi::LogicalPosition::new(left, top).into(),
            size: wry::dpi::LogicalSize::new(width, height).into(),
        }
    }

    fn origin(self) -> [f64; 2] {
        [f64::from(self.host[0]) / self.scale, f64::from(self.host[1]) / self.scale]
    }

    fn placement(self) -> [f64; 5] {
        let [left, top, ..] = self.host;
        let Rect { x, y, width, height } = self.artwork;
        [
            (x * self.scale).round() - f64::from(left),
            (y * self.scale).round() - f64::from(top),
            (width / self.zoom).round(),
            (height / self.zoom).round(),
            self.zoom * self.scale,
        ]
    }

    fn cutout(self, bounds: &[Bounds<Pixels>], native_input: bool) -> browser::CanvasCutout {
        let [origin_x, origin_y, ..] = self.host;
        let [x, y, width, height] = self.viewport;
        let scale = self.scale;
        let l = (f64::from(x) * scale).round() as i32 - origin_x;
        let t = (f64::from(y) * scale).round() as i32 - origin_y;
        let r = (f64::from(x + width) * scale).round() as i32 - origin_x;
        let b = (f64::from(y + height) * scale).round() as i32 - origin_y;
        let rects = bounds.iter().filter_map(|rect| {
            let left = ((f64::from(rect.left()) * scale).floor() as i32 - origin_x).max(l);
            let top = ((f64::from(rect.top()) * scale).floor() as i32 - origin_y).max(t);
            let right = ((f64::from(rect.right()) * scale).ceil() as i32 - origin_x).min(r);
            let bottom = ((f64::from(rect.bottom()) * scale).ceil() as i32 - origin_y).min(b);
            (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
        }).collect();
        browser::CanvasCutout {
            position: [origin_x, origin_y],
            clip: [l, t, r - l, b - t],
            rects,
            native_input,
        }
    }

    fn local_point(self, position: Point<Pixels>) -> Option<(f64, f64)> {
        let [left, top, width, height] = self.viewport;
        let x = f64::from(position.x) - f64::from(left);
        let y = f64::from(position.y) - f64::from(top);
        let [host_left, host_top] = self.origin();
        (x >= 0. && x < f64::from(width) && y >= 0. && y < f64::from(height)).then_some((
            (f64::from(position.x) - host_left) * self.scale,
            (f64::from(position.y) - host_top) * self.scale,
        ))
    }

    fn ruler_at(self, _position: Point<Pixels>) -> Option<usize> {
        None
    }

    fn clipped(
        [left, top, right, bottom]: [i32; 4],
        artwork: Rect,
        zoom: f64,
        scale: f64,
    ) -> Option<Self> {
        let screen_px = |value: f64| (value * scale).round() as i32;
        let pin = |edge: i32, span: i32, start: i32, length: i32| {
            if length <= span || start >= edge {
                start
            } else if start + length <= edge + span {
                start + length - span
            } else {
                edge
            }
        };
        let width = screen_px(f64::from(right - left)).max(1);
        let height = screen_px(f64::from(bottom - top)).max(1);
        // Follow a visible page edge with the native window. Across the middle
        // of an oversized page, the window stays inside the editor viewport.
        let host = [
            pin(screen_px(f64::from(left)), width, screen_px(artwork.x), screen_px(artwork.width)),
            pin(screen_px(f64::from(top)), height, screen_px(artwork.y), screen_px(artwork.height)),
            width,
            height,
        ];
        let x = left.max(artwork.x.ceil() as i32);
        let y = top.max(artwork.y.ceil() as i32);
        let right = right.min((artwork.x + artwork.width).floor() as i32);
        let bottom = bottom.min((artwork.y + artwork.height).floor() as i32);
        (right > x && bottom > y).then_some(Self {
            host,
            viewport: [x, y, right - x, bottom - y],
            artwork,
            zoom,
            scale,
        })
    }
}

pub(super) struct CanvasPane {
    browser: browser::BrowserView,
    current: DocumentKey,
    path: String,
    files: Arc<RwLock<CanvasDocument>>,
    ready: Rc<Cell<bool>>,
    visible: bool,
    layout: Option<Layout>,
    origin: Rc<Cell<(f64, f64, f64)>>,
    context_menu_open: Rc<Cell<bool>>,
    cutout: Option<browser::CanvasCutout>,
    artboard: Option<(Uuid, Uuid)>,
    overlay: Option<Overlay>,
    held_revision: Option<u64>,
    hits: Rc<RefCell<Option<HitReply>>>,
}

impl CanvasPane {
    fn open(
        reply: DocumentReply,
        layout: Layout,
        reply_bg: Option<&str>,
        dark: bool,
        window: &Window,
        wake: Rc<Cell<bool>>,
        input: Rc<RefCell<Vec<PlatformInput>>>,
        app_wake: Rc<WakeSignal>,
    ) -> wry::Result<Self> {
        let DocumentReply {
            key,
            path,
            document,
        } = reply;
        let files = Arc::new(RwLock::new(document));
        let served_files = files.clone();
        let token = Uuid::new_v4().to_string();
        let served_path = path.clone();
        let page_path = format!("/{path}");
        let page_url = format!("{ORIGIN}{page_path}");
        let host_url = format!("{ORIGIN}{HOST}");
        let page = json!(page_url);
        let secret = json!(token);
        let place = json!(layout.placement());
        let bg_hex = reply_bg.unwrap_or("#1e1e1e");
        let host = format!(
            r#"<!doctype html><meta charset="utf-8"><title>Canvas</title>
<style>
html,body{{margin:0;overflow:hidden;background:{bg_hex}}}
iframe{{position:absolute;left:0;top:0;border:0;transform-origin:top left;background:{bg_hex}}}
canvas{{position:absolute;inset:0;width:100%;height:100%;pointer-events:none}}
</style>
<iframe sandbox="allow-scripts" title="Canvas page"></iframe><canvas aria-hidden="true"></canvas>
<script>window.startCanvasHost({secret},{page},{place});</script>"#
        );
        let ready = Rc::new(Cell::new(false));
        let loaded = ready.clone();
        let wake_ready = wake.clone();
        let hits = Rc::new(RefCell::new(None));
        let hit_reply = hits.clone();
        let ipc_wake = app_wake.clone();
        let nav_host = host_url.clone();
        let (br, bg_g, bb) = parse_hex_rgb(bg_hex).unwrap_or((30, 30, 30));
        let builder = wry::WebViewBuilder::new()
            .with_incognito(true)
            .with_visible(false)
            .with_background_color((br, bg_g, bb, 255))
            .with_bounds(layout.bounds())
            .with_url(host_url)
            .with_initialization_script_for_main_only(include_str!("canvas_pane.js"), false)
            .with_custom_protocol(SCHEME.into(), move |_, request| {
                serve(request.method(), request.uri(), &served_path, &host, &served_files)
            })
            .with_navigation_handler(move |url| {
                url == nav_host || url == "about:blank" || url.starts_with(&format!("{ORIGIN}/"))
            })
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_ipc_handler(move |request| {
                if request.body() == &token {
                    if !loaded.replace(true) {
                        wake_ready.set(true);
                        ipc_wake.signal();
                    }
                } else if request.body().len() <= 2048
                    && let Ok(reply) = serde_json::from_str::<HitReply>(request.body())
                    && reply.token == token
                {
                    *hit_reply.borrow_mut() = Some(reply);
                    ipc_wake.signal();
                }
            });
        let browser = browser::BrowserView::build_embedded(window, builder)?;
        browser.ensure_opaque_backing(dark);
        let origin = Rc::new(Cell::new((0., 0., layout.scale)));
        let context_menu_open = Rc::new(Cell::new(false));
        browser.connect_canvas_input(origin.clone(), input, context_menu_open.clone(), app_wake.clone());
        Ok(Self {
            browser,
            current: key,
            path,
            files,
            ready,
            visible: false,
            layout: None,
            origin,
            context_menu_open,
            cutout: None,
            artboard: None,
            overlay: None,
            held_revision: None,
            hits,
        })
    }

    fn patch(&mut self, reply: DocumentReply) -> wry::Result<()> {
        let mut previous = self.files.write().expect("canvas files");
        let next = reply.document;
        let html_changed = next.html != previous.html || next.assets != previous.assets;
        let script = next.patch_script(reply.key.page);
        let js_changed = script != previous.patch_script(reply.key.page);
        // Publish assets before the browser can request them through the patched markup.
        let css = (next.css != previous.css)
            .then(|| json!(&next.css))
            .unwrap_or(Value::Null);
        let html = (html_changed || js_changed)
            .then(|| json!(&next.html))
            .unwrap_or(Value::Null);
        let js = (html_changed || js_changed)
            .then(|| json!(&script))
            .unwrap_or(Value::Null);
        *previous = next;
        drop(previous);
        if !css.is_null() || !html.is_null() {
            let clear_draft = self.held_revision.is_some();
            self.browser.evaluate(&format!(
                "window.patchCanvas({css},{html},{js},{clear_draft},{js_changed})"
            ))?;
            if clear_draft {
                self.overlay = None;
                self.held_revision = None;
            }
        }
        self.current = reply.key;
        Ok(())
    }

    fn show(&mut self, layout: Layout) {
        if !self.visible {
            let [left, top] = layout.origin();
            self.origin.set((left, top, layout.scale));
            let _ = self.browser.set_bounds(layout.bounds());
            let _ = self
                .browser
                .evaluate(&format!("window.placeCanvas(...{})", json!(layout.placement())));
            if !self.apply_cutout(layout.cutout(&[], false)) || self.browser.set_visible(true).is_err() {
                return;
            }
            self.visible = true;
            self.layout = None;
        }
        if self.layout != Some(layout) {
            let [left, top] = layout.origin();
            self.origin.set((left, top, layout.scale));
            let bounds = layout.bounds();
            let bounds_changed = self.layout.is_none_or(|previous| previous.bounds().size != bounds.size);
            if (bounds_changed && self.browser.set_bounds(bounds).is_err())
                || (self.layout.is_none_or(|previous| previous.placement() != layout.placement())
                    && self.browser
                        .evaluate(&format!("window.placeCanvas(...{})", json!(layout.placement())))
                        .is_err())
            {
                self.hide();
                return;
            }
            self.layout = Some(layout);
        }
    }

    fn apply_cutout(&mut self, cutout: browser::CanvasCutout) -> bool {
        if self.cutout.as_ref() == Some(&cutout) {
            return true;
        }
        if self.browser.set_canvas_cutout(Some(&cutout), self.cutout.as_ref()).is_err() {
            self.hide();
            let _ = self.browser.set_canvas_cutout(None, Some(&cutout));
            self.cutout = None;
            return false;
        }
        self.cutout = Some(cutout);
        true
    }

    fn pick(&self, request: u64, position: Point<Pixels>) -> bool {
        if !self.visible || !self.ready.get() {
            return false;
        }
        let Some((x, y)) = self.layout.and_then(|layout| layout.local_point(position)) else {
            return false;
        };
        self.browser
            .evaluate(&format!("window.pickCanvas({request},{x},{y})"))
            .is_ok()
    }

    fn draw_overlay(&mut self, mut overlay: Overlay, revision: u64, committing: bool) {
        if !overlay.draft.is_empty() {
            self.held_revision = Some(revision);
        } else if let Some(old) = self.overlay.as_ref()
            && self
                .held_revision
                .is_some_and(|held| self.current.revision == held)
            && (committing || revision != self.current.revision)
        {
            // Keep the last drawn geometry until the authoritative CSS/HTML is installed.
            overlay.draft.clone_from(&old.draft);
            overlay.selection = old.selection;
        } else {
            self.held_revision = None;
        }
        if self.overlay.as_ref() != Some(&overlay)
            && let Ok(serialized) = serde_json::to_string(&overlay)
            && self
                .browser
                .evaluate(&format!("window.overlayCanvas({serialized})"))
                .is_ok()
        {
            self.overlay = Some(overlay);
        }
    }

    pub(super) fn hide(&mut self) {
        if self.visible && self.browser.set_visible(false).is_ok() {
            self.visible = false;
        }
    }
}

fn serve(
    method: &Method,
    uri: &Uri,
    page: &str,
    host: &str,
    files: &RwLock<CanvasDocument>,
) -> Response<Cow<'static, [u8]>> {
    let response = Response::builder().header("Cache-Control", "no-store");
    let path = uri.path().trim_start_matches('/');
    let file = if method != Method::GET || uri.host() != Some("editor") {
        None
    } else if uri.path() == HOST {
        Some(host.as_bytes().to_vec())
    } else {
        files
            .read()
            .expect("canvas files")
            .file(page, path)
            .map(<[u8]>::to_vec)
    };
    let Some(file) = file else {
        return response
            .status(StatusCode::NOT_FOUND)
            .body(Cow::Borrowed(&[][..]))
            .unwrap();
    };
    let mime = if uri.path() == HOST {
        "text/html; charset=utf-8"
    } else {
        CanvasDocument::content_type(path)
    };
    response
        .header("Content-Type", mime)
        .header("X-Content-Type-Options", "nosniff")
        .header("Access-Control-Allow-Origin", "*")
        .header("Content-Security-Policy", CanvasDocument::CSP)
        .body(Cow::Owned(file))
        .unwrap()
}

#[derive(serde::Deserialize)]
struct HitReply {
    token: String,
    request: u64,
    ids: Vec<String>,
}

struct Pick {
    request: u64,
    started: Instant,
    event: PlatformInput,
    artboard: (Uuid, Uuid),
}

#[derive(Default)]
pub(super) struct CanvasState {
    pub(super) occluders: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    pane: Option<CanvasPane>,
    requested: Option<DocumentKey>,
    compiling: bool,
    compiler: EditorCanvasCompiler,
    reply: Option<DocumentReply>,
    wake: Rc<Cell<bool>>,
    input: Rc<RefCell<Vec<PlatformInput>>>,
    queued: VecDeque<PlatformInput>,
    wheel_until: Option<Instant>,
    pick: Option<Pick>,
    request: u64,
}

impl CanvasState {
    pub(super) fn close(&mut self) {
        self.pane = None;
        self.requested = None;
        self.reply = None;
        self.compiler = EditorCanvasCompiler::default();
        self.wake.set(false);
        self.input.borrow_mut().clear();
        self.queued.clear();
        self.pick = None;
        self.wheel_until = None;
    }

    pub(super) fn note_wheel_input(&mut self) {
        self.wheel_until = Some(Instant::now() + Duration::from_millis(72));
    }

    fn wheel_active(&self) -> bool {
        self.wheel_until.is_some_and(|until| until > Instant::now())
    }

    pub(super) fn needs_fast_input(&self) -> bool {
        self.pick.is_some() || self.wheel_active()
    }

    pub(super) fn visible_bounds(&self) -> Option<[i32; 4]> {
        self.pane
            .as_ref()
            .filter(|pane| pane.visible)?
            .layout
            .map(|layout| layout.viewport)
    }

    pub(super) fn can_preview(&self, drag: &Drag) -> bool {
        if drag.item.is_some()
            || drag.modifiers.alt
            || drag.origins.is_empty()
            || !drag.references.is_empty()
        {
            return false;
        }
        let Some(pane) = self.pane.as_ref().filter(|pane| pane.visible) else {
            return false;
        };
        let inside_or_resize = drag.resize.is_some()
            || pane
                .layout
                .and_then(|layout| {
                    layout.local_point(point(
                        drag.start.x + px(drag.dx as f32),
                        drag.start.y + px(drag.dy as f32),
                    ))
                })
                .is_some();
        inside_or_resize
            && drag
                .origins
                .iter()
                .all(|hit| pane.artboard == Some((hit.page, hit.size)))
    }

    pub(super) fn hide(&mut self) {
        if let Some(pane) = &mut self.pane {
            pane.hide();
        }
    }
}

fn next_canvas_event(queued: &mut VecDeque<PlatformInput>) -> Option<PlatformInput> {
    let mut event = queued.pop_front()?;
    loop {
        match (&mut event, queued.front()) {
            (PlatformInput::MouseMove(old), Some(PlatformInput::MouseMove(new)))
                if old.pressed_button == new.pressed_button && old.modifiers == new.modifiers =>
            {
                event = queued.pop_front().unwrap();
            }
            (PlatformInput::ScrollWheel(old), Some(PlatformInput::ScrollWheel(new)))
                if !old.modifiers.control
                    && old.modifiers == new.modifiers
                    && matches!(old.touch_phase, TouchPhase::Moved)
                    && matches!(new.touch_phase, TouchPhase::Moved) =>
            {
                // Reverse movement cancels the matching part of the previous delta.
                // GPUI's general coalesce intentionally discards earlier reversals.
                old.delta = ScrollDelta::Pixels(
                    old.delta.pixel_delta(px(20.)) + new.delta.pixel_delta(px(20.)),
                );
                old.position = new.position;
                queued.pop_front();
            }
            _ => return Some(event),
        }
    }
}

impl AppView {
    fn camera_input_mode(&self) -> bool {
        self.tool == "pan" || self.hold_pan || self.hold_zoom
            || self.drag.as_ref().is_some_and(|drag| drag.pan || drag.zoom)
    }

    pub(super) fn canvas_mask_layer(&self, cx: &Context<Self>) -> impl IntoElement {
        let occluders = self.canvas_web.occluders.clone();
        let entity = cx.entity().downgrade();
        // Camera-only tools don't need a DOM hit. Route their input straight
        // to GPUI's X11 window without an extra GTK polling round-trip.
        // Do not change the recipient midway through a drag.
        let camera_native_input = match &self.drag {
            Some(drag) if drag.pan || drag.zoom => self.canvas_web.pane.as_ref()
                .and_then(|pane| pane.cutout.as_ref())
                .is_some_and(|cutout| cutout.native_input),
            Some(_) => false,
            None => self.camera_input_mode(),
        };
        let native_input = camera_native_input || self.panel.is_some()
            || self.artwork_drag.is_some()
            || self.request_draft.is_some()
            || self.open_element_request.is_some()
            || self.modal.is_some()
            || self.palette_open
            || self.cache.contains_key("layer-menu")
            || self.tool_menu.is_some()
            || self.paste_choice.is_some()
            || self.choosing_file()
            || self.pending_recovery.is_some()
            || self.save_conflict.is_some();
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                // Deferred flyouts have also been laid out by the paint phase.
                let mut bounds = std::mem::take(&mut *occluders.borrow_mut());
                let marked = bounds.len();
                bounds.extend(window.deferred_occlusion_bounds());
                let native_input = native_input || bounds.len() > marked;
                let entity = entity.clone();
                window.defer(cx, move |_, cx| {
                    let _ = entity.update(cx, |app, _| {
                        let Some(pane) = app.canvas_web.pane.as_mut().filter(|pane| pane.visible) else {
                            return;
                        };
                        let Some(layout) = pane.layout else { return };
                        if !pane.apply_cutout(layout.cutout(&bounds, native_input)) {
                            pane.hide();
                        }
                    });
                });
            },
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn handle_canvas_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas_web.wake.replace(false) {
            cx.notify();
        }
        self.canvas_web
            .queued
            .extend(std::mem::take(&mut *self.canvas_web.input.borrow_mut()));
        let bypass_hover = self.camera_input_mode()
            || self.canvas_web.wheel_active()
            || self.canvas_web.queued.iter().any(|event| matches!(event, PlatformInput::ScrollWheel(_)));
        if let Some(pick) = self.canvas_web.pick.take().filter(|pick| {
            !matches!(&pick.event, PlatformInput::MouseMove(_))
                || (!bypass_hover && self.canvas_web.queued.iter()
                    .all(|event| matches!(event, PlatformInput::MouseMove(_))))
        }) {
            let reply = self.canvas_web.pane.as_ref().and_then(|pane| {
                pane.hits
                    .borrow_mut()
                    .take()
                    .filter(|reply| reply.request == pick.request)
            });
            if reply.is_none() && pick.started.elapsed() < Duration::from_millis(40) {
                self.canvas_web.pick = Some(pick);
                return;
            }
            let target = reply.map(|reply| {
                let (page, size) = pick.artboard;
                reply
                    .ids
                    .iter()
                    .filter_map(|id| Uuid::parse_str(id.strip_prefix("d-").unwrap_or(id)).ok())
                    .find_map(|id| {
                        self.hits
                            .iter()
                            .any(|hit| {
                                hit.page == page
                                    && hit.size == size
                                    && hit.element.id == id
                                    && hit.editable
                            })
                            .then_some((page, id, size))
                    })
            });
            self.canvas_input(pick.event, target, window, cx);
        }
        while let Some(event) = next_canvas_event(&mut self.canvas_web.queued) {
            if self.guide_drag.iter().any(Option::is_some) {
                self.canvas_input(event, None, window, cx);
                continue;
            }
            if let PlatformInput::MouseDown(e) = &event
                && e.button == MouseButton::Left
                && self.show_rulers
                && !self.presenting()
                && !self.hold_pan
                && !self.hold_zoom
            {
                let (x, y) = transform::camera_world(self.camera, e.position);
                let tolerance = 3. / self.camera[2];
                if let Some(guide) = self.user_guides.iter().rev().find(|guide| {
                    let coordinate = if guide.horizontal { y } else { x };
                    (guide.position - coordinate).abs() <= tolerance
                }) {
                    self.grab_guide(guide.id, guide.horizontal, e.click_count);
                    window.focus(&self.focus);
                    cx.notify();
                    continue;
                }
            }
            if self.guide_input(&event, window, cx) {
                continue;
            }
            let position = match &event {
                PlatformInput::MouseDown(e)
                    if e.button == MouseButton::Left && !self.camera_input_mode() => Some(e.position),
                PlatformInput::MouseUp(e)
                    if e.button == MouseButton::Left && self.drag.as_ref().is_some_and(|drag| !drag.pan && !drag.zoom) =>
                {
                    Some(e.position)
                }
                PlatformInput::MouseMove(e)
                    if !bypass_hover && !self.camera_input_mode()
                        && self.drag.is_none() && self.artwork_drag.is_none() => Some(e.position),
                _ => None,
            };
            if let Some(position) = position
                && let Some(pane) = &self.canvas_web.pane
                && let Some(artboard) = pane.artboard
            {
                self.canvas_web.request += 1;
                let request = self.canvas_web.request;
                if pane.pick(request, position) {
                    self.canvas_web.pick = Some(Pick {
                        request,
                        artboard,
                        started: Instant::now(),
                        event,
                    });
                    break;
                }
            }
            self.canvas_input(event, None, window, cx);
        }
    }

    fn canvas_input(
        &mut self,
        event: PlatformInput,
        browser_hit: Option<Option<(Uuid, Uuid, Uuid)>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PlatformInput::MouseDown(e) if e.button == MouseButton::Right => {
                self.context_click(&e, window, cx);
            }
            PlatformInput::MouseDown(e) => self.down_at(&e, browser_hit, window, cx),
            PlatformInput::MouseUp(e) => self.up(&e, window, cx),
            PlatformInput::MouseMove(e) => {
                self.movement(&e, window, cx);
                if let Some(hit) = browser_hit
                    && self.hovered_layer != hit
                {
                    self.hovered_layer = hit;
                    cx.notify();
                }
            }
            PlatformInput::ScrollWheel(e) => self.scroll_canvas(&e, window, cx),
            PlatformInput::KeyDown(e)
                if matches!(e.keystroke.key.as_str(), "z" | "q" | "space")
                    && e.keystroke.modifiers == Modifiers::default() =>
            {
                self.key(&e, window, cx);
            }
            PlatformInput::KeyUp(e) => self.key_up(&e, window, cx),
            PlatformInput::KeyDown(e) => {
                window.defer(cx, move |window, cx| {
                    window.dispatch_keystroke(e.keystroke, cx);
                });
            }
            _ => {}
        }
    }

    pub(super) fn guide_input(
        &mut self,
        event: &PlatformInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (position, release, press) = match event {
            PlatformInput::MouseDown(e) if e.button == MouseButton::Left => {
                (e.position, false, true)
            }
            PlatformInput::MouseMove(e) => (e.position, false, false),
            PlatformInput::MouseUp(e) if e.button == MouseButton::Left => (e.position, true, false),
            _ => return false,
        };
        let layout = self
            .canvas_web
            .pane
            .as_ref()
            .filter(|pane| pane.visible)
            .and_then(|pane| pane.layout);
        let [x, y, zoom] = self.camera;
        let world = [
            (f64::from(position.x) - x) / zoom,
            (f64::from(position.y) - y) / zoom,
        ];
        if self.canvas_guides.active() {
            let outside = layout
                .and_then(|layout| layout.local_point(position))
                .is_none();
            let on_ruler = layout
                .and_then(|layout| layout.ruler_at(position))
                .is_some();
            self.canvas_guides
                .update(world, release, outside || on_ruler);
        } else if !press
            || self.drag.is_some()
            || self.hold_pan
            || self.hold_zoom
            || self.tool != "select"
            || !self.canvas_guides.grab(
                self.session.project().id,
                world,
                layout.and_then(|layout| layout.ruler_at(position)),
                3. / zoom,
            )
        {
            return false;
        }
        if press {
            window.focus(&self.focus);
        }
        cx.notify();
        true
    }

    pub(super) fn sync_canvas_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Uuid, Uuid)> {
        if !browser::supports_embedded(window) {
            return None;
        }
        let use_preview = self.display_project.is_some() && self.drag_sprite.is_none();
        let project = if use_preview {
            self.canvas_project()
        } else {
            self.session.project()
        };
        let target = self
            .boundary
            .or_else(|| self.selected.map(|(page, _, size)| (page, size)));
        let page = target
            .and_then(|(page, _)| project.page(page).ok())
            .or_else(|| project.page(project.home_page_id).ok())
            .or_else(|| project.pages.first());
        let Some(page) = page else {
            self.canvas_web.hide();
            return None;
        };
        let size = target
            .filter(|(id, _)| *id == page.id)
            .and_then(|(_, size)| page.sizes.iter().find(|candidate| candidate.id == size))
            .unwrap_or_else(|| page.base_size());
        let key = DocumentKey {
            project: project.id,
            page: page.id,
            revision: project.revision,
            preview: if use_preview {
                self.preview_generation
            } else {
                0
            },
        };
        let page_bg = page.background.clone();
        let page_dark = page
            .appearance
            .map(|a| a == desegnos_core::Appearance::Dark)
            .unwrap_or_else(|| {
                gpui_component::Theme::global(cx).mode == gpui_component::ThemeMode::Dark
            });
        let size_id = size.id;
        let [x, y, zoom] = self.camera;
        let artwork = Rect {
            x: x + size.x * zoom,
            y: y + size.y * zoom,
            width: f64::from(size.width) * zoom,
            height: f64::from(size.height) * zoom,
        };

        let project_switch = self
            .canvas_web
            .requested
            .is_some_and(|old| old.project != key.project);
        let compile = (self.canvas_web.requested != Some(key) && !self.canvas_web.compiling)
            .then(|| project.clone());
        if project_switch {
            self.canvas_web.close();
        }
        if let Some(project) = compile {
            let mut compiler = std::mem::take(&mut self.canvas_web.compiler);
            self.canvas_web.requested = Some(key);
            self.canvas_web.compiling = true;
            self.canvas_web.reply = None;
            let task = cx.background_executor().spawn(async move {
                let path = project
                    .page(key.page)
                    .ok()
                    .map(|page| desegnos_core::page_file(page).to_lowercase());
                let reply = path.and_then(|path| {
                    compiler
                        .compile(project, key.page)
                        .ok()
                        .map(|document| DocumentReply { key, path, document })
                });
                (compiler, reply)
            });
            cx.spawn(async move |entity, cx| {
                let (compiler, reply) = task.await;
                let _ = entity.update(cx, |app, cx| {
                    let web = &mut app.canvas_web;
                    web.compiling = false;
                    if web.requested == Some(key) {
                        web.compiler = compiler;
                        web.reply = reply;
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        let blocked = window.has_active_dialog(cx)
            || window.has_active_sheet(cx)
            || self.preview_open()
            || self.inline_text.is_some()
            || self.text_draft.is_some()
            || self.width_preview.is_some()
            || self.play.is_some()
            || self.layer_field.is_some()
            || self.eyedropper.is_some()
            || self.guide_drag.iter().any(Option::is_some)
            || !self.polygon_points.is_empty()
            || !matches!(self.tool, "select" | "pan" | "transform")
            || self.drag.as_ref().is_some_and(|d| {
                matches!(d.item, Some(DragItem::Draw(_)))
            })
            || !self.selected_items.is_empty();

        let viewport = window.viewport_size();
        let right = (f64::from(viewport.width) - self.right_inset()).floor() as i32;
        let drawer = if self.code_drawer_open {
            f64::from(super::code_drawer::CODE_DRAWER_HEIGHT)
        } else {
            0.
        };
        let bottom =
            (f64::from(viewport.height) - f64::from(crate::theme::STATUS_BAR_HEIGHT) - drawer)
                .floor() as i32;
        // Leave an inset for the floating tool strip and the Show panels control.
        let left = LEFT.max(if self.panels_hidden {
            120.
        } else {
            EMPTY_CAMERA_X + 2.
        }) as i32;
        // The native ruler occupies the first row below the app bar.
        let ruler = if self.show_rulers { f64::from(view::RULER) } else { 0. };
        let top = (TOP + ruler).ceil() as i32;
        if blocked || right <= left || bottom <= top {
            self.canvas_web.hide();
            return None;
        }
        let gtk_scale = self
            .canvas_web
            .pane
            .as_ref()
            .map_or_else(browser::BrowserView::default_gtk_scale_factor, |pane| {
                pane.browser.gtk_scale_factor()
            });
        let scale = f64::from(window.scale_factor()) / f64::from(gtk_scale.max(1));
        let Some(layout) = Layout::clipped([left, top, right, bottom], artwork, zoom, scale) else {
            self.canvas_web.hide();
            return None;
        };
        let overlay =
            self.web_overlay((key.page, size_id), layout.origin(), artwork, layout.scale, cx);
        let committing = self.pending.iter().any(|p| p.command == "edit_project")
            || self
                .native_queue
                .iter()
                .any(|(name, _, _)| name == "edit_project");
        let web = &mut self.canvas_web;
        if web.reply.as_ref().is_some_and(|reply| reply.key != key) {
            web.reply = None;
        }
        if web.pane.as_ref().is_some_and(|pane| {
            pane.current.project != key.project || pane.current.page != key.page
                || web.reply.as_ref().is_some_and(|reply| reply.path != pane.path)
        }) {
            web.pane = None;
        }
        if let Some(pane) = &mut web.pane {
            if pane.ready.get() {
                browser::sync_gtk_color_scheme(page_dark);
                if let Some(reply) = web.reply.take()
                    && pane.patch(reply).is_err()
                {
                    web.pane = None;
                    return None;
                }
                pane.context_menu_open.set(self.context_menu.is_some());
                pane.show(layout);
                pane.artboard = Some((key.page, size_id));
                pane.draw_overlay(overlay, key.revision, committing);
                // Keep native tiles for artwork the child doesn't fully cover.
                if pane.visible && artwork.x >= f64::from(left) {
                    return Some((key.page, size_id));
                }
            }
        } else if let Some(reply) = web.reply.take() {
            web.pane = CanvasPane::open(
                reply,
                layout,
                Some(page_bg.as_str()),
                page_dark,
                window,
                web.wake.clone(),
                web.input.clone(),
                self.wake.clone(),
            )
            .ok();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn scroll_pan_coalesces_reversals_without_swallowing_zoom_or_buttons() {
        use super::next_canvas_event;
        use gpui::*;
        use std::collections::VecDeque;

        let wheel = |dx, x, control| {
            PlatformInput::ScrollWheel(ScrollWheelEvent {
                position: point(px(x), px(20.)),
                delta: ScrollDelta::Lines(point(dx, 0.)),
                modifiers: Modifiers { control, ..Modifiers::default() },
                touch_phase: TouchPhase::Moved,
            })
        };
        let mut input = VecDeque::from([
            wheel(4., 10., false),
            wheel(-1., 12., false),
            PlatformInput::MouseMove(MouseMoveEvent::default()),
            wheel(7., 16., false),
            wheel(1., 17., true),
            wheel(2., 18., true),
        ]);
        let Some(PlatformInput::ScrollWheel(pan)) = next_canvas_event(&mut input) else {
            panic!("first motion must remain a scroll pan");
        };
        assert_eq!(pan.delta.pixel_delta(px(20.)).x, px(60.));
        assert_eq!(pan.position.x, px(12.));
        assert!(matches!(next_canvas_event(&mut input), Some(PlatformInput::MouseMove(_))));
        assert!(matches!(next_canvas_event(&mut input), Some(PlatformInput::ScrollWheel(event)) if !event.modifiers.control));
        for x in [17., 18.] {
            assert!(matches!(next_canvas_event(&mut input), Some(PlatformInput::ScrollWheel(event)) if event.modifiers.control && event.position.x == px(x)));
        }
        assert!(input.is_empty());
    }

    use super::{CanvasDocument, Layout, Method, Rect, RwLock, serve};
    use std::collections::BTreeMap;

    #[test]
    fn artboard_clip_changes_without_resizing_the_browser() {
        let artwork = Rect {
            x: 20.,
            y: 16.,
            width: 900.,
            height: 900.,
        };
        let layout = Layout::clipped(
            [60, 40, 460, 340],
            artwork,
            1.,
            1.,
        )
        .unwrap();
        assert_eq!(layout.viewport, [60, 40, 400, 300]);
        let small = Rect {
            x: 100.5,
            y: 80.1,
            width: 50.,
            height: 100.,
        };
        let layout = Layout::clipped([60, 40, 460, 340], small, 1., 1.).unwrap();
        assert_eq!(layout.viewport, [101, 81, 49, 99]);
        assert_eq!(layout.cutout(&[], false).clip, [0, 1, 49, 99]);
        let shifted = Layout::clipped([60, 40, 460, 340], Rect { y: 20., ..small }, 1., 1.).unwrap();
        assert_eq!(shifted.bounds().size, layout.bounds().size);
        assert_eq!(shifted.placement(), layout.placement());
        assert_eq!(shifted.cutout(&[], false).clip, [0, 20, 49, 80]);

        let hidpi = Layout::clipped([60, 40, 460, 340], small, 0.5, 1.25).unwrap();
        assert_eq!(
            hidpi.bounds().position.to_logical::<i32>(1.0),
            wry::dpi::LogicalPosition::new(126, 100)
        );
        assert_eq!(
            hidpi.bounds().size.to_logical::<i32>(1.0),
            wry::dpi::LogicalSize::new(500, 375)
        );
        let (x, y) = hidpi.local_point(gpui::point(gpui::px(121.), gpui::px(101.))).unwrap();
        assert!((x - 25.25).abs() < 1e-9 && (y - 26.25).abs() < 1e-9);
    }

    #[test]
    fn asset_handler_reads_only_bundle_members_from_the_canvas_authority() {
        let doc = RwLock::new(CanvasDocument {
            html: "<html></html>".into(),
            css: "body {}".into(),
            js: String::new(),
            assets: BTreeMap::from([("assets/font.woff2".into(), vec![1, 2, 3].into())]),
        });
        let request =
            |url: &str| serve(&Method::GET, &url.parse().unwrap(), "index.html", "", &doc);
        let font = request("desegnos-canvas://editor/assets/font.woff2");
        assert_eq!(font.headers()["content-type"], "font/woff2");
        assert_eq!(font.body().as_ref(), &[1, 2, 3]);
        assert_eq!(
            request("desegnos-canvas://elsewhere/assets/font.woff2").status(),
            404
        );
        assert_eq!(request("desegnos-canvas://editor/private").status(), 404);
    }

    #[test]
    #[ignore = "requires an isolated Xvfb display"]
    fn webkit_hits_and_patches_the_same_canvas_document() {
        use super::{CanvasPane, DocumentKey, DocumentReply};
        use gpui::{
            AppContext as _, Application, Bounds, Context, Render, Timer, Window, WindowBounds,
            WindowOptions, div, point, px, size,
        };
        use gtk::gdk::{Window as GdkWindow, prelude::WindowExtManual as _};
        use std::{
            cell::{Cell, RefCell},
            rc::Rc,
            time::{Duration, Instant},
        };
        use uuid::Uuid;

        let display = std::env::var("DISPLAY").unwrap_or_default();
        assert!(
            display
                .strip_prefix(':')
                .and_then(|n| n.split('.').next())
                .and_then(|n| n.parse::<u32>().ok())
                .is_some_and(|n| n >= 90)
        );
        assert_ne!(
            std::env::var("DESEGNOS_DESKTOP_DISPLAY").ok().as_ref(),
            Some(&display)
        );
        assert!(std::env::var_os("WAYLAND_DISPLAY").is_none());
        crate::platform::init().unwrap();

        struct TestRoot;
        impl Render for TestRoot {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
                use gpui::Styled;
                div().size_full().bg(gpui::rgb(0xfefefe))
            }
        }

        let result = Rc::new(Cell::new(false));
        let completed = result.clone();
        Application::new().run(move |cx| {
            let bounds = Bounds::new(point(px(200.), px(200.)), size(px(640.), px(480.)));
            cx.open_window(
                WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() },
                move |window, cx| {
                    let key = DocumentKey { project: Uuid::new_v4(), page: Uuid::new_v4(), revision: 0, preview: 0 };
                    let fixture = move |revision, css: &str, id: &str| DocumentReply {
                        key: DocumentKey { revision, ..key },
                        path: "index.html".into(),
                        document: CanvasDocument {
                            html: format!(r#"<!doctype html><link rel="stylesheet" href="index.css"><script src="behaviours.js" defer></script><body><main id="{id}" data-d="{}"><span data-desegnos-id="{}">Canvas</span></main></body>"#, key.page, key.project),
                            css: css.into(),
                            js: "document.body.classList.add('ready')".into(),
                            assets: BTreeMap::new(),
                        },
                    };
                        let mut layout = Layout {
                            host: [60, 44, 430, 370],
                            viewport: [60, 44, 430, 370],
                            artwork: Rect { x: 60., y: 44., width: 430., height: 370. },
                            zoom: 1.,
                            scale: 1.,
                        };
                    let mut pane = CanvasPane::open(
                        fixture(0, "body.ready { background: rgb(18,110,34) }", "initial"),
                        layout,
                        Some("#ffffff"),
                        false,
                        window, Rc::new(Cell::new(false)), Rc::new(RefCell::new(Vec::new())),
                        Rc::new(super::super::WakeSignal::new()),
                    ).unwrap();
                    let handle = window.window_handle();
                    cx.spawn(async move |cx| {
                        let deadline = Instant::now() + Duration::from_secs(8);
                        let mut phase = 0;
                        let mut picking = false;
                        while Instant::now() < deadline {
                            crate::platform::pump_browser();
                            if pane.ready.get() {
                                pane.show(layout);
                                if let Some((x, y)) = pane.browser.screen_origin() {
                                    let root = GdkWindow::default_root_window();
                                    let sample = root.pixbuf(x + 150, y + 150, 1, 1)
                                        .map(|pixel| pixel.read_pixel_bytes());
                                    match (phase, sample.as_ref().map(|bytes| &bytes.as_ref()[..3])) {
                                        (0, Some([18,110,34])) if !picking => {
                                            picking = pane.pick(1, point(px(76.), px(56.)));
                                        }
                                        (0, Some([18,110,34]))
                                            if pane.hits.borrow().as_ref().is_some_and(|result| {
                                                result.request == 1 && result.ids.first() == Some(&key.project.to_string())
                                            }) =>
                                        {
                                            pane.patch(fixture(1, "body.ready { background: rgb(23,42,117) }", "initial")).unwrap();
                                            phase = 1;
                                        }
                                        (1, Some([23,42,117])) => {
                                            pane.patch(fixture(2, "body.ready:has(#changed) { background: rgb(113,9,38) }", "changed")).unwrap();
                                            // Clip the same browser surface as the artboard leaves the viewport.
                                            layout.viewport[2] -= 80;
                                            assert!(pane.apply_cutout(layout.cutout(&[], false)));
                                            phase = 2;
                                        }
                                        (2, Some([113,9,38]))
                                            if root.pixbuf(x + 390, y + 150, 1, 1).is_some_and(|pixel| {
                                                pixel.read_pixel_bytes().as_ref()[..3] == [254,254,254]
                                            }) =>
                                        {
                                            pane.hide();
                                            crate::platform::sync_browser();
                                            let _ = handle.update(cx, |_, window, _| window.refresh());
                                            phase = 3;
                                            while Instant::now() < deadline {
                                                Timer::after(Duration::from_millis(16)).await;
                                                let hidden = root.pixbuf(x + 150, y + 150, 1, 1).unwrap();
                                                if hidden.read_pixel_bytes().as_ref()[..3] == [254,254,254] {
                                                    completed.set(true);
                                                    break;
                                                }
                                            }
                                            break;
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            Timer::after(Duration::from_millis(16)).await;
                        }
                        eprintln!("WebKit canvas smoke reached phase {phase}");
                        drop(pane);
                        crate::platform::sync_browser();
                        let _ = cx.update(|cx| cx.quit());
                    }).detach();
                    cx.new(|_| TestRoot)
                }
            ).unwrap();
        });
        assert!(
            result.get(),
            "The native WebView did not render, patch and hide the page"
        );
    }
}
