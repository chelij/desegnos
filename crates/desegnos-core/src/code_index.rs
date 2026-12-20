use crate::{OutputType, PageCode, Rect, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use uuid::Uuid;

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

/// The generated meta agrees with its matching stylesheet. Locate the real
/// head tag instead of replacing a string inside comments, scripts, or body.
pub(crate) fn set_generated_scheme_meta(html: &mut String, scheme: &str) {
    let mut cursor = 0;
    let mut head = false;
    while let Some(offset) = html[cursor..].find('<') {
        let start = cursor + offset;
        if let Some(comment) = html[start..].strip_prefix("<!--") {
            let Some(end) = comment.find("-->") else { return };
            cursor = start + 4 + end + 3;
            continue;
        }
        let end = find_tag_end(html.as_bytes(), start + 1);
        let body = html[start + 1..end].trim();
        cursor = (end + 1).min(html.len());
        let name_end = body.find(|c: char| c.is_ascii_whitespace()).unwrap_or(body.len());
        let name = body[..name_end].to_ascii_lowercase();
        match name.as_str() {
            "head" => head = true,
            "/head" | "body" => return,
            "script" | "style" | "title" if head => {
                cursor = find_closing_raw_tag(html, cursor, &name);
            }
            "meta" if head => {
                let attrs = parse_attributes(body[name_end..].trim_end_matches('/'));
                if attrs.len() != 2 || !attrs.get("name").is_some_and(|name| name == "color-scheme") {
                    continue;
                }
                let Some(old) = attrs.get("content").filter(|mode| matches!(mode.as_str(), "light" | "dark")) else {
                    continue;
                };
                for quote in ['"', '\''] {
                    let prefix = format!("content={quote}");
                    if let Some(at) = html[start..end].find(&format!("{prefix}{old}{quote}")) {
                        let content = start + at + prefix.len();
                        html.replace_range(content..content + old.len(), scheme);
                        return;
                    }
                }
            }
            _ => {}
        }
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

fn index_dom_hooks<'a>(
    document: &'a dom_query::Document,
) -> std::collections::HashMap<Uuid, Vec<dom_query::Node<'a>>> {
    let mut by_id: std::collections::HashMap<Uuid, Vec<dom_query::Node<'a>>> =
        std::collections::HashMap::new();
    for node in document.select("[data-d], [data-desegnos-id]").nodes() {
        let d = node.attr("data-d").and_then(|v| Uuid::parse_str(&v).ok());
        let legacy = node
            .attr("data-desegnos-id")
            .and_then(|v| Uuid::parse_str(&v).ok());
        for id in [d, legacy.filter(|id| Some(*id) != d)].into_iter().flatten() {
            by_id.entry(id).or_default().push(*node);
        }
    }
    by_id
}

pub fn focused_page_html<'a>(html: &'a str, ids: &[uuid::Uuid]) -> Vec<FocusedHtml<'a>> {
    if ids.is_empty() {
        return Vec::new();
    }
    let wanted: std::collections::HashSet<Uuid> = ids.iter().copied().collect();
    let mut found: std::collections::HashMap<Uuid, (usize, usize, usize)> =
        std::collections::HashMap::with_capacity(wanted.len());
    let mut open_trackers: Vec<(Uuid, String, usize)> = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if html[i..].starts_with("<!--") {
            if let Some(end) = html[i + 4..].find("-->") {
                i = i + 4 + end + 3;
            } else {
                break;
            }
            continue;
        }
        if html[i..].starts_with("<!") || html[i..].starts_with("<?") {
            let end = find_tag_end(bytes, i + 2);
            i = (end + 1).min(bytes.len());
            continue;
        }
        let tag_start = i;
        let tag_end = find_tag_end(bytes, i + 1);
        let inside = html[tag_start + 1..tag_end].trim();
        let open_end = (tag_end + 1).min(bytes.len());
        i = open_end;
        if inside.is_empty() {
            continue;
        }
        if let Some(close_name) = inside.strip_prefix('/') {
            let close_tag = close_name
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            open_trackers.retain_mut(|(id, tracked_tag, depth)| {
                if *tracked_tag == close_tag {
                    *depth -= 1;
                    if *depth == 0 {
                        if let Some(span) = found.get_mut(id) {
                            span.2 = open_end;
                        }
                        return false;
                    }
                }
                true
            });
            if found.len() == wanted.len() && open_trackers.is_empty() {
                break;
            }
            continue;
        }
        let self_closing = inside.ends_with('/');
        let clean = inside.trim_end_matches('/').trim();
        let name_end = clean
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(clean.len());
        let tag = clean[..name_end].to_ascii_lowercase();
        let is_raw = matches!(tag.as_str(), "script" | "style");
        if !self_closing && !is_void_tag(&tag) && !is_raw {
            for (_, tracked_tag, depth) in &mut open_trackers {
                if *tracked_tag == tag {
                    *depth += 1;
                }
            }
        }
        let matched_id = if found.len() < wanted.len() {
            let attr_str = &clean[name_end..];
            if attr_str
                .as_bytes()
                .windows(6)
                .any(|w| w.eq_ignore_ascii_case(b"data-d"))
            {
                let attrs = parse_attributes(attr_str);
                attrs
                    .get("data-d")
                    .or_else(|| attrs.get("data-desegnos-id"))
                    .and_then(|raw| Uuid::parse_str(raw).ok())
                    .filter(|id| wanted.contains(id) && !found.contains_key(id))
            } else {
                None
            }
        } else {
            None
        };
        if is_raw && !self_closing {
            let after_raw = find_closing_raw_tag(html, i, &tag);
            if let Some(id) = matched_id {
                found.insert(id, (tag_start, open_end, after_raw));
            }
            i = after_raw;
            if found.len() == wanted.len() && open_trackers.is_empty() {
                break;
            }
            continue;
        }
        if let Some(id) = matched_id {
            found.insert(id, (tag_start, open_end, open_end));
            if !self_closing && !is_void_tag(&tag) {
                open_trackers.push((id, tag, 1));
            } else if found.len() == wanted.len() && open_trackers.is_empty() {
                break;
            }
        }
    }

    ids.iter()
        .filter_map(|&id| {
            let &(start, open_end, end) = found.get(&id)?;
            Some(FocusedHtml {
                id,
                element: &html[start..end],
                opening_tag: &html[start..open_end],
            })
        })
        .collect()
}

// Model layers inserted by canvas tools stay editable in the model. The slot
// gives the author control over where to put their generated artwork.
pub(crate) const MODEL_SLOT: &str = "data-desegnos-model";

/// Reorder exact source slices for layers that share a real HTML parent.
/// Untagged nodes, formatting, semantic IDs, CSS, and JS stay in place.
pub(crate) fn reorder_authored_siblings(
    html: &str,
    before: &[Uuid],
    after: &[Uuid],
) -> Result<Option<String>> {
    let mismatch = || crate::Error(
        "These layers don't share a safely editable HTML parent. Reorder them in Code.".into(),
    );
    let Some(first) = before.iter().zip(after).position(|(a, b)| a != b) else {
        return Ok(None);
    };
    let end = before.len() - before.iter().rev().zip(after.iter().rev())
        .take_while(|(a, b)| a == b).count();
    let ids = &after[first..end];
    let document = dom_query::Document::from(html);
    let by_id = index_dom_hooks(&document);
    let mut nodes = Vec::new();
    for &id in ids {
        match by_id.get(&id).map(Vec::as_slice).unwrap_or(&[]) {
            [] => {}
            [node] if !nodes.iter().any(|(_, other): &(Uuid, dom_query::Node<'_>)| other.id == node.id) => {
                nodes.push((id, *node));
            }
            _ => return Err(mismatch()),
        }
    }
    if nodes.len() < 2 {
        // Missing model layers are intentionally omitted from authored HTML.
        return Ok(None);
    }
    let parent = nodes[0].1.parent().ok_or_else(mismatch)?;
    if nodes.iter().any(|(_, node)| node.parent().is_none_or(|p| p.id != parent.id)) {
        return Err(mismatch());
    }
    let children = parent.children();
    let mut ordered = nodes.iter().map(|(_, node)| *node);
    let desired: Vec<_> = children.iter().map(|child| {
        if nodes.iter().any(|(_, node)| node.id == child.id) {
            ordered.next().expect("one destination per tagged sibling")
        } else {
            *child
        }
    }).collect();
    if children.iter().zip(&desired).all(|(a, b)| a.id == b.id) {
        return Ok(None);
    }

    let ids: Vec<_> = nodes.iter().map(|(id, _)| *id).collect();
    let slices = focused_page_html(html, &ids);
    if slices.len() != ids.len() {
        return Err(mismatch());
    }
    let mut spans: Vec<_> = slices.iter().map(|slice| {
        let start = slice.element.as_ptr() as usize - html.as_ptr() as usize;
        start..start + slice.element.len()
    }).collect();
    spans.sort_unstable_by_key(|span| span.start);
    if spans.windows(2).any(|pair| pair[1].start < pair[0].end) {
        return Err(mismatch());
    }
    let mut candidate = html.to_owned();
    for (span, slice) in spans.into_iter().zip(slices).rev() {
        candidate.replace_range(span, slice.element);
    }

    // Verify the source edit against the parsed tree. Malformed or implicit
    // closing tags can otherwise select a partial or unrelated source slice.
    let mut next = parent.first_child();
    for node in desired {
        if let Some(anchor) = next {
            if anchor.id == node.id {
                next = anchor.next_sibling();
            } else {
                anchor.insert_before(&node);
            }
        } else {
            parent.append_child(&node);
        }
    }
    let parsed = dom_query::Document::from(candidate.as_str());
    if parsed.quirks_mode.get() != document.quirks_mode.get() || parsed.html() != document.html() {
        return Err(mismatch());
    }
    Ok(Some(candidate))
}

/// Move an authored element's exact HTML slice into `to_parent_id` (or `.desegnos-page`
/// when `None`), placed immediately before `next_sibling_id` (or before the parent's
/// closing tag when `None`). Preserves the element's classes, attributes, and children.
pub(crate) fn reparent_authored_element(
    html: &str,
    id: Uuid,
    to_parent_id: Option<Uuid>,
    next_sibling_id: Option<Uuid>,
) -> Result<Option<String>> {
    let slices = focused_page_html(html, &[id]);
    let [slice] = slices.as_slice() else {
        return Ok(None);
    };
    let src_start = slice.element.as_ptr() as usize - html.as_ptr() as usize;
    let src_end = src_start + slice.element.len();
    let fragment = slice.element.to_owned();

    // Remove the element (and a single trailing newline if present) from its old parent.
    let mut rm_end = src_end;
    if html[rm_end..].starts_with("\r\n") {
        rm_end += 2;
    } else if html[rm_end..].starts_with('\n') {
        rm_end += 1;
    }
    let mut without = String::with_capacity(html.len());
    without.push_str(&html[..src_start]);
    without.push_str(&html[rm_end..]);

    // Locate insertion point in `without`.
    let insert_at = if let Some(next_id) = next_sibling_id
        && let Some(next_slice) = focused_page_html(&without, &[next_id]).into_iter().next()
    {
        next_slice.element.as_ptr() as usize - without.as_ptr() as usize
    } else if let Some(parent_id) = to_parent_id {
        let Some(parent_slice) = focused_page_html(&without, &[parent_id]).into_iter().next() else {
            return Ok(None);
        };
        let p_start = parent_slice.element.as_ptr() as usize - without.as_ptr() as usize;
        let p_end = p_start + parent_slice.element.len();
        let Some(rel_close) = parent_slice.element.rfind("</") else {
            return Ok(None);
        };
        if p_start + rel_close >= p_end {
            return Ok(None);
        }
        p_start + rel_close
    } else if let Some(main_close) = without.to_ascii_lowercase().rfind("</main>") {
        main_close
    } else if let Some(body_close) = without.to_ascii_lowercase().rfind("</body>") {
        body_close
    } else {
        without.len()
    };

    let mut out = String::with_capacity(without.len() + fragment.len() + 2);
    out.push_str(&without[..insert_at]);
    if insert_at > 0 && !without[..insert_at].ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&fragment);
    if !fragment.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&without[insert_at..]);
    Ok(Some(out))
}

pub(crate) fn insert_model_slots(
    html: &str,
    parents: &[Uuid],
    following: &[Uuid],
    ids: &[Uuid],
) -> Result<Option<String>> {
    let document = dom_query::Document::from(html);
    let by_id = index_dom_hooks(&document);
    if parents.iter().any(|&id| {
        by_id.get(&id).is_some_and(|nodes| {
            let expected = id.to_string();
            nodes.iter().any(|node| {
                node.node_name().as_deref() == Some("template")
                    && node.attr(MODEL_SLOT).is_some()
                    && node.attr("data-d").as_deref() == Some(expected.as_str())
            })
        })
    }) {
        // The enclosing slot will render the new descendant.
        return Ok(None);
    }
    let missing = || crate::Error(
        "That parent has no HTML in this layout. Insert the layer on the page, or add the parent’s markup in Code.".into(),
    );
    let root = if let Some(&parent) = parents.first() {
        by_id
            .get(&parent)
            .and_then(|nodes| nodes.first().copied())
            .ok_or_else(missing)?
    } else {
        document.select("main.desegnos-page").nodes().first().copied()
            .or_else(|| document.select("body").nodes().first().copied()).ok_or_else(missing)?
    };
    let before = following.iter().find_map(|id| {
        by_id
            .get(id)?
            .iter()
            .copied()
            .find(|node| node.parent().is_some_and(|parent| parent.id == root.id))
            .map(|node| (id, node))
    });
    let has_protected = document
        .select("noscript, template:not([data-desegnos-model])")
        .exists();
    let markup = ids.iter().map(|id| format!(
        "<template data-d=\"{id}\" {MODEL_SLOT}></template>\n",
    )).collect::<String>();
    let offset = if let Some((id, _)) = before {
        focused_page_html(html, &[*id]).first().map(|layer| {
            layer.opening_tag.as_ptr() as usize - html.as_ptr() as usize
        })
    } else if let Some(parent) = parents.first() {
        find_element_closing_tag_from(html, &parent.to_string(), 0)
    } else {
        let end = if root.node_name().as_deref() == Some("main") { "</main" } else { "</body" };
        html.to_ascii_lowercase().rfind(end)
    };
    if let Some((_, target)) = before {
        target.before_html(markup.as_str());
    } else {
        root.append_html(markup.as_str());
    }
    let expected = document.html();
    let matches = |candidate: &str| {
        let parsed = dom_query::Document::from(candidate);
        parsed.quirks_mode.get() == document.quirks_mode.get() && parsed.html() == expected
    };
    if let Some(at) = offset {
        let mut candidate = html.to_owned();
        candidate.insert_str(at, &markup);
        if matches(&candidate) {
            return Ok(Some(candidate));
        }
    }
    if !has_protected && matches(expected.as_ref()) {
        return Ok(Some(expected.to_string()));
    }
    Err(crate::Error("This layer can’t be inserted into the authored HTML safely. Choose a different parent.".into()))
}

/// Remove the rendered counterparts of deleted model layers.
/// Prefer source slices so ordinary edits keep the rest of HTML
/// byte-identical. Check the slices against the parsed DOM, including HTML with
/// optional closing tags and HTML parser error recovery.
pub(crate) fn remove_authored_elements(
    html: &str,
    removed: &BTreeSet<Uuid>,
    retained: &BTreeSet<Uuid>,
) -> Result<Option<String>> {
    let document = dom_query::Document::from(html);
    let mode = document.quirks_mode.get();
    let hooks = document.select("[data-d], [data-desegnos-id]");
    let ids = |node: &dom_query::Node<'_>| {
        ["data-d", "data-desegnos-id"]
            .into_iter()
            .filter_map(|attr| Uuid::parse_str(&node.attr(attr)?).ok())
            .collect::<Vec<_>>()
    };
    let matches: Vec<_> = hooks
        .nodes()
        .iter()
        .copied()
        .filter(|node| ids(node).iter().any(|id| removed.contains(id)))
        .collect();
    if matches.is_empty() {
        return Ok(None);
    }
    let matching_nodes: HashSet<_> = matches.iter().map(|node| node.id).collect();
    for node in hooks.nodes() {
        if !ids(node).iter().any(|id| retained.contains(id)) {
            continue;
        }
        let mut ancestor = Some(*node);
        while let Some(current) = ancestor {
            if matching_nodes.contains(&current.id) {
                return Err(crate::Error(
                    "The layer's HTML contains another layer that wasn't selected. Move it in Code before deleting.".into(),
                ));
            }
            ancestor = current.parent();
        }
    }
    let unsafe_removal = || {
        crate::Error(
        "This layer's HTML can't be removed safely from the canvas. Remove its markup in Code first.".into(),
    )
    };
    for node in matches {
        if node
            .node_name()
            .is_some_and(|name| matches!(&*name, "html" | "head" | "body"))
        {
            return Err(unsafe_removal());
        }
        node.remove_from_parent();
    }
    let expected = document.html();
    let ids: Vec<_> = removed.iter().copied().collect();
    let mut spans: Vec<_> = focused_page_html(html, &ids)
        .iter()
        .map(|layer| {
            // Each layer is a subslice of the same source.
            let start = layer.element.as_ptr() as usize - html.as_ptr() as usize;
            start..start + layer.element.len()
        })
        .collect();
    spans.sort_unstable_by_key(|span| (span.start, std::cmp::Reverse(span.end)));
    let mut candidate = String::with_capacity(html.len());
    let mut offset = 0;
    for span in spans {
        if span.start >= offset {
            candidate.push_str(&html[offset..span.start]);
            offset = span.end;
        }
    }
    candidate.push_str(&html[offset..]);
    let reparsed = dom_query::Document::from(candidate.as_str());
    if reparsed.quirks_mode.get() == mode && reparsed.html() == expected {
        return Ok(Some(candidate));
    }

    // Unusual valid markup (for example, an omitted </li>) may not have an
    // explicit span in the editor's source index. Normalize only if the
    // resulting document round-trips and retains the same rendering mode.
    // A noscript node parses differently when scripting is enabled, so avoid
    // rewriting author markup in that case.
    if !document.select("noscript, template:not([data-desegnos-model])").exists() {
        let reparsed = dom_query::Document::from(expected.as_ref());
        if reparsed.quirks_mode.get() == mode && reparsed.html() == expected {
            return Ok(Some(expected.to_string()));
        }
    }
    Err(unsafe_removal())
}

pub(crate) fn clean_removed_code(
    before: &PageCode, html: Option<String>, removed: &BTreeSet<Uuid>,
) -> Option<PageCode> {
    use crate::authored_geometry::remove_layer_listeners;
    use crate::page_code::{RemovedHooks, remove_layer_css};
    let current = html.as_deref().unwrap_or(&before.html);
    let document = dom_query::Document::from(current);
    let mut live_names = HashSet::new();
    let mut live_classes = HashSet::new();
    let mut removed = removed.clone();
    let mut pending = vec![document.root()];
    while let Some(node) = pending.pop() {
        pending.extend(node.children_it(false));
        if let Some(id) = node.attr("id") {
            live_names.insert(id.to_ascii_lowercase());
        }
        if let Some(classes) = node.attr("class") {
            live_classes.extend(
                classes
                    .split_ascii_whitespace()
                    .map(str::to_ascii_lowercase),
            );
        }
        for attr in ["data-d", "data-desegnos-id"] {
            if let Some(id) = node.attr(attr).and_then(|id| Uuid::parse_str(&id).ok()) {
                removed.remove(&id);
            }
        }
        // Inert now, but template contents may render later. Their hooks
        // still own their styles even when absent from querySelector today.
        if let Some(Some(template)) = node.query(|node| node.as_element().and_then(|el| el.template_contents)) {
            pending.push(dom_query::NodeRef::new(template, node.tree));
        }
    }
    let (html_ids, removed_classes) = if html.is_some() {
        let before_doc = dom_query::Document::from(before.html.as_str());
        let ids = before_doc
            .select("[id]")
            .nodes()
            .iter()
            .filter_map(|node| node.attr("id"))
            .filter(|id| !id.is_empty() && !live_names.contains(&id.to_ascii_lowercase()))
            .map(|id| id.to_string())
            .collect();
        let classes = before_doc
            .select("[class]")
            .nodes()
            .iter()
            .filter_map(|node| node.attr("class"))
            .flat_map(|classes| {
                classes
                    .split_ascii_whitespace()
                    .map(str::to_ascii_lowercase)
                    .collect::<Vec<_>>()
            })
            .filter(|class| {
                !class.is_empty()
                    && !live_classes.contains(class)
                    && !before.js.contains(class.as_str())
            })
            .collect();
        (ids, classes)
    } else {
        (HashSet::new(), HashSet::new())
    };
    let hooks = RemovedHooks {
        layers: &removed,
        html_ids,
        live_classes,
        removed_classes,
    };
    let css = remove_layer_css(&before.css, &hooks);
    let js = remove_layer_listeners(&before.js, &hooks);

    // Inline author sheets/scripts are the same source code as the tabs.
    // Rewrite exact raw text only when it is unambiguous and the changed
    // DOM proves no markup outside the intended node was affected.
    let mut inline = Vec::new();
    for node in document.select("style,script:not([src])").nodes() {
        let text = node.text();
        if text.is_empty() {
            continue;
        }
        let kind = node.node_name();
        let mime = node.attr("type");
        let next = match (kind.as_deref(), mime.as_deref().map(str::trim)) {
            (Some("style"), None | Some("" | "text/css")) => remove_layer_css(&text, &hooks),
            (Some("script"), None | Some("" | "text/javascript" | "application/javascript")) => {
                remove_layer_listeners(&text, &hooks)
            }
            _ => None,
        };
        if let Some(next) = next {
            let mut matches = current.match_indices(text.as_ref());
            if let (Some((at, _)), None) = (matches.next(), matches.next()) {
                inline.push((at..at + text.len(), next, *node));
            }
        }
    }
    inline.sort_unstable_by_key(|(range, _, _)| range.start);
    let inline = if !inline.is_empty()
        && !inline.windows(2).any(|pair| pair[0].0.end > pair[1].0.start)
    {
        let mut candidate = current.to_owned();
        for (range, text, node) in inline.into_iter().rev() {
            candidate.replace_range(range, &text);
            node.set_text(text);
        }
        let parsed = dom_query::Document::from(candidate.as_str());
        (parsed.quirks_mode.get() == document.quirks_mode.get() && parsed.html() == document.html())
            .then_some(candidate)
    } else {
        None
    };
    if inline.is_none() && html.is_none() && css.is_none() && js.is_none() {
        return None;
    }
    Some(PageCode {
        html: inline.or(html).unwrap_or_else(|| before.html.clone()),
        css: css.unwrap_or_else(|| before.css.clone()),
        js: js.unwrap_or_else(|| before.js.clone()),
    })
}

fn collect_code_uuids(source: &str, out: &mut BTreeSet<Uuid>) {
    let bytes = source.as_bytes();
    for marker in ["data-d=\"", "data-desegnos-id=\"", "data-d='", "data-desegnos-id='", ".d-", "desegnos-position:"] {
        let mut cursor = 0;
        while let Some(pos) = source[cursor..].find(marker) {
            let start = cursor + pos + marker.len();
            let rest = source[start..].trim_start();
            if rest.len() >= 36
                && bytes.len() >= start
                && let Some(candidate) = rest.get(..36)
                && let Ok(id) = Uuid::parse_str(candidate)
            {
                out.insert(id);
            }
            cursor = start;
        }
    }
}

fn strip_pseudo_for_match(selector: &str) -> String {
    let mut out = String::with_capacity(selector.len());
    let mut chars = selector.chars().peekable();
    let mut bracket = 0usize;
    let mut quote: Option<char> = None;
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            out.push(ch);
            if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                out.push(ch);
            }
            '[' => {
                bracket += 1;
                out.push(ch);
            }
            ']' => {
                bracket = bracket.saturating_sub(1);
                out.push(ch);
            }
            ':' if bracket == 0 => {
                // Skip pseudo-element/class name and optional (...) arguments.
                if chars.peek() == Some(&':') {
                    chars.next();
                }
                while chars
                    .peek()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                {
                    chars.next();
                }
                if chars.peek() == Some(&'(') {
                    let mut paren = 0usize;
                    for c in chars.by_ref() {
                        if c == '(' {
                            paren += 1;
                        } else if c == ')' {
                            paren = paren.saturating_sub(1);
                            if paren == 0 {
                                break;
                            }
                        }
                    }
                }
            }
            _ => out.push(ch),
        }
    }
    out.trim().to_owned()
}

fn selector_tokens_used_in_js(selector: &str, js: &str) -> bool {
    if js.trim().is_empty() {
        return false;
    }
    // Extract class names (`.foo`) and id names (`#bar`) and see if JS mentions them.
    let bytes = selector.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'.' || bytes[i] == b'#' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'-' || bytes[end] == b'_')
            {
                end += 1;
            }
            if end > start {
                let token = &selector[start..end];
                if js.contains(token) {
                    return true;
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
    false
}

fn is_nested_rule_at_rule(header: &str) -> bool {
    let lower = header.to_ascii_lowercase();
    for prefix in ["@media", "@layer", "@supports", "@container", "@scope"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if rest.is_empty()
                || rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '(')
            {
                return true;
            }
        }
    }
    false
}

fn prune_unused_css_rules_in_stylesheet(
    doc: &dom_query::Document,
    css: &str,
    js: &str,
) -> (String, usize) {
    let mut current = css.to_owned();
    let blocks = crate::page_code::scan_blocks(&current);
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let mut removed_count = 0usize;

    for block in &blocks {
        let header = current[block.header_start..block.header_end].trim();
        if header.is_empty() {
            continue;
        }
        if is_nested_rule_at_rule(header) {
            let body = &current[block.body_start..block.body_end];
            let (pruned_body, sub_removed) = prune_unused_css_rules_in_stylesheet(doc, body, js);
            if sub_removed > 0 {
                removed_count += sub_removed;
                if pruned_body.trim().is_empty() {
                    let mut end = block.block_end;
                    if current[end..].starts_with("\r\n") {
                        end += 2;
                    } else if current[end..].starts_with('\n') {
                        end += 1;
                    }
                    edits.push((block.header_start..end, String::new()));
                } else {
                    edits.push((block.body_start..block.body_end, pruned_body));
                }
            }
            continue;
        }
        if header.starts_with('@')
            || header.contains(":root")
            || header == "*"
            || header == "html"
            || header == "body"
        {
            continue;
        }
        // Only prune rules that target specific classes, IDs, or data-d hooks.
        let targets_specific =
            header.contains('.') || header.contains('#') || header.contains("data-d");
        if !targets_specific {
            continue;
        }
        if selector_tokens_used_in_js(header, js) {
            continue;
        }
        let any_match = header.split(',').any(|part| {
            let cleaned = strip_pseudo_for_match(part.trim());
            if cleaned.is_empty() {
                return true;
            }
            doc.try_select(&cleaned)
                .is_some_and(|sel| !sel.nodes().is_empty())
        });
        if !any_match {
            let start = block.header_start;
            let mut end = block.block_end;
            if current[end..].starts_with("\r\n") {
                end += 2;
            } else if current[end..].starts_with('\n') {
                end += 1;
            }
            edits.push((start..end, String::new()));
            removed_count += 1;
        }
    }

    if !edits.is_empty() {
        for (range, replacement) in edits.into_iter().rev() {
            current.replace_range(range, &replacement);
        }
    }
    (current, removed_count)
}

fn starts_with_ascii_ci(bytes: &[u8], pos: usize, needle: &[u8]) -> bool {
    bytes
        .get(pos..pos + needle.len())
        .is_some_and(|slice| slice.eq_ignore_ascii_case(needle))
}

fn find_ascii_ci(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(from.min(bytes.len()));
    }
    let end = bytes.len().checked_sub(needle.len())?;
    if from > end {
        return None;
    }
    (from..=end).find(|&pos| bytes[pos..pos + needle.len()].eq_ignore_ascii_case(needle))
}

fn skip_html_tag(bytes: &[u8], start: usize) -> Option<usize> {
    let mut j = start;
    let mut quote: Option<u8> = None;
    while j < bytes.len() {
        let b = bytes[j];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(j);
        }
        j += 1;
    }
    None
}

pub(crate) fn find_inline_style_blocks(html: &str) -> Vec<(usize, usize, usize, usize)> {
    // Returns (tag_start, body_start, body_end, tag_end) for each <style>...</style> block,
    // skipping HTML comments, rawtext/RCDATA elements (<script>, <textarea>, <title>, <xmp>,
    // <iframe>, <noembed>, <noframes>), and quoted attribute values inside HTML tags.
    const SKIP_RAW_ELEMENTS: &[&[u8]] = &[
        b"script",
        b"textarea",
        b"title",
        b"xmp",
        b"iframe",
        b"noembed",
        b"noframes",
    ];
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if starts_with_ascii_ci(bytes, i, b"<!--") {
            i = find_ascii_ci(bytes, i + 4, b"-->")
                .map_or(bytes.len(), |pos| pos + 3);
            continue;
        }
        if let Some(&tag) = SKIP_RAW_ELEMENTS.iter().find(|&&tag| {
            starts_with_ascii_ci(bytes, i + 1, tag)
                && bytes
                    .get(i + 1 + tag.len())
                    .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
        }) {
            let Some(open_gt) = skip_html_tag(bytes, i + 1 + tag.len()) else {
                break;
            };
            let mut close_needle = Vec::with_capacity(2 + tag.len());
            close_needle.extend_from_slice(b"</");
            close_needle.extend_from_slice(tag);
            let mut search = open_gt + 1;
            let mut next_i = bytes.len();
            while let Some(close_pos) = find_ascii_ci(bytes, search, &close_needle) {
                let after = close_pos + close_needle.len();
                if bytes
                    .get(after)
                    .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>')
                {
                    next_i = bytes[after..]
                        .iter()
                        .position(|&b| b == b'>')
                        .map_or(bytes.len(), |off| after + off + 1);
                    break;
                }
                search = after;
            }
            i = next_i;
            continue;
        }
        if starts_with_ascii_ci(bytes, i, b"<style")
            && bytes
                .get(i + 6)
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
        {
            let tag_start = i;
            let Some(open_gt) = skip_html_tag(bytes, i + 6) else {
                break;
            };
            let body_start = open_gt + 1;
            let mut search = body_start;
            let mut found_close = None;
            while let Some(close_pos) = find_ascii_ci(bytes, search, b"</style") {
                if bytes
                    .get(close_pos + 7)
                    .is_some_and(|b| b.is_ascii_whitespace() || *b == b'>')
                {
                    if let Some(gt_off) = bytes[close_pos + 7..].iter().position(|&b| b == b'>') {
                        found_close = Some((close_pos, close_pos + 7 + gt_off + 1));
                    }
                    break;
                }
                search = close_pos + 7;
            }
            let Some((body_end, tag_end)) = found_close else {
                break;
            };
            out.push((tag_start, body_start, body_end, tag_end));
            i = tag_end;
            continue;
        }
        if bytes
            .get(i + 1)
            .is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'/' | b'!' | b'?'))
        {
            if let Some(gt) = skip_html_tag(bytes, i + 1) {
                i = gt + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn remove_unused_css_rules_and_keyframes(
    html: &str,
    css: &str,
    js: &str,
    extra_css_refs: &str,
) -> (String, usize) {
    let wrapped = if html.contains("desegnos-page") {
        html.to_owned()
    } else {
        format!("<div class=\"desegnos-viewport\"><div class=\"desegnos-page\">{html}</div></div>")
    };
    let doc = dom_query::Document::from(wrapped.as_str());

    // Pass 1: remove class/ID/attribute CSS rules (including inside @media/@layer/@supports)
    // that match zero elements in HTML and aren't in JS.
    let (mut current, mut removed_count) = prune_unused_css_rules_in_stylesheet(&doc, css, js);

    // Pass 2: remove unused or duplicate `@keyframes <name>` blocks.
    let blocks = crate::page_code::scan_blocks(&current);
    let mut kf_blocks: Vec<(String, std::ops::Range<usize>)> = Vec::new();
    for block in &blocks {
        let header = current[block.header_start..block.header_end].trim();
        let rest = header
            .strip_prefix("@keyframes")
            .or_else(|| header.strip_prefix("@-webkit-keyframes"));
        if let Some(rest) = rest {
            let name = rest.trim().trim_matches(|c| c == '"' || c == '\'').trim();
            if !name.is_empty() {
                let mut end = block.block_end;
                if current[end..].starts_with("\r\n") {
                    end += 2;
                } else if current[end..].starts_with('\n') {
                    end += 1;
                }
                kf_blocks.push((name.to_owned(), block.header_start..end));
            }
        }
    }
    if !kf_blocks.is_empty() {
        // Build CSS text excluding all @keyframes definitions so self-references don't count.
        let mut non_kf_css = current.clone();
        for (_, range) in kf_blocks.iter().rev() {
            non_kf_css.replace_range(range.clone(), "");
        }
        let mut seen_used = HashSet::new();
        let mut kf_drop: Vec<std::ops::Range<usize>> = Vec::new();
        // Keep only the last definition of each actually-referenced keyframe name.
        for (name, range) in kf_blocks.iter().rev() {
            let used = non_kf_css.contains(name.as_str())
                || extra_css_refs.contains(name.as_str())
                || html.contains(name.as_str())
                || js.contains(name.as_str());
            if !used || !seen_used.insert(name.clone()) {
                kf_drop.push(range.clone());
            }
        }
        if !kf_drop.is_empty() {
            kf_drop.sort_unstable_by_key(|r| r.start);
            removed_count += kf_drop.len();
            for range in kf_drop.into_iter().rev() {
                current.replace_range(range, "");
            }
        }
    }

    (current, removed_count)
}

/// Find any element hooks (`data-d` / `data-desegnos-id` / `.d-<id>` / placement rules)
/// in `code` whose UUID is no longer in `live_ids`, plus unused class/ID CSS rules and
/// unused or duplicate `@keyframes` blocks, and safely remove them.
pub fn clean_orphaned_code(
    code: &PageCode,
    live_ids: &BTreeSet<Uuid>,
) -> Result<Option<(PageCode, usize)>> {
    let mut referenced = BTreeSet::new();
    let doc = dom_query::Document::from(code.html.as_str());
    for node in doc.select("[data-d],[data-desegnos-id]").nodes() {
        for attr in ["data-d", "data-desegnos-id"] {
            if let Some(id) = node.attr(attr).and_then(|v| Uuid::parse_str(&v).ok()) {
                referenced.insert(id);
            }
        }
    }
    collect_code_uuids(&code.html, &mut referenced);
    collect_code_uuids(&code.css, &mut referenced);
    collect_code_uuids(&code.js, &mut referenced);

    let orphaned: BTreeSet<Uuid> = referenced.difference(live_ids).copied().collect();
    let mut total_removed = 0usize;
    let mut working = code.clone();

    if !orphaned.is_empty() {
        // Never delete an orphaned HTML ancestor that wraps a live element.
        let mut unsafe_ancestors = BTreeSet::new();
        for node in doc.select("[data-d],[data-desegnos-id]").nodes() {
            let is_live = ["data-d", "data-desegnos-id"]
                .into_iter()
                .any(|attr| {
                    node.attr(attr)
                        .and_then(|v| Uuid::parse_str(&v).ok())
                        .is_some_and(|id| live_ids.contains(&id))
                });
            if !is_live {
                continue;
            }
            let mut ancestor = node.parent();
            while let Some(curr) = ancestor {
                for attr in ["data-d", "data-desegnos-id"] {
                    if let Some(id) = curr.attr(attr).and_then(|v| Uuid::parse_str(&v).ok()) {
                        unsafe_ancestors.insert(id);
                    }
                }
                ancestor = curr.parent();
            }
        }
        let safe_html_orphans: BTreeSet<Uuid> = orphaned
            .difference(&unsafe_ancestors)
            .copied()
            .collect();
        let html = if safe_html_orphans.is_empty() {
            None
        } else {
            remove_authored_elements(&working.html, &safe_html_orphans, live_ids).ok().flatten()
        };
        if let Some(cleaned) = clean_removed_code(&working, html, &orphaned)
            && cleaned != working
        {
            total_removed += orphaned.len();
            working = cleaned;
        }
    }

    let (pruned_css, css_removed) =
        remove_unused_css_rules_and_keyframes(&working.html, &working.css, &working.js, "");
    if css_removed > 0 && pruned_css != working.css {
        working.css = pruned_css;
        total_removed += css_removed;
    }

    // Also prune unused rules and keyframes inside inline <style> tags in HTML.
    let style_blocks = find_inline_style_blocks(&working.html);
    if !style_blocks.is_empty() {
        let mut html_edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        let mut style_removed_total = 0usize;
        for &(tag_start, body_start, body_end, tag_end) in &style_blocks {
            let body = &working.html[body_start..body_end];
            if body.trim().is_empty() {
                continue;
            }
            // Exclude this <style> block's own text from the HTML passed for @keyframes
            // reference detection so a dead @keyframes doesn't self-match.
            let mut html_without_block =
                String::with_capacity(working.html.len() - (body_end - body_start));
            html_without_block.push_str(&working.html[..body_start]);
            html_without_block.push_str(&working.html[body_end..]);
            let (pruned_body, removed) = remove_unused_css_rules_and_keyframes(
                &html_without_block,
                body,
                &working.js,
                &working.css,
            );
            if removed > 0 && pruned_body != body {
                style_removed_total += removed;
                let open_tag = &working.html[tag_start..body_start];
                let has_hooks = open_tag.contains("data-d")
                    || open_tag.contains("id=")
                    || open_tag.contains("class=");
                if pruned_body.trim().is_empty() && !has_hooks {
                    let mut end = tag_end;
                    if working.html[end..].starts_with("\r\n") {
                        end += 2;
                    } else if working.html[end..].starts_with('\n') {
                        end += 1;
                    }
                    html_edits.push((tag_start..end, String::new()));
                } else {
                    html_edits.push((body_start..body_end, pruned_body));
                }
            }
        }
        if !html_edits.is_empty() {
            for (range, replacement) in html_edits.into_iter().rev() {
                working.html.replace_range(range, &replacement);
            }
            total_removed += style_removed_total;
        }
    }

    if working == *code || total_removed == 0 {
        return Ok(None);
    }
    Ok(Some((working, total_removed)))
}

fn escape_html_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthoredTextStatus {
    NoHook,
    Editable(String),
    Uneditable,
}

/// Inspect whether an authored HTML element has text that `sync_authored_content`
/// can safely edit from Properties or inline text editing.
pub fn authored_editable_text(html: &str, id: Uuid, allow_empty: bool) -> AuthoredTextStatus {
    let document = dom_query::Document::from(html);
    let matches = document.select(&format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]"));
    let node = match matches.nodes() {
        [] => return AuthoredTextStatus::NoHook,
        [node]
            if node.node_name().as_deref() == Some("template")
                && node.attr(MODEL_SLOT).is_some() =>
        {
            return AuthoredTextStatus::NoHook;
        }
        [node] => *node,
        _ => return AuthoredTextStatus::Uneditable,
    };
    let Some(tag) = node.node_name() else {
        return AuthoredTextStatus::Uneditable;
    };
    if tag.as_ref() == "input" {
        return AuthoredTextStatus::Editable(
            node.attr("placeholder")
                .map(|value| value.to_string())
                .unwrap_or_default(),
        );
    }
    let unsafe_tag = |name: &str| {
        matches!(
            name,
            "script" | "style" | "template" | "iframe" | "noscript" | "xmp"
        )
    };
    if unsafe_tag(&tag)
        || node.descendants_it().any(|n| {
            n.node_name().is_some_and(|name| unsafe_tag(&name))
                || n.attr("data-d").is_some()
                || n.attr("data-desegnos-id").is_some()
        })
    {
        return AuthoredTextStatus::Uneditable;
    }
    let focused = focused_page_html(html, &[id]);
    let Some(slice) = focused.first() else {
        return AuthoredTextStatus::Uneditable;
    };
    let start = slice.element.as_ptr() as usize - html.as_ptr() as usize;
    let Some(close) = find_element_closing_tag_from(html, &id.to_string(), start)
        .filter(|&close| close >= start + slice.opening_tag.len() && close < start + slice.element.len())
    else {
        return AuthoredTextStatus::Uneditable;
    };
    let prefix = start + slice.opening_tag.len();
    let body = &html[prefix..close];
    let mut range = None;
    let mut cursor = 0;
    while cursor < body.len() {
        let end = body[cursor..].find('<').map_or(body.len(), |at| cursor + at);
        if !body[cursor..end].trim().is_empty() {
            if range.is_some() {
                return AuthoredTextStatus::Uneditable;
            }
            range = Some(cursor..end);
        }
        if end == body.len() {
            break;
        }
        cursor = if let Some(comment) = body[end..].strip_prefix("<!--") {
            let Some(comment_end) = comment.find("-->") else {
                return AuthoredTextStatus::Uneditable;
            };
            end + 4 + comment_end + 3
        } else {
            find_tag_end(body.as_bytes(), end + 1) + 1
        };
    }
    let mut leaves = node
        .descendants()
        .into_iter()
        .filter(|n| n.is_text() && !n.text().trim().is_empty());
    match (leaves.next(), leaves.next(), range) {
        (Some(leaf), None, Some(_)) => {
            AuthoredTextStatus::Editable(leaf.text().trim().to_owned())
        }
        (None, None, None) if allow_empty && body.trim().is_empty() => {
            AuthoredTextStatus::Editable(String::new())
        }
        _ => AuthoredTextStatus::Uneditable,
    }
}

#[derive(Default)]
pub(crate) struct AuthoredContentEdit<'a> {
    pub text: Option<&'a str>,
    pub address: Option<Option<&'a str>>,
    pub image_src: Option<Option<&'a str>>,
    pub input_type: Option<crate::InputType>,
    pub select: Option<(&'a [String], &'a str)>,
}

/// Change only the corresponding content and attributes on a real authored
/// node. Never replace composite markup or reserialize the rest of the page.
pub(crate) fn sync_authored_content(
    code: &mut PageCode, id: Uuid, edit: AuthoredContentEdit<'_>,
) -> Result<()> {
    let AuthoredContentEdit { text, address, image_src, input_type, select } = edit;
    if text.is_none() && address.is_none() && image_src.is_none() && input_type.is_none() && select.is_none() {
        return Ok(());
    }
    let unsupported = || crate::Error(
        "This layer has custom HTML that can't be changed safely from Properties. Edit its content in Code.".into(),
    );
    let document = dom_query::Document::from(code.html.as_str());
    let matches = document.select(&format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]"));
    let node = match matches.nodes() {
        [] => return Ok(()), // deliberately omitted model layer
        [node] if node.node_name().as_deref() == Some("template") && node.attr(MODEL_SLOT).is_some() => return Ok(()),
        [node] => *node,
        _ => return Err(unsupported()),
    };
    let focused = focused_page_html(&code.html, &[id]);
    let slice = focused.first().ok_or_else(unsupported)?;
    let start = slice.element.as_ptr() as usize - code.html.as_ptr() as usize;
    let mut candidate = code.html.clone();
    let tag = node.node_name().ok_or_else(unsupported)?;
    if tag.as_ref() == "button"
        && let Some(Some(url)) = address
        && input_type.is_none()
        && image_src.is_none()
        && select.is_none()
    {
        let close = find_element_closing_tag_from(&code.html, &id.to_string(), start)
            .filter(|&close| {
                close >= start + slice.opening_tag.len() && close < start + slice.element.len()
            })
            .ok_or_else(unsupported)?;
        let mut attrs_html = String::new();
        for attr in node.attrs() {
            let name = attr.name.local.as_ref();
            if name.eq_ignore_ascii_case("type") || name.eq_ignore_ascii_case("href") {
                continue;
            }
            attrs_html.push(' ');
            attrs_html.push_str(name);
            attrs_html.push_str("=\"");
            attrs_html.push_str(&escape_html_text(attr.value.as_ref()).replace('"', "&quot;"));
            attrs_html.push('"');
        }
        attrs_html.push_str(&format!(
            " href=\"{}\"",
            escape_html_text(url).replace('"', "&quot;")
        ));
        let inner = match text {
            Some(next_text) => escape_html_text(next_text),
            None => code.html[start + slice.opening_tag.len()..close].to_owned(),
        };
        let has_css_prop = |prop: &str| {
            crate::authored_geometry::resolve_element_css_property_for_width(
                &code.html,
                &code.css,
                id,
                prop,
                1440.0,
            )
            .is_some()
        };
        let has_decoration = has_css_prop("text-decoration") || has_css_prop("text-decoration-line");
        let has_text_align = has_css_prop("text-align");
        let has_box_sizing = has_css_prop("box-sizing");
        code.css = extend_button_tag_selectors_for_link(&code.css, &document, id);
        let replacement = format!("<a{attrs_html}>{inner}</a>");
        candidate.replace_range(start..start + slice.element.len(), &replacement);
        code.html = candidate;
        let mut css_changes = std::collections::BTreeMap::new();
        if !has_decoration {
            css_changes.insert("text-decoration".into(), Some("none".into()));
        }
        if !has_text_align {
            css_changes.insert("text-align".into(), Some("center".into()));
        }
        if !has_box_sizing {
            css_changes.insert("box-sizing".into(), Some("border-box".into()));
        }
        if !css_changes.is_empty() {
            crate::page_code::patch_inspector_code(code, id, css_changes);
        }
        return Ok(());
    }
    let mut attrs = Vec::new();
    if let Some(input) = input_type {
        if tag.as_ref() != "input" { return Err(unsupported()); }
        attrs.push(("type", Some(input.html_keyword())));
    }
    if let Some(address) = address {
        let attr = match tag.as_ref() {
            "a" => "href",
            "iframe" if !node.has_attr("srcdoc") && !node.has_attr("data-desegnos-embed-src") => "src",
            "video" | "audio" if !node.descendants_it().any(|child| child.node_name().as_deref() == Some("source")) => "src",
            _ => return Err(unsupported()),
        };
        attrs.push((attr, address));
    }
    let mut box_bg_image: Option<Option<&str>> = None;
    if let Some(src) = image_src {
        if tag.as_ref() == "img" {
            if node.has_attr("srcset")
                || node.parent().is_some_and(|parent| parent.node_name().as_deref() == Some("picture"))
            {
                return Err(unsupported());
            }
            attrs.push(("src", src));
        } else if matches!(
            tag.as_ref(),
            "div" | "section" | "article" | "aside" | "header" | "footer" | "main" | "figure"
        ) {
            box_bg_image = Some(src);
        } else {
            return Err(unsupported());
        }
    }
    let closing = || find_element_closing_tag_from(&code.html, &id.to_string(), start)
        .filter(|&close| close >= start + slice.opening_tag.len() && close < start + slice.element.len())
        .ok_or_else(unsupported);
    if let Some((options, selected)) = select {
        let simple = tag.as_ref() == "select" && !node.has_attr("multiple") && node.children().into_iter().all(|child| {
            (child.is_text() && child.text().trim().is_empty())
                || (child.node_name().as_deref() == Some("option")
                    && child.attrs().into_iter().all(|attr| attr.name.local.as_ref() == "selected")
                    && child.children().into_iter().all(|n| n.is_text()))
        });
        if !simple { return Err(unsupported()); }
        let mut content = String::new();
        for option in options {
            content.push_str(if option == selected { "<option selected>" } else { "<option>" });
            content.push_str(&escape_html_text(option));
            content.push_str("</option>");
        }
        node.set_html(content.as_str());
        candidate.replace_range(start + slice.opening_tag.len()..closing()?, &content);
    } else if let Some(text) = text.filter(|_| tag.as_ref() == "input") {
        attrs.push(("placeholder", Some(text)));
    } else if let Some(text) = text {
        let unsafe_tag = |name: &str| matches!(name, "script" | "style" | "template" | "iframe" | "noscript" | "xmp");
        if node.node_name().is_some_and(|name| unsafe_tag(&name))
            || node.descendants_it().any(|n| n.node_name().is_some_and(|name| unsafe_tag(&name))
                || n.attr("data-d").is_some() || n.attr("data-desegnos-id").is_some())
        {
            return Err(unsupported());
        }
        let close = closing()?;
        let prefix = start + slice.opening_tag.len();
        let body = &code.html[prefix..close];
        let mut range = None;
        let mut cursor = 0;
        while cursor < body.len() {
            let end = body[cursor..].find('<').map_or(body.len(), |at| cursor + at);
            if !body[cursor..end].trim().is_empty() {
                if range.is_some() { return Err(unsupported()); }
                range = Some(cursor..end);
            }
            if end == body.len() { break; }
            cursor = if let Some(comment) = body[end..].strip_prefix("<!--") {
                end + 4 + comment.find("-->").ok_or_else(unsupported)? + 3
            } else {
                find_tag_end(body.as_bytes(), end + 1) + 1
            };
        }
        // The lazy DOM iterator holds a tree borrow; collect the node handles
        // before mutating the selected text node.
        let mut leaves = node.descendants().into_iter().filter(|n| n.is_text() && !n.text().trim().is_empty());
        match (leaves.next(), leaves.next(), range) {
            (Some(leaf), None, Some(range)) => {
                let original = &body[range.clone()];
                let is_desegnos_layer = slice.opening_tag.contains("data-desegnos-layer");
                let leading = original.len() - original.trim_start().len();
                let trailing = original.len() - original.trim_end().len();
                let keep_leading = !is_desegnos_layer
                    && leading > 0
                    && !text.starts_with(char::is_whitespace);
                let keep_trailing = !is_desegnos_layer
                    && keep_leading
                    && trailing > 0
                    && !text.ends_with('\n')
                    && original[original.len() - trailing..]
                        .bytes()
                        .filter(|&b| b == b'\n')
                        .count()
                        <= 1;
                let from = if keep_leading {
                    prefix + range.start + leading
                } else {
                    prefix + range.start
                };
                let to = if keep_trailing {
                    prefix + range.end - trailing
                } else {
                    prefix + range.end
                };
                leaf.set_text(format!("{}{}{}", &code.html[prefix + range.start..from], text, &code.html[to..prefix + range.end]));
                candidate.replace_range(from..to, &escape_html_text(text));
            }
            (None, None, None) if body.trim().is_empty() => {
                node.set_text(format!("{body}{text}"));
                candidate.insert_str(close, &escape_html_text(text));
            }
            _ => return Err(unsupported()),
        }
    }
    let mut attr_edits = Vec::new();
    let insertion = slice.opening_tag.strip_suffix("/>").map_or(slice.opening_tag.len() - 1, str::len);
    for (attr, value) in attrs {
        if let Some(value) = value { node.set_attr(attr, value); } else { node.remove_attr(attr); }
        let span = opening_attribute_span(slice.opening_tag, attr)?;
        let replacement = value.map(|v| format!(
            "{}{attr}=\"{}\"", if span.is_some() { "" } else { " " },
            escape_html_text(v).replace('"', "&quot;"),
        )).unwrap_or_default();
        attr_edits.push((span.unwrap_or(insertion..insertion), replacement));
    }
    attr_edits.sort_by_key(|(span, _)| span.start);
    for (span, replacement) in attr_edits.into_iter().rev() {
        candidate.replace_range(start + span.start..start + span.end, &replacement);
    }
    // Source edits must match the exact DOM change, even with parser recovery
    // or nested markup. Refuse rather than reserializing surrounding source.
    let parsed = dom_query::Document::from(candidate.as_str());
    if parsed.quirks_mode.get() != document.quirks_mode.get() || parsed.html() != document.html() {
        return Err(unsupported());
    }
    code.html = candidate;
    if let Some(bg_src) = box_bg_image {
        let mut css_changes = std::collections::BTreeMap::new();
        if let Some(url) = bg_src {
            let escaped = escape_html_text(url).replace('"', "%22");
            css_changes.insert("background-image".into(), Some(format!("url(\"{escaped}\")")));
            css_changes.insert("background-size".into(), Some("cover".into()));
            css_changes.insert("background-position".into(), Some("center".into()));
            css_changes.insert("background-repeat".into(), Some("no-repeat".into()));
        } else {
            css_changes.insert("background-image".into(), None);
            css_changes.insert("background-size".into(), None);
            css_changes.insert("background-position".into(), None);
            css_changes.insert("background-repeat".into(), None);
        }
        crate::page_code::patch_inspector_code(code, id, css_changes);
    }
    Ok(())
}

fn extend_button_tag_selectors_for_link(
    css: &str,
    document: &dom_query::Document,
    id: Uuid,
) -> String {
    if !css.to_ascii_lowercase().contains("button") {
        return css.to_owned();
    }
    let id_str = id.to_string();
    rewrite_button_selectors_in_css(css, document, &id_str)
}

fn rewrite_button_selectors_in_css(
    css: &str,
    document: &dom_query::Document,
    id_str: &str,
) -> String {
    let bytes = css.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;
    let mut seg_start = 0;
    while i < len {
        // Skip comments
        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        // Skip strings
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            while i < len && bytes[i] != quote {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if i < len {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b';' {
            i += 1;
            out.push_str(&css[seg_start..i]);
            seg_start = i;
            continue;
        }
        if bytes[i] == b'{' {
            let header = &css[seg_start..i];
            let body_start = i + 1;
            let mut depth = 1usize;
            let mut j = body_start;
            while j < len && depth > 0 {
                if j + 1 < len && bytes[j] == b'/' && bytes[j + 1] == b'*' {
                    j += 2;
                    while j + 1 < len && !(bytes[j] == b'*' && bytes[j + 1] == b'/') {
                        j += 1;
                    }
                    j = (j + 2).min(len);
                    continue;
                }
                if bytes[j] == b'"' || bytes[j] == b'\'' {
                    let quote = bytes[j];
                    j += 1;
                    while j < len && bytes[j] != quote {
                        if bytes[j] == b'\\' && j + 1 < len {
                            j += 2;
                        } else {
                            j += 1;
                        }
                    }
                    if j < len {
                        j += 1;
                    }
                    continue;
                }
                match bytes[j] {
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    _ => {}
                }
                j += 1;
            }
            let body_end = if depth == 0 { j - 1 } else { j };
            let trimmed_header = header.trim_start();
            if trimmed_header.starts_with('@') {
                let lower = trimmed_header.to_ascii_lowercase();
                let nested_rules = lower.starts_with("@media")
                    || lower.starts_with("@supports")
                    || lower.starts_with("@layer")
                    || lower.starts_with("@container");
                out.push_str(header);
                out.push('{');
                if nested_rules {
                    out.push_str(&rewrite_button_selectors_in_css(
                        &css[body_start..body_end],
                        document,
                        id_str,
                    ));
                } else {
                    out.push_str(&css[body_start..body_end]);
                }
                if depth == 0 {
                    out.push('}');
                }
            } else {
                let rewritten_header =
                    extend_selector_list_for_linked_button(header, document, id_str);
                out.push_str(&rewritten_header);
                out.push('{');
                out.push_str(&css[body_start..body_end]);
                if depth == 0 {
                    out.push('}');
                }
            }
            i = j;
            seg_start = j;
            continue;
        }
        i += 1;
    }
    if seg_start < len {
        out.push_str(&css[seg_start..]);
    }
    out
}

fn extend_selector_list_for_linked_button(
    header: &str,
    document: &dom_query::Document,
    id_str: &str,
) -> String {
    if !header.to_ascii_lowercase().contains("button") {
        return header.to_owned();
    }
    // Preserve leading whitespace/comments before the first selector.
    let leading_len = header.len() - header.trim_start().len();
    let trailing_len = header.len() - header.trim_end().len();
    let core = header.trim();
    if core.is_empty() {
        return header.to_owned();
    }
    let selectors = split_top_level_commas(core);
    let mut additions = Vec::new();
    for sel in &selectors {
        if let Some(anchor_sel) = button_selector_to_anchor(sel.trim(), document, id_str)
            && !selectors.iter().any(|existing| existing.trim() == anchor_sel)
            && !additions.iter().any(|added| added == &anchor_sel)
        {
            additions.push(anchor_sel);
        }
    }
    if additions.is_empty() {
        return header.to_owned();
    }
    let mut out = String::with_capacity(header.len() + 64);
    out.push_str(&header[..leading_len]);
    out.push_str(core);
    for added in additions {
        out.push_str(", ");
        out.push_str(&added);
    }
    out.push_str(&header[header.len() - trailing_len..]);
    out
}

fn split_top_level_commas(input: &str) -> Vec<&str> {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b',' if paren == 0 && bracket == 0 => {
                out.push(&input[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&input[start..]);
    out
}

fn button_selector_to_anchor(
    selector: &str,
    document: &dom_query::Document,
    id_str: &str,
) -> Option<String> {
    // Find the start of the last compound selector (after the last top-level combinator).
    let bytes = selector.as_bytes();
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut subject_start = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'+' | b'~'
                if paren == 0 && bracket == 0 =>
            {
                let mut next = i + 1;
                while next < bytes.len()
                    && matches!(bytes[next], b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'+' | b'~')
                {
                    next += 1;
                }
                if next < bytes.len() {
                    subject_start = next;
                }
                i = next;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    let subject = &selector[subject_start..];
    if subject.len() < 6 || !subject[..6].eq_ignore_ascii_case("button") {
        return None;
    }
    let rest = &subject[6..];
    if let Some(first) = rest.as_bytes().first()
        && !matches!(*first, b'.' | b'#' | b'[' | b':')
    {
        return None;
    }
    // Strip pseudo-elements and dynamic pseudo-classes from the subject to test
    // whether this selector matched our target <button> in the pre-conversion DOM.
    let match_subject = strip_dynamic_pseudos(subject);
    let match_selector = format!("{}{}", &selector[..subject_start], match_subject);
    let matches_target = document.select(&match_selector).nodes().iter().any(|node| {
        node.attr("data-d").as_deref() == Some(id_str)
            || node.attr("data-desegnos-id").as_deref() == Some(id_str)
    });
    if !matches_target {
        return None;
    }
    // Scope the added `a` selector to this converted element using zero-specificity
    // `:where(...)` so selector specificity stays identical to `button...` and
    // unrelated `<a>` elements sharing the same class never inherit button rules.
    let hook_attr = if node_has_attr(document, id_str, "data-d") {
        format!("[data-d=\"{id_str}\"]")
    } else {
        format!("[data-desegnos-id=\"{id_str}\"]")
    };
    let already_scoped = rest.contains(&hook_attr);
    let anchor_subject = if already_scoped {
        format!("a{rest}")
    } else {
        let pseudo_offset = first_pseudo_offset(rest);
        let (base_rest, pseudos) = rest.split_at(pseudo_offset);
        format!("a{base_rest}:where({hook_attr}){pseudos}")
    };
    Some(format!("{}{}", &selector[..subject_start], anchor_subject))
}

fn node_has_attr(document: &dom_query::Document, id_str: &str, attr: &str) -> bool {
    document
        .select(&format!("[{attr}=\"{id_str}\"]"))
        .nodes()
        .first()
        .is_some()
}

fn first_pseudo_offset(rest: &str) -> usize {
    let bytes = rest.as_bytes();
    let mut bracket = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b':' if bracket == 0 => return i,
            _ => {}
        }
        i += 1;
    }
    rest.len()
}

fn strip_dynamic_pseudos(subject: &str) -> &str {
    let bytes = subject.as_bytes();
    let mut bracket = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b':' if bracket == 0 => {
                let tail = &subject[i..];
                if tail.starts_with("::")
                    || tail.starts_with(":hover")
                    || tail.starts_with(":focus")
                    || tail.starts_with(":active")
                    || tail.starts_with(":visited")
                    || tail.starts_with(":link")
                    || tail.starts_with(":before")
                    || tail.starts_with(":after")
                {
                    return &subject[..i];
                }
            }
            _ => {}
        }
        i += 1;
    }
    subject
}

fn opening_attribute_span(tag: &str, expected: &str) -> Result<Option<std::ops::Range<usize>>> {
    let bytes = tag.as_bytes();
    let mut cursor = 1;
    while bytes.get(cursor).is_some_and(|c| !c.is_ascii_whitespace() && *c != b'>') {
        cursor += 1;
    }
    let mut found = None;
    while let Some(byte) = bytes.get(cursor) {
        if *byte == b'>' || *byte == b'/' { break; }
        if byte.is_ascii_whitespace() { cursor += 1; continue; }
        let start = cursor;
        while bytes.get(cursor).is_some_and(|c| !c.is_ascii_whitespace() && !matches!(c, b'=' | b'>' | b'/')) {
            cursor += 1;
        }
        if cursor == start { break; }
        let name = &tag[start..cursor];
        let mut end = cursor;
        while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) { cursor += 1; }
        if bytes.get(cursor) == Some(&b'=') {
            cursor += 1;
            while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) { cursor += 1; }
            if let Some(&quote @ (b'\"' | b'\'')) = bytes.get(cursor) {
                cursor += 1;
                while bytes.get(cursor).is_some_and(|&c| c != quote) { cursor += 1; }
                cursor = (cursor + 1).min(bytes.len());
            } else {
                while bytes.get(cursor).is_some_and(|c| !c.is_ascii_whitespace() && *c != b'>') { cursor += 1; }
            }
            end = cursor;
        }
        if name.eq_ignore_ascii_case(expected) && found.replace(start..end).is_some() {
            return Err(crate::Error("This element has duplicate HTML attributes. Edit it in Code.".into()));
        }
    }
    Ok(found)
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

pub(crate) fn find_element_closing_tag_from(html: &str, target_id: &str, mut i: usize) -> Option<usize> {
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
    fn authored_text_and_link_edit_keep_the_original_markup_around_the_value() {
        let id = Uuid::new_v4();
        let html = format!("<!doctype html><a id='keep' data-d=\"{id}\" title='a > b' href=/old><span>  Old &amp; kind </span><!-- keep --></a>");
        let mut code = PageCode { html: html.clone(), css: "a{padding:1px}".into(), js: "void 0".into() };
        sync_authored_content(&mut code, id, AuthoredContentEdit {
            text: Some("New <name>"), address: Some(Some("https://example.test/?a=1&b=2")), ..Default::default()
        }).unwrap();
        assert_eq!(code.html, html
            .replace("Old &amp; kind", "New &lt;name&gt;")
            .replace("href=/old", "href=\"https://example.test/?a=1&amp;b=2\""));
        assert_eq!(code.css, "a{padding:1px}");
        assert_eq!(code.js, "void 0");
        sync_authored_content(&mut code, id, AuthoredContentEdit { address: Some(None), ..Default::default() }).unwrap();
        let doc = dom_query::Document::from(code.html.as_str());
        assert_eq!(doc.select("a#keep > span").text().trim(), "New <name>");
        assert_eq!(doc.select("a#keep").attr("href"), None);
    }

    #[test]
    fn authored_text_edit_replaces_trailing_newlines_without_doubling() {
        let id = Uuid::new_v4();
        let mut code = PageCode {
            html: format!("<!doctype html><div data-d=\"{id}\">Line 1\nLine 2\n\n\n</div>"),
            ..Default::default()
        };
        sync_authored_content(
            &mut code,
            id,
            AuthoredContentEdit {
                text: Some("Line 1\nLine 2\n"),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            code.html,
            format!("<!doctype html><div data-d=\"{id}\">Line 1\nLine 2\n</div>")
        );
        sync_authored_content(
            &mut code,
            id,
            AuthoredContentEdit {
                text: Some("Line 1\nLine 2"),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            code.html,
            format!("<!doctype html><div data-d=\"{id}\">Line 1\nLine 2</div>")
        );
        // Leading spaces on a Desegnos pre-wrap layer must not double across edits.
        let mut layer = PageCode {
            html: format!("<!doctype html><div data-desegnos-layer data-d=\"{id}\">  Line 1\n  Line 2</div>"),
            ..Default::default()
        };
        sync_authored_content(
            &mut layer,
            id,
            AuthoredContentEdit {
                text: Some("  Line 1\n  Line 2!"),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            layer.html,
            format!("<!doctype html><div data-desegnos-layer data-d=\"{id}\">  Line 1\n  Line 2!</div>")
        );
    }

    #[test]
    fn refuses_composite_text_and_a_link_on_a_custom_non_anchor_without_writing() {
        let id = Uuid::new_v4();
        let original = PageCode {
            html: format!("<p data-d='{id}'><strong>One</strong><i>Two</i></p>"),
            ..Default::default()
        };
        let mut code = original.clone();
        assert!(sync_authored_content(&mut code, id, AuthoredContentEdit { text: Some("Not both"), ..Default::default() }).is_err());
        assert!(sync_authored_content(&mut code, id, AuthoredContentEdit { address: Some(Some("/new")), ..Default::default() }).is_err());
        assert_eq!(code, original);
    }

    #[test]
    fn authored_native_controls_are_changed_without_rewriting_other_markup() {
        let input = Uuid::new_v4();
        let select = Uuid::new_v4();
        let video = Uuid::new_v4();
        let iframe = Uuid::new_v4();
        let image = Uuid::new_v4();
        let initial = format!("<!doctype html><input data-d=\"{input}\" name='kept' type='text'><select data-d=\"{select}\"><option>Before</option></select><video controls data-d=\"{video}\" src='old.webm'></video><iframe sandbox data-d=\"{iframe}\" src='/old'></iframe><img data-d=\"{image}\" alt='kept' src='old.png'>");
        let mut code = PageCode { html: initial.clone(), ..Default::default() };
        sync_authored_content(&mut code, input, AuthoredContentEdit {
            text: Some("Your <mail>"), input_type: Some(crate::InputType::Email), ..Default::default()
        }).unwrap();
        let options = ["<New>".into(), "Another".into()];
        sync_authored_content(&mut code, select, AuthoredContentEdit {
            select: Some((&options, "Another")), ..Default::default()
        }).unwrap();
        for (id, address) in [(video, "https://example.test/new.webm"), (iframe, "/new")] {
            sync_authored_content(&mut code, id, AuthoredContentEdit {
                address: Some(Some(address)), ..Default::default()
            }).unwrap();
        }
        sync_authored_content(&mut code, image, AuthoredContentEdit {
            image_src: Some(Some("assets/new.svg")), ..Default::default()
        }).unwrap();
        assert_eq!(code.html, initial
            .replace("type='text'", "type=\"email\" placeholder=\"Your &lt;mail&gt;\"")
            .replace("<option>Before</option>", "<option>&lt;New&gt;</option><option selected>Another</option>")
            .replace("src='old.webm'", "src=\"https://example.test/new.webm\"")
            .replace("src='/old'", "src=\"/new\"")
            .replace("src='old.png'", "src=\"assets/new.svg\""));

        let mut custom = PageCode { html: format!("<select data-d='{select}'><option value='stable'>Before</option></select>"), ..Default::default() };
        let before = custom.clone();
        assert!(sync_authored_content(&mut custom, select, AuthoredContentEdit {
            select: Some((&options, "Another")), ..Default::default()
        }).is_err());
        assert_eq!(custom, before);
    }

    #[test]
    fn deleting_authored_hook_with_optional_end_tag_keeps_the_following_list_item() {
        let deleted = Uuid::new_v4();
        let live = Uuid::new_v4();
        let html = format!(
            "<!doctype html><ul><li data-d='{deleted}'>First<li data-desegnos-id='{live}'>Second</ul>"
        );
        let after = remove_authored_elements(&html, &[deleted].into(), &[live].into())
            .unwrap()
            .unwrap();
        let document = dom_query::Document::from(after);
        assert_eq!(document.select("ul > li").length(), 1);
        assert_eq!(document.select("ul > li").text().as_ref(), "Second");
        assert_eq!(
            document.select("ul > li").nodes()[0]
                .attr("data-desegnos-id")
                .unwrap()
                .as_ref(),
            live.to_string()
        );
    }

    #[test]
    fn different_model_and_html_hierarchies_cannot_delete_another_layer() {
        let deleted = Uuid::new_v4();
        let live = Uuid::new_v4();
        let html = format!(
            "<section data-d='{deleted}'><button data-desegnos-id='{live}'>Keep</button></section>"
        );
        let result = remove_authored_elements(&html, &[deleted].into(), &[live].into());
        assert!(result.unwrap_err().to_string().contains("another layer"));
        let result = remove_authored_elements(&html, &[live].into(), &[deleted].into())
            .unwrap()
            .unwrap();
        assert_eq!(result, format!("<section data-d='{deleted}'></section>"));
    }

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

    #[test]
    fn clean_orphaned_code_removes_deleted_elements_and_keeps_live_ones() {
        let live = Uuid::new_v4();
        let dead = Uuid::new_v4();
        let code = PageCode {
            html: format!(
                "<!doctype html><html><body><div data-d=\"{live}\">Keep</div><button data-d=\"{dead}\">Old</button></body></html>"
            ),
            css: format!(
                "[data-d=\"{live}\"]{{color:#111;}}\n[data-d=\"{dead}\"]{{background:#f00;}}"
            ),
            js: format!(
                "document.querySelector('[data-d=\"{dead}\"]')?.addEventListener('click',()=>{{}});"
            ),
        };
        let mut live_ids = BTreeSet::new();
        live_ids.insert(live);
        let (cleaned, count) = clean_orphaned_code(&code, &live_ids).unwrap().unwrap();
        assert!(count >= 1);
        assert!(cleaned.html.contains(&live.to_string()));
        assert!(!cleaned.html.contains(&dead.to_string()));
        assert!(cleaned.css.contains(&live.to_string()));
        assert!(!cleaned.css.contains(&dead.to_string()));
        assert!(!cleaned.js.contains(&dead.to_string()));
        // Running again finds nothing to clean.
        assert!(clean_orphaned_code(&cleaned, &live_ids).unwrap().is_none());
    }

    #[test]
    fn clean_orphaned_code_removes_unused_css_classes_and_keyframes() {
        let live = Uuid::new_v4();
        let code = PageCode {
            html: format!(
                "<!doctype html><html><body><div data-d=\"{live}\" class=\"hero\">Hi</div></body></html>"
            ),
            css: "@keyframes gridDriftUp { from { opacity: 0; } to { opacity: 1; } }\n@keyframes gridDriftUp { from { opacity: 0.2; } to { opacity: 1; } }\n@keyframes heroFade { from { opacity: 0; } to { opacity: 1; } }\n.old-grid { animation: gridDriftUp 10s linear infinite; }\n.hero { animation: heroFade 1s ease; }\n".into(),
            js: String::new(),
        };
        let mut live_ids = BTreeSet::new();
        live_ids.insert(live);
        let (cleaned, count) = clean_orphaned_code(&code, &live_ids).unwrap().unwrap();
        assert!(count >= 3);
        assert!(!cleaned.css.contains("gridDriftUp"));
        assert!(!cleaned.css.contains(".old-grid"));
        assert!(cleaned.css.contains("heroFade"));
        assert!(cleaned.css.contains(".hero"));
        assert!(clean_orphaned_code(&cleaned, &live_ids).unwrap().is_none());
    }

    #[test]
    fn clean_orphaned_code_prunes_dead_css_in_at_rules_and_inline_style_tags() {
        let live = Uuid::new_v4();
        let code = PageCode {
            html: format!(
                concat!(
                    "<!doctype html><html><head>",
                    "<style>\n",
                    ".inline-dead {{ color: red; }}\n",
                    ".hero {{ padding: 12px; }}\n",
                    "@media (max-width: 600px) {{ .inline-mobile-dead {{ display: none; }} }}\n",
                    "</style>\n",
                    "<style>.all-dead {{ opacity: 0; }}</style>\n",
                    "</head><body><div data-d=\"{live}\" class=\"hero\">Hi</div></body></html>"
                ),
                live = live
            ),
            css: concat!(
                "@media (max-width: 768px) {\n",
                "  .dead-responsive { display: none; }\n",
                "  .hero { font-size: 14px; }\n",
                "}\n",
                "@supports (display: grid) {\n",
                "  .only-dead-supports { display: grid; }\n",
                "}\n",
                "@layer components {\n",
                "  .dead-layer { color: blue; }\n",
                "  .hero { color: black; }\n",
                "}\n"
            )
            .into(),
            js: String::new(),
        };
        let mut live_ids = BTreeSet::new();
        live_ids.insert(live);
        let (cleaned, count) = clean_orphaned_code(&code, &live_ids).unwrap().unwrap();
        assert!(count >= 6);
        assert!(!cleaned.css.contains(".dead-responsive"));
        assert!(!cleaned.css.contains(".only-dead-supports"));
        assert!(!cleaned.css.contains("@supports"));
        assert!(!cleaned.css.contains(".dead-layer"));
        assert!(cleaned.css.contains("@media (max-width: 768px)"));
        assert!(cleaned.css.contains(".hero { font-size: 14px; }"));
        assert!(cleaned.css.contains("@layer components"));
        assert!(cleaned.css.contains(".hero { color: black; }"));
        assert!(!cleaned.html.contains(".inline-dead"));
        assert!(!cleaned.html.contains(".inline-mobile-dead"));
        assert!(!cleaned.html.contains(".all-dead"));
        assert!(cleaned.html.contains(".hero { padding: 12px; }"));
        assert!(clean_orphaned_code(&cleaned, &live_ids).unwrap().is_none());
    }

    #[test]
    fn clean_orphaned_code_handles_multibyte_utf8_and_quoted_style_attributes() {
        let live_ids = BTreeSet::new();

        let utf8_code = PageCode {
            html: "<p>Café 日本語</p>".into(),
            css: String::new(),
            js: String::new(),
        };
        assert!(find_inline_style_blocks(&utf8_code.html).is_empty());
        assert!(clean_orphaned_code(&utf8_code, &live_ids).unwrap().is_none());

        let quoted_attr_html = r#"<div title="<style>.dead{color:red}</style>">ok</div>"#;
        let attr_code = PageCode {
            html: quoted_attr_html.into(),
            css: String::new(),
            js: String::new(),
        };
        assert!(find_inline_style_blocks(&attr_code.html).is_empty());
        assert!(clean_orphaned_code(&attr_code, &live_ids).unwrap().is_none());
    }

    #[test]
    fn clean_orphaned_code_preserves_literal_style_inside_textarea() {
        let live = Uuid::new_v4();
        let textarea_html = "<textarea><style>.dead { color: red; }</style></textarea>";
        let code = PageCode {
            html: format!(
                "{textarea_html}<div data-d=\"{live}\" class=\"used\">Keep</div>"
            ),
            css: concat!(
                "@media (max-width: 600px) {\n",
                "  .unused-mobile { display: none; }\n",
                "}\n",
                "@media (max-width: 600px) {\n",
                "  .used { color: blue; }\n",
                "}\n"
            )
            .into(),
            js: String::new(),
        };
        assert!(find_inline_style_blocks(&code.html).is_empty());
        let mut live_ids = BTreeSet::new();
        live_ids.insert(live);
        let (cleaned, count) = clean_orphaned_code(&code, &live_ids).unwrap().unwrap();
        assert_eq!(count, 1);
        assert!(cleaned.html.contains(textarea_html), "{}", cleaned.html);
        assert!(!cleaned.css.contains(".unused-mobile"), "{}", cleaned.css);
        assert!(cleaned.css.contains(".used { color: blue; }"), "{}", cleaned.css);
        assert!(clean_orphaned_code(&cleaned, &live_ids).unwrap().is_none());
    }

    #[test]
    fn focused_page_html_single_pass_handles_nested_void_and_raw_tags() {
        let outer = Uuid::new_v4();
        let inner = Uuid::new_v4();
        let img = Uuid::new_v4();
        let html = format!(
            "<script>const x = '<div data-d=\"{outer}\">fake</div>';</script><div data-d=\"{outer}\"><div data-d=\"{inner}\">Hi</div><img data-d=\"{img}\" src=\"a.png\"></div>"
        );
        let slices = focused_page_html(&html, &[img, outer, inner]);
        assert_eq!(slices.len(), 3);
        assert_eq!(slices[0].id, img);
        assert_eq!(slices[0].element, format!(r#"<img data-d="{img}" src="a.png">"#));
        assert_eq!(slices[1].id, outer);
        assert_eq!(
            slices[1].element,
            format!(r#"<div data-d="{outer}"><div data-d="{inner}">Hi</div><img data-d="{img}" src="a.png"></div>"#)
        );
        assert_eq!(slices[2].id, inner);
        assert_eq!(slices[2].element, format!(r#"<div data-d="{inner}">Hi</div>"#));
    }

    #[test]
    fn linking_authored_button_preserves_non_underlined_style_and_hover_accent() {
        let id = Uuid::new_v4();
        let mut code = PageCode {
            html: format!(
                r#"<!doctype html><button type="button" class="download" data-d="{id}">Try Desegnos Now</button>"#
            ),
            css: concat!(
                ".download {\n",
                "  color: #96d1aa;\n",
                "  font-weight: 700;\n",
                "}\n",
                ".download:hover::after {\n",
                "  transform: translateX(-50%) scaleX(1);\n",
                "}\n",
            )
            .into(),
            js: String::new(),
        };
        sync_authored_content(
            &mut code,
            id,
            AuthoredContentEdit {
                address: Some(Some("https://desegnos.app/download")),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            code.html.contains(r#"<a class="download""#)
                && code.html.contains(r#"href="https://desegnos.app/download""#),
            "button should convert to linked anchor: {}",
            code.html
        );
        assert_eq!(
            crate::authored_geometry::resolve_element_css_property_for_width(
                &code.html,
                &code.css,
                id,
                "text-decoration",
                1440.0,
            )
            .as_deref(),
            Some("none"),
            "linked button should explicitly suppress UA underline: {}",
            code.css
        );
        assert_eq!(
            crate::authored_geometry::resolve_element_css_property_for_width(
                &code.html,
                &code.css,
                id,
                "text-align",
                1440.0,
            )
            .as_deref(),
            Some("center"),
            "linked button should preserve UA centered text alignment: {}",
            code.css
        );
        assert!(
            code.css.contains(".download:hover::after"),
            "authored hover accent must remain intact: {}",
            code.css
        );

        // If the button already has explicit authored text-decoration / text-align, preserve them.
        let id2 = Uuid::new_v4();
        let mut underlined = PageCode {
            html: format!(
                r#"<!doctype html><button type="button" class="cta" data-d="{id2}">Details</button>"#
            ),
            css: ".cta { text-decoration: underline; text-align: left; }\n".into(),
            js: String::new(),
        };
        sync_authored_content(
            &mut underlined,
            id2,
            AuthoredContentEdit {
                address: Some(Some("https://desegnos.app/details")),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            crate::authored_geometry::resolve_element_css_property_for_width(
                &underlined.html,
                &underlined.css,
                id2,
                "text-decoration",
                1440.0,
            )
            .as_deref(),
            Some("underline"),
            "explicit authored underline must be preserved: {}",
            underlined.css
        );
        assert_eq!(
            crate::authored_geometry::resolve_element_css_property_for_width(
                &underlined.html,
                &underlined.css,
                id2,
                "text-align",
                1440.0,
            )
            .as_deref(),
            Some("left"),
            "explicit authored text-align must be preserved: {}",
            underlined.css
        );

        // Tag-qualified rules like `button.download` must keep matching after `<button>` -> `<a>`
        // without leaking onto an unrelated `<a class="download">` sharing the same class.
        let id3 = Uuid::new_v4();
        let other_link_id = Uuid::new_v4();
        let mut tag_qualified = PageCode {
            html: format!(
                r##"<!doctype html><button type="button" class="download" data-d="{id3}">DOWNLOAD NOW</button><a id="unrelated" class="download" data-d="{other_link_id}" href="#other">Other link</a>"##
            ),
            css: concat!(
                "button.download {\n",
                "  text-align: right;\n",
                "  font-style: italic;\n",
                "}\n",
                "button.download:hover::after {\n",
                "  opacity: 1;\n",
                "}\n",
            )
            .into(),
            js: String::new(),
        };
        sync_authored_content(
            &mut tag_qualified,
            id3,
            AuthoredContentEdit {
                address: Some(Some("https://desegnos.app/download")),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            crate::authored_geometry::resolve_element_css_property_for_width(
                &tag_qualified.html,
                &tag_qualified.css,
                id3,
                "text-align",
                1440.0,
            )
            .as_deref(),
            Some("right"),
            "button.download text-align: right must still match linked <a>: {}",
            tag_qualified.css
        );
        assert_eq!(
            crate::authored_geometry::resolve_element_css_property_for_width(
                &tag_qualified.html,
                &tag_qualified.css,
                id3,
                "font-style",
                1440.0,
            )
            .as_deref(),
            Some("italic"),
            "button.download font-style: italic must still match linked <a>: {}",
            tag_qualified.css
        );
        assert!(
            tag_qualified
                .css
                .contains(&format!("a.download:where([data-d=\"{id3}\"]):hover::after")),
            "hover pseudo-element rule must extend only to the converted anchor: {}",
            tag_qualified.css
        );
        assert_eq!(
            crate::authored_geometry::resolve_element_css_property_for_width(
                &tag_qualified.html,
                &tag_qualified.css,
                other_link_id,
                "text-align",
                1440.0,
            ),
            None,
            "unrelated <a class=\"download\"> must not inherit button.download text-align: {}",
            tag_qualified.css
        );
        assert_eq!(
            crate::authored_geometry::resolve_element_css_property_for_width(
                &tag_qualified.html,
                &tag_qualified.css,
                other_link_id,
                "font-style",
                1440.0,
            ),
            None,
            "unrelated <a class=\"download\"> must not inherit button.download font-style: {}",
            tag_qualified.css
        );
    }
}
