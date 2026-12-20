use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

use cairo::{Context, Format, ImageSurface, PdfSurface};
use desegnos_core::{CanvasDocument, ExportPlan, OutputType, Page, Project, Rect};
use gtk::{glib, prelude::*};
use crate::host::AppHandle;
use uuid::Uuid;
use webkit2gtk::{
    CacheModel, SettingsExt, SnapshotOptions, SnapshotRegion, UserContentInjectedFrames,
    UserContentManagerExt, UserScript, UserScriptInjectionTime, WebContextExt, WebViewExt,
};
use wry::{WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix, http::Response};

const HOST: &str = "/__capture__";
const TIMEOUT: Duration = Duration::from_secs(6);
const RESIZE_TIMEOUT: Duration = Duration::from_millis(500);
const RESIZE_POLL: Duration = Duration::from_millis(8);
const PLACEMENT_WORLD: &str = "desegnos-capture";
const PLACEMENT_CHANNEL: &str = "placement";
const MAX_PLACEMENT_BOXES: usize = desegnos_core::limits::MAX_ELEMENTS;
const MAX_PLACEMENT_BYTES: usize = 8 * 1_024 * 1_024;

#[derive(Debug, Default)]
pub(super) struct PlacementGeometry {
    pub tracked: BTreeMap<Uuid, Rect>,
    pub authored: BTreeMap<String, Vec<Rect>>,
}

struct CapturePage {
    document: CanvasDocument,
    path: String,
    size: (u32, u32),
    scale: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CaptureTarget {
    page_id: Uuid,
    path: String,
    size: (u32, u32),
    scale: u32,
}

#[derive(Default)]
struct CapturePlan {
    slides: Option<(String, Vec<CaptureTarget>)>,
    images: Vec<(String, CaptureTarget)>,
}

impl CapturePlan {
    fn is_empty(&self) -> bool {
        self.slides.is_none() && self.images.is_empty()
    }

    fn initial_size(&self) -> Option<(u32, u32)> {
        self.slides
            .as_ref()
            .and_then(|(_, pages)| pages.first())
            .or_else(|| self.images.first().map(|(_, page)| page))
            .map(|page| page.size)
    }

    fn file_names(&self) -> Vec<String> {
        let mut names = Vec::with_capacity(
            usize::from(self.slides.is_some()) + self.images.len(),
        );
        if let Some((file, _)) = &self.slides {
            names.push(file.clone());
        }
        for (file, _) in &self.images {
            names.push(file.clone());
        }
        names
    }
}

trait CaptureSink<D> {
    fn begin_pdf(&mut self) -> Result<(), String>;
    fn capture_pdf_slide(&mut self, document: D, target: &CaptureTarget) -> Result<(), String>;
    fn finish_pdf(&mut self) -> Result<Vec<u8>, String>;
    fn abort_pdf(&mut self);
    fn capture_png(&mut self, document: D, target: &CaptureTarget) -> Result<Vec<u8>, String>;
}

fn stream_capture_plan<D>(
    plan: CapturePlan,
    mut compile: impl FnMut(&CaptureTarget) -> Result<D, String>,
    sink: &mut impl CaptureSink<D>,
) -> Vec<(String, Result<Vec<u8>, String>)> {
    let mut results = Vec::with_capacity(
        usize::from(plan.slides.is_some()) + plan.images.len(),
    );

    if let Some((file, slides)) = plan.slides {
        let pdf_result = (|| -> Result<Vec<u8>, String> {
            sink.begin_pdf()?;
            for target in &slides {
                let document = match compile(target) {
                    Ok(document) => document,
                    Err(error) => {
                        sink.abort_pdf();
                        return Err(error);
                    }
                };
                if let Err(error) = sink.capture_pdf_slide(document, target) {
                    sink.abort_pdf();
                    return Err(error);
                }
            }
            sink.finish_pdf()
        })();
        results.push((file, pdf_result));
    }

    for (file, target) in plan.images {
        let image_result =
            compile(&target).and_then(|document| sink.capture_png(document, &target));
        results.push((file, image_result));
    }

    results
}

struct ActivePage {
    host: String,
    route: String,
    document: CanvasDocument,
}

fn validate_size((width, height): (u32, u32)) -> Result<(), String> {
    // Keep snapshot allocation within the editor's raster budget even for unusually
    // large projects. Leaving the artifact absent lets the existing exporter finish.
    if width == 0
        || height == 0
        || width > desegnos_core::limits::MAX_RENDER_EDGE
        || height > desegnos_core::limits::MAX_RENDER_EDGE
        || u64::from(width) * u64::from(height) > 32_000_000
    {
        return Err("The boundary is too large for browser capture.".into());
    }
    Ok(())
}

fn validate_viewport_allocation(
    expected: (u32, u32),
    allocation: (i32, i32),
    viewport: Option<(u32, u32)>,
) -> Result<(), String> {
    let expected_i32 = (expected.0 as i32, expected.1 as i32);
    if allocation != expected_i32 {
        return Err(format!(
            "The browser viewport allocation ({}x{}) did not match the requested {}x{} size.",
            allocation.0, allocation.1, expected.0, expected.1
        ));
    }
    if let Some(actual) = viewport
        && actual != expected
    {
        return Err(format!(
            "The rendered browser viewport ({}x{}) did not match the requested {}x{} size.",
            actual.0, actual.1, expected.0, expected.1
        ));
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct CaptureReadyMessage {
    token: String,
    width: u32,
    height: u32,
}

fn parse_ready_message(body: &str, expected_token: &str) -> Option<(u32, u32)> {
    let parsed: CaptureReadyMessage = serde_json::from_str(body).ok()?;
    (parsed.token == expected_token).then_some((parsed.width, parsed.height))
}

fn host_html(route_url: &str, token: &str, size: (u32, u32), scale: u32) -> String {
    let source = serde_json::json!(route_url);
    let secret = serde_json::json!(token);
    let frame_css = if scale > 1 {
        let lw = size.0 / scale;
        let lh = size.1 / scale;
        format!(
            "html,body{{display:block;border:0;margin:0;width:100%;height:100%;overflow:hidden}}iframe{{display:block;border:0;margin:0;width:{lw}px;height:{lh}px;transform:scale({scale});transform-origin:top left;overflow:hidden}}"
        )
    } else {
        "html,body,iframe{display:block;border:0;margin:0;width:100%;height:100%;overflow:hidden}"
            .to_owned()
    };
    format!(
        r#"<!doctype html><meta charset="utf-8"><style>{frame_css}</style>
<iframe sandbox="allow-scripts" title="Export page"></iframe><script>
const frame = document.querySelector("iframe");
addEventListener("message", event => {{
    if (event.source === frame.contentWindow && event.data === "capture-ready") {{
        ipc.postMessage(JSON.stringify({{ token: {secret}, width: window.innerWidth, height: window.innerHeight }}));
    }}
}});
frame.src = {source};
</script>"#
    )
}

fn protocol_response(
    request: &wry::http::Request<Vec<u8>>,
    active: &Mutex<Option<ActivePage>>,
) -> Response<Cow<'static, [u8]>> {
    let uri = request.uri();
    let path = uri.path();
    let response = Response::builder().header("Cache-Control", "no-store");
    if request.method() != wry::http::Method::GET || uri.host() != Some("editor") {
        return response
            .status(404)
            .body(Cow::Borrowed(&[][..]))
            .expect("missing capture asset");
    }
    let guard = active.lock().unwrap_or_else(|error| error.into_inner());
    let file = guard.as_ref().and_then(|page| {
        if path == HOST {
            Some(("text/html; charset=utf-8", page.host.as_bytes().to_vec()))
        } else {
            let name = path.trim_start_matches('/');
            page.document
                .file(&page.route, name)
                .map(|bytes| (CanvasDocument::content_type(name), bytes.to_vec()))
        }
    });
    drop(guard);
    if let Some((mime, bytes)) = file {
        response
            .header("Content-Type", mime)
            .header("Access-Control-Allow-Origin", "*")
            .header("X-Content-Type-Options", "nosniff")
            .header("Content-Security-Policy", CanvasDocument::CSP)
            .body(Cow::Owned(bytes))
            .expect("capture response")
    } else {
        response
            .status(404)
            .body(Cow::Borrowed(&[][..]))
            .expect("missing capture asset")
    }
}

fn placement_geometry(reply: &str) -> Result<PlacementGeometry, String> {
    let invalid = || "The browser could not measure the edited page's placement.".to_owned();
    if reply.len() > MAX_PLACEMENT_BYTES {
        return Err(invalid());
    }
    type BoxRow = (Option<Uuid>, String, [f64; 4]);
    let rows: Vec<BoxRow> = serde_json::from_str(reply).map_err(|_| invalid())?;
    if rows.len() > MAX_PLACEMENT_BOXES {
        return Err(invalid());
    }
    let mut geometry = PlacementGeometry::default();
    for (id, key, [x, y, width, height]) in rows {
        if ![x, y, width, height, x + width, y + height].into_iter().all(f64::is_finite)
            || width <= 0. || height <= 0.
        {
            return Err(invalid());
        }
        let bounds = Rect { x, y, width, height };
        if let Some(id) = id {
            if geometry.tracked.insert(id, bounds).is_some() {
                // A duplicated authored hook cannot be identified as one
                // layer. Its enclosing rectangle could mask a second copy
                // outside the selected area.
                return Err("Two visible elements use the same layer ID.".into());
            }
        } else {
            geometry.authored.entry(key).or_default().push(bounds);
        }
    }
    Ok(geometry)
}

fn plan_page(page: &Page) -> Result<CaptureTarget, String> {
    let size = page.base_size();
    let size = (size.width, size.height);
    validate_size(size)?;
    Ok(CaptureTarget {
        page_id: page.id,
        path: desegnos_core::page_file(page).to_lowercase(),
        size,
        scale: 1,
    })
}

pub(super) fn render(
    app: &AppHandle,
    project: &Project,
    plan: &ExportPlan,
    include_slides: bool,
) -> (BTreeMap<String, Vec<u8>>, Vec<String>) {
    let mut files = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut record = |file: &str, result: Result<Vec<u8>, String>| match result {
        Ok(bytes) if bytes.len() <= desegnos_core::limits::MAX_EXPORT_BYTES => {
            files.insert(file.to_owned(), bytes);
        }
        Ok(_) => warnings.push(format!(
            "{file} used the built-in renderer because the browser output exceeded the export limit."
        )),
        Err(error) => warnings.push(format!("{file} used the built-in renderer. {error}")),
    };

    let mut capture_plan = CapturePlan::default();

    if include_slides
        && let Some(output) = plan
            .pages
            .iter()
            .find(|page| page.output == OutputType::Slide)
    {
        let requested: BTreeSet<_> = plan.pages.iter().map(|page| page.page_id).collect();
        // Use the same navigation-aware deck order and the same sizes as the fallback.
        let pages = desegnos_core::slide_order(project);
        let included: Vec<_> = pages
            .into_iter()
            .filter(|page| requested.contains(&page.id))
            .collect();
        if !included.is_empty() {
            match included
                .into_iter()
                .map(plan_page)
                .collect::<Result<Vec<_>, _>>()
            {
                Ok(slides) => capture_plan.slides = Some((output.file.clone(), slides)),
                Err(error) => record(&output.file, Err(error)),
            }
        }
    }

    let mut code_image_svgs: BTreeMap<String, (String, u32, u32)> = BTreeMap::new();
    for output in plan
        .pages
        .iter()
        .filter(|page| page.output == OutputType::Image)
    {
        let planned = project
            .page(output.page_id)
            .map_err(|error| error.to_string())
            .and_then(|page| {
                let size = page.base_size();
                if size.code.is_some()
                    && let Some(svg) = &output.companion_file
                {
                    code_image_svgs.insert(
                        output.file.clone(),
                        (svg.clone(), size.width, size.height),
                    );
                }
                plan_page(page)
            });
        match planned {
            Ok(target) => {
                if let Some(stem) = output.file.strip_suffix(".png") {
                    for (suffix, scale) in [("@2x.png", 2u32), ("@3x.png", 3u32)] {
                        let scaled_size = (
                            target.size.0.saturating_mul(scale),
                            target.size.1.saturating_mul(scale),
                        );
                        if validate_size(scaled_size).is_ok() {
                            capture_plan.images.push((
                                format!("{stem}{suffix}"),
                                CaptureTarget {
                                    page_id: target.page_id,
                                    path: target.path.clone(),
                                    size: scaled_size,
                                    scale,
                                },
                            ));
                        }
                    }
                }
                capture_plan.images.push((output.file.clone(), target));
            }
            Err(error) => record(&output.file, Err(error)),
        }
    }

    if !capture_plan.is_empty() {
        for (file, result) in capture_batch(app, project, capture_plan) {
            if let (Ok(png_bytes), Some((svg_file, width, height))) =
                (&result, code_image_svgs.get(&file))
            {
                record(
                    svg_file,
                    Ok(crate::browser_capture::wrap_png_as_svg(
                        png_bytes, *width, *height,
                    )),
                );
            }
            record(&file, result);
        }
    }

    (files, warnings)
}

pub(super) async fn preview(
    app: AppHandle,
    project: Project,
    page_id: uuid::Uuid,
    size_id: uuid::Uuid,
) -> Result<Vec<u8>, String> {
    tokio::task::spawn_blocking(move || {
        let page = prepare_editor_layout(&project, page_id, size_id)?;
        capture_single_png(&app, page)
    })
    .await
    .map_err(|error| format!("The browser capture stopped: {error}"))?
}

pub(super) async fn preview_geometry(
    app: AppHandle,
    project: Project,
    page_id: Uuid,
    size_id: Uuid,
) -> Result<PlacementGeometry, String> {
    tokio::task::spawn_blocking(move || {
        let page = prepare_editor_layout(&project, page_id, size_id)?;
        capture_placement(&app, page)
    })
    .await
    .map_err(|error| format!("The browser capture stopped: {error}"))?
}

fn prepare_editor_layout(
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
) -> Result<CapturePage, String> {
    let page = project
        .page(page_id)
        .map_err(|error| format!("prepare: {error}"))?;
    let size = page
        .sizes
        .iter()
        .find(|size| size.id == size_id)
        .ok_or_else(|| "prepare: The requested canvas size is unavailable.".to_owned())?;
    let size = (size.width, size.height);
    validate_size(size).map_err(|error| format!("prepare: {error}"))?;
    let document = CanvasDocument::for_editor_layout(project, page_id, size_id)
        .map_err(|error| format!("prepare: {error}"))?;
    Ok(CapturePage {
        document,
        path: desegnos_core::page_file(page).to_lowercase(),
        size,
        scale: 1,
    })
}

enum CaptureCommand {
    BeginPdf {
        reply: std::sync::mpsc::SyncSender<Result<(), String>>,
    },
    CapturePdfSlide {
        page: CapturePage,
        reply: std::sync::mpsc::SyncSender<Result<(), String>>,
    },
    FinishPdf {
        reply: std::sync::mpsc::SyncSender<Result<Vec<u8>, String>>,
    },
    AbortPdf,
    CapturePng {
        page: CapturePage,
        reply: std::sync::mpsc::SyncSender<Result<Vec<u8>, String>>,
    },
}

struct MainThreadSession {
    tx: tokio::sync::mpsc::UnboundedSender<CaptureCommand>,
    step_timeout: Duration,
}

impl MainThreadSession {
    fn start(app: &AppHandle, initial_size: (u32, u32)) -> Result<Self, String> {
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        app.run_on_main_thread(move || {
            glib::MainContext::default().spawn_local(async move {
                run_session(initial_size, ready_tx, cmd_rx).await;
            });
        })
        .map_err(|error| format!("The browser event loop is unavailable: {error}"))?;
        let step_timeout = TIMEOUT * 2 + Duration::from_secs(1);
        ready_rx
            .recv_timeout(step_timeout)
            .map_err(|_| "The browser did not finish starting.".to_owned())??;
        Ok(Self {
            tx: cmd_tx,
            step_timeout,
        })
    }

    fn send_and_wait<T>(
        &self,
        make: impl FnOnce(std::sync::mpsc::SyncSender<Result<T, String>>) -> CaptureCommand,
    ) -> Result<T, String> {
        let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
        self.tx
            .send(make(reply_tx))
            .map_err(|_| "The browser capture session closed unexpectedly.".to_owned())?;
        reply_rx
            .recv_timeout(self.step_timeout)
            .map_err(|_| "The browser did not finish capturing the page.".to_owned())?
    }
}

impl CaptureSink<CanvasDocument> for MainThreadSession {
    fn begin_pdf(&mut self) -> Result<(), String> {
        self.send_and_wait(|reply| CaptureCommand::BeginPdf { reply })
    }

    fn capture_pdf_slide(
        &mut self,
        document: CanvasDocument,
        target: &CaptureTarget,
    ) -> Result<(), String> {
        let page = CapturePage {
            document,
            path: target.path.clone(),
            size: target.size,
            scale: target.scale,
        };
        self.send_and_wait(|reply| CaptureCommand::CapturePdfSlide { page, reply })
    }

    fn finish_pdf(&mut self) -> Result<Vec<u8>, String> {
        self.send_and_wait(|reply| CaptureCommand::FinishPdf { reply })
    }

    fn abort_pdf(&mut self) {
        let _ = self.tx.send(CaptureCommand::AbortPdf);
    }

    fn capture_png(
        &mut self,
        document: CanvasDocument,
        target: &CaptureTarget,
    ) -> Result<Vec<u8>, String> {
        let page = CapturePage {
            document,
            path: target.path.clone(),
            size: target.size,
            scale: target.scale,
        };
        self.send_and_wait(|reply| CaptureCommand::CapturePng { page, reply })
    }
}

fn capture_batch(
    app: &AppHandle,
    project: &Project,
    plan: CapturePlan,
) -> Vec<(String, Result<Vec<u8>, String>)> {
    let Some(initial_size) = plan.initial_size() else {
        return Vec::new();
    };
    let mut session = match MainThreadSession::start(app, initial_size) {
        Ok(session) => session,
        Err(error) => {
            return plan
                .file_names()
                .into_iter()
                .map(|file| (file, Err(error.clone())))
                .collect();
        }
    };
    stream_capture_plan(
        plan,
        |target| CanvasDocument::for_page(project, target.page_id).map_err(|e| e.to_string()),
        &mut session,
    )
}

fn capture_single_png(app: &AppHandle, page: CapturePage) -> Result<Vec<u8>, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        glib::MainContext::default().spawn_local(async move {
            let result = async {
                let mut session = ImageSession::new(page.size)?;
                let image = session
                    .capture_surface(page.document, &page.path, page.size, page.scale)
                    .await;
                session.close();
                encode_png(&image?).map_err(|error| format!("encode: {error}"))
            }
            .await;
            let _ = tx.send(result);
        });
    })
    .map_err(|error| format!("event-loop: The browser event loop is unavailable: {error}"))?;
    rx.recv_timeout(TIMEOUT * 2 + Duration::from_secs(1))
        .map_err(|_| "timeout: The browser did not finish capturing the page.".to_owned())?
}

fn capture_placement(app: &AppHandle, page: CapturePage) -> Result<PlacementGeometry, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        glib::MainContext::default().spawn_local(async move {
            let _ = tx.send(snapshot_placement(page.document, &page.path, page.size).await);
        });
    })
    .map_err(|error| format!("The browser event loop is unavailable: {error}"))?;
    rx.recv_timeout(TIMEOUT * 2 + Duration::from_secs(1))
        .map_err(|_| "The browser did not finish capturing the page.".to_owned())?
}

struct ImageSession {
    window: gtk::OffscreenWindow,
    browser: wry::WebView,
    active: Arc<Mutex<Option<ActivePage>>>,
    ready: Rc<RefCell<Option<(String, tokio::sync::oneshot::Sender<(u32, u32)>)>>>,
    size: (u32, u32),
    step: u64,
}

impl ImageSession {
    fn new((width, height): (u32, u32)) -> Result<Self, String> {
        validate_size((width, height))?;
        let window = gtk::OffscreenWindow::new();
        window.set_default_size(width as i32, height as i32);
        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        window.add(&container);

        let active = Arc::new(Mutex::new(None));
        let active_for_protocol = active.clone();
        let ready: Rc<RefCell<Option<(String, tokio::sync::oneshot::Sender<(u32, u32)>)>>> =
            Rc::new(RefCell::new(None));
        let ready_for_ipc = ready.clone();

        let builder = WebViewBuilder::new()
            .with_incognito(true)
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_navigation_handler(|url| {
                url == "about:blank" || url.starts_with("desegnos-canvas://editor/")
            })
            .with_custom_protocol(CanvasDocument::SCHEME.into(), move |_, request| {
                protocol_response(&request, &active_for_protocol)
            })
            .with_initialization_script_for_main_only(
                r#"if (parent !== window && parent === top) {
                    addEventListener("load", async () => {
                        await document.fonts.ready;
                        parent.postMessage("capture-ready", "*");
                    }, {once: true});
                }"#,
                false,
            )
            .with_ipc_handler(move |request| {
                let mut slot = ready_for_ipc.borrow_mut();
                if let Some((expected, _)) = slot.as_ref()
                    && let Some(viewport) = parse_ready_message(request.body(), expected)
                    && let Some((_, sender)) = slot.take()
                {
                    let _ = sender.send(viewport);
                }
            });

        let browser = match builder.build_gtk(&container) {
            Ok(browser) => browser,
            Err(error) => {
                window.close();
                return Err(format!("webview: The export WebView could not open: {error}"));
            }
        };
        let webview = browser.webview();
        webview.set_size_request(width as i32, height as i32);
        if let Some(settings) = WebViewExt::settings(&webview) {
            settings.set_hardware_acceleration_policy(webkit2gtk::HardwareAccelerationPolicy::Never);
        }
        if let Some(context) = WebViewExt::context(&webview) {
            context.set_cache_model(CacheModel::DocumentViewer);
        }
        window.show_all();

        Ok(Self {
            window,
            browser,
            active,
            ready,
            size: (width, height),
            step: 0,
        })
    }

    async fn capture_surface(
        &mut self,
        document: CanvasDocument,
        path: &str,
        (width, height): (u32, u32),
        scale: u32,
    ) -> Result<ImageSurface, String> {
        validate_size((width, height))?;
        self.step += 1;

        let webview = self.browser.webview();
        let current_alloc = webview.allocation();
        if self.size != (width, height)
            || (current_alloc.width(), current_alloc.height()) != (width as i32, height as i32)
        {
            // Update OffscreenWindow default size alongside the child size request and window
            // resize so GTK shrinks as well as grows the offscreen allocation.
            self.window.set_default_size(width as i32, height as i32);
            webview.set_size_request(width as i32, height as i32);
            self.window.resize(width as i32, height as i32);
            self.window.queue_resize();
            self.size = (width, height);
        }

        let resize_deadline = std::time::Instant::now() + RESIZE_TIMEOUT;
        loop {
            let alloc = webview.allocation();
            if validate_viewport_allocation((width, height), (alloc.width(), alloc.height()), None)
                .is_ok()
            {
                break;
            }
            if std::time::Instant::now() >= resize_deadline {
                validate_viewport_allocation(
                    (width, height),
                    (alloc.width(), alloc.height()),
                    None,
                )
                .map_err(|error| format!("resize: {error}"))?;
            }
            glib::timeout_future(RESIZE_POLL).await;
        }

        let route_url = format!("{}/{path}", CanvasDocument::ORIGIN);
        let token = Uuid::new_v4().to_string();
        let host = host_html(&route_url, &token, (width, height), scale);
        *self.active.lock().unwrap_or_else(|error| error.into_inner()) = Some(ActivePage {
            host,
            route: path.to_owned(),
            document,
        });

        let (tx, rx) = tokio::sync::oneshot::channel();
        *self.ready.borrow_mut() = Some((token, tx));

        let root = format!("{}{HOST}?step={}", CanvasDocument::ORIGIN, self.step);
        webview.load_uri(&root);

        let result = async {
            let reported_viewport = tokio::select! {
                result = rx => result.map_err(|_| "load: The browser closed before the page was ready.".to_owned())?,
                _ = glib::timeout_future(TIMEOUT) => {
                    webview.stop_loading();
                    return Err("load: The export page did not finish loading.".to_owned());
                }
            };
            // Let WebKit paint the loaded page and its fonts before asking for the surface.
            glib::timeout_future(Duration::from_millis(34)).await;
            let alloc = webview.allocation();
            validate_viewport_allocation(
                (width, height),
                (alloc.width(), alloc.height()),
                Some(reported_viewport),
            )
            .map_err(|error| format!("resize: {error}"))?;
            let surface = tokio::select! {
                surface = webview.snapshot_future(SnapshotRegion::Visible, SnapshotOptions::NONE) =>
                    surface.map_err(|error| format!("snapshot: The browser could not snapshot the page: {error}"))?,
                _ = glib::timeout_future(TIMEOUT) => {
                    webview.stop_loading();
                    return Err("snapshot: The browser snapshot timed out.".to_owned());
                }
            };
            let image = ImageSurface::create(Format::ARgb32, width as i32, height as i32)
                .map_err(|error| format!("snapshot: {error}"))?;
            let paint = Context::new(&image).map_err(|error| format!("snapshot: {error}"))?;
            paint
                .set_source_surface(surface, 0., 0.)
                .map_err(|error| format!("snapshot: {error}"))?;
            paint.paint().map_err(|error| format!("snapshot: {error}"))?;
            Ok(image)
        }
        .await;

        self.ready.borrow_mut().take();
        *self.active.lock().unwrap_or_else(|error| error.into_inner()) = None;
        result
    }

    fn close(self) {
        self.ready.borrow_mut().take();
        *self.active.lock().unwrap_or_else(|error| error.into_inner()) = None;
        drop(self.browser);
        self.window.close();
    }
}

async fn run_session(
    initial_size: (u32, u32),
    ready_tx: std::sync::mpsc::SyncSender<Result<(), String>>,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<CaptureCommand>,
) {
    let mut session = match ImageSession::new(initial_size) {
        Ok(session) => {
            let _ = ready_tx.send(Ok(()));
            session
        }
        Err(error) => {
            let _ = ready_tx.send(Err(error));
            return;
        }
    };

    let mut active_pdf: Option<(PdfSurface, Context)> = None;
    while let Some(command) = rx.recv().await {
        match command {
            CaptureCommand::BeginPdf { reply } => {
                let outcome = PdfSurface::for_stream(1., 1., Vec::new())
                    .map_err(|error| error.to_string())
                    .and_then(|document| {
                        let paint =
                            Context::new(&document).map_err(|error| error.to_string())?;
                        Ok((document, paint))
                    });
                match outcome {
                    Ok(pdf) => {
                        active_pdf = Some(pdf);
                        let _ = reply.send(Ok(()));
                    }
                    Err(error) => {
                        active_pdf = None;
                        let _ = reply.send(Err(error));
                    }
                }
            }
            CaptureCommand::CapturePdfSlide { page, reply } => {
                let outcome = match active_pdf.as_ref() {
                    Some((document, paint)) => match session
                        .capture_surface(page.document, &page.path, page.size, page.scale)
                        .await
                    {
                        Ok(image) => paint_pdf_page(document, paint, &image),
                        Err(error) => Err(error),
                    },
                    None => Err("No PDF export session is active.".to_owned()),
                };
                if outcome.is_err() {
                    active_pdf = None;
                }
                let _ = reply.send(outcome);
            }
            CaptureCommand::FinishPdf { reply } => {
                let outcome = match active_pdf.take() {
                    Some((document, paint)) => finish_pdf(document, paint),
                    None => Err("No PDF export session is active.".to_owned()),
                };
                let _ = reply.send(outcome);
            }
            CaptureCommand::AbortPdf => {
                active_pdf = None;
            }
            CaptureCommand::CapturePng { page, reply } => {
                let outcome = session
                    .capture_surface(page.document, &page.path, page.size, page.scale)
                    .await
                    .and_then(|image| encode_png(&image));
                let _ = reply.send(outcome);
            }
        }
    }

    drop(active_pdf);
    session.close();
}

async fn snapshot_placement(
    document: CanvasDocument,
    path: &str,
    (width, height): (u32, u32),
) -> Result<PlacementGeometry, String> {
    validate_size((width, height))?;
    let window = gtk::OffscreenWindow::new();
    window.set_default_size(width as i32, height as i32);
    let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
    window.add(&container);

    let route_url = format!("{}/{path}", CanvasDocument::ORIGIN);
    let source = serde_json::json!(route_url);
    let token = Uuid::new_v4().to_string();
    let host = host_html(&route_url, &token, (width, height), 1);
    let active = Arc::new(Mutex::new(Some(ActivePage {
        host,
        route: path.to_owned(),
        document,
    })));
    let (ready, loaded) = tokio::sync::oneshot::channel();
    let ready = Rc::new(RefCell::new(Some(ready)));
    let root = format!("{}{HOST}", CanvasDocument::ORIGIN);
    let builder = WebViewBuilder::new()
        .with_incognito(true)
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_navigation_handler(|url| {
            url == "about:blank" || url.starts_with("desegnos-canvas://editor/")
        })
        .with_custom_protocol(CanvasDocument::SCHEME.into(), move |_, request| {
            protocol_response(&request, &active)
        });
    let browser = match builder.build_gtk(&container) {
        Ok(browser) => browser,
        Err(error) => {
            window.close();
            return Err(format!("The export WebView could not open: {error}"));
        }
    };
    let webview = browser.webview();
    webview.set_size_request(width as i32, height as i32);
    if let Some(settings) = WebViewExt::settings(&webview) {
        settings.set_hardware_acceleration_policy(webkit2gtk::HardwareAccelerationPolicy::Never);
    }
    window.show_all();

    let result = async {
        let manager = webview
            .user_content_manager()
            .ok_or("The browser placement bridge is unavailable.")?;
        manager.connect_script_message_received(Some(PLACEMENT_CHANNEL), move |_, message| {
            if let Some(sender) = ready.borrow_mut().take() {
                let result = message
                    .js_value()
                    .ok_or("The browser returned no placement measurements.".to_owned())
                    .and_then(|value| placement_geometry(value.to_string().as_str()));
                let _ = sender.send(result);
            }
        });
        if !manager.register_script_message_handler_in_world(PLACEMENT_CHANNEL, PLACEMENT_WORLD) {
            return Err("The browser placement bridge could not start.".into());
        }
        // Keep the reporting API in a private world. Code in the sandboxed
        // page can change its rendered DOM but cannot send a forged bound
        // reply or replace the measuring script's browser methods.
        let source = format!(
            "({})({source},{MAX_PLACEMENT_BOXES});",
            include_str!("canvas_placement.js"),
        );
        manager.add_script(&UserScript::for_world(
            &source,
            UserContentInjectedFrames::AllFrames,
            UserScriptInjectionTime::Start,
            PLACEMENT_WORLD,
            &[],
            &[],
        ));
        webview.load_uri(&root);
        tokio::select! {
            result = loaded => result.map_err(|_| "The browser closed before the page was ready.".to_owned())?,
            _ = glib::timeout_future(TIMEOUT) => Err("The export page did not finish loading.".to_owned()),
        }
    }
    .await;
    drop(webview);
    drop(browser);
    window.close();
    result
}

fn encode_png(image: &ImageSurface) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    image
        .write_to_png(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok(bytes)
}

fn paint_pdf_page(
    document: &PdfSurface,
    paint: &Context,
    image: &ImageSurface,
) -> Result<(), String> {
    // CSS pixels are 1/96 inch, while PDF coordinates use 1/72 inch.
    let px_to_pt = 0.75;
    document
        .set_size(
            f64::from(image.width()) * px_to_pt,
            f64::from(image.height()) * px_to_pt,
        )
        .map_err(|error| error.to_string())?;
    paint.save().map_err(|error| error.to_string())?;
    paint.scale(px_to_pt, px_to_pt);
    paint
        .set_source_surface(image, 0., 0.)
        .map_err(|error| error.to_string())?;
    paint.paint().map_err(|error| error.to_string())?;
    paint.restore().map_err(|error| error.to_string())?;
    paint.show_page().map_err(|error| error.to_string())?;
    Ok(())
}

fn finish_pdf(document: PdfSurface, paint: Context) -> Result<Vec<u8>, String> {
    drop(paint);
    let bytes = document
        .finish_output_stream()
        .map_err(|error| error.to_string())?;
    bytes
        .downcast::<Vec<u8>>()
        .map(|bytes| *bytes)
        .map_err(|_| "Invalid PDF buffer.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn placement_keeps_offscreen_boxes_and_all_matching_authored_nodes() {
        let uuid = Uuid::new_v4();
        let geometry = placement_geometry(&json!([
            [uuid, "", [9000.25, 400., 80., 42.]],
            [null, "button|Continue", [-100., 20., 0.5, 30.]],
            [null, "button|Continue", [30., 70., 80., 42.]],
        ]).to_string()).unwrap();
        assert_eq!(geometry.tracked[&uuid].x, 9000.25);
        assert_eq!(geometry.authored["button|Continue"].len(), 2);
        assert_eq!(geometry.authored["button|Continue"][0].width, 0.5);
    }

    #[test]
    fn placement_fails_if_a_duplicate_hook_could_mask_a_misplaced_copy() {
        let uuid = Uuid::new_v4();
        let error = placement_geometry(&json!([
            [uuid, "", [30., 70., 80., 42.]],
            [uuid, "", [9000., 400., 80., 42.]],
        ]).to_string()).unwrap_err();
        assert!(error.contains("same layer ID"));
    }

    #[test]
    fn direct_image_surface_pdf_matches_png_round_trip() {
        let direct_doc = PdfSurface::for_stream(1., 1., Vec::new()).unwrap();
        let direct_ctx = Context::new(&direct_doc).unwrap();
        let roundtrip_doc = PdfSurface::for_stream(1., 1., Vec::new()).unwrap();
        let roundtrip_ctx = Context::new(&roundtrip_doc).unwrap();

        for (width, height, (r, g, b)) in
            [(320, 180, (0.2, 0.4, 0.8)), (240, 160, (0.8, 0.5, 0.1))]
        {
            let image = ImageSurface::create(Format::ARgb32, width, height).unwrap();
            let ctx = Context::new(&image).unwrap();
            ctx.set_source_rgb(r, g, b);
            ctx.paint().unwrap();
            drop(ctx);

            paint_pdf_page(&direct_doc, &direct_ctx, &image).unwrap();

            let png = encode_png(&image).unwrap();
            let decoded = ImageSurface::create_from_png(&mut std::io::Cursor::new(png)).unwrap();
            paint_pdf_page(&roundtrip_doc, &roundtrip_ctx, &decoded).unwrap();
        }

        let direct_pdf = finish_pdf(direct_doc, direct_ctx).unwrap();
        let roundtrip_pdf = finish_pdf(roundtrip_doc, roundtrip_ctx).unwrap();
        assert!(direct_pdf.starts_with(b"%PDF-"));
        assert_eq!(direct_pdf, roundtrip_pdf);
    }

    #[test]
    fn mixed_size_viewport_validation_rejects_stale_allocations() {
        assert!(validate_viewport_allocation((640, 400), (640, 400), Some((640, 400))).is_ok());
        assert!(validate_viewport_allocation((220, 140), (220, 140), Some((220, 140))).is_ok());
        // Stale larger GTK allocation when shrinking 640x400 -> 220x140 must fail instead of cropping.
        let stale_alloc =
            validate_viewport_allocation((220, 140), (640, 400), Some((220, 140))).unwrap_err();
        assert!(stale_alloc.contains("640x400"));
        assert!(stale_alloc.contains("220x140"));
        // Stale CSS viewport reported by WebKit must also fail.
        let stale_viewport =
            validate_viewport_allocation((220, 140), (220, 140), Some((640, 400))).unwrap_err();
        assert!(stale_viewport.contains("640x400"));
        assert!(stale_viewport.contains("220x140"));
        // Ready IPC message parser validates token and extracts viewport dimensions.
        let token = "tok-123";
        assert_eq!(
            parse_ready_message(
                &json!({"token": token, "width": 220, "height": 140}).to_string(),
                token,
            ),
            Some((220, 140))
        );
        assert_eq!(
            parse_ready_message(
                &json!({"token": "wrong", "width": 220, "height": 140}).to_string(),
                token,
            ),
            None
        );
    }

    #[test]
    fn streaming_capture_compiles_and_releases_one_slide_at_a_time() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct TrackedDoc(Arc<AtomicUsize>);
        impl Drop for TrackedDoc {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }

        struct RecordingSink {
            live: Arc<AtomicUsize>,
            peak_live: usize,
            captured_sizes: Vec<(u32, u32)>,
            aborted: bool,
        }

        impl CaptureSink<TrackedDoc> for RecordingSink {
            fn begin_pdf(&mut self) -> Result<(), String> {
                Ok(())
            }

            fn capture_pdf_slide(
                &mut self,
                document: TrackedDoc,
                target: &CaptureTarget,
            ) -> Result<(), String> {
                let current = self.live.load(Ordering::SeqCst);
                self.peak_live = self.peak_live.max(current);
                self.captured_sizes.push(target.size);
                drop(document);
                Ok(())
            }

            fn finish_pdf(&mut self) -> Result<Vec<u8>, String> {
                Ok(b"%PDF-streamed".to_vec())
            }

            fn abort_pdf(&mut self) {
                self.aborted = true;
            }

            fn capture_png(
                &mut self,
                document: TrackedDoc,
                target: &CaptureTarget,
            ) -> Result<Vec<u8>, String> {
                let current = self.live.load(Ordering::SeqCst);
                self.peak_live = self.peak_live.max(current);
                self.captured_sizes.push(target.size);
                drop(document);
                Ok(b"PNG".to_vec())
            }
        }

        let live = Arc::new(AtomicUsize::new(0));
        let make_target = |name: &str, size| CaptureTarget {
            page_id: Uuid::new_v4(),
            path: name.to_owned(),
            size,
            scale: 1,
        };
        let plan = CapturePlan {
            slides: Some((
                "deck.pdf".into(),
                vec![
                    make_target("s1.html", (640, 400)),
                    make_target("s2.html", (220, 140)),
                    make_target("s3.html", (640, 400)),
                ],
            )),
            images: vec![("card.png".into(), make_target("card.html", (320, 240)))],
        };

        let mut sink = RecordingSink {
            live: Arc::clone(&live),
            peak_live: 0,
            captured_sizes: Vec::new(),
            aborted: false,
        };
        let results = stream_capture_plan(
            plan,
            |_target| {
                // Previous document must already be dropped before the next page compiles.
                assert_eq!(live.load(Ordering::SeqCst), 0);
                live.fetch_add(1, Ordering::SeqCst);
                Ok(TrackedDoc(Arc::clone(&live)))
            },
            &mut sink,
        );

        assert_eq!(sink.peak_live, 1);
        assert_eq!(live.load(Ordering::SeqCst), 0);
        assert!(!sink.aborted);
        assert_eq!(
            sink.captured_sizes,
            vec![(640, 400), (220, 140), (640, 400), (320, 240)]
        );
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].0, "deck.pdf");
        assert!(results[0].1.is_ok());
        assert_eq!(results[1].0, "card.png");
        assert!(results[1].1.is_ok());
    }
}
