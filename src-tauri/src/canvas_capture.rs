use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
    time::Duration,
};

use cairo::{Context, Format, ImageSurface, PdfSurface};
use desegnos_core::{CanvasDocument, ExportPlan, OutputType, Page, Project};
use gtk::{glib, prelude::*};
use tauri::AppHandle;
use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};
use wry::{WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix, http::Response};

const HOST: &str = "/__capture__";
const TIMEOUT: Duration = Duration::from_secs(6);

pub(super) fn render(
    app: &AppHandle,
    project: &Project,
    plan: &ExportPlan,
    include_slides: bool,
) -> (BTreeMap<String, Vec<u8>>, Vec<String>) {
    let mut files = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut record = |file: &str, result: Result<Vec<u8>, String>| {
        match result {
            Ok(bytes) if bytes.len() <= desegnos_core::limits::MAX_EXPORT_BYTES => {
                files.insert(file.to_owned(), bytes);
            }
            Ok(_) => warnings.push(format!("{file} used the built-in renderer because the browser output exceeded the export limit.")),
            Err(error) => warnings.push(format!("{file} used the built-in renderer. {error}")),
        }
    };
    let capture = |page: &Page| {
        let size = page.base_size();
        png(
            app,
            CanvasDocument::for_page(project, page.id).map_err(|error| error.to_string())?,
            desegnos_core::page_file(page).to_lowercase(),
            (size.width, size.height),
        )
    };
    if include_slides
        && let Some(output) = plan
            .pages
            .iter()
            .find(|page| page.output == OutputType::Slide)
    {
        let requested: BTreeSet<_> = plan.pages.iter().map(|page| page.page_id).collect();
        // Use the same navigation-aware deck order and the same sizes as the fallback.
        let pages = desegnos_core::slide_order(project);
        let included = pages
            .into_iter()
            .filter(|page| requested.contains(&page.id))
            .peekable();
        if included.clone().next().is_some() {
            record(&output.file, pdf(included.map(capture)));
        }
    }
    for output in plan
        .pages
        .iter()
        .filter(|page| page.output == OutputType::Image)
    {
        let result = project
            .page(output.page_id)
            .map_err(|error| error.to_string())
            .and_then(capture);
        record(&output.file, result);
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
        let page = project.page(page_id).map_err(|error| error.to_string())?;
        let size = page.sizes.iter().find(|size| size.id == size_id)
            .ok_or("The requested canvas size is unavailable.")?;
        png(
            &app,
            CanvasDocument::for_editor_layout(&project, page_id, size_id).map_err(|error| error.to_string())?,
            desegnos_core::page_file(page).to_lowercase(),
            (size.width, size.height),
        )
    }).await.map_err(|error| format!("The browser capture stopped: {error}"))?
}

fn png(
    app: &AppHandle,
    document: CanvasDocument,
    path: String,
    size: (u32, u32),
) -> Result<Vec<u8>, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        glib::MainContext::default().spawn_local(async move {
            let _ = tx.send(snapshot(document, &path, size).await);
        });
    })
    .map_err(|error| format!("The browser event loop is unavailable: {error}"))?;
    rx.recv_timeout(TIMEOUT * 2 + Duration::from_secs(1))
        .map_err(|_| "The browser did not finish capturing the page.".to_owned())?
}

async fn snapshot(
    document: CanvasDocument,
    path: &str,
    (width, height): (u32, u32),
) -> Result<Vec<u8>, String> {
    // Keep snapshot allocation within the editor's raster budget even for unusually
    // large projects. Leaving the artifact absent lets the existing exporter finish.
    if width == 0 || height == 0 || width > desegnos_core::limits::MAX_RENDER_EDGE
        || height > desegnos_core::limits::MAX_RENDER_EDGE
        || u64::from(width) * u64::from(height) > 32_000_000
    {
        return Err("The boundary is too large for browser capture.".into());
    }
    let window = gtk::OffscreenWindow::new();
    window.set_default_size(width as i32, height as i32);
    let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
    window.add(&container);

    let source = serde_json::json!(format!("{}/{path}", CanvasDocument::ORIGIN));
    let token = uuid::Uuid::new_v4().to_string();
    let secret = serde_json::json!(token);
    let host = format!(
        r#"<!doctype html><meta charset="utf-8"><style>html,body,iframe{{display:block;border:0;margin:0;width:100%;height:100%;overflow:hidden}}</style>
<iframe sandbox="allow-scripts" title="Export page"></iframe><script>
const frame = document.querySelector("iframe");
addEventListener("message", event => {{
    if (event.source === frame.contentWindow && event.data === "capture-ready") {{
        ipc.postMessage({secret});
    }}
}});
frame.src = {source};
</script>"#
    );
    let (ready, loaded) = tokio::sync::oneshot::channel();
    let ready = RefCell::new(Some(ready));
    let route = path.to_owned();
    let root = format!("{}{HOST}", CanvasDocument::ORIGIN);
    let builder = WebViewBuilder::new()
        .with_incognito(true)
        .with_url(root)
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_navigation_handler(|url| {
            url == "about:blank" || url.starts_with("desegnos-canvas://editor/")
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
            if request.body() == &token
                && let Some(sender) = ready.borrow_mut().take()
            {
                let _ = sender.send(());
            }
        })
        .with_custom_protocol(CanvasDocument::SCHEME.into(), move |_, request| {
            let uri = request.uri();
            let path = uri.path();
            let file = if request.method() != wry::http::Method::GET || uri.host() != Some("editor")
            {
                None
            } else if path == HOST {
                Some(("text/html; charset=utf-8", host.as_bytes()))
            } else {
                let name = path.trim_start_matches('/');
                document
                    .file(&route, name)
                    .map(|bytes| (CanvasDocument::content_type(name), bytes))
            };
            let response = Response::builder().header("Cache-Control", "no-store");
            if let Some((mime, bytes)) = file {
                response
                    .header("Content-Type", mime)
                    .header("Access-Control-Allow-Origin", "*")
                    .header("X-Content-Type-Options", "nosniff")
                    .header("Content-Security-Policy", CanvasDocument::CSP)
                    .body(Cow::Owned(bytes.to_vec()))
                    .expect("capture response")
            } else {
                response
                    .status(404)
                    .body(Cow::Borrowed(&[][..]))
                    .expect("missing capture asset")
            }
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
        use webkit2gtk::SettingsExt as _;
        settings.set_hardware_acceleration_policy(webkit2gtk::HardwareAccelerationPolicy::Never);
    }
    window.show_all();

    let result = async {
        tokio::select! {
            result = loaded => result.map_err(|_| "The browser closed before the page was ready.".to_owned())?,
            _ = glib::timeout_future(TIMEOUT) => return Err("The export page did not finish loading.".to_owned()),
        }
        // Let WebKit paint the loaded page and its fonts before asking for the surface.
        glib::timeout_future(Duration::from_millis(34)).await;
        let surface = tokio::select! {
            surface = webview.snapshot_future(SnapshotRegion::Visible, SnapshotOptions::NONE) =>
                surface.map_err(|error| format!("The browser could not snapshot the page: {error}"))?,
            _ = glib::timeout_future(TIMEOUT) => return Err("The browser snapshot timed out.".to_owned()),
        };
        let image = ImageSurface::create(Format::ARgb32, width as i32, height as i32)
            .map_err(|error| error.to_string())?;
        let paint = Context::new(&image).map_err(|error| error.to_string())?;
        paint.set_source_surface(surface, 0., 0.).map_err(|error| error.to_string())?;
        paint.paint().map_err(|error| error.to_string())?;
        let mut bytes = Vec::new();
        image.write_to_png(&mut bytes).map_err(|error| error.to_string())?;
        Ok(bytes)
    }.await;
    drop(webview);
    drop(browser);
    window.close();
    result
}

fn pdf(pages: impl IntoIterator<Item = Result<Vec<u8>, String>>) -> Result<Vec<u8>, String> {
    let document = PdfSurface::for_stream(1., 1., Vec::new()).map_err(|error| error.to_string())?;
    let paint = Context::new(&document).map_err(|error| error.to_string())?;
    for png in pages {
        let image = ImageSurface::create_from_png(&mut Cursor::new(png?))
            .map_err(|error| error.to_string())?;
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
    }
    let bytes = document
        .finish_output_stream()
        .map_err(|error| error.to_string())?;
    bytes
        .downcast::<Vec<u8>>()
        .map(|bytes| *bytes)
        .map_err(|_| "Invalid PDF buffer.".into())
}
