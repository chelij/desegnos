use crate::{Project, Result};
use dom_query::{Document, Matcher, NodeRef};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PageCode {
    pub html: String,
    pub css: String,
    #[serde(default)]
    pub js: String,
}

/// Copy-on-write wrapper around [`PageCode`] so cloning a sibling [`crate::PageSize`]
/// during `SharedSizes` mutations shares the untouched layout's HTML/CSS/JS buffers.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(transparent)]
pub struct SharedPageCode(Arc<PageCode>);

impl SharedPageCode {
    pub fn new(code: PageCode) -> Self {
        Self(Arc::new(code))
    }

    pub fn into_inner(self) -> PageCode {
        Arc::unwrap_or_clone(self.0)
    }
}

impl Deref for SharedPageCode {
    type Target = PageCode;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for SharedPageCode {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

impl AsRef<PageCode> for SharedPageCode {
    fn as_ref(&self) -> &PageCode {
        &self.0
    }
}

impl From<PageCode> for SharedPageCode {
    fn from(code: PageCode) -> Self {
        Self::new(code)
    }
}

impl From<SharedPageCode> for PageCode {
    fn from(code: SharedPageCode) -> Self {
        code.into_inner()
    }
}

impl PartialEq<PageCode> for SharedPageCode {
    fn eq(&self, other: &PageCode) -> bool {
        self.0.as_ref() == other
    }
}

impl PartialEq<SharedPageCode> for PageCode {
    fn eq(&self, other: &SharedPageCode) -> bool {
        self == other.0.as_ref()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CssBlock {
    pub(crate) header_start: usize,
    pub(crate) header_end: usize,
    pub(crate) body_start: usize,
    pub(crate) body_end: usize,
    pub(crate) block_end: usize,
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

pub(crate) fn scan_blocks(css: &str) -> Vec<CssBlock> {
    let bytes = css.as_bytes();
    let mut blocks = Vec::new();
    let mut i = 0;
    let mut stmt_start = 0;
    let mut parens = 0usize;

    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' | b'\'' => i = skip_string(bytes, i),
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => i = skip_comment(bytes, i),
            b'(' => {
                parens += 1;
                i += 1;
            }
            b')' => {
                parens = parens.saturating_sub(1);
                i += 1;
            }
            b';' if parens == 0 => {
                i += 1;
                stmt_start = i;
            }
            b'{' if parens == 0 => {
                // Edits own the rule, leaving preceding comments and whitespace intact.
                let header_end = i;
                let header = strip_leading_comments_and_ws(&css[stmt_start..header_end]);
                let body_start = i + 1;
                let mut depth = 1usize;
                i += 1;
                while i < bytes.len() && depth > 0 {
                    match bytes[i] {
                        b'\\' => i += 2,
                        b'"' | b'\'' => i = skip_string(bytes, i),
                        b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                            i = skip_comment(bytes, i);
                        }
                        b'(' => {
                            parens += 1;
                            i += 1;
                        }
                        b')' => {
                            parens = parens.saturating_sub(1);
                            i += 1;
                        }
                        b'{' if parens == 0 => {
                            depth += 1;
                            i += 1;
                        }
                        b'}' if parens == 0 => {
                            depth -= 1;
                            if depth == 0 {
                                let body_end = i;
                                let block_end = i + 1;
                                blocks.push(CssBlock {
                                    header_start: header_end - header.len(),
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

pub(crate) const INSPECTOR_MARKER: &str = "/* desegnos-properties */";

pub(crate) struct RemovedHooks<'a> {
    pub layers: &'a BTreeSet<Uuid>,
    pub html_ids: HashSet<String>,
    pub live_classes: HashSet<String>,
    pub removed_classes: HashSet<String>,
}

impl RemovedHooks<'_> {
    /// A mandatory, positive selector anchor can no longer match. A
    /// reference in :not(), a declaration, or an arbitrary class isn't
    /// evidence of ownership.
    fn owns_selector(&self, selector: &lightningcss::selector::Selector<'_>) -> bool {
        use lightningcss::selector::Component;
        use parcel_selectors::attr::{AttrSelectorOperator, ParsedAttrSelectorOperation};
        let named = |name: &str, value: &str| match name {
            "data-d" | "data-desegnos-id" => {
                Uuid::parse_str(value).is_ok_and(|id| self.layers.contains(&id))
            }
            "id" => self.html_ids.contains(value),
            _ => false,
        };
        selector.iter_raw_match_order().any(|part| match part {
            Component::ID(id) => self.html_ids.contains(id.as_ref()),
            Component::Class(class) => {
                let lower = class.to_ascii_lowercase();
                !self.live_classes.contains(&lower)
                    && (self.removed_classes.contains(&lower)
                        || class.strip_prefix("d-").is_some_and(|id| {
                            id.len() == 32
                                && Uuid::parse_str(id).is_ok_and(|id| self.layers.contains(&id))
                        }))
            }
            Component::AttributeInNoNamespace { local_name, operator: AttrSelectorOperator::Equal, value, .. } => {
                named(local_name, value)
            }
            Component::AttributeOther(attr) if attr.namespace.is_none() => matches!(
                &attr.operation,
                ParsedAttrSelectorOperation::WithValue { operator: AttrSelectorOperator::Equal, expected_value, .. }
                    if named(&attr.local_name_lower, expected_value)
            ),
            _ => false,
        })
    }

    pub(crate) fn owns_query(&self, selector: &str) -> bool {
        self.selector_ownership(selector).is_some_and(|owned| !owned.is_empty() && owned.into_iter().all(|owned| owned))
    }

    fn selector_ownership(&self, header: &str) -> Option<Vec<bool>> {
        use lightningcss::{
            rules::CssRule,
            selector::{Component, PseudoClass, PseudoElement, Selector},
            stylesheet::StyleSheet,
        };
        fn supported(selector: &Selector<'_>) -> bool {
            selector.iter_raw_match_order().all(|part| match part {
                Component::NonTSPseudoClass(PseudoClass::Custom { .. } | PseudoClass::CustomFunction { .. })
                | Component::PseudoElement(PseudoElement::Custom { .. } | PseudoElement::CustomFunction { .. }) => false,
                Component::Is(items) | Component::Where(items) | Component::Negation(items) | Component::Has(items) => {
                    items.iter().all(supported)
                }
                _ => true,
            })
        }
        // Bound work on arbitrarily large or deeply nested authored selectors.
        if header.len() > 16 * 1024 || header.bytes().filter(|&ch| ch == b'(').take(33).count() > 32 {
            return None;
        }
        let rule = format!("{header}{{}}");
        let sheet = StyleSheet::parse(&rule, Default::default()).ok()?;
        let [CssRule::Style(style)] = sheet.rules.0.as_slice() else { return None };
        style.selectors.0.iter().map(|selector| {
            supported(selector).then(|| self.owns_selector(selector))
        }).collect()
    }
}

fn selector_arms(header: &str) -> Vec<&str> {
    let mut arms = Vec::new();
    let bytes = header.as_bytes();
    let (mut i, mut start, mut depth) = (0, 0, 0usize);
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' | b'\'' => i = skip_string(bytes, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => i = skip_comment(bytes, i),
            b'(' | b'[' => { depth += 1; i += 1; }
            b')' | b']' => { depth = depth.saturating_sub(1); i += 1; }
            b',' if depth == 0 => {
                arms.push(&header[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    arms.push(&header[start..]);
    arms
}

fn conditional_rules(header: &str) -> bool {
    let name = header.split(|ch: char| ch.is_ascii_whitespace() || ch == '(' || ch == '/').next();
    ["@media", "@supports", "@container", "@layer", "@scope", "@starting-style"]
        .iter().any(|keyword| name.is_some_and(|name| name.eq_ignore_ascii_case(keyword)))
}

pub(crate) fn remove_layer_css(css: &str, hooks: &RemovedHooks<'_>) -> Option<String> {
    fn walk(css: &str, hooks: &RemovedHooks<'_>, depth: usize) -> Option<String> {
        let mut edits = Vec::new();
        for block in scan_blocks(css) {
            let header = &css[block.header_start..block.header_end];
            if header.starts_with('@') {
                if depth < 16 && conditional_rules(header)
                    && let Some(body) = walk(&css[block.body_start..block.body_end], hooks, depth + 1)
                {
                    edits.push((block.body_start..block.body_end, body));
                }
                // Keyframes, layer declaration order, and other global rules remain owned by the page.
                continue;
            }
            if !header.contains(['#', '[', '\\', '.']) {
                continue;
            }
            let Some(owned) = hooks.selector_ownership(header) else { continue };
            if owned.iter().all(|owned| !owned) {
                continue;
            }
            let arms = selector_arms(header);
            if arms.len() != owned.len() {
                continue;
            }
            if owned.iter().all(|owned| *owned) {
                let before = css[..block.header_start].trim_end();
                let (start, end) = crate::authored_geometry::removed_placement_extent(
                    css, block.header_start, block.block_end, hooks.layers,
                ).unwrap_or_else(|| {
                    let start = before.strip_suffix(INSPECTOR_MARKER).map_or(block.header_start, str::len);
                    (start, block.block_end)
                });
                edits.push((start..end, String::new()));
            } else {
                let retained = arms.into_iter().zip(owned)
                    .filter_map(|(arm, owned)| (!owned).then_some(arm))
                    .collect::<Vec<_>>().join(",");
                let suffix = &header[header.trim_end().len()..];
                edits.push((block.header_start..block.header_end, format!("{}{suffix}", retained.trim())));
            }
        }
        if edits.is_empty() {
            return None;
        }
        let mut output = css.to_owned();
        for (range, text) in edits.into_iter().rev() {
            output.replace_range(range, &text);
        }
        Some(output)
    }
    walk(css, hooks, 0)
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
        let source = &css[block.header_start..block.block_end];
        let header = css[block.header_start..block.header_end].trim_end();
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

/// Directly named layer CSS changes, including :hover and ::before/::after.
/// Arbitrary selectors, keyframes and JS are page edits, not inferred layer edits.
pub fn changed_layer_css(before: &str, after: &str) -> Vec<Uuid> {
    type Rules<'a> = BTreeMap<Uuid, Vec<(Vec<&'a str>, &'a str, Vec<(String, String)>)>>;

    fn id(selector: &str) -> Option<Uuid> {
        let rest = selector.trim().strip_prefix("[data-d=")
            .or_else(|| selector.trim().strip_prefix("[data-desegnos-id="))?;
        let quote = rest.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        let (id, tail) = rest[1..].split_once(quote)?;
        let suffix = tail.strip_prefix(']')?.trim_end();
        if !suffix.is_empty()
            && !(suffix.starts_with(':') && suffix.bytes().all(|c|
                c.is_ascii_alphanumeric() || matches!(c, b':' | b'-' | b'_')))
        {
            return None;
        }
        Uuid::parse_str(id).ok()
    }

    fn walk<'a>(css: &'a str, wrappers: &mut Vec<&'a str>, rules: &mut Rules<'a>) {
        for block in scan_blocks(css) {
            let header = css[block.header_start..block.header_end].trim();
            let body = &css[block.body_start..block.body_end];
            if wrappers.len() < 16 && ["@media", "@supports", "@container", "@layer"]
                .iter().any(|prefix| header.strip_prefix(prefix)
                    .is_some_and(|text| text.starts_with(|c: char| c.is_whitespace() || c == '(')))
            {
                wrappers.push(header);
                walk(body, wrappers, rules);
                wrappers.pop();
            } else {
                for target in header.split(',').filter_map(id) {
                    rules.entry(target).or_default()
                        .push((wrappers.clone(), header, parse_declarations(body)));
                }
            }
        }
    }

    let mut old = Rules::new();
    let mut next = Rules::new();
    walk(before, &mut Vec::new(), &mut old);
    walk(after, &mut Vec::new(), &mut next);
    old.keys().chain(next.keys()).copied()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter().filter(|id| old.get(id) != next.get(id)).collect()
}

fn normalized_header(css: &str, block: &CssBlock) -> String {
    let raw = &css[block.header_start..block.header_end];
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn split_selector_state(selector_id: &str) -> (&str, &str) {
    for suffix in [
        ":not(#_):not(#_):not(#_)",
        "::before",
        "::after",
        ":focus-visible",
        "[aria-checked=\"true\"]",
        "[aria-disabled=\"true\"]",
        ":hover",
        ":focus",
        ":active",
        ":disabled",
        ":checked",
    ] {
        if let Some(base) = selector_id.strip_suffix(suffix)
            && !base.is_empty()
        {
            return (base, suffix);
        }
    }
    (selector_id, "")
}

fn is_managed_selector(header: &str, selector_id: &str) -> bool {
    let (base, suffix) = split_selector_state(selector_id);
    let target_double = format!("[data-d=\"{base}\"]{suffix}");
    let target_single = format!("[data-d='{base}']{suffix}");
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

fn visit_declarations(body: &str, mut visit: impl FnMut(&str, std::ops::Range<usize>)) {
    let bytes = body.as_bytes();
    let mut i = 0;
    let mut start = 0;
    let mut nested = 0usize;
    while i <= bytes.len() {
        if i == bytes.len() || (bytes[i] == b';' && nested == 0) {
            let chunk = strip_leading_comments_and_ws(&body[start..i]);
            if let Some((prop, val)) = chunk.split_once(':') {
                let prop = prop.trim();
                let trimmed = val.trim_start();
                if !prop.is_empty() && !trimmed.is_empty() {
                    let from = i - trimmed.len();
                    visit(prop, from..from + trimmed.trim_end().len());
                }
            }
            i += 1;
            start = i;
            continue;
        }
        match bytes[i] {
            b'"' | b'\'' => i = skip_string(bytes, i),
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => i = skip_comment(bytes, i),
            b'(' | b'[' => { nested += 1; i += 1; }
            b')' | b']' => { nested = nested.saturating_sub(1); i += 1; }
            _ => i += 1,
        }
    }
}

pub(crate) fn parse_declarations(body: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    visit_declarations(body, |prop, value| out.push((prop.to_owned(), body[value].to_owned())));
    out
}

fn declaration_value(body: &str, name: &str) -> Option<std::ops::Range<usize>> {
    let mut found = None;
    visit_declarations(body, |prop, range| {
        if prop.eq_ignore_ascii_case(name) {
            found = Some(range);
        }
    });
    found
}

fn generated_boundary(css: &str, blocks: &[CssBlock]) -> Option<usize> {
    blocks.iter().position(|b| {
        css[b.header_start..b.header_end].trim_end() == ".desegnos-page"
            && declaration_value(&css[b.body_start..b.body_end], "--desegnos-unit").is_some()
    })
}

fn generated_viewport(css: &str, blocks: &[CssBlock]) -> Option<usize> {
    blocks.iter().position(|b| {
        let body = &css[b.body_start..b.body_end];
        css[b.header_start..b.header_end].trim_end() == ".desegnos-viewport"
            && declaration_value(body, "container-type")
                .is_some_and(|range| &body[range] == "inline-size")
    })
}

fn generated_root(css: &str, blocks: &[CssBlock]) -> Option<usize> {
    let boundary = generated_boundary(css, blocks)?;
    let viewport = generated_viewport(css, &blocks[..boundary])?;
    (viewport + 1..boundary).find(|&index| {
        let b = &blocks[index];
        css[b.header_start..b.header_end].trim_end() == ":root"
            && declaration_value(&css[b.body_start..b.body_end], "color-scheme").is_some()
    })
}

fn shared_token_usage<'a>(
    css: &'a str,
    tokens: &BTreeMap<String, std::ops::Range<usize>>,
) -> (HashSet<&'a str>, HashSet<&'a str>) {
    let name = |s: &'a str| {
        let len = s.bytes().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')).count();
        &s[..len]
    };
    let (mut defined, mut referenced) = (HashSet::new(), HashSet::new());
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => i = skip_string(bytes, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => i = skip_comment(bytes, i),
            b'\\' => i += 2,
            b'-' if bytes.get(i + 1) == Some(&b'-') => {
                let property = name(&css[i..]);
                i += property.len();
                if tokens.contains_key(property) && strip_leading_comments_and_ws(&css[i..]).starts_with(':') {
                    defined.insert(property);
                }
            }
            b'v' | b'V' if bytes.get(i..i + 4).is_some_and(|s| s.eq_ignore_ascii_case(b"var(")) => {
                let argument = strip_leading_comments_and_ws(&css[i + 4..]);
                let property = name(argument);
                if tokens.contains_key(property) {
                    referenced.insert(property);
                }
                i += 4;
            }
            _ => i += 1,
        }
    }
    (defined, referenced)
}

/// Refresh the generated project tokens in emitted CSS without rewriting
/// authored declarations. New tokens get defaults only where referenced and
/// not yet defined by either the generator or the author.
pub(crate) fn refresh_generated_style_tokens(css: &mut String, generated: &str) {
    let generated_blocks = scan_blocks(generated);
    let Some(fresh) = generated_root(generated, &generated_blocks)
        .map(|index| &generated_blocks[index])
    else {
        return;
    };
    let fresh_body = &generated[fresh.body_start..fresh.body_end];
    let mut tokens = BTreeMap::new();
    visit_declarations(fresh_body, |property, range| {
        if property.starts_with("--colour-")
            || property.starts_with("--text-")
            || property.starts_with("--token-")
        {
            tokens.insert(property.to_owned(), range);
        }
    });

    let blocks = scan_blocks(css);
    let root = generated_root(css, &blocks).map(|index| &blocks[index]);
    let mut edits = Vec::new();
    let mut changed_text = HashSet::new();
    let text_id = |property: &str, ids: &mut HashSet<String>| {
        if let Some(id) = property.strip_prefix("--text-").and_then(|tail| tail.get(..36)) {
            ids.insert(id.to_owned());
        }
    };
    if let Some(root) = root {
        let body = &css[root.body_start..root.body_end];
        let mut seen = HashSet::new();
        visit_declarations(body, |property, range| {
            if let Some(token) = tokens.get(property)
                && seen.insert(token.start)
                && body[range.clone()] != fresh_body[token.clone()]
            {
                let fresh_value = &fresh_body[token.clone()];
                text_id(property, &mut changed_text);
                edits.push((root.body_start + range.start..root.body_start + range.end, fresh_value));
            }
        });
    }
    let (defined, referenced) = shared_token_usage(css, &tokens);
    let mut defaults = String::new();
    let mut token_defaults = String::new();
    for (property, span) in &tokens {
        if property.starts_with("--token-") {
            if !defined.contains(property.as_str()) {
                token_defaults.push_str(property);
                token_defaults.push(':');
                token_defaults.push_str(&fresh_body[span.clone()]);
                token_defaults.push(';');
            }
        } else if referenced.contains(property.as_str()) && !defined.contains(property.as_str()) {
            text_id(property, &mut changed_text);
            defaults.push_str(property);
            defaults.push(':');
            defaults.push_str(&fresh_body[span.clone()]);
            defaults.push(';');
        }
    }
    // A new shared font variant may need its bundled face, already prepared by
    // the same generator. Keep existing face rules, including author overrides.
    let font_face = |css: &str, b: &CssBlock| css[b.header_start..b.header_end].trim_end() == "@font-face";
    let face_values = |body: &str| {
        ["font-family", "font-weight", "font-style"]
            .map(|prop| declaration_value(body, prop))
    };
    let existing_faces: Vec<_> = if changed_text.is_empty() {
        Vec::new()
    } else {
        blocks.iter().filter(|b| font_face(css, b)).map(|b| {
            let body = &css[b.body_start..b.body_end];
            face_values(body).map(|value| value.map(|span| &body[span]))
        }).collect()
    };
    let mut faces = String::new();
    if !changed_text.is_empty() {
        for block in generated_blocks.iter().filter(|b| font_face(generated, b)) {
            let body = &generated[block.body_start..block.body_end];
            let values = face_values(body).map(|value| value.map(|span| &body[span]));
            let [Some(family), Some(weight), Some(style)] = values else { continue };
            if existing_faces.contains(&values) {
                continue;
            }
            let matches = changed_text.iter().any(|id| {
                let token = |prop| tokens.get(&format!("--text-{id}-{prop}"))
                    .map(|span| &fresh_body[span.clone()]);
                token("font-family").is_some_and(|list| {
                    list.strip_prefix(family).is_some_and(|rest| rest.starts_with(','))
                }) && token("font-weight") == Some(weight) && token("font-style") == Some(style)
            });
            if matches {
                faces.push_str(&generated[block.header_start..block.block_end]);
                faces.push('\n');
            }
        }
    }
    for (span, value) in edits.into_iter().rev() {
        css.replace_range(span, value);
    }
    if !faces.is_empty() {
        if let Some(root) = root {
            css.insert_str(root.header_start, &faces);
        } else {
            css.push('\n');
            css.push_str(&faces);
        }
    }
    if !defaults.is_empty() {
        css.push_str("\n:where(:root){");
        css.push_str(&defaults);
        css.push_str("}\n");
    }
    if !token_defaults.is_empty() {
        css.push_str("\n:where(:root){");
        css.push_str(&token_defaults);
        css.push_str("}\n");
    }
    refresh_dark_mode_tokens(css, generated, &generated_blocks);
}

fn dark_media_root_body(source: &str, blocks: &[CssBlock]) -> Option<(usize, usize)> {
    for block in blocks {
        let header = source[block.header_start..block.header_end].trim();
        let compact: String = header.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.eq_ignore_ascii_case("@media(prefers-color-scheme:dark)") {
            let inner = &source[block.body_start..block.body_end];
            let inner_blocks = scan_blocks(inner);
            if let Some(root) = inner_blocks
                .iter()
                .find(|b| inner[b.header_start..b.header_end].trim() == ":root")
            {
                return Some((
                    block.body_start + root.body_start,
                    block.body_start + root.body_end,
                ));
            }
        }
    }
    None
}

fn refresh_dark_mode_tokens(css: &mut String, generated: &str, generated_blocks: &[CssBlock]) {
    let Some((gen_start, gen_end)) = dark_media_root_body(generated, generated_blocks) else {
        return;
    };
    let fresh_body = &generated[gen_start..gen_end];
    let mut dark_tokens = BTreeMap::new();
    visit_declarations(fresh_body, |property, range| {
        if property.starts_with("--colour-") || property.starts_with("--token-") {
            dark_tokens.insert(property.to_owned(), range);
        }
    });
    if dark_tokens.is_empty() {
        return;
    }
    let blocks = scan_blocks(css);
    let mut edits = Vec::new();
    let mut existing = HashSet::new();
    if let Some((css_start, css_end)) = dark_media_root_body(css, &blocks) {
        let body = &css[css_start..css_end];
        visit_declarations(body, |property, range| {
            existing.insert(property.to_owned());
            if let Some(token) = dark_tokens.get(property)
                && body[range.clone()] != fresh_body[token.clone()]
            {
                edits.push((
                    css_start + range.start..css_start + range.end,
                    &fresh_body[token.clone()],
                ));
            }
        });
    }
    for (span, value) in edits.into_iter().rev() {
        css.replace_range(span, value);
    }
    let mut extra = String::new();
    for (property, span) in &dark_tokens {
        if !existing.contains(property.as_str()) {
            extra.push_str(property);
            extra.push(':');
            extra.push_str(&fresh_body[span.clone()]);
            extra.push(';');
        }
    }
    if !extra.is_empty() {
        css.push_str("\n@media (prefers-color-scheme: dark){:root{");
        css.push_str(&extra);
        css.push_str("}}\n");
    }
}

fn set_declaration(css: &mut String, block: &mut CssBlock, name: &str, value: &str) {
    let body = &css[block.body_start..block.body_end];
    let old_end = block.body_end;
    let old_len = css.len();
    if let Some(range) = declaration_value(body, name) {
        css.replace_range(block.body_start + range.start..block.body_start + range.end, value);
    } else {
        let separator = if body.trim_end().ends_with(';') { "" } else { ";" };
        css.insert_str(block.body_end, &format!("{separator}{name}:{value};"));
    }
    block.body_end = css.len() - (old_len - old_end);
}

/// Update only the scaffolding generated for this layout, not any authored
/// wrapper, media rule, or element declaration.
pub(crate) fn resize_generated_boundary(
    code: &mut PageCode,
    width: Option<u32>,
    height: Option<f64>,
    kind: Option<crate::BoundaryKind>,
) {
    let css = &mut code.css;
    let mut blocks = scan_blocks(css);
    let Some(boundary) = generated_boundary(css, &blocks) else {
        return;
    };
    let viewport = width.and_then(|_| generated_viewport(css, &blocks[..boundary]));
    let rule = &mut blocks[boundary];
    if let Some(width) = width {
        set_declaration(css, rule, "--desegnos-unit", &crate::web_codegen::boundary_unit(width));
    }
    if let Some(height) = height {
        set_declaration(css, rule, "height", &crate::web_codegen::length(height));
    }
    if let Some(kind) = kind {
        let overflow = if kind == crate::BoundaryKind::Screen { "auto" } else { "visible" };
        set_declaration(css, rule, "overflow", overflow);
    }
    if let (Some(viewport), Some(width)) = (viewport, width) {
        set_declaration(css, &mut blocks[viewport], "max-width", &format!("{width}px"));
    }
}

pub(crate) fn set_generated_appearance(code: &mut PageCode, scheme: &str) {
    let css = &mut code.css;
    let mut blocks = scan_blocks(css);
    let Some(boundary) = generated_boundary(css, &blocks) else {
        return;
    };
    let Some(root) = generated_root(css, &blocks) else {
        return;
    };
    let body = &css[blocks[root].body_start..blocks[root].body_end];
    let scheme_range = declaration_value(body, "color-scheme").expect("generator root has scheme");
    let was_dark = match &body[scheme_range] {
        "dark" => true,
        "light" => false,
        _ => return, // Leave authored choices such as `light dark` untouched.
    };
    let foreground = |dark| if dark { "#ffffff" } else { "#111111" };
    let rule = &mut blocks[boundary];
    let body = &css[rule.body_start..rule.body_end];
    if declaration_value(body, "color").is_some_and(|range| &body[range] == foreground(was_dark)) {
        set_declaration(css, rule, "color", foreground(scheme == "dark"));
    }
    set_declaration(css, &mut blocks[root], "color-scheme", scheme);
    crate::code_index::set_generated_scheme_meta(&mut code.html, scheme);
}

/// Code mode stores a copy of the generated boundary rule. Keep that rule in
/// sync on an explicit background edit without rewriting authored selectors,
/// conditional rules, or background images.
pub(crate) fn set_generated_background(code: &mut PageCode, colour: &str) {
    let css = &mut code.css;
    let mut blocks = scan_blocks(css);
    let Some(index) = generated_boundary(css, &blocks) else {
        return;
    };
    let block = &mut blocks[index];
    let body = &css[block.body_start..block.body_end];
    let mut background = None;
    visit_declarations(body, |property, value| {
        if property.eq_ignore_ascii_case("background-color") {
            background = Some(value);
        } else if property.eq_ignore_ascii_case("background") {
            background = crate::limits::is_page_background(&body[value.clone()]).then_some(value);
        }
    });
    if let Some(value) = background {
        css.replace_range(block.body_start + value.start..block.body_start + value.end, colour);
    } else {
        set_declaration(css, block, "background-color", colour);
    }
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
    let (base, suffix) = split_selector_state(selector_id);
    let mut out = format!("{indent}[data-d=\"{base}\"]{suffix} {{\n");
    for (prop, val) in decls {
        out.push_str(&format!("{indent}  {prop}: {val};\n"));
    }
    out.push_str(&format!("{indent}}}"));
    out
}

fn is_wrapped_control_visual_property(property: &str) -> bool {
    matches!(
        property,
        "background"
            | "background-color"
            | "color"
            | "border"
            | "border-color"
            | "border-width"
            | "border-style"
            | "border-top"
            | "border-right"
            | "border-bottom"
            | "border-left"
            | "border-radius"
            | "box-shadow"
            | "filter"
            | "backdrop-filter"
            | "-webkit-backdrop-filter"
            | "opacity"
            | "padding"
            | "padding-top"
            | "padding-right"
            | "padding-bottom"
            | "padding-left"
            | "font"
            | "font-family"
            | "font-size"
            | "font-weight"
            | "font-style"
            | "line-height"
            | "letter-spacing"
            | "text-align"
            | "text-decoration"
            | "text-decoration-line"
            | "text-transform"
            | "text-shadow"
    )
}

const WRAPPED_CONTROL_CHILD: &str = "> :is(button, a, input, select, textarea):only-child";

fn inspector_outer_selector(id: Uuid) -> String {
    format!("[data-desegnos-id=\"{id}\"], [data-d=\"{id}\"]")
}

fn inspector_visual_selector(id: Uuid) -> String {
    format!(
        "[data-desegnos-id=\"{id}\"]:not(:has({WRAPPED_CONTROL_CHILD})), \
         [data-d=\"{id}\"]:not(:has({WRAPPED_CONTROL_CHILD})), \
         [data-desegnos-id=\"{id}\"] {WRAPPED_CONTROL_CHILD}, \
         [data-d=\"{id}\"] {WRAPPED_CONTROL_CHILD}"
    )
}

/// Extract the layer UUID from an inspector visual-target selector emitted by
/// `patch_inspector_css`, so CSS read-back resolves declarations without
/// needing `:has()` support in the static DOM selector engine.
pub(crate) fn inspector_visual_selector_id(header: &str) -> Option<Uuid> {
    let trimmed = header.trim();
    let rest = trimmed.strip_prefix("[data-desegnos-id=\"")?;
    let (id_str, _) = rest.split_once("\"]:not(:has(")?;
    let id = Uuid::parse_str(id_str).ok()?;
    (trimmed == inspector_visual_selector(id)).then_some(id)
}

fn format_inspector_block(selector: &str, declarations: &[(String, String)]) -> String {
    // A border shorthand resets its individual colors. Keep a separately
    // edited border color after the shorthand regardless of edit order.
    let mut rule = format!("{selector} {{\n");
    for (property, value) in declarations {
        if property != "border-color" {
            rule.push_str(&format!("  {property}: {value};\n"));
        }
    }
    if let Some((property, value)) = declarations
        .iter()
        .find(|(property, _)| property == "border-color")
    {
        rule.push_str(&format!("  {property}: {value};\n"));
    }
    rule.push('}');
    rule
}

/// Apply inspector CSS property changes to a layout's code and fold them into
/// the element's unique `.class` rule whenever no higher-specificity or later
/// competing rule can override them.
pub fn patch_inspector_code(
    code: &mut PageCode,
    id: Uuid,
    changes: BTreeMap<String, Option<String>>,
) {
    if changes.is_empty() {
        return;
    }
    patch_inspector_css(&mut code.css, id, changes);
    if !code.html.trim().is_empty() {
        let (folded, count) = crate::web_codegen::consolidate_generated_blocks(&code.html, &code.css);
        if count > 0 {
            code.css = folded;
        }
    }
}

/// Store explicit inspector changes in the authored stylesheet. An owned rule
/// can be edited or removed in Code; normal author declarations, media rules
/// and keyframes are never rewritten as a side effect of dragging a slider.
pub(crate) fn patch_inspector_css(css: &mut String, id: Uuid, changes: BTreeMap<String, Option<String>>) {
    if changes.is_empty() {
        return;
    }
    const MARKER: &str = INSPECTOR_MARKER;
    let outer_selector = inspector_outer_selector(id);
    let visual_selector = inspector_visual_selector(id);
    let blocks = scan_blocks(css);
    let first_idx = blocks.iter().position(|block| {
        let header = css[block.header_start..block.header_end].trim();
        (header == outer_selector || header == visual_selector)
            && css[..block.header_start].trim_end().ends_with(MARKER)
    });
    let (existing_span, declarations) = if let Some(idx) = first_idx {
        let first = &blocks[idx];
        let mut decls = parse_declarations(&css[first.body_start..first.body_end]);
        let mut end = first.block_end;
        if let Some(next) = blocks.get(idx + 1) {
            let between = &css[first.block_end..next.header_start];
            let next_header = css[next.header_start..next.header_end].trim();
            if between.trim().is_empty()
                && (next_header == outer_selector || next_header == visual_selector)
            {
                decls.extend(parse_declarations(&css[next.body_start..next.body_end]));
                end = next.block_end;
            }
        }
        (Some((first.header_start, end)), decls)
    } else {
        (None, Vec::new())
    };
    let changes = changes
        .into_iter()
        .map(|(name, value)| (name, value.map(|value| format!("{value}!important"))))
        .collect();
    let declarations = apply_declaration_patch(declarations, &changes);
    if declarations.is_empty() {
        if let Some((start, end)) = existing_span {
            let marker = css[..start].trim_end().len() - MARKER.len();
            css.replace_range(marker..end, "");
        }
        return;
    }
    let (visual_decls, outer_decls): (Vec<_>, Vec<_>) = declarations
        .into_iter()
        .partition(|(property, _)| is_wrapped_control_visual_property(property));
    let mut rules = Vec::new();
    if !outer_decls.is_empty() {
        rules.push(format_inspector_block(&outer_selector, &outer_decls));
    }
    if !visual_decls.is_empty() {
        rules.push(format_inspector_block(&visual_selector, &visual_decls));
    }
    let rendered = rules.join("\n");
    if let Some((start, end)) = existing_span {
        css.replace_range(start..end, &rendered);
    } else {
        css.push_str(&format!("\n{MARKER}\n{rendered}\n"));
    }
}

fn remove_rule(css: &str, block: &CssBlock) -> String {
    let prefix = css[..block.header_start].trim_end_matches([' ', '\t']);
    let suffix = &css[block.block_end..];
    let rest = suffix.strip_prefix("\r\n").or_else(|| suffix.strip_prefix('\n')).unwrap_or(suffix);
    format!("{prefix}{rest}")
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
        if next.is_empty() {
            return remove_rule(scope_css, block);
        }
        let formatted = format_rule(selector_id, &next, indent);
        return format!("{prefix}{}{suffix}", formatted.trim_start());
    }

    let next = apply_declaration_patch(Vec::new(), declarations);
    if next.is_empty() {
        return scope_css.to_owned();
    }
    let formatted = format_rule(selector_id, &next, indent);
    let (base, suffix) = split_selector_state(selector_id);
    if matches!(suffix, ":hover" | ":focus") {
        let active_key = format!("{base}:active");
        if let Some(active_block) = blocks
            .iter()
            .find(|b| is_managed_selector(&normalized_header(scope_css, b), &active_key))
        {
            let before = &scope_css[..active_block.header_start];
            let after = &scope_css[active_block.header_start..];
            let sep = if before.is_empty() || before.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            return format!("{before}{sep}{formatted}\n{after}");
        }
    }
    if scope_css.trim().is_empty() {
        format!("{formatted}\n")
    } else if scope_css.ends_with('\n') {
        format!("{scope_css}{formatted}\n")
    } else {
        format!("{scope_css}\n{formatted}\n")
    }
}

/// Enable or disable an authored `::before` or `::after` decorative pseudo-element
/// on `id` without modifying the authored pseudo-element rules themselves.
pub fn patch_pseudo_decoration_enabled(
    css: &str,
    id: Uuid,
    pseudo: &str,
    enabled: bool,
) -> String {
    let suffix = match pseudo.trim().trim_start_matches(':').to_ascii_lowercase().as_str() {
        "before" => "::before",
        "after" => "::after",
        _ => return css.to_owned(),
    };
    let mut patch = BTreeMap::new();
    if enabled {
        patch.insert("display".into(), None);
        patch.insert("content".into(), None);
    } else {
        patch.insert("display".into(), Some("none !important".into()));
        patch.insert("content".into(), Some("none !important".into()));
    }
    patch_managed_css(css, &format!("{id}{suffix}"), None, &patch)
}

const HIGH_SPECIFICITY_SUFFIX: &str = ":not(#_):not(#_):not(#_)";
const OVERRIDE_LAYER_DECL: &str = "@layer desegnos-override;";

fn is_override_layer_header(header: &str) -> bool {
    let compact: String = header
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    compact == "@layer desegnos-override"
}

fn ensure_override_layer_statement(css: &str) -> String {
    if css.contains(OVERRIDE_LAYER_DECL) {
        return css.to_owned();
    }
    let trimmed = css.trim_start();
    if trimmed.to_ascii_lowercase().starts_with("@charset")
        && let Some(semi) = trimmed.find(';')
    {
        let offset = css.len() - trimmed.len() + semi + 1;
        let after = &css[offset..];
        let sep = if after.starts_with('\n') { "" } else { "\n" };
        return format!("{}\n{OVERRIDE_LAYER_DECL}{sep}{after}", &css[..offset]);
    }
    if css.is_empty() {
        format!("{OVERRIDE_LAYER_DECL}\n")
    } else {
        format!("{OVERRIDE_LAYER_DECL}\n{css}")
    }
}

fn strip_override_layer_statement_if_unused(css: &str) -> String {
    let has_override_block = scan_blocks(css)
        .iter()
        .any(|b| is_override_layer_header(&normalized_header(css, b)));
    if has_override_block {
        return css.to_owned();
    }
    if let Some(pos) = css.find(OVERRIDE_LAYER_DECL) {
        let mut end = pos + OVERRIDE_LAYER_DECL.len();
        if css[end..].starts_with("\r\n") {
            end += 2;
        } else if css[end..].starts_with('\n') {
            end += 1;
        }
        return format!("{}{}", &css[..pos], &css[end..]);
    }
    css.to_owned()
}

/// Deterministically patches a managed `[data-d="<selector_id>"]` CSS rule (either at the
/// top level, inside `@layer desegnos-override` for high-specificity `!important` overrides,
/// or inside `@media (max-width: <w>px)`), leaving all custom CSS, `@keyframes`,
/// `:hover` rules, comments, and unrelated blocks untouched.
pub fn patch_managed_css(
    css: &str,
    selector_id: &str,
    breakpoint_max_width: Option<u32>,
    declarations: &BTreeMap<String, Option<String>>,
) -> String {
    let Some(max_width) = breakpoint_max_width else {
        if selector_id.ends_with(HIGH_SPECIFICITY_SUFFIX) {
            let blocks = scan_blocks(css);
            if let Some(layer_block) = blocks
                .iter()
                .find(|b| is_override_layer_header(&normalized_header(css, b)))
            {
                let inner = &css[layer_block.body_start..layer_block.body_end];
                let patched_inner = patch_selector_in_scope(inner, selector_id, declarations, "  ");
                let prefix = &css[..layer_block.header_start];
                let suffix = &css[layer_block.block_end..];
                if patched_inner.trim().is_empty() {
                    let removed = remove_rule(css, layer_block);
                    return strip_override_layer_statement_if_unused(&removed);
                }
                let layer_header = &css[layer_block.header_start..layer_block.body_start];
                let body = if patched_inner.starts_with('\n') {
                    patched_inner
                } else {
                    format!("\n{patched_inner}")
                };
                return ensure_override_layer_statement(&format!(
                    "{prefix}{layer_header}{body}}}{suffix}"
                ));
            }
            let next = apply_declaration_patch(Vec::new(), declarations);
            if next.is_empty() {
                return css.to_owned();
            }
            let rule = format_rule(selector_id, &next, "  ");
            let block = format!("@layer desegnos-override {{\n{rule}\n}}\n");
            let appended = if css.trim().is_empty() {
                block
            } else if css.ends_with('\n') {
                format!("{css}{block}")
            } else {
                format!("{css}\n{block}")
            };
            return ensure_override_layer_statement(&appended);
        }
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
            return remove_rule(css, media);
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

fn is_dual_id_selector(header: &str, base: &str) -> bool {
    header == format!("[data-d=\"{base}\"], [data-desegnos-id=\"{base}\"]")
        || header == format!("[data-d=\"{base}\"],[data-desegnos-id=\"{base}\"]")
        || header == format!("[data-desegnos-id=\"{base}\"], [data-d=\"{base}\"]")
        || header == format!("[data-desegnos-id=\"{base}\"],[data-d=\"{base}\"]")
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

    let (base, suffix) = split_selector_state(selector_id);
    let blocks = scan_blocks(scope);
    let mut out = BTreeMap::new();
    for block in &blocks {
        let header = normalized_header(scope, block);
        if breakpoint_max_width.is_none()
            && selector_id.ends_with(HIGH_SPECIFICITY_SUFFIX)
            && is_override_layer_header(&header)
        {
            let inner = &scope[block.body_start..block.body_end];
            for inner_block in scan_blocks(inner) {
                let inner_header = normalized_header(inner, &inner_block);
                if is_managed_selector(&inner_header, selector_id) {
                    for (k, v) in
                        parse_declarations(&inner[inner_block.body_start..inner_block.body_end])
                    {
                        out.insert(k, v);
                    }
                }
            }
            continue;
        }
        if is_managed_selector(&header, selector_id)
            || (suffix.is_empty() && is_dual_id_selector(&header, base))
        {
            for (k, v) in parse_declarations(&scope[block.body_start..block.body_end]) {
                out.insert(k, v);
            }
        }
    }
    out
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
    if let Some(code) = &size.code {
        return Ok(code.as_ref().clone());
    }
    let document = crate::CanvasDocument::single_layout(project, page_id, size_id)?;
    let js = document.patch_script(page_id);
    let html = crate::web_codegen::attach_linked_slot_ids_for_layout(
        project,
        page_id,
        size_id,
        &add_data_d_attributes(&document.html),
    );
    Ok(PageCode {
        html,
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
        size.code = Some(code.into());
    }
    Ok(changed)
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
    if effect == "custom" {
        return css.to_owned();
    }
    let needle = hover_effect_marker(selector_id);
    let blocks = scan_blocks(css);
    let mut base = if let Some(block) = blocks
        .iter()
        .find(|b| normalized_header(css, b) == needle)
    {
        remove_rule(css, block)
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
        format!("{}\n\n{rule}\n", base.trim_end_matches(['\r', '\n']))
    } else {
        decls.insert("transition".into(), None);
        patch_managed_css(&base, selector_id, None, &decls)
    }
}

fn state_selector_key(selector_id: &str, state: &str) -> String {
    match state.trim().to_ascii_lowercase().as_str() {
        "hover" | ":hover" => format!("{selector_id}:hover"),
        "focus" | ":focus" => format!("{selector_id}:focus"),
        "active" | ":active" => format!("{selector_id}:active"),
        _ => selector_id.to_owned(),
    }
}

/// Patches managed CSS declarations for a pseudo-state (`hover`, `focus`, `active`)
/// or the default rule (`default` / empty), preserving all other rules.
pub fn patch_state_css(
    css: &str,
    selector_id: &str,
    state: &str,
    breakpoint_max_width: Option<u32>,
    declarations: &BTreeMap<String, Option<String>>,
) -> String {
    let key = state_selector_key(selector_id, state);
    patch_managed_css(css, &key, breakpoint_max_width, declarations)
}

/// Replaces all managed CSS declarations for a pseudo-state (`hover`, `focus`, `active`)
/// from raw CSS declaration lines (`prop: value;`). Empty input removes the state rule.
pub fn replace_state_css_declarations(
    css: &str,
    selector_id: &str,
    state: &str,
    raw_declarations: &str,
) -> String {
    let key = state_selector_key(selector_id, state);
    let existing = read_managed_css(css, &key, None);
    let mut patch: BTreeMap<String, Option<String>> = existing
        .into_keys()
        .map(|prop| (prop, None))
        .collect();
    for (prop, val) in parse_declarations(raw_declarations) {
        let prop = prop.trim().to_ascii_lowercase();
        let val = val.trim();
        if !prop.is_empty() && !val.is_empty() {
            patch.insert(prop, Some(val.to_owned()));
        }
    }
    patch_managed_css(css, &key, None, &patch)
}

/// Reads managed CSS declarations for a pseudo-state (`hover`, `focus`, `active`)
/// or the default rule.
pub fn read_state_css(
    css: &str,
    selector_id: &str,
    state: &str,
    breakpoint_max_width: Option<u32>,
) -> BTreeMap<String, String> {
    let key = state_selector_key(selector_id, state);
    read_managed_css(css, &key, breakpoint_max_width)
}

/// Builds a temporary `!important` preview stylesheet that forces the given
/// pseudo-state's authored declarations onto the canvas elements so designers
/// can preview `:hover`, `:focus`, or `:active` live.
pub fn state_preview_css(selector_ids: &[String], css: &str, state: &str) -> Option<String> {
    if selector_ids.is_empty() {
        return None;
    }
    let state = match state.trim().to_ascii_lowercase().as_str() {
        "hover" | ":hover" => "hover",
        "focus" | ":focus" => "focus",
        "active" | ":active" => "active",
        _ => return None,
    };
    let mut out = String::new();
    for id in selector_ids {
        let decls = read_state_css(css, id, state, None);
        if decls.is_empty() {
            continue;
        }
        out.push_str(&format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"] {{\n"));
        for (prop, val) in decls {
            let clean = val
                .strip_suffix("!important")
                .unwrap_or(&val)
                .trim();
            if !clean.is_empty() {
                out.push_str(&format!("  {prop}: {clean} !important;\n"));
            }
        }
        out.push_str("}\n");
    }
    (!out.is_empty()).then_some(out)
}

/// Patches CSS positioning (`auto` / `sticky` / `fixed`), vertical offsets, and `z-index`.
pub fn patch_position_css(
    css: &str,
    selector_id: &str,
    mode: &str,
    top: Option<&str>,
    bottom: Option<&str>,
    z_index: Option<i32>,
) -> String {
    let mut decls = BTreeMap::new();
    match mode.trim().to_ascii_lowercase().as_str() {
        "sticky" | "fixed" => {
            let mode = mode.trim().to_ascii_lowercase();
            decls.insert("position".into(), Some(mode));
            decls.insert(
                "top".into(),
                top.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
            );
            decls.insert(
                "bottom".into(),
                bottom.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned),
            );
            decls.insert("z-index".into(), z_index.map(|z| z.to_string()));
        }
        _ => {
            decls.insert("position".into(), None);
            decls.insert("top".into(), None);
            decls.insert("bottom".into(), None);
            decls.insert("z-index".into(), None);
        }
    }
    patch_managed_css(css, selector_id, None, &decls)
}

/// Reads managed CSS positioning `(mode, top, bottom, z_index)` for an element.
pub fn read_position_css(
    css: &str,
    selector_id: &str,
) -> (String, Option<String>, Option<String>, Option<i32>) {
    let decls = read_managed_css(css, selector_id, None);
    let mode = decls
        .get("position")
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| v == "sticky" || v == "fixed")
        .unwrap_or_else(|| "auto".into());
    let top = decls.get("top").cloned();
    let bottom = decls.get("bottom").cloned();
    let z_index = decls
        .get("z-index")
        .and_then(|v| v.trim().parse::<i32>().ok());
    (mode, top, bottom, z_index)
}

/// Patches image framing (`object-fit`, `object-position`, `clip-path`) on a managed element rule.
pub fn patch_image_framing_css(
    css: &str,
    selector_id: &str,
    object_fit: Option<&str>,
    object_position: Option<&str>,
    clip_path: Option<&str>,
) -> String {
    let mut decls = BTreeMap::new();
    if let Some(fit) = object_fit {
        let fit = fit.trim().to_ascii_lowercase();
        let val = matches!(fit.as_str(), "cover" | "contain" | "fill" | "none" | "scale-down")
            .then_some(fit);
        decls.insert("object-fit".into(), val);
    }
    if let Some(pos) = object_position {
        let pos = pos.trim();
        decls.insert("object-position".into(), (!pos.is_empty()).then(|| pos.to_owned()));
    }
    if let Some(mask) = clip_path {
        let mask = mask.trim();
        let val = (!mask.is_empty() && !mask.eq_ignore_ascii_case("none")).then(|| mask.to_owned());
        decls.insert("clip-path".into(), val);
    }
    patch_managed_css(css, selector_id, None, &decls)
}

/// Reads managed image framing `(object_fit, object_position, clip_path)`.
pub fn read_image_framing_css(
    css: &str,
    selector_id: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    let decls = read_managed_css(css, selector_id, None);
    (
        decls.get("object-fit").cloned(),
        decls.get("object-position").cloned(),
        decls.get("clip-path").cloned(),
    )
}

/// Patches text-transform, text-shadow, and list styling declarations on a managed element rule.
pub fn patch_text_format_css(
    css: &str,
    selector_id: &str,
    text_transform: Option<&str>,
    text_shadow: Option<&str>,
    list_style: Option<&str>,
) -> String {
    let mut decls = BTreeMap::new();
    if let Some(transform) = text_transform {
        let t = transform.trim().to_ascii_lowercase();
        let val = matches!(t.as_str(), "uppercase" | "lowercase" | "capitalize").then_some(t);
        decls.insert("text-transform".into(), val);
    }
    if let Some(shadow) = text_shadow {
        let s = shadow.trim();
        let val = (!s.is_empty() && !s.eq_ignore_ascii_case("none")).then(|| s.to_owned());
        decls.insert("text-shadow".into(), val);
    }
    if let Some(list) = list_style {
        match list.trim().to_ascii_lowercase().as_str() {
            "disc" | "ul" => {
                decls.insert("list-style-type".into(), Some("disc".into()));
                decls.insert("padding-left".into(), Some("1.25em".into()));
            }
            "decimal" | "ol" => {
                decls.insert("list-style-type".into(), Some("decimal".into()));
                decls.insert("padding-left".into(), Some("1.25em".into()));
            }
            _ => {
                decls.insert("list-style-type".into(), None);
                decls.insert("padding-left".into(), None);
            }
        }
    }
    patch_managed_css(css, selector_id, None, &decls)
}

/// Reads managed text format extras `(text_transform, text_shadow, list_style_type)`.
pub fn read_text_format_css(
    css: &str,
    selector_id: &str,
) -> (Option<String>, Option<String>, Option<String>) {
    let decls = read_managed_css(css, selector_id, None);
    (
        decls.get("text-transform").cloned(),
        decls.get("text-shadow").cloned(),
        decls.get("list-style-type").cloned(),
    )
}

fn escape_html_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Converts a `[data-d="<id>"]` element's inner lines between plain text and a
/// semantic `<ul>`/`<ol>` list in authored HTML.
pub fn toggle_html_list(html: &str, selector_id: &str, list_kind: Option<&str>) -> String {
    if html.trim().is_empty() {
        return html.to_owned();
    }
    let doc = Document::from(html);
    let sel = doc.select(&format!(
        "[data-d=\"{selector_id}\"], [data-desegnos-id=\"{selector_id}\"]"
    ));
    let Some(node) = sel.nodes().first() else {
        return html.to_owned();
    };
    let existing_items: Vec<String> = {
        let items = sel.select("li");
        if items.length() > 0 {
            items
                .nodes()
                .iter()
                .map(|li| li.text().trim().to_owned())
                .filter(|line| !line.is_empty())
                .collect()
        } else {
            node.text()
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect()
        }
    };
    match list_kind.map(|k| k.trim().to_ascii_lowercase()).as_deref() {
        Some("ul" | "disc") => {
            let body: String = existing_items
                .iter()
                .map(|item| format!("<li>{}</li>", escape_html_text(item)))
                .collect();
            node.set_html(format!("<ul style=\"margin:0;padding-left:1.25em;list-style-type:disc\">{body}</ul>"));
        }
        Some("ol" | "decimal") => {
            let body: String = existing_items
                .iter()
                .map(|item| format!("<li>{}</li>", escape_html_text(item)))
                .collect();
            node.set_html(format!("<ol style=\"margin:0;padding-left:1.25em;list-style-type:decimal\">{body}</ol>"));
        }
        _ => {
            let joined = existing_items.join("\n");
            node.set_text(joined);
        }
    }
    doc.html().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, ElementKind, Rect, Viewport, empty_element};

    #[test]
    fn editing_a_rule_keeps_the_notes_before_it_and_its_breakpoint() {
        let notes = "/* layout */\n/* édition mobile */\n";
        let css = format!("{notes}@media (max-width: 390px) {{\n  /* card */\n  [data-d='card'] {{ left: 1px; }}\n}}\n");
        let patch = BTreeMap::from([("left".into(), Some("2px".into()))]);
        let edited = patch_managed_css(&css, "card", Some(390), &patch);
        assert!(edited.contains("  /* card */\n  [data-d=\"card\"]"), "{edited}");
        let clear = BTreeMap::from([("left".into(), None)]);
        let cleared = patch_managed_css(&edited, "card", Some(390), &clear);
        assert!(cleared.starts_with(notes) && cleared.contains("/* card */"), "{cleared}");
        assert!(read_managed_css(&cleared, "card", Some(390)).is_empty());
    }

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
        alternate.code = Some((PageCode { html: "<p>Already authored</p>".into(), ..PageCode::default() }).into());
        project.pages[0].sizes.push(alternate);

        assert!(migrate_project_to_code(&mut project).unwrap());
        assert!(!migrate_project_to_code(&mut project).unwrap());

        let page = project.page(page_id).unwrap();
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
        assert!(read_managed_css(&lifted, "btn", None).contains_key("transition"));

        assert_eq!(patch_hover_effect(&lifted, "btn", "lift"), lifted);
        let scaled = patch_hover_effect(&lifted, "btn", "scale");
        assert_eq!(read_hover_effect(&scaled, "btn"), "scale");
        assert!(!scaled.contains("translateY(-4px)"));

        let cleared = patch_hover_effect(&scaled, "btn", "none");
        assert_eq!(read_hover_effect(&cleared, "btn"), "none");
        assert!(!cleared.contains(":hover"));
        assert!(cleared.contains(".hero { color: #111; }"));
    }
    #[test]
    fn page_color_changes_do_not_remove_generated_background_images_or_touch_custom_rules() {
        let mut code = PageCode {
            css: ".desegnos-page{position:relative;}\n.desegnos-page{--desegnos-unit:1px;background:url(data:image/svg+xml;base64,ABC) #fff;}\n.card{background:#010203;}".into(),
            ..PageCode::default()
        };
        let original = code.css.clone();
        set_generated_background(&mut code, "#556677");
        set_generated_background(&mut code, "#443322");
        assert_eq!(code.css, original.replace("#fff;}", "#fff;background-color:#443322;}"));

        let mut custom = PageCode { css: "html,body{background:#123456;}.desegnos-page{background:#abc;}".into(), ..PageCode::default() };
        let original = custom.clone();
        set_generated_background(&mut custom, "#556677");
        assert_eq!(custom, original);
    }

    #[test]
    fn patch_inspector_css_targets_wrapped_single_child_control_and_keeps_single_marker() {
        let id = Uuid::new_v4();
        let mut css = ".cta { background: #111111; border-radius: 4px; }\n".to_owned();
        let mut first = BTreeMap::new();
        first.insert("background-color".into(), Some("#2563eb".into()));
        first.insert("min-width".into(), Some("160px".into()));
        patch_inspector_css(&mut css, id, first);

        assert_eq!(css.matches(INSPECTOR_MARKER).count(), 1);
        assert!(css.contains(&format!("[data-desegnos-id=\"{id}\"], [data-d=\"{id}\"]")));
        assert!(css.contains(&format!(
            "[data-d=\"{id}\"] > :is(button, a, input, select, textarea):only-child"
        )));
        assert!(css.contains("background-color: #2563eb!important"));
        assert!(css.contains("min-width: 160px!important"));

        // Patching again updates in place without duplicating the marker.
        let mut second = BTreeMap::new();
        second.insert("background-color".into(), Some("#16a34a".into()));
        patch_inspector_css(&mut css, id, second);
        assert_eq!(css.matches(INSPECTOR_MARKER).count(), 1);
        assert!(css.contains("background-color: #16a34a!important"));
        assert!(!css.contains("#2563eb"));

        // Clearing all properties removes the entire inspector section cleanly.
        let mut clear = BTreeMap::new();
        clear.insert("background-color".into(), None);
        clear.insert("min-width".into(), None);
        patch_inspector_css(&mut css, id, clear);
        assert_eq!(css.matches(INSPECTOR_MARKER).count(), 0);
        assert_eq!(css.trim(), ".cta { background: #111111; border-radius: 4px; }");
    }

    #[test]
    fn patch_inspector_code_keeps_important_shadow_none_over_multiple_class_rules() {
        let id = Uuid::new_v4();
        let mut code = PageCode {
            html: format!(r#"<button class="download" data-d="{id}" data-desegnos-id="{id}">Download</button>"#),
            css: ".download {\n  left: calc(596 * var(--desegnos-unit));\n}\n.download {\n  box-shadow: 0 10px 30px rgba(0, 0, 0, 0.45);\n}\n".into(),
            js: String::new(),
        };
        let mut changes = BTreeMap::new();
        changes.insert("box-shadow".into(), Some("none".into()));
        patch_inspector_code(&mut code, id, changes);
        assert!(
            code.css.contains("box-shadow: none!important;"),
            "must keep !important override when a later .download rule declares box-shadow:\n{}",
            code.css
        );
    }

    #[test]
    fn state_css_patches_reads_clears_and_previews_hover_focus_active() {
        let base = "[data-d=\"cta\"] {\n  background-color: #111111;\n}\n";
        let hover_patch = BTreeMap::from([
            ("background-color".into(), Some("#2563eb".into())),
            ("opacity".into(), Some("0.9".into())),
        ]);
        let with_hover = patch_state_css(base, "cta", "hover", None, &hover_patch);
        assert!(with_hover.contains("[data-d=\"cta\"]:hover"));
        assert_eq!(
            read_state_css(&with_hover, "cta", "hover", None)
                .get("background-color")
                .map(String::as_str),
            Some("#2563eb")
        );
        // Base rule remains untouched.
        assert_eq!(
            read_managed_css(&with_hover, "cta", None)
                .get("background-color")
                .map(String::as_str),
            Some("#111111")
        );

        let focus_patch = BTreeMap::from([("border-color".into(), Some("#3b82f6".into()))]);
        let with_focus = patch_state_css(&with_hover, "cta", "focus", None, &focus_patch);
        let active_patch = BTreeMap::from([("box-shadow".into(), Some("none".into()))]);
        let with_all = patch_state_css(&with_focus, "cta", "active", None, &active_patch);

        assert_eq!(
            read_state_css(&with_all, "cta", "focus", None)
                .get("border-color")
                .map(String::as_str),
            Some("#3b82f6")
        );
        assert_eq!(
            read_state_css(&with_all, "cta", "active", None)
                .get("box-shadow")
                .map(String::as_str),
            Some("none")
        );

        let preview = state_preview_css(&["cta".into()], &with_all, "hover").expect("preview css");
        assert!(preview.contains("[data-d=\"cta\"],[data-desegnos-id=\"cta\"]"));
        assert!(preview.contains("background-color: #2563eb !important;"));

        let clear = BTreeMap::from([
            ("background-color".into(), None),
            ("opacity".into(), None),
        ]);
        let cleared = patch_state_css(&with_all, "cta", "hover", None, &clear);
        assert!(read_state_css(&cleared, "cta", "hover", None).is_empty());
        assert!(!cleared.contains(":hover"));
        assert!(cleared.contains(":focus"));
        assert!(cleared.contains(":active"));
    }

    #[test]
    fn position_css_patches_and_reads_sticky_fixed_offsets_and_z_index() {
        let base = ".hero { color: #111; }\n";
        let sticky = patch_position_css(base, "nav", "sticky", Some("0px"), None, Some(20));
        assert_eq!(
            read_position_css(&sticky, "nav"),
            ("sticky".into(), Some("0px".into()), None, Some(20))
        );

        let fixed = patch_position_css(&sticky, "nav", "fixed", None, Some("24px"), Some(50));
        assert_eq!(
            read_position_css(&fixed, "nav"),
            ("fixed".into(), None, Some("24px".into()), Some(50))
        );

        let reset = patch_position_css(&fixed, "nav", "auto", None, None, None);
        assert_eq!(
            read_position_css(&reset, "nav"),
            ("auto".into(), None, None, None)
        );
        assert!(!reset.contains("position:"));
        assert!(reset.contains(".hero { color: #111; }"));
    }

    #[test]
    fn image_framing_css_patches_and_reads_fit_position_and_clip_path() {
        let css = patch_image_framing_css(
            "",
            "photo",
            Some("contain"),
            Some("100% 0%"),
            Some("circle(50% at 50% 50%)"),
        );
        assert_eq!(
            read_image_framing_css(&css, "photo"),
            (
                Some("contain".into()),
                Some("100% 0%".into()),
                Some("circle(50% at 50% 50%)".into()),
            )
        );

        let cleared_mask = patch_image_framing_css(&css, "photo", None, None, Some("none"));
        assert_eq!(
            read_image_framing_css(&cleared_mask, "photo"),
            (Some("contain".into()), Some("100% 0%".into()), None)
        );
    }

    #[test]
    fn text_format_css_and_html_list_toggle_round_trip() {
        let css = patch_text_format_css(
            "",
            "heading",
            Some("uppercase"),
            Some("0 2px 6px rgba(0, 0, 0, 0.3)"),
            Some("disc"),
        );
        assert_eq!(
            read_text_format_css(&css, "heading"),
            (
                Some("uppercase".into()),
                Some("0 2px 6px rgba(0, 0, 0, 0.3)".into()),
                Some("disc".into()),
            )
        );

        let html = r#"<div data-d="heading">First item
Second item</div>"#;
        let bulleted = toggle_html_list(html, "heading", Some("ul"));
        assert!(bulleted.contains("<ul"));
        assert!(bulleted.contains("<li>First item</li><li>Second item</li>"));
        let numbered = toggle_html_list(&bulleted, "heading", Some("ol"));
        assert!(numbered.contains("<ol"));
        assert!(numbered.contains("<li>First item</li><li>Second item</li>"));
        let plain = toggle_html_list(&numbered, "heading", None);
        assert!(!plain.contains("<ol"));
        assert!(plain.contains("First item\nSecond item"));
    }

    #[test]
    fn live_design_tokens_inject_and_refresh_on_code_backed_boundaries_without_mutating_author_css() {
        let generated = concat!(
            ".desegnos-viewport{container-type:inline-size;}\n",
            ":root{color-scheme:light;--token-brand:#2563eb;--token-space-md:24px;--token-card-radius:12px;}\n",
            "@media (prefers-color-scheme: dark){:root{--token-brand:#93c5fd;}}\n",
            ".desegnos-page{--desegnos-unit:1px;}\n",
        );
        // Generated :root updates existing tokens in place and injects new tokens + dark mode.
        let mut generated_css = String::from(concat!(
            ".desegnos-viewport{container-type:inline-size;}\n",
            ":root{color-scheme:light;--token-brand:#111111;}\n",
            ".desegnos-page{--desegnos-unit:1px;}\n",
            ".hero{padding:var(--token-space-md);color:var(--token-brand);}",
        ));
        refresh_generated_style_tokens(&mut generated_css, generated);
        assert!(generated_css.contains("--token-brand:#2563eb;"));
        assert!(generated_css.contains(":where(:root){"));
        assert!(generated_css.contains("--token-space-md:24px;"));
        assert!(generated_css.contains("--token-card-radius:12px;"));
        assert!(generated_css.contains(
            "@media (prefers-color-scheme: dark){:root{--token-brand:#93c5fd;}}"
        ));
        assert!(generated_css.contains(".hero{padding:var(--token-space-md);color:var(--token-brand);}"));

        // Hand-authored :root overrides are preserved while undefined project tokens are injected.
        let mut authored = String::from(":root{--token-brand:#111111;}\n.hero{padding:var(--token-space-md);}");
        refresh_generated_style_tokens(&mut authored, generated);
        assert!(authored.contains(":root{--token-brand:#111111;}"));
        assert!(authored.contains("--token-space-md:24px;"));
        assert!(authored.contains("--token-card-radius:12px;"));

        let mut styles = crate::ProjectStyles::default();
        styles.colours.push(crate::ColourStyle {
            id: Uuid::new_v4(),
            name: "Brand Primary".into(),
            value: "#2563eb".into(),
        });
        styles.tokens.spacing.push(crate::TokenEntry {
            id: Uuid::new_v4(),
            name: "Space MD".into(),
            value: "24px".into(),
        });
        let prompt = crate::format_design_tokens_for_prompt(&styles).expect("tokens prompt");
        assert!(prompt.contains("--token-brand-primary: #2563eb"));
        assert!(prompt.contains("--token-space-md: 24px"));
    }

    #[test]
    fn replace_state_css_declarations_edits_and_clears_hover_and_custom_preserves_css() {
        let base = "[data-d=\"cta\"] { color: #111; }\n[data-d=\"cta\"]:hover { transform: scale(1.04); opacity: 0.9; }\n";
        assert_eq!(patch_hover_effect(base, "cta", "custom"), base);

        let edited = replace_state_css_declarations(
            base,
            "cta",
            "hover",
            "transform: translateY(-3px);\nbackground-color: #2563eb;",
        );
        let decls = read_state_css(&edited, "cta", "hover", None);
        assert_eq!(
            decls.get("transform").map(String::as_str),
            Some("translateY(-3px)")
        );
        assert_eq!(
            decls.get("background-color").map(String::as_str),
            Some("#2563eb")
        );
        assert!(!decls.contains_key("opacity"));

        let cleared = replace_state_css_declarations(&edited, "cta", "hover", "   ");
        assert!(read_state_css(&cleared, "cta", "hover", None).is_empty());
    }

    #[test]
    fn managed_hover_rule_inserts_before_existing_active_rule() {
        let id = Uuid::new_v4();
        let mut active_patch = BTreeMap::new();
        active_patch.insert("transform".into(), Some("scale(2) !important".into()));
        let with_active = patch_managed_css("", &format!("{id}:active"), None, &active_patch);

        let mut hover_patch = BTreeMap::new();
        hover_patch.insert("transform".into(), Some("translateY(-2px) !important".into()));
        let with_both = patch_managed_css(&with_active, &format!("{id}:hover"), None, &hover_patch);

        let hover_pos = with_both.find(&format!("[data-d=\"{id}\"]:hover")).expect("hover rule");
        let active_pos = with_both.find(&format!("[data-d=\"{id}\"]:active")).expect("active rule");
        assert!(hover_pos < active_pos, ":active must come after :hover so press wins");
    }
}
