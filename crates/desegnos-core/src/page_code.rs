use crate::{Project, Result};
use dom_query::{Document, Matcher, NodeRef};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageCode {
    pub html: String,
    pub css: String,
    #[serde(default)]
    pub js: String,
}

#[derive(Debug, Clone)]
struct CssBlock {
    header_start: usize,
    header_end: usize,
    body_start: usize,
    body_end: usize,
    block_end: usize,
}

fn skip_string(bytes: &[u8], mut i: usize) -> usize {
    let quote = bytes[i];
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_comment(bytes: &[u8], mut i: usize) -> usize {
    i += 2;
    while i + 1 < bytes.len() {
        if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            return i + 2;
        }
        i += 1;
    }
    bytes.len()
}

fn scan_blocks(css: &str) -> Vec<CssBlock> {
    let bytes = css.as_bytes();
    let mut blocks = Vec::new();
    let mut i = 0;
    let mut stmt_start = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => i = skip_string(bytes, i),
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => i = skip_comment(bytes, i),
            b';' => {
                i += 1;
                stmt_start = i;
            }
            b'{' => {
                let header_end = i;
                let body_start = i + 1;
                let mut depth = 1usize;
                i += 1;
                while i < bytes.len() && depth > 0 {
                    match bytes[i] {
                        b'"' | b'\'' => i = skip_string(bytes, i),
                        b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                            i = skip_comment(bytes, i);
                        }
                        b'{' => {
                            depth += 1;
                            i += 1;
                        }
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                let body_end = i;
                                let block_end = i + 1;
                                blocks.push(CssBlock {
                                    header_start: stmt_start,
                                    header_end,
                                    body_start,
                                    body_end,
                                    block_end,
                                });
                                i += 1;
                                stmt_start = i;
                                break;
                            }
                            i += 1;
                        }
                        _ => i += 1,
                    }
                }
            }
            _ => i += 1,
        }
    }
    blocks
}

fn strip_leading_comments_and_ws(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("/*") {
            if let Some(end) = rest.find("*/") {
                s = &rest[end + 2..];
                continue;
            }
            return "";
        }
        return s;
    }
}

// A static DOM cannot enter interaction states or contain pseudo-elements.
// Match their originating element, but leave attribute values and functional
// pseudo-classes (such as :not([aria-hidden])) alone.
fn selector_for_static_dom(selector: &str) -> String {
    let bytes = selector.as_bytes();
    let mut result = String::new();
    let (mut start, mut i, mut nested) = (0, 0, 0usize);
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' | b'\'' => i = skip_string(bytes, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => i = skip_comment(bytes, i),
            b'[' | b'(' => {
                nested += 1;
                i += 1;
            }
            b']' | b')' => {
                nested = nested.saturating_sub(1);
                i += 1;
            }
            b':' if nested == 0 => {
                let colon = i;
                i += 1;
                let is_pseudo_element = bytes.get(i) == Some(&b':');
                i += usize::from(is_pseudo_element);
                let name = i;
                while bytes.get(i).is_some_and(|b| {
                    b.is_ascii_alphanumeric() || !b.is_ascii() || matches!(b, b'-' | b'_')
                }) {
                    i += 1;
                }
                if !matches!(bytes.get(i), Some(b'(' | b'\\'))
                    && (is_pseudo_element
                        || matches!(
                            selector[name..i].to_ascii_lowercase().as_str(),
                            "hover"
                                | "active"
                                | "focus"
                                | "focus-visible"
                                | "focus-within"
                                | "visited"
                                | "before"
                                | "after"
                                | "first-letter"
                                | "first-line"
                        ))
                {
                    result.push_str(&selector[start..colon]);
                    start = i;
                }
            }
            _ => i += 1,
        }
    }
    result.push_str(&selector[start..]);
    result
}

fn visit_matching_rules(
    css: &str,
    nodes: &[NodeRef<'_>],
    wrappers: &[&str],
    max_rule_bytes: usize,
    visit: &mut impl FnMut(String) -> bool,
) -> bool {
    let wrapper_bytes: usize = wrappers.iter().map(|header| header.len() + 5).sum();
    for block in scan_blocks(css) {
        let source = strip_leading_comments_and_ws(&css[block.header_start..block.block_end]);
        let header =
            strip_leading_comments_and_ws(&css[block.header_start..block.header_end]).trim();
        if header.starts_with('@') {
            // Do not send sibling rules from this conditional block.
            if wrappers.len() < 16
                && ["@media", "@supports", "@container", "@layer"]
                    .iter()
                    .any(|prefix| {
                        header
                            .get(..prefix.len())
                            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
                            && header[prefix.len()..]
                                .starts_with(|c: char| c.is_whitespace() || c == '(')
                    })
            {
                // The recursive call borrows both this header and the outer headers.
                let mut nested = wrappers.to_vec();
                nested.push(header);
                if !visit_matching_rules(
                    &css[block.body_start..block.body_end],
                    nodes,
                    &nested,
                    max_rule_bytes,
                    visit,
                ) {
                    return false;
                }
            }
            continue;
        }
        if source.len().saturating_add(wrapper_bytes) > max_rule_bytes {
            continue;
        }
        let selector = selector_for_static_dom(header);
        if Matcher::new(&selector)
            .is_ok_and(|selector| nodes.iter().any(|node| node.is_match(&selector)))
        {
            let mut rule = String::with_capacity(source.len() + wrapper_bytes);
            for header in wrappers.iter() {
                rule.push_str(header);
                rule.push_str(" {\n");
            }
            rule.push_str(source);
            for _ in 0..wrappers.len() {
                rule.push_str("\n}");
            }
            if !visit(rule) {
                return false;
            }
        }
    }
    true
}

/// Visits rules that match focused elements or their children, in source order.
/// Bounds matching to the first 256 descendants so a large selected container
/// cannot turn context assembly into a whole-page style calculation.
pub fn visit_focused_css_rules(
    code: &PageCode,
    ids: &[Uuid],
    max_rule_bytes: usize,
    mut visit: impl FnMut(String) -> bool,
) {
    if ids.is_empty() || code.css.is_empty() {
        return;
    }
    let doc = Document::from(code.html.as_str());
    let ids: HashSet<_> = ids.iter().copied().collect();
    let elements = doc.select("[data-d], [data-desegnos-id]");
    let roots = elements
        .nodes()
        .iter()
        .filter(|node| {
            node.attr("data-d")
                .or_else(|| node.attr("data-desegnos-id"))
                .as_deref()
                .and_then(|value| Uuid::parse_str(value).ok())
                .is_some_and(|id| ids.contains(&id))
        })
        .copied()
        .collect::<Vec<_>>();
    if roots.is_empty() {
        return;
    }
    let mut seen = HashSet::new();
    let nodes = roots
        .iter()
        .copied()
        .chain(
            roots
                .iter()
                .flat_map(NodeRef::descendants_it)
                .filter(NodeRef::is_element)
                .take(256),
        )
        .filter(|node| seen.insert(node.id))
        .collect::<Vec<_>>();
    visit_matching_rules(&code.css, &nodes, &[], max_rule_bytes, &mut visit);
}

fn normalized_header(css: &str, block: &CssBlock) -> String {
    let raw = strip_leading_comments_and_ws(&css[block.header_start..block.header_end]).trim();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_managed_selector(header: &str, selector_id: &str) -> bool {
    let target_double = format!("[data-d=\"{selector_id}\"]");
    let target_single = format!("[data-d='{selector_id}']");
    header == target_double || header == target_single
}

fn is_breakpoint_media(header: &str, max_width: u32) -> bool {
    let compact: String = header
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    compact == format!("@media(max-width:{max_width}px)")
}

fn parse_declarations(body: &str) -> Vec<(String, String)> {
    let bytes = body.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut start = 0;
    while i <= bytes.len() {
        if i == bytes.len() || bytes[i] == b';' {
            let chunk = strip_leading_comments_and_ws(&body[start..i]).trim();
            if let Some((prop, val)) = chunk.split_once(':') {
                let prop = prop.trim();
                let val = val.trim();
                if !prop.is_empty() && !val.is_empty() {
                    out.push((prop.to_owned(), val.to_owned()));
                }
            }
            i += 1;
            start = i;
            continue;
        }
        match bytes[i] {
            b'"' | b'\'' => i = skip_string(bytes, i),
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => i = skip_comment(bytes, i),
            _ => i += 1,
        }
    }
    out
}

pub fn check_layer_css(before: &str, after: &str, ids: &[Uuid]) -> Result<()> {
    fn visit(before: &str, after: &str, selectors: &[String], depth: usize) -> Result<()> {
        crate::validation::ensure(depth < 16, "Keep layer CSS to fewer nested rules.")?;
        let mut old: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for rule in scan_blocks(before) {
            old.entry(normalized_header(before, &rule))
                .or_default()
                .push(&before[rule.body_start..rule.body_end]);
        }
        for rule in scan_blocks(after) {
            let header = normalized_header(after, &rule);
            let body = &after[rule.body_start..rule.body_end];
            let prior = old.entry(header.clone()).or_default();
            if let Some(existing) = prior.iter().position(|text| *text == body) {
                prior.remove(existing);
                continue;
            }
            if header.starts_with("@media") || header.starts_with("@supports") {
                visit(prior.pop().unwrap_or_default(), body, selectors, depth + 1)?;
                continue;
            }
            if header.starts_with("@keyframes ") || header.starts_with("@-webkit-keyframes ") {
                continue;
            }
            for selector in header.split(',').map(str::trim) {
                let suffix = selectors.iter().find_map(|prefix| selector.strip_prefix(prefix));
                crate::validation::ensure(
                    suffix.is_some_and(|suffix| matches!(suffix, "" | ":hover" | ":focus" |
                        ":focus-visible" | ":active" | "::before" | "::after" |
                        ":hover::before" | ":hover::after")),
                    "Apply CSS to the selected layer using its data-d selector. Do not style the page or another layer.",
                )?;
                if suffix == Some("") {
                    crate::validation::ensure(
                        !parse_declarations(body).iter().any(|(property, _)| {
                            property.eq_ignore_ascii_case("background")
                                || property.eq_ignore_ascii_case("background-color")
                        }),
                        "Leave the existing layer fill alone. If the user asks to change the fill, use patch_css with selectorId and declarations, or update_layer on a native canvas.",
                    )?;
                }
            }
        }
        Ok(())
    }
    if ids.is_empty() {
        return Ok(());
    }
    let selectors = ids.iter().flat_map(|id| [
        format!(r#"[data-d="{id}"]"#),
        format!("[data-d='{id}']"),
        format!(r#"[data-desegnos-id="{id}"]"#),
        format!(".d-{}", id.simple()),
    ]).collect::<Vec<_>>();
    visit(before, after, &selectors, 0)
}

fn apply_declaration_patch(
    existing: Vec<(String, String)>,
    patch: &BTreeMap<String, Option<String>>,
) -> Vec<(String, String)> {
    let mut result = Vec::with_capacity(existing.len() + patch.len());
    let mut seen = BTreeMap::new();
    for (prop, val) in existing {
        let key = prop.to_ascii_lowercase();
        if let Some(replacement) = patch.get(&key).or_else(|| patch.get(&prop)) {
            seen.insert(key, ());
            if let Some(new_val) = replacement {
                let trimmed = new_val.trim();
                if !trimmed.is_empty() {
                    result.push((prop, trimmed.to_owned()));
                }
            }
        } else {
            result.push((prop, val));
        }
    }
    for (prop, val) in patch {
        let key = prop.to_ascii_lowercase();
        if seen.contains_key(&key) {
            continue;
        }
        if let Some(new_val) = val {
            let trimmed = new_val.trim();
            if !trimmed.is_empty() {
                result.push((prop.clone(), trimmed.to_owned()));
            }
        }
    }
    result
}

fn format_rule(selector_id: &str, decls: &[(String, String)], indent: &str) -> String {
    let mut out = format!("{indent}[data-d=\"{selector_id}\"] {{\n");
    for (prop, val) in decls {
        out.push_str(&format!("{indent}  {prop}: {val};\n"));
    }
    out.push_str(&format!("{indent}}}"));
    out
}

fn patch_selector_in_scope(
    scope_css: &str,
    selector_id: &str,
    declarations: &BTreeMap<String, Option<String>>,
    indent: &str,
) -> String {
    let blocks = scan_blocks(scope_css);
    if let Some(block) = blocks
        .iter()
        .find(|b| is_managed_selector(&normalized_header(scope_css, b), selector_id))
    {
        let existing = parse_declarations(&scope_css[block.body_start..block.body_end]);
        let next = apply_declaration_patch(existing, declarations);
        let prefix = &scope_css[..block.header_start];
        let suffix = &scope_css[block.block_end..];
        let leading_ws_len = scope_css[block.header_start..block.header_end]
            .bytes()
            .take_while(|b| b.is_ascii_whitespace())
            .count();
        let kept_leading = &scope_css[block.header_start..block.header_start + leading_ws_len];
        if next.is_empty() {
            let trimmed_suffix = suffix.strip_prefix('\n').unwrap_or(suffix);
            return format!("{prefix}{trimmed_suffix}");
        }
        let formatted = format_rule(selector_id, &next, indent);
        let leading = if kept_leading.is_empty() {
            ""
        } else if kept_leading.contains('\n') {
            "\n"
        } else {
            ""
        };
        return format!("{prefix}{leading}{formatted}{suffix}");
    }

    let next = apply_declaration_patch(Vec::new(), declarations);
    if next.is_empty() {
        return scope_css.to_owned();
    }
    let formatted = format_rule(selector_id, &next, indent);
    if scope_css.trim().is_empty() {
        format!("{formatted}\n")
    } else if scope_css.ends_with('\n') {
        format!("{scope_css}{formatted}\n")
    } else {
        format!("{scope_css}\n{formatted}\n")
    }
}

/// Deterministically patches a managed `[data-d="<selector_id>"]` CSS rule (either at the
/// top level or inside `@media (max-width: <w>px)`), leaving all custom CSS, `@keyframes`,
/// `:hover` rules, comments, and unrelated blocks untouched.
pub fn patch_managed_css(
    css: &str,
    selector_id: &str,
    breakpoint_max_width: Option<u32>,
    declarations: &BTreeMap<String, Option<String>>,
) -> String {
    let Some(max_width) = breakpoint_max_width else {
        return patch_selector_in_scope(css, selector_id, declarations, "");
    };

    let blocks = scan_blocks(css);
    if let Some(media) = blocks
        .iter()
        .find(|b| is_breakpoint_media(&normalized_header(css, b), max_width))
    {
        let inner = &css[media.body_start..media.body_end];
        let patched_inner = patch_selector_in_scope(inner, selector_id, declarations, "  ");
        let prefix = &css[..media.header_start];
        let suffix = &css[media.block_end..];
        if patched_inner.trim().is_empty() {
            let trimmed_suffix = suffix.strip_prefix('\n').unwrap_or(suffix);
            return format!("{prefix}{trimmed_suffix}");
        }
        let media_header = &css[media.header_start..media.body_start];
        let body = if patched_inner.starts_with('\n') {
            patched_inner
        } else {
            format!("\n{patched_inner}")
        };
        return format!("{prefix}{media_header}{body}}}{suffix}");
    }

    let next = apply_declaration_patch(Vec::new(), declarations);
    if next.is_empty() {
        return css.to_owned();
    }
    let rule = format_rule(selector_id, &next, "  ");
    let block = format!("@media (max-width: {max_width}px) {{\n{rule}\n}}\n");
    if css.trim().is_empty() {
        block
    } else if css.ends_with('\n') {
        format!("{css}{block}")
    } else {
        format!("{css}\n{block}")
    }
}

fn extract_managed_selector_id(header: &str) -> Option<&str> {
    header
        .strip_prefix("[data-d=\"")
        .and_then(|rest| rest.strip_suffix("\"]"))
        .or_else(|| {
            header
                .strip_prefix("[data-d='")
                .and_then(|rest| rest.strip_suffix("']"))
        })
        .filter(|id| !id.is_empty() && !id.contains(['"', '\'', ']', '[']))
}

fn extract_breakpoint_max_width(header: &str) -> Option<u32> {
    let compact: String = header
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    let inner = compact
        .strip_prefix("@media(max-width:")
        .and_then(|rest| rest.strip_suffix("px)"))?;
    inner.parse::<u32>().ok()
}

pub(crate) type ManagedCssIndex = (
    BTreeMap<String, BTreeMap<String, String>>,
    BTreeMap<String, BTreeMap<u32, BTreeMap<String, String>>>,
    Vec<u32>,
);

pub(crate) fn index_managed_css_all(css: &str) -> ManagedCssIndex {
    let mut base: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut breakpoints: BTreeMap<String, BTreeMap<u32, BTreeMap<String, String>>> = BTreeMap::new();
    let mut bp_set = std::collections::BTreeSet::new();

    for block in scan_blocks(css) {
        let header = normalized_header(css, &block);
        if let Some(id) = extract_managed_selector_id(&header) {
            let entry = base.entry(id.to_owned()).or_default();
            for (k, v) in parse_declarations(&css[block.body_start..block.body_end]) {
                entry.insert(k, v);
            }
        } else if let Some(max_width) = extract_breakpoint_max_width(&header) {
            bp_set.insert(max_width);
            let inner = &css[block.body_start..block.body_end];
            for inner_block in scan_blocks(inner) {
                let inner_header = normalized_header(inner, &inner_block);
                if let Some(id) = extract_managed_selector_id(&inner_header) {
                    let entry = breakpoints
                        .entry(id.to_owned())
                        .or_default()
                        .entry(max_width)
                        .or_default();
                    for (k, v) in
                        parse_declarations(&inner[inner_block.body_start..inner_block.body_end])
                    {
                        entry.insert(k, v);
                    }
                }
            }
        }
    }

    (base, breakpoints, bp_set.into_iter().collect())
}

/// Reads the managed `[data-d="<selector_id>"]` declarations for a base or breakpoint scope.
pub fn read_managed_css(
    css: &str,
    selector_id: &str,
    breakpoint_max_width: Option<u32>,
) -> BTreeMap<String, String> {
    let scope = if let Some(max_width) = breakpoint_max_width {
        let blocks = scan_blocks(css);
        let Some(media) = blocks
            .iter()
            .find(|b| is_breakpoint_media(&normalized_header(css, b), max_width))
        else {
            return BTreeMap::new();
        };
        &css[media.body_start..media.body_end]
    } else {
        css
    };

    let blocks = scan_blocks(scope);
    let Some(block) = blocks
        .iter()
        .find(|b| is_managed_selector(&normalized_header(scope, b), selector_id))
    else {
        return BTreeMap::new();
    };
    parse_declarations(&scope[block.body_start..block.body_end])
        .into_iter()
        .collect()
}

fn add_data_d_attributes(html: &str) -> String {
    let needle = "data-desegnos-id=\"";
    let mut out = String::with_capacity(html.len() + 256);
    let mut rest = html;
    while let Some(pos) = rest.find(needle) {
        let after_needle = pos + needle.len();
        out.push_str(&rest[..after_needle]);
        let tail = &rest[after_needle..];
        if let Some(end_quote) = tail.find('"') {
            let id = &tail[..end_quote];
            out.push_str(id);
            out.push('"');
            let after_attr = &tail[end_quote + 1..];
            if !after_attr.starts_with(&format!(" data-d=\"{id}\"")) {
                out.push_str(&format!(" data-d=\"{id}\""));
            }
            rest = after_attr;
        } else {
            out.push_str(tail);
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Generates real HTML, CSS, and JS for a single page from the current project using `web_codegen`.
pub fn generate_layout_code(project: &Project, page_id: Uuid, size_id: Uuid) -> Result<PageCode> {
    let page = project.page(page_id)?;
    let size = page.size(size_id)
        .ok_or_else(|| crate::Error("The selected layout no longer exists.".into()))?;
    let code = if project.schema_version == crate::layout_migration::LEGACY_LAYOUT_SCHEMA_VERSION {
        page.code.as_ref()
    } else {
        size.code.as_ref()
    };
    if let Some(code) = code {
        return Ok(code.clone());
    }
    let document = crate::CanvasDocument::single_layout(project, page_id, size_id)?;
    let js = document.patch_script(page_id);
    Ok(PageCode {
        html: add_data_d_attributes(&document.html),
        css: document.css,
        js,
    })
}

pub fn generate_page_code(project: &Project, page_id: Uuid) -> Result<PageCode> {
    let document = crate::CanvasDocument::single_page(project, page_id)?;
    let js = document.patch_script(page_id);
    Ok(PageCode {
        html: add_data_d_attributes(&document.html),
        css: document.css,
        js,
    })
}

/// Populates authored source only for layouts that do not yet have HTML/CSS/JS.
pub fn migrate_project_to_code(project: &mut Project) -> Result<bool> {
    if project.schema_version != crate::layout_migration::LEGACY_LAYOUT_SCHEMA_VERSION {
        let mut generated = Vec::new();
        for page in &project.pages {
            for size in &page.sizes {
                if size.code.is_none() {
                    generated.push((page.id, size.id, generate_layout_code(project, page.id, size.id)?));
                }
            }
        }
        let changed = !generated.is_empty();
        for (page, size, code) in generated {
            let size = project.page_mut(page)?.size_mut(size)
                .expect("the generated layout still exists");
            size.code = Some(code);
        }
        return Ok(changed);
    }
    // Preserve the explicit v14 source conversion for the remaining migration helpers.
    let missing: Vec<Uuid> = project
        .pages
        .iter()
        .filter(|page| page.code.is_none())
        .map(|page| page.id)
        .collect();
    if missing.is_empty() {
        return Ok(false);
    }
    let mut generated = Vec::with_capacity(missing.len());
    for page_id in missing {
        generated.push((page_id, generate_page_code(project, page_id)?));
    }
    for (page_id, code) in generated {
        if let Some(page) = project.pages.iter_mut().find(|p| p.id == page_id) {
            page.code = Some(code);
        }
    }
    Ok(true)
}

pub fn animation_keyframes_block(preset: &str) -> Option<&'static str> {
    match preset {
        "bounce" => Some(
            "@keyframes desegnos-bounce {\n  0%, 100% { transform: translateY(0); }\n  50% { transform: translateY(-10px); }\n}",
        ),
        "float" => Some(
            "@keyframes desegnos-float {\n  0%, 100% { transform: translateY(0); }\n  50% { transform: translateY(-6px); }\n}",
        ),
        "pulse" => Some(
            "@keyframes desegnos-pulse {\n  0%, 100% { transform: scale(1); opacity: 1; }\n  50% { transform: scale(1.04); opacity: 0.85; }\n}",
        ),
        "spin" => Some(
            "@keyframes desegnos-spin {\n  from { transform: rotate(0deg); }\n  to { transform: rotate(360deg); }\n}",
        ),
        "fade-in" => Some(
            "@keyframes desegnos-fade-in {\n  from { opacity: 0; }\n  to { opacity: 1; }\n}",
        ),
        "slide-up" => Some(
            "@keyframes desegnos-slide-up {\n  from { transform: translateY(18px); opacity: 0; }\n  to { transform: translateY(0); opacity: 1; }\n}",
        ),
        _ => None,
    }
}

pub fn ensure_animation_keyframes(css: &str, preset: &str) -> String {
    let Some(block) = animation_keyframes_block(preset) else {
        return css.to_owned();
    };
    let name = format!("@keyframes desegnos-{preset}");
    if css.contains(&name) {
        return css.to_owned();
    }
    if css.trim().is_empty() {
        format!("{block}\n")
    } else if css.ends_with('\n') {
        format!("{css}\n{block}\n")
    } else {
        format!("{css}\n\n{block}\n")
    }
}

pub fn animation_declaration(preset: &str, duration_s: f64) -> Option<String> {
    let default_loop = !matches!(preset, "fade-in" | "slide-up");
    animation_declaration_full(preset, duration_s, 0.0, default_loop)
}

pub fn animation_declaration_full(
    preset: &str,
    duration_s: f64,
    delay_s: f64,
    loop_forever: bool,
) -> Option<String> {
    let dur = (duration_s.clamp(0.1, 20.0) * 100.0).round() / 100.0;
    let delay = (delay_s.clamp(0.0, 20.0) * 100.0).round() / 100.0;
    let timing = match preset {
        "bounce" | "float" | "pulse" => "ease-in-out",
        "spin" => "linear",
        "fade-in" | "slide-up" => "ease-out",
        _ => return None,
    };
    let iter = if loop_forever { "infinite" } else { "1 both" };
    if delay > 0.0 {
        Some(format!("desegnos-{preset} {dur}s {timing} {delay}s {iter}"))
    } else {
        Some(format!("desegnos-{preset} {dur}s {timing} {iter}"))
    }
}

pub fn read_animation_preset(css: &str, selector_id: &str) -> (&'static str, f64) {
    let (preset, dur, _, _) = read_animation_spec(css, selector_id);
    (preset, dur)
}

pub fn read_animation_spec(css: &str, selector_id: &str) -> (&'static str, f64, f64, bool) {
    let decls = read_managed_css(css, selector_id, None);
    let Some(val) = decls.get("animation") else {
        return ("none", 1.2, 0.0, true);
    };
    let preset = ["bounce", "float", "pulse", "spin", "fade-in", "slide-up"]
        .into_iter()
        .find(|name| val.contains(&format!("desegnos-{name}")))
        .unwrap_or("none");
    let mut times = val
        .split_whitespace()
        .filter_map(|tok| tok.strip_suffix('s')?.parse::<f64>().ok());
    let dur = times.next().unwrap_or(1.2);
    let delay = times.next().unwrap_or(0.0);
    let loop_forever = val.split_whitespace().any(|tok| tok == "infinite");
    (preset, dur, delay, loop_forever)
}

pub fn animation_preview_css(
    selector_ids: &[String],
    preset: &str,
    duration_s: f64,
    delay_s: f64,
    loop_forever: bool,
) -> Option<String> {
    if selector_ids.is_empty() {
        return None;
    }
    let keyframes = animation_keyframes_block(preset)?;
    let decl = animation_declaration_full(preset, duration_s, delay_s, loop_forever)?;
    let selectors = selector_ids
        .iter()
        .map(|id| format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]"))
        .collect::<Vec<_>>()
        .join(",");
    Some(format!("{keyframes}\n{selectors} {{ animation: {decl} !important; }}\n"))
}

fn hover_effect_marker(selector_id: &str) -> String {
    format!("[data-d=\"{selector_id}\"]:hover")
}

pub fn read_hover_effect(css: &str, selector_id: &str) -> &'static str {
    let needle = hover_effect_marker(selector_id);
    let blocks = scan_blocks(css);
    let Some(block) = blocks
        .iter()
        .find(|b| normalized_header(css, b) == needle)
    else {
        return "none";
    };
    let body = &css[block.body_start..block.body_end];
    if body.contains("translateY(-4px)") {
        "lift"
    } else if body.contains("scale(1.04)") {
        "scale"
    } else if body.contains("opacity: 0.78") || body.contains("opacity:0.78") {
        "fade"
    } else {
        "none"
    }
}

pub fn patch_hover_effect(css: &str, selector_id: &str, effect: &str) -> String {
    let needle = hover_effect_marker(selector_id);
    let blocks = scan_blocks(css);
    let mut base = if let Some(block) = blocks
        .iter()
        .find(|b| normalized_header(css, b) == needle)
    {
        let mut start = block.header_start;
        while start > 0 && css.as_bytes()[start - 1] == b'\n' {
            start -= 1;
        }
        let mut end = block.block_end;
        while end < css.len() && css.as_bytes()[end] == b'\n' {
            end += 1;
        }
        format!("{}{}", &css[..start], &css[end..])
    } else {
        css.to_owned()
    };

    let rule_body = match effect {
        "lift" => Some("transform: translateY(-4px);"),
        "scale" => Some("transform: scale(1.04);"),
        "fade" => Some("opacity: 0.78;"),
        _ => None,
    };

    let mut decls = BTreeMap::new();
    if let Some(body) = rule_body {
        decls.insert(
            "transition".into(),
            Some("transform 0.2s ease, opacity 0.2s ease".into()),
        );
        base = patch_managed_css(&base, selector_id, None, &decls);
        let rule = format!("{needle} {{\n  {body}\n}}");
        if base.trim().is_empty() {
            format!("{rule}\n")
        } else if base.ends_with('\n') {
            format!("{base}\n{rule}\n")
        } else {
            format!("{base}\n\n{rule}\n")
        }
    } else {
        decls.insert("transition".into(), None);
        patch_managed_css(&base, selector_id, None, &decls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, ElementKind, Rect, Viewport, empty_element};

    #[test]
    fn managed_css_patch_preserves_custom_keyframes_hover_and_comments() {
        let base = "/* custom header */\n@keyframes bounce {\n  0%, 100% { transform: translateY(0); }\n  50% { transform: translateY(-8px); }\n}\n\n[data-d=\"arrow\"]:hover {\n  opacity: 0.8;\n}\n\n.hero {\n  display: flex;\n}\n";
        let mut patch = BTreeMap::new();
        patch.insert("left".into(), Some("690px".into()));
        patch.insert("top".into(), Some("975px".into()));
        let after = patch_managed_css(base, "arrow", None, &patch);

        assert!(after.contains("/* custom header */"));
        assert!(after.contains("@keyframes bounce {\n  0%, 100% { transform: translateY(0); }\n  50% { transform: translateY(-8px); }\n}"));
        assert!(after.contains("[data-d=\"arrow\"]:hover {\n  opacity: 0.8;\n}"));
        assert!(after.contains(".hero {\n  display: flex;\n}"));
        assert_eq!(read_managed_css(&after, "arrow", None).get("left").map(String::as_str), Some("690px"));

        let mut update = BTreeMap::new();
        update.insert("top".into(), Some("980px".into()));
        update.insert("left".into(), None);
        let after2 = patch_managed_css(&after, "arrow", None, &update);
        let read = read_managed_css(&after2, "arrow", None);
        assert_eq!(read.get("left"), None);
        assert_eq!(read.get("top").map(String::as_str), Some("980px"));
        assert!(after2.contains("@keyframes bounce"));
    }

    #[test]
    fn managed_css_patch_handles_responsive_media_breakpoints_independently() {
        let base = "[data-d=\"title\"] {\n  font-size: 48px;\n}\n";
        let mut mobile = BTreeMap::new();
        mobile.insert("font-size".into(), Some("24px".into()));
        let with_mobile = patch_managed_css(base, "title", Some(768), &mobile);

        assert_eq!(
            read_managed_css(&with_mobile, "title", None).get("font-size").map(String::as_str),
            Some("48px")
        );
        assert_eq!(
            read_managed_css(&with_mobile, "title", Some(768)).get("font-size").map(String::as_str),
            Some("24px")
        );

        let mut clear = BTreeMap::new();
        clear.insert("font-size".into(), None);
        let cleared = patch_managed_css(&with_mobile, "title", Some(768), &clear);
        assert!(read_managed_css(&cleared, "title", Some(768)).is_empty());
        assert!(!cleared.contains("@media"));
        assert_eq!(
            read_managed_css(&cleared, "title", None).get("font-size").map(String::as_str),
            Some("48px")
        );
    }

    #[test]
    fn migrate_project_to_code_generates_html_css_with_data_d_hooks() {
        let mut project = Project::new(
            "Code Migration".into(),
            Viewport {
                width: 1440,
                height: 900,
            },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let mut text = empty_element(
            ElementKind::Text,
            Rect {
                x: 40.,
                y: 80.,
                width: 300.,
                height: 48.,
            },
        );
        text.text = "Hello Dreamweaver".into();
        let elem_id = text.id;
        project.pages[0].sizes[0].elements.push(text);
        let mut alternate = project.pages[0].base_size().clone();
        alternate.id = Uuid::new_v4();
        alternate.width = 390;
        alternate.elements.clear();
        alternate.code = Some(PageCode { html: "<p>Already authored</p>".into(), ..PageCode::default() });
        project.pages[0].sizes.push(alternate);

        assert!(migrate_project_to_code(&mut project).unwrap());
        assert!(!migrate_project_to_code(&mut project).unwrap());

        let page = project.page(page_id).unwrap();
        assert!(page.code.is_none());
        assert_eq!(page.sizes[1].code.as_ref().unwrap().html, "<p>Already authored</p>");
        let code = page.base_size().code.as_ref().unwrap();
        assert!(code.html.contains("Hello Dreamweaver"));
        assert!(code.html.contains(&format!("data-d=\"{elem_id}\"")));
        assert!(!code.css.is_empty());
    }

    #[test]
    fn animation_spec_delay_loop_and_preview_css_round_trip() {
        let mut css = String::new();
        css = ensure_animation_keyframes(&css, "bounce");
        let decl = animation_declaration_full("bounce", 1.5, 0.25, false);
        let mut patch = BTreeMap::new();
        patch.insert("animation".into(), decl);
        css = patch_managed_css(&css, "cta", None, &patch);

        assert_eq!(read_animation_spec(&css, "cta"), ("bounce", 1.5, 0.25, false));

        let preview =
            animation_preview_css(&["cta".into()], "float", 2.0, 0.0, true).expect("preview css");
        assert!(preview.contains("@keyframes desegnos-float"));
        assert!(preview.contains("[data-d=\"cta\"],[data-desegnos-id=\"cta\"]"));
        assert!(preview.contains("desegnos-float 2s ease-in-out infinite !important"));
    }

    #[test]
    fn hover_effect_patches_and_clears_without_disturbing_custom_css() {
        let base = ".hero { color: #111; }\n";
        let lifted = patch_hover_effect(base, "btn", "lift");
        assert_eq!(read_hover_effect(&lifted, "btn"), "lift");
        assert!(lifted.contains(".hero { color: #111; }"));
        assert!(lifted.contains("[data-d=\"btn\"]:hover"));
        assert!(
            read_managed_css(&lifted, "btn", None)
                .get("transition")
                .is_some()
        );

        let scaled = patch_hover_effect(&lifted, "btn", "scale");
        assert_eq!(read_hover_effect(&scaled, "btn"), "scale");
        assert!(!scaled.contains("translateY(-4px)"));

        let cleared = patch_hover_effect(&scaled, "btn", "none");
        assert_eq!(read_hover_effect(&cleared, "btn"), "none");
        assert!(!cleared.contains(":hover"));
        assert!(cleared.contains(".hero { color: #111; }"));
    }
}
