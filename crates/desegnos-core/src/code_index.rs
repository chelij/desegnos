use crate::{OutputType, PageCode, Rect, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum CodeLayoutMode {
    Flow,
    Freeform,
}

pub fn default_layout_mode(output: OutputType) -> CodeLayoutMode {
    match output {
        OutputType::Webpage => CodeLayoutMode::Flow,
        OutputType::Slide | OutputType::Image => CodeLayoutMode::Freeform,
    }
}

pub fn infer_layout_mode(
    declarations: &BTreeMap<String, String>,
    output: OutputType,
) -> CodeLayoutMode {
    if let Some(pos) = declarations.get("position").map(|s| s.trim().to_ascii_lowercase()) {
        if pos == "absolute" || pos == "fixed" {
            return CodeLayoutMode::Freeform;
        }
        if pos == "relative" || pos == "static" || pos == "sticky" {
            return CodeLayoutMode::Flow;
        }
    }
    if let Some(display) = declarations.get("display").map(|s| s.trim().to_ascii_lowercase())
        && (display.contains("flex") || display.contains("grid"))
    {
        return CodeLayoutMode::Flow;
    }
    default_layout_mode(output)
}

fn px_str(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    if rounded.fract() == 0.0 {
        format!("{rounded:.0}px")
    } else {
        format!("{rounded}px")
    }
}

/// Returns the initial managed CSS declarations for a newly added element based on
/// the boundary's layout mode (`Flow` for websites, `Freeform` for slides/images).
pub fn default_element_css(mode: CodeLayoutMode, rect: Rect) -> BTreeMap<String, Option<String>> {
    let mut decls = BTreeMap::new();
    match mode {
        CodeLayoutMode::Flow => {
            decls.insert("position".into(), Some("relative".into()));
            decls.insert("width".into(), Some(px_str(rect.width.max(1.))));
            decls.insert("min-height".into(), Some(px_str(rect.height.max(1.))));
        }
        CodeLayoutMode::Freeform => {
            decls.insert("position".into(), Some("absolute".into()));
            decls.insert("left".into(), Some(px_str(rect.x)));
            decls.insert("top".into(), Some(px_str(rect.y)));
            decls.insert("width".into(), Some(px_str(rect.width.max(1.))));
            decls.insert("height".into(), Some(px_str(rect.height.max(1.))));
        }
    }
    decls
}

/// Returns a managed CSS declaration patch to switch an element between `Flow` and `Freeform`.
pub fn layout_mode_switch_patch(
    target: CodeLayoutMode,
    rect: Rect,
) -> BTreeMap<String, Option<String>> {
    let mut decls = BTreeMap::new();
    match target {
        CodeLayoutMode::Flow => {
            decls.insert("position".into(), Some("relative".into()));
            decls.insert("left".into(), None);
            decls.insert("top".into(), None);
            decls.insert("width".into(), Some(px_str(rect.width.max(1.))));
            decls.insert("min-height".into(), Some(px_str(rect.height.max(1.))));
            decls.insert("height".into(), None);
        }
        CodeLayoutMode::Freeform => {
            decls.insert("position".into(), Some("absolute".into()));
            decls.insert("left".into(), Some(px_str(rect.x)));
            decls.insert("top".into(), Some(px_str(rect.y)));
            decls.insert("width".into(), Some(px_str(rect.width.max(1.))));
            decls.insert("height".into(), Some(px_str(rect.height.max(1.))));
            decls.insert("min-height".into(), None);
        }
    }
    decls
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedCodeElement {
    pub id: String,
    pub tag: String,
    pub classes: Vec<String>,
    pub text_preview: String,
    pub parent_id: Option<String>,
    pub children: Vec<String>,
    pub layout_mode: CodeLayoutMode,
    pub base_css: BTreeMap<String, String>,
    pub breakpoint_css: BTreeMap<u32, BTreeMap<String, String>>,
    pub html_span: (usize, usize),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageCodeIndex {
    pub roots: Vec<String>,
    pub elements: BTreeMap<String, IndexedCodeElement>,
    pub breakpoints: Vec<u32>,
}

impl PageCodeIndex {
    pub fn get(&self, id: &str) -> Option<&IndexedCodeElement> {
        self.elements.get(id)
    }

    /// Computes effective managed CSS declarations for `id` at a given viewport width
    /// (applying base rules, then matching `@media (max-width: <w>px)` rules in descending order).
    pub fn effective_css(&self, id: &str, viewport_width: Option<u32>) -> BTreeMap<String, String> {
        let Some(elem) = self.elements.get(id) else {
            return BTreeMap::new();
        };
        let mut merged = elem.base_css.clone();
        if let Some(vw) = viewport_width {
            for (&bp, decls) in elem.breakpoint_css.iter().rev() {
                if vw <= bp {
                    for (k, v) in decls {
                        merged.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        merged
    }
}

fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn parse_attributes(tag_body: &str) -> BTreeMap<String, String> {
    let bytes = tag_body.as_bytes();
    let mut attrs = BTreeMap::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = tag_body[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let val_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                let val = tag_body[val_start..i].to_owned();
                if i < bytes.len() {
                    i += 1;
                }
                val
            } else {
                let val_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
                    i += 1;
                }
                tag_body[val_start..i].to_owned()
            }
        } else {
            String::new()
        };
        if !name.is_empty() {
            attrs.insert(name, value);
        }
    }
    attrs
}

fn find_tag_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
            b'>' => return i,
            _ => i += 1,
        }
    }
    bytes.len()
}

fn find_closing_raw_tag(html: &str, from: usize, tag: &str) -> usize {
    let needle = format!("</{tag}");
    let lower = html[from..].to_ascii_lowercase();
    if let Some(pos) = lower.find(&needle) {
        let abs = from + pos;
        let end = find_tag_end(html.as_bytes(), abs);
        (end + 1).min(html.len())
    } else {
        html.len()
    }
}

/// Builds a live index of all `data-d` (or `data-desegnos-id`) elements and their
/// base + `@media` breakpoint CSS rules from a `PageCode`.
pub fn index_page_code(code: &PageCode, output: OutputType) -> PageCodeIndex {
    index_page_code_sources(&code.html, &code.css, output)
}

fn index_page_code_sources(html: &str, css: &str, output: OutputType) -> PageCodeIndex {
    let (all_base_css, all_bp_css, breakpoints) =
        crate::page_code::index_managed_css_all(css);
    let mut index = PageCodeIndex {
        roots: Vec::new(),
        elements: BTreeMap::new(),
        breakpoints,
    };

    // Stack of (tag_name, optional_data_d_id)
    let mut stack: Vec<(String, Option<String>)> = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            let text_start = i;
            while i < bytes.len() && bytes[i] != b'<' {
                i += 1;
            }
            let text = html[text_start..i].trim();
            if !text.is_empty()
                && let Some(owner_id) = stack.iter().rev().find_map(|(_, id)| id.as_ref())
                && let Some(elem) = index.elements.get_mut(owner_id)
                && elem.text_preview.len() < 80
            {
                if !elem.text_preview.is_empty() {
                    elem.text_preview.push(' ');
                }
                elem.text_preview.push_str(text);
                if elem.text_preview.len() > 80 {
                    let mut end = 80;
                    while !elem.text_preview.is_char_boundary(end) {
                        end -= 1;
                    }
                    elem.text_preview.truncate(end);
                }
            }
            continue;
        }

        // Comment: <!-- ... -->
        if html[i..].starts_with("<!--") {
            if let Some(end) = html[i + 4..].find("-->") {
                i = i + 4 + end + 3;
            } else {
                break;
            }
            continue;
        }
        // Doctype / processing instruction
        if html[i..].starts_with("<!") || html[i..].starts_with("<?") {
            let end = find_tag_end(bytes, i + 2);
            i = (end + 1).min(bytes.len());
            continue;
        }

        let tag_start = i;
        let tag_end = find_tag_end(bytes, i + 1);
        let inside = html[tag_start + 1..tag_end].trim();
        i = (tag_end + 1).min(bytes.len());

        if inside.is_empty() {
            continue;
        }

        // Closing tag: </tag>
        if let Some(close_name) = inside.strip_prefix('/') {
            let close_tag = close_name
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if let Some(pos) = stack.iter().rposition(|(t, _)| *t == close_tag) {
                stack.truncate(pos);
            }
            continue;
        }

        let self_closing = inside.ends_with('/');
        let clean = inside.trim_end_matches('/').trim();
        let name_end = clean
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(clean.len());
        let tag = clean[..name_end].to_ascii_lowercase();
        let attr_str = &clean[name_end..];
        let attrs = parse_attributes(attr_str);

        let data_id = attrs
            .get("data-d")
            .or_else(|| attrs.get("data-desegnos-id"))
            .filter(|s| !s.is_empty())
            .cloned();

        if let Some(id) = data_id.clone() {
            let parent_id = stack.iter().rev().find_map(|(_, pid)| pid.clone());
            let classes = attrs
                .get("class")
                .map(|c| c.split_whitespace().map(str::to_owned).collect())
                .unwrap_or_default();
            let base_css = all_base_css.get(&id).cloned().unwrap_or_default();
            let breakpoint_css = all_bp_css.get(&id).cloned().unwrap_or_default();
            let layout_mode = infer_layout_mode(&base_css, output);
            if !index.elements.contains_key(&id) {
                if let Some(pid) = &parent_id {
                    if let Some(parent) = index.elements.get_mut(pid) {
                        parent.children.push(id.clone());
                    }
                } else {
                    index.roots.push(id.clone());
                }
                index.elements.insert(
                    id.clone(),
                    IndexedCodeElement {
                        id,
                        tag: tag.clone(),
                        classes,
                        text_preview: String::new(),
                        parent_id,
                        children: Vec::new(),
                        layout_mode,
                        base_css,
                        breakpoint_css,
                        html_span: (tag_start, i),
                    },
                );
            }
        }

        if tag == "script" || tag == "style" {
            if !self_closing {
                i = find_closing_raw_tag(html, i, &tag);
            }
            continue;
        }

        if !self_closing && !is_void_tag(&tag) {
            stack.push((tag, data_id));
        }
    }

    index
}

/// Exact source for a focused element. Keep the opening tag separate so callers can
/// show the element ID and attributes even when the subtree is too large to send.
pub struct FocusedHtml<'a> {
    pub id: uuid::Uuid,
    pub element: &'a str,
    pub opening_tag: &'a str,
}

pub fn focused_page_html<'a>(html: &'a str, ids: &[uuid::Uuid]) -> Vec<FocusedHtml<'a>> {
    let index = index_page_code_sources(html, "", OutputType::Webpage);
    ids.iter()
        .filter_map(|&id| {
            let key = id.to_string();
            let elem = index.get(&key)?;
            let (start, open_end) = elem.html_span;
            let end = if is_void_tag(&elem.tag) || html[start..open_end].ends_with("/>") {
                open_end
            } else {
                find_element_closing_tag_from(html, &key, start)
                    .map(|close| (find_tag_end(html.as_bytes(), close + 2) + 1).min(html.len()))
                    .filter(|&end| end > open_end)
                    .unwrap_or(open_end)
            };
            Some(FocusedHtml {
                id,
                element: &html[start..end],
                opening_tag: &html[start..open_end],
            })
        })
        .collect()
}

fn escape_html_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn code_button_replacement(
    code: &PageCode,
    output: OutputType,
    id: &str,
    label: Option<&str>,
) -> Result<String> {
    let index = index_page_code(code, output);
    let element = index
        .get(id)
        .ok_or_else(|| crate::Error("This layer is not in the page HTML.".into()))?;
    let unsupported = || crate::Error("Use a targeted HTML edit for a composite or custom control.".into());
    let (start, end) = element.html_span;
    let close = find_element_closing_tag(&code.html, id).ok_or_else(unsupported)?;
    let content = code.html.get(end..close).ok_or_else(unsupported)?;
    if !matches!(element.tag.as_str(), "div" | "span" | "p" | "button") || content.contains('<') {
        return Err(unsupported());
    }
    let open = code.html.get(start + 1..end - 1).ok_or_else(unsupported)?.trim_start();
    let attrs = open.get(element.tag.len()..).ok_or_else(unsupported)?;
    let existing = parse_attributes(attrs);
    let role = existing.get("role").map(String::as_str);
    if role.is_some_and(|role| !role.eq_ignore_ascii_case("button")) {
        return Err(unsupported());
    }
    if element.tag != "button" && existing.contains_key("type") {
        return Err(unsupported());
    }
    let kind = if existing.contains_key("type") { "" } else { " type=\"button\"" };
    let tag_end = find_tag_end(code.html.as_bytes(), close + 2);
    if tag_end == code.html.len() || !code.html[..end].ends_with('>') {
        return Err(unsupported());
    }
    let label = label.map(escape_html_text);
    let mut html = code.html.clone();
    html.replace_range(start..=tag_end, &format!("<button{kind}{attrs}>{}</button>", label.as_deref().unwrap_or(content)));
    Ok(html)
}

/// Inserts a new element with `data-d="<element_id>"` into `code.html` and patches `code.css`
/// with the output-dependent default layout rules (`Flow` for `Webpage`, `Freeform` for `Slide`/`Image`).
pub fn insert_code_element(
    code: &mut PageCode,
    output: OutputType,
    parent_id: Option<&str>,
    element_id: &str,
    tag: &str,
    text: &str,
    rect: Rect,
) -> Result<()> {
    let safe_tag = if tag.is_empty() || !tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        "div"
    } else {
        tag
    };
    let snippet = if is_void_tag(safe_tag) {
        format!("<{safe_tag} data-d=\"{element_id}\">\n")
    } else {
        format!(
            "<{safe_tag} data-d=\"{element_id}\">{}</{safe_tag}>\n",
            escape_html_text(text)
        )
    };

    let insert_at = if let Some(pid) = parent_id {
        find_element_closing_tag(&code.html, pid)
    } else {
        None
    }
    .or_else(|| code.html.rfind("</main>"))
    .or_else(|| code.html.rfind("</body>"))
    .unwrap_or(code.html.len());

    code.html.insert_str(insert_at, &snippet);
    let mode = default_layout_mode(output);
    let decls = default_element_css(mode, rect);
    code.css = crate::page_code::patch_managed_css(&code.css, element_id, None, &decls);
    Ok(())
}

fn find_element_closing_tag(html: &str, target_id: &str) -> Option<usize> {
    find_element_closing_tag_from(html, target_id, 0)
}

fn find_element_closing_tag_from(html: &str, target_id: &str, mut i: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut tracking: Option<(String, usize)> = None;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if html[i..].starts_with("<!--") {
            i = html[i + 4..].find("-->").map_or(bytes.len(), |e| i + 4 + e + 3);
            continue;
        }
        let tag_start = i;
        let tag_end = find_tag_end(bytes, i + 1);
        let inside = html[tag_start + 1..tag_end].trim();
        i = (tag_end + 1).min(bytes.len());
        if inside.is_empty() || inside.starts_with('!') || inside.starts_with('?') {
            continue;
        }
        if let Some(close_name) = inside.strip_prefix('/') {
            let close_tag = close_name
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if let Some((ref tracked_tag, ref mut depth)) = tracking
                && *tracked_tag == close_tag
            {
                *depth -= 1;
                if *depth == 0 {
                    return Some(tag_start);
                }
            }
            continue;
        }
        let self_closing = inside.ends_with('/');
        let clean = inside.trim_end_matches('/').trim();
        let name_end = clean
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(clean.len());
        let tag = clean[..name_end].to_ascii_lowercase();
        if matches!(tag.as_str(), "script" | "style") && !self_closing {
            i = find_closing_raw_tag(html, i, &tag);
            continue;
        }
        if let Some((ref tracked_tag, ref mut depth)) = tracking {
            if !self_closing && !is_void_tag(&tag) && *tracked_tag == tag {
                *depth += 1;
            }
            continue;
        }
        let attrs = parse_attributes(&clean[name_end..]);
        let matches = attrs.get("data-d").map(String::as_str) == Some(target_id)
            || attrs.get("data-desegnos-id").map(String::as_str) == Some(target_id);
        if matches && !self_closing && !is_void_tag(&tag) {
            tracking = Some((tag, 1));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_nested_data_d_hierarchy_and_breakpoint_css() {
        let code = PageCode {
            html: r#"<!doctype html><html><body><main>
<section data-d="hero" class="banner dark">
  <h1 data-d="title">Desegnos</h1>
  <p data-d="sub">Next gen</p>
</section>
</main></body></html>"#
                .into(),
            css: r#"
[data-d="hero"] {
  display: flex;
  flex-direction: column;
}
[data-d="title"] {
  font-size: 48px;
}
@media (max-width: 768px) {
  [data-d="title"] {
    font-size: 28px;
  }
}
"#
            .into(),
            js: String::new(),
        };

        let index = index_page_code(&code, OutputType::Webpage);
        assert_eq!(index.roots, vec!["hero"]);
        assert_eq!(index.breakpoints, vec![768]);
        let hero = index.get("hero").unwrap();
        assert_eq!(hero.tag, "section");
        assert_eq!(hero.classes, vec!["banner", "dark"]);
        assert_eq!(hero.children, vec!["title", "sub"]);
        assert_eq!(hero.layout_mode, CodeLayoutMode::Flow);

        let title = index.get("title").unwrap();
        assert_eq!(title.parent_id.as_deref(), Some("hero"));
        assert_eq!(title.text_preview, "Desegnos");
        assert_eq!(
            index.effective_css("title", None).get("font-size").map(String::as_str),
            Some("48px")
        );
        assert_eq!(
            index.effective_css("title", Some(600)).get("font-size").map(String::as_str),
            Some("28px")
        );
    }

    #[test]
    fn output_dependent_layout_defaults_and_switching() {
        let rect = Rect {
            x: 100.,
            y: 200.,
            width: 320.,
            height: 60.,
        };
        let mut web = PageCode {
            html: "<html><body><main></main></body></html>".into(),
            css: String::new(),
            js: String::new(),
        };
        insert_code_element(&mut web, OutputType::Webpage, None, "cta", "button", "Start", rect)
            .unwrap();
        let web_idx = index_page_code(&web, OutputType::Webpage);
        let cta = web_idx.get("cta").unwrap();
        assert_eq!(cta.layout_mode, CodeLayoutMode::Flow);
        assert_eq!(cta.base_css.get("position").map(String::as_str), Some("relative"));
        assert!(!cta.base_css.contains_key("left"));

        let mut slide = PageCode {
            html: "<html><body><main></main></body></html>".into(),
            css: String::new(),
            js: String::new(),
        };
        insert_code_element(&mut slide, OutputType::Slide, None, "badge", "div", "Q4", rect)
            .unwrap();
        let slide_idx = index_page_code(&slide, OutputType::Slide);
        let badge = slide_idx.get("badge").unwrap();
        assert_eq!(badge.layout_mode, CodeLayoutMode::Freeform);
        assert_eq!(badge.base_css.get("position").map(String::as_str), Some("absolute"));
        assert_eq!(badge.base_css.get("left").map(String::as_str), Some("100px"));

        // Switch slide badge from Freeform -> Flow
        let switch = layout_mode_switch_patch(CodeLayoutMode::Flow, rect);
        slide.css = crate::page_code::patch_managed_css(&slide.css, "badge", None, &switch);
        let switched = index_page_code(&slide, OutputType::Slide);
        let badge = switched.get("badge").unwrap();
        assert_eq!(badge.layout_mode, CodeLayoutMode::Flow);
        assert!(!badge.base_css.contains_key("left"));
    }
}
