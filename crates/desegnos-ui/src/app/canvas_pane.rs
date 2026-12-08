use super::*;
use std::borrow::Cow;
use std::sync::{Arc, RwLock};

use wry::http::{Method, Response, StatusCode, Uri};

use super::canvas_document::CanvasDocument;

const SCHEME: &str = "desegnos-canvas";
const ORIGIN: &str = "desegnos-canvas://editor";
const HOST: &str = "/__editor_canvas__";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DocumentKey {
    project: Uuid,
    page: Uuid,
    revision: u64,
}

struct DocumentReply {
    key: DocumentKey,
    path: String,
    document: CanvasDocument,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    viewport: [i32; 4],
    artwork: Rect,
    zoom: f64,
}

impl Layout {
    fn bounds(self) -> wry::Rect {
        let [left, top, width, height] = self.viewport;
        wry::Rect {
            position: wry::dpi::LogicalPosition::new(left, top).into(),
            size: wry::dpi::LogicalSize::new(width, height).into(),
        }
    }

    fn place_frame(self) -> String {
        let [left, top, ..] = self.viewport;
        let Rect {
            x,
            y,
            width,
            height,
        } = self.artwork;
        let zoom = self.zoom;
        let x = x - f64::from(left);
        let y = y - f64::from(top);
        let width = (width / zoom).round();
        let height = (height / zoom).round();
        format!("window.placeCanvas({x},{y},{width},{height},{zoom})")
    }

    fn clipped(
        [left, top, right, bottom]: [i32; 4],
        artwork: Rect,
        zoom: f64,
        minimap: Option<[i32; 4]>,
    ) -> Option<Self> {
        let x = left.max(artwork.x.ceil() as i32);
        let y = top.max(artwork.y.ceil() as i32);
        let right = right.min((artwork.x + artwork.width).floor() as i32);
        let bottom = bottom.min((artwork.y + artwork.height).floor() as i32);
        let (right, bottom) = match minimap {
            Some([map_x, map_y, map_w, map_h])
                if right > map_x && bottom > map_y && x < map_x + map_w && y < map_y + map_h =>
            {
                // A child window stacks above GPUI. Keep the largest rectangular portion
                // beside the overview map and let GPUI paint the rest of the artboard.
                let above = (right - x) * (map_y - y).max(0);
                let beside = (map_x - x).max(0) * (bottom - y);
                if above >= beside {
                    (right, map_y)
                } else {
                    (map_x, bottom)
                }
            }
            _ => (right, bottom),
        };
        (right > x && bottom > y).then_some(Self {
            viewport: [x, y, right - x, bottom - y],
            artwork,
            zoom,
        })
    }
}

pub(super) struct CanvasPane {
    browser: browser::BrowserView,
    current: DocumentKey,
    files: Arc<RwLock<CanvasDocument>>,
    ready: Rc<Cell<bool>>,
    visible: bool,
    layout: Option<Layout>,
    origin: Rc<Cell<(i32, i32)>>,
}

impl CanvasPane {
    fn open(
        reply: DocumentReply,
        layout: Layout,
        window: &Window,
        wake: Rc<Cell<bool>>,
        input: Rc<RefCell<Vec<PlatformInput>>>,
    ) -> wry::Result<Self> {
        let DocumentReply {
            key,
            path,
            document,
        } = reply;
        let files = Arc::new(RwLock::new(document));
        let served_files = files.clone();
        let token = Uuid::new_v4().to_string();
        let page_path = format!("/{path}");
        let page_url = format!("{ORIGIN}{page_path}");
        let host_url = format!("{ORIGIN}{HOST}");
        let page = json!(page_url);
        let secret = json!(token);
        let place = layout.place_frame();
        let host = format!(
            r#"<!doctype html><meta charset="utf-8"><title>Canvas</title>
<style>
html,body{{margin:0;overflow:hidden}} iframe{{position:absolute;border:0;transform-origin:top left}}
</style>
<iframe sandbox="allow-scripts" title="Canvas page"></iframe>
<script>
const frame = document.querySelector("iframe");
addEventListener("message", event => {{
    if (window === top && event.source === frame.contentWindow && event.data === "canvas-ready") {{
        ipc.postMessage({secret});
    }}
}});
window.placeCanvas = (x,y,width,height,zoom) => {{
    Object.assign(frame.style, {{
        left: x+"px", top: y+"px", width: width+"px", height: height+"px", transform: "scale("+zoom+")"
    }});
}};
window.patchCanvas = (css,html,js) => frame.contentWindow.postMessage({{css,html,js}}, "*");
{place};
frame.src = {page};
</script>"#
        );
        let ready = Rc::new(Cell::new(false));
        let loaded = ready.clone();
        let nav_host = host_url.clone();
        let builder = wry::WebViewBuilder::new()
            .with_incognito(true)
            .with_visible(false)
            .with_bounds(layout.bounds())
            .with_url(host_url)
            .with_initialization_script_for_main_only(include_str!("canvas_pane.js"), false)
            .with_custom_protocol(SCHEME.into(), move |_, request| {
                serve(request.method(), request.uri(), &path, &host, &served_files)
            })
            .with_navigation_handler(move |url| {
                url == nav_host || url == "about:blank" || url.starts_with(&format!("{ORIGIN}/"))
            })
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_ipc_handler(move |request| {
                if request.body() == &token && !loaded.replace(true) {
                    wake.set(true);
                }
            });
        let browser = browser::BrowserView::build_embedded(window, builder)?;
        let origin = Rc::new(Cell::new((0, 0)));
        browser.connect_canvas_input(origin.clone(), input);
        Ok(Self {
            browser,
            current: key,
            files,
            ready,
            visible: false,
            layout: None,
            origin,
        })
    }

    fn patch(&mut self, reply: DocumentReply) -> wry::Result<()> {
        let mut previous = self.files.write().expect("canvas files");
        let next = reply.document;
        let html_changed = next.html != previous.html || next.assets != previous.assets;
        let js_changed = next.js != previous.js;
        // Publish assets before the browser can request them through the patched markup.
        let css = (next.css != previous.css)
            .then(|| json!(&next.css))
            .unwrap_or(Value::Null);
        let html = (html_changed || js_changed)
            .then(|| json!(&next.html))
            .unwrap_or(Value::Null);
        let js = (html_changed || js_changed)
            .then(|| json!(&next.js))
            .unwrap_or(Value::Null);
        *previous = next;
        drop(previous);
        if !css.is_null() || !html.is_null() {
            self.browser
                .evaluate(&format!("window.patchCanvas({css},{html},{js})"))?;
        }
        self.current = reply.key;
        Ok(())
    }

    fn show(&mut self, layout: Layout) {
        if self.layout != Some(layout) {
            let [left, top, ..] = layout.viewport;
            self.origin.set((left, top));
            if self.browser.set_bounds(layout.bounds()).is_err()
                || self.browser.evaluate(&layout.place_frame()).is_err()
            {
                self.hide();
                return;
            }
            self.layout = Some(layout);
        }
        if !self.visible {
            self.visible = self.browser.set_visible(true).is_ok();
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
    let mime = match path.rsplit('.').next().unwrap_or_default() {
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "html" => "text/html; charset=utf-8",
        _ if uri.path() == HOST => "text/html; charset=utf-8",
        _ => "application/octet-stream",
    };
    response
        .header("Content-Type", mime)
        .header("X-Content-Type-Options", "nosniff")
        .header("Access-Control-Allow-Origin", "*")
        .header("Content-Security-Policy", "default-src 'none'; style-src desegnos-canvas: 'unsafe-inline'; script-src desegnos-canvas: 'unsafe-inline'; img-src desegnos-canvas: data: blob:; font-src desegnos-canvas: data:; frame-src desegnos-canvas:; form-action 'none'; base-uri 'none'")
        .body(Cow::Owned(file))
        .unwrap()
}

#[derive(Default)]
pub(super) struct CanvasState {
    pane: Option<CanvasPane>,
    requested: Option<DocumentKey>,
    compiling: bool,
    reply: Option<DocumentReply>,
    wake: Rc<Cell<bool>>,
    input: Rc<RefCell<Vec<PlatformInput>>>,
}

impl CanvasState {
    pub(super) fn hide(&mut self) {
        if let Some(pane) = &mut self.pane {
            pane.hide();
        }
    }
}

impl AppView {
    pub(super) fn handle_canvas_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas_web.wake.replace(false) {
            cx.notify();
        }
        let events = std::mem::take(&mut *self.canvas_web.input.borrow_mut());
        for event in events {
            match event {
                PlatformInput::MouseDown(e) if e.button == MouseButton::Right => {
                    self.context_click(&e, window, cx);
                }
                PlatformInput::MouseDown(e) => self.down(&e, window, cx),
                PlatformInput::MouseUp(e) => self.up(&e, window, cx),
                PlatformInput::MouseMove(e) => self.movement(&e, window, cx),
                PlatformInput::ScrollWheel(e) => self.scroll_canvas(&e, window, cx),
                _ => {}
            }
        }
    }

    pub(super) fn sync_canvas_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Uuid, Uuid)> {
        if !browser::supports_embedded(window) {
            return None;
        }
        let project = self.session.project();
        let target = self
            .boundary
            .or_else(|| self.selected.map(|(page, _, size)| (page, size)));
        let page = target
            .and_then(|(page, _)| project.page(page).ok())
            .or_else(|| project.page(project.home_page_id).ok())
            .or_else(|| project.pages.first());
        let Some(page) = page.filter(|page| page.output.needs_ai()) else {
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
        };
        let size_id = size.id;
        let [x, y, zoom] = self.camera;
        let artwork = Rect {
            x: x + size.x * zoom,
            y: y + size.y * zoom,
            width: f64::from(size.width) * zoom,
            height: f64::from(size.height) * zoom,
        };

        if self.canvas_web.requested != Some(key) && !self.canvas_web.compiling {
            let project = project.clone();
            self.canvas_web.requested = Some(key);
            self.canvas_web.compiling = true;
            self.canvas_web.reply = None;
            let task = cx.background_executor().spawn(async move {
                let path = desegnos_core::page_file(project.page(key.page)?).to_lowercase();
                let document = CanvasDocument::for_page(&project, key.page)?;
                Ok::<_, anyhow::Error>(DocumentReply {
                    key,
                    path,
                    document,
                })
            });
            cx.spawn(async move |entity, cx| {
                let reply = task.await.ok();
                let _ = entity.update(cx, |app, cx| {
                    app.canvas_web.compiling = false;
                    app.canvas_web.reply = reply;
                    cx.notify();
                });
            })
            .detach();
        }
        let blocked = self.modal.is_some()
            || window.has_active_dialog(cx)
            || window.has_active_sheet(cx)
            || self.property_fields.pickers.values().any(|picker| {
                picker
                    .read(cx)
                    .focus_handle(cx)
                    .contains_focused(window, cx)
            })
            || self
                .panel
                .is_some_and(|panel| !matches!(panel, "history" | "export"))
            || self.palette_open
            || self.context_menu.is_some()
            || self.cache.contains_key("layer-menu")
            || self.tool_menu.is_some()
            || self.paste_choice.is_some()
            || self.choosing_file()
            || self.preview_open()
            || self.pending_recovery.is_some()
            || self.save_conflict.is_some()
            || self.inline_text.is_some()
            || self.text_draft.is_some()
            || self.request_draft.is_some()
            || self.width_preview.is_some()
            || self.play.is_some()
            || self.drag.is_some()
            || self.selected.is_some()
            || !self.selected_items.is_empty();

        let viewport = window.viewport_size();
        let right = (f64::from(viewport.width) - self.right_inset()).floor() as i32;
        let bottom = (f64::from(viewport.height) - f64::from(crate::theme::STATUS_BAR_HEIGHT))
            .floor() as i32;
        // Leave an inset for the floating tool strip and the Show panels control.
        let left = LEFT.max(if self.panels_hidden {
            120.
        } else {
            EMPTY_CAMERA_X + 2.
        }) as i32;
        let top = TOP.ceil() as i32;
        if blocked || right <= left || bottom <= top {
            self.canvas_web.hide();
            return None;
        }
        let Some(layout) = Layout::clipped(
            [left, top, right, bottom],
            artwork,
            zoom,
            self.minimap_visible(window)
                .then(|| view::minimap_clip(right, bottom)),
        ) else {
            self.canvas_web.hide();
            return None;
        };
        let web = &mut self.canvas_web;
        if web.reply.as_ref().is_some_and(|reply| reply.key != key) {
            web.reply = None;
        }
        if web.pane.as_ref().is_some_and(|pane| {
            pane.current.project != key.project || pane.current.page != key.page
        }) {
            web.pane = None;
        }
        if let Some(pane) = &mut web.pane {
            if pane.ready.get() {
                if let Some(reply) = web.reply.take()
                    && pane.patch(reply).is_err()
                {
                    web.pane = None;
                    return None;
                }
                pane.show(layout);
                // The tile is still needed through a cutout, or in the uncovered part of
                // the artwork under the floating tool strip.
                if pane.visible
                    && artwork.x >= f64::from(left)
                    && Layout::clipped([left, top, right, bottom], artwork, zoom, None)
                        == Some(layout)
                {
                    return Some((key.page, size_id));
                }
            }
        } else if let Some(reply) = web.reply.take() {
            web.pane =
                CanvasPane::open(reply, layout, window, web.wake.clone(), web.input.clone()).ok();
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{CanvasDocument, Layout, Method, Rect, RwLock, serve};
    use std::collections::BTreeMap;

    #[test]
    fn child_window_stays_inside_the_artboard_and_clear_of_the_minimap() {
        let artwork = Rect {
            x: 20.,
            y: 16.,
            width: 900.,
            height: 900.,
        };
        let layout =
            Layout::clipped([60, 40, 460, 340], artwork, 1., Some([300, 225, 140, 100])).unwrap();
        assert_eq!(layout.viewport, [60, 40, 400, 185]);
        let small = Rect {
            x: 100.5,
            y: 80.1,
            width: 50.,
            height: 100.,
        };
        let layout = Layout::clipped([60, 40, 460, 340], small, 1., None).unwrap();
        assert_eq!(layout.viewport, [101, 81, 49, 99]);
    }

    #[test]
    fn asset_handler_reads_only_bundle_members_from_the_canvas_authority() {
        let doc = RwLock::new(CanvasDocument {
            html: "<html></html>".into(),
            css: "body {}".into(),
            js: String::new(),
            assets: BTreeMap::from([("assets/font.woff2".into(), vec![1, 2, 3])]),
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
    fn webkit_renders_and_patches_the_same_canvas_document() {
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
                    let key = DocumentKey { project: Uuid::new_v4(), page: Uuid::new_v4(), revision: 0 };
                    let fixture = move |revision, css: &str, id: &str| DocumentReply {
                        key: DocumentKey { revision, ..key },
                        path: "index.html".into(),
                        document: CanvasDocument {
                            html: format!(r#"<!doctype html><link rel="stylesheet" href="index.css"><script src="behaviours.js" defer></script><body><main id="{id}">Canvas</main></body>"#),
                            css: css.into(),
                            js: "document.body.classList.add('ready')".into(),
                            assets: BTreeMap::new(),
                        },
                    };
                        let mut layout = Layout {
                            viewport: [60, 44, 430, 370],
                            artwork: Rect { x: 60., y: 44., width: 430., height: 370. },
                            zoom: 1.,
                        };
                    let mut pane = CanvasPane::open(
                        fixture(0, "body.ready { background: rgb(18,110,34) }", "initial"),
                        layout,
                        window, Rc::new(Cell::new(false)), Rc::new(RefCell::new(Vec::new())),
                    ).unwrap();
                    let handle = window.window_handle();
                    cx.spawn(async move |cx| {
                        let deadline = Instant::now() + Duration::from_secs(8);
                        let mut phase = 0;
                        while Instant::now() < deadline {
                            crate::platform::pump_browser();
                            if pane.ready.get() {
                                pane.show(layout);
                                if let Some((x, y)) = pane.browser.screen_origin() {
                                    let root = GdkWindow::default_root_window();
                                    let sample = root.pixbuf(x + 150, y + 150, 1, 1)
                                        .map(|pixel| pixel.read_pixel_bytes());
                                    match (phase, sample.as_ref().map(|bytes| &bytes.as_ref()[..3])) {
                                        (0, Some([18,110,34])) => {
                                            pane.patch(fixture(1, "body.ready { background: rgb(23,42,117) }", "initial")).unwrap();
                                            phase = 1;
                                        }
                                        (1, Some([23,42,117])) => {
                                            pane.patch(fixture(2, "body.ready:has(#changed) { background: rgb(113,9,38) }", "changed")).unwrap();
                                            // Move and clip the same child, as a growing dock would.
                                            layout.viewport[2] -= 80;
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
