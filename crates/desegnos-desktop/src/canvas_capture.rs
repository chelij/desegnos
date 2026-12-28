use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use desegnos_core::{CanvasDocument, ExportPlan, OutputType, Page, Project, Rect};
use image::{ColorType, ImageEncoder, codecs::png::PngEncoder};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::host::AppHandle;

const EDITOR_URL: &str = "desegnos-canvas://editor/__editor_canvas__";
const TIMEOUT: Duration = Duration::from_secs(12);
const MAX_PLACEMENT_BOXES: usize = desegnos_core::limits::MAX_ELEMENTS;
const MAX_PLACEMENT_BYTES: usize = 8 * 1_024 * 1_024;
const MAX_HEADER_BYTES: usize = 512 * 1024;
const MAX_PAINT_BYTES: usize = 128 * 1024 * 1024;
const MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;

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
    dark: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CaptureTarget {
    page_id: Uuid,
    path: String,
    size: (u32, u32),
    scale: u32,
    hide_tagged: bool,
    dark: bool,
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
        let mut names = Vec::with_capacity(usize::from(self.slides.is_some()) + self.images.len());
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
    let mut results = Vec::with_capacity(usize::from(plan.slides.is_some()) + plan.images.len());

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
        let png_result = compile(&target).and_then(|document| sink.capture_png(document, &target));
        results.push((file, png_result));
    }

    results
}

fn validate_size((width, height): (u32, u32)) -> Result<(), String> {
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

#[cfg(test)]
#[derive(Deserialize)]
struct CaptureReadyMessage {
    token: String,
    width: u32,
    height: u32,
}

#[cfg(test)]
fn parse_ready_message(body: &str, expected_token: &str) -> Option<(u32, u32)> {
    let parsed: CaptureReadyMessage = serde_json::from_str(body).ok()?;
    (parsed.token == expected_token).then_some((parsed.width, parsed.height))
}

// Chromium's print compositor does not preserve -webkit-cross-fade
// opacity or background blend composition. Keep ordinary pages vector;
// capture affected slide artwork with the same screen compositor as PNG.
use desegnos_core::layered_print_paint;

pub(super) fn deck_needs_layered_print(project:&Project,plan:&ExportPlan)->bool{
    plan.pages.iter().filter(|p|p.output==OutputType::Slide).any(|output|{
        project.page(output.page_id).ok().and_then(|page|page.base_size().code())
            .is_some_and(|code|layered_print_paint(&code.html,&code.css))
    })
}

fn raster_slide_html(image_url:&str,w:u32,h:u32)->String{
    format!(r#"<!doctype html><meta charset="utf-8"><style>
html,body{{margin:0;padding:0;width:{w}px;height:{h}px;overflow:hidden;print-color-adjust:exact;-webkit-print-color-adjust:exact}}
img{{display:block;width:{w}px;height:{h}px}}
</style><img src="{image_url}" alt=""><script>
addEventListener("load",()=>parent.postMessage("capture-ready","*"));
</script>"#)
}

// Chromium omits the propagated canvas background when printing an
// opaque-origin sandboxed iframe. A trusted parent can paint the missing
// *solid* canvas colour behind the frame without loosening its sandbox or
// changing the vector content/text. Resolve the winning colour using the
// actual browser inside that same sandbox, rather than guessing CSS cascade.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
struct PdfCanvasColor([f64; 4]);

impl PdfCanvasColor {
    fn css(self) -> Option<String> {
        let [r, g, b, alpha] = self.0;
        if [r, g, b].iter().any(|v| !v.is_finite() || *v < 0.0 || *v > 255.0 || v.fract() != 0.0)
            || !alpha.is_finite() || !(0.0..=1.0).contains(&alpha)
        {
            return None;
        }
        Some(format!("rgba({r},{g},{b},{alpha})"))
    }
}

#[derive(Deserialize)]
struct PdfBackdropReady {
    token: String,
    width: u32,
    height: u32,
    color: Option<PdfCanvasColor>,
}

#[derive(Deserialize)]
struct PdfDeckReady {
    token: String,
    unsupported: Vec<usize>,
    missing_raster: Vec<usize>,
}

// Install only in the transient capture document. Register before authored
// scripts run where possible, remove the tag immediately, and report after
// load/fonts/paint. Numeric RGB/alpha is the positive safe proof; root/body
// images (including gradients), unusual containment or unknown colour spaces
// must use the exact screen raster, not an incorrectly positioned gradient.
fn with_pdf_canvas_color_report(html: &str, token: &str) -> String {
    let token = json!(token);
    let script = format!(r#"<script>
(() => {{
    const tag = document.currentScript;
    if (tag) tag.remove();
    const send = color => {{
        let scheme = "";
        let prefersDark = false;
        try {{ scheme = (getComputedStyle(document.documentElement).colorScheme || "").trim(); }} catch {{}}
        try {{ prefersDark = !!matchMedia("(prefers-color-scheme: dark)").matches; }} catch {{}}
        parent.postMessage({{kind:"desegnos-pdf-canvas-color",token:{token},color,scheme,prefersDark}}, "*");
    }};
    const parseColor = value => {{
        if (value === "transparent") return [0,0,0,0];
        const m = /^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)(?:\s*,\s*(\d*\.?\d+))?\s*\)$/.exec(value);
        if (!m) return null;
        const values = [Number(m[1]),Number(m[2]),Number(m[3]),m[4] === undefined ? 1 : Number(m[4])];
        return values.slice(0,3).every(v => Number.isInteger(v) && v >= 0 && v <= 255)
            && Number.isFinite(values[3]) && values[3] >= 0 && values[3] <= 1 ? values : null;
    }};
    const evidence = () => {{
        try {{
            const root = document.documentElement;
            const body = document.body;
            if (!root || !body || root.localName !== "html" || body.localName !== "body"
                || body.parentElement !== root) return send(null);
            const rs = getComputedStyle(root), bs = getComputedStyle(body);
            const ordinary = s => s.contain === "none" && s.contentVisibility === "visible"
                && s.visibility === "visible" && s.opacity === "1"
                && s.filter === "none" && s.mixBlendMode === "normal"
                && s.transform === "none" && s.clipPath === "none"
                && s.maskImage === "none";
            if (!ordinary(rs) || !ordinary(bs)) return send(null);
            if (rs.display === "none") return send([0,0,0,0]);
            const r = parseColor(rs.backgroundColor);
            if (r === null || rs.backgroundImage !== "none") return send(null);
            // CSS HTML canvas propagation: the body's background replaces
            // the root canvas background only if the root has no image
            // and its colour is fully transparent.
            if (r[3] > 0 || bs.display === "none") return send(r);
            if (bs.backgroundImage !== "none") return send(null);
            return send(parseColor(bs.backgroundColor));
        }} catch {{ return send(null); }}
    }};
    const ready = () => {{
        // Offscreen opaque-origin frames may not receive animation frames.
        // Force style/layout to discover fonts, then sample computed style
        // after fonts are ready; a bounded timeout requests pixel capture.
        try {{ document.documentElement.getBoundingClientRect(); }} catch {{ return send(null); }}
        let reported = false;
        const complete = callback => {{
            if (reported) return;
            reported = true;
            clearTimeout(timer);
            callback();
        }};
        const timer = setTimeout(() => complete(() => send(null)), 2000);
        Promise.resolve(document.fonts?.ready)
            .then(() => complete(evidence), () => complete(() => send(null)));
    }};
    if (document.readyState === "complete") ready();
    else addEventListener("load", ready, {{once:true}});
}})();
</script>"#);
    // CanvasDocument is compiled HTML. Prefer its head so registering the
    // listener does not change the body child list (even transiently).
    let lower = html.to_ascii_lowercase();
    if let Some(head) = lower.find("<head>") {
        let pos = head + "<head>".len();
        let mut result = html.to_owned();
        result.insert_str(pos, &script);
        result
    } else if let Some(end) = lower.rfind("</body>") {
        let mut result = html.to_owned();
        result.insert_str(end, &script);
        result
    } else {
        format!("{html}{script}")
    }
}

// The underlay is sampled in screen media. Explicit media-type changes
// can alter propagation or foreground paint when CEF switches to print;
// preserve those pages as their screen pixels instead. Include linked CSS.
fn has_print_sensitive_css(document: &CanvasDocument) -> bool {
    fn media_type(source: &str) -> bool {
        let lower = source.to_ascii_lowercase();
        lower.split("@media").skip(1).any(|tail| {
            tail.split('{').next().unwrap_or_default()
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .any(|word| matches!(word, "print" | "screen"))
        })
    }
    media_type(&document.html) || media_type(&document.css) ||
        document.assets.iter().any(|(name, bytes)|
            name.to_ascii_lowercase().ends_with(".css") &&
                std::str::from_utf8(bytes.as_slice()).is_ok_and(media_type))
}

fn pdf_backdrop_host_html(route: &str, token: &str) -> String {
    let route = json!(route);
    let token = json!(token);
    format!(r#"<!doctype html><meta charset="utf-8"><style>
html,body,iframe{{display:block;border:0;margin:0;width:100%;height:100%;overflow:hidden}}
</style><iframe sandbox="allow-scripts" title="Export page"></iframe><script>
const frame = document.querySelector("iframe");
const token = {token};
let sent = false;
function notify(color) {{
    if (sent) return;
    sent = true;
    window.ipc.postMessage(JSON.stringify({{token,width:innerWidth,height:innerHeight,color}}));
}}
addEventListener("message", event => {{
    if (event.source === frame.contentWindow && event.data?.kind === "desegnos-pdf-canvas-color"
        && event.data.token === token) notify(event.data.color ?? null);
}});
setTimeout(() => notify(null), 3000);
frame.src = {route};
</script>"#)
}

fn has_prefers_color_scheme_css(document: &CanvasDocument) -> bool {
    fn uses_pref(source: &str) -> bool {
        let lower = source.to_ascii_lowercase();
        lower.contains("prefers-color-scheme") || lower.contains("light-dark(")
    }
    uses_pref(&document.html)
        || uses_pref(&document.css)
        || document.assets.iter().any(|(name, bytes)| {
            name.to_ascii_lowercase().ends_with(".css")
                && std::str::from_utf8(bytes.as_slice()).is_ok_and(uses_pref)
        })
}

// Vector slides report again from the actual deck frame. This protects a
// dynamic document that computed a different colour during preflight: do not
// print a silent stale underlay. Raster slides already include the artwork.
struct StagedPdfSlide {
    url: String,
    size: (u32, u32),
    dark: bool,
    uses_prefers_color_scheme: bool,
    backdrop_token: Option<String>,
    // Preserve the original uninstrumented document only until printing.
    // Assets remain Arc-shared with the capture source.
    vector_source: Option<(CanvasDocument, CaptureTarget)>,
}

fn deck_host_html(slides: &[StagedPdfSlide], token: &str) -> String {
    let secret = json!(token);
    let mut page_rules = String::from(
        "html,body{margin:0;padding:0;background:transparent}.slide{margin:0;padding:0;overflow:hidden;break-after:page;page-break-after:always;print-color-adjust:exact;-webkit-print-color-adjust:exact}.slide:last-child{break-after:auto;page-break-after:auto}.slide iframe{display:block;border:0;margin:0;width:100%;height:100%;overflow:hidden}",
    );
    let mut frames = String::new();
    let mut tokens = Vec::with_capacity(slides.len());
    let mut expected_prefers_dark = Vec::with_capacity(slides.len());
    for (idx, slide) in slides.iter().enumerate() {
        let (w, h) = slide.size;
        let w_pt = f64::from(w) * 0.75;
        let h_pt = f64::from(h) * 0.75;
        page_rules.push_str(&format!("@page slide{idx}{{size:{w_pt}pt {h_pt}pt;margin:0}}"));
        let escaped_url = slide.url.replace('&', "&amp;").replace('"', "&quot;");
        frames.push_str(&format!(
            "<div class=\"slide\" style=\"page:slide{idx};width:{w}px;height:{h}px\"><iframe sandbox=\"allow-scripts\" data-src=\"{escaped_url}\" title=\"Slide {idx}\"></iframe></div>"
        ));
        tokens.push(slide.backdrop_token.as_deref());
        expected_prefers_dark.push(slide.uses_prefers_color_scheme.then_some(slide.dark));
    }
    let tokens = json!(tokens);
    let expected_prefers_dark = json!(expected_prefers_dark);
    format!(
        r#"<!doctype html><meta charset="utf-8"><style>{page_rules}</style>{frames}<script>
const frames = Array.from(document.querySelectorAll("iframe"));
const tokens = {tokens};
const expectedPrefersDark = {expected_prefers_dark};
const ready = new Set();
const unsupported = new Set();
let sent = false;
function finish() {{
    if (sent) return;
    sent = true;
    const missing_raster = [];
    tokens.forEach((token, idx) => {{
        if (ready.has(idx)) return;
        if (token) unsupported.add(idx + 1);
        else missing_raster.push(idx + 1);
    }});
    requestAnimationFrame(() => requestAnimationFrame(() => {{
        window.ipc.postMessage(JSON.stringify({{ token: {secret}, unsupported:Array.from(unsupported), missing_raster }}));
    }}));
}}
function mark(idx) {{
    ready.add(idx);
    if (ready.size === frames.length) finish();
}}
function rgb(value) {{
    if (!Array.isArray(value) || value.length !== 4
        || !value.slice(0,3).every(v => Number.isInteger(v) && v >= 0 && v <= 255)
        || typeof value[3] !== "number" || !Number.isFinite(value[3]) || value[3] < 0 || value[3] > 1) return null;
    return "rgba(" + value.join(",") + ")";
}}
function sanitizeScheme(raw) {{
    if (typeof raw !== "string") return null;
    const tokens = raw.trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (!tokens.length || tokens.length > 3) return null;
    if (!tokens.every(t => t === "normal" || t === "light" || t === "dark" || t === "only")) return null;
    if (tokens.includes("normal")) return tokens.length === 1 ? "light" : null;
    if (tokens.includes("only") && !tokens.includes("light") && !tokens.includes("dark")) return null;
    return tokens.join(" ");
}}
addEventListener("message", event => {{
    if (sent) return;
    const idx = frames.findIndex(f => f.contentWindow === event.source);
    if (idx < 0) return;
    if (!tokens[idx]) {{
        if (event.data === "capture-ready") mark(idx);
        return;
    }}
    if (event.data?.kind !== "desegnos-pdf-canvas-color" || event.data.token !== tokens[idx]) return;
    const matched = sanitizeScheme(event.data.scheme);
    const wantDark = expectedPrefersDark[idx];
    const schemeForcesConflict = wantDark !== null && (
        (matched === "dark" || matched === "only dark") && !wantDark
        || (matched === "light" || matched === "only light") && wantDark
    );
    if (wantDark !== null && (event.data.prefersDark !== wantDark || schemeForcesConflict)) {{
        unsupported.add(idx + 1);
        mark(idx);
        return;
    }}
    if (matched) frames[idx].style.colorScheme = matched;
    const color = rgb(event.data.color);
    if (color === null) unsupported.add(idx + 1);
    else frames[idx].parentElement.style.backgroundColor = color;
    mark(idx);
}});
// Install the receipt listener before starting navigation. Raster frames
// are trusted and report once their image has loaded; never count the
// initial empty about:blank frame or print an unready raster silently.
setTimeout(finish, 8000);
frames.forEach(frame => {{ frame.src = frame.dataset.src; }});
</script>"#
    )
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
        if ![x, y, width, height, x + width, y + height]
            .into_iter()
            .all(f64::is_finite)
            || width <= 0.
            || height <= 0.
        {
            return Err(invalid());
        }
        let bounds = Rect {
            x,
            y,
            width,
            height,
        };
        if let Some(id) = id {
            if geometry.tracked.insert(id, bounds).is_some() {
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
        hide_tagged: false,
        dark: page.color_scheme() == "dark",
    })
}

pub(super) fn render(
    _app: &AppHandle,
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

    let mut code_image_svgs: BTreeMap<String, (Uuid, String, u32, u32)> = BTreeMap::new();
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
                if size.code().is_some()
                    && let Some(svg) = &output.companion_file
                {
                    code_image_svgs.insert(
                        output.file.clone(),
                        (output.page_id, svg.clone(), size.width, size.height),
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
                                    hide_tagged: false,
                                    dark: target.dark,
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
        let mut svg_warnings = Vec::new();
        let (captures,pdf_warnings)=capture_batch(project,capture_plan);
        for (file, result) in captures {
            if let (Ok(png_bytes), Some((page_id, svg_file, width, height))) =
                (&result, code_image_svgs.get(&file))
            {
                let (svg_bytes, fallback_warning) = crate::browser_capture::social_code_svg(
                    project, *page_id, png_bytes, *width, *height,
                );
                if let Some(reason) = fallback_warning {
                    svg_warnings.push(format!("{svg_file}: {reason}"));
                }
                record(svg_file, Ok(svg_bytes));
            }
            record(&file, result);
        }
        drop(record);
        warnings.extend(svg_warnings);
        warnings.extend(pdf_warnings);
    }

    (files, warnings)
}

pub(crate) fn capture_dom_vector_svg(
    document: &CanvasDocument,
    path: &str,
    size: (u32, u32),
    fallback_bg: &str,
    dark: bool,
) -> Result<Vec<u8>, String> {
    let mut session = CefCaptureSession::start(size)?;
    session.set_dark(dark)?;
    let raw_json = session.eval_isolated_page(
        document,
        path,
        size,
        crate::browser_capture::DOM_PAINT_WALKER_CORE_JS,
    )?;
    crate::browser_capture::finalize_dom_svg_dump(
        &raw_json,
        &document.assets,
        size.0,
        size.1,
        fallback_bg,
    )
}

pub(super) async fn preview(
    _app: AppHandle,
    project: Project,
    page_id: Uuid,
    size_id: Uuid,
) -> Result<Vec<u8>, String> {
    tokio::task::spawn_blocking(move || {
        let page = prepare_editor_layout(&project, page_id, size_id)?;
        let mut session = CefCaptureSession::start(page.size)?;
        session.set_dark(page.dark)?;
        session.capture_png_page(page.document, &page.path, page.size, page.scale)
    })
    .await
    .map_err(|error| format!("The browser capture stopped: {error}"))?
}

pub(super) async fn preview_geometry(
    _app: AppHandle,
    project: Project,
    page_id: Uuid,
    size_id: Uuid,
) -> Result<PlacementGeometry, String> {
    tokio::task::spawn_blocking(move || {
        let page = prepare_editor_layout(&project, page_id, size_id)?;
        let mut session = CefCaptureSession::start(page.size)?;
        session.capture_placement_page(page.document, &page.path, page.size)
    })
    .await
    .map_err(|error| format!("The browser capture stopped: {error}"))?
}

/// Measure the selected layer's resting CSS query-container ancestors in a
/// private CEF page. The values are geometry only; CascadeLens resolves the
/// actual declarations (not transient animated computed styles).
pub(super) async fn preview_layer_containers(
    project: Project,
    page_id: Uuid,
    size_id: Uuid,
    id: Uuid,
) -> Result<desegnos_core::BrowserLayerContainers, String> {
    tokio::task::spawn_blocking(move || {
        let page = prepare_editor_layout(&project, page_id, size_id)?;
        let mut session = CefCaptureSession::start(page.size)?;
        let clean_path = page.path.trim_start_matches('/');
        let url = format!("{}/{clean_path}", CanvasDocument::ORIGIN);
        let source = format!(
            "({})({}, {})",
            include_str!("canvas_container_geometry.js"),
            json!(url),
            json!([id]),
        );
        let raw = session.eval_isolated_page(&page.document, clean_path, page.size, &source)?;
        parse_container_geometry(&raw)?.remove(&id)
            .ok_or_else(|| "Could not measure the layer's CSS query containers.".to_owned())
    })
    .await
    .map_err(|error| format!("The browser capture stopped: {error}"))?
}

type LayerContainers = BTreeMap<Uuid, desegnos_core::BrowserLayerContainers>;

fn parse_container_geometry(raw: &str) -> Result<LayerContainers, String> {
    if raw.len() > MAX_PLACEMENT_BYTES {
        return Err("CSS query container measurement exceeded its size limit.".into());
    }
    let geometry: LayerContainers = serde_json::from_str(raw)
        .map_err(|_| "Could not measure the layer's CSS query containers.".to_owned())?;
    if geometry.len() > MAX_PLACEMENT_BOXES
        || !geometry.values().all(|layer| std::iter::once(layer.outer.as_slice())
            .chain(layer.child.as_deref())
            .all(|items| items.len() <= 64 && items.iter().all(|c| c.width.is_finite() && c.width >= 0.)))
    {
        return Err("Invalid CSS query container geometry.".into());
    }
    Ok(geometry)
}

/// Read the rendered visible layer boxes and all of their query-container chains
/// from one isolated CEF page, after animations and transitions have settled.
/// Shared ancestors are measured once. No computed animated CSS values escape.
pub(super) async fn preview_canvas_state(
    project: Project, page_id: Uuid, size_id: Uuid, measure_containers: bool,
) -> Result<(PlacementGeometry, LayerContainers), String> {
    tokio::task::spawn_blocking(move || {
        let page = prepare_editor_layout(&project, page_id, size_id)?;
        let mut session = CefCaptureSession::start(page.size)?;
        let clean_path = page.path.trim_start_matches('/');
        let url = format!("{}/{clean_path}", CanvasDocument::ORIGIN);
        let source = format!(r#"(async () => {{
            await document.fonts.ready;
            const style = document.createElement("style");
            style.textContent = "*,:before,:after{{animation:none!important;transition:none!important}}";
            document.head.append(style);
            for (const animation of document.getAnimations()) animation.cancel();
            const boxes = JSON.parse(await ({placement})({url}, {max}));
            if (!Array.isArray(boxes)) return "null";
            const containers = {queries}
                ? JSON.parse(await ({container})({url}, boxes.filter(row => row[0]).map(row => row[0])))
                : {{}};
            if (containers === null) return "null";
            return JSON.stringify({{boxes, containers}});
        }})()"#,
            placement = include_str!("canvas_placement.js"),
            container = include_str!("canvas_container_geometry.js"),
            url = json!(url), max = MAX_PLACEMENT_BOXES, queries = measure_containers,
        );
        let raw = session.eval_isolated_page(&page.document, clean_path, page.size, &source)?;
        if raw.len() > MAX_PAYLOAD_BYTES {
            return Err("Canvas state measurement exceeded its size limit.".into());
        }
        let value: Value = serde_json::from_str(&raw).map_err(|_| "The browser could not measure the canvas state.")?;
        let boxes = placement_geometry(&value["boxes"].to_string())?;
        let containers = parse_container_geometry(&value["containers"].to_string())?;
        if measure_containers && (boxes.tracked.len() != containers.len()
            || boxes.tracked.keys().any(|id| !containers.contains_key(id)))
        {
            return Err("Some visible layers have no measured CSS query containers.".into());
        }
        Ok((boxes, containers))
    }).await.map_err(|error| format!("The browser capture stopped: {error}"))?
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
        dark: page.color_scheme() == "dark",
    })
}

/// Render the selected document subtree without rebuilding it as a model
/// Element. The loaded page is a private capture, never the live editor DOM.
pub fn document_selection_png(
    project: &Project, page_id: Uuid, size_id: Uuid, layer: Uuid, scale: u8,
) -> Result<Vec<u8>,String> {
    document_selection_capture(project,page_id,size_id,layer,scale,false).map(|result|result.0)
}

/// Standalone editable vector for supported SVG selections; callers receive
/// explicit raster provenance for all other document paint.
pub fn document_selection_svg(
    project: &Project, page_id: Uuid, size_id: Uuid, layer: Uuid, scale: u8,
) -> Result<(Vec<u8>,bool),String> {
    let (png,vector)=document_selection_capture(project,page_id,size_id,layer,scale,true)?;
    if let Some(svg)=vector{return Ok((svg.into_bytes(),false));}
    let (width,height)=image::ImageReader::with_format(std::io::Cursor::new(&png),image::ImageFormat::Png)
        .into_dimensions().map_err(|e|e.to_string())?;
    Ok((crate::browser_capture::wrap_png_as_svg(&png,width,height),true))
}
fn document_selection_capture(
    project: &Project, page_id: Uuid, size_id: Uuid, layer: Uuid, scale: u8, vector:bool,
) -> Result<(Vec<u8>,Option<String>),String> {
    let layout=project.page(page_id).map_err(|e|e.to_string())?.size(size_id)
        .ok_or_else(|| "The selection's layout no longer exists.".to_owned())?;
    let index=layout.document_source().ok_or_else(|| "This is not a document layout.".to_owned())?
        .layer_index().map_err(|e|e.to_string())?;
    if index.get(layer).is_none() {
        return Err("Choose a visible artwork layer before exporting.".into());
    }
    let roots = index.logical_paint_roots(layer);
    let expected_count = roots.len();
    let selector = roots.iter()
        .map(|id| format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#))
        .collect::<Vec<_>>().join(",");
    let selector = serde_json::to_string(&selector).map_err(|error| error.to_string())?;
    let page=prepare_editor_layout(project,page_id,size_id)?;
    let scale=u32::from(scale.clamp(1,3));
    let pixels=(page.size.0*scale,page.size.1*scale);
    validate_size(pixels)?;
    let mut session=CefCaptureSession::start(page.size)?;
    let query = format!(r#"(async()=> {{
        const selector = {selector};
        const targets = Array.from(document.querySelectorAll(selector));
        if (targets.length !== {expected_count}) return {{error:'The browser could not locate all layers in the selection.'}};
        await Promise.race([document.fonts.ready,new Promise(resolve=>setTimeout(resolve,350))]);
        const visible = targets.filter(item=>{{
            const style=getComputedStyle(item);
            return style.visibility==='visible'&&style.opacity!=='0'&&style.display!=='none';
        }});
        const svg = {vector} && visible.length===1 && targets.length===1
            ? ({vector_source})(visible[0], {scale}) : null;
        const boxes=visible.map(item=>item.getBoundingClientRect()).filter(rect=>rect.width&&rect.height);
        if (!boxes.length) return {{error:'The selected artwork has no visible bounds.'}};
        const x=Math.min(...boxes.map(box=>box.left)),y=Math.min(...boxes.map(box=>box.top));
        const width=Math.max(...boxes.map(box=>box.right))-x,height=Math.max(...boxes.map(box=>box.bottom))-y;
        const needsBackdrop=item=>{{
            const style=getComputedStyle(item);
            return style.mixBlendMode!=='normal'||style.backdropFilter!=='none';
        }};
        const parents=new Set();
        let hasBackdrop=false;
        for(const target of visible) {{
            if (Array.from(target.querySelectorAll('*')).some(needsBackdrop)) hasBackdrop=true;
            for(let item=target;item;item=item.parentElement) {{
                if (needsBackdrop(item)) hasBackdrop=true;
                if (item!==target) parents.add(item);
            }}
        }}
        if (hasBackdrop) return {{error:'This layer needs the surrounding artwork for its blend or backdrop effect.'}};
        const selected = ':is('+selector+')';
        const outside = 'body :not('+selected+'):not('+selected+' *):not(:has('+selected+'))';
        const ancestors = ':is(html,body,body :has('+selected+')):not('+selected+')';
        const sheet=new CSSStyleSheet();
        sheet.replaceSync(outside+'{{opacity:0!important;visibility:hidden!important}}'+
            ancestors+'{{background:transparent!important;box-shadow:none!important;border-color:transparent!important;outline-color:transparent!important}}'+
            ancestors+'::before,'+ancestors+'::after{{visibility:hidden!important}}');
        document.adoptedStyleSheets=[...document.adoptedStyleSheets,sheet];
        const others=document.querySelectorAll(outside);
        if (Array.from(others).some(item=>{{
            const style=getComputedStyle(item);
            return style.visibility!=='hidden'&&style.opacity!=='0'&&style.display!=='none';
        }})) return {{error:'An authored style prevents isolating this selection from its neighbors.'}};
        for (const ancestor of parents) {{
            if (ancestor.matches(selected)) continue;
            const style=getComputedStyle(ancestor);
            if (style.backgroundImage!=='none'||style.backgroundColor!=='rgba(0, 0, 0, 0)'||
                style.boxShadow!=='none') return {{error:'An authored background cannot be isolated safely.'}};
            for (const pseudo of ['::before','::after']) {{
                const decoration=getComputedStyle(ancestor,pseudo);
                if (decoration.content!=='none'&&decoration.content!=='normal'&&decoration.visibility!=='hidden')
                    return {{error:'An authored decoration outside the selected layer cannot be isolated safely.'}};
            }}
        }}
        await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
        return {{x,y,width,height,svg}};
    }})().then(JSON.stringify)"#,vector=if vector{"true"}else{"false"},vector_source=include_str!("canvas_selection_vector.js"));
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum SelectionBounds { Error { error: String }, Rect { #[serde(flatten)] rect:Rect, svg:Option<String> } }
    let raw=session.eval_isolated_page_scaled(&page.document,&page.path,page.size,f64::from(scale),&query)?;
    let (rect,svg)=match serde_json::from_str::<SelectionBounds>(&raw).map_err(|e|e.to_string())? {
        SelectionBounds::Error { error } => return Err(error),
        SelectionBounds::Rect { rect,svg } => (rect,svg),
    };
    // Request a fresh compositor copy after isolation instead of accepting
    // a dimension-matching OSR paint that may still show the old neighbors.
    let frame=session.selection_surface_rgba(pixels)?;
    let (png,[left,top,width,height])=crop_selection_rgba_with_bounds(&frame,pixels,rect,scale)?;
    let factor=f64::from(scale);
    let vector=svg.map(|body|format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="{} {} {} {}">{body}</svg>"#,f64::from(left)/factor,f64::from(top)/factor,f64::from(width)/factor,f64::from(height)/factor));
    Ok((png,vector))
}

/// Preserve the browser paint when a selection cannot be serialized as
/// editable vector markup. UI callers must label this as raster-backed SVG.
pub fn document_selection_raster_svg(
    project: &Project, page_id: Uuid, size_id: Uuid, layer: Uuid, scale: u8,
) -> Result<Vec<u8>,String> {
    let png=document_selection_png(project,page_id,size_id,layer,scale)?;
    let (width,height)=image::ImageReader::with_format(std::io::Cursor::new(&png),image::ImageFormat::Png)
        .into_dimensions().map_err(|e|e.to_string())?;
    Ok(crate::browser_capture::wrap_png_as_svg(&png,width,height))
}

#[cfg(test)]
fn crop_selection_rgba(frame:&[u8],pixels:(u32,u32),rect:Rect,scale:u32) -> Result<Vec<u8>,String> {
    crop_selection_rgba_with_bounds(frame,pixels,rect,scale).map(|v|v.0)
}
fn crop_selection_rgba_with_bounds(frame:&[u8],pixels:(u32,u32),rect:Rect,scale:u32) -> Result<(Vec<u8>,[u32;4]),String> {
    let scale=f64::from(scale);
    let right=((rect.x+rect.width)*scale).ceil();
    let bottom=((rect.y+rect.height)*scale).ceil();
    let left=(rect.x*scale).floor();
    let top=(rect.y*scale).floor();
    if [left,top,right,bottom].iter().any(|v| !v.is_finite()) || left<0. || top<0.
        || left>=f64::from(pixels.0) || top>=f64::from(pixels.1)
        || right>f64::from(pixels.0) || bottom>f64::from(pixels.1) {
        return Err("Move the selection fully inside its artboard before exporting.".into());
    }
    let (mut min_x,mut min_y,mut max_x,mut max_y)=(left as u32,top as u32,right as u32,bottom as u32);
    let (width,height)=pixels;
    let row=(width as usize)*4;
    if frame.len()!=row*(height as usize) { return Err("The browser paint size did not match the selection.".into()); }
    for (y,paint) in frame.chunks_exact(row).enumerate() {
        for (x,pixel) in paint.chunks_exact(4).enumerate() {
            if pixel[3]!=0 {
                min_x=min_x.min(x as u32);
                max_x=max_x.max(x as u32+1);
                min_y=min_y.min(y as u32);
                max_y=max_y.max(y as u32+1);
            }
        }
    }
    let w=(max_x-min_x).max(1);
    let h=(max_y-min_y).max(1);
    let mut output=Vec::with_capacity((w*h*4) as usize);
    for y in min_y..min_y+h {
        let start=(y as usize)*row+(min_x as usize)*4;
        output.extend_from_slice(&frame[start..start+(w as usize)*4]);
    }
    // PNG screenshots already carry straight RGBA, unlike CEF OnPaint's
    // premultiplied BGRA buffer. Do not unpremultiply a second time.
    let mut png=Vec::new();
    PngEncoder::new(&mut png).write_image(&output,w,h,ColorType::Rgba8.into())
        .map_err(|e|format!("Could not encode selection PNG: {e}"))?;
    Ok((png,[min_x,min_y,w,h]))
}

fn capture_batch(
    project: &Project,
    plan: CapturePlan,
) -> (Vec<(String, Result<Vec<u8>, String>)>,Vec<String>) {
    let Some(initial_size) = plan.initial_size() else {
        return (Vec::new(),Vec::new());
    };
    let slide_file=plan.slides.as_ref().map(|(file,_)|file.clone());
    let mut session = match CefCaptureSession::start(initial_size) {
        Ok(session) => session,
        Err(error) => {
            return (plan
                .file_names()
                .into_iter()
                .map(|file| (file, Err(error.clone())))
                .collect(),Vec::new());
        }
    };
    let results=stream_capture_plan(
        plan,
        |target| {
            let mut doc = CanvasDocument::for_page(project, target.page_id)
                .map_err(|e| e.to_string())?;
            if target.hide_tagged {
                doc.css.push_str(
                    "\n/* desegnos-svg-untagged-backdrop */\n[data-d],[data-desegnos-id]{visibility:hidden!important;}\n",
                );
            }
            Ok(doc)
        },
        &mut session,
    );
    let warnings=slide_file.filter(|file|results.iter().any(|(f,result)|f==file&&result.as_ref().is_ok_and(|bytes|bytes.len()<=desegnos_core::limits::MAX_EXPORT_BYTES)))
        .filter(|_|!session.rasterized_pdf_slides.is_empty())
        .map(|file|vec![format!("{file}: {} {} exported as {} to preserve canvas/layered background paint, print-sensitive styling or text clipping that cannot be printed accurately as vectors. Other slides remain vector.",
            if session.rasterized_pdf_slides.len()==1{"Slide"}else{"Slides"},
            session.rasterized_pdf_slides.iter().map(usize::to_string).collect::<Vec<_>>().join(", "),
            if session.rasterized_pdf_slides.len()==1{"a full-resolution image"}else{"full-resolution images"})])
        .unwrap_or_default();
    (results,warnings)
}

fn cef_worker_executable() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("DESEGNOS_CEF_WORKER") {
        if explicit == "none" {
            return None;
        }
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }
    let app = std::env::current_exe().ok()?;
    let dir = app.parent()?;
    let worker = format!("desegnos-cef-worker{}", std::env::consts::EXE_SUFFIX);
    let candidates = if cfg!(target_os = "macos") {
        vec![
            dir.join("cef/desegnos-cef-worker.app/Contents/MacOS/desegnos-cef-worker"),
            dir.join("../Frameworks/desegnos-cef-worker.app/Contents/MacOS/desegnos-cef-worker"),
            dir.join("../cef/desegnos-cef-worker.app/Contents/MacOS/desegnos-cef-worker"),
        ]
    } else {
        vec![
            dir.join("cef").join(&worker),
            dir.join("../cef").join(&worker),
            dir.join("../lib/Desegnos/cef").join(&worker),
            dir.join("../lib/desegnos/cef").join(&worker),
        ]
    };
    candidates.into_iter().find(|path| path.is_file())
}

enum WorkerEvent {
    Ready,
    LoadEnd(String),
    Ipc(String),
    Pdf { id: String, ok: bool, path: String },
    Snapshot { id: String, ok: bool, error: String },
    Eval { id: String, ok: bool, value: String, error: String },
    Error(String),
    Closed,
}

#[derive(Deserialize)]
struct WorkerHeader {
    event: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    bytes: usize,
}

fn read_header(reader: &mut impl BufRead) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if buf.is_empty() {
                Ok(None)
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "truncated worker header",
                ))
            };
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len() + pos > MAX_HEADER_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "worker header too large",
                ));
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            return String::from_utf8(buf)
                .map(Some)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e));
        }
        let len = available.len();
        if buf.len() + len > MAX_HEADER_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "worker header too large",
            ));
        }
        buf.extend_from_slice(available);
        reader.consume(len);
    }
}

fn spawn_reader(stdout: impl Read + Send + 'static, tx: mpsc::Sender<WorkerEvent>) {
    thread::Builder::new()
        .name("desegnos-cef-capture-read".into())
        .spawn(move || {
            let mut reader = BufReader::with_capacity(256 * 1024, stdout);
            while let Ok(Some(line)) = read_header(&mut reader) {
                let Ok(header) = serde_json::from_str::<WorkerHeader>(&line) else {
                    let _ = tx.send(WorkerEvent::Error("Invalid CEF worker header".into()));
                    break;
                };
                match header.event.as_str() {
                    "ready" => {
                        let _ = tx.send(WorkerEvent::Ready);
                    }
                    "load_end" => {
                        let _ = tx.send(WorkerEvent::LoadEnd(header.message));
                    }
                    "error" => {
                        let _ = tx.send(WorkerEvent::Error(header.message));
                    }
                    "ipc" | "pdf" | "eval" | "snapshot" => {
                        if header.bytes > MAX_PAYLOAD_BYTES {
                            let _ = tx.send(WorkerEvent::Error("CEF payload exceeded limit".into()));
                            break;
                        }
                        let mut bytes = vec![0u8; header.bytes];
                        if reader.read_exact(&mut bytes).is_err() {
                            break;
                        }
                        let Ok(text) = String::from_utf8(bytes) else {
                            let _ = tx.send(WorkerEvent::Error("Invalid UTF-8 from CEF worker".into()));
                            break;
                        };
                        match header.event.as_str() {
                            "ipc" => {
                                let _ = tx.send(WorkerEvent::Ipc(text));
                            }
                            "pdf" => {
                                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                                    let _ = tx.send(WorkerEvent::Pdf {
                                        id: v["id"].as_str().unwrap_or_default().to_owned(),
                                        ok: v["ok"].as_bool().unwrap_or(false),
                                        path: v["path"].as_str().unwrap_or_default().to_owned(),
                                    });
                                }
                            }
                            "snapshot" => {
                                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                                    let _ = tx.send(WorkerEvent::Snapshot {
                                        id:v["id"].as_str().unwrap_or_default().to_owned(),
                                        ok:v["ok"].as_bool().unwrap_or(false),
                                        error:v["error"].as_str().unwrap_or_default().to_owned(),
                                    });
                                }
                            }
                            "eval" => {
                                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                                    let _ = tx.send(WorkerEvent::Eval {
                                        id: v["id"].as_str().unwrap_or_default().to_owned(),
                                        ok: v["ok"].as_bool().unwrap_or(false),
                                        value: v["value"].as_str().unwrap_or_default().to_owned(),
                                        error: v["error"].as_str().unwrap_or_default().to_owned(),
                                    });
                                }
                            }
                            _ => {}
                        }
                    }
                    "paint" => {
                        if header.bytes > MAX_PAINT_BYTES {
                            let _ = tx.send(WorkerEvent::Error("CEF paint frame exceeded limit".into()));
                            break;
                        }
                        let mut limited = (&mut reader).take(header.bytes as u64);
                        match std::io::copy(&mut limited, &mut std::io::sink()) {
                            Ok(copied) if copied == header.bytes as u64 => {}
                            _ => break,
                        }
                    }
                    _ => {}
                }
            }
            let _ = tx.send(WorkerEvent::Closed);
        })
        .ok();
}

struct CefCaptureSession {
    child: Child,
    stdin: ChildStdin,
    events: mpsc::Receiver<WorkerEvent>,
    root: PathBuf,
    generation: i32,
    dark: bool,
    staged_pdf_slides: Option<(Vec<StagedPdfSlide>, Map<String, Value>)>,
    rasterized_pdf_slides: Vec<usize>,
}

impl Drop for CefCaptureSession {
    fn drop(&mut self) {
        let _ = writeln!(self.stdin, "{{\"cmd\":\"close\"}}");
        let _ = self.stdin.flush();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl CefCaptureSession {
    fn start(initial_size: (u32, u32)) -> Result<Self, String> {
        validate_size(initial_size)?;
        let exe = cef_worker_executable().ok_or_else(|| {
            "The bundled CEF worker executable (desegnos-cef-worker) was not found.".to_owned()
        })?;
        let root = std::env::temp_dir().join(format!("desegnos-cef-capture-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).map_err(|e| format!("Could not create capture directory: {e}"))?;

        let mut cmd = Command::new(&exe);
        cmd.env("DESEGNOS_CEF_SOFTWARE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Could not start CEF capture worker: {e}"))?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "CEF capture worker stdin unavailable.".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "CEF capture worker stdout unavailable.".to_owned())?;
        let (tx, events) = mpsc::channel();
        spawn_reader(stdout, tx);

        let init = json!({
            "cmd": "init",
            "root": root,
            "csp": CanvasDocument::CSP,
            "width": initial_size.0,
            "height": initial_size.1,
            "scale": 1.0,
            "dark": false,
            "active": true,
            "noFence": true,
            "shm": false,
        });
        if writeln!(stdin, "{init}").and_then(|_| stdin.flush()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_dir_all(&root);
            return Err("Could not initialize CEF capture worker.".into());
        }

        let mut session = Self {
            child,
            stdin,
            events,
            root,
            generation: 0,
            dark: false,
            staged_pdf_slides: None,
            rasterized_pdf_slides: Vec::new(),
        };
        session.wait_ready()?;
        Ok(session)
    }

    fn set_dark(&mut self, dark: bool) -> Result<(), String> {
        if self.dark != dark {
            self.send(json!({ "cmd": "appearance", "dark": dark }))?;
            self.dark = dark;
        }
        Ok(())
    }

    fn send(&mut self, command: Value) -> Result<(), String> {
        writeln!(self.stdin, "{command}")
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("Could not send command to CEF capture worker: {e}"))
    }

    fn wait_ready(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("The CEF capture worker did not finish starting.".into());
            }
            match self.events.recv_timeout(remaining) {
                Ok(WorkerEvent::Ready) => return Ok(()),
                Ok(WorkerEvent::Error(e)) => return Err(e),
                Ok(WorkerEvent::Closed) | Err(_) => {
                    return Err("The CEF capture worker exited before starting.".into());
                }
                Ok(_) => {}
            }
        }
    }

    fn write_asset(
        &self,
        manifest: &mut Map<String, Value>,
        mount_path: &str,
        rel_file: &str,
        bytes: &[u8],
        mime: &str,
    ) -> Result<(), String> {
        let disk_path = self.root.join(rel_file);
        if let Some(parent) = disk_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Could not create capture folder: {e}"))?;
        }
        fs::write(&disk_path, bytes).map_err(|e| format!("Could not write capture asset: {e}"))?;
        manifest.insert(
            mount_path.to_owned(),
            json!({ "file": rel_file, "mime": mime }),
        );
        Ok(())
    }

    fn mount_document(
        &self,
        manifest: &mut Map<String, Value>,
        prefix: &str,
        route: &str,
        doc: &CanvasDocument,
    ) -> Result<(), String> {
        let clean_route = route.trim_start_matches('/');
        let rel_dir = if prefix.is_empty() {
            "page".to_owned()
        } else {
            prefix.trim_matches('/').to_owned()
        };
        let url_prefix = if prefix.is_empty() {
            String::new()
        } else {
            format!("/{}", prefix.trim_matches('/'))
        };

        self.write_asset(
            manifest,
            &format!("{url_prefix}/{clean_route}"),
            &format!("{rel_dir}/{clean_route}"),
            doc.html.as_bytes(),
            "text/html; charset=utf-8",
        )?;
        if let Some(stem) = clean_route.strip_suffix(".html") {
            let css_name = format!("{stem}.css");
            self.write_asset(
                manifest,
                &format!("{url_prefix}/{css_name}"),
                &format!("{rel_dir}/{css_name}"),
                doc.css.as_bytes(),
                "text/css; charset=utf-8",
            )?;
        }
        self.write_asset(
            manifest,
            &format!("{url_prefix}/behaviours.js"),
            &format!("{rel_dir}/behaviours.js"),
            doc.js.as_bytes(),
            "application/javascript; charset=utf-8",
        )?;
        for (name, bytes) in &doc.assets {
            let clean = name.trim_start_matches('/');
            if clean.is_empty() || clean.contains("..") {
                continue;
            }
            let rel_name = format!("{rel_dir}/{clean}");
            let mime = CanvasDocument::content_type(clean);
            self.write_asset(
                manifest,
                &format!("{url_prefix}/{clean}"),
                &rel_name,
                bytes,
                mime,
            )?;
            if !url_prefix.is_empty() {
                manifest
                    .entry(format!("/{clean}"))
                    .or_insert_with(|| json!({ "file": rel_name, "mime": mime }));
            }
        }
        Ok(())
    }

    fn pdf_backdrop(
        &mut self,
        document: &CanvasDocument,
        target: &CaptureTarget,
        prefix: &str,
        token: &str,
    ) -> Result<Option<PdfCanvasColor>, String> {
        let (width, height) = target.size;
        validate_size(target.size)?;
        let clean = target.path.trim_start_matches('/');
        let route_url = format!("{}/{prefix}/{clean}", CanvasDocument::ORIGIN);
        let mut manifest = Map::new();
        self.mount_document(&mut manifest, prefix, &target.path, document)?;
        let html = with_pdf_canvas_color_report(&document.html, token);
        self.write_asset(
            &mut manifest,
            &format!("/{prefix}/{clean}"),
            &format!("{prefix}/{clean}"),
            html.as_bytes(),
            "text/html; charset=utf-8",
        )?;
        let host = pdf_backdrop_host_html(&route_url, token);
        self.write_asset(
            &mut manifest,
            "/__editor_canvas__",
            "pdf-backdrop.html",
            host.as_bytes(),
            "text/html; charset=utf-8",
        )?;
        self.send(json!({ "cmd": "files", "files": manifest }))?;
        self.generation += 1;
        let generation = self.generation;
        self.send(json!({
            "cmd": "load", "url": EDITOR_URL, "width": width, "height": height,
            "scale": 1.0, "dark": self.dark, "generation": generation,
        }))?;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero(){ return Err("Could not verify the PDF canvas background.".into()); }
            match self.events.recv_timeout(remaining) {
                Ok(WorkerEvent::Ipc(body)) => {
                    if let Ok(receipt) = serde_json::from_str::<PdfBackdropReady>(&body)
                        && receipt.token == token
                    {
                        validate_viewport_allocation(target.size, (width as i32, height as i32),
                            Some((receipt.width, receipt.height)))?;
                        return Ok(receipt.color.filter(|color| color.css().is_some()));
                    }
                }
                Ok(WorkerEvent::Error(e)) => return Err(e),
                Ok(WorkerEvent::Closed) | Err(_) => return Err("The browser closed before verifying the PDF background.".into()),
                Ok(_) => {}
            }
        }
    }

    fn capture_png_page(
        &mut self,
        document: CanvasDocument,
        path: &str,
        (width, height): (u32, u32),
        scale: u32,
    ) -> Result<Vec<u8>, String> {
        validate_size((width, height))?;
        let scale_factor = scale.max(1);
        let logical = (
            (width / scale_factor).max(1),
            (height / scale_factor).max(1),
        );
        let clean_path = path.trim_start_matches('/');
        // Load the page directly at top-level (no iframe wrapper, no script
        // injection into author HTML, and no `window.ipc` exposure since worker
        // restricts IPC to EDITOR_URL). This eliminates cross-frame color-scheme
        // mismatches and sandboxed-iframe prefers-color-scheme overrides while
        // rendering natively at `scale_factor` DPR.
        let settle = "(async () => { await document.fonts.ready; await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); return JSON.stringify([window.innerWidth, window.innerHeight]); })()";
        let dims_raw = self.eval_isolated_page_scaled(
            &document,
            clean_path,
            logical,
            f64::from(scale_factor),
            settle,
        )?;
        let reported: (u32, u32) = serde_json::from_str(&dims_raw)
            .map_err(|e| format!("resize: invalid viewport dimensions: {e}"))?;
        validate_viewport_allocation(logical, (logical.0 as i32, logical.1 as i32), Some(reported))
            .map_err(|e| format!("resize: {e}"))?;

        // Use the request-correlated CDP compositor screenshot (`snapshot_png`,
        // with transparent background override) instead of an uncorrelated OSR
        // `invalidate` + `OnPaint` wait, which can return stale/partial frames.
        self.snapshot_surface_png((width, height))
    }

    fn eval_isolated_page(
        &mut self, document: &CanvasDocument, path: &str,
        size: (u32, u32), source_fn: &str,
    ) -> Result<String, String> {
        self.eval_isolated_page_scaled(document,path,size,1.,source_fn)
    }

    fn eval_isolated_page_scaled(
        &mut self, document: &CanvasDocument, path: &str,
        (width,height): (u32,u32), scale: f64, source_fn: &str,
    ) -> Result<String,String> {
        validate_size((width, height))?;
        let clean_path = path.trim_start_matches('/');
        let route_url = format!("{}/{clean_path}", CanvasDocument::ORIGIN);

        let mut manifest = Map::new();
        self.mount_document(&mut manifest, "", clean_path, document)?;
        self.send(json!({ "cmd": "files", "files": manifest }))?;

        self.generation += 1;
        let generation = self.generation;
        self.send(json!({
            "cmd": "load",
            "url": route_url,
            "width": width,
            "height": height,
            "scale": scale,
            "dark": self.dark,
            "generation": generation,
        }))?;

        let deadline = Instant::now() + TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("load: The export page did not finish loading.".into());
            }
            match self.events.recv_timeout(remaining) {
                Ok(WorkerEvent::LoadEnd(url)) if url == route_url => break,
                Ok(WorkerEvent::Error(e)) => return Err(format!("load: {e}")),
                Ok(WorkerEvent::Closed) | Err(_) => {
                    return Err("load: The browser closed before the page was ready.".into());
                }
                Ok(_) => {}
            }
        }

        let eval_id = Uuid::new_v4().to_string();
        self.send(json!({
            "cmd": "measure_placement",
            "id": eval_id,
            "url": route_url,
            "source": source_fn,
        }))?;

        let deadline = Instant::now() + TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("The export page evaluation timed out.".into());
            }
            match self.events.recv_timeout(remaining) {
                Ok(WorkerEvent::Eval {
                    id,
                    ok,
                    value,
                    error,
                }) if id == eval_id => {
                    if !ok {
                        return Err(if error.is_empty() {
                            "The browser could not evaluate the export page.".into()
                        } else {
                            error
                        });
                    }
                    return Ok(value);
                }
                Ok(WorkerEvent::Error(e)) => return Err(e),
                Ok(WorkerEvent::Closed) | Err(_) => {
                    return Err("The browser closed before evaluation finished.".into());
                }
                Ok(_) => {}
            }
        }
    }

    fn snapshot_surface_png(&mut self, pixels: (u32, u32)) -> Result<Vec<u8>, String> {
        let id = Uuid::new_v4().to_string();
        let name = format!("snapshot-{id}.png");
        let path = self.root.join(&name);
        self.send(json!({"cmd": "snapshot_png", "id": id, "name": name}))?;
        let deadline = Instant::now() + TIMEOUT * 2;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let _ = fs::remove_file(&path);
                return Err("snapshot: The compositor screenshot timed out.".into());
            }
            match self.events.recv_timeout(remaining) {
                Ok(WorkerEvent::Snapshot { id: got, ok, error }) if got == id => {
                    if !ok {
                        let _ = fs::remove_file(&path);
                        return Err(if error.is_empty() {
                            "snapshot: The browser could not capture the compositor surface.".into()
                        } else {
                            format!("snapshot: {error}")
                        });
                    }
                    let info = fs::metadata(&path)
                        .map_err(|e| format!("snapshot: Could not read compositor screenshot: {e}"))?;
                    if info.len() > MAX_PAINT_BYTES as u64 {
                        let _ = fs::remove_file(&path);
                        return Err("snapshot: The compositor screenshot exceeded the capture size limit.".into());
                    }
                    let png = fs::read(&path)
                        .map_err(|e| format!("snapshot: Could not read compositor screenshot: {e}"))?;
                    let _ = fs::remove_file(&path);
                    let dims = image::ImageReader::with_format(
                        std::io::Cursor::new(&png),
                        image::ImageFormat::Png,
                    )
                    .into_dimensions()
                    .map_err(|e| format!("snapshot: Invalid PNG screenshot: {e}"))?;
                    if dims != pixels {
                        return Err(format!(
                            "snapshot: The compositor screenshot size {dims:?} did not match {pixels:?}."
                        ));
                    }
                    return Ok(png);
                }
                Ok(WorkerEvent::Error(error)) => {
                    let _ = fs::remove_file(&path);
                    return Err(format!("snapshot: {error}"));
                }
                Ok(WorkerEvent::Closed) | Err(_) => {
                    let _ = fs::remove_file(&path);
                    return Err("snapshot: The browser closed before capturing the compositor surface.".into());
                }
                Ok(_) => {}
            }
        }
    }

    fn selection_surface_rgba(&mut self, pixels: (u32, u32)) -> Result<Vec<u8>, String> {
        let png = self.snapshot_surface_png(pixels)?;
        let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .map_err(|e| e.to_string())?
            .to_rgba8();
        Ok(decoded.into_raw())
    }

    fn capture_placement_page(
        &mut self,
        document: CanvasDocument,
        path: &str,
        (width, height): (u32, u32),
    ) -> Result<PlacementGeometry, String> {
        let clean_path = path.trim_start_matches('/');
        let route_url = format!("{}/{clean_path}", CanvasDocument::ORIGIN);
        let source = format!(
            "({})({}, {MAX_PLACEMENT_BOXES})",
            include_str!("canvas_placement.js"),
            json!(route_url),
        );
        let value = self.eval_isolated_page(&document, clean_path, (width, height), &source)?;
        placement_geometry(&value)
    }
}

impl CefCaptureSession {
    fn rasterize_pdf_slide(
        &mut self,
        document: CanvasDocument,
        target: &CaptureTarget,
        idx: usize,
        manifest: &mut Map<String, Value>,
    ) -> Result<(), String> {
        let prefix = format!("slide-{idx}");
        let (width, height) = target.size;
        self.set_dark(target.dark)?;
        let png = self.capture_png_page(document, &target.path, target.size, 1)?;
        let image_mount = format!("/{prefix}/__composition.png");
        self.write_asset(manifest, &image_mount, &format!("{prefix}/__composition.png"), &png, "image/png")?;
        let image_url = format!("{}{image_mount}", CanvasDocument::ORIGIN);
        let html = raster_slide_html(&image_url, width, height);
        let clean = target.path.trim_start_matches('/');
        self.write_asset(manifest, &format!("/{prefix}/{clean}"), &format!("{prefix}/{clean}"),
            html.as_bytes(), "text/html; charset=utf-8")?;
        self.rasterized_pdf_slides.push(idx + 1);
        Ok(())
    }

    fn load_pdf_deck(
        &mut self,
        slides: &[StagedPdfSlide],
        manifest: &mut Map<String, Value>,
    ) -> Result<PdfDeckReady, String> {
        let (width,height) = slides[0].size;
        let deck_dark = if slides.iter().any(|slide| {
            slide.backdrop_token.is_some() && !slide.dark && slide.uses_prefers_color_scheme
        }) {
            false
        } else {
            slides
                .iter()
                .find(|slide| slide.backdrop_token.is_some())
                .map_or(slides[0].dark, |slide| slide.dark)
        };
        self.set_dark(deck_dark)?;
        let token = Uuid::new_v4().to_string();
        let host = deck_host_html(slides, &token);
        self.write_asset(manifest, "/__editor_canvas__", "deck.html", host.as_bytes(), "text/html; charset=utf-8")?;
        self.send(json!({ "cmd": "files", "files": manifest }))?;
        self.generation += 1;
        let generation = self.generation;
        self.send(json!({ "cmd": "load", "url": EDITOR_URL, "width": width, "height": height,
            "scale": 1.0, "dark": deck_dark, "generation": generation }))?;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { return Err("The PDF deck did not finish loading.".into()); }
            match self.events.recv_timeout(remaining) {
                Ok(WorkerEvent::Ipc(body)) => {
                    if let Ok(receipt) = serde_json::from_str::<PdfDeckReady>(&body)
                        && receipt.token == token
                    {
                        return Ok(receipt);
                    }
                }
                Ok(WorkerEvent::Error(e)) => return Err(e),
                Ok(WorkerEvent::Closed) | Err(_) => return Err("The browser closed before the PDF deck was ready.".into()),
                Ok(_) => {}
            }
        }
    }
}

impl CaptureSink<CanvasDocument> for CefCaptureSession {
    fn begin_pdf(&mut self) -> Result<(), String> {
        self.staged_pdf_slides = Some((Vec::new(), Map::new()));
        self.rasterized_pdf_slides.clear();
        Ok(())
    }

    fn capture_pdf_slide(
        &mut self,
        mut document: CanvasDocument,
        target: &CaptureTarget,
    ) -> Result<(), String> {
        let Some((mut slides, mut manifest)) = self.staged_pdf_slides.take() else {
            return Err("No PDF export session is active.".into());
        };
        let idx = slides.len();
        let prefix = format!("slide-{idx}");
        let url = format!(
            "{}/{prefix}/{}",
            CanvasDocument::ORIGIN,
            target.path.trim_start_matches('/')
        );
        let token = Uuid::new_v4().to_string();
        self.set_dark(target.dark)?;
        let uses_prefers_color_scheme = has_prefers_color_scheme_css(&document);
        // Chromium's PrintToPDF switches media to print (forcing light
        // prefers-color-scheme), which drops dark-mode @media rules on dark
        // slides; capture those affected slides at screen media via snapshot_png
        // with per-slide disclosure while keeping ordinary slides vector.
        let vector_safe = if layered_print_paint(&document.html, &document.css)
            || has_print_sensitive_css(&document)
            || (target.dark && uses_prefers_color_scheme)
        {
            false
        } else {
            self.pdf_backdrop(&document, target, &prefix, &token)?.is_some()
        };
        let (backdrop_token, vector_source) = if !vector_safe {
            self.rasterize_pdf_slide(document, target, idx, &mut manifest)?;
            (None, None)
        } else {
            let original_html = std::mem::replace(&mut document.html, String::new());
            document.html = with_pdf_canvas_color_report(&original_html, &token);
            let original_css_len = document.css.len();
            document.css.push_str(
                "\n*{-webkit-print-color-adjust:exact!important;print-color-adjust:exact!important;}\n",
            );
            self.mount_document(&mut manifest, &prefix, &target.path, &document)?;
            document.html = original_html;
            document.css.truncate(original_css_len);
            (Some(token), Some((document, target.clone())))
        };
        slides.push(StagedPdfSlide {
            url,
            size: target.size,
            dark: target.dark,
            uses_prefers_color_scheme,
            backdrop_token,
            vector_source,
        });
        self.staged_pdf_slides = Some((slides, manifest));
        Ok(())
    }

    fn finish_pdf(&mut self) -> Result<Vec<u8>, String> {
        let Some((mut slides, mut manifest)) = self.staged_pdf_slides.take() else {
            return Err("No PDF export session is active.".into());
        };
        let Some(first) = slides.first() else {
            return Err("No slides were staged for PDF export.".into());
        };
        let (first_w, first_h) = first.size;
        // If a dynamic slide loses its canvas proof after preflight, recover
        // just that slide. Every retry removes at least one vector candidate,
        // so even adversarial changes cannot create an unbounded retry loop.
        loop {
            let receipt = self.load_pdf_deck(&slides, &mut manifest)?;
            if !receipt.missing_raster.is_empty() {
                return Err(format!("Could not load captured slide image(s) {:?} for PDF.", receipt.missing_raster));
            }
            if receipt.unsupported.is_empty() { break; }
            let mut recovered = 0;
            for number in receipt.unsupported {
                let Some(idx) = number.checked_sub(1) else { continue; };
                let Some(slide) = slides.get_mut(idx) else { continue; };
                let Some((document,target)) = slide.vector_source.take() else { continue; };
                self.rasterize_pdf_slide(document, &target, idx, &mut manifest)?;
                slide.backdrop_token = None;
                recovered += 1;
            }
            if recovered == 0 { return Err("Could not verify the PDF canvas backgrounds.".into()); }
        }
        self.rasterized_pdf_slides.sort_unstable();
        self.rasterized_pdf_slides.dedup();
        let pdf_id = Uuid::new_v4().to_string();
        let pdf_path = self.root.join(format!("deck-{pdf_id}.pdf"));
        self.send(json!({
            "cmd": "print_pdf",
            "id": pdf_id,
            "path": pdf_path,
            "width": f64::from(first_w) / 96.0,
            "height": f64::from(first_h) / 96.0,
            "preferCssPageSize": true,
        }))?;

        let deadline = Instant::now() + TIMEOUT * 2;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("PDF export timed out.".into());
            }
            match self.events.recv_timeout(remaining) {
                Ok(WorkerEvent::Pdf { id, ok, path }) if id == pdf_id => {
                    if !ok {
                        return Err("CEF PrintToPDF failed.".into());
                    }
                    let target = if path.is_empty() {
                        pdf_path
                    } else {
                        PathBuf::from(path)
                    };
                    let raw = fs::read(&target)
                        .map_err(|e| format!("Could not read exported PDF: {e}"))?;
                    let expected_sizes: Vec<(u32, u32)> =
                        slides.iter().map(|slide| slide.size).collect();
                    return Ok(crate::browser_capture::deduplicate_pdf_image_xobjects(
                        raw,
                        &expected_sizes,
                    ));
                }
                Ok(WorkerEvent::Error(e)) => return Err(e),
                Ok(WorkerEvent::Closed) | Err(_) => {
                    return Err("The browser closed before finishing PDF export.".into());
                }
                Ok(_) => {}
            }
        }
    }

    fn abort_pdf(&mut self) {
        self.staged_pdf_slides = None;
        self.rasterized_pdf_slides.clear();
    }

    fn capture_png(
        &mut self,
        document: CanvasDocument,
        target: &CaptureTarget,
    ) -> Result<Vec<u8>, String> {
        self.set_dark(target.dark)?;
        self.capture_png_page(document, &target.path, target.size, target.scale)
    }
}

#[cfg(test)]
fn encode_bgra_png(bgra: &mut [u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| "Invalid PNG dimensions.".to_owned())?;
    if bgra.len() != expected {
        return Err(format!(
            "Unexpected capture buffer size ({} bytes for {}x{}).",
            bgra.len(),
            width,
            height
        ));
    }
    for chunk in bgra.chunks_exact_mut(4) {
        chunk.swap(0, 2);
        let a = chunk[3];
        if a > 0 && a < 255 {
            let a16 = u16::from(a);
            for c in &mut chunk[..3] {
                *c = ((u16::from(*c) * 255 + a16 / 2) / a16).min(255) as u8;
            }
        }
    }
    let mut out = Vec::new();
    let encoder = PngEncoder::new(&mut out);
    encoder
        .write_image(bgra, width, height, ColorType::Rgba8.into())
        .map_err(|e| format!("Could not encode PNG: {e}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn placement_keeps_offscreen_boxes_and_all_matching_authored_nodes() {
        let uuid = Uuid::new_v4();
        let geometry = placement_geometry(
            &json!([
                [uuid, "", [9000.25, 400., 80., 42.]],
                [null, "button|Continue", [-100., 20., 0.5, 30.]],
                [null, "button|Continue", [30., 70., 80., 42.]],
            ])
            .to_string(),
        )
        .unwrap();
        assert_eq!(geometry.tracked[&uuid].x, 9000.25);
        assert_eq!(geometry.authored["button|Continue"].len(), 2);
        assert_eq!(geometry.authored["button|Continue"][0].width, 0.5);
    }

    #[test]
    fn placement_fails_if_a_duplicate_hook_could_mask_a_misplaced_copy() {
        let uuid = Uuid::new_v4();
        let error = placement_geometry(
            &json!([
                [uuid, "", [30., 70., 80., 42.]],
                [uuid, "", [9000., 400., 80., 42.]],
            ])
            .to_string(),
        )
        .unwrap_err();
        assert!(error.contains("same layer ID"));
    }

    #[test]
    fn bgra_png_encoder_swaps_channels_cleanly() {
        // 2x1 premultiplied BGRA: opaque red (B=0,G=0,R=255,A=255), 50%-alpha red (B=0,G=0,R=128,A=128)
        let mut bgra = vec![0, 0, 255, 255, 0, 0, 128, 128];
        let png = encode_bgra_png(&mut bgra, 2, 1).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let decoded = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(decoded.get_pixel(1, 0).0, [255, 0, 0, 128]);
    }

    #[test]
    fn mixed_size_viewport_validation_rejects_stale_allocations() {
        assert!(validate_viewport_allocation((640, 400), (640, 400), Some((640, 400))).is_ok());
        assert!(validate_viewport_allocation((220, 140), (220, 140), Some((220, 140))).is_ok());
        let stale_alloc =
            validate_viewport_allocation((220, 140), (640, 400), Some((220, 140))).unwrap_err();
        assert!(stale_alloc.contains("640x400"));
        assert!(stale_alloc.contains("220x140"));
        let stale_viewport =
            validate_viewport_allocation((220, 140), (220, 140), Some((640, 400))).unwrap_err();
        assert!(stale_viewport.contains("640x400"));
        assert!(stale_viewport.contains("220x140"));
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
            hide_tagged: false,
            dark: false,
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

    #[test]
    fn selection_rgba_crop_preserves_straight_alpha_and_transparent_corners() {
        let mut frame=vec![0u8;4*4*4];
        frame[20..24].copy_from_slice(&[80,100,120,128]);
        let png=crop_selection_rgba(&frame,(4,4),Rect{x:0.,y:0.,width:3.,height:3.},1).unwrap();
        let pixels=image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(pixels.dimensions(),(3,3));
        assert_eq!(pixels.get_pixel(1,1).0,[80,100,120,128]);
        assert_eq!(pixels.get_pixel(0,0).0,[0,0,0,0]);
    }

    #[test]
    fn bundled_cef_selection_preserves_translucent_straight_rgba() {
        if cef_worker_executable().is_none() { return; }
        let mut project=Project::new("Selection alpha".into(),
            desegnos_core::Viewport {width:320,height:240},desegnos_core::Appearance::Light).unwrap();
        let page=project.home_page_id;
        let size=project.pages[0].base_size_id();
        let id=Uuid::new_v4();
        project.pages[0].sizes[0].replace_file_code(Some(desegnos_core::PageCode {
            html:format!(r#"<!doctype html><main><div data-d="{id}" class="selected"></div><aside></aside></main>"#),
            css:"main{background:orange}.selected,aside{position:absolute;left:65px;top:55px;width:94px;height:56px}.selected{background:rgba(80,100,120,.5);border-radius:12px}aside{background:red;z-index:9}".into(),
            js:String::new(),
        }.into()));
        for scale in [1,2,3] {
            let png=document_selection_png(&project,page,size,id,scale).unwrap();
            let pixels=image::load_from_memory(&png).unwrap().to_rgba8();
            assert_eq!(pixels.dimensions(),(94*u32::from(scale),56*u32::from(scale)));
            assert_eq!(pixels.get_pixel(0,0).0,[0,0,0,0]);
            let rgba=pixels.get_pixel(47*u32::from(scale),28*u32::from(scale)).0;
            assert!(rgba.into_iter().zip([80u8,100,120,128]).all(|(actual,expected)| actual.abs_diff(expected)<=2),"{rgba:?}");
        }
    }

    #[test]
    fn bundled_cef_exports_canonical_selection_without_overlapping_neighbors() {
        if cef_worker_executable().is_none() { return; }
        let mut project=Project::new("Selection".into(),
            desegnos_core::Viewport {width:320,height:240},desegnos_core::Appearance::Light).unwrap();
        let page=project.home_page_id;
        let size=project.pages[0].base_size_id();
        let shape=Uuid::new_v4();
        let cover=Uuid::new_v4();
        project.pages[0].sizes[0].replace_file_code(Some(desegnos_core::PageCode {
            html:format!(r#"<!doctype html><main><div data-d="{shape}" id="selected"><span></span></div><div data-d="{cover}" id="cover"></div></main>"#),
            css:"main{background:#eb6819}
                 #selected,#cover{position:absolute;left:65px;top:55px;width:94px;height:56px}
                 #selected{background:linear-gradient(90deg,#853cdc,#425dc7);border-radius:12px}
                 #selected span{display:block;margin:19px 20px;width:14px;height:11px;background:#fff}
                 #cover{background:#ff0000;z-index:5}".into(),
            js:String::new(),
        }.into()));
        for scale in [1,2,3] {
            let bytes=document_selection_png(&project,page,size,shape,scale).unwrap();
            let pixels=image::load_from_memory(&bytes).unwrap().to_rgba8();
            assert_eq!(pixels.dimensions(),(94*u32::from(scale),56*u32::from(scale)));
            assert_eq!(pixels.get_pixel(0,0).0,[0,0,0,0]);
            let px=pixels.get_pixel(25*u32::from(scale),22*u32::from(scale)).0;
            assert_eq!(px,[255,255,255,255]);
            let layer=pixels.get_pixel(60*u32::from(scale),30*u32::from(scale)).0;
            assert!(layer[2]>140 && layer[0]<190 && layer[3]==255,"{layer:?}");
        }
    }

    #[test]
    fn bundled_cef_exports_nested_logical_group_at_its_visible_union() {
        if cef_worker_executable().is_none() { return; }
        let mut project=Project::new("Group selection".into(),
            desegnos_core::Viewport {width:320,height:240},desegnos_core::Appearance::Light).unwrap();
        let page=project.home_page_id;
        let size=project.pages[0].base_size_id();
        let [group,nested,a,b,hidden,neighbor]=std::array::from_fn(|_|Uuid::new_v4());
        project.pages[0].sizes[0].replace_file_code(Some(desegnos_core::SharedPageCode::new(desegnos_core::PageCode {
            html:format!(r#"<!doctype html><main><div data-d="{group}" data-d-kind="group" id="outer"></div><div data-d="{nested}" data-d-kind="group" id="inner"></div><div data-d="{a}" id="a"></div><div data-d="{b}" id="b"><i></i></div><div data-d="{hidden}" id="hidden" hidden></div><div data-d="{neighbor}" id="neighbor"></div></main>"#),
            css:"main{background:#eb6819}
                 #outer{display:contents}
                 #inner,#a,#b,#hidden,#neighbor{position:absolute}
                 #inner{left:60px;top:45px;width:22px;height:16px;background:#1195bb}
                 #a{left:65px;top:65px;width:39px;height:36px;background:#ad338a}
                 #b{left:138px;top:69px;width:43px;height:48px;background:#27a060}
                 #b i{display:block;margin:10px;width:9px;height:8px;background:white}
                 #hidden{left:225px;top:130px;width:85px;height:90px;background:yellow}
                 #neighbor{left:100px;top:58px;width:70px;height:34px;background:red;z-index:4}".into(),
            js:String::new(),
        }).with_logical_groups(std::collections::BTreeMap::from([
            (group,vec![nested,b,hidden]),(nested,vec![a]),
        ])).unwrap()));
        let original=project.clone();
        for scale in [1,2,3] {
            let png=document_selection_png(&project,page,size,group,scale).unwrap();
            let pixels=image::load_from_memory(&png).unwrap().to_rgba8();
            let scale=u32::from(scale);
            let at=|x,y|pixels.get_pixel(x*scale,y*scale).0;
            assert_eq!(pixels.dimensions(),(121*scale,72*scale));
            assert_eq!(at(5,5),[17,149,187,255]); // painted inner anchor
            assert_eq!(at(12,28),[173,51,138,255]); // inner member
            assert_eq!(at(100,46),[39,160,96,255]); // outer member
            assert_eq!(at(91,38),[255,255,255,255]); // child survives isolation
            assert_eq!(at(60,27),[0,0,0,0]); // gap, not unrelated red cover
            assert!(!pixels.pixels().any(|pixel|pixel.0==[255,0,0,255]));
        }
        assert_eq!(project,original);
    }

    #[test]
    fn bundled_cef_selection_keeps_transformed_shadow_and_discloses_raster_svg() {
        if cef_worker_executable().is_none() { return; }
        let mut project=Project::new("Selection variants".into(),
            desegnos_core::Viewport {width:480,height:380},desegnos_core::Appearance::Light).unwrap();
        let page=project.home_page_id;
        let size=project.pages[0].base_size_id();
        let layer=Uuid::new_v4();
        project.pages[0].sizes[0].replace_file_code(Some(desegnos_core::PageCode {
            html:format!(r#"<!doctype html><main><article data-d="{layer}">Retain text</article></main>"#),
            css:"article{position:absolute;left:120px;top:100px;width:96px;height:56px;
                transform:rotate(23deg);background:#4d2596;color:#fff;box-shadow:17px 8px 0px #f29727}".into(),
            js:String::new(),
        }.into()));
        let png=document_selection_png(&project,page,size,layer,1).unwrap();
        let pixels=image::load_from_memory(&png).unwrap().to_rgba8();
        assert!(pixels.width()>110&&pixels.height()>90,"{:?}",pixels.dimensions());
        assert!(pixels.pixels().any(|p|p.0==[242,151,39,255]));
        let svg=document_selection_raster_svg(&project,page,size,layer,1).unwrap();
        let svg=String::from_utf8(svg).unwrap();
        assert!(svg.contains("data:image/png;base64,") && svg.contains("<image"));
        project.pages[0].sizes[0].code_mut().unwrap().css.push_str("article{mix-blend-mode:multiply}");
        assert!(document_selection_png(&project,page,size,layer,1).unwrap_err().contains("backdrop"));
    }

    #[test]
    fn bundled_cef_stroke_selection_svg_preserves_real_markers_and_colour(){
        if cef_worker_executable().is_none(){return;}
        let mut project=Project::new("Vector stroke".into(),desegnos_core::Viewport{width:540,height:360},desegnos_core::Appearance::Light).unwrap();
        let page=project.home_page_id;let size=project.pages[0].base_size_id();let layer=Uuid::new_v4();
        let code=desegnos_core::PageCode{html:format!(r#"<div data-d="{layer}" data-d-kind="path"><svg width="100%" height="100%" viewBox="0 0 1000 1000" preserveAspectRatio="none" style="display:block;overflow:visible"><path d="M0 500 L1000 500" stroke="var(--ink)" stroke-width="10" vector-effect="non-scaling-stroke" fill="none"/></svg></div>"#),
          css:format!(":root{{--ink:#ed3344}}[data-d='{layer}']{{position:absolute;left:120px;top:100px;width:300px;height:100px}}"),js:String::new()};
        let rect=Rect{x:120.,y:100.,width:300.,height:100.};
        let code=desegnos_core::set_document_stroke(&code,layer,540.,rect,desegnos_core::DocumentStrokeEdit::End("triangle")).unwrap();
        project.pages[0].sizes[0].replace_file_code(Some(code.into()));
        let png=document_selection_png(&project,page,size,layer,1).unwrap();
        let image=image::load_from_memory(&png).unwrap().to_rgba8();
        assert!(image.pixels().filter(|p|p.0==[237,51,68,255]).count()>3000,"actual shape paints in the token colour");
        let (svg,raster)=document_selection_svg(&project,page,size,layer,1).unwrap();
        assert!(!raster,"simple SVG must stay vector");
        let text=String::from_utf8(svg).unwrap();
        assert!(text.contains("<marker")&&text.contains("context-stroke")&&!text.contains("data:image/png"));
        assert!(text.contains("--ink"),"the selected vector includes its scoped colour variable");
    }

    #[test]
    fn bundled_cef_generated_markers_are_isolated_from_broad_author_css(){
        if cef_worker_executable().is_none(){return;}
        let mut project=Project::new("Protected SVG markers".into(),desegnos_core::Viewport{width:720,height:540},desegnos_core::Appearance::Light).unwrap();
        let page=project.home_page_id;let size=project.pages[0].base_size_id();let layer=Uuid::new_v4();
        let rect=Rect{x:200.,y:140.,width:320.,height:180.};
        let raw=desegnos_core::PageCode{html:format!(r#"<div id="art" data-d="{layer}" data-d-kind="path"><svg width="100%" height="100%" viewBox="0 0 1000 1000" preserveAspectRatio="none" style="display:block;overflow:visible"><path d="M100 250 L900 750" vector-effect="non-scaling-stroke"/></svg></div>"#),
          css:":root{--ink:#ed4367}#art{position:absolute;left:200px;top:140px;width:320px;height:180px}".into(),js:String::new()};
        let strip_helper_styles=|mut html:String|{
            while let Some(start)=html.find(" style=\"all:initial!important;"){
                let inner=start+" style=\"".len();
                let end=inner+html[inner..].find('"').unwrap()+1;html.replace_range(start..end,"");
            }
            html
        };
        for (start,end,selector,paint,hostile) in [
            ("arrow","triangle","#art svg path","stroke:var(--ink);stroke-width:16px;fill:none",false),
            ("circle","diamond","#art svg *","stroke:#13bf85!important;stroke-width:22px!important;fill:none!important",true),
            ("diamond","arrow","#art svg path","stroke:var(--ink)!important;stroke-width:22px!important;fill:none!important;stroke-linecap:square!important;stroke-linejoin:bevel!important;stroke-dasharray:28 9!important",true),
        ]{
            let suffix=if hostile{"#art svg g{transform:rotate(17deg)!important;opacity:.1!important;filter:blur(5px)!important}#art svg marker{overflow:hidden!important;visibility:hidden!important}"}else{""};
            let mut code=raw.clone();code.css.push_str(&format!("@layer author{{{selector}{{{paint}}}}}{suffix}"));
            let code=desegnos_core::set_document_stroke(&code,layer,720.,rect,desegnos_core::DocumentStrokeEdit::Start(start)).unwrap();
            let code=desegnos_core::set_document_stroke(&code,layer,720.,rect,desegnos_core::DocumentStrokeEdit::End(end)).unwrap();
            let mut reference=code.clone();
            // Independent intended geometry: restrict author paint to the
            // original direct child, and remove generated isolation CSS so
            // nominal SVG marker attrs/transform are the actual reference.
            reference.css=format!("{}@layer author{{#art svg>path{{{paint}}}}}",raw.css);
            reference.html=strip_helper_styles(reference.html);
            project.pages[0].sizes[0].replace_file_code(Some(reference.into()));
            let expected=image::load_from_memory(&document_selection_png(&project,page,size,layer,1).unwrap()).unwrap().to_rgba8();
            project.pages[0].sizes[0].replace_file_code(Some(code.into()));
            let actual=image::load_from_memory(&document_selection_png(&project,page,size,layer,1).unwrap()).unwrap().to_rgba8();
            assert_eq!(actual.dimensions(),expected.dimensions(),"marker geometry {start}/{end}");
            assert!(actual.pixels().zip(expected.pixels()).all(|(a,b)|a.0.iter().zip(b.0).all(|(&v,w)|v.abs_diff(w)<=1)),"marker paint {start}/{end}");
            assert!(actual.width()>260&&actual.height()>100,"actual arrowhead/line pixels not missing");
            let (svg,raster)=document_selection_svg(&project,page,size,layer,1).unwrap();
            assert!(!raster,"protected markers stay editable SVG");
            let text=String::from_utf8(svg).unwrap();
            assert!(text.contains("context-stroke")&&text.contains("!important")&&text.contains("<marker"));
            // Re-render the actual standalone vector, not an attribute/count
            // assertion. Compare straight RGBA composited on white.
            let mut session=CefCaptureSession::start(actual.dimensions()).unwrap();
            let standalone=CanvasDocument{html:format!("<!doctype html><html><head><style>html,body{{margin:0;overflow:hidden;background:transparent}}svg{{display:block}}</style></head><body>{text}</body></html>"),
                css:String::new(),js:String::new(),assets:BTreeMap::new()};
            let rendered=image::load_from_memory(&session.capture_png_page(standalone,"index.html",actual.dimensions(),1).unwrap()).unwrap().to_rgba8();
            let over_white=|p:&image::Rgba<u8>,i:usize|((u32::from(p[i])*u32::from(p[3])+255*(255-u32::from(p[3]))+127)/255) as u8;
            if let Ok(dir)=std::env::var("DESEGNOS_STROKE_TEST_EVIDENCE"){
                let dir=PathBuf::from(dir);fs::create_dir_all(&dir).unwrap();
                actual.save(dir.join(format!("{start}-{end}-actual.png"))).unwrap();
                rendered.save(dir.join(format!("{start}-{end}-standalone.png"))).unwrap();
                fs::write(dir.join(format!("{start}-{end}.svg")),&text).unwrap();
            }
            assert_eq!(actual.dimensions(),rendered.dimensions());
            let mut sum=0u64;let mut intersection=0u64;let mut union=0u64;let mut interior_max=0u8;let mut interior=0u64;
            for (x,y,a) in actual.enumerate_pixels(){
                let b=rendered.get_pixel(x,y);let opaque_a=a[3]>240;let opaque_b=b[3]>240;
                intersection+=u64::from(opaque_a&&opaque_b);union+=u64::from(opaque_a||opaque_b);
                for i in 0..3{sum+=u64::from(over_white(a,i).abs_diff(over_white(b,i)));}
                // A different SVG viewport/composition path can round edge
                // anti-aliasing slightly differently. Solid marker interiors
                // and coverage must still match; a missing/inflated glyph fails.
                if opaque_a&&x>0&&y>0&&x+1<actual.width()&&y+1<actual.height()
                    &&[(x-1,y),(x+1,y),(x,y-1),(x,y+1)].into_iter().all(|(x,y)|actual.get_pixel(x,y)[3]>240){
                    interior+=1;for i in 0..4{interior_max=interior_max.max(a[i].abs_diff(b[i]));}
                }
            }
            let mean=sum as f64/(3.*f64::from(actual.width())*f64::from(actual.height()));
            let iou=intersection as f64/union.max(1) as f64;
            assert!(interior>1000&&interior_max<=3&&iou>=0.985&&mean<=0.5,
                "standalone marker paint {start}/{end}: interior {interior}, max {interior_max}, IoU {iou}, mean {mean}");
        }
    }

    #[test]
    fn bundled_cef_alignment_helpers_ignore_author_use_rect_and_mask_css(){
        if cef_worker_executable().is_none(){return;}
        let mut project=Project::new("Protected SVG alignment".into(),desegnos_core::Viewport{width:640,height:420},desegnos_core::Appearance::Light).unwrap();
        let page=project.home_page_id;let size=project.pages[0].base_size_id();let layer=Uuid::new_v4();
        let rect=Rect{x:180.,y:120.,width:240.,height:140.};
        let raw=desegnos_core::PageCode{html:format!(r##"<div id="art" data-d="{layer}" data-d-kind="path"><svg width="100%" height="100%" viewBox="0 0 1000 1000" preserveAspectRatio="none" style="display:block;overflow:visible"><path d="M0 0 L1000 0 L1000 1000 L0 1000 Z" fill="#37b545" stroke="#ed3344" stroke-width="10" vector-effect="non-scaling-stroke"/></svg></div>"##),
          css:"#art{position:absolute;left:180px;top:120px;width:240px;height:140px}".into(),js:String::new()};
        for (align,expected_dimensions) in [("inside",(240,140)),("outside",(260,160))]{
            let clean=desegnos_core::set_document_stroke(&raw,layer,640.,rect,desegnos_core::DocumentStrokeEdit::Align(align)).unwrap();
            project.pages[0].sizes[0].replace_file_code(Some(clean.into()));
            let expected=image::load_from_memory(&document_selection_png(&project,page,size,layer,1).unwrap()).unwrap().to_rgba8();
            let mut broad=raw.clone();broad.css.push_str("@layer author{#art svg rect{fill:lime!important;stroke:blue!important;stroke-width:50px!important;x:0!important;y:0!important;width:0!important}#art svg use{fill:orange!important;stroke:blue!important;opacity:.1!important;filter:blur(9px)!important;transform:rotate(17deg)!important}#art svg mask{mask-type:alpha!important}#art svg clipPath{visibility:hidden!important}}");
            let protected=desegnos_core::set_document_stroke(&broad,layer,640.,rect,desegnos_core::DocumentStrokeEdit::Align(align)).unwrap();
            assert_eq!(protected.css,broad.css);
            project.pages[0].sizes[0].replace_file_code(Some(protected.into()));
            let actual=image::load_from_memory(&document_selection_png(&project,page,size,layer,1).unwrap()).unwrap().to_rgba8();
            assert_eq!(actual.dimensions(),expected_dimensions,"true stroke footprint {align}");
            assert_eq!(actual.dimensions(),expected.dimensions());
            assert!(actual.pixels().zip(expected.pixels()).all(|(a,b)|a.0.iter().zip(b.0).all(|(&v,w)|v.abs_diff(w)<=1)),"author helper CSS must not change stroke paint {align}");
            assert_eq!(actual.get_pixel(4,actual.height()/2).0,[237,51,68,255]);
            assert_eq!(actual.get_pixel(16,actual.height()/2).0,[55,181,69,255]);
            let (svg,raster)=document_selection_svg(&project,page,size,layer,1).unwrap();
            assert!(!raster,"alignment helper should remain editable SVG");
            assert!(String::from_utf8(svg).unwrap().contains("!important"));
        }
    }

    #[test]
    fn layered_print_detection_does_not_rasterize_default_backgrounds(){
        assert!(!layered_print_paint("<div style=\"background-blend-mode:normal!important\"></div>", "div{background-blend-mode:normal,normal;background:#eee}"));
        assert!(!layered_print_paint("", "div{background-image:var(--desegnos-fill-overlay-opaque,linear-gradient(red,red));background-blend-mode:normal}"));
        assert!(layered_print_paint("", "div{background-image:-webkit-cross-fade(url(a.png),url(b.png),50%)}"));
        assert!(layered_print_paint("", "div{background-blend-mode:multiply,normal}"));
        assert!(layered_print_paint("<div style=\"background-blend-mode:screen\"></div>", ""));
        assert!(layered_print_paint("", "#box{BACKGROUND-BLEND-MODE:normal,multiply}"));
        assert!(layered_print_paint("", "div{BACKGROUND-IMAGE:-WEBKIT-CROSS-FADE(url(a.png),url(b.png),50%)}"));
        assert!(layered_print_paint("<div STYLE='BACKGROUND-BLEND-MODE:screen!important'></div>", ""));
        assert!(layered_print_paint("<style>div{background-image:var(--fade)}</style>", ":root{--fade:-webkit-cross-fade(url(a),url(b),25%)}"));
        assert!(!layered_print_paint("<p title='background-blend-mode:multiply'>-webkit-cross-fade()</p><script>let x='background-blend-mode:screen'</script>", "/* -webkit-cross-fade(red,blue,50%) */ div {content:'-webkit-cross-fade()';background-image:url('-webkit-cross-fade(foo).png');background-blend-mode: NORMAL /* inert */ }"));
        assert!(!layered_print_paint("", ":root{--unused:-webkit-cross-fade(url(a),url(b),25%)} div{background:#eee}"));

    }

    #[test]
    fn cef_mixed_pdf_preserves_layered_paint_and_normal_vector_text(){
        if cef_worker_executable().is_none(){return;}
        let document=|layered:bool|CanvasDocument{
            html:format!("<!doctype html><html><head><link rel=\"stylesheet\" href=\"index.css\"></head><body><div>{}</div></body></html>",if layered{"Raster artwork"}else{"Selectable normal slide"}),
            css:if layered{
                "html,body{margin:0;background:#224466}div{position:absolute;left:40px;top:20px;width:240px;height:140px;color:white;background-color:#332211;background-image:-webkit-cross-fade(linear-gradient(#a15cdd,#a15cdd),linear-gradient(transparent,transparent),78%),-webkit-cross-fade(radial-gradient(circle at 20% 30%,red,transparent),linear-gradient(transparent,transparent),50%),linear-gradient(#ffaa55,#2255aa);background-blend-mode:normal,normal,multiply}".into()
            }else{"html,body{margin:0;background:white}div{position:absolute;left:20px;top:20px;color:black;font-size:22px;background-image:var(--desegnos-fill-overlay-opaque,linear-gradient(#eeeeee,#dddddd));background-blend-mode:normal}".into()},
            js:String::new(),assets:BTreeMap::new(),
        };
        let target=CaptureTarget{page_id:Uuid::new_v4(),path:"index.html".into(),size:(320,180),scale:1,hide_tagged:false,dark:false};
        let mut session=CefCaptureSession::start(target.size).unwrap();
        let png=session.capture_png_page(document(true),&target.path,target.size,1).unwrap();
        let expected=image::load_from_memory(&png).unwrap().to_rgba8();
        session.begin_pdf().unwrap();
        session.capture_pdf_slide(document(true),&target).unwrap();
        session.capture_pdf_slide(document(false),&target).unwrap();
        let pdf=session.finish_pdf().unwrap();
        assert_eq!(session.rasterized_pdf_slides,[1]);
        assert!(pdf.starts_with(b"%PDF-"));
        let path=session.root.join("mixed-paint-test.pdf");
        fs::write(&path,pdf).unwrap();
        // Poppler is optional on non-Linux hosts; where available compare
        // actual printed pixels and verify normal pages retain text.
        let prefix=session.root.join("mixed-paint-test");
        if let Ok(output)=Command::new("pdftoppm").args(["-png","-r","96","-f","1","-l","1","-singlefile"]).arg(&path).arg(&prefix).output(){
            assert!(output.status.success(),"{:?}",output.stderr);
            let actual=image::open(prefix.with_extension("png")).unwrap().to_rgba8();
            assert_eq!(actual.dimensions(),target.size);
            for (x,y) in [(50,80),(120,90),(200,130),(260,140),(25,160)]{
                let a=actual.get_pixel(x,y).0;let e=expected.get_pixel(x,y).0;
                assert!(a[..3].iter().zip(&e[..3]).all(|(&a,&e)|a.abs_diff(e)<=2),"({x},{y}) PDF {a:?}, CEF {e:?}");
            }
        }
        if let Ok(output)=Command::new("pdftotext").arg(&path).arg("-").output(){
            assert!(output.status.success());let text=String::from_utf8_lossy(&output.stdout);
            assert!(text.contains("Selectable normal slide"),"{text}");
            assert!(!text.contains("Raster artwork"),"{text}");
        }
    }

    #[test]
    fn cef_pdf_restores_canvas_background_and_keeps_solid_text_selectable() {
        if cef_worker_executable().is_none() { return; }
        let cases = [
            ((320,180), ":root{--paper:#af284c;--ink:white}body{background:var(--paper);color:var(--ink)}", "Body vector", [175,40,76], true),
            ((400,220), "html{background:#23456a}body{background:transparent;color:white}", "Root vector", [35,69,106], true),
            ((300,300), "body{background:rgba(40,80,120,.5);color:black}", "Alpha vector", [147,167,187], true),
            ((360,200), "body{background:transparent;color:black}", "Transparent vector", [255,255,255], true),
            ((350,240), "body{background:linear-gradient(#af284c,#235789);color:white}", "Gradient raster", [0,0,0], false),
            ((380,210), "body{background:#af284c;color:white}@media print{body{background:white;color:black}}", "Media raster", [175,40,76], false),
        ];
        let doc = |style: &str, title: &str| CanvasDocument {
            html: format!("<!doctype html><html><head><link rel=\"stylesheet\" href=\"index.css\"></head><body><h1>{title}</h1><div></div></body></html>"),
            css: format!("html,body{{margin:0}}h1{{font:30px sans-serif;margin:10px}}div{{position:absolute;left:30px;top:70px;width:40px;height:30px;background:#345681}}{style}"),
            js: String::new(), assets: BTreeMap::new(),
        };
        let mut session = CefCaptureSession::start(cases[0].0).unwrap();
        let gradient = image::load_from_memory(&session.capture_png_page(
            doc(cases[4].1,cases[4].2),"index.html",cases[4].0,1).unwrap()).unwrap().to_rgb8();
        session.begin_pdf().unwrap();
        for (size,style,title,_,_) in cases {
            let target = CaptureTarget{page_id:Uuid::new_v4(),path:"index.html".into(),size,scale:1,hide_tagged:false,dark:false};
            session.capture_pdf_slide(doc(style,title),&target).unwrap();
        }
        let pdf = session.finish_pdf().unwrap();
        assert_eq!(session.rasterized_pdf_slides,[5,6]);
        let path = session.root.join("canvas-background-test.pdf");
        fs::write(&path,pdf).unwrap();
        if let Ok(output)=Command::new("pdftotext").arg(&path).arg("-").output() {
            assert!(output.status.success());
            let text=String::from_utf8_lossy(&output.stdout);
            for (_,_,title,_,vector) in cases {
                assert_eq!(text.contains(title),vector,"{title}: {text}");
            }
        }
        let prefix=session.root.join("canvas-background-test");
        for (idx,(size,_,title,background,_)) in cases.iter().enumerate() {
            let page=(idx+1).to_string();
            if let Ok(output)=Command::new("pdftoppm").args(["-png","-r","96","-f",&page,"-l",&page,"-singlefile"]).arg(&path).arg(&prefix).output() {
                assert!(output.status.success(),"{:?}",output.stderr);
                let image=image::open(prefix.with_extension("png")).unwrap().to_rgb8();
                assert_eq!(image.dimensions(),*size,"{title}");
                let matches=|actual:[u8;3],expected:[u8;3]| actual.iter().zip(expected).all(|(&a,b)|a.abs_diff(b)<=3);
                for (x,y) in [(size.0-5,size.1-5),(size.0-8,30)] {
                    let expected=if idx==4 { gradient.get_pixel(x,y).0 } else { *background };
                    let actual=image.get_pixel(x,y).0;
                    assert!(matches(actual,expected),"{title} ({x},{y}): {actual:?} != {expected:?}");
                }
                assert!(matches(image.get_pixel(45,85).0,[52,86,129]),"{title} swatch");
                let ink=if matches!(idx,2|3){[0,0,0]}else{[255,255,255]};
                assert!(image.enumerate_pixels().filter(|(x,y,px)| *x<250 && *y<55 && matches(px.0,ink)).count()>70,
                    "{title} must paint the visible title, not merely retain extractable text");
            }
        }
    }

    #[test]
    fn cef_pdf_recovers_only_unverified_final_slide() {
        if cef_worker_executable().is_none() { return; }
        let size=(320,180);
        let target=CaptureTarget{page_id:Uuid::new_v4(),path:"index.html".into(),size,scale:1,hide_tagged:false,dark:false};
        let doc=|title:&str|CanvasDocument{
            html:format!("<!doctype html><html><head><link rel=\"stylesheet\" href=\"index.css\"></head><body><h1>{title}</h1></body></html>"),
            css:"body{margin:0;background:#af284c;color:white}h1{font:30px sans-serif;margin:10px}".into(),
            js:String::new(),assets:BTreeMap::new(),
        };
        let mut session=CefCaptureSession::start(size).unwrap();
        session.begin_pdf().unwrap();
        session.capture_pdf_slide(doc("First vector"),&target).unwrap();
        session.capture_pdf_slide(doc("Recovery raster"),&target).unwrap();
        session.capture_pdf_slide(doc("Last vector"),&target).unwrap();
        // Simulate a lost final receipt without script timing dependencies.
        session.staged_pdf_slides.as_mut().unwrap().0[1].backdrop_token=Some(Uuid::new_v4().to_string());
        let pdf=session.finish_pdf().unwrap();
        assert_eq!(session.rasterized_pdf_slides,[2]);
        let path=session.root.join("recover-final-slide.pdf");
        fs::write(&path,pdf).unwrap();
        if let Ok(output)=Command::new("pdftotext").arg(&path).arg("-").output(){
            assert!(output.status.success());
            let text=String::from_utf8_lossy(&output.stdout);
            assert!(text.contains("First vector")&&text.contains("Last vector")&&!text.contains("Recovery raster"),"{text}");
        }
        let prefix=session.root.join("recover-final-slide");
        if let Ok(output)=Command::new("pdftoppm").args(["-png","-r","96","-f","2","-l","2","-singlefile"]).arg(&path).arg(&prefix).output(){
            assert!(output.status.success());
            let image=image::open(prefix.with_extension("png")).unwrap().to_rgb8();
            assert_eq!(image.dimensions(),size);
            let actual=image.get_pixel(315,175).0;
            assert!(actual.iter().zip([175u8,40,76]).all(|(&a,b)|a.abs_diff(b)<=3),"{actual:?}");
        }
    }

    #[test]
    fn cef_worker_captures_social_png_vector_pdf_and_isolated_placement() {
        if cef_worker_executable().is_none() {
            return;
        }
        let mut project = Project::new(
            "CEF Capture".into(),
            desegnos_core::Viewport {
                width: 640,
                height: 360,
            },
            desegnos_core::Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        project.pages[0].output = OutputType::Slide;
        let mut card = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box,
            Rect {
                x: 40.0,
                y: 40.0,
                width: 240.0,
                height: 120.0,
            },
        );
        card.style.fill = Some("linear-gradient(135deg, #ff0000 0%, #0000ff 100%)".into());
        card.text = "Hello Vector PDF".into();
        let card_id = card.id;
        project.pages[0].sizes[0].replace_legacy_elements(vec![card].into());

        // 1. PNG capture
        let doc = CanvasDocument::for_editor_layout(&project, page_id, size_id).unwrap();
        let path = desegnos_core::page_file(&project.pages[0]).to_lowercase();
        let mut session = CefCaptureSession::start((640, 360)).unwrap();
        let png = session
            .capture_png_page(doc, &path, (640, 360), 1)
            .unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!((img.width(), img.height()), (640, 360));
        let px = img.get_pixel(60, 60).0;
        assert!(px[0] > 180 && px[3] == 255, "expected red-ish gradient pixel at (60,60), got {px:?}");

        // 2. Isolated-world placement measurement
        let doc = CanvasDocument::for_editor_layout(&project, page_id, size_id).unwrap();
        let placement = session
            .capture_placement_page(doc, &path, (640, 360))
            .unwrap();
        let rect = placement.tracked.get(&card_id).expect("tracked card rect");
        assert!((rect.x - 40.0).abs() <= 2.0 && (rect.width - 240.0).abs() <= 2.0, "unexpected rect: {rect:?}");

        // 3. Vector PDF capture
        let doc = CanvasDocument::for_page(&project, page_id).unwrap();
        session.begin_pdf().unwrap();
        let target = CaptureTarget {
            page_id,
            path,
            size: (640, 360),
            scale: 1,
            hide_tagged: false,
            dark: false,
        };
        session.capture_pdf_slide(doc, &target).unwrap();
        let pdf = session.finish_pdf().unwrap();
        assert!(pdf.starts_with(b"%PDF-"), "expected valid PDF header");
        assert!(pdf.len() > 500, "expected non-trivial PDF output");
    }

    #[test]
    fn des335_v5_prefers_color_scheme_and_dark_transparent_snapshot_parity() {
        let mk_doc = |css: &str, assets: BTreeMap<String, std::sync::Arc<Vec<u8>>>| CanvasDocument {
            html: "<!doctype html><html><body></body></html>".into(),
            css: css.into(),
            js: String::new(),
            assets,
        };
        assert!(!has_prefers_color_scheme_css(&mk_doc(
            "body{background:#fff}",
            BTreeMap::new()
        )));
        assert!(has_prefers_color_scheme_css(&mk_doc(
            "@media (prefers-color-scheme: dark){.a{color:#fff}}",
            BTreeMap::new()
        )));
        assert!(has_prefers_color_scheme_css(&mk_doc(
            "body{background:#fff}",
            BTreeMap::from([(
                "theme.css".into(),
                std::sync::Arc::new(b"body{color:light-dark(#111,#eee)}".to_vec()),
            )]),
        )));

        if cef_worker_executable().is_none() {
            return;
        }
        let mut session = CefCaptureSession::start((320, 180)).unwrap();
        let close = |actual: [u8; 4], expected: [u8; 4]| {
            actual
                .iter()
                .zip(expected)
                .all(|(&a, b)| a.abs_diff(b) <= 3)
        };
        let box_html = r#"<!doctype html><html><head><meta charset="utf-8"><link rel="stylesheet" href="index.css"></head><body><div style="position:absolute;left:20px;top:20px;width:80px;height:60px;background:#f2e9cf;opacity:.54"></div><div style="position:absolute;left:120px;top:20px;width:80px;height:60px;background:#264d83"></div></body></html>"#;
        let empty_html = r#"<!doctype html><html><head><meta charset="utf-8"><link rel="stylesheet" href="index.css"></head><body></body></html>"#;
        let cases: &[(&str, bool, &str, &str, [u8; 4], [u8; 4], [u8; 4])] = &[
            (
                "dark-transparent",
                true,
                box_html,
                "html,body{margin:0;height:100%}",
                [0, 0, 0, 0],
                [242, 233, 207, 138],
                [38, 77, 131, 255],
            ),
            (
                "body-gradient",
                false,
                box_html,
                "html,body{margin:0;height:100%}body{background:linear-gradient(#275744,#275744)}",
                [39, 87, 68, 255],
                [148, 166, 143, 255],
                [38, 77, 131, 255],
            ),
            (
                "empty-transparent",
                true,
                empty_html,
                "html,body{margin:0;height:100%}",
                [0, 0, 0, 0],
                [0, 0, 0, 0],
                [0, 0, 0, 0],
            ),
        ];
        for &(label, dark, html, css, exp_bg, exp_card, exp_opq) in cases {
            session.set_dark(dark).unwrap();
            for scale in [1u32, 2, 3] {
                let doc = CanvasDocument {
                    html: html.into(),
                    css: css.into(),
                    js: String::new(),
                    assets: BTreeMap::new(),
                };
                let dims = (320 * scale, 180 * scale);
                let png = session
                    .capture_png_page(doc, "index.html", dims, scale)
                    .unwrap();
                let img = image::load_from_memory(&png).unwrap().to_rgba8();
                assert_eq!(img.dimensions(), dims, "{label} {scale}x");
                assert!(
                    close(img.get_pixel(5 * scale, 5 * scale).0, exp_bg),
                    "{label} {scale}x bg={:?}",
                    img.get_pixel(5 * scale, 5 * scale).0
                );
                assert!(
                    close(img.get_pixel(40 * scale, 40 * scale).0, exp_card),
                    "{label} {scale}x card={:?}",
                    img.get_pixel(40 * scale, 40 * scale).0
                );
                assert!(
                    close(img.get_pixel(150 * scale, 40 * scale).0, exp_opq),
                    "{label} {scale}x opaque={:?}",
                    img.get_pixel(150 * scale, 40 * scale).0
                );
            }
        }

        // Mixed-theme preference PDF: Slide 1 (Dark + prefers-color-scheme) and
        // Slide 2 (Light + html{color-scheme:dark} + prefers-color-scheme)
        // rasterize for truthful preference parity while Slide 3 (ordinary Light
        // + prefers-color-scheme) stays vector.
        let pref_html = r#"<!doctype html><html><head><meta charset="utf-8"><link rel="stylesheet" href="index.css"></head><body><div class="s" style="position:absolute;left:20px;top:20px;width:80px;height:60px"></div><h1>OK</h1></body></html>"#;
        let pref_css = "html,body{margin:0;height:100%}.s{background:#cc2222}@media(prefers-color-scheme:dark){.s{background:#22aa44}}";
        session.begin_pdf().unwrap();
        for (dark, extra_css) in [
            (true, ""),
            (false, "html{color-scheme:dark}"),
            (false, ""),
        ] {
            let doc = CanvasDocument {
                html: pref_html.into(),
                css: format!("{pref_css}{extra_css}"),
                js: String::new(),
                assets: BTreeMap::new(),
            };
            let target = CaptureTarget {
                page_id: Uuid::new_v4(),
                path: "index.html".into(),
                size: (320, 180),
                scale: 1,
                hide_tagged: false,
                dark,
            };
            session.capture_pdf_slide(doc, &target).unwrap();
        }
        let pdf = session.finish_pdf().unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert_eq!(session.rasterized_pdf_slides, vec![1, 2]);
    }
}
