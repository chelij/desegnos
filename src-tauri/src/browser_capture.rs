use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

pub struct CaptureInput<'a> {
    pub html: &'a str,
    pub css: &'a str,
    pub js: &'a str,
    pub assets: &'a BTreeMap<String, Arc<Vec<u8>>>,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
}

pub fn find_headless_browser() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("DESEGNOS_BROWSER") {
        let path = PathBuf::from(explicit.trim());
        if path.is_file() {
            return Some(path);
        }
    }
    for candidate in [
        "chromium",
        "chromium-browser",
        "google-chrome",
        "google-chrome-stable",
        "microsoft-edge",
        "msedge",
        "chrome",
    ] {
        if let Some(found) = find_on_path(candidate) {
            return Some(found);
        }
    }
    #[cfg(target_os = "macos")]
    for path in [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    ] {
        let p = PathBuf::from(path);
        if p.is_file() {
            return Some(p);
        }
    }
    #[cfg(target_os = "windows")]
    for path in [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
    ] {
        let p = PathBuf::from(path);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn find_on_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn stage_document(dir: &Path, input: &CaptureInput<'_>, for_pdf: bool) -> Result<PathBuf, String> {
    for (rel, bytes) in input.assets {
        if rel.is_empty() || rel.starts_with('/') || rel.contains("..") {
            continue;
        }
        let dest = dir.join(rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Failed creating asset dir: {e}"))?;
        }
        std::fs::write(&dest, bytes.as_slice()).map_err(|e| format!("Failed writing asset {rel}: {e}"))?;
    }
    let css_body = if for_pdf {
        format!(
            "@page {{ size: {}px {}px; margin: 0; }}\nhtml, body {{ margin: 0; padding: 0; -webkit-print-color-adjust: exact; print-color-adjust: exact; }}\n{}",
            input.width.max(1),
            input.height.max(1),
            input.css
        )
    } else {
        input.css.to_owned()
    };
    std::fs::write(dir.join("styles.css"), css_body.as_bytes())
        .map_err(|e| format!("Failed writing styles.css: {e}"))?;
    if !input.js.trim().is_empty() {
        std::fs::write(dir.join("behaviours.js"), input.js.as_bytes())
            .map_err(|e| format!("Failed writing behaviours.js: {e}"))?;
    }
    let mut html = input.html.to_owned();
    if !html.contains("styles.css") && !css_body.trim().is_empty() {
        let style_tag = format!("<style>\n{css_body}\n</style>");
        if let Some(pos) = html.find("</head>") {
            html.insert_str(pos, &style_tag);
        } else {
            html = format!("<!doctype html><html><head><meta charset=\"utf-8\">{style_tag}</head><body>{html}</body></html>");
        }
    }
    let index_path = dir.join("index.html");
    std::fs::write(&index_path, html.as_bytes())
        .map_err(|e| format!("Failed writing index.html: {e}"))?;
    Ok(index_path)
}

struct CaptureDir(PathBuf);

impl CaptureDir {
    fn new() -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("desegnos-capture-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create temp dir: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for CaptureDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn capture_html_to_png(input: &CaptureInput<'_>) -> Result<Vec<u8>, String> {
    let browser = find_headless_browser()
        .ok_or_else(|| "No headless Chromium/Chrome binary found on PATH.".to_owned())?;
    let temp = CaptureDir::new()?;
    let index = stage_document(temp.path(), input, false)?;
    let out_png = temp.path().join("capture.png");
    let url = format!("file://{}", index.display());
    let output = Command::new(&browser)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--hide-scrollbars",
            &format!("--window-size={},{}", input.width.max(1), input.height.max(1)),
            &format!("--force-device-scale-factor={}", input.scale.clamp(1.0, 4.0)),
            &format!("--screenshot={}", out_png.display()),
            &url,
        ])
        .output()
        .map_err(|e| format!("Failed running headless browser: {e}"))?;
    if !output.status.success() || !out_png.is_file() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Headless PNG capture failed: {}", stderr.trim()));
    }
    std::fs::read(&out_png).map_err(|e| format!("Could not read captured PNG: {e}"))
}

pub fn capture_html_to_pdf(input: &CaptureInput<'_>) -> Result<Vec<u8>, String> {
    let browser = find_headless_browser()
        .ok_or_else(|| "No headless Chromium/Chrome binary found on PATH.".to_owned())?;
    let temp = CaptureDir::new()?;
    let index = stage_document(temp.path(), input, true)?;
    let out_pdf = temp.path().join("capture.pdf");
    let url = format!("file://{}", index.display());
    let output = Command::new(&browser)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--no-pdf-header-footer",
            &format!("--window-size={},{}", input.width.max(1), input.height.max(1)),
            &format!("--print-to-pdf={}", out_pdf.display()),
            &url,
        ])
        .output()
        .map_err(|e| format!("Failed running headless browser: {e}"))?;
    if !output.status.success() || !out_pdf.is_file() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Headless PDF capture failed: {}", stderr.trim()));
    }
    std::fs::read(&out_pdf).map_err(|e| format!("Could not read captured PDF: {e}"))
}

pub fn capture_slides_to_pdf(
    slides: &[(&desegnos_core::CanvasDocument, u32, u32)],
) -> Result<Vec<u8>, String> {
    if slides.is_empty() {
        return Err("No slides to capture.".to_owned());
    }
    if slides.len() == 1 {
        let (doc, width, height) = slides[0];
        return capture_html_to_pdf(&CaptureInput {
            html: &doc.html,
            css: &doc.css,
            js: &doc.js,
            assets: &doc.assets,
            width,
            height,
            scale: 1.0,
        });
    }
    let browser = find_headless_browser()
        .ok_or_else(|| "No headless Chromium/Chrome/Edge binary found.".to_owned())?;
    let temp = CaptureDir::new()?;
    let mut page_rules = String::new();
    let mut frames = String::new();
    let mut max_w = 1u32;
    let mut max_h = 1u32;
    for (i, (doc, width, height)) in slides.iter().enumerate() {
        let w = (*width).max(1);
        let h = (*height).max(1);
        max_w = max_w.max(w);
        max_h = max_h.max(h);
        let slide_dir = temp.path().join(format!("s{i}"));
        std::fs::create_dir_all(&slide_dir)
            .map_err(|e| format!("Failed creating slide dir: {e}"))?;
        stage_document(
            &slide_dir,
            &CaptureInput {
                html: &doc.html,
                css: &doc.css,
                js: &doc.js,
                assets: &doc.assets,
                width: w,
                height: h,
                scale: 1.0,
            },
            true,
        )?;
        page_rules.push_str(&format!("@page s{i} {{ size: {w}px {h}px; margin: 0; }}\n"));
        let break_rule = if i + 1 < slides.len() {
            "break-after: page;"
        } else {
            ""
        };
        frames.push_str(&format!(
            "<iframe src=\"s{i}/index.html\" style=\"display:block;border:0;margin:0;padding:0;width:{w}px;height:{h}px;page:s{i};{break_rule}\"></iframe>\n"
        ));
    }
    let deck_html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>\nhtml,body{{margin:0;padding:0;background:transparent;-webkit-print-color-adjust:exact;print-color-adjust:exact;}}\n{page_rules}</style></head><body>\n{frames}</body></html>"
    );
    let deck_path = temp.path().join("deck.html");
    std::fs::write(&deck_path, deck_html.as_bytes())
        .map_err(|e| format!("Failed writing deck.html: {e}"))?;
    let out_pdf = temp.path().join("deck.pdf");
    let url = format!("file://{}", deck_path.display());
    let output = Command::new(&browser)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--no-pdf-header-footer",
            &format!("--window-size={max_w},{max_h}"),
            &format!("--print-to-pdf={}", out_pdf.display()),
            &url,
        ])
        .output()
        .map_err(|e| format!("Failed running headless browser: {e}"))?;
    if !output.status.success() || !out_pdf.is_file() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Headless slide PDF capture failed: {}", stderr.trim()));
    }
    std::fs::read(&out_pdf).map_err(|e| format!("Could not read captured PDF: {e}"))
}

pub fn render_static(
    project: &desegnos_core::Project,
    plan: &desegnos_core::ExportPlan,
    include_slides: bool,
    include_images: bool,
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

    if include_slides
        && let Some(output) = plan
            .pages
            .iter()
            .find(|page| page.output == desegnos_core::OutputType::Slide)
    {
        let requested: std::collections::BTreeSet<_> =
            plan.pages.iter().map(|page| page.page_id).collect();
        let slides_res: Result<Vec<(desegnos_core::CanvasDocument, u32, u32)>, String> =
            desegnos_core::slide_order(project)
                .into_iter()
                .filter(|page| requested.contains(&page.id))
                .map(|page| {
                    let size = page.base_size();
                    let doc = desegnos_core::CanvasDocument::for_page(project, page.id)
                        .map_err(|e| e.to_string())?;
                    Ok((doc, size.width, size.height))
                })
                .collect();
        match slides_res {
            Ok(docs) if !docs.is_empty() => {
                let refs: Vec<(&desegnos_core::CanvasDocument, u32, u32)> =
                    docs.iter().map(|(d, w, h)| (d, *w, *h)).collect();
                record(&output.file, capture_slides_to_pdf(&refs));
            }
            Ok(_) => {}
            Err(err) => record(&output.file, Err(err)),
        }
    }

    if include_images {
        for output in plan
            .pages
            .iter()
            .filter(|page| page.output == desegnos_core::OutputType::Image)
        {
            let res = project
                .page(output.page_id)
                .map_err(|e| e.to_string())
                .and_then(|page| {
                    let size = page.base_size();
                    let doc = desegnos_core::CanvasDocument::for_page(project, page.id)
                        .map_err(|e| e.to_string())?;
                    capture_html_to_png(&CaptureInput {
                        html: &doc.html,
                        css: &doc.css,
                        js: &doc.js,
                        assets: &doc.assets,
                        width: size.width,
                        height: size.height,
                        scale: 1.0,
                    })
                });
            record(&output.file, res);
        }
    }

    (files, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_shared_asset_bytes_without_rewriting_them() {
        let bytes = Arc::new(vec![0, 7, 255, 4]);
        let assets = BTreeMap::from([("assets/picture.bin".to_owned(), bytes.clone())]);
        let dir = CaptureDir::new().expect("capture directory");
        stage_document(
            dir.path(),
            &CaptureInput {
                html: "<html><head></head><body></body></html>",
                css: "",
                js: "",
                assets: &assets,
                width: 128,
                height: 128,
                scale: 1.0,
            },
            false,
        )
        .expect("stage document");
        assert_eq!(
            std::fs::read(dir.path().join("assets/picture.bin")).expect("shared asset"),
            bytes.as_slice()
        );
    }

    #[test]
    fn headless_browser_captures_valid_png_and_pdf_from_html_css() {
        if find_headless_browser().is_none() {
            return;
        }
        let assets = BTreeMap::new();
        let input = CaptureInput {
            html: r#"<!doctype html><html><head><meta charset="utf-8"><link rel="stylesheet" href="styles.css"></head><body><div data-d="card" class="card">Desegnos</div></body></html>"#,
            css: r#"body { margin: 0; background: #111; } .card { display: flex; align-items: center; justify-content: center; width: 320px; height: 180px; color: #fff; font: 700 28px sans-serif; }"#,
            js: "",
            assets: &assets,
            width: 320,
            height: 180,
            scale: 1.0,
        };
        let png = capture_html_to_png(&input).expect("PNG capture");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "valid PNG signature");
        let pdf = capture_html_to_pdf(&input).expect("PDF capture");
        assert!(pdf.starts_with(b"%PDF-"), "valid PDF signature");

        let slide_one = desegnos_core::CanvasDocument {
            html: r#"<!doctype html><html><head><meta charset="utf-8"><link rel="stylesheet" href="styles.css"></head><body><h1>Slide One</h1></body></html>"#.into(),
            css: "body{margin:0;background:#fff;color:#111;font:700 32px sans-serif;}".into(),
            js: String::new(),
            assets: BTreeMap::new(),
        };
        let slide_two = desegnos_core::CanvasDocument {
            html: r#"<!doctype html><html><head><meta charset="utf-8"><link rel="stylesheet" href="styles.css"></head><body><h1>Slide Two</h1></body></html>"#.into(),
            css: "body{margin:0;background:#111;color:#fff;font:700 32px sans-serif;}".into(),
            js: String::new(),
            assets: BTreeMap::new(),
        };
        let deck_pdf =
            capture_slides_to_pdf(&[(&slide_one, 640, 360), (&slide_two, 640, 360)])
                .expect("multi-slide PDF capture");
        assert!(deck_pdf.starts_with(b"%PDF-"), "valid multi-slide PDF signature");
    }
}
