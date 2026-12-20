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

pub(crate) fn wrap_png_as_svg(png_bytes: &[u8], width: u32, height: u32) -> Vec<u8> {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\"><image width=\"{width}\" height=\"{height}\" href=\"data:image/png;base64,{b64}\"/></svg>"
    )
    .into_bytes()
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
            let prepared = project
                .page(output.page_id)
                .map_err(|e| e.to_string())
                .and_then(|page| {
                    let size = page.base_size();
                    let doc = desegnos_core::CanvasDocument::for_page(project, page.id)
                        .map_err(|e| e.to_string())?;
                    Ok((doc, size.width, size.height, size.code.is_some()))
                });
            match prepared {
                Ok((doc, width, height, is_code)) => {
                    let capture_at = |scale: f32| {
                        capture_html_to_png(&CaptureInput {
                            html: &doc.html,
                            css: &doc.css,
                            js: &doc.js,
                            assets: &doc.assets,
                            width,
                            height,
                            scale,
                        })
                    };
                    let res_1x = capture_at(1.0);
                    if let (Ok(png_bytes), true, Some(svg_file)) =
                        (&res_1x, is_code, output.companion_file.as_deref())
                    {
                        record(svg_file, Ok(wrap_png_as_svg(png_bytes, width, height)));
                    }
                    record(&output.file, res_1x);
                    if let Some(stem) = output.file.strip_suffix(".png") {
                        record(&format!("{stem}@2x.png"), capture_at(2.0));
                        record(&format!("{stem}@3x.png"), capture_at(3.0));
                    }
                }
                Err(err) => record(&output.file, Err(err)),
            }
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

    #[test]
    fn dark_mode_design_token_overrides_generated_root_in_chromium() {
        let Some(browser) = find_headless_browser() else {
            return;
        };
        let mut project = desegnos_core::Project::new(
            "Dark Token".into(),
            desegnos_core::Viewport {
                width: 800,
                height: 600,
            },
            desegnos_core::Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let brand_id = uuid::Uuid::new_v4();
        project.styles.colours.push(desegnos_core::ColourStyle {
            id: brand_id,
            name: "Brand".into(),
            value: "#112233".into(),
        });
        let mut generated =
            desegnos_core::generate_layout_code(&project, page_id, size_id).unwrap();
        generated.html = generated.html.replace(
            "</body>",
            "<div id=\"probe\" style=\"color:var(--token-brand);\">Probe</div></body>",
        );
        let original_css = generated.css.clone();
        project.pages[0].sizes[0].code = Some(generated.into());

        // Update light Brand to #334455 and add dark Brand #ddeeff without editing stored CSS.
        project.styles.colours[0].value = "#334455".into();
        project.styles.tokens.dark_colours.push(desegnos_core::ColourStyle {
            id: brand_id,
            name: "Brand".into(),
            value: "#ddeeff".into(),
        });
        assert_eq!(
            project.pages[0].sizes[0].code.as_ref().unwrap().css,
            original_css
        );

        let doc = desegnos_core::CanvasDocument::for_editor_layout(&project, page_id, size_id)
            .expect("compile CanvasDocument");
        let dir = CaptureDir::new().unwrap();
        let probe_html = doc.html.replace(
            "</body>",
            "<script>document.getElementById('probe').dataset.computed = getComputedStyle(document.getElementById('probe')).color;</script></body>",
        );
        std::fs::write(dir.path().join("index.html"), probe_html).unwrap();
        std::fs::write(dir.path().join("index.css"), &doc.css).unwrap();
        let url = format!("file://{}", dir.path().join("index.html").display());

        let light_out = std::process::Command::new(&browser)
            .args([
                "--headless=new",
                "--no-sandbox",
                "--disable-gpu",
                "--dump-dom",
                &url,
            ])
            .output()
            .expect("run light chromium");
        let light_dom = String::from_utf8_lossy(&light_out.stdout);
        assert!(
            light_dom.contains("data-computed=\"rgb(51, 68, 85)\""),
            "expected light rgb(51, 68, 85), got:\n{light_dom}"
        );

        let dark_out = std::process::Command::new(&browser)
            .args([
                "--headless=new",
                "--no-sandbox",
                "--disable-gpu",
                "--blink-settings=preferredColorScheme=0",
                "--dump-dom",
                &url,
            ])
            .output()
            .expect("run dark chromium");
        let dark_dom = String::from_utf8_lossy(&dark_out.stdout);
        assert!(
            dark_dom.contains("data-computed=\"rgb(221, 238, 255)\""),
            "expected dark rgb(221, 238, 255), got:\n{dark_dom}"
        );
    }

    #[test]
    fn slide_pdf_text_export_includes_master_slide_overlay_and_slide_numbers() {
        if find_headless_browser().is_none() {
            return;
        }
        let mut project = desegnos_core::Project::new(
            "Slide PDF Text".into(),
            desegnos_core::Viewport {
                width: 1280,
                height: 800,
            },
            desegnos_core::Appearance::Light,
        )
        .unwrap();
        let master_id = uuid::Uuid::new_v4();
        let mut footer = desegnos_core::empty_element(
            desegnos_core::ElementKind::Text,
            desegnos_core::Rect {
                x: 40.0,
                y: 640.0,
                width: 400.0,
                height: 36.0,
            },
        );
        footer.text = "Master Chrome Banner".into();
        let master = desegnos_core::Page {
            id: master_id,
            name: "Master".into(),
            path: "/master".into(),
            included: true,
            output: desegnos_core::OutputType::Slide,
            background: "#ffffff".into(),
            appearance: None,
            sizes: vec![desegnos_core::PageSize {
                id: uuid::Uuid::new_v4(),
                label: "Slide 16:9".into(),
                width: 1280,
                height: 720,
                x: 1500.0,
                y: 0.0,
                kind: desegnos_core::BoundaryKind::Screen,
                elements: vec![footer].into(),
                code: None,
            }]
            .into(),
        };
        let slide_id = uuid::Uuid::new_v4();
        let mut heading = desegnos_core::empty_element(
            desegnos_core::ElementKind::Text,
            desegnos_core::Rect {
                x: 60.0,
                y: 80.0,
                width: 600.0,
                height: 60.0,
            },
        );
        heading.text = "Regular Slide Content".into();
        let slide = desegnos_core::Page {
            id: slide_id,
            name: "Regular".into(),
            path: "/regular".into(),
            included: true,
            output: desegnos_core::OutputType::Slide,
            background: "#ffffff".into(),
            appearance: None,
            sizes: vec![desegnos_core::PageSize {
                id: uuid::Uuid::new_v4(),
                label: "Slide 16:9".into(),
                width: 1280,
                height: 720,
                x: 3000.0,
                y: 0.0,
                kind: desegnos_core::BoundaryKind::Screen,
                elements: vec![heading].into(),
                code: None,
            }]
            .into(),
        };
        project.pages.push(master);
        project.pages.push(slide);
        project.styles.slide_deck.master_page_id = Some(master_id);
        project.styles.slide_deck.show_slide_numbers = true;

        let plan =
            desegnos_core::plan_export(&project, &[project.home_page_id, master_id, slide_id], uuid::Uuid::new_v4())
                .unwrap();
        let (files, warnings) = render_static(&project, &plan, true, false);
        assert!(warnings.is_empty(), "warnings: {warnings:?}");
        let pdf = files.get("slides.pdf").expect("slides.pdf rendered");
        assert!(pdf.starts_with(b"%PDF-"));

        let dir = CaptureDir::new().unwrap();
        let pdf_path = dir.path().join("slides.pdf");
        std::fs::write(&pdf_path, pdf).unwrap();
        if let Ok(out) = std::process::Command::new("pdftotext")
            .args([pdf_path.to_str().unwrap(), "-"])
            .output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            let pages: Vec<&str> = text.split('\u{0c}').collect();
            assert!(pages.len() >= 2, "expected >= 2 PDF pages, got:\n{text}");
            let regular_page = pages[1];
            assert!(
                regular_page.contains("Regular Slide") && regular_page.contains("Content"),
                "missing slide content on page 2:\n{regular_page}"
            );
            assert!(
                regular_page.contains("Master")
                    && regular_page.contains("Chrome")
                    && regular_page.contains("Banner"),
                "missing master overlay on regular slide page 2:\n{regular_page}"
            );
            let compact: String = regular_page.chars().filter(|c| !c.is_whitespace()).collect();
            assert!(
                compact.contains("2/2"),
                "missing slide number on regular slide page 2:\n{regular_page}"
            );
        }
    }

    #[test]
    fn des170_selected_adaptation_preserves_wrapper_css_in_chromium() {
        let Some(browser) = find_headless_browser() else {
            return;
        };
        let mut project = desegnos_core::Project::new(
            "DES-170 Wrapper".into(),
            desegnos_core::Viewport {
                width: 1280,
                height: 800,
            },
            desegnos_core::Appearance::Light,
        )
        .unwrap();
        let home_id = project.home_page_id;
        let home_size_id = project.pages[0].base_size_id();
        project.styles.colours.push(desegnos_core::ColourStyle {
            id: uuid::Uuid::new_v4(),
            name: "Brand".into(),
            value: "#2563eb".into(),
        });
        let mut btn = desegnos_core::empty_element(
            desegnos_core::ElementKind::Button,
            desegnos_core::Rect {
                x: 40.0,
                y: 40.0,
                width: 200.0,
                height: 48.0,
            },
        );
        btn.text = "Brand CTA".into();
        let btn_id = btn.id;
        project.pages[0].sizes[0].elements = vec![btn].into();
        project.pages[0].sizes[0].code = Some(
            desegnos_core::PageCode {
                html: format!(
                    "<!doctype html><html><head><meta charset=\"utf-8\"><link rel=\"stylesheet\" href=\"index.css\"></head><body><div class=\"desegnos-viewport\"><div class=\"desegnos-page\"><section class=\"hero-wrap\"><button data-d=\"{btn_id}\">Brand CTA</button></section></div></div><footer class=\"custom-footer\">Unrelated Footer</footer></body></html>"
                ),
                css: ".hero-wrap button { color: var(--token-brand); }".into(),
                js: String::new(),
            }
            .into(),
        );

        let slide_id = uuid::Uuid::new_v4();
        let slide_page = desegnos_core::Page {
            id: slide_id,
            name: "CTA Slide".into(),
            path: "/cta-slide".into(),
            included: true,
            output: desegnos_core::OutputType::Slide,
            background: "#ffffff".into(),
            appearance: None,
            sizes: vec![desegnos_core::PageSize {
                id: uuid::Uuid::new_v4(),
                label: "Slide 16:9".into(),
                width: 1920,
                height: 1080,
                x: 1500.0,
                y: 0.0,
                kind: desegnos_core::BoundaryKind::Screen,
                elements: Default::default(),
                code: None,
            }]
            .into(),
        };
        let adapted = project
            .apply(
                project.revision,
                desegnos_core::Command::AdaptBoundaryToOutput {
                    source_page_id: home_id,
                    source_size_id: home_size_id,
                    page: slide_page,
                    selected_element_ids: vec![btn_id],
                },
            )
            .unwrap();
        let doc = desegnos_core::CanvasDocument::for_page(&adapted, slide_id).unwrap();
        assert!(!doc.html.contains("Unrelated Footer"));
        assert!(doc.html.contains("hero-wrap"));

        let dir = CaptureDir::new().unwrap();
        let probe_html = doc.html.replace(
            "</body>",
            "<script>const b=document.querySelector('button');b.dataset.computed=getComputedStyle(b).color;</script></body>",
        );
        std::fs::write(dir.path().join("cta-slide.html"), probe_html).unwrap();
        std::fs::write(dir.path().join("cta-slide.css"), &doc.css).unwrap();
        let url = format!("file://{}", dir.path().join("cta-slide.html").display());
        let out = std::process::Command::new(&browser)
            .args(["--headless=new", "--no-sandbox", "--disable-gpu", "--dump-dom", &url])
            .output()
            .unwrap();
        let dom = String::from_utf8_lossy(&out.stdout);
        assert!(
            dom.contains("data-computed=\"rgb(37, 99, 235)\""),
            "wrapper CSS lost on adapted button:\n{dom}"
        );
    }

    #[test]
    fn des171_linked_instance_preserves_authored_id_and_click_handler_in_chromium() {
        let Some(browser) = find_headless_browser() else {
            return;
        };
        let mut project = desegnos_core::Project::new(
            "DES-171 Click".into(),
            desegnos_core::Viewport {
                width: 1280,
                height: 800,
            },
            desegnos_core::Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let def_id = uuid::Uuid::new_v4();
        let mut card = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box,
            desegnos_core::Rect {
                x: 0.0,
                y: 0.0,
                width: 320.0,
                height: 180.0,
            },
        );
        let mut secondary = desegnos_core::empty_element(
            desegnos_core::ElementKind::Button,
            desegnos_core::Rect {
                x: 20.0,
                y: 12.0,
                width: 160.0,
                height: 36.0,
            },
        );
        secondary.name = Some("Secondary".into());
        secondary.text = "Learn More".into();
        let mut btn = desegnos_core::empty_element(
            desegnos_core::ElementKind::Button,
            desegnos_core::Rect {
                x: 20.0,
                y: 56.0,
                width: 160.0,
                height: 44.0,
            },
        );
        btn.name = Some("CTA".into());
        btn.text = "Buy".into();
        let btn_slot_id = btn.id;
        card.children = vec![secondary, btn];
        project.linked.insert(
            def_id,
            desegnos_core::LinkedDefinition {
                id: def_id,
                name: "Card".into(),
                master: card,
            },
        );
        let mut instance = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box,
            desegnos_core::Rect {
                x: 40.0,
                y: 40.0,
                width: 320.0,
                height: 180.0,
            },
        );
        instance.link = Some(def_id);
        let instance_id = instance.id;
        let nested_btn_id = desegnos_core::nested_element_id(instance_id, &[1]);
        project.pages[0].sizes[0].elements = vec![instance].into();

        let mut code = desegnos_core::generate_layout_code(&project, page_id, size_id).unwrap();
        code.html = code.html.replace(
            &format!("data-desegnos-id=\"{nested_btn_id}\""),
            &format!(
                "id=\"cta-trigger\" data-action=\"buy\" data-desegnos-id=\"{nested_btn_id}\""
            ),
        );
        code.js = "document.getElementById('cta-trigger')?.addEventListener('click', (e) => { e.preventDefault(); document.body.dataset.clickedText = e.currentTarget.textContent.trim(); document.body.dataset.clickedTag = e.currentTarget.tagName; });".into();
        project = project
            .apply(
                project.revision,
                desegnos_core::Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code,
                },
            )
            .unwrap();

        // Reorder master children ([Title, CTA] -> [CTA, Title]), update master fill and slot text.
        let master = &mut project.linked.get_mut(&def_id).unwrap().master;
        master.style.fill = Some("#123456".into());
        master.children.reverse();
        let mut overrides = desegnos_core::ComponentOverrides::default();
        overrides.children.insert(
            btn_slot_id,
            desegnos_core::SlotOverride {
                text: Some("Buy Pro".into()),
                link: Some("https://example.com/pro".into()),
                ..Default::default()
            },
        );
        project = project
            .apply(
                project.revision,
                desegnos_core::Command::SetComponentOverrides {
                    page_id,
                    size_id,
                    element_id: instance_id,
                    overrides,
                    picture_data_uri: None,
                    slot_id: None,
                },
            )
            .unwrap();

        let doc = desegnos_core::CanvasDocument::for_page(&project, page_id).unwrap();
        assert!(doc.html.contains("id=\"cta-trigger\""), "lost authored id:\n{}", doc.html);
        assert!(doc.html.contains("data-action=\"buy\""), "lost authored attr:\n{}", doc.html);
        assert!(doc.html.contains("Buy Pro"));

        let dir = CaptureDir::new().unwrap();
        let probe_html = doc.html.replace(
            "</body>",
            &format!(
                "<script>window.addEventListener('DOMContentLoaded',()=>{{document.getElementById('cta-trigger')?.click();const c=document.querySelector('[data-d=\"{instance_id}\"]');if(c)document.body.dataset.cardBg=getComputedStyle(c).backgroundColor;}});</script></body>"
            ),
        );
        std::fs::write(dir.path().join("index.html"), probe_html).unwrap();
        std::fs::write(dir.path().join("index.css"), &doc.css).unwrap();
        for (path, bytes) in &doc.assets {
            let full = dir.path().join(path);
            if let Some(parent) = full.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(full, bytes.as_slice()).unwrap();
        }
        let url = format!("file://{}", dir.path().join("index.html").display());
        let out = std::process::Command::new(&browser)
            .args(["--headless=new", "--no-sandbox", "--disable-gpu", "--dump-dom", &url])
            .output()
            .unwrap();
        let dom = String::from_utf8_lossy(&out.stdout);
        assert!(
            dom.contains("data-clicked-tag=\"A\"") && dom.contains("data-clicked-text=\"Buy Pro\""),
            "click handler did not stay on Buy Pro anchor after button swap + URL addition:\n{dom}"
        );
        assert!(
            dom.contains("data-card-bg=\"rgb(18, 52, 86)\""),
            "master fill did not update in Chromium:\n{dom}"
        );
    }

    #[test]
    fn des171_materialize_model_slots_and_markerless_swap_preserve_handler_in_chromium() {
        let Some(browser) = find_headless_browser() else {
            return;
        };
        // Case 1: materialize_model_slots (Code -> Format on an existing authored layout)
        // must stamp `data-slot` on nested children of a linked model placeholder.
        let mut project = desegnos_core::Project::new(
            "DES-171 Materialize + Markerless".into(),
            desegnos_core::Viewport {
                width: 1280,
                height: 800,
            },
            desegnos_core::Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let def_id = uuid::Uuid::new_v4();
        let mut card = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box,
            desegnos_core::Rect {
                x: 0.0,
                y: 0.0,
                width: 320.0,
                height: 180.0,
            },
        );
        let mut btn_a = desegnos_core::empty_element(
            desegnos_core::ElementKind::Button,
            desegnos_core::Rect {
                x: 20.0,
                y: 12.0,
                width: 140.0,
                height: 36.0,
            },
        );
        btn_a.text = "Action".into();
        let btn_a_slot_id = btn_a.id;
        let mut btn_b = desegnos_core::empty_element(
            desegnos_core::ElementKind::Button,
            desegnos_core::Rect {
                x: 20.0,
                y: 60.0,
                width: 140.0,
                height: 36.0,
            },
        );
        btn_b.text = "Action".into();
        let btn_b_slot_id = btn_b.id;
        card.children = vec![btn_a, btn_b];
        project.linked.insert(
            def_id,
            desegnos_core::LinkedDefinition {
                id: def_id,
                name: "Card".into(),
                master: card,
            },
        );
        let mut instance = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box,
            desegnos_core::Rect {
                x: 40.0,
                y: 40.0,
                width: 320.0,
                height: 180.0,
            },
        );
        instance.link = Some(def_id);
        let instance_id = instance.id;
        let nested_b_id = desegnos_core::nested_element_id(instance_id, &[1]);
        project.pages[0].sizes[0].elements = vec![instance].into();

        let slot_code = desegnos_core::PageCode {
            html: format!(
                "<!doctype html><html><head><meta charset=\"utf-8\"></head><body><main class=\"desegnos-page\"><template data-desegnos-model=\"\" data-d=\"{instance_id}\"></template></main></body></html>"
            ),
            css: String::new(),
            js: String::new(),
        };
        let (materialized, count) =
            desegnos_core::materialize_model_slots(&project, page_id, size_id, &slot_code);
        assert_eq!(count, 1);
        assert!(
            materialized.html.contains(&format!("data-slot=\"{btn_a_slot_id}\""))
                && materialized.html.contains(&format!("data-slot=\"{btn_b_slot_id}\"")),
            "materialize_model_slots did not stamp data-slot:\n{}",
            materialized.html
        );

        // Case 2: Already-saved MARKERLESS HTML (no data-slot), identical labels ("Action"),
        // second button gets id="custom-cta" + click listener + #pricing URL, then swap both buttons.
        let mut markerless_html = materialized
            .html
            .replace(&format!(" data-slot=\"{btn_a_slot_id}\""), "")
            .replace(&format!(" data-slot=\"{btn_b_slot_id}\""), "");
        assert!(!markerless_html.contains("data-slot="));
        markerless_html = markerless_html.replace(
            &format!("data-desegnos-id=\"{nested_b_id}\""),
            &format!("id=\"custom-cta\" data-desegnos-id=\"{nested_b_id}\""),
        );
        project = project
            .apply(
                project.revision,
                desegnos_core::Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: desegnos_core::PageCode {
                        html: markerless_html,
                        css: materialized.css,
                        js: "document.getElementById('custom-cta')?.addEventListener('click', (e) => { e.preventDefault(); document.body.dataset.hitHref = e.currentTarget.getAttribute('href') || ''; document.body.dataset.hitTag = e.currentTarget.tagName; });".into(),
                    },
                },
            )
            .unwrap();

        // Add #pricing URL to the second button via SetComponentOverrides (pre-edit stamping binds data-slot!).
        let mut overrides = desegnos_core::ComponentOverrides::default();
        overrides.children.insert(
            btn_b_slot_id,
            desegnos_core::SlotOverride {
                link: Some("#pricing".into()),
                ..Default::default()
            },
        );
        project = project
            .apply(
                project.revision,
                desegnos_core::Command::SetComponentOverrides {
                    page_id,
                    size_id,
                    element_id: instance_id,
                    overrides,
                    picture_data_uri: None,
                    slot_id: None,
                },
            )
            .unwrap();

        // Swap the two buttons on the master.
        project.linked.get_mut(&def_id).unwrap().master.children.reverse();

        let doc = desegnos_core::CanvasDocument::for_page(&project, page_id).unwrap();
        let dir = CaptureDir::new().unwrap();
        let probe_html = doc.html.replace(
            "</body>",
            "<script>window.addEventListener('DOMContentLoaded',()=>{document.getElementById('custom-cta')?.click();});</script></body>",
        );
        std::fs::write(dir.path().join("index.html"), probe_html).unwrap();
        std::fs::write(dir.path().join("index.css"), &doc.css).unwrap();
        for (path, bytes) in &doc.assets {
            let full = dir.path().join(path);
            if let Some(parent) = full.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(full, bytes.as_slice()).unwrap();
        }
        let url = format!("file://{}", dir.path().join("index.html").display());
        let out = std::process::Command::new(&browser)
            .args(["--headless=new", "--no-sandbox", "--disable-gpu", "--dump-dom", &url])
            .output()
            .unwrap();
        let dom = String::from_utf8_lossy(&out.stdout);
        assert!(
            dom.contains("data-hit-tag=\"A\"") && dom.contains("data-hit-href=\"#pricing\""),
            "markerless button swap moved #custom-cta to wrong button:\n{dom}"
        );
    }

    #[test]
    fn des172_code_backed_social_export_produces_png_and_svg_with_css_badge_in_chromium() {
        if find_headless_browser().is_none() {
            return;
        }
        let mut project = desegnos_core::Project::new(
            "DES-172 Social SVG".into(),
            desegnos_core::Viewport {
                width: 640,
                height: 640,
            },
            desegnos_core::Appearance::Light,
        )
        .unwrap();
        // Page 0: code-only Social page with a red CSS-authored badge.
        let code_only_id = project.home_page_id;
        project.pages[0].name = "Code Social".into();
        project.pages[0].output = desegnos_core::OutputType::Image;
        project.pages[0].sizes[0].code = Some(
            desegnos_core::PageCode {
                html: "<!doctype html><html><head><meta charset=\"utf-8\"><link rel=\"stylesheet\" href=\"index.css\"></head><body><div class=\"badge\">LIVE</div></body></html>".into(),
                css: "html,body{margin:0;width:640px;height:640px;background:#ffffff;}.badge{position:absolute;left:20px;top:20px;width:200px;height:80px;background:#ef4444;color:#fff;}".into(),
                js: String::new(),
            }
            .into(),
        );

        // Page 1: mixed model layer + CSS-authored badge Social page.
        let mixed_id = uuid::Uuid::new_v4();
        let mut box_el = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box,
            desegnos_core::Rect {
                x: 20.0,
                y: 140.0,
                width: 200.0,
                height: 100.0,
            },
        );
        box_el.style.fill = Some("#2563eb".into());
        project.pages.push(desegnos_core::Page {
            id: mixed_id,
            name: "Mixed Social".into(),
            path: "/mixed-social".into(),
            included: true,
            output: desegnos_core::OutputType::Image,
            background: "#ffffff".into(),
            appearance: None,
            sizes: vec![desegnos_core::PageSize {
                id: uuid::Uuid::new_v4(),
                label: "Social".into(),
                width: 640,
                height: 640,
                x: 800.0,
                y: 0.0,
                kind: desegnos_core::BoundaryKind::Screen,
                elements: vec![box_el].into(),
                code: Some(
                    desegnos_core::PageCode {
                        html: "<!doctype html><html><head><meta charset=\"utf-8\"><link rel=\"stylesheet\" href=\"mixed-social.css\"></head><body><div class=\"badge\">LIVE</div></body></html>".into(),
                        css: "html,body{margin:0;width:640px;height:640px;background:#ffffff;}.badge{position:absolute;left:20px;top:20px;width:200px;height:80px;background:#ef4444;color:#fff;}".into(),
                        js: String::new(),
                    }
                    .into(),
                ),
            }]
            .into(),
        });

        let plan = desegnos_core::plan_export(&project, &[code_only_id, mixed_id], uuid::Uuid::new_v4())
            .unwrap();
        let (rendered, warnings) = render_static(&project, &plan, false, true);
        assert!(warnings.is_empty(), "warnings: {warnings:?}");
        let bundle =
            desegnos_core::direct_export_bundle_with_rendered(&project, &plan, rendered).unwrap();

        for page_plan in &plan.pages {
            let png = bundle.files.get(&page_plan.file).expect("social PNG");
            let w1 = u32::from_be_bytes(png[16..20].try_into().unwrap());
            let h1 = u32::from_be_bytes(png[20..24].try_into().unwrap());
            assert_eq!((w1, h1), (640, 640));

            let stem = page_plan.file.strip_suffix(".png").unwrap();
            let png2 = bundle
                .files
                .get(&format!("{stem}@2x.png"))
                .expect("2x social PNG");
            let w2 = u32::from_be_bytes(png2[16..20].try_into().unwrap());
            let h2 = u32::from_be_bytes(png2[20..24].try_into().unwrap());
            assert_eq!((w2, h2), (1280, 1280));

            let png3 = bundle
                .files
                .get(&format!("{stem}@3x.png"))
                .expect("3x social PNG");
            let w3 = u32::from_be_bytes(png3[16..20].try_into().unwrap());
            let h3 = u32::from_be_bytes(png3[20..24].try_into().unwrap());
            assert_eq!((w3, h3), (1920, 1920));

            let svg_name = page_plan.companion_file.as_ref().expect("social SVG plan");
            let svg_bytes = bundle.files.get(svg_name).expect("social SVG emitted");
            let svg = std::str::from_utf8(svg_bytes).unwrap();
            assert!(svg.contains("<svg "));
            assert!(svg.contains("width=\"640\" height=\"640\""));
            assert!(svg.contains("data:image/png;base64,"));
            use base64::Engine as _;
            let expected_b64 = base64::engine::general_purpose::STANDARD.encode(png);
            assert!(svg.contains(&expected_b64));
        }
    }
}
