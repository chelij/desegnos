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
        let trimmed = explicit.trim();
        if trimmed.is_empty() || trimmed == "none" {
            return None;
        }
        let path = PathBuf::from(trimmed);
        return path.is_file().then_some(path);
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
            "--default-background-color=00000000",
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
    let raw = std::fs::read(&out_pdf).map_err(|e| format!("Could not read captured PDF: {e}"))?;
    Ok(deduplicate_pdf_image_xobjects(
        raw,
        &[(input.width.max(1), input.height.max(1))],
    ))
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
        let w_pt = f64::from(w) * 0.75;
        let h_pt = f64::from(h) * 0.75;
        page_rules.push_str(&format!("@page s{i} {{ size: {w_pt}pt {h_pt}pt; margin: 0; }}\n"));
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
    let raw = std::fs::read(&out_pdf).map_err(|e| format!("Could not read captured PDF: {e}"))?;
    let expected_sizes: Vec<(u32, u32)> = slides
        .iter()
        .map(|(_, w, h)| ((*w).max(1), (*h).max(1)))
        .collect();
    Ok(deduplicate_pdf_image_xobjects(raw, &expected_sizes))
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn rfind_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

fn rewrite_pdf_refs(bytes: &[u8], aliases: &BTreeMap<usize, usize>) -> Vec<u8> {
    if aliases.is_empty() {
        return bytes.to_vec();
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if bytes.get(i..i + 4) == Some(b" 0 R")
                && !bytes.get(i + 4).is_some_and(u8::is_ascii_alphanumeric)
                && let Ok(num) = std::str::from_utf8(&bytes[start..i])
                    .unwrap_or_default()
                    .parse::<usize>()
                && let Some(&canon) = aliases.get(&num)
            {
                out.extend_from_slice(canon.to_string().as_bytes());
                out.extend_from_slice(b" 0 R");
                i += 4;
                continue;
            }
            out.extend_from_slice(&bytes[start..i]);
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

fn split_pdf_obj_stream(obj: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let stream_pos = find_bytes(obj, b"stream")?;
    let mut body_start = stream_pos + b"stream".len();
    if obj.get(body_start) == Some(&b'\r') && obj.get(body_start + 1) == Some(&b'\n') {
        body_start += 2;
    } else if obj.get(body_start) == Some(&b'\n') {
        body_start += 1;
    } else {
        return None;
    }
    let endstream_rel = rfind_bytes(&obj[body_start..], b"endstream")?;
    let body_end = body_start + endstream_rel;
    Some((&obj[..stream_pos], &obj[body_start..body_end], &obj[body_end..]))
}

fn format_pdf_pt(px: u32) -> String {
    let pt = f64::from(px) * 0.75;
    if (pt - pt.round()).abs() < 1e-6 {
        format!("{}", pt.round() as i64)
    } else {
        format!("{pt:.2}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

fn rewrite_pdf_page_box(obj: &[u8], w_px: u32, h_px: u32) -> Vec<u8> {
    let replacement = format!(
        "/MediaBox [0 0 {} {}]",
        format_pdf_pt(w_px),
        format_pdf_pt(h_px)
    );
    let Some(mb_pos) = find_bytes(obj, b"/MediaBox") else {
        return obj.to_vec();
    };
    let Some(open_rel) = find_bytes(&obj[mb_pos..], b"[") else {
        return obj.to_vec();
    };
    let Some(close_rel) = find_bytes(&obj[mb_pos + open_rel..], b"]") else {
        return obj.to_vec();
    };
    let end = mb_pos + open_rel + close_rel + 1;
    let mut out = Vec::with_capacity(obj.len() + 16);
    out.extend_from_slice(&obj[..mb_pos]);
    out.extend_from_slice(replacement.as_bytes());
    out.extend_from_slice(&obj[end..]);
    out
}

fn is_pdf_page_object(obj: &[u8]) -> bool {
    if split_pdf_obj_stream(obj).is_some() {
        return false;
    }
    let has_page = find_bytes(obj, b"/Type /Page").is_some()
        || find_bytes(obj, b"/Type/Page").is_some();
    let is_pages = find_bytes(obj, b"/Type /Pages").is_some()
        || find_bytes(obj, b"/Type/Pages").is_some();
    has_page && !is_pages && find_bytes(obj, b"/MediaBox").is_some()
}

/// Deduplicates identical `/Subtype /Image` XObjects in a classic-xref PDF
/// (such as multi-slide Chromium `--print-to-pdf` output) and normalizes
/// `/MediaBox` to exact `px * 0.75` point dimensions.
pub(crate) fn deduplicate_pdf_image_xobjects(
    pdf: Vec<u8>,
    expected_sizes: &[(u32, u32)],
) -> Vec<u8> {
    let Some(xref_pos) = rfind_bytes(&pdf, b"\nxref\n")
        .map(|p| p + 1)
        .or_else(|| rfind_bytes(&pdf, b"\rxref\r").map(|p| p + 1))
        .or_else(|| rfind_bytes(&pdf, b"\r\nxref\r\n").map(|p| p + 2))
    else {
        return pdf;
    };
    let Some(trailer_rel) = find_bytes(&pdf[xref_pos..], b"trailer") else {
        return pdf;
    };
    let trailer_pos = xref_pos + trailer_rel;
    let Some(startxref_rel) = find_bytes(&pdf[trailer_pos..], b"startxref") else {
        return pdf;
    };
    let trailer_bytes = &pdf[trailer_pos..trailer_pos + startxref_rel];

    // Parse classic xref table entries.
    let xref_text = match std::str::from_utf8(&pdf[xref_pos..trailer_pos]) {
        Ok(t) => t,
        Err(_) => return pdf,
    };
    let mut offsets: BTreeMap<usize, usize> = BTreeMap::new();
    let mut lines = xref_text.lines();
    if lines.next().map(str::trim) != Some("xref") {
        return pdf;
    }
    let mut max_obj = 0usize;
    while let Some(header_line) = lines.next() {
        let header = header_line.trim();
        if header.is_empty() {
            continue;
        }
        let mut parts = header.split_whitespace();
        let (Some(first_s), Some(count_s)) = (parts.next(), parts.next()) else {
            return pdf;
        };
        let (Ok(first), Ok(count)) = (first_s.parse::<usize>(), count_s.parse::<usize>()) else {
            return pdf;
        };
        for idx in 0..count {
            let Some(entry_line) = lines.next() else {
                return pdf;
            };
            let entry = entry_line.trim();
            let mut ep = entry.split_whitespace();
            let (Some(off_s), Some(_gen_s), Some(flag)) = (ep.next(), ep.next(), ep.next()) else {
                return pdf;
            };
            let obj_num = first + idx;
            max_obj = max_obj.max(obj_num);
            if flag == "n" && obj_num > 0 {
                let Ok(off) = off_s.parse::<usize>() else {
                    return pdf;
                };
                if off < xref_pos {
                    offsets.insert(obj_num, off);
                }
            }
        }
    }
    if offsets.is_empty() {
        return pdf;
    }

    // Extract each indirect object slice in offset order.
    let mut by_offset: Vec<(usize, usize)> = offsets.iter().map(|(&n, &o)| (o, n)).collect();
    by_offset.sort_unstable();
    let header_end = by_offset[0].0;
    let mut objects: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    for idx in 0..by_offset.len() {
        let (start, obj_num) = by_offset[idx];
        let end = by_offset.get(idx + 1).map_or(xref_pos, |&(next_off, _)| next_off);
        if start >= end || end > xref_pos {
            return pdf;
        }
        objects.insert(obj_num, pdf[start..end].to_vec());
    }

    // Two passes: first pass deduplicates leaf images (e.g. /SMask), second pass
    // deduplicates parent images whose /SMask refs now point to the same canonical object.
    let mut aliases: BTreeMap<usize, usize> = BTreeMap::new();
    for _ in 0..2 {
        let mut seen: std::collections::HashMap<(Vec<u8>, Vec<u8>), usize> =
            std::collections::HashMap::new();
        let mut pass_aliases: BTreeMap<usize, usize> = BTreeMap::new();
        for (&obj_num, obj_bytes) in &objects {
            if aliases.contains_key(&obj_num) {
                continue;
            }
            let Some((dict_part, stream_part, _)) = split_pdf_obj_stream(obj_bytes) else {
                continue;
            };
            if find_bytes(dict_part, b"/Subtype /Image").is_none()
                && find_bytes(dict_part, b"/Subtype/Image").is_none()
            {
                continue;
            }
            let Some(dict_start) = find_bytes(dict_part, b"<<") else {
                continue;
            };
            let normalized_dict = rewrite_pdf_refs(&dict_part[dict_start..], &aliases);
            let key = (normalized_dict, stream_part.to_vec());
            if let Some(&canon) = seen.get(&key) {
                pass_aliases.insert(obj_num, canon);
            } else {
                seen.insert(key, obj_num);
            }
        }
        if pass_aliases.is_empty() {
            break;
        }
        aliases.extend(pass_aliases);
    }

    let page_objs: Vec<usize> = objects
        .iter()
        .filter_map(|(&num, bytes)| is_pdf_page_object(bytes).then_some(num))
        .collect();
    let normalize_boxes = !expected_sizes.is_empty() && page_objs.len() == expected_sizes.len();
    let mut page_box_map: BTreeMap<usize, (u32, u32)> = BTreeMap::new();
    if normalize_boxes {
        for (&num, &dims) in page_objs.iter().zip(expected_sizes.iter()) {
            page_box_map.insert(num, dims);
        }
    }

    if aliases.is_empty() && page_box_map.is_empty() {
        return pdf;
    }

    // Rebuild PDF with deduplicated references, exact MediaBoxes, and fresh xref table.
    let mut out = Vec::with_capacity(pdf.len());
    out.extend_from_slice(&pdf[..header_end]);
    let mut new_offsets: BTreeMap<usize, usize> = BTreeMap::new();
    for (&obj_num, obj_bytes) in &objects {
        if aliases.contains_key(&obj_num) {
            continue;
        }
        new_offsets.insert(obj_num, out.len());
        if let Some((dict_part, stream_part, tail_part)) = split_pdf_obj_stream(obj_bytes) {
            let rewritten_dict = rewrite_pdf_refs(dict_part, &aliases);
            out.extend_from_slice(&rewritten_dict);
            // Preserve the exact delimiter after `stream` (`\r\n` or `\n`).
            let stream_kw = find_bytes(obj_bytes, b"stream").unwrap();
            let body_start = obj_bytes.len() - tail_part.len() - stream_part.len();
            out.extend_from_slice(&obj_bytes[stream_kw..body_start]);
            out.extend_from_slice(stream_part);
            out.extend_from_slice(tail_part);
        } else {
            let mut rewritten = rewrite_pdf_refs(obj_bytes, &aliases);
            if let Some(&(w_px, h_px)) = page_box_map.get(&obj_num) {
                rewritten = rewrite_pdf_page_box(&rewritten, w_px, h_px);
            }
            out.extend_from_slice(&rewritten);
        }
    }
    let new_xref_pos = out.len();
    let size = max_obj + 1;
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for obj_num in 1..=max_obj {
        if let Some(&off) = new_offsets.get(&obj_num) {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        } else {
            out.extend_from_slice(b"0000000000 65535 f \n");
        }
    }
    let rewritten_trailer = rewrite_pdf_refs(trailer_bytes, &aliases);
    out.extend_from_slice(&rewritten_trailer);
    out.extend_from_slice(format!("startxref\n{new_xref_pos}\n%%EOF\n").as_bytes());
    out
}

pub(crate) const DOM_PAINT_WALKER_CORE_JS: &str = r#"
(async () => {
  try {
    if (document.fonts && document.fonts.ready) {
      await document.fonts.ready;
    }
  } catch {}
  await new Promise(resolve => setTimeout(resolve, 0));
  const isWrapper = el => el === document.documentElement || el === document.body
    || el.classList.contains('desegnos-viewport') || el.classList.contains('desegnos-page');
  const skipTag = t => t === 'SCRIPT' || t === 'STYLE' || t === 'TEMPLATE' || t === 'LINK' || t === 'META';
  const isFlexOrGridChild = el => {
    const p = el.parentElement;
    if (!p) return false;
    const pd = getComputedStyle(p).display;
    return pd === 'flex' || pd === 'inline-flex' || pd === 'grid' || pd === 'inline-grid';
  };
  const createsContext = (el, cs) => {
    if (cs.zIndex !== 'auto' && (cs.position !== 'static' || (el && isFlexOrGridChild(el)))) return true;
    if (parseFloat(cs.opacity) < 1) return true;
    if (cs.transform !== 'none' || (cs.translate && cs.translate !== 'none')
      || cs.clipPath !== 'none' || cs.filter !== 'none' || cs.isolation === 'isolate') return true;
    return false;
  };
  const clipsOverflow = cs =>
    cs.overflowX === 'hidden' || cs.overflowX === 'clip'
    || cs.overflowY === 'hidden' || cs.overflowY === 'clip';
  const zNum = cs => {
    const n = parseInt(cs.zIndex, 10);
    return Number.isFinite(n) ? n : 0;
  };
  const parseRadius = (raw, w, h) => {
    if (!raw) return 0;
    const tok = raw.trim().split(/\s+/)[0];
    if (tok.endsWith('%')) return (parseFloat(tok) / 100) * Math.min(w, h);
    return parseFloat(tok) || 0;
  };
  const parseRadii = (cs, w, h) => [
    parseRadius(cs.borderTopLeftRadius, w, h),
    parseRadius(cs.borderTopRightRadius, w, h),
    parseRadius(cs.borderBottomRightRadius, w, h),
    parseRadius(cs.borderBottomLeftRadius, w, h),
  ];
  const splitTopCommas = s => {
    const parts = [];
    let depth = 0, start = 0;
    for (let i = 0; i < s.length; i++) {
      const ch = s[i];
      if (ch === '(') depth++;
      else if (ch === ')') depth = Math.max(0, depth - 1);
      else if (ch === ',' && depth === 0) {
        parts.push(s.slice(start, i).trim());
        start = i + 1;
      }
    }
    const tail = s.slice(start).trim();
    if (tail) parts.push(tail);
    return parts;
  };
  const parseBoxShadows = raw => {
    if (!raw || raw === 'none') return [];
    const shadows = [];
    for (const part of splitTopCommas(raw)) {
      const inset = /\binset\b/i.test(part);
      const cleaned = part.replace(/\binset\b/gi, '').trim();
      const colorMatch = cleaned.match(/rgba?\([^)]+\)|#[0-9a-fA-F]{3,8}\b/);
      if (!colorMatch) continue;
      const color = colorMatch[0];
      const rest = cleaned.replace(color, '').trim();
      const nums = rest.match(/-?\d*\.?\d+(?=px)?/g)?.map(parseFloat) || [];
      if (nums.length < 2) continue;
      shadows.push({
        color,
        offsetX: nums[0] || 0,
        offsetY: nums[1] || 0,
        blur: nums[2] || 0,
        spread: nums[3] || 0,
        inset,
      });
    }
    return shadows;
  };
  const overflowRect = (el, cs) => {
    const r = el.getBoundingClientRect();
    return { x: r.left, y: r.top, width: r.width, height: r.height, radii: parseRadii(cs, r.width, r.height) };
  };
  const filterClips = (el, cs, clipEntries) => {
    if (!clipEntries.length) return [];
    if (cs.position === 'fixed') return [];
    if (cs.position === 'absolute') {
      const op = el.offsetParent;
      return clipEntries
        .filter(e => op && (e.owner === op || e.owner.contains(op)))
        .map(e => e.rect);
    }
    return clipEntries.map(e => e.rect);
  };
  const serializeInlineSvg = (svgEl, r) => {
    const clone = svgEl.cloneNode(true);
    const svgAttrs = ['fill', 'fillOpacity', 'fillRule', 'stroke', 'strokeWidth', 'strokeOpacity', 'strokeLinecap', 'strokeLinejoin', 'opacity'];
    const attrNames = ['fill', 'fill-opacity', 'fill-rule', 'stroke', 'stroke-width', 'stroke-opacity', 'stroke-linecap', 'stroke-linejoin', 'opacity'];
    const skipSvg = new Set(['defs', 'clippath', 'lineargradient', 'radialgradient', 'stop', 'filter', 'mask', 'style']);
    const origAll = svgEl.querySelectorAll('*');
    const cloneAll = clone.querySelectorAll('*');
    for (let i = 0; i < origAll.length && i < cloneAll.length; i++) {
      const o = origAll[i], c = cloneAll[i];
      if (skipSvg.has(o.tagName.toLowerCase())) continue;
      const ocs = getComputedStyle(o);
      for (let j = 0; j < svgAttrs.length; j++) {
        const val = ocs[svgAttrs[j]];
        if (val && val !== 'normal' && val !== 'auto' && !c.hasAttribute(attrNames[j])) {
          c.setAttribute(attrNames[j], val);
        }
      }
    }
    clone.setAttribute('x', String(r.left));
    clone.setAttribute('y', String(r.top));
    clone.setAttribute('width', String(r.width));
    clone.setAttribute('height', String(r.height));
    if (!clone.hasAttribute('viewBox')) {
      const vbW = parseFloat(svgEl.getAttribute('width')) || r.width;
      const vbH = parseFloat(svgEl.getAttribute('height')) || r.height;
      clone.setAttribute('viewBox', `0 0 ${vbW} ${vbH}`);
    }
    clone.removeAttribute('style');
    // The outer SVG's origin already includes its accepted translation.
    // Keep transforms on the paths/groups inside it.
    clone.removeAttribute('transform');
    return new XMLSerializer().serializeToString(clone);
  };
  let unsupported = null;
  const flagUnsupported = reason => {
    if (!unsupported) unsupported = reason;
  };
  const isSimpleGrayscale = f => /^grayscale\(\s*[\d.]+%?\s*\)$/i.test((f || '').trim());
  const parseBgUrl = raw => {
    const m = (raw || '').trim().match(/^url\(\s*(?:"([^"]+)"|'([^']+)'|([^)\s]+))\s*\)$/i);
    return m ? (m[1] || m[2] || m[3] || null) : null;
  };
  const naturalSizeCache = new Map();
  const probeNaturalSizes = async () => {
    const urls = new Set();
    for (const el of document.querySelectorAll('*')) {
      if (el.tagName === 'IMG') {
        const src = el.getAttribute('src') || '';
        if (src && el.naturalWidth > 0 && el.naturalHeight > 0) {
          naturalSizeCache.set(src, [el.naturalWidth, el.naturalHeight]);
        } else if (src) {
          urls.add(src);
        }
      }
      const cs = getComputedStyle(el);
      if (cs.backgroundImage && cs.backgroundImage !== 'none') {
        const u = parseBgUrl(cs.backgroundImage);
        if (u && !naturalSizeCache.has(u)) urls.add(u);
      }
    }
    await Promise.all(Array.from(urls).map(u => new Promise(resolve => {
      const im = new Image();
      const done = () => {
        if (im.naturalWidth > 0 && im.naturalHeight > 0) {
          naturalSizeCache.set(u, [im.naturalWidth, im.naturalHeight]);
        }
        resolve();
      };
      im.onload = done;
      im.onerror = () => resolve();
      im.src = u;
      if (im.complete) done();
    })));
  };
  await probeNaturalSizes();
  const isSupportedClipPath = raw => {
    const s = (raw || '').trim();
    if (!s || s === 'none') return true;
    return /^(circle|ellipse|polygon)\(/i.test(s);
  };
  const isEllipticalRadius = raw => {
    if (!raw) return false;
    const parts = raw.trim().split(/\s+/);
    return parts.length >= 2 && parts[0] !== parts[1];
  };
  const readDomRenderedRangeText = range => {
    try {
      const sel = typeof window.getSelection === 'function' ? window.getSelection() : null;
      if (!sel) return null;
      sel.removeAllRanges();
      sel.addRange(range);
      const rendered = sel.toString();
      sel.removeAllRanges();
      return typeof rendered === 'string' ? rendered : null;
    } catch {
      return null;
    }
  };
  const applyTextTransform = (str, tt, lang) => {
    const mode = (tt || 'none').trim().toLowerCase();
    if (!mode || mode === 'none') return str;
    if (mode === 'uppercase') return lang ? str.toLocaleUpperCase(lang) : str.toUpperCase();
    if (mode === 'lowercase') return lang ? str.toLocaleLowerCase(lang) : str.toLowerCase();
    if (mode === 'capitalize') {
      if (typeof Intl !== 'undefined' && typeof Intl.Segmenter === 'function') {
        try {
          const seg = new Intl.Segmenter(lang || undefined, { granularity: 'word' });
          let out = '';
          for (const part of seg.segment(str)) {
            if (part.isWordLike) {
              const chars = Array.from(part.segment);
              const first = chars[0];
              out += (lang ? first.toLocaleUpperCase(lang) : first.toUpperCase()) + chars.slice(1).join('');
            } else {
              out += part.segment;
            }
          }
          return out;
        } catch {}
      }
      return str.replace(/(^|\s)(\p{L})/gu, (_, pre, ch) =>
        pre + (lang ? ch.toLocaleUpperCase(lang) : ch.toUpperCase()));
    }
    flagUnsupported(`text-transform (${mode})`);
    return str;
  };
  const isSupportedCardinalPosition = raw => {
    const toks = (raw || '').trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (toks.length === 0) return true;
    const okX = t => t === '0%' || t === '0px' || t === '0' || t === '50%' || t === '100%' || t === 'left' || t === 'center' || t === 'right';
    const okY = t => t === '0%' || t === '0px' || t === '0' || t === '50%' || t === '100%' || t === 'top' || t === 'center' || t === 'bottom';
    if (toks.length === 1) return okX(toks[0]) || okY(toks[0]);
    if (toks.length === 2) return okX(toks[0]) && okY(toks[1]);
    return false;
  };
  const UNSUPPORTED_TAGS = new Set([
    'CANVAS', 'VIDEO', 'IFRAME', 'INPUT', 'TEXTAREA', 'SELECT',
    'PROGRESS', 'METER', 'OBJECT', 'EMBED', 'FOREIGNOBJECT'
  ]);
  // The walker flattens descendant geometry to viewport rectangles. Only
  // translations keep those rectangles (and their local paint metrics) valid.
  const unsupportedTransform = cs => {
    if (cs.perspective && cs.perspective !== 'none') return 'perspective';
    if (cs.zoom && !['normal', '1', '100%'].includes(cs.zoom)) return 'zoom';
    if ((cs.rotate && cs.rotate !== 'none') || (cs.scale && cs.scale !== 'none')) {
      return 'CSS rotation or scale';
    }
    if (!cs.transform || cs.transform === 'none') return null;
    if (!cs.transform.startsWith('matrix(')) return '3d-transform';
    const m = cs.transform.slice(7, -1).split(',').map(Number);
    return m.length === 6 && m.every(Number.isFinite)
      && m[0] === 1 && m[1] === 0 && m[2] === 0 && m[3] === 1
      ? null : 'CSS transform other than translation';
  };
  const checkCoverage = (el, cs, hasDirectText) => {
    if (unsupported) return;
    if (el && UNSUPPORTED_TAGS.has(el.tagName)) {
      flagUnsupported(`<${el.tagName.toLowerCase()}> element`);
      return;
    }
    const transformReason = unsupportedTransform(cs);
    if (transformReason) return flagUnsupported(transformReason);
    if (cs.backdropFilter && cs.backdropFilter !== 'none') return flagUnsupported('backdrop-filter');
    if (cs.mixBlendMode && cs.mixBlendMode !== 'normal') return flagUnsupported('mix-blend-mode');
    if ((cs.maskImage && cs.maskImage !== 'none') || (cs.webkitMaskImage && cs.webkitMaskImage !== 'none')) {
      return flagUnsupported('mask-image');
    }
    if (cs.backgroundBlendMode && cs.backgroundBlendMode !== 'normal') {
      return flagUnsupported('background-blend-mode');
    }
    if ((cs.backgroundClip && cs.backgroundClip === 'text') || (cs.webkitBackgroundClip && cs.webkitBackgroundClip === 'text')) {
      return flagUnsupported('background-clip: text');
    }
    const rawRadiusParts = [
      cs.borderTopLeftRadius,
      cs.borderTopRightRadius,
      cs.borderBottomRightRadius,
      cs.borderBottomLeftRadius,
    ];
    if (rawRadiusParts.some(isEllipticalRadius)) {
      return flagUnsupported('elliptical border-radius');
    }
    const bwBox = el ? el.getBoundingClientRect() : { width: parseFloat(cs.width) || 0, height: parseFloat(cs.height) || 0 };
    const boxW = bwBox.width || 0, boxH = bwBox.height || 0;
    // Percentage border-radius on a non-square box resolves rx against width and ry against height (elliptical)!
    const percentRadii = rawRadiusParts.some(r => (r || '').includes('%') && (parseFloat(r) || 0) > 0.01);
    if (Math.abs(boxW - boxH) > 0.01 && percentRadii) {
      return flagUnsupported('percentage border-radius on non-square box');
    }
    const rOuterRaw = parseRadii(cs, boxW, boxH);
    const hasNonZeroRadii = rOuterRaw.some(r => r > 0.01);
    if (hasNonZeroRadii && boxW > 0 && boxH > 0) {
      let f = 1.0;
      for (const [sum, side] of [
        [rOuterRaw[0] + rOuterRaw[1], boxW],
        [rOuterRaw[3] + rOuterRaw[2], boxW],
        [rOuterRaw[0] + rOuterRaw[3], boxH],
        [rOuterRaw[1] + rOuterRaw[2], boxH],
      ]) {
        if (sum > side && sum > 0) f = Math.min(f, side / sum);
      }
      const rOuter = rOuterRaw.map(r => r * f);
      const bt = parseFloat(cs.borderTopWidth) || 0, br = parseFloat(cs.borderRightWidth) || 0,
        bb = parseFloat(cs.borderBottomWidth) || 0, bl = parseFloat(cs.borderLeftWidth) || 0;
      const pt = parseFloat(cs.paddingTop) || 0, pr = parseFloat(cs.paddingRight) || 0,
        pb = parseFloat(cs.paddingBottom) || 0, pl = parseFloat(cs.paddingLeft) || 0;
      const asymBorder = Math.abs(bt - br) > 0.01 || Math.abs(br - bb) > 0.01 || Math.abs(bb - bl) > 0.01;
      const asymPad = Math.abs(pt - pr) > 0.01 || Math.abs(pr - pb) > 0.01 || Math.abs(pb - pl) > 0.01;
      if (asymBorder) {
        return flagUnsupported('asymmetric border-width with border-radius');
      }
      const bgClip = (cs.backgroundClip || 'border-box').trim();
      const isImg = !!(el && el.tagName === 'IMG');
      if (asymPad && (bgClip === 'content-box' || isImg)) {
        const maxR = Math.max(...rOuter);
        const minInset = bt + Math.min(pt, pr, pb, pl);
        if (maxR > minInset + 0.01) {
          return flagUnsupported('asymmetric padding with inner border-radius');
        }
      }
      const checkInnerFit = (insets, label) => {
        const [it, ir, ib, il] = insets;
        if (it <= 0.01 && ir <= 0.01 && ib <= 0.01 && il <= 0.01) return false;
        const iw = Math.max(0, boxW - il - ir);
        const ih = Math.max(0, boxH - it - ib);
        const sub = [
          Math.max(0, rOuter[0] - Math.max(it, il)),
          Math.max(0, rOuter[1] - Math.max(it, ir)),
          Math.max(0, rOuter[2] - Math.max(ib, ir)),
          Math.max(0, rOuter[3] - Math.max(ib, il)),
        ];
        if (!sub.some(r => r > 0.01)) return false;
        if (sub[0] + sub[1] > iw + 0.05 || sub[3] + sub[2] > iw + 0.05
          || sub[0] + sub[3] > ih + 0.05 || sub[1] + sub[2] > ih + 0.05) {
          flagUnsupported(`overlapping inner border-radius (${label})`);
          return true;
        }
        return false;
      };
      if (bgClip === 'padding-box' || bt > 0.01) {
        if (checkInnerFit([bt, br, bb, bl], 'padding-box')) return;
      }
      if (bgClip === 'content-box' || isImg) {
        if (checkInnerFit([bt + pt, br + pr, bb + pb, bl + pl], 'content-box')) return;
      }
      // Blink snaps inner radii on replaced content differently from the SVG
      // clip, especially after resolving percentages or shrinking outer radii.
      if (isImg && (percentRadii || f < 1) && bt + pt + pr + pb + pl > 0.01) {
        return flagUnsupported('percentage or oversized radius on a padded or bordered image');
      }
    }
    if (cs.filter && cs.filter !== 'none' && !isSimpleGrayscale(cs.filter)) {
      return flagUnsupported(`css-filter (${cs.filter})`);
    }
    if (cs.clipPath && cs.clipPath !== 'none' &&
      ((el && isWrapper(el)) || !isSupportedClipPath(cs.clipPath))) {
      return flagUnsupported(`clip-path (${cs.clipPath})`);
    }
    if (cs.borderImageSource && cs.borderImageSource !== 'none') {
      return flagUnsupported('border-image');
    }
    for (const side of ['Top', 'Right', 'Bottom', 'Left']) {
      const bw = parseFloat(cs[`border${side}Width`]) || 0;
      const bs = (cs[`border${side}Style`] || 'none').toLowerCase();
      if (bw > 0.01 && bs !== 'none' && bs !== 'solid') {
        return flagUnsupported(`border-style (${bs})`);
      }
    }
    const ow = parseFloat(cs.outlineWidth) || 0;
    if (ow > 0.01 && cs.outlineStyle && cs.outlineStyle !== 'none') {
      return flagUnsupported(`outline (${cs.outlineStyle})`);
    }
    if (cs.columnCount && cs.columnCount !== 'auto' && parseInt(cs.columnCount, 10) > 1) {
      return flagUnsupported('multi-column layout');
    }
    if (cs.display === 'list-item' && cs.listStyleType && cs.listStyleType !== 'none') {
      return flagUnsupported(`list-style (${cs.listStyleType})`);
    }
    if (el && el.tagName === 'IMG') {
      const ofit = (cs.objectFit || 'fill').trim().toLowerCase();
      if (ofit === 'none' || ofit === 'scale-down') return flagUnsupported(`object-fit: ${ofit}`);
      const opos = (cs.objectPosition || '50% 50%').trim();
      if (!isSupportedCardinalPosition(opos)) {
        return flagUnsupported(`object-position (${opos})`);
      }
      if (ofit === 'fill' && opos !== '50% 50%' && opos !== '0% 0%' && opos !== '0px 0px' && opos !== 'center' && opos !== 'center center') {
        return flagUnsupported(`object-position (${opos})`);
      }
    }
    if (cs.backgroundImage && cs.backgroundImage !== 'none') {
      const layers = splitTopCommas(cs.backgroundImage);
      if (layers.length > 1) {
        return flagUnsupported('multi-layer background-image');
      }
      if (cs.backgroundImage.includes('conic-gradient') || cs.backgroundImage.includes('repeating-')) {
        return flagUnsupported('conic/repeating gradient');
      }
      if (cs.backgroundAttachment && cs.backgroundAttachment.trim() !== 'scroll') {
        return flagUnsupported(`background-attachment (${cs.backgroundAttachment})`);
      }
      if (cs.backgroundOrigin && cs.backgroundOrigin.includes(',')) {
        return flagUnsupported('multi-layer background-origin');
      }
      if (cs.backgroundClip && cs.backgroundClip.includes(',')) {
        return flagUnsupported('multi-layer background-clip');
      }
      const url = parseBgUrl(layers[0]);
      const sz = (cs.backgroundSize || 'auto').trim();
      const pos = (cs.backgroundPosition || '0% 0%').trim();
      const rep = (cs.backgroundRepeat || 'repeat').trim();
      if (url) {
        if (sz !== '100% 100%' && sz !== 'cover' && sz !== 'contain') {
          return flagUnsupported(`background-size (${sz})`);
        }
        if ((sz === 'cover' || sz === 'contain') && !isSupportedCardinalPosition(pos)) {
          return flagUnsupported(`background-position (${pos})`);
        }
        if (sz === 'contain' && rep !== 'no-repeat') {
          return flagUnsupported(`tiled background (${rep})`);
        }
        if (sz === '100% 100%' && pos !== '0% 0%' && pos !== '0px 0px' && pos !== '50% 50%' && pos !== 'center' && pos !== 'center center') {
          return flagUnsupported(`background-position (${pos})`);
        }
      } else {
        if (sz !== 'auto' && sz !== 'auto auto' && sz !== '100% 100%' && sz !== '100%' && sz !== 'cover') {
          return flagUnsupported(`sized/tiled gradient (${sz})`);
        }
      }
    }
    if (hasDirectText) {
      if (cs.textShadow && cs.textShadow !== 'none') return flagUnsupported('text-shadow');
      const strokeW = parseFloat(cs.webkitTextStrokeWidth) || 0;
      if (strokeW > 0.01) return flagUnsupported('-webkit-text-stroke');
      if (cs.writingMode && cs.writingMode !== 'horizontal-tb') return flagUnsupported(`writing-mode (${cs.writingMode})`);
      if (cs.textOrientation && cs.textOrientation !== 'mixed') return flagUnsupported(`text-orientation (${cs.textOrientation})`);
      if (cs.fontVariantCaps && cs.fontVariantCaps !== 'normal') return flagUnsupported(`font-variant-caps (${cs.fontVariantCaps})`);
      if (cs.fontKerning && cs.fontKerning !== 'auto') return flagUnsupported(`font-kerning (${cs.fontKerning})`);
      if (cs.fontFeatureSettings && cs.fontFeatureSettings !== 'normal') return flagUnsupported(`font-feature-settings (${cs.fontFeatureSettings})`);
      if (cs.fontVariationSettings && cs.fontVariationSettings !== 'normal') return flagUnsupported(`font-variation-settings (${cs.fontVariationSettings})`);
      if (cs.fontStretch && cs.fontStretch !== '100%' && cs.fontStretch !== 'normal') return flagUnsupported(`font-stretch (${cs.fontStretch})`);
      if (cs.fontVariantLigatures && cs.fontVariantLigatures !== 'normal') return flagUnsupported(`font-variant-ligatures (${cs.fontVariantLigatures})`);
      if (cs.fontVariantNumeric && cs.fontVariantNumeric !== 'normal') return flagUnsupported(`font-variant-numeric (${cs.fontVariantNumeric})`);
      if (cs.textOverflow === 'ellipsis') return flagUnsupported('text-overflow: ellipsis');
      if (cs.textAlign === 'justify') return flagUnsupported('text-align: justify');
      if (cs.direction === 'rtl') return flagUnsupported('direction: rtl');
    }
  };
  const buildPseudoNode = (el, elCs, elRect, which, ancestorClips) => {
    const pcs = getComputedStyle(el, which);
    if (!pcs || pcs.content === 'none' || pcs.content === 'normal') return null;
    if (pcs.display === 'none' || pcs.visibility === 'hidden' || parseFloat(pcs.opacity) <= 0.001) return null;
    if (pcs.translate && pcs.translate !== 'none') {
      flagUnsupported('individual translate on pseudo-element');
      return null;
    }
    let w = parseFloat(pcs.width) || 0;
    let h = parseFloat(pcs.height) || 0;
    let rawContent = (pcs.content || '').trim();
    if ((rawContent.startsWith('"') && rawContent.endsWith('"')) || (rawContent.startsWith("'") && rawContent.endsWith("'"))) {
      rawContent = rawContent.slice(1, -1);
    } else if (rawContent !== '""' && rawContent !== "''") {
      flagUnsupported(`pseudo-element content (${rawContent})`);
      rawContent = '';
    } else {
      rawContent = '';
    }
    if (rawContent) {
      flagUnsupported('pseudo-element text content');
      return null;
    }
    checkCoverage(null, pcs, false);
    if (w <= 0 && h <= 0 && !rawContent) return null;
    const blw = parseFloat(elCs.borderLeftWidth) || 0;
    const btw = parseFloat(elCs.borderTopWidth) || 0;
    const brw = parseFloat(elCs.borderRightWidth) || 0;
    const bbw = parseFloat(elCs.borderBottomWidth) || 0;
    const pl = parseFloat(elCs.paddingLeft) || 0;
    const pt = parseFloat(elCs.paddingTop) || 0;
    let cb = { left: elRect.left + blw, top: elRect.top + btw, right: elRect.right - brw, bottom: elRect.bottom - bbw };
    if (pcs.position === 'absolute' && elCs.position === 'static'
      && elCs.transform === 'none' && (!elCs.translate || elCs.translate === 'none')) {
      const op = el.offsetParent;
      if (op && op !== document.body && op !== document.documentElement) {
        const opr = op.getBoundingClientRect();
        const opcs = getComputedStyle(op);
        cb = {
          left: opr.left + (parseFloat(opcs.borderLeftWidth) || 0),
          top: opr.top + (parseFloat(opcs.borderTopWidth) || 0),
          right: opr.right - (parseFloat(opcs.borderRightWidth) || 0),
          bottom: opr.bottom - (parseFloat(opcs.borderBottomWidth) || 0),
        };
      } else {
        cb = { left: 0, top: 0, right: window.innerWidth, bottom: window.innerHeight };
      }
    }
    let x, y;
    if (pcs.position === 'absolute' || pcs.position === 'fixed') {
      const l = pcs.left !== 'auto' ? parseFloat(pcs.left) : null;
      const r = pcs.right !== 'auto' ? parseFloat(pcs.right) : null;
      const t = pcs.top !== 'auto' ? parseFloat(pcs.top) : null;
      const b = pcs.bottom !== 'auto' ? parseFloat(pcs.bottom) : null;
      if (w <= 0 && l !== null && r !== null) w = Math.max(0, (cb.right - cb.left) - l - r);
      if (h <= 0 && t !== null && b !== null) h = Math.max(0, (cb.bottom - cb.top) - t - b);
      x = l !== null ? cb.left + l : (r !== null ? cb.right - r - w : elRect.left + blw + pl);
      y = t !== null ? cb.top + t : (b !== null ? cb.bottom - b - h : elRect.top + btw + pt);
    } else {
      x = elRect.left + blw + pl + (parseFloat(pcs.marginLeft) || 0);
      y = elRect.top + btw + pt + (parseFloat(pcs.marginTop) || 0);
    }
    if (w <= 0 && rawContent) w = Math.max(1, rawContent.length * (parseFloat(pcs.fontSize) || 16) * 0.6);
    if (h <= 0 && rawContent) h = parseFloat(pcs.fontSize) || 16;
    if (w <= 0 || h <= 0) return null;
    const bgCol = pcs.backgroundColor;
    const bgImg = pcs.backgroundImage && pcs.backgroundImage !== 'none' ? pcs.backgroundImage : null;
    const bw = parseFloat(pcs.borderTopWidth) || 0;
    const pPad = [
      parseFloat(pcs.paddingTop) || 0,
      parseFloat(pcs.paddingRight) || 0,
      parseFloat(pcs.paddingBottom) || 0,
      parseFloat(pcs.paddingLeft) || 0,
    ];
    const shadows = parseBoxShadows(pcs.boxShadow);
    const hasPaint = (bgCol && bgCol !== 'rgba(0, 0, 0, 0)' && bgCol !== 'transparent')
      || !!bgImg || bw > 0.01 || shadows.length > 0 || !!rawContent;
    if (!hasPaint) return null;
    const origParts = (pcs.transformOrigin || '').split(/\s+/).map(parseFloat);
    const origin = (pcs.transform && pcs.transform !== 'none')
      ? [Number.isFinite(origParts[0]) ? origParts[0] : w / 2, Number.isFinite(origParts[1]) ? origParts[1] : h / 2]
      : null;
    return {
      node: {
        x, y, width: w, height: h,
        backgroundColor: bgCol,
        backgroundImage: bgImg,
        backgroundOrigin: pcs.backgroundOrigin || null,
        backgroundClip: pcs.backgroundClip || null,
        paddingSides: pPad,
        opacity: parseFloat(pcs.opacity) || 1,
        borderRadii: parseRadii(pcs, w, h),
        clipPath: pcs.clipPath && pcs.clipPath !== 'none' ? pcs.clipPath : null,
        transform: pcs.transform && pcs.transform !== 'none' ? pcs.transform : null,
        transformOrigin: origin,
        borderColor: bw > 0.01 ? pcs.borderTopColor : null,
        borderWidth: bw,
        boxShadows: shadows,
        imageHref: null,
        inlineSvg: null,
        text: rawContent || null,
        fontFamily: rawContent ? pcs.fontFamily : null,
        fontSize: parseFloat(pcs.fontSize) || 16,
        fontWeight: rawContent ? pcs.fontWeight : null,
        color: rawContent ? pcs.color : null,
        textX: x,
        textY: y + (parseFloat(pcs.fontSize) || 16),
        ancestorClips,
        overflowClip: null,
        children: [],
      },
      pcs,
    };
  };
  const measureCtx = document.createElement('canvas').getContext('2d');
  const measureAscent = (cs, text) => {
    const fs = parseFloat(cs.fontSize) || 16;
    if (measureCtx) {
      try {
        measureCtx.font = `${cs.fontStyle || 'normal'} ${cs.fontWeight || '400'} ${fs}px ${cs.fontFamily || 'sans-serif'}`;
        const m = measureCtx.measureText(text || 'Hg');
        if (Number.isFinite(m.fontBoundingBoxAscent) && m.fontBoundingBoxAscent > 0) return m.fontBoundingBoxAscent;
        if (Number.isFinite(m.actualBoundingBoxAscent) && m.actualBoundingBoxAscent > 0) return m.actualBoundingBoxAscent;
      } catch {}
    }
    return fs * 0.8;
  };
  const resolveTextDecoration = (el, cs) => {
    const lines = new Set();
    let decoColor = null, decoThickness = null, decoStyle = null, decoOffset = null;
    let cur = el;
    while (cur && cur !== document.body && cur !== document.documentElement) {
      const ccs = cur === el ? cs : getComputedStyle(cur);
      const td = (ccs.textDecorationLine || '').trim();
      if (td && td !== 'none') {
        for (const tok of td.split(/\s+/)) lines.add(tok);
        if (!decoColor && ccs.textDecorationColor) decoColor = ccs.textDecorationColor;
        if (!decoThickness && ccs.textDecorationThickness && ccs.textDecorationThickness !== 'auto' && ccs.textDecorationThickness !== 'from-font') {
          decoThickness = ccs.textDecorationThickness;
        }
        if (!decoStyle && ccs.textDecorationStyle && ccs.textDecorationStyle !== 'solid') {
          decoStyle = ccs.textDecorationStyle;
        }
        if (!decoOffset && ccs.textUnderlineOffset && ccs.textUnderlineOffset !== 'auto') {
          decoOffset = ccs.textUnderlineOffset;
        }
      }
      if (ccs.display === 'inline-block' || ccs.display === 'inline-flex' || ccs.display === 'inline-grid'
        || ccs.position === 'absolute' || ccs.position === 'fixed') break;
      cur = cur.parentElement;
    }
    const hasStyledDeco = lines.size > 0 && (
      (decoColor && decoColor !== cs.color)
      || !!decoThickness
      || !!decoStyle
      || !!decoOffset
    );
    if (hasStyledDeco) {
      flagUnsupported('styled text-decoration');
    }
    return {
      line: lines.size ? Array.from(lines).join(' ') : null,
      color: decoColor,
      thickness: decoThickness,
      style: decoStyle,
    };
  };
  const measureDomBaseline = (range, fallbackY) => {
    try {
      const probe = document.createElement('span');
      probe.style.cssText = 'display:inline-block;width:0;height:0;overflow:hidden;padding:0;margin:0;border:0;vertical-align:baseline;';
      const cr = range.cloneRange();
      cr.collapse(false);
      cr.insertNode(probe);
      const y = probe.getBoundingClientRect().bottom;
      probe.remove();
      if (Number.isFinite(y) && y > 0) return y;
    } catch {}
    return fallbackY;
  };
  const normalizeTextSlice = (rawSlice, wsMode, ttMode, lang, range) => {
    const mode = (ttMode || 'none').trim().toLowerCase();
    if (mode && mode !== 'none' && mode !== 'uppercase' && mode !== 'lowercase' && mode !== 'capitalize') {
      flagUnsupported(`text-transform (${mode})`);
    }
    const pre = wsMode === 'pre' || wsMode === 'pre-wrap' || wsMode === 'break-spaces';
    if (!pre) {
      if (range && mode === 'capitalize') {
        const rendered = readDomRenderedRangeText(range);
        if (rendered !== null) {
          return { text: rendered.replace(/[\t\n\r ]+/g, ' ').trim(), preserveSpaces: false };
        }
      }
      const collapsed = rawSlice.replace(/[\t\n\r ]+/g, ' ').trim();
      return { text: applyTextTransform(collapsed, ttMode, lang), preserveSpaces: false };
    }
    if (rawSlice.includes('\t')) {
      flagUnsupported('tab characters in preformatted text');
    }
    if (range && mode === 'capitalize') {
      const rendered = readDomRenderedRangeText(range);
      if (rendered !== null) {
        return { text: rendered.replace(/\r/g, ''), preserveSpaces: true };
      }
    }
    const cleaned = rawSlice.replace(/\r/g, '');
    return { text: applyTextTransform(cleaned, ttMode, lang), preserveSpaces: true };
  };
  const collectTextRuns = (el, cs) => {
    const runs = [];
    const fs = parseFloat(cs.fontSize) || 16;
    const textNodes = Array.from(el.childNodes).filter(n => n.nodeType === 3 && (n.nodeValue || '').trim());
    if (!textNodes.length) return runs;
    checkCoverage(el, cs, true);
    const deco = resolveTextDecoration(el, cs);
    const wsMode = (cs.whiteSpace || 'normal').trim().toLowerCase();
    const ttMode = cs.textTransform || 'none';
    const lang = el.lang || document.documentElement.lang || '';
    const ls = cs.letterSpacing && cs.letterSpacing !== 'normal' && cs.letterSpacing !== '0px' ? cs.letterSpacing : null;
    const wds = cs.wordSpacing && cs.wordSpacing !== 'normal' && cs.wordSpacing !== '0px' ? cs.wordSpacing : null;
    const pre = wsMode === 'pre' || wsMode === 'pre-wrap' || wsMode === 'break-spaces';
    for (const child of textNodes) {
      const raw = child.nodeValue || '';
      const range = document.createRange();
      if (!pre) {
        let trimStart = 0;
        while (trimStart < raw.length && /[\t\n\r ]/.test(raw[trimStart])) trimStart++;
        let trimEnd = raw.length;
        while (trimEnd > trimStart && /[\t\n\r ]/.test(raw[trimEnd - 1])) trimEnd--;
        if (trimStart >= trimEnd) continue;
        range.setStart(child, trimStart);
        range.setEnd(child, trimEnd);
      } else {
        range.selectNodeContents(child);
      }
      const rects = Array.from(range.getClientRects()).filter(rc => rc.width > 0 && rc.height > 0);
      if (rects.length <= 1 && !(wsMode.startsWith('pre') && raw.includes('\n'))) {
        const tr = rects[0] || range.getBoundingClientRect();
        if (tr.width > 0 && tr.height > 0) {
          const norm = normalizeTextSlice(raw, wsMode, ttMode, lang, range);
          if (!norm.text) continue;
          const baseY = measureDomBaseline(range, tr.top + measureAscent(cs, norm.text));
          runs.push({
            text: norm.text,
            x: tr.left,
            y: baseY,
            width: tr.width,
            fontFamily: cs.fontFamily,
            fontSize: fs,
            fontWeight: cs.fontWeight,
            fontStyle: cs.fontStyle,
            letterSpacing: ls,
            wordSpacing: wds,
            preserveSpaces: norm.preserveSpaces,
            textDecoration: deco.line,
            textDecorationColor: deco.color,
            textDecorationThickness: deco.thickness,
            textDecorationStyle: deco.style,
            color: cs.color,
          });
        }
      } else {
        // Split wrapped or newline-separated text node into visual lines by range rect top coordinate.
        const slices = [];
        let lineStart = 0;
        let prevTop = null;
        for (let i = 0; i < raw.length; i++) {
          if (raw[i] === '\n' && wsMode.startsWith('pre')) {
            slices.push([lineStart, i]);
            lineStart = i + 1;
            prevTop = null;
            continue;
          }
          const cr = document.createRange();
          cr.setStart(child, i);
          cr.setEnd(child, i + 1);
          const r0 = cr.getClientRects()[0];
          if (!r0 || (r0.width === 0 && r0.height === 0)) continue;
          if (prevTop === null) {
            prevTop = r0.top;
          } else if (Math.abs(r0.top - prevTop) > 2) {
            slices.push([lineStart, i]);
            lineStart = i;
            prevTop = r0.top;
          }
        }
        slices.push([lineStart, raw.length]);
        const lineRuns = [];
        for (let idx = slices.length - 1; idx >= 0; idx--) {
          let [s, e] = slices[idx];
          if (!pre) {
            while (s < e && /[\t\n\r ]/.test(raw[s])) s++;
            while (e > s && /[\t\n\r ]/.test(raw[e - 1])) e--;
            if (s >= e) continue;
          }
          const lr = document.createRange();
          lr.setStart(child, s);
          lr.setEnd(child, e);
          const tr = lr.getBoundingClientRect();
          if (tr.width > 0 && tr.height > 0) {
            const norm = normalizeTextSlice(raw.slice(s, e), wsMode, ttMode, lang, lr);
            if (!norm.text) continue;
            const baseY = measureDomBaseline(lr, tr.top + measureAscent(cs, norm.text));
            lineRuns.push({
              text: norm.text,
              x: tr.left,
              y: baseY,
              width: tr.width,
              fontFamily: cs.fontFamily,
              fontSize: fs,
              fontWeight: cs.fontWeight,
              fontStyle: cs.fontStyle,
              letterSpacing: ls,
              wordSpacing: wds,
              preserveSpaces: norm.preserveSpaces,
              textDecoration: deco.line,
              textDecorationColor: deco.color,
              textDecorationThickness: deco.thickness,
              textDecorationStyle: deco.style,
              color: cs.color,
            });
          }
        }
        lineRuns.reverse();
        for (const r of lineRuns) runs.push(r);
        try { el.normalize(); } catch {}
      }
    }
    return runs;
  };
  const buildBorderSides = cs => [
    { width: parseFloat(cs.borderTopWidth) || 0, color: (parseFloat(cs.borderTopWidth) || 0) > 0.01 ? cs.borderTopColor : null },
    { width: parseFloat(cs.borderRightWidth) || 0, color: (parseFloat(cs.borderRightWidth) || 0) > 0.01 ? cs.borderRightColor : null },
    { width: parseFloat(cs.borderBottomWidth) || 0, color: (parseFloat(cs.borderBottomWidth) || 0) > 0.01 ? cs.borderBottomColor : null },
    { width: parseFloat(cs.borderLeftWidth) || 0, color: (parseFloat(cs.borderLeftWidth) || 0) > 0.01 ? cs.borderLeftColor : null },
  ];
  const buildOwnNode = (el, cs, ancestorClips) => {
    // Only translations are supported here. Both the element box and its
    // text ranges already include those translations in viewport coordinates.
    const box = el.getBoundingClientRect();
    if (box.width <= 0 || box.height <= 0) return null;
    const isSvg = el.tagName.toLowerCase() === 'svg';
    const textRuns = isSvg ? [] : collectTextRuns(el, cs);
    const imgHref = el.tagName === 'IMG' ? (el.getAttribute('src') || '') : null;
    const inlineSvg = isSvg ? serializeInlineSvg(el, box) : null;
    const bgCol = cs.backgroundColor;
    const rawBgImg = cs.backgroundImage && cs.backgroundImage !== 'none' ? cs.backgroundImage : null;
    const bgImgHref = rawBgImg ? parseBgUrl(rawBgImg) : null;
    const bgImgGrad = rawBgImg && !bgImgHref ? rawBgImg : null;
    const borderSides = buildBorderSides(cs);
    const paddingSides = [
      parseFloat(cs.paddingTop) || 0,
      parseFloat(cs.paddingRight) || 0,
      parseFloat(cs.paddingBottom) || 0,
      parseFloat(cs.paddingLeft) || 0,
    ];
    const anyBorder = borderSides.some(s => s.width > 0.01);
    const shadows = parseBoxShadows(cs.boxShadow);
    const hasPaint = (bgCol && bgCol !== 'rgba(0, 0, 0, 0)' && bgCol !== 'transparent')
      || !!bgImgGrad || !!bgImgHref || !!imgHref || !!inlineSvg || anyBorder || shadows.length > 0 || textRuns.length > 0;
    if (!hasPaint) return null;
    return {
      x: box.x, y: box.y, width: box.width, height: box.height,
      backgroundColor: bgCol,
      backgroundImage: bgImgGrad,
      backgroundImageHref: bgImgHref,
      backgroundImageNatural: bgImgHref ? (naturalSizeCache.get(bgImgHref) || null) : null,
      backgroundSize: bgImgHref ? cs.backgroundSize : null,
      backgroundPosition: bgImgHref ? cs.backgroundPosition : null,
      backgroundOrigin: cs.backgroundOrigin || null,
      backgroundClip: cs.backgroundClip || null,
      paddingSides,
      opacity: parseFloat(cs.opacity) || 1,
      borderRadii: parseRadii(cs, box.width, box.height),
      clipPath: cs.clipPath && cs.clipPath !== 'none' ? cs.clipPath : null,
      filter: cs.filter && cs.filter !== 'none' ? cs.filter : null,
      borderSides,
      borderColor: borderSides[0].color,
      borderWidth: borderSides[0].width,
      boxShadows: shadows,
      imageHref: imgHref,
      imageNatural: imgHref
        ? ((el.naturalWidth > 0 && el.naturalHeight > 0) ? [el.naturalWidth, el.naturalHeight] : (naturalSizeCache.get(imgHref) || null))
        : null,
      objectFit: imgHref ? cs.objectFit : null,
      objectPosition: imgHref ? cs.objectPosition : null,
      inlineSvg,
      textRuns,
      text: null,
      fontFamily: null,
      fontSize: parseFloat(cs.fontSize) || 16,
      fontWeight: null,
      color: null,
      textX: box.x, textY: box.y,
      ancestorClips,
      overflowClip: null,
      children: [],
    };
  };
  const collectContext = (scRoot, includeSelfPseudos) => {
    const negZ = [], inFlow = [], posAuto = [], posZ = [];
    let order = 0;
    const routePseudo = (pseudo, isBefore) => {
      if (!pseudo) return;
      const pcs = pseudo.pcs;
      if (createsContext(null, pcs)) {
        const z = zNum(pcs);
        if (z < 0) negZ.push([z, order++, pseudo.node]);
        else if (z > 0) posZ.push([z, order++, pseudo.node]);
        else posAuto.push([0, order++, pseudo.node]);
      } else if (pcs.position !== 'static') {
        posAuto.push([0, order++, pseudo.node]);
      } else {
        inFlow.push(pseudo.node);
      }
    };
    const walkChildren = (parentEl, clipEntries) => {
      for (const child of parentEl.children) {
        if (skipTag(child.tagName)) continue;
        const cs = getComputedStyle(child);
        if (cs.display === 'none' || cs.visibility === 'hidden' || parseFloat(cs.opacity) <= 0.001) continue;
        checkCoverage(child, cs, false);
        const appliedClips = filterClips(child, cs, clipEntries);
        if (!isWrapper(child) && createsContext(child, cs)) {
          const z = zNum(cs);
          const sub = buildSubtree(child, cs, appliedClips);
          if (sub) {
            if (z < 0) negZ.push([z, order++, sub]);
            else if (z > 0) posZ.push([z, order++, sub]);
            else posAuto.push([0, order++, sub]);
          }
        } else {
          const r = child.getBoundingClientRect();
          if (!isWrapper(child)) {
            const own = buildOwnNode(child, cs, appliedClips);
            if (own) {
              if (cs.position !== 'static') posAuto.push([0, order++, own]);
              else inFlow.push(own);
            }
          }
          if (child.tagName.toLowerCase() !== 'svg') {
            const nextClips = (!isWrapper(child) && clipsOverflow(cs))
              ? clipEntries.concat([{ owner: child, rect: overflowRect(child, cs) }])
              : clipEntries;
            if (!isWrapper(child)) {
              const pClips = nextClips.map(e => e.rect);
              routePseudo(buildPseudoNode(child, cs, r, '::before', pClips), true);
            }
            walkChildren(child, nextClips);
            if (!isWrapper(child)) {
              const pClips = nextClips.map(e => e.rect);
              routePseudo(buildPseudoNode(child, cs, r, '::after', pClips), false);
            }
          }
        }
      }
    };
    if (includeSelfPseudos && !isWrapper(scRoot)) {
      const rcs = getComputedStyle(scRoot);
      const rr = scRoot.getBoundingClientRect();
      routePseudo(buildPseudoNode(scRoot, rcs, rr, '::before', []), true);
      walkChildren(scRoot, []);
      routePseudo(buildPseudoNode(scRoot, rcs, rr, '::after', []), false);
    } else {
      walkChildren(scRoot, []);
    }
    negZ.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
    posZ.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
    return [
      ...negZ.map(x => x[2]),
      ...inFlow,
      ...posAuto.map(x => x[2]),
      ...posZ.map(x => x[2]),
    ];
  };
  const buildSubtree = (el, cs, ancestorClips) => {
    const isSvg = el.tagName.toLowerCase() === 'svg';
    let node = buildOwnNode(el, cs, ancestorClips);
    const kids = isSvg ? [] : collectContext(el, true);
    if (!node && !kids.length) return null;
    if (!node) {
      const box = el.getBoundingClientRect();
      node = {
        x: box.x, y: box.y, width: box.width, height: box.height,
        backgroundColor: null, backgroundImage: null,
        opacity: parseFloat(cs.opacity) || 1,
        borderRadii: parseRadii(cs, box.width, box.height),
        clipPath: cs.clipPath && cs.clipPath !== 'none' ? cs.clipPath : null,
        borderColor: null, borderWidth: 0, boxShadows: [],
        imageHref: null, inlineSvg: null, text: null,
        fontFamily: null, fontSize: 16, fontWeight: null, color: null,
        textX: box.x, textY: box.y,
        ancestorClips,
        overflowClip: null,
        children: [],
      };
    }
    if (!isSvg && clipsOverflow(cs)) {
      node.overflowClip = overflowRect(el, cs);
    }
    node.children = kids;
    return node;
  };
  const fontFaces = [];
  const collectFonts = rules => {
    for (const r of rules) {
      if (r.type === 5) fontFaces.push(r.cssText);
      if (r.cssRules) {
        try { collectFonts(r.cssRules); } catch {}
      }
    }
  };
  for (const sheet of document.styleSheets) {
    try { if (sheet.cssRules) collectFonts(sheet.cssRules); } catch {}
  }
  // The root boxes are not visited by walkChildren.
  for (const root of [document.documentElement, document.body]) {
    const cs = getComputedStyle(root);
    const reason = unsupportedTransform(cs);
    if (reason) flagUnsupported(reason);
    if (cs.clipPath && cs.clipPath !== 'none') flagUnsupported(`clip-path (${cs.clipPath}) on document root`);
  }
  const nodes = unsupported ? [] : collectContext(document.body, false);
  const isOpaqueOrVisible = c => c && c !== 'rgba(0, 0, 0, 0)' && c !== 'transparent';
  const htmlCs = getComputedStyle(document.documentElement);
  const bodyCs = getComputedStyle(document.body);
  if ((htmlCs.backgroundImage && htmlCs.backgroundImage !== 'none')
      || (bodyCs.backgroundImage && bodyCs.backgroundImage !== 'none')) {
    flagUnsupported('root or body background-image');
  }
  const htmlBg = htmlCs.backgroundColor || '';
  const bodyBg = bodyCs.backgroundColor || '';
  if (isOpaqueOrVisible(htmlBg) && isOpaqueOrVisible(bodyBg) && htmlBg !== bodyBg) {
    const br = document.body.getBoundingClientRect();
    if (br.left > 0.5 || br.top > 0.5 || br.right < innerWidth - 0.5 || br.bottom < innerHeight - 0.5) {
      flagUnsupported('distinct html and body canvas backgrounds');
    }
  }
  const pageEl = document.querySelector('.desegnos-page');
  const pageBg = pageEl ? getComputedStyle(pageEl).backgroundColor : '';
  const bg = isOpaqueOrVisible(pageBg)
    ? pageBg
    : (isOpaqueOrVisible(htmlBg) ? htmlBg : bodyBg);
  return JSON.stringify({ background: bg, unsupported, fontFaces, nodes });
})()
"#;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DomSvgDump {
    #[serde(default)]
    background: String,
    #[serde(default)]
    unsupported: Option<String>,
    #[serde(default)]
    font_faces: Vec<String>,
    #[serde(default)]
    nodes: Vec<desegnos_core::DomPaintNode>,
}

fn inline_dom_paint_assets(
    nodes: &mut [desegnos_core::DomPaintNode],
    assets: &BTreeMap<String, std::sync::Arc<Vec<u8>>>,
) {
    use base64::Engine as _;
    let inline_url = |href: &mut String| {
        if !href.starts_with("data:") {
            let key = href.trim_start_matches("./").trim_start_matches('/');
            if let Some(bytes) = assets.get(key) {
                let mime = desegnos_core::CanvasDocument::content_type(key);
                let b64 = base64::engine::general_purpose::STANDARD.encode(bytes.as_slice());
                *href = format!("data:{mime};base64,{b64}");
            }
        }
    };
    for node in nodes {
        if let Some(href) = node.image_href.as_mut() {
            inline_url(href);
        }
        if let Some(href) = node.background_image_href.as_mut() {
            inline_url(href);
        }
        inline_dom_paint_assets(&mut node.children, assets);
    }
}

fn inline_font_face_assets(
    font_faces: &mut [String],
    assets: &BTreeMap<String, std::sync::Arc<Vec<u8>>>,
) {
    use base64::Engine as _;
    for rule in font_faces {
        for (key, bytes) in assets {
            if rule.contains(key.as_str()) {
                let mime = desegnos_core::CanvasDocument::content_type(key);
                let b64 = base64::engine::general_purpose::STANDARD.encode(bytes.as_slice());
                let data_uri = format!("data:{mime};base64,{b64}");
                *rule = rule
                    .replace(&format!("./{key}"), &data_uri)
                    .replace(&format!("/{key}"), &data_uri)
                    .replace(key.as_str(), &data_uri);
            }
        }
    }
}

fn check_rust_dom_paint_coverage(nodes: &[desegnos_core::DomPaintNode]) -> Option<String> {
    for node in nodes {
        if let Some(bg_img) = node.background_image.as_deref()
            && desegnos_core::CssGradient::parse(bg_img).is_none()
        {
            return Some(format!("gradient syntax ({bg_img})"));
        }
        if let Some(clip) = node.clip_path.as_deref()
            && !desegnos_core::supports_css_clip_path(clip, node.width, node.height)
        {
            return Some(format!("clip-path ({clip})"));
        }
        if let Some(reason) = check_rust_dom_paint_coverage(&node.children) {
            return Some(reason);
        }
    }
    None
}

pub(crate) fn finalize_dom_svg_dump(
    raw_json: &str,
    assets: &BTreeMap<String, std::sync::Arc<Vec<u8>>>,
    width: u32,
    height: u32,
    fallback_bg: &str,
) -> Result<Vec<u8>, String> {
    let mut dump: DomSvgDump = serde_json::from_str(raw_json)
        .map_err(|e| format!("Invalid DOM SVG dump JSON: {e}"))?;
    if let Some(reason) = dump.unsupported.as_deref().filter(|s| !s.is_empty()) {
        return Err(format!("Unsupported CSS feature for vector SVG: {reason}"));
    }
    if dump.nodes.is_empty() {
        return Err("No paintable DOM nodes found.".into());
    }
    if let Some(reason) = check_rust_dom_paint_coverage(&dump.nodes) {
        return Err(format!("Unsupported CSS feature for vector SVG: {reason}"));
    }
    // Inline relative asset image hrefs and @font-face URLs as data URIs so the SVG is 100% self-contained.
    inline_dom_paint_assets(&mut dump.nodes, assets);
    inline_font_face_assets(&mut dump.font_faces, assets);
    let bg = if dump.background.trim().is_empty() {
        fallback_bg
    } else {
        dump.background.trim()
    };
    Ok(desegnos_core::render_dom_paint_nodes_to_svg_with_fonts(
        width,
        height,
        bg,
        &dump.font_faces,
        &dump.nodes,
    )
    .into_bytes())
}

fn capture_html_to_vector_svg(input: &CaptureInput<'_>, fallback_bg: &str) -> Result<Vec<u8>, String> {
    let browser = find_headless_browser()
        .ok_or_else(|| "No headless browser found for DOM SVG capture.".to_owned())?;
    let temp = CaptureDir::new()?;
    let mut html_with_walker = input.html.to_owned();
    let script_tag = format!(
        "<script>(()=>{{const run=()=>{{{DOM_PAINT_WALKER_CORE_JS}.then(json=>{{const tag=document.createElement('script');tag.id='__desegnos_dom_svg__';tag.type='application/json';tag.textContent=json;document.body.appendChild(tag);}});}};if(document.readyState==='complete')run();else window.addEventListener('load',run,{{once:true}});}})();</script>"
    );
    let lower = html_with_walker.to_ascii_lowercase();
    if let Some(body_close) = lower.rfind("</body>") {
        html_with_walker.insert_str(body_close, &script_tag);
    } else {
        html_with_walker.push_str(&script_tag);
    }
    let walker_input = CaptureInput {
        html: &html_with_walker,
        css: input.css,
        js: input.js,
        assets: input.assets,
        width: input.width,
        height: input.height,
        scale: 1.0,
    };
    let index_path = stage_document(temp.path(), &walker_input, false)?;
    let url = format!("file://{}", index_path.display());
    let output = Command::new(&browser)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            &format!("--window-size={},{}", input.width.max(1), input.height.max(1)),
            "--virtual-time-budget=2000",
            "--dump-dom",
            &url,
        ])
        .output()
        .map_err(|e| format!("Failed running headless browser: {e}"))?;
    if !output.status.success() {
        return Err("Headless DOM dump failed.".into());
    }
    let dom = String::from_utf8_lossy(&output.stdout);
    let marker = "id=\"__desegnos_dom_svg__\"";
    let start_pos = dom
        .find(marker)
        .ok_or_else(|| "DOM SVG dump payload missing.".to_owned())?;
    let json_start = dom[start_pos..]
        .find('>')
        .map(|off| start_pos + off + 1)
        .ok_or_else(|| "Malformed DOM SVG dump tag.".to_owned())?;
    let json_end = dom[json_start..]
        .find("</script>")
        .map(|off| json_start + off)
        .ok_or_else(|| "Unterminated DOM SVG dump tag.".to_owned())?;
    finalize_dom_svg_dump(
        &dom[json_start..json_end],
        input.assets,
        input.width,
        input.height,
        fallback_bg,
    )
}

pub(crate) fn wrap_png_as_svg(png_bytes: &[u8], width: u32, height: u32) -> Vec<u8> {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\"><image width=\"{width}\" height=\"{height}\" href=\"data:image/png;base64,{b64}\"/></svg>"
    )
    .into_bytes()
}

pub(crate) fn social_code_svg(
    project: &desegnos_core::Project,
    page_id: uuid::Uuid,
    png_bytes: &[u8],
    width: u32,
    height: u32,
) -> (Vec<u8>, Option<String>) {
    if let Ok(page) = project.page(page_id)
        && let Ok(doc) = desegnos_core::CanvasDocument::for_page(project, page_id)
    {
        let attempt = match crate::canvas_capture::capture_dom_vector_svg(
            &doc,
            &desegnos_core::page_file(page).to_lowercase(),
            (width, height),
            &page.background,
            page.color_scheme() == "dark",
        ) {
            Ok(svg) => Ok(svg),
            Err(cef_err) if cef_err.contains("Unsupported CSS feature for vector SVG:") => {
                Err(cef_err)
            }
            Err(cef_err) => capture_html_to_vector_svg(
                &CaptureInput {
                    html: &doc.html,
                    css: &doc.css,
                    js: &doc.js,
                    assets: &doc.assets,
                    width,
                    height,
                    scale: 1.0,
                },
                &page.background,
            )
            .map_err(|ext_err| {
                if ext_err.contains("No headless browser found") {
                    cef_err
                } else {
                    ext_err
                }
            }),
        };
        match attempt {
            Ok(svg) => return (svg, None),
            Err(reason) => {
                return (
                    wrap_png_as_svg(png_bytes, width, height),
                    Some(format!(
                        "Embedded a raster image in SVG because vector export fell back ({reason})."
                    )),
                );
            }
        }
    }
    (
        wrap_png_as_svg(png_bytes, width, height),
        Some("Embedded a raster image in SVG because vector export was unavailable.".into()),
    )
}

pub fn render_static(
    project: &desegnos_core::Project,
    plan: &desegnos_core::ExportPlan,
    include_slides: bool,
    include_images: bool,
) -> (BTreeMap<String, Vec<u8>>, Vec<String>) {
    let mut files = BTreeMap::new();
    let mut warnings = Vec::new();
    let mut svg_warnings = Vec::new();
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
                    Ok((doc, size.width, size.height, size.code().is_some()))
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
                        let (svg_bytes, fallback_warning) = social_code_svg(
                            project,
                            output.page_id,
                            png_bytes,
                            width,
                            height,
                        );
                        if let Some(reason) = fallback_warning {
                            svg_warnings.push(format!("{svg_file}: {reason}"));
                        }
                        record(svg_file, Ok(svg_bytes));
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

    drop(record);
    warnings.extend(svg_warnings);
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
        project.pages[0].sizes[0].replace_file_code(Some(generated.into()));

        // Update light Brand to #334455 and add dark Brand #ddeeff without editing stored CSS.
        project.styles.colours[0].value = "#334455".into();
        project.styles.tokens.dark_colours.push(desegnos_core::ColourStyle {
            id: brand_id,
            name: "Brand".into(),
            value: "#ddeeff".into(),
        });
        assert_eq!(
            project.pages[0].sizes[0].code().unwrap().css,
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
            sizes: vec![desegnos_core::StoredPageSize {
                id: uuid::Uuid::new_v4(),
                label: "Slide 16:9".into(),
                width: 1280,
                height: 720,
                x: 1500.0,
                y: 0.0,
                kind: desegnos_core::BoundaryKind::Screen,
                elements: vec![footer].into(),
                code: None,
            }.into()]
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
            sizes: vec![desegnos_core::StoredPageSize {
                id: uuid::Uuid::new_v4(),
                label: "Slide 16:9".into(),
                width: 1280,
                height: 720,
                x: 3000.0,
                y: 0.0,
                kind: desegnos_core::BoundaryKind::Screen,
                elements: vec![heading].into(),
                code: None,
            }.into()]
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
        project.pages[0].sizes[0].replace_legacy_elements(vec![btn].into());
        project.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: format!(
                    "<!doctype html><html><head><meta charset=\"utf-8\"><link rel=\"stylesheet\" href=\"index.css\"></head><body><div class=\"desegnos-viewport\"><div class=\"desegnos-page\"><section class=\"hero-wrap\"><button data-d=\"{btn_id}\">Brand CTA</button></section></div></div><footer class=\"custom-footer\">Unrelated Footer</footer></body></html>"
                ),
                css: ".hero-wrap button { color: var(--token-brand); }".into(),
                js: String::new(),
            }
            .into(),
        ));

        let slide_id = uuid::Uuid::new_v4();
        let slide_page = desegnos_core::Page {
            id: slide_id,
            name: "CTA Slide".into(),
            path: "/cta-slide".into(),
            included: true,
            output: desegnos_core::OutputType::Slide,
            background: "#ffffff".into(),
            appearance: None,
            sizes: vec![desegnos_core::StoredPageSize {
                id: uuid::Uuid::new_v4(),
                label: "Slide 16:9".into(),
                width: 1920,
                height: 1080,
                x: 1500.0,
                y: 0.0,
                kind: desegnos_core::BoundaryKind::Screen,
                elements: Default::default(),
                code: None,
            }.into()]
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
        project.pages[0].sizes[0].replace_legacy_elements(vec![instance].into());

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
        project.pages[0].sizes[0].replace_legacy_elements(vec![instance].into());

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
        project.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: "<!doctype html><html><head><meta charset=\"utf-8\"><link rel=\"stylesheet\" href=\"index.css\"></head><body><div class=\"badge\">LIVE</div></body></html>".into(),
                css: "html,body{margin:0;width:640px;height:640px;background:#ffffff;}.badge{position:absolute;left:20px;top:20px;width:200px;height:80px;background:#ef4444;color:#fff;}".into(),
                js: String::new(),
            }
            .into(),
        ));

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
            sizes: vec![desegnos_core::StoredPageSize {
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
            }.into()]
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
            assert!(
                svg.contains("#ef4444") && svg.contains("LIVE"),
                "code-backed social SVG must emit real vector badge geometry: {svg}"
            );
            assert!(
                !svg.contains("data:image/png;base64,"),
                "code-backed social SVG should emit vector geometry instead of wrapping a PNG: {svg}"
            );
        }
    }

    #[test]
    fn slide_pdf_text_mode_preserves_selectable_text_and_deduplicates_shared_images() {
        if find_headless_browser().is_none() {
            return;
        }
        let mut project = desegnos_core::Project::untitled(
            "Shared Slide PDF".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SlideDeck,
        )
        .unwrap();
        // 16x16 solid PNG shared across all 3 slides.
        let mut img_buf = image::RgbaImage::new(16, 16);
        for px in img_buf.pixels_mut() {
            *px = image::Rgba([32, 128, 220, 255]);
        }
        let mut png_bytes = Vec::new();
        {
            use image::ImageEncoder as _;
            let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
            encoder
                .write_image(img_buf.as_raw(), 16, 16, image::ExtendedColorType::Rgba8)
                .unwrap();
        }
        let pic_id = uuid::Uuid::new_v4();
        let pic_data = desegnos_core::PictureData::from_bytes("image/png", png_bytes).unwrap();
        project.pictures.insert(pic_id, pic_data);

        for (i, page) in project.pages.iter_mut().enumerate() {
            let mut title = desegnos_core::empty_element(
                desegnos_core::ElementKind::Text,
                desegnos_core::Rect {
                    x: 40.0,
                    y: 40.0,
                    width: 400.0,
                    height: 60.0,
                },
            );
            title.text = format!("SELECTABLE-SLIDE-TITLE-{}", i + 1);
            let mut img = desegnos_core::empty_element(
                desegnos_core::ElementKind::Image,
                desegnos_core::Rect {
                    x: 40.0,
                    y: 120.0,
                    width: 160.0,
                    height: 160.0,
                },
            );
            img.image = Some(pic_id);
            page.sizes[0].replace_legacy_elements(vec![title, img].into());
        }

        let page_ids: Vec<uuid::Uuid> = project.pages.iter().map(|p| p.id).collect();
        let plan = desegnos_core::plan_export(&project, &page_ids, uuid::Uuid::new_v4()).unwrap();
        let (rendered, warnings) = render_static(&project, &plan, true, false);
        assert!(warnings.is_empty(), "warnings: {warnings:?}");
        let pdf = rendered.get("slides.pdf").expect("slides.pdf");
        assert!(pdf.starts_with(b"%PDF-"));

        // Verify only 1 Image XObject exists across all 3 slides (shared resource deduplication).
        let image_xobjects = pdf
            .windows(b"/Subtype /Image".len())
            .filter(|w| *w == b"/Subtype /Image")
            .count()
            + pdf
                .windows(b"/Subtype/Image".len())
                .filter(|w| *w == b"/Subtype/Image")
                .count();
        assert_eq!(
            image_xobjects, 1,
            "expected shared image across 3 slides to deduplicate to 1 PDF Image XObject, got {image_xobjects}"
        );

        // Verify selectable text via pdftotext when available.
        let temp = CaptureDir::new().unwrap();
        let pdf_path = temp.path().join("slides.pdf");
        std::fs::write(&pdf_path, pdf).unwrap();
        if let Ok(out) = Command::new("pdftotext").arg(&pdf_path).arg("-").output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            for i in 1..=3 {
                assert!(
                    text.contains(&format!("SELECTABLE-SLIDE-TITLE-{i}")),
                    "missing selectable title {i} in pdftotext output: {text}"
                );
            }
        }
    }

    #[test]
    fn master_slide_marker_renders_visibly_on_regular_slides_in_chromium() {
        if find_headless_browser().is_none() {
            return;
        }
        let mut deck = desegnos_core::Project::untitled(
            "Master Slide Visual".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SlideDeck,
        )
        .unwrap();
        let slide1_id = deck.pages[0].id;
        let master_id = deck.pages[2].id;
        let mut marker = desegnos_core::empty_element(
            desegnos_core::ElementKind::Box,
            desegnos_core::Rect {
                x: 80.0,
                y: 55.0,
                width: 120.0,
                height: 80.0,
            },
        );
        marker.style.fill = Some("#9333ea".into());
        deck.pages[2].sizes[0].replace_legacy_elements(vec![marker].into());
        deck.pages[0].sizes[0].replace_legacy_elements(Vec::new().into());
        deck.styles.slide_deck.master_page_id = Some(master_id);
        deck.styles.slide_deck.show_slide_numbers = true;

        let doc = desegnos_core::CanvasDocument::for_editor_page(&deck, slide1_id).unwrap();
        let size = deck.pages[0].base_size();
        let png = capture_html_to_png(&CaptureInput {
            html: &doc.html,
            css: &doc.css,
            js: &doc.js,
            assets: &doc.assets,
            width: size.width,
            height: size.height,
            scale: 1.0,
        })
        .unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        // Pixel inside the purple master marker at (80+60, 55+40) = (140, 95) must be #9333ea (147, 51, 234).
        let px = img.get_pixel(140, 95).0;
        assert!(
            (i16::from(px[0]) - 147).abs() <= 4
                && (i16::from(px[1]) - 51).abs() <= 4
                && (i16::from(px[2]) - 234).abs() <= 4,
            "master slide purple marker at (140,95) was occluded or missing: got {px:?}"
        );
    }

    #[test]
    fn master_slide_css_is_scoped_and_pdf_mediabox_is_exact_pt() {
        if find_headless_browser().is_none() {
            return;
        }
        let mut deck = desegnos_core::Project::untitled(
            "Scoped Master Slide".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SlideDeck,
        )
        .unwrap();
        let slide1_id = deck.pages[0].id;
        let master_id = deck.pages[2].id;
        deck.pages[0].sizes[0].width = 640;
        deck.pages[0].sizes[0].height = 530;
        deck.pages[0].sizes[0].replace_legacy_elements(Vec::new().into());
        deck.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: "<!doctype html><html><head></head><body><div class=\"stamp\"></div></body></html>".into(),
                css: "html,body{margin:0;width:640px;height:530px;background:#ffffff;}.stamp{position:absolute;left:20px;top:20px;width:80px;height:80px;background:#2563eb;}".into(),
                js: String::new(),
            }
            .into(),
        ));
        deck.pages[2].sizes[0].width = 640;
        deck.pages[2].sizes[0].height = 530;
        deck.pages[2].sizes[0].replace_legacy_elements(Vec::new().into());
        deck.pages[2].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: "<!doctype html><html><head></head><body><div class=\"stamp\"></div></body></html>".into(),
                css: ".stamp{position:absolute;left:20px;top:140px;width:80px;height:80px;background:#9333ea;transform:translateX(160px);}".into(),
                js: String::new(),
            }
            .into(),
        ));
        deck.styles.slide_deck.master_page_id = Some(master_id);

        // 1. Live editor doc: destination slide's .stamp stays at x=20..100 (not shifted by master CSS).
        let doc = desegnos_core::CanvasDocument::for_editor_page(&deck, slide1_id).unwrap();
        let png = capture_html_to_png(&CaptureInput {
            html: &doc.html,
            css: &doc.css,
            js: &doc.js,
            assets: &doc.assets,
            width: 640,
            height: 530,
            scale: 1.0,
        })
        .unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        let dest_px = img.get_pixel(60, 60).0;
        assert!(
            (i16::from(dest_px[0]) - 37).abs() <= 4
                && (i16::from(dest_px[1]) - 99).abs() <= 4
                && (i16::from(dest_px[2]) - 235).abs() <= 4,
            "destination .stamp at (60,60) was shifted by master CSS: got {dest_px:?}"
        );

        // 2. Slide PDF /MediaBox must be exact 480 × 397.5 pt (640×530 * 0.75).
        let plan = desegnos_core::plan_export(&deck, &[slide1_id], uuid::Uuid::new_v4()).unwrap();
        let (rendered, warnings) = render_static(&deck, &plan, true, false);
        assert!(warnings.is_empty(), "warnings: {warnings:?}");
        let pdf = rendered.get("slides.pdf").expect("slides.pdf");
        let pdf_text = String::from_utf8_lossy(pdf);
        assert!(
            pdf_text.contains("/MediaBox [0 0 480 397.5]"),
            "expected exact /MediaBox [0 0 480 397.5] in slide PDF"
        );
    }

    #[test]
    fn social_svg_preserves_css_paint_order_and_circle_clipped_radial_gradient() {
        if find_headless_browser().is_none() {
            return;
        }
        let html = r#"<!doctype html><html><head><meta charset="utf-8"></head><body>
            <div data-desegnos-id="tag-1" class="under"></div>
            <div class="over"></div>
            <div class="orb"></div>
        </body></html>"#;
        let css = r#"
            html,body{margin:0;width:400px;height:400px;background:transparent;}
            .under{position:absolute;left:20px;top:20px;width:160px;height:160px;background:rgba(239,68,68,0.5);z-index:1;}
            .over{position:absolute;left:60px;top:60px;width:120px;height:120px;background:#2563eb;z-index:2;}
            .orb{position:absolute;left:220px;top:40px;width:120px;height:120px;background:radial-gradient(#ff0000 0%, #0000ff 100%);clip-path:circle(50% at 50% 50%);}
        "#;
        let empty_assets = std::collections::BTreeMap::new();
        let svg_bytes = capture_html_to_vector_svg(
            &CaptureInput {
                html,
                css,
                js: "",
                assets: &empty_assets,
                width: 400,
                height: 400,
                scale: 1.0,
            },
            "transparent",
        )
        .unwrap();
        let svg = std::str::from_utf8(&svg_bytes).unwrap();
        assert!(svg.contains("<radialGradient"), "missing radialGradient: {svg}");
        assert!(svg.contains("<clipPath"), "missing clipPath: {svg}");
        let red_pos = svg.find("#ef4444").expect("red rect");
        let blue_pos = svg.find("#2563eb").expect("blue rect");
        assert!(
            red_pos < blue_pos,
            "blue overlay must be painted after red layer in SVG: {svg}"
        );
        // Rasterize emitted SVG in Chromium and check overlap pixel (100,100) is opaque blue,
        // orb center (280,100) is red, and orb corner (224,44) outside circle is transparent.
        let svg_html = format!("<!doctype html><html><body style=\"margin:0;background:transparent\">{svg}</body></html>");
        let png = capture_html_to_png(&CaptureInput {
            html: &svg_html,
            css: "",
            js: "",
            assets: &empty_assets,
            width: 400,
            height: 400,
            scale: 1.0,
        })
        .unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        let overlap = img.get_pixel(100, 100).0;
        assert!(
            (i16::from(overlap[0]) - 37).abs() <= 4
                && (i16::from(overlap[1]) - 99).abs() <= 4
                && (i16::from(overlap[2]) - 235).abs() <= 4
                && overlap[3] >= 250,
            "overlap at (100,100) should be opaque blue: got {overlap:?}"
        );
        let center = img.get_pixel(280, 100).0;
        assert!(
            center[0] >= 245 && center[1] <= 10 && center[2] <= 10 && center[3] >= 250,
            "orb center at (280,100) should be opaque red: got {center:?}"
        );
        let corner = img.get_pixel(224, 44).0;
        assert!(
            corner[3] == 0 || (corner[0] >= 250 && corner[1] >= 250 && corner[2] >= 250),
            "orb corner (224,44) outside circle clip should be transparent (clipped, not blue): got {corner:?}"
        );
    }

    #[test]
    fn social_svg_matches_chromium_on_composite_authored_fixture() {
        if find_headless_browser().is_none() {
            return;
        }
        let html = r#"<!doctype html><html><head><meta charset="utf-8"></head><body>
            <svg class="icon" viewBox="0 0 80 80"><path d="M10 10 H70 V70 H10 Z"/></svg>
            <div class="shadow-box"></div>
            <div class="pseudo-parent"></div>
            <div class="group-op"><div class="group-child"></div></div>
            <div class="clip-parent"><div class="clip-child"></div></div>
            <div class="stack-parent"><div class="stack-high"></div></div>
            <div class="stack-mid"></div>
            <div class="translated"></div>
            <div class="mixed-radii"></div>
        </body></html>"#;
        let css = r#"
            html,body{margin:0;width:640px;height:480px;background:#ffffff;}
            .icon{position:absolute;left:20px;top:20px;width:80px;height:80px;}
            .icon path{fill:rgb(160,25,232);}
            .shadow-box{position:absolute;left:130px;top:20px;width:60px;height:60px;background:#10b981;box-shadow:12px 12px 0px 0px #111827;}
            .pseudo-parent{position:absolute;left:230px;top:20px;width:80px;height:80px;background:#facc15;}
            .pseudo-parent::after{content:"";position:absolute;inset:0;background:#0ea5e9;}
            .group-op{position:absolute;left:340px;top:20px;width:80px;height:80px;background:#000000;opacity:0.5;}
            .group-child{position:absolute;left:20px;top:20px;width:40px;height:40px;background:#ff0000;}
            .clip-parent{position:absolute;left:450px;top:20px;width:60px;height:60px;overflow:hidden;background:#e5e7eb;}
            .clip-child{position:absolute;left:20px;top:20px;width:100px;height:40px;background:#f97316;}
            .stack-parent{position:relative;left:20px;top:150px;width:120px;height:80px;}
            .stack-high{position:absolute;left:0;top:0;width:80px;height:80px;background:rgb(44,146,181);z-index:20;}
            .stack-mid{position:absolute;left:20px;top:150px;width:80px;height:80px;background:rgb(164,81,29);z-index:5;}
            .translated{position:absolute;left:20px;top:200px;width:80px;height:60px;background:#ec4899;transform:translate(50px,20px);}
            .mixed-radii{position:absolute;left:200px;top:220px;width:80px;height:80px;background:#2563eb;border-radius:30px 0px 20px 0px;}
        "#;
        let empty_assets = std::collections::BTreeMap::new();
        let ref_png = capture_html_to_png(&CaptureInput {
            html,
            css,
            js: "",
            assets: &empty_assets,
            width: 640,
            height: 480,
            scale: 1.0,
        })
        .unwrap();
        let svg_bytes = capture_html_to_vector_svg(
            &CaptureInput {
                html,
                css,
                js: "",
                assets: &empty_assets,
                width: 640,
                height: 480,
                scale: 1.0,
            },
            "#ffffff",
        )
        .unwrap();
        let svg = std::str::from_utf8(&svg_bytes).unwrap();
        let svg_html = format!("<!doctype html><html><body style=\"margin:0;background:#ffffff\">{svg}</body></html>");
        let svg_png = capture_html_to_png(&CaptureInput {
            html: &svg_html,
            css: "",
            js: "",
            assets: &empty_assets,
            width: 640,
            height: 480,
            scale: 1.0,
        })
        .unwrap();

        let ref_img = image::load_from_memory(&ref_png).unwrap().to_rgba8();
        let svg_img = image::load_from_memory(&svg_png).unwrap().to_rgba8();
        let probes: &[(&str, u32, u32)] = &[
            ("inline SVG path", 60, 60),
            ("outer box-shadow", 196, 86),
            ("::after over yellow parent", 270, 60),
            ("group opacity 0.5 child", 380, 60),
            ("overflow:hidden clipped exterior", 530, 50),
            ("nested z-index 20 above sibling z-index 5", 50, 190),
            ("translated box origin (70,220)+10", 80, 230),
            ("translated box not double-shifted (155,250)", 155, 250),
            ("mixed radii square top-right (278,222)", 278, 222),
            ("mixed radii rounded top-left (202,222)", 202, 222),
        ];
        for &(label, x, y) in probes {
            let rp = ref_img.get_pixel(x, y).0;
            let sp = svg_img.get_pixel(x, y).0;
            assert!(
                (i16::from(rp[0]) - i16::from(sp[0])).abs() <= 6
                    && (i16::from(rp[1]) - i16::from(sp[1])).abs() <= 6
                    && (i16::from(rp[2]) - i16::from(sp[2])).abs() <= 6,
                "Social SVG mismatch at {label} ({x},{y}): ref={rp:?}, svg={sp:?}\nsvg={svg}"
            );
        }
    }

    #[test]
    fn social_svg_handles_feature_families_and_warns_on_raster_fallback() {
        if find_headless_browser().is_none() {
            return;
        }
        use base64::Engine as _;
        let mut red_buf = Vec::new();
        let mut red_img = image::RgbaImage::from_pixel(40, 20, image::Rgba([249, 45, 110, 255]));
        image::DynamicImage::ImageRgba8(red_img.clone())
            .write_to(&mut std::io::Cursor::new(&mut red_buf), image::ImageFormat::Png)
            .unwrap();
        let red_uri = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&red_buf)
        );
        // 10x10 solid blue PNG for object-fit:contain inside a 100x40 box (must leave left/right white padding).
        red_img = image::RgbaImage::from_pixel(10, 10, image::Rgba([37, 99, 235, 255]));
        let mut blue_buf = Vec::new();
        image::DynamicImage::ImageRgba8(red_img)
            .write_to(&mut std::io::Cursor::new(&mut blue_buf), image::ImageFormat::Png)
            .unwrap();
        let blue_uri = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&blue_buf)
        );

        let html = format!(
            r#"<!doctype html><html><head><meta charset="utf-8"></head><body>
                <div class="bg-img"></div>
                <div class="gray"></div>
                <img class="contain" src="{blue_uri}"/>
                <div class="lines"><span class="u">ONE</span><br>TWO</div>
                <div class="inset-sh"></div>
                <div class="side-borders"></div>
                <div class="flex-row"><div class="flex-hi"></div><div class="flex-lo"></div></div>
            </body></html>"#
        );
        let css = format!(
            r#"
            html,body{{margin:0;width:640px;height:480px;background:#ffffff;}}
            .bg-img{{position:absolute;left:20px;top:20px;width:80px;height:40px;background-image:url("{red_uri}");background-size:cover;}}
            .gray{{position:absolute;left:120px;top:20px;width:60px;height:60px;background:rgb(214,40,36);filter:grayscale(1);}}
            .contain{{position:absolute;left:200px;top:20px;width:100px;height:40px;object-fit:contain;}}
            @font-face{{font-family:"DesegnosProbeFont";src:url("data:font/ttf;base64,AAAA");}}
            .lines{{position:absolute;left:20px;top:100px;font:700 24px/32px sans-serif;color:#111827;}}
            .u{{text-decoration:underline;}}
            .inset-sh{{position:absolute;left:340px;top:20px;width:80px;height:60px;background:rgb(54,156,148);box-shadow:inset 15px 0 0 #171f52;}}
            .side-borders{{position:absolute;left:450px;top:20px;width:80px;height:60px;background:#9333ea;border-right:10px solid #2563eb;border-bottom:10px solid #eab308;box-sizing:border-box;}}
            .flex-row{{position:absolute;left:20px;top:220px;display:flex;}}
            .flex-hi{{width:80px;height:60px;background:#16a34a;z-index:5;}}
            .flex-lo{{width:80px;height:60px;margin-left:-40px;background:#db2777;}}
            "#
        );
        let empty_assets = std::collections::BTreeMap::new();
        let ref_png = capture_html_to_png(&CaptureInput {
            html: &html,
            css: &css,
            js: "",
            assets: &empty_assets,
            width: 640,
            height: 480,
            scale: 1.0,
        })
        .unwrap();
        let svg_bytes = capture_html_to_vector_svg(
            &CaptureInput {
                html: &html,
                css: &css,
                js: "",
                assets: &empty_assets,
                width: 640,
                height: 480,
                scale: 1.0,
            },
            "#ffffff",
        )
        .unwrap();
        let svg = std::str::from_utf8(&svg_bytes).unwrap();
        assert!(svg.contains(">ONE</text>") && svg.contains(">TWO</text>"), "multiline <br> must emit separate text runs: {svg}");
        assert!(svg.contains("text-decoration=\"underline\""), "underline must be preserved in SVG: {svg}");
        assert!(svg.contains("@font-face") && svg.contains("DesegnosProbeFont"), "@font-face must be embedded in SVG defs: {svg}");
        let svg_html = format!("<!doctype html><html><body style=\"margin:0;background:#ffffff\">{svg}</body></html>");
        let svg_png = capture_html_to_png(&CaptureInput {
            html: &svg_html,
            css: "",
            js: "",
            assets: &empty_assets,
            width: 640,
            height: 480,
            scale: 1.0,
        })
        .unwrap();

        let ref_img = image::load_from_memory(&ref_png).unwrap().to_rgba8();
        let svg_img = image::load_from_memory(&svg_png).unwrap().to_rgba8();
        let probes: &[(&str, u32, u32)] = &[
            ("data-URI background-image", 60, 40),
            ("filter:grayscale(1)", 150, 50),
            ("object-fit:contain center blue", 250, 40),
            ("object-fit:contain left padding white", 205, 40),
            ("inset box-shadow left edge", 347, 50),
            ("inset box-shadow interior fill", 390, 50),
            ("right-only blue border", 525, 40),
            ("bottom-only yellow border", 480, 75),
            ("unpositioned flex item z-index:5 overlap", 80, 250),
        ];
        for &(label, x, y) in probes {
            let rp = ref_img.get_pixel(x, y).0;
            let sp = svg_img.get_pixel(x, y).0;
            assert!(
                (i16::from(rp[0]) - i16::from(sp[0])).abs() <= 8
                    && (i16::from(rp[1]) - i16::from(sp[1])).abs() <= 8
                    && (i16::from(rp[2]) - i16::from(sp[2])).abs() <= 8,
                "Social SVG feature-family mismatch at {label} ({x},{y}): ref={rp:?}, svg={sp:?}\nsvg={svg}"
            );
        }

        // Unsupported multi-layer gradient must explicitly warn when falling back to raster SVG.
        let mut proj = desegnos_core::Project::untitled(
            "Fallback Warn".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SlideDeck,
        )
        .unwrap();
        let pid = proj.home_page_id;
        proj.pages[0].output = desegnos_core::OutputType::Image;
        proj.pages[0].sizes[0].width = 200;
        proj.pages[0].sizes[0].height = 200;
        proj.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: "<!doctype html><html><head></head><body><div class=\"multi\"></div></body></html>".into(),
                css: "html,body{margin:0;width:200px;height:200px;}.multi{width:200px;height:200px;background-image:linear-gradient(red,blue),linear-gradient(green,yellow);}".into(),
                js: String::new(),
            }
            .into(),
        ));
        let plan = desegnos_core::plan_export(&proj, &[pid], uuid::Uuid::new_v4()).unwrap();
        let (rendered, warnings) = render_static(&proj, &plan, false, true);
        assert!(
            warnings.iter().any(|w| w.contains("Embedded a raster image in SVG")),
            "expected explicit raster fallback warning, got: {warnings:?}"
        );
        let svg_name = plan.pages[0].companion_file.as_ref().unwrap();
        let fallback_svg = std::str::from_utf8(rendered.get(svg_name).unwrap()).unwrap();
        assert!(fallback_svg.contains("data:image/png;base64,"));
    }

    #[test]
    fn social_svg_matches_chromium_text_baseline_and_styled_underline_pixels() {
        if find_headless_browser().is_none() {
            return;
        }
        // 1. Plain underline + tight-clipped text (with real embedded @font-face TTF if present)
        // must export as pure vector SVG with exact post-font-load vertical ink bounds.
        let mut font_face_css = String::new();
        let mut font_family = "sans-serif";
        for candidate in [
            "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/noto/NotoSans-Bold.ttf",
            "/usr/share/fonts/liberation/LiberationSans-Bold.ttf",
        ] {
            if let Ok(bytes) = std::fs::read(candidate) {
                use base64::Engine as _;
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                font_face_css = format!(
                    "@font-face{{font-family:\"DesegnosOfflineTtf\";src:url(\"data:font/ttf;base64,{b64}\") format(\"truetype\");font-weight:700;}}"
                );
                font_family = "\"DesegnosOfflineTtf\", monospace";
                break;
            }
        }
        let html = r#"<!doctype html><html><head><meta charset="utf-8"></head><body>
            <div class="tight"><span class="u">HELLO gypq</span></div>
        </body></html>"#;
        let css = format!(
            r#"
            {font_face_css}
            html,body{{margin:0;width:480px;height:180px;background:#ffffff;}}
            .tight{{position:absolute;left:24px;top:30px;width:420px;height:74px;overflow:hidden;font:700 52px/70px {font_family};color:#1a4374;}}
            .u{{text-decoration:underline;}}
            "#
        );
        let empty_assets = std::collections::BTreeMap::new();
        let ref_png = capture_html_to_png(&CaptureInput {
            html,
            css: &css,
            js: "",
            assets: &empty_assets,
            width: 480,
            height: 180,
            scale: 1.0,
        })
        .unwrap();
        let svg_bytes = capture_html_to_vector_svg(
            &CaptureInput {
                html,
                css: &css,
                js: "",
                assets: &empty_assets,
                width: 480,
                height: 180,
                scale: 1.0,
            },
            "#ffffff",
        )
        .unwrap();
        let svg = std::str::from_utf8(&svg_bytes).unwrap();
        assert!(svg.contains("text-decoration=\"underline\""), "plain underline must stay vector: {svg}");
        let svg_html = format!("<!doctype html><html><body style=\"margin:0;background:#ffffff\">{svg}</body></html>");
        let svg_png = capture_html_to_png(&CaptureInput {
            html: &svg_html,
            css: "",
            js: "",
            assets: &empty_assets,
            width: 480,
            height: 180,
            scale: 1.0,
        })
        .unwrap();

        let ref_img = image::load_from_memory(&ref_png).unwrap().to_rgba8();
        let svg_img = image::load_from_memory(&svg_png).unwrap().to_rgba8();
        let ink_bounds = |img: &image::RgbaImage| -> (u32, u32) {
            let (mut ymin, mut ymax) = (u32::MAX, 0u32);
            for y in 0..img.height() {
                for x in 0..img.width() {
                    let p = img.get_pixel(x, y).0;
                    if p[0] < 100 && p[1] < 120 && p[2] > 80 {
                        ymin = ymin.min(y);
                        ymax = ymax.max(y);
                    }
                }
            }
            (ymin, ymax)
        };
        let (ry0, ry1) = ink_bounds(&ref_img);
        let (sy0, sy1) = ink_bounds(&svg_img);
        assert!(
            (ry0 as i32 - sy0 as i32).abs() <= 2 && (ry1 as i32 - sy1 as i32).abs() <= 2,
            "SVG text vertical bounds shifted after font load: ref=({ry0}..{ry1}), svg=({sy0}..{sy1})\nsvg={svg}"
        );

        // 2. Styled pink dashed offset underline must trigger explicit warned raster fallback
        // instead of silently dropping dash/offset/thickness.
        let mut proj = desegnos_core::Project::untitled(
            "Styled Underline".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SlideDeck,
        )
        .unwrap();
        let pid = proj.home_page_id;
        proj.pages[0].output = desegnos_core::OutputType::Image;
        proj.pages[0].sizes[0].width = 400;
        proj.pages[0].sizes[0].height = 120;
        proj.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: "<!doctype html><html><head></head><body><div class=\"u\"><span>STYLED</span></div></body></html>".into(),
                css: "html,body{margin:0;width:400px;height:120px;background:#ffffff;}.u{position:absolute;left:24px;top:24px;font:700 32px/44px sans-serif;color:#1a4374;text-decoration:underline dashed #e8297e 4px;text-underline-offset:8px;}".into(),
                js: String::new(),
            }
            .into(),
        ));
        let plan = desegnos_core::plan_export(&proj, &[pid], uuid::Uuid::new_v4()).unwrap();
        let (rendered, warnings) = render_static(&proj, &plan, false, true);
        assert!(
            warnings.iter().any(|w| w.contains("styled text-decoration")),
            "expected explicit warning for styled underline fallback, got: {warnings:?}"
        );
        let svg_name = plan.pages[0].companion_file.as_ref().unwrap();
        let fallback_svg = std::str::from_utf8(rendered.get(svg_name).unwrap()).unwrap();
        assert!(fallback_svg.contains("data:image/png;base64,"));
    }

    #[test]
    fn social_svg_preserves_letter_spacing_word_spacing_text_transform_and_warns_on_unmodeled_css() {
        if find_headless_browser().is_none() {
            return;
        }
        // 1. Supported typography fixture: letter-spacing:8px, word-spacing:16px, text-transform:uppercase/capitalize/lowercase,
        // and plain control stay pure vector SVG and match Chromium pixel ink bounds.
        let html = r#"<!doctype html><html><head><meta charset="utf-8"></head><body>
            <div class="spaced">Spacing test</div>
            <div class="upper">uppercase test</div>
            <div class="cap">hello world-wide</div>
            <div class="wspaced">word gap</div>
            <div class="plain">Plain vector control</div>
        </body></html>"#;
        let css = r#"
            html,body{margin:0;width:640px;height:360px;background:#ffffff;}
            .spaced{position:absolute;left:20px;top:20px;font:700 40px/48px monospace;letter-spacing:8px;color:#111827;}
            .upper{position:absolute;left:20px;top:85px;font:700 36px/44px monospace;text-transform:uppercase;color:#1d4ed8;}
            .cap{position:absolute;left:20px;top:145px;font:700 32px/40px monospace;text-transform:capitalize;color:#047857;}
            .wspaced{position:absolute;left:20px;top:205px;font:700 32px/40px monospace;word-spacing:24px;color:#7c3aed;}
            .plain{position:absolute;left:20px;top:265px;font:400 28px/36px sans-serif;color:#374151;}
        "#;
        let empty_assets = std::collections::BTreeMap::new();
        let ref_png = capture_html_to_png(&CaptureInput {
            html,
            css,
            js: "",
            assets: &empty_assets,
            width: 640,
            height: 360,
            scale: 1.0,
        })
        .unwrap();
        let svg_bytes = capture_html_to_vector_svg(
            &CaptureInput {
                html,
                css,
                js: "",
                assets: &empty_assets,
                width: 640,
                height: 360,
                scale: 1.0,
            },
            "#ffffff",
        )
        .unwrap();
        let svg = std::str::from_utf8(&svg_bytes).unwrap();
        assert!(!svg.contains("data:image/png;base64,"), "supported typography must stay pure vector: {svg}");
        assert!(svg.contains("letter-spacing=\"8px\""), "missing letter-spacing attribute: {svg}");
        assert!(svg.contains("word-spacing=\"24px\""), "missing word-spacing attribute: {svg}");
        assert!(svg.contains(">UPPERCASE TEST</text>"), "missing uppercase text-transform: {svg}");
        assert!(svg.contains(">hello World-Wide</text>"), "Selection.toString() must match Blink's exact painted capitalize run: {svg}");

        let svg_html = format!("<!doctype html><html><body style=\"margin:0;background:#ffffff\">{svg}</body></html>");
        let svg_png = capture_html_to_png(&CaptureInput {
            html: &svg_html,
            css: "",
            js: "",
            assets: &empty_assets,
            width: 640,
            height: 360,
            scale: 1.0,
        })
        .unwrap();
        let ref_img = image::load_from_memory(&ref_png).unwrap().to_rgba8();
        let svg_img = image::load_from_memory(&svg_png).unwrap().to_rgba8();

        let band_x_bounds = |img: &image::RgbaImage, y0: u32, y1: u32| -> (u32, u32, usize) {
            let (mut xmin, mut xmax, mut count) = (u32::MAX, 0u32, 0usize);
            for y in y0..y1 {
                for x in 0..img.width() {
                    let p = img.get_pixel(x, y).0;
                    if p[0] < 240 || p[1] < 240 || p[2] < 240 {
                        xmin = xmin.min(x);
                        xmax = xmax.max(x);
                        count += 1;
                    }
                }
            }
            (xmin, xmax, count)
        };
        for (label, y0, y1) in [
            ("letter-spacing:8px", 15, 75),
            ("text-transform:uppercase", 80, 138),
            ("text-transform:capitalize", 140, 195),
            ("word-spacing:24px", 200, 255),
            ("plain control", 260, 320),
        ] {
            let (rx0, rx1, rcnt) = band_x_bounds(&ref_img, y0, y1);
            let (sx0, sx1, scnt) = band_x_bounds(&svg_img, y0, y1);
            assert!(
                (rx0 as i32 - sx0 as i32).abs() <= 2 && (rx1 as i32 - sx1 as i32).abs() <= 2,
                "horizontal ink bounds mismatch on {label}: ref=({rx0}..{rx1}, {rcnt}px), svg=({sx0}..{sx1}, {scnt}px)\nsvg={svg}"
            );
            let diff_ratio = (rcnt as f64 - scnt as f64).abs() / (rcnt.max(1) as f64);
            assert!(
                diff_ratio <= 0.05,
                "ink pixel coverage mismatch on {label}: ref={rcnt}, svg={scnt}\nsvg={svg}"
            );
        }

        // 2. Unmodeled CSS features (text-shadow, dashed border, writing-mode, -webkit-text-stroke)
        // must explicitly warn and match browser pixels via raster-in-SVG fallback instead of silently dropping effects.
        for (name, extra_css, expected_reason) in [
            ("TextShadow", ".box{font:700 32px sans-serif;text-shadow:4px 4px 0 #ff0055;}", "text-shadow"),
            ("DashedBorder", ".box{width:120px;height:80px;border:4px dashed #2563eb;}", "border-style"),
            ("WritingMode", ".box{font:700 28px sans-serif;writing-mode:vertical-rl;}", "writing-mode"),
            ("TextStroke", ".box{font:700 36px sans-serif;-webkit-text-stroke:2px #e11d48;}", "-webkit-text-stroke"),
            ("InsetClip", ".box{width:120px;height:80px;background:#2563eb;clip-path:inset(10px 20px);}", "clip-path"),
            ("PxStopGrad", ".box{width:120px;height:80px;background:linear-gradient(90deg, #ff0055 10px, #2563eb 90px);}", "gradient"),
        ] {
            let mut proj = desegnos_core::Project::untitled(
                name.into(),
                desegnos_core::Appearance::Light,
                desegnos_core::CanvasTemplate::SlideDeck,
            )
            .unwrap();
            let pid = proj.home_page_id;
            proj.pages[0].output = desegnos_core::OutputType::Image;
            proj.pages[0].sizes[0].width = 240;
            proj.pages[0].sizes[0].height = 160;
            proj.pages[0].sizes[0].replace_file_code(Some(
                desegnos_core::PageCode {
                    html: "<!doctype html><html><head></head><body><div class=\"box\">TEST</div></body></html>".into(),
                    css: format!("html,body{{margin:0;width:240px;height:160px;background:#ffffff;}}{extra_css}"),
                    js: String::new(),
                }
                .into(),
            ));
            let plan = desegnos_core::plan_export(&proj, &[pid], uuid::Uuid::new_v4()).unwrap();
            let (rendered, warnings) = render_static(&proj, &plan, false, true);
            assert!(
                warnings.iter().any(|w| w.contains(expected_reason)),
                "{name}: expected warning mentioning {expected_reason}, got {warnings:?}"
            );
            let svg_name = plan.pages[0].companion_file.as_ref().unwrap();
            let fallback_svg = std::str::from_utf8(rendered.get(svg_name).unwrap()).unwrap();
            assert!(fallback_svg.contains("data:image/png;base64,"), "{name}: expected raster fallback SVG");
        }
    }

    #[test]
    fn social_svg_matches_browser_pixels_on_supported_controls_and_warns_on_unsupported_paint_combinations() {
        if find_headless_browser().is_none() {
            return;
        }
        // Build an asymmetric 80x56 RGBA PNG asset (translucent pink top-left, opaque blue bottom-right).
        let mut asym = image::RgbaImage::new(80, 56);
        for y in 0..56 {
            for x in 0..80 {
                asym.put_pixel(
                    x,
                    y,
                    if x < 48 && y < 34 {
                        image::Rgba([236, 72, 153, 140])
                    } else {
                        image::Rgba([37, 99, 235, 255])
                    },
                );
            }
        }
        let mut asym_png = Vec::new();
        {
            use image::ImageEncoder as _;
            image::codecs::png::PngEncoder::new(&mut asym_png)
                .write_image(asym.as_raw(), 80, 56, image::ExtendedColorType::Rgba8)
                .unwrap();
        }
        use base64::Engine as _;
        let asym_uri = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&asym_png)
        );

        // 1. Supported positive contract:
        // - text-transform: capitalize on `hyphen-words <span>punctuation</span>` and `foo<span>bar</span>`
        // - auto-kerning + plain/positive/negative word-spacing on DejaVu Serif
        // - placed <img> with asymmetric 80x56 RGBA PNG
        // - axis-aligned polygon(...) and circle(...) clip-paths on translucent linear gradient
        let html = format!(
            r#"<!doctype html><html><head><meta charset="utf-8"></head><body>
                <div class="cap-span">hyphen-words <span>punctuation</span></div>
                <div class="cap-join">foo<span>bar</span> "quoted"</div>
                <div class="kern-auto">AVAVA ToBy AWAY</div>
                <div class="ws-pos">word spacing plus</div>
                <div class="ws-neg">word spacing minus</div>
                <img class="placed-img" src="{asym_uri}" alt="">
                <div class="axis-poly"></div>
                <div class="circle-clip"></div>
            </body></html>"#
        );
        let css = r#"
            html,body{margin:0;width:820px;height:520px;overflow:hidden;background:#ffffff;}
            .cap-span{position:absolute;left:24px;top:18px;font:400 34px/42px "DejaVu Sans", sans-serif;text-transform:capitalize;color:#111827;}
            .cap-join{position:absolute;left:24px;top:68px;font:400 30px/38px "DejaVu Sans", sans-serif;text-transform:capitalize;color:#1e3a8a;}
            .kern-auto{position:absolute;left:24px;top:116px;font:400 54px/64px "DejaVu Serif", serif;font-kerning:auto;color:#1f2937;}
            .ws-pos{position:absolute;left:24px;top:194px;font:400 30px/38px "DejaVu Serif", serif;word-spacing:18px;color:#065f46;}
            .ws-neg{position:absolute;left:24px;top:240px;font:400 30px/38px "DejaVu Serif", serif;word-spacing:-4px;color:#7c2d12;}
            .placed-img{position:absolute;left:24px;top:300px;width:160px;height:112px;display:block;}
            .axis-poly{position:absolute;left:230px;top:300px;width:220px;height:140px;background:linear-gradient(135deg, rgba(236,72,153,0.75), rgba(37,99,235,0.65));clip-path:polygon(0% 0%, 100% 0%, 100% 65%, 45% 65%, 45% 100%, 0% 100%);}
            .circle-clip{position:absolute;left:500px;top:300px;width:140px;height:140px;background:linear-gradient(90deg, rgba(16,185,129,0.8), rgba(59,130,246,0.75));clip-path:circle(50% at 50% 50%);}
        "#;
        let empty_assets = BTreeMap::new();
        let ref_png = capture_html_to_png(&CaptureInput {
            html: &html,
            css,
            js: "",
            assets: &empty_assets,
            width: 820,
            height: 520,
            scale: 1.0,
        })
        .unwrap();
        let svg_bytes = capture_html_to_vector_svg(
            &CaptureInput {
                html: &html,
                css,
                js: "",
                assets: &empty_assets,
                width: 820,
                height: 520,
                scale: 1.0,
            },
            "#ffffff",
        )
        .unwrap();
        let svg = std::str::from_utf8(&svg_bytes).unwrap();
        assert!(
            !svg.contains("data:image/png;base64,iVBOR") || svg.contains("<image "),
            "supported art must stay vector SVG with <image>/<text>/<path>: {svg}"
        );
        assert!(svg.contains("<text "), "expected vector <text> elements: {svg}");
        assert!(svg.contains(">Hyphen-Words</text>"), "expected Blink capitalize text run: {svg}");
        assert!(svg.contains(">Punctuation</text>"), "expected capitalized child span text run: {svg}");
        assert!(!svg.contains(">Bar</text>") && svg.contains(">bar</text>"), "inline foo<span>bar</span> must not capitalize mid-word span: {svg}");

        let svg_html = format!(
            "<!doctype html><html><body style=\"margin:0;overflow:hidden;background:#ffffff\"><div style=\"width:820px;height:520px;overflow:hidden\">{svg}</div></body></html>"
        );
        let svg_png = capture_html_to_png(&CaptureInput {
            html: &svg_html,
            css: "",
            js: "",
            assets: &empty_assets,
            width: 820,
            height: 520,
            scale: 1.0,
        })
        .unwrap();
        let ref_img = image::load_from_memory(&ref_png).unwrap().to_rgba8();
        let svg_img = image::load_from_memory(&svg_png).unwrap().to_rgba8();
        let mut mismatch_gt2 = 0usize;
        let mut max_step = 0u8;
        for (p1, p2) in ref_img.pixels().zip(svg_img.pixels()) {
            let step = (0..4)
                .map(|i| p1.0[i].abs_diff(p2.0[i]))
                .max()
                .unwrap_or(0);
            max_step = max_step.max(step);
            if step > 2 {
                mismatch_gt2 += 1;
            }
        }
        assert!(
            mismatch_gt2 <= 40,
            "supported vector SVG diverged from browser PNG: {mismatch_gt2} px >2 channel steps (max step {max_step})"
        );

        // 2. Unsupported paint combinations from Comment #25 MUST trigger warned exact raster fallback:
        // - spaced uppercased inline ::after
        // - font-kerning: none on AVAVA ToBy AWAY (64px DejaVu Serif)
        // - asymmetric 80x56 RGBA URL asset in 300x150 box with background-size: auto (repeat and no-repeat)
        // - slanted polygon(...) clipping a translucent linear gradient
        let cases = [
            (
                "PseudoAfterText",
                "<div class=\"tag\">HERO</div>",
                ".tag{position:absolute;left:24px;top:24px;font:700 32px sans-serif;color:#111827;}.tag::after{content:\"BADGE\";margin-left:12px;letter-spacing:6px;text-transform:uppercase;color:#e11d48;}",
                "pseudo-element text",
            ),
            (
                "FontKerningNone",
                "<div class=\"k\">AVAVA ToBy AWAY</div>",
                ".k{position:absolute;left:20px;top:20px;font:400 64px/74px \"DejaVu Serif\", serif;font-kerning:none;color:#111827;}",
                "font-kerning",
            ),
            (
                "BgAutoRepeat",
                "<div class=\"bg\"></div>",
                &format!(".bg{{position:absolute;left:20px;top:10px;width:300px;height:150px;background-image:url(\"{asym_uri}\");background-size:auto;background-position:0% 0%;background-repeat:repeat;}}"),
                "background-size",
            ),
            (
                "BgAutoNoRepeat",
                "<div class=\"bg\"></div>",
                &format!(".bg{{position:absolute;left:20px;top:10px;width:300px;height:150px;background-image:url(\"{asym_uri}\");background-size:auto;background-position:0% 0%;background-repeat:no-repeat;}}"),
                "background-size",
            ),
            (
                "SlantedPolygonClip",
                "<div class=\"poly\"></div>",
                ".poly{position:absolute;left:20px;top:10px;width:280px;height:140px;background:linear-gradient(125deg, rgba(236,72,153,0.72), rgba(37,99,235,0.68));clip-path:polygon(12% 0%, 100% 8%, 84% 100%, 0% 90%);}",
                "clip-path (polygon(",
            ),
        ];
        for (name, body_html, extra_css, expected_reason) in cases {
            let mut proj = desegnos_core::Project::untitled(
                name.into(),
                desegnos_core::Appearance::Light,
                desegnos_core::CanvasTemplate::SlideDeck,
            )
            .unwrap();
            let pid = proj.home_page_id;
            proj.pages[0].output = desegnos_core::OutputType::Image;
            proj.pages[0].sizes[0].width = 640;
            proj.pages[0].sizes[0].height = 180;
            proj.pages[0].sizes[0].replace_file_code(Some(
                desegnos_core::PageCode {
                    html: format!("<!doctype html><html><head></head><body>{body_html}</body></html>"),
                    css: format!("html,body{{margin:0;width:640px;height:180px;overflow:hidden;background:#ffffff;}}{extra_css}"),
                    js: String::new(),
                }
                .into(),
            ));
            let plan = desegnos_core::plan_export(&proj, &[pid], uuid::Uuid::new_v4()).unwrap();
            let (rendered, warnings) = render_static(&proj, &plan, false, true);
            assert!(
                warnings.iter().any(|w| w.contains(expected_reason)),
                "{name}: expected warning mentioning `{expected_reason}`, got {warnings:?}"
            );
            let png_name = &plan.pages[0].file;
            let svg_name = plan.pages[0].companion_file.as_ref().unwrap();
            let exported_png = rendered.get(png_name).unwrap();
            let exported_svg = std::str::from_utf8(rendered.get(svg_name).unwrap()).unwrap();
            assert!(
                exported_svg.contains("data:image/png;base64,"),
                "{name}: unsupported paint combination must use exact raster-in-SVG fallback"
            );
            let svg_wrap = format!(
                "<!doctype html><html><body style=\"margin:0;overflow:hidden;background:#ffffff\">{exported_svg}</body></html>"
            );
            let svg_rendered_png = capture_html_to_png(&CaptureInput {
                html: &svg_wrap,
                css: "",
                js: "",
                assets: &empty_assets,
                width: 640,
                height: 180,
                scale: 1.0,
            })
            .unwrap();
            let a = image::load_from_memory(exported_png).unwrap().to_rgba8();
            let b = image::load_from_memory(&svg_rendered_png).unwrap().to_rgba8();
            assert_eq!(a.as_raw(), b.as_raw(), "{name}: raster fallback SVG must be pixel-identical to PNG");
        }
    }

    #[test]
    fn social_svg_matches_browser_pixels_across_background_and_object_crop_alignments_and_warns_on_arbitrary_offset() {
        if find_headless_browser().is_none() {
            return;
        }
        use base64::Engine as _;
        use image::ImageEncoder as _;

        // Asymmetric wide 80x56 RGBA asset (4 distinct quadrants: translucent pink, emerald, amber, opaque blue).
        let make_quadrant_uri = |w: u32, h: u32| -> String {
            let mut im = image::RgbaImage::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let px = match (x < w / 2, y < h / 2) {
                        (true, true) => image::Rgba([249, 45, 110, 130]),
                        (false, true) => image::Rgba([16, 185, 129, 210]),
                        (true, false) => image::Rgba([245, 158, 11, 230]),
                        (false, false) => image::Rgba([34, 109, 221, 255]),
                    };
                    im.put_pixel(x, y, px);
                }
            }
            let mut png = Vec::new();
            image::codecs::png::PngEncoder::new(&mut png)
                .write_image(im.as_raw(), w, h, image::ExtendedColorType::Rgba8)
                .unwrap();
            format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&png)
            )
        };
        let wide_uri = make_quadrant_uri(80, 56);
        let tall_uri = make_quadrant_uri(56, 96);

        // 1080x1080 Social Image layout exercising:
        // - wide 80x56 in 300x150 box (aspect 1.428 in 2.0 box: crops vertically on cover, pads horizontally on contain)
        //   at default (omitted -> 0% 0%), 50% 50% (center), and 100% 100% (bottom right), both cover & contain
        // - tall 56x96 in 200x160 box (aspect 0.583 in 1.25 box) + wide 80x56 in tall 140x240 box (crops horizontally on cover, pads vertically on contain)
        // - rounded border-radius: 24px + axis-aligned clip-path: circle(50% at 50% 50%)
        // - <img> object-fit: cover & contain at 0% 0% and 100% 100%
        let html = format!(
            r#"<!doctype html><html><head><meta charset="utf-8"></head><body>
                <div class="b cov-tl"></div>
                <div class="b cov-c"></div>
                <div class="b cov-br"></div>
                <div class="b con-tl"></div>
                <div class="b con-c"></div>
                <div class="b con-br"></div>
                <div class="tall cov-h-tl"></div>
                <div class="tall cov-h-br"></div>
                <div class="tall con-v-tl"></div>
                <div class="tall con-v-br"></div>
                <div class="rounded-cov-tl"></div>
                <div class="clipped-cov-br"></div>
                <img class="img-cov-tl" src="{tall_uri}" alt="">
                <img class="img-con-br" src="{wide_uri}" alt="">
            </body></html>"#
        );
        let css = format!(
            r#"
            html,body{{margin:0;width:1080px;height:1080px;overflow:hidden;background:#ffffff;}}
            .b{{position:absolute;width:300px;height:150px;background-image:url("{wide_uri}");background-repeat:no-repeat;}}
            .cov-tl{{left:40px;top:30px;background-size:cover;}}
            .cov-c{{left:380px;top:30px;background-size:cover;background-position:center;}}
            .cov-br{{left:720px;top:30px;background-size:cover;background-position:100% 100%;}}
            .con-tl{{left:40px;top:210px;background-size:contain;background-position:0% 0%;}}
            .con-c{{left:380px;top:210px;background-size:contain;background-position:50% 50%;}}
            .con-br{{left:720px;top:210px;background-size:contain;background-position:right bottom;}}
            .tall{{position:absolute;width:140px;height:240px;background-image:url("{wide_uri}");background-repeat:no-repeat;}}
            .cov-h-tl{{left:40px;top:390px;background-size:cover;background-position:left top;}}
            .cov-h-br{{left:210px;top:390px;background-size:cover;background-position:right bottom;}}
            .con-v-tl{{left:380px;top:390px;background-size:contain;background-position:0% 0%;}}
            .con-v-br{{left:550px;top:390px;background-size:contain;background-position:100% 100%;}}
            .rounded-cov-tl{{position:absolute;left:40px;top:670px;width:300px;height:150px;border-radius:28px;background-image:url("{wide_uri}");background-size:cover;background-repeat:no-repeat;background-position:0% 0%;}}
            .clipped-cov-br{{position:absolute;left:380px;top:670px;width:160px;height:160px;clip-path:circle(50% at 50% 50%);background-image:url("{tall_uri}");background-size:cover;background-repeat:no-repeat;background-position:100% 100%;}}
            .img-cov-tl{{position:absolute;left:720px;top:390px;width:300px;height:150px;object-fit:cover;object-position:0% 0%;border-radius:20px;}}
            .img-con-br{{position:absolute;left:720px;top:670px;width:300px;height:150px;object-fit:contain;object-position:100% 100%;}}
            "#
        );
        let empty_assets = BTreeMap::new();
        let ref_png = capture_html_to_png(&CaptureInput {
            html: &html,
            css: &css,
            js: "",
            assets: &empty_assets,
            width: 1080,
            height: 1080,
            scale: 1.0,
        })
        .unwrap();
        let svg_bytes = capture_html_to_vector_svg(
            &CaptureInput {
                html: &html,
                css: &css,
                js: "",
                assets: &empty_assets,
                width: 1080,
                height: 1080,
                scale: 1.0,
            },
            "#ffffff",
        )
        .unwrap();
        let svg = std::str::from_utf8(&svg_bytes).unwrap();
        assert!(svg.contains("<clipPath "), "missing clipPath for cover boxes: {svg}");
        assert!(svg.contains("<image "), "missing vector image elements: {svg}");

        let svg_wrap = format!(
            "<!doctype html><html><body style=\"margin:0;overflow:hidden;background:#ffffff\"><div style=\"width:1080px;height:1080px;overflow:hidden\">{svg}</div></body></html>"
        );
        let svg_png = capture_html_to_png(&CaptureInput {
            html: &svg_wrap,
            css: "",
            js: "",
            assets: &empty_assets,
            width: 1080,
            height: 1080,
            scale: 1.0,
        })
        .unwrap();
        let ref_img = image::load_from_memory(&ref_png).unwrap().to_rgba8();
        let svg_img = image::load_from_memory(&svg_png).unwrap().to_rgba8();
        let mut mismatch_gt2 = 0usize;
        let mut max_step = 0u8;
        for (p1, p2) in ref_img.pixels().zip(svg_img.pixels()) {
            let step = (0..4)
                .map(|i| p1.0[i].abs_diff(p2.0[i]))
                .max()
                .unwrap_or(0);
            max_step = max_step.max(step);
            if step > 2 {
                mismatch_gt2 += 1;
            }
        }
        assert!(
            mismatch_gt2 <= 30,
            "1080x1080 image crop alignments diverged from browser PNG: {mismatch_gt2} px >2 channel steps (max step {max_step})"
        );

        // Non-cardinal offset (e.g. `background-position: 25% 75%` or `12px 20px`) MUST warn with `background-position` and use exact raster fallback!
        let mut proj = desegnos_core::Project::untitled(
            "ArbitraryBgOffset".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SlideDeck,
        )
        .unwrap();
        let pid = proj.home_page_id;
        proj.pages[0].output = desegnos_core::OutputType::Image;
        proj.pages[0].sizes[0].width = 360;
        proj.pages[0].sizes[0].height = 200;
        proj.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: "<!doctype html><html><head></head><body><div class=\"crop\"></div></body></html>".into(),
                css: format!("html,body{{margin:0;width:360px;height:200px;background:#ffffff;}}.crop{{position:absolute;left:20px;top:20px;width:300px;height:150px;background-image:url(\"{wide_uri}\");background-size:cover;background-repeat:no-repeat;background-position:25% 75%;}}"),
                js: String::new(),
            }
            .into(),
        ));
        let plan = desegnos_core::plan_export(&proj, &[pid], uuid::Uuid::new_v4()).unwrap();
        let (rendered, warnings) = render_static(&proj, &plan, false, true);
        assert!(
            warnings.iter().any(|w| w.contains("background-position")),
            "expected warning mentioning background-position, got {warnings:?}"
        );
        let svg_name = plan.pages[0].companion_file.as_ref().unwrap();
        let fallback_svg = std::str::from_utf8(rendered.get(svg_name).unwrap()).unwrap();
        assert!(fallback_svg.contains("data:image/png;base64,"));
    }

    #[test]
    fn social_svg_warns_and_embeds_exact_png_for_nontranslational_css_geometry() {
        if find_headless_browser().is_none() {
            return;
        }
        use base64::Engine as _;

        let mut project = desegnos_core::Project::untitled(
            "SocialTransformParity".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SocialImage,
        )
        .unwrap();
        let pid = project.home_page_id;
        let page = &mut project.pages[0];
        page.background = "transparent".into();
        page.sizes[0].width = 460;
        page.sizes[0].height = 300;
        let base = concat!(
            "html,body{margin:0;background:transparent}",
            "#group{position:absolute;left:85px;top:75px;width:250px;height:140px}",
            "#child{position:absolute;left:40px;top:25px;width:170px;height:90px;background:#146fde}",
        );
        for (extra_css, reason) in [
            ("#group{transform:rotate(25deg)}", Some("CSS transform other than translation")),
            ("#group{transform:skewX(25deg)}", Some("CSS transform other than translation")),
            ("#child{border-radius:45%;transform:rotate(45deg)}", Some("CSS transform other than translation")),
            ("#child{transform:scale(.55,1.18)}", Some("CSS transform other than translation")),
            ("#child{rotate:45deg}", Some("CSS rotation or scale")),
            ("body{scale:.8}", Some("CSS rotation or scale")),
            ("html{zoom:1.15}", Some("zoom")),
            ("#child::after{position:absolute;content:'';width:32px;height:24px;background:red;translate:23px 17px}", Some("individual translate on pseudo-element")),
            ("body{clip-path:circle(30%)}", Some("on document root")),
            ("#group{transform:translate(32px,18px)}", None),
            ("#group{translate:32px 18px}", None),
        ] {
            project.pages[0].sizes[0].replace_file_code(Some(
                desegnos_core::PageCode {
                    html: r#"<div id="group"><div id="child"></div></div>"#.into(),
                    css: format!("{base}{extra_css}"),
                    js: String::new(),
                }
                .into(),
            ));
            let plan = desegnos_core::plan_export(&project, &[pid], uuid::Uuid::new_v4()).unwrap();
            let (files, warnings) = render_static(&project, &plan, false, true);
            let entry = &plan.pages[0];
            let png = files.get(&entry.file).unwrap();
            let svg =
                std::str::from_utf8(files.get(entry.companion_file.as_ref().unwrap()).unwrap())
                    .unwrap();
            if let Some(reason) = reason {
                assert!(warnings.iter().any(|w| w.contains(reason)), "{extra_css}: {warnings:?}");
                let embedded = svg
                    .split_once("data:image/png;base64,")
                    .and_then(|(_, tail)| tail.split_once('"'))
                    .expect("fallback embeds the rendered PNG")
                    .0;
                assert_eq!(
                    base64::engine::general_purpose::STANDARD
                        .decode(embedded)
                        .unwrap()
                        .as_slice(),
                    png.as_slice(),
                    "{extra_css}: SVG should contain the exact exported PNG"
                );
            } else {
                assert!(warnings.is_empty(), "{extra_css}: {warnings:?}");
                assert!(svg.contains("<rect") && !svg.contains("<image"), "{extra_css}: translation should remain vector");
            }
        }
    }

    #[test]
    fn social_svg_matches_browser_for_translated_text_and_clipped_groups() {
        if find_headless_browser().is_none() {
            return;
        }
        let html = r##"
          <div id="badge">Hello <span>world</span><br>again</div>
          <div id="center">Centered</div>
          <div id="clip"><div class="content"></div></div>
          <div id="poly"><div class="content"></div></div>
          <svg id="icon" width="42" height="32" viewBox="0 0 42 32" transform="translate(32 18)">
            <g transform="translate(4 3)"><path d="M0 0h32v23H0z" fill="#146fde"/></g>
          </svg>
        "##;
        let css = r#"
          html,body{margin:0;background:transparent}
          body{position:relative;width:480px;height:440px}
          #badge,#center{position:absolute;background:#f5d044;padding:12px;color:#20294a;font:32px/42px monospace}
          #badge{left:40px;top:40px;width:222px;transform:translate(32px,18px)}
          #center{left:50%;top:50%;width:190px;transform:translate(-50%,-50%)}
          #clip,#poly{position:absolute;top:285px;width:160px;height:120px}
          #clip{left:40px;clip-path:ellipse(50% 40% at 50% 50%)}
          #poly{left:250px;clip-path:polygon(0 0,100% 0,100% 50%,50% 50%,50% 100%,0 100%)}
          .content{position:absolute;inset:0;background:#146fde}
          #icon{position:absolute;left:338px;top:40px}
        "#;
        let assets = BTreeMap::new();
        let input = CaptureInput {
            html,
            css,
            js: "",
            assets: &assets,
            width: 480,
            height: 440,
            scale: 1.0,
        };
        let png = capture_html_to_png(&input).unwrap();
        let svg = capture_html_to_vector_svg(&input, "transparent").unwrap();
        let markup = std::str::from_utf8(&svg).unwrap();
        assert!(markup.contains("<text") && !markup.contains("<image"));
        let rendered = capture_html_to_png(&CaptureInput {
            html: &format!("<body style='margin:0'>{markup}</body>"),
            css: "",
            ..input
        }).unwrap();
        let reference = image::load_from_memory(&png).unwrap().to_rgba8();
        let actual = image::load_from_memory(&rendered).unwrap().to_rgba8();
        for (x,y,alpha) in [(43,288,0), (120,345,255), (395,390,0), (270,390,255), (375,62,255), (410,82,0)] {
            assert_eq!(reference.get_pixel(x,y)[3], alpha, "reference ({x},{y})");
            assert_eq!(actual.get_pixel(x,y), reference.get_pixel(x,y), "SVG ({x},{y})");
        }
        let paint_error = |x0, y0, x1, y1| {
            (y0..y1)
                .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    reference.get_pixel(x, y).0.iter()
                        .zip(actual.get_pixel(x, y).0)
                        .any(|(a, b)| a.abs_diff(b) > 2)
                })
                .count()
        };
        assert_eq!(paint_error(32, 38, 325, 270), 0, "translated text or badge paint drifted: {markup}");
        assert_eq!(paint_error(250, 285, 410, 405), 0, "polygon-clipped child paint drifted");
    }

    #[test]
    fn social_svg_preserves_transparent_padding_and_box_models_for_background_and_img_crops() {
        if find_headless_browser().is_none() {
            return;
        }
        use base64::Engine as _;
        use image::ImageEncoder as _;

        let make_quadrant_uri = |w: u32, h: u32| -> String {
            let mut im = image::RgbaImage::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let px = match (x < w / 2, y < h / 2) {
                        (true, true) => image::Rgba([249, 45, 110, 130]),
                        (false, true) => image::Rgba([16, 185, 129, 210]),
                        (true, false) => image::Rgba([245, 158, 11, 230]),
                        (false, false) => image::Rgba([34, 109, 221, 255]),
                    };
                    im.put_pixel(x, y, px);
                }
            }
            let mut png = Vec::new();
            image::codecs::png::PngEncoder::new(&mut png)
                .write_image(im.as_raw(), w, h, image::ExtendedColorType::Rgba8)
                .unwrap();
            format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&png)
            )
        };
        let wide_uri = make_quadrant_uri(80, 56);
        let tall_uri = make_quadrant_uri(56, 96);

        // Transparent 1080x1080 artboard exercising:
        // - Exact Comment #33 Repro 1 at (40,535): 300x150 box, `padding:20px; box-sizing:border-box; background-origin:content-box; background-clip:content-box; background-size:cover; background-position:0% 0%`
        //   -> pixel (45,545) MUST stay [0,0,0,0]!
        // - Exact Comment #33 Repro 2 at (370,535): 250x130 `<img>`, `object-fit:cover; object-position:right bottom; padding:20px; box-sizing:border-box`
        //   -> pixel (375,540) MUST stay [0,0,0,0]!
        // - Borders + padding + border-radius across `cover` and `contain` and `background-origin` / `background-clip` (`content-box`, `padding-box`, `border-box`) + `<img>` `contain`/`cover`/`fill`
        let html = format!(
            r#"<!doctype html><html><head><meta charset="utf-8"></head><body>
                <div class="codex-bg-pad"></div>
                <img class="codex-img-pad" src="{wide_uri}" alt="">
                <div class="bdr-cnt-contain"></div>
                <div class="pad-orig-cnt-clip"></div>
                <div class="bdr-orig-pad-clip"></div>
                <img class="img-bdr-contain" src="{tall_uri}" alt="">
                <img class="img-round-cover" src="{tall_uri}" alt="">
                <img class="img-pad-fill" src="{wide_uri}" alt="">
            </body></html>"#
        );
        let css = format!(
            r#"
            html,body{{margin:0;width:1080px;height:1080px;overflow:hidden;background:transparent;}}
            .codex-bg-pad{{position:absolute;left:40px;top:535px;width:300px;height:150px;padding:20px;box-sizing:border-box;background-image:url("{wide_uri}");background-size:cover;background-repeat:no-repeat;background-position:0% 0%;background-origin:content-box;background-clip:content-box;}}
            .codex-img-pad{{position:absolute;left:370px;top:535px;width:250px;height:130px;padding:20px;box-sizing:border-box;object-fit:cover;object-position:right bottom;}}
            .bdr-cnt-contain{{position:absolute;left:660px;top:535px;width:320px;height:160px;padding:18px;border:6px solid #1e293b;border-radius:20px;box-sizing:border-box;background-image:url("{wide_uri}");background-size:contain;background-repeat:no-repeat;background-position:100% 100%;background-origin:content-box;background-clip:content-box;}}
            .pad-orig-cnt-clip{{position:absolute;left:40px;top:40px;width:300px;height:150px;padding:18px;border:6px solid #0f172a;border-radius:18px;box-sizing:border-box;background-image:url("{wide_uri}");background-size:cover;background-repeat:no-repeat;background-position:50% 50%;background-origin:padding-box;background-clip:content-box;}}
            .bdr-orig-pad-clip{{position:absolute;left:380px;top:40px;width:300px;height:150px;padding:18px;border:6px solid #0f172a;border-radius:18px;box-sizing:border-box;background-image:url("{tall_uri}");background-size:cover;background-repeat:no-repeat;background-position:0% 0%;background-origin:border-box;background-clip:padding-box;}}
            .img-bdr-contain{{position:absolute;left:720px;top:40px;width:260px;height:150px;padding:16px;border:6px solid #0f172a;border-radius:18px;box-sizing:border-box;object-fit:contain;object-position:0% 0%;}}
            .img-round-cover{{position:absolute;left:40px;top:240px;width:260px;height:150px;padding:18px;border:6px solid #0f172a;border-radius:32px;box-sizing:border-box;object-fit:cover;object-position:50% 50%;}}
            .img-pad-fill{{position:absolute;left:380px;top:240px;width:260px;height:150px;padding:20px;box-sizing:border-box;object-fit:fill;}}
            "#
        );

        let mut proj = desegnos_core::Project::untitled(
            "TransparentImagePaddingParity".into(),
            desegnos_core::Appearance::Light,
            desegnos_core::CanvasTemplate::SlideDeck,
        )
        .unwrap();
        let pid = proj.home_page_id;
        proj.pages[0].output = desegnos_core::OutputType::Image;
        proj.pages[0].background = "transparent".into();
        proj.pages[0].sizes[0].width = 1080;
        proj.pages[0].sizes[0].height = 1080;
        proj.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: html.clone(),
                css: css.clone(),
                js: String::new(),
            }
            .into(),
        ));
        let plan = desegnos_core::plan_export(&proj, &[pid], uuid::Uuid::new_v4()).unwrap();
        let (rendered, warnings) = render_static(&proj, &plan, false, true);
        assert!(
            warnings.is_empty(),
            "supported padded/clipped image boxes must export as vector SVG with zero warnings: {warnings:?}"
        );
        let png_bytes = rendered.get(&plan.pages[0].file).unwrap();
        let svg_name = plan.pages[0].companion_file.as_ref().unwrap();
        let svg_text = std::str::from_utf8(rendered.get(svg_name).unwrap()).unwrap();
        assert!(
            !svg_text.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1080\" height=\"1080\" viewBox=\"0 0 1080 1080\"><image x=\"0\" y=\"0\" width=\"1080\" height=\"1080\""),
            "must be pure vector SVG, not full-artboard raster fallback"
        );

        let empty_assets = BTreeMap::new();
        let svg_wrap = format!(
            "<!doctype html><html><body style=\"margin:0;overflow:hidden;background:transparent\"><div style=\"width:1080px;height:1080px;overflow:hidden\">{svg_text}</div></body></html>"
        );
        let svg_png = capture_html_to_png(&CaptureInput {
            html: &svg_wrap,
            css: "",
            js: "",
            assets: &empty_assets,
            width: 1080,
            height: 1080,
            scale: 1.0,
        })
        .unwrap();
        let ref_img = image::load_from_memory(png_bytes).unwrap().to_rgba8();
        let svg_img = image::load_from_memory(&svg_png).unwrap().to_rgba8();
        assert_eq!(
            ref_img.get_pixel(45, 545).0,
            [0, 0, 0, 0],
            "PNG padding at (45,545) must be transparent"
        );
        assert_eq!(
            svg_img.get_pixel(45, 545).0,
            [0, 0, 0, 0],
            "SVG padding at (45,545) must stay transparent [0,0,0,0]"
        );
        assert_eq!(
            ref_img.get_pixel(375, 540).0,
            [0, 0, 0, 0],
            "PNG <img> padding at (375,540) must be transparent"
        );
        assert_eq!(
            svg_img.get_pixel(375, 540).0,
            [0, 0, 0, 0],
            "SVG <img> padding at (375,540) must stay transparent [0,0,0,0]"
        );
        let mut mismatch_gt2 = 0usize;
        let mut max_step = 0u8;
        for (p1, p2) in ref_img.pixels().zip(svg_img.pixels()) {
            let step = (0..4)
                .map(|i| p1.0[i].abs_diff(p2.0[i]))
                .max()
                .unwrap_or(0);
            max_step = max_step.max(step);
            if step > 2 {
                mismatch_gt2 += 1;
            }
        }
        assert!(
            mismatch_gt2 <= 20,
            "padded/bordered/clipped image boxes diverged from transparent PNG: {mismatch_gt2} px >2 channel steps (max step {max_step})"
        );

        // Part B: Unequal + oversized non-overlapping outer/inner border-radius combinations that STAY vector (0 warnings, <= 10 px >2 steps):
        // - unequal non-overlapping radii on border-box (`8px 24px 48px 16px`)
        // - oversized pill radius (`999px` on 300x150 -> `f = 150/1998`)
        // - unequal radii + border + padding where inner radii fit inside content-box (`12px 24px 36px 20px; border:4px; padding:10px`) on both `background-clip:content-box` and `<img>`
        let vec_radii_html = format!(
            r#"<!doctype html><html><head><meta charset="utf-8"></head><body>
                <div class="c1"></div>
                <div class="c2"></div>
                <div class="c5"></div>
                <img class="c6" src="{wide_uri}" alt="">
            </body></html>"#
        );
        let vec_radii_css = format!(
            r#"
            html,body{{margin:0;width:1080px;height:520px;overflow:hidden;background:transparent;}}
            .c1{{position:absolute;left:40px;top:30px;width:300px;height:150px;border-radius:8px 24px 48px 16px;background-image:url("{wide_uri}");background-size:cover;background-repeat:no-repeat;}}
            .c2{{position:absolute;left:380px;top:30px;width:300px;height:150px;border-radius:999px;background-image:url("{wide_uri}");background-size:cover;background-repeat:no-repeat;}}
            .c5{{position:absolute;left:40px;top:240px;width:300px;height:150px;box-sizing:border-box;border:4px solid #0f172a;padding:10px;border-radius:12px 24px 36px 20px;background-image:url("{wide_uri}");background-size:cover;background-repeat:no-repeat;background-origin:content-box;background-clip:content-box;}}
            .c6{{position:absolute;left:380px;top:240px;width:280px;height:150px;box-sizing:border-box;border:4px solid #0f172a;padding:10px;border-radius:12px 24px 36px 20px;object-fit:cover;}}
            "#
        );
        proj.pages[0].sizes[0].width = 1080;
        proj.pages[0].sizes[0].height = 520;
        proj.pages[0].sizes[0].replace_file_code(Some(
            desegnos_core::PageCode {
                html: vec_radii_html,
                css: vec_radii_css,
                js: String::new(),
            }
            .into(),
        ));
        let plan_b = desegnos_core::plan_export(&proj, &[pid], uuid::Uuid::new_v4()).unwrap();
        let (rendered_b, warnings_b) = render_static(&proj, &plan_b, false, true);
        assert!(
            warnings_b.is_empty(),
            "non-overlapping unequal/oversized rounded image boxes must stay vector with zero warnings: {warnings_b:?}"
        );
        let png_b = rendered_b.get(&plan_b.pages[0].file).unwrap();
        let svg_b = std::str::from_utf8(rendered_b.get(plan_b.pages[0].companion_file.as_ref().unwrap()).unwrap()).unwrap();
        let svg_b_png = capture_html_to_png(&CaptureInput {
            html: &format!("<!doctype html><html><body style=\"margin:0;overflow:hidden;background:transparent\"><div style=\"width:1080px;height:520px;overflow:hidden\">{svg_b}</div></body></html>"),
            css: "",
            js: "",
            assets: &empty_assets,
            width: 1080,
            height: 520,
            scale: 1.0,
        })
        .unwrap();
        let ref_b = image::load_from_memory(png_b).unwrap().to_rgba8();
        let got_b = image::load_from_memory(&svg_b_png).unwrap().to_rgba8();
        let gt2_b = ref_b
            .pixels()
            .zip(got_b.pixels())
            .filter(|(a, b)| (0..4).map(|i| a.0[i].abs_diff(b.0[i])).max().unwrap_or(0) > 2)
            .count();
        assert!(gt2_b <= 10, "non-overlapping unequal/oversized rounded boxes diverged: {gt2_b} px >2 steps");

        // Part C: Exact Comment #37 overlapping inner-radius repros + percentage border-radius on non-square box MUST fail closed
        // with an explicit raster warning and pixel-identical RGBA match to PNG (0 px diff, including (296,630) and (578,614))!
        for (case_name, case_html, case_css, expected_reason, check_coords) in [
            (
                "Comment37OverlappingInnerRadii",
                format!(
                    r#"<!doctype html><html><head><meta charset="utf-8"></head><body>
                        <div class="b1"></div>
                        <img class="i2" src="{wide_uri}" alt="">
                    </body></html>"#
                ),
                format!(
                    r#"
                    html,body{{margin:0;width:1080px;height:1080px;overflow:hidden;background:transparent;}}
                    .b1{{position:absolute;left:40px;top:535px;width:300px;height:150px;box-sizing:border-box;border:6px solid transparent;padding:35px;border-radius:2px 2px 100px 220px;background-image:url("{wide_uri}");background-size:cover;background-repeat:no-repeat;background-origin:content-box;background-clip:content-box;}}
                    .i2{{position:absolute;left:370px;top:535px;width:250px;height:130px;box-sizing:border-box;border:6px solid transparent;padding:35px;border-radius:2px 2px 100px 220px;object-fit:cover;object-position:right bottom;}}
                    "#
                ),
                "overlapping inner border-radius",
                true,
            ),
            (
                "PercentageRadiusNonSquare",
                format!(r#"<!doctype html><html><head><meta charset="utf-8"></head><body><div class="p"></div></body></html>"#),
                format!(
                    r#"
                    html,body{{margin:0;width:1080px;height:1080px;overflow:hidden;background:transparent;}}
                    .p{{position:absolute;left:40px;top:40px;width:300px;height:150px;border-radius:50%;background-image:url("{wide_uri}");background-size:cover;background-repeat:no-repeat;}}
                    "#
                ),
                "percentage border-radius on non-square box",
                false,
            ),
        ] {
            proj.pages[0].sizes[0].width = 1080;
            proj.pages[0].sizes[0].height = 1080;
            proj.pages[0].sizes[0].replace_file_code(Some(
                desegnos_core::PageCode {
                    html: case_html,
                    css: case_css,
                    js: String::new(),
                }
                .into(),
            ));
            let plan_c = desegnos_core::plan_export(&proj, &[pid], uuid::Uuid::new_v4()).unwrap();
            let (rendered_c, warnings_c) = render_static(&proj, &plan_c, false, true);
            assert!(
                warnings_c.iter().any(|w| w.contains(expected_reason)),
                "{case_name}: expected warning mentioning `{expected_reason}`, got {warnings_c:?}"
            );
            let png_c = rendered_c.get(&plan_c.pages[0].file).unwrap();
            let svg_c = std::str::from_utf8(rendered_c.get(plan_c.pages[0].companion_file.as_ref().unwrap()).unwrap()).unwrap();
            assert!(
                svg_c.contains("data:image/png;base64,"),
                "{case_name}: must embed exact browser PNG fallback"
            );
            let svg_c_png = capture_html_to_png(&CaptureInput {
                html: &format!("<!doctype html><html><body style=\"margin:0;overflow:hidden;background:transparent\"><div style=\"width:1080px;height:1080px;overflow:hidden\">{svg_c}</div></body></html>"),
                css: "",
                js: "",
                assets: &empty_assets,
                width: 1080,
                height: 1080,
                scale: 1.0,
            })
            .unwrap();
            let ref_c = image::load_from_memory(png_c).unwrap().to_rgba8();
            let got_c = image::load_from_memory(&svg_c_png).unwrap().to_rgba8();
            if check_coords {
                assert_eq!(ref_c.get_pixel(296, 630).0, [0, 0, 0, 0], "(296,630) must be transparent in PNG");
                assert_eq!(got_c.get_pixel(296, 630).0, [0, 0, 0, 0], "(296,630) must be transparent in SVG");
                assert_eq!(ref_c.get_pixel(578, 614).0[3], 255, "(578,614) must be opaque in PNG");
                assert_eq!(got_c.get_pixel(578, 614).0, ref_c.get_pixel(578, 614).0, "(578,614) must match PNG in SVG");
            }
            assert_eq!(ref_c.as_raw(), got_c.as_raw(), "{case_name}: fallback SVG must be RGBA-identical to PNG");
        }
    }
}
