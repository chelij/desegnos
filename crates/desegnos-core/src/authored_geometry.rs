use crate::{Element, Error, PageCode, Rect, Result, code_index::MODEL_SLOT};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hook {
    Missing,
    Model,
    Author,
}

pub(crate) fn hook(html: &str, id: Uuid) -> Result<Hook> {
    let doc = crate::page_code::cached_dom_for_html(html);
    let selection = doc.select(&format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]"));
    let nodes: Vec<_> = selection
        .nodes()
        .iter()
        .copied()
        .filter(|node| is_model_slot(node) || crate::layer_index::is_layer_node(node))
        .collect();
    match nodes.as_slice() {
        [] => Ok(Hook::Missing),
        [node] if is_model_slot(node) => Ok(Hook::Model),
        [_] => Ok(Hook::Author),
        _ => Err(Error("This layer has more than one HTML element. Give it one HTML hook in Code before editing it.".into())),
    }
}

pub(crate) struct HtmlHookIndex {
    hooks: std::collections::HashMap<Uuid, Result<Hook>>,
}

impl HtmlHookIndex {
    pub(crate) fn parse(html: &str) -> Self {
        let doc = crate::page_code::cached_dom_for_html(html);
        let mut hooks = std::collections::HashMap::new();
        for node in doc.select("[data-d], [data-desegnos-id]").nodes() {
            if !is_model_slot(node) && !crate::layer_index::is_layer_node(node) {
                continue;
            }
            let kind = if is_model_slot(node) {
                Hook::Model
            } else {
                Hook::Author
            };
            let d = node.attr("data-d").and_then(|v| Uuid::parse_str(&v).ok());
            let legacy = node
                .attr("data-desegnos-id")
                .and_then(|v| Uuid::parse_str(&v).ok());
            for id in [d, legacy.filter(|id| Some(*id) != d)].into_iter().flatten() {
                hooks
                    .entry(id)
                    .and_modify(|existing| {
                        *existing = Err(Error(
                            "This layer has more than one HTML element. Give it one HTML hook in Code before editing it."
                                .into(),
                        ));
                    })
                    .or_insert(Ok(kind));
            }
        }
        Self { hooks }
    }

    pub(crate) fn hook(&self, id: Uuid) -> Result<Hook> {
        match self.hooks.get(&id) {
            Some(Ok(hook)) => Ok(*hook),
            Some(Err(err)) => Err(err.clone()),
            None => Ok(Hook::Missing),
        }
    }
}

fn is_model_slot(node: &dom_query::Node<'_>) -> bool {
    node.node_name().as_deref() == Some("template") && node.attr(MODEL_SLOT).is_some()
}

type StrFingerprint = (u64, u64, usize);

fn str_fingerprint(text: &str) -> StrFingerprint {
    use std::hash::{Hash, Hasher};
    let mut h1 = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h1);
    let mut h2: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in text.as_bytes() {
        h2 ^= u64::from(byte);
        h2 = h2.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (h1.finish(), h2, text.len())
}

const TEXT_CACHE_CAPACITY: usize = 16;
const STATE_DECL_CACHE_CAPACITY: usize = 64;

type StateDeclCacheKey = (StrFingerprint, StrFingerprint, Uuid, u8);

thread_local! {
    static AUTHORED_TEXT_CACHE: std::cell::RefCell<Vec<(StrFingerprint, std::collections::HashSet<Uuid>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static STATE_DECL_CACHE: std::cell::RefCell<Vec<(StateDeclCacheKey, std::collections::BTreeMap<String, String>)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

struct DomSelectorIndex<'a> {
    by_id: std::collections::HashMap<String, Vec<dom_query::Node<'a>>>,
    by_class: std::collections::HashMap<String, Vec<dom_query::Node<'a>>>,
    by_tag: std::collections::HashMap<String, Vec<dom_query::Node<'a>>>,
}

enum SelectorMatches<'a, 'idx> {
    Empty,
    Slice(&'idx [dom_query::Node<'a>]),
    Selection(dom_query::Selection<'a>),
}

impl<'a, 'idx> SelectorMatches<'a, 'idx> {
    fn nodes(&self) -> &[dom_query::Node<'a>] {
        match self {
            Self::Empty => &[],
            Self::Slice(nodes) => nodes,
            Self::Selection(selection) => selection.nodes(),
        }
    }
}

fn is_simple_css_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && !bytes[0].is_ascii_digit()
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl<'a> DomSelectorIndex<'a> {
    fn build(doc: &'a dom_query::Document) -> Self {
        let mut by_id: std::collections::HashMap<String, Vec<dom_query::Node<'a>>> =
            std::collections::HashMap::new();
        let mut by_class: std::collections::HashMap<String, Vec<dom_query::Node<'a>>> =
            std::collections::HashMap::new();
        let mut by_tag: std::collections::HashMap<String, Vec<dom_query::Node<'a>>> =
            std::collections::HashMap::new();
        for node in doc.select("*").nodes() {
            if let Some(tag) = node.node_name() {
                by_tag
                    .entry(tag.to_ascii_lowercase())
                    .or_default()
                    .push(*node);
            }
            if let Some(id) = node.attr("id") {
                let id = id.as_ref();
                if !id.is_empty() {
                    by_id.entry(id.to_owned()).or_default().push(*node);
                }
            }
            if let Some(classes) = node.attr("class") {
                for class in classes.split_whitespace() {
                    by_class.entry(class.to_owned()).or_default().push(*node);
                }
            }
        }
        Self {
            by_id,
            by_class,
            by_tag,
        }
    }

    fn could_match_complex(&self, sel: &str) -> bool {
        if sel.contains('\\') {
            return true;
        }
        let lower = sel.to_ascii_lowercase();
        if lower.contains(":not(")
            || lower.contains(":is(")
            || lower.contains(":where(")
            || lower.contains(":has(")
        {
            return true;
        }
        let bytes = sel.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'[' => {
                    i += 1;
                    let mut quote: Option<u8> = None;
                    while i < bytes.len() {
                        let b = bytes[i];
                        if let Some(q) = quote {
                            if b == q {
                                quote = None;
                            }
                        } else if b == b'"' || b == b'\'' {
                            quote = Some(b);
                        } else if b == b']' {
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                }
                b'(' => {
                    let mut depth = 1usize;
                    i += 1;
                    while i < bytes.len() && depth > 0 {
                        match bytes[i] {
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                        i += 1;
                    }
                }
                b':' => {
                    i += 1;
                    if i < bytes.len() && bytes[i] == b':' {
                        i += 1;
                    }
                    while i < bytes.len()
                        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                }
                b'#' => {
                    i += 1;
                    let start = i;
                    while i < bytes.len()
                        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                    if i > start && !self.by_id.contains_key(&sel[start..i]) {
                        return false;
                    }
                }
                b'.' => {
                    i += 1;
                    let start = i;
                    while i < bytes.len()
                        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                    if i > start && !self.by_class.contains_key(&sel[start..i]) {
                        return false;
                    }
                }
                b if b.is_ascii_alphabetic() => {
                    let start = i;
                    while i < bytes.len()
                        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b'_')
                    {
                        i += 1;
                    }
                    if bytes.get(i) == Some(&b'|') {
                        i += 1;
                        continue;
                    }
                    if !self.by_tag.contains_key(&sel[start..i].to_ascii_lowercase()) {
                        return false;
                    }
                }
                _ => i += 1,
            }
        }
        true
    }

    fn select<'idx>(
        &'idx self,
        doc: &'a dom_query::Document,
        sel: &str,
    ) -> SelectorMatches<'a, 'idx> {
        let normalized;
        let sel = if sel.contains(":root") {
            normalized = crate::css_ast::substitute_scope_selector_tokens(sel, None, None, Some("html"));
            normalized.as_str()
        } else { sel };
        if let Some(id) = sel.strip_prefix('#')
            && is_simple_css_ident(id)
        {
            return self
                .by_id
                .get(id)
                .map_or(SelectorMatches::Empty, |nodes| SelectorMatches::Slice(nodes));
        }
        if let Some(class) = sel.strip_prefix('.')
            && is_simple_css_ident(class)
        {
            return self
                .by_class
                .get(class)
                .map_or(SelectorMatches::Empty, |nodes| SelectorMatches::Slice(nodes));
        }
        if is_simple_css_ident(sel) {
            return self
                .by_tag
                .get(&sel.to_ascii_lowercase())
                .map_or(SelectorMatches::Empty, |nodes| SelectorMatches::Slice(nodes));
        }
        if !self.could_match_complex(sel) {
            return SelectorMatches::Empty;
        }
        doc.try_select(sel)
            .map_or(SelectorMatches::Empty, SelectorMatches::Selection)
    }
}

pub(crate) fn any_author_hook(html: &str, ids: &std::collections::BTreeSet<Uuid>) -> bool {
    let doc = crate::page_code::cached_dom_for_html(html);
    doc.select("[data-d], [data-desegnos-id]")
        .nodes()
        .iter()
        .any(|node| {
            !is_model_slot(node)
                && crate::layer_index::is_layer_node(node)
                && ["data-d", "data-desegnos-id"].iter().any(|attr| {
                    node.attr(attr)
                        .and_then(|id| Uuid::parse_str(&id).ok())
                        .is_some_and(|id| ids.contains(&id))
                })
        })
}

pub fn authored_element_has_text(html: &str, id: Uuid) -> bool {
    let fp = str_fingerprint(html);
    AUTHORED_TEXT_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(pos) = cache.iter().position(|(key, _)| *key == fp) {
            if pos > 0 {
                let entry = cache.remove(pos);
                cache.insert(0, entry);
            }
            return cache[0].1.contains(&id);
        }
        let doc = crate::page_code::cached_dom_for_html(html);
        let mut ids_with_text = std::collections::HashSet::new();
        for node in doc.select("[data-d], [data-desegnos-id]").nodes() {
            if !is_model_slot(node)
                && crate::layer_index::is_layer_node(node)
                && !node.text().trim().is_empty()
            {
                for attr in ["data-d", "data-desegnos-id"] {
                    if let Some(found) = node.attr(attr).and_then(|v| Uuid::parse_str(&v).ok()) {
                        ids_with_text.insert(found);
                    }
                }
            }
        }
        let result = ids_with_text.contains(&id);
        cache.insert(0, (fp, ids_with_text));
        if cache.len() > TEXT_CACHE_CAPACITY {
            cache.truncate(TEXT_CACHE_CAPACITY);
        }
        result
    })
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
enum OffsetMode {
    #[default]
    Translate,
    RelativeOffset,
    PositionedOffset {
        base_left: String,
        base_top: String,
    },
    AnchoredOffset {
        x_prop: String,
        base_x: String,
        y_prop: String,
        base_y: String,
    },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
struct Placement {
    x: f64,
    y: f64,
    width: Option<f64>,
    height: Option<f64>,
    #[serde(default)]
    offset_mode: OffsetMode,
}

impl Placement {
    fn uses_left_top_offset(&self) -> bool {
        !matches!(self.offset_mode, OffsetMode::Translate)
    }
}

struct PlacementBlock {
    id: Uuid,
    placement: Placement,
    extras: Vec<(String, String)>,
    range: std::ops::Range<usize>,
    block_header_start: usize,
    block_end: usize,
    leading_newline: bool,
    marked: bool,
}

fn clean_zero(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value }
}

fn strip_important(value: &str) -> &str {
    let trimmed = value.trim();
    if let Some(prefix) = trimmed.rsplit_once('!').and_then(|(before, after)| {
        after.trim().eq_ignore_ascii_case("important").then_some(before)
    }) {
        prefix.trim_end()
    } else {
        trimmed
    }
}

fn parse_px(token: &str) -> Option<f64> {
    let token = token.trim();
    if token.len() >= 2 && token[token.len() - 2..].eq_ignore_ascii_case("px") {
        let value = token[..token.len() - 2].trim().parse::<f64>().ok()?;
        value.is_finite().then_some(clean_zero(value))
    } else {
        let value = token.parse::<f64>().ok()?;
        (value == 0.0).then_some(0.0)
    }
}

fn normalize_calc_base(raw: &str) -> String {
    let clean = strip_important(raw).trim();
    if clean.is_empty()
        || (parse_px(clean) == Some(0.0)
            && clean
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-')))
    {
        return "0px".to_owned();
    }
    if clean.len() > 6
        && clean[..5].eq_ignore_ascii_case("calc(")
        && clean.ends_with(')')
    {
        let mut depth = 0usize;
        let mut closes_at_end = true;
        for (idx, b) in clean.bytes().enumerate().skip(4) {
            match b {
                b'(' => depth += 1,
                b')' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 && idx + 1 < clean.len() {
                        closes_at_end = false;
                        break;
                    }
                }
                _ => {}
            }
        }
        if closes_at_end && depth == 0 {
            let inner = clean[5..clean.len() - 1].trim();
            if !inner.is_empty() {
                return inner.to_owned();
            }
        }
    }
    clean.to_owned()
}

fn format_calc_offset(base: &str, delta: f64) -> String {
    let delta = clean_zero(delta);
    if delta < 0.0 {
        format!("calc(({base}) - {}px)", clean_zero(-delta))
    } else {
        format!("calc(({base}) + {delta}px)")
    }
}

fn parse_calc_offset(value: &str) -> Option<(String, f64)> {
    let clean = strip_important(value).trim();
    if clean.len() < 8 || !clean[..5].eq_ignore_ascii_case("calc(") || !clean.ends_with(')') {
        return None;
    }
    let inner = clean[5..clean.len() - 1].trim();
    if !inner.starts_with('(') {
        return None;
    }
    let mut depth = 0usize;
    let mut close_idx = None;
    for (idx, b) in inner.bytes().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    close_idx = Some(idx);
                    break;
                }
            }
            _ => {}
        }
    }
    let close_idx = close_idx?;
    let base = inner[1..close_idx].trim();
    if base.is_empty() {
        return None;
    }
    let rest = inner[close_idx + 1..].trim();
    let (sign, num_str) = if let Some(s) = rest.strip_prefix('+') {
        (1.0, s.trim())
    } else if let Some(s) = rest.strip_prefix('-') {
        (-1.0, s.trim())
    } else {
        return None;
    };
    let px = parse_px(num_str)?;
    Some((base.to_owned(), clean_zero(sign * px)))
}

fn split_top_level_whitespace(value: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut depth = 0usize;
    let mut start = None;
    for (idx, ch) in value.char_indices() {
        match ch {
            '(' => {
                if start.is_none() {
                    start = Some(idx);
                }
                depth += 1;
            }
            ')' => {
                depth = depth.saturating_sub(1);
            }
            c if c.is_ascii_whitespace() && depth == 0 => {
                if let Some(s) = start.take() {
                    tokens.push(&value[s..idx]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(idx);
                }
            }
        }
    }
    if let Some(s) = start {
        tokens.push(&value[s..]);
    }
    tokens
}

fn expand_inset_shorthand(raw: &str) -> Option<(String, String, String, String)> {
    let clean = strip_important(raw).trim();
    let parts = split_top_level_whitespace(clean);
    match parts.as_slice() {
        [a] => Some(((*a).to_owned(), (*a).to_owned(), (*a).to_owned(), (*a).to_owned())),
        [v, h] => Some(((*v).to_owned(), (*h).to_owned(), (*v).to_owned(), (*h).to_owned())),
        [t, h, b] => Some(((*t).to_owned(), (*h).to_owned(), (*b).to_owned(), (*h).to_owned())),
        [t, r, b, l] => Some(((*t).to_owned(), (*r).to_owned(), (*b).to_owned(), (*l).to_owned())),
        _ => None,
    }
}

fn parse_translate(value: &str) -> Option<(f64, f64)> {
    let clean = strip_important(value);
    if clean.eq_ignore_ascii_case("none") {
        return Some((0.0, 0.0));
    }
    let parts: Vec<&str> = clean.split_whitespace().collect();
    match parts.as_slice() {
        [x] => Some((parse_px(x)?, 0.0)),
        [x, y] => Some((parse_px(x)?, parse_px(y)?)),
        [x, y, z] if parse_px(z) == Some(0.0) => Some((parse_px(x)?, parse_px(y)?)),
        _ => None,
    }
}

fn parse_id_attr_selector(arm: &str) -> Option<(Uuid, bool)> {
    let inner = arm.trim().strip_prefix('[')?.strip_suffix(']')?.trim();
    let (name, value) = inner.split_once('=')?;
    let name = name.trim();
    if name != "data-d" && name != "data-desegnos-id" {
        return None;
    }
    let value = value.trim();
    let unquoted = value
        .strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(value);
    let id = Uuid::parse_str(unquoted).ok()?;
    Some((id, name == "data-d"))
}

fn placement_selector(header: &str) -> Option<(Uuid, bool)> {
    let mut target = None;
    let mut has_short = false;
    let mut has_long = false;
    for arm in header.split(',') {
        let (id, is_short) = parse_id_attr_selector(arm)?;
        if let Some(prev) = target
            && prev != id
        {
            return None;
        }
        target = Some(id);
        if is_short {
            has_short = true;
        } else {
            has_long = true;
        }
    }
    target.map(|id| (id, has_short && has_long))
}

fn preceding_position_marker(before: &str) -> Option<(usize, Uuid)> {
    let trimmed = before.trim_end();
    let without_end = trimmed.strip_suffix("*/")?;
    let start = without_end.rfind("/*")?;
    let inner = without_end[start + 2..].trim();
    let rest = inner.strip_prefix("desegnos-position:")?;
    let id = Uuid::parse_str(rest.split_whitespace().next()?).ok()?;
    Some((start, id))
}

fn scan_placement_blocks(css: &str) -> Vec<PlacementBlock> {
    let mut blocks = Vec::new();
    for block in crate::page_code::scan_blocks(css) {
        let header = &css[block.header_start..block.header_end];
        if header.trim_start().starts_with('@') {
            continue;
        }
        let Some((sel_id, is_dual)) = placement_selector(header) else {
            continue;
        };
        let before = &css[..block.header_start];
        let marker = preceding_position_marker(before)
            .filter(|(_, marker_id)| *marker_id == sel_id);
        let is_inspector = before.trim_end().ends_with(crate::page_code::INSPECTOR_MARKER);
        if marker.is_none() && is_inspector {
            continue;
        }
        let body = &css[block.body_start..block.body_end];
        let (placement, extras, has_parsed_translate) = Placement::from_declarations(body);
        if marker.is_none()
            && !has_parsed_translate
            && !(is_dual && (placement.width.is_some() || placement.height.is_some()))
        {
            continue;
        }
        let raw_start = marker.map_or(block.header_start, |(start, _)| start);
        let leading_len = if raw_start >= 2 && &css[raw_start - 2..raw_start] == "\r\n" {
            2
        } else if raw_start >= 1 && css.as_bytes()[raw_start - 1] == b'\n' {
            1
        } else {
            0
        };
        let mut end = block.block_end;
        let after = &css[end..];
        let ws = after.len() - after.trim_start().len();
        if after[ws..].starts_with(Placement::MARKER_END) {
            end += ws + Placement::MARKER_END.len();
        }
        blocks.push(PlacementBlock {
            id: sel_id,
            placement,
            extras,
            range: (raw_start - leading_len)..end,
            block_header_start: block.header_start,
            block_end: block.block_end,
            leading_newline: leading_len > 0,
            marked: marker.is_some(),
        });
    }
    blocks
}

pub(crate) fn capture_stack_placement(css: &str, id: Uuid) -> Result<Option<String>> {
    let blocks: Vec<_> = scan_placement_blocks(css).into_iter()
        .filter(|block| block.marked && block.id == id).collect();
    if blocks.len() > 1 || blocks.first().is_some_and(|block|
        !matches!(block.placement.offset_mode, OffsetMode::Translate)) {
        return Err(Error("This layer has a complex existing editor placement; clear it in Code before ignoring Stack.".into()));
    }
    Ok(blocks.first().map(|block| css[block.range.clone()].to_owned()))
}

pub(crate) fn restore_stack_placement(css: &str, id: Uuid, original: Option<&str>) -> String {
    let mut next = css.to_owned();
    let blocks: Vec<_> = scan_placement_blocks(css).into_iter()
        .filter(|block| block.marked && block.id == id).collect();
    let first = blocks.first().map(|block| block.range.start);
    for block in blocks.into_iter().rev() { next.replace_range(block.range, ""); }
    if let Some(original) = original {
        let at = first.unwrap_or(next.len()).min(next.len());
        next.insert_str(at, original);
    }
    next
}

pub(crate) fn marked_document_placement_rules(css: &str) -> std::collections::BTreeMap<usize, (Uuid, &str)> {
    scan_placement_blocks(css).into_iter().filter(|block| block.marked)
        .map(|block| (block.block_header_start, (block.id, &css[block.range])))
        .collect()
}

fn placements_by_id(css: &str) -> std::collections::BTreeMap<Uuid, Placement> {
    let mut map = std::collections::BTreeMap::new();
    for block in scan_placement_blocks(css) {
        map.insert(block.id, block.placement);
    }
    map
}

impl Placement {
    const MARKER_END: &str = "/* end desegnos-position */";

    fn from_declarations(body: &str) -> (Self, Vec<(String, String)>, bool) {
        let mut placement = Self::default();
        let mut extras = Vec::new();
        let mut has_parsed_offset = false;
        let decls = crate::page_code::parse_declarations(body);
        let has_managed_relative = decls.iter().any(|(prop, val)| {
            prop.eq_ignore_ascii_case("position")
                && val.to_ascii_lowercase().contains("!important")
                && strip_important(val).eq_ignore_ascii_case("relative")
        });
        let mut calc_left: Option<(String, f64)> = None;
        let mut calc_right: Option<(String, f64)> = None;
        let mut calc_top: Option<(String, f64)> = None;
        let mut calc_bottom: Option<(String, f64)> = None;
        for (prop, val) in &decls {
            if !has_managed_relative && val.to_ascii_lowercase().contains("!important") {
                if prop.eq_ignore_ascii_case("left")
                    && let Some(parsed) = parse_calc_offset(val)
                {
                    calc_left = Some(parsed);
                } else if prop.eq_ignore_ascii_case("right")
                    && let Some(parsed) = parse_calc_offset(val)
                {
                    calc_right = Some(parsed);
                } else if prop.eq_ignore_ascii_case("top")
                    && let Some(parsed) = parse_calc_offset(val)
                {
                    calc_top = Some(parsed);
                } else if prop.eq_ignore_ascii_case("bottom")
                    && let Some(parsed) = parse_calc_offset(val)
                {
                    calc_bottom = Some(parsed);
                }
            }
        }
        let has_managed_positioned = (calc_left.is_some() || calc_right.is_some())
            && (calc_top.is_some() || calc_bottom.is_some());
        if let (Some((base_left, x)), Some((base_top, y))) = (calc_left.clone(), calc_top.clone()) {
            placement.x = x;
            placement.y = y;
            placement.offset_mode = OffsetMode::PositionedOffset { base_left, base_top };
            has_parsed_offset = true;
        } else if has_managed_positioned {
            let (x_prop, base_x, x) = if let Some((b, dx)) = calc_left {
                ("left".to_owned(), b, dx)
            } else {
                let (b, dx) = calc_right.unwrap();
                ("right".to_owned(), b, -dx)
            };
            let (y_prop, base_y, y) = if let Some((b, dy)) = calc_top {
                ("top".to_owned(), b, dy)
            } else {
                let (b, dy) = calc_bottom.unwrap();
                ("bottom".to_owned(), b, -dy)
            };
            placement.x = x;
            placement.y = y;
            placement.offset_mode = OffsetMode::AnchoredOffset {
                x_prop,
                base_x,
                y_prop,
                base_y,
            };
            has_parsed_offset = true;
        }
        for (prop, val) in decls {
            if prop.eq_ignore_ascii_case("translate") {
                if let Some((x, y)) = parse_translate(&val) {
                    placement.x = x;
                    placement.y = y;
                    placement.offset_mode = OffsetMode::Translate;
                    has_parsed_offset = true;
                } else {
                    extras.push((prop, val));
                }
            } else if has_managed_positioned
                && (prop.eq_ignore_ascii_case("left")
                    || prop.eq_ignore_ascii_case("right")
                    || prop.eq_ignore_ascii_case("top")
                    || prop.eq_ignore_ascii_case("bottom"))
                && val.to_ascii_lowercase().contains("!important")
                && parse_calc_offset(&val).is_some()
            {
                continue;
            } else if has_managed_relative
                && prop.eq_ignore_ascii_case("position")
                && val.to_ascii_lowercase().contains("!important")
                && strip_important(&val).eq_ignore_ascii_case("relative")
            {
                placement.offset_mode = OffsetMode::RelativeOffset;
            } else if has_managed_relative
                && prop.eq_ignore_ascii_case("left")
                && val.to_ascii_lowercase().contains("!important")
                && let Some(x) = parse_px(strip_important(&val))
            {
                placement.x = x;
                placement.offset_mode = OffsetMode::RelativeOffset;
                has_parsed_offset = true;
            } else if has_managed_relative
                && prop.eq_ignore_ascii_case("top")
                && val.to_ascii_lowercase().contains("!important")
                && let Some(y) = parse_px(strip_important(&val))
            {
                placement.y = y;
                placement.offset_mode = OffsetMode::RelativeOffset;
                has_parsed_offset = true;
            } else if prop.eq_ignore_ascii_case("width") {
                if let Some(w) = parse_px(strip_important(&val)).filter(|w| *w > 0.0) {
                    placement.width = Some(w);
                } else {
                    extras.push((prop, val));
                }
            } else if prop.eq_ignore_ascii_case("height") {
                if let Some(h) = parse_px(strip_important(&val)).filter(|h| *h > 0.0) {
                    placement.height = Some(h);
                } else {
                    extras.push((prop, val));
                }
            } else if prop.eq_ignore_ascii_case("box-sizing")
                && strip_important(&val).eq_ignore_ascii_case("border-box")
            {
                continue;
            } else if (prop.eq_ignore_ascii_case("min-width")
                || prop.eq_ignore_ascii_case("min-height"))
                && val.to_ascii_lowercase().contains("!important")
                && parse_px(strip_important(&val)) == Some(0.0)
            {
                continue;
            } else if (prop.eq_ignore_ascii_case("max-width")
                || prop.eq_ignore_ascii_case("max-height"))
                && val.to_ascii_lowercase().contains("!important")
                && strip_important(&val).eq_ignore_ascii_case("none")
            {
                continue;
            } else {
                extras.push((prop, val));
            }
        }
        (placement, extras, has_parsed_offset)
    }

    #[cfg(feature = "legacy-layout-fixtures")]
    fn rule(&self, id: Uuid) -> String {
        self.rule_with_extras(id, &[], true, true)
    }

    fn rule_with_extras(
        &self,
        id: Uuid,
        extras: &[(String, String)],
        leading_newline: bool,
        marked: bool,
    ) -> String {
        use std::fmt::Write;
        let x = clean_zero(self.x);
        let y = clean_zero(self.y);
        let width = self.width;
        let height = self.height;
        let has_position = x != 0. || y != 0. || width.is_some() || height.is_some();
        let kept_extras: Vec<_> = extras
            .iter()
            .filter(|(prop, _)| {
                !(prop.eq_ignore_ascii_case("translate") && (x != 0. || y != 0.))
                    && !(self.uses_left_top_offset()
                        && (x != 0. || y != 0.)
                        && (prop.eq_ignore_ascii_case("left")
                            || prop.eq_ignore_ascii_case("top")
                            || (matches!(self.offset_mode, OffsetMode::RelativeOffset)
                                && prop.eq_ignore_ascii_case("position"))))
                    && !(width.is_some()
                        && (prop.eq_ignore_ascii_case("width")
                            || prop.eq_ignore_ascii_case("min-width")
                            || prop.eq_ignore_ascii_case("max-width")))
                    && !(height.is_some()
                        && (prop.eq_ignore_ascii_case("height")
                            || prop.eq_ignore_ascii_case("min-height")
                            || prop.eq_ignore_ascii_case("max-height")))
            })
            .collect();
        if !has_position && kept_extras.is_empty() {
            return String::new();
        }
        let mut rule = String::new();
        if leading_newline {
            rule.push('\n');
        }
        if !marked && !kept_extras.is_empty() {
            writeln!(rule, "[data-d=\"{id}\"],\n[data-desegnos-id=\"{id}\"] {{").unwrap();
            for (prop, val) in kept_extras {
                writeln!(rule, "  {prop}: {val};").unwrap();
            }
            if x != 0. || y != 0. {
                match &self.offset_mode {
                    OffsetMode::Translate => {
                        writeln!(rule, "  translate: {x}px {y}px !important;").unwrap();
                    }
                    OffsetMode::RelativeOffset => {
                        writeln!(rule, "  position: relative !important;").unwrap();
                        writeln!(rule, "  left: {x}px !important;").unwrap();
                        writeln!(rule, "  top: {y}px !important;").unwrap();
                    }
                    OffsetMode::PositionedOffset {
                        base_left,
                        base_top,
                    } => {
                        let left_expr = format_calc_offset(base_left, x);
                        let top_expr = format_calc_offset(base_top, y);
                        writeln!(rule, "  left: {left_expr} !important;").unwrap();
                        writeln!(rule, "  top: {top_expr} !important;").unwrap();
                    }
                    OffsetMode::AnchoredOffset {
                        x_prop,
                        base_x,
                        y_prop,
                        base_y,
                    } => {
                        let dx = if x_prop == "right" { -x } else { x };
                        let dy = if y_prop == "bottom" { -y } else { y };
                        let x_expr = format_calc_offset(base_x, dx);
                        let y_expr = format_calc_offset(base_y, dy);
                        writeln!(rule, "  {x_prop}: {x_expr} !important;").unwrap();
                        writeln!(rule, "  {y_prop}: {y_expr} !important;").unwrap();
                    }
                }
            }
            if width.is_some() || height.is_some() {
                writeln!(rule, "  box-sizing: border-box !important;").unwrap();
            }
            if let Some(w) = width {
                writeln!(rule, "  width: {w}px !important;").unwrap();
                writeln!(rule, "  min-width: 0 !important;").unwrap();
                writeln!(rule, "  max-width: none !important;").unwrap();
            }
            if let Some(h) = height {
                writeln!(rule, "  height: {h}px !important;").unwrap();
                writeln!(rule, "  min-height: 0 !important;").unwrap();
                writeln!(rule, "  max-height: none !important;").unwrap();
            }
            rule.push('}');
            return rule;
        }
        write!(
            rule,
            "/* desegnos-position:{id} */\n[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]{{"
        )
        .unwrap();
        if x != 0. || y != 0. {
            match &self.offset_mode {
                OffsetMode::Translate => {
                    write!(rule, "translate:{x}px {y}px!important;").unwrap();
                }
                OffsetMode::RelativeOffset => {
                    write!(
                        rule,
                        "position:relative!important;left:{x}px!important;top:{y}px!important;"
                    )
                    .unwrap();
                }
                OffsetMode::PositionedOffset {
                    base_left,
                    base_top,
                } => {
                    let left_expr = format_calc_offset(base_left, x);
                    let top_expr = format_calc_offset(base_top, y);
                    write!(rule, "left:{left_expr}!important;top:{top_expr}!important;").unwrap();
                }
                OffsetMode::AnchoredOffset {
                    x_prop,
                    base_x,
                    y_prop,
                    base_y,
                } => {
                    let dx = if x_prop == "right" { -x } else { x };
                    let dy = if y_prop == "bottom" { -y } else { y };
                    let x_expr = format_calc_offset(base_x, dx);
                    let y_expr = format_calc_offset(base_y, dy);
                    write!(rule, "{x_prop}:{x_expr}!important;{y_prop}:{y_expr}!important;").unwrap();
                }
            }
        }
        if width.is_some() || height.is_some() {
            rule.push_str("box-sizing:border-box!important;");
        }
        if let Some(w) = width {
            write!(rule, "width:{w}px!important;min-width:0!important;max-width:none!important;").unwrap();
        }
        if let Some(h) = height {
            write!(rule, "height:{h}px!important;min-height:0!important;max-height:none!important;").unwrap();
        }
        for (prop, val) in kept_extras {
            write!(rule, "{prop}:{val};").unwrap();
        }
        write!(rule, "}}\n{}", Self::MARKER_END).unwrap();
        rule
    }

    fn read(css: &str, id: Uuid) -> (Self, Option<std::ops::Range<usize>>) {
        match scan_placement_blocks(css).into_iter().rfind(|b| b.id == id) {
            Some(block) => (block.placement, Some(block.range)),
            None => (Self::default(), None),
        }
    }

    fn moved(&mut self, before: Rect, after: Rect) {
        self.x = clean_zero(self.x + (after.x - before.x));
        self.y = clean_zero(self.y + (after.y - before.y));
        if before.width != after.width {
            self.width = Some(after.width);
        }
        if before.height != after.height {
            self.height = Some(after.height);
        }
    }
}

pub(crate) fn removed_placement_extent(
    css: &str, header: usize, end: usize, ids: &std::collections::BTreeSet<Uuid>,
) -> Option<(usize, usize)> {
    scan_placement_blocks(css)
        .into_iter()
        .find(|block| {
            block.block_header_start == header
                && block.block_end == end
                && ids.contains(&block.id)
        })
        .map(|block| (block.range.start, block.range.end))
}

fn strip_css_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push(' ');
        } else {
            let ch = text[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn declares_translate_property(body: &str) -> bool {
    let clean = strip_css_comments(body);
    clean
        .to_ascii_lowercase()
        .match_indices("translate")
        .any(|(start, word)| {
            let preceding = clean[..start].bytes().next_back();
            !preceding.is_some_and(is_id_character)
                && clean[start + word.len()..].trim_start().starts_with(':')
        })
}

fn keyframes_using_translate(css: &str) -> std::collections::BTreeSet<String> {
    let mut names = std::collections::BTreeSet::new();
    for block in crate::page_code::scan_blocks(css) {
        let header = css[block.header_start..block.header_end].trim();
        let rest = header
            .strip_prefix("@keyframes")
            .or_else(|| header.strip_prefix("@-webkit-keyframes"));
        if let Some(rest) = rest {
            let name = rest.trim().trim_matches(|c| c == '"' || c == '\'').trim();
            if !name.is_empty()
                && declares_translate_property(&css[block.body_start..block.body_end])
            {
                names.insert(name.to_owned());
            }
        }
    }
    names
}

fn animation_references_keyframes(
    decls: &std::collections::BTreeMap<String, String>,
    keyframes: &std::collections::BTreeSet<String>,
) -> bool {
    if keyframes.is_empty() {
        return false;
    }
    for key in ["animation-name", "animation"] {
        if let Some(value) = decls.get(key) {
            for token in value.split(|c: char| c.is_ascii_whitespace() || c == ',') {
                let clean = token.trim().trim_matches(|c| c == '"' || c == '\'');
                if !clean.is_empty() && keyframes.contains(clean) {
                    return true;
                }
            }
        }
    }
    false
}

fn strip_replaced_and_placement_css(
    css: &str,
    replaced_range: Option<&std::ops::Range<usize>>,
) -> String {
    let mut base_css = css.to_owned();
    if let Some(range) = replaced_range
        && range.start <= range.end
        && range.end <= base_css.len()
    {
        base_css.replace_range(range.clone(), "");
    }
    stylesheet_without_placement_rules(&base_css)
}

fn element_uses_authored_translate(
    html: &str,
    clean_css: &str,
    id: Uuid,
    layout_width: f64,
) -> (bool, Option<std::collections::BTreeMap<String, String>>) {
    let declarations = declarations_by_id_cached_for_width(html, clean_css, layout_width);
    let Some(decls) = declarations.get(&id) else {
        return (false, None);
    };
    if decls
        .get("translate")
        .is_some_and(|v| !v.trim().is_empty() && !v.trim().eq_ignore_ascii_case("none"))
    {
        return (true, Some(decls.clone()));
    }
    let keyframes = keyframes_using_translate(clean_css);
    let animated = animation_references_keyframes(decls, &keyframes);
    (animated, Some(decls.clone()))
}

pub(crate) fn authored_transform_declaration(
    html: &str,
    css: &str,
    id: Uuid,
    layout_width: f64,
) -> Option<String> {
    let declarations = declarations_by_id_cached_for_width(html, css, layout_width);
    let raw = declarations.get(&id)?.get("transform")?;
    let clean = strip_important(raw).trim();
    if clean.is_empty() || clean.eq_ignore_ascii_case("none") {
        None
    } else {
        Some(clean.to_owned())
    }
}

fn element_pseudo_decls_use_prop(
    html: &str,
    clean_css: &str,
    id: Uuid,
    prop: &str,
) -> bool {
    for state in ["hover", "focus", "active", "focus-visible"] {
        let decls = read_state_declarations(html, clean_css, id, state);
        if decls.get(prop).is_some_and(|v| {
            let clean = strip_important(v).trim();
            !clean.is_empty()
                && !clean.eq_ignore_ascii_case("none")
                && !clean.eq_ignore_ascii_case("auto")
        }) {
            return true;
        }
    }
    false
}

fn element_uses_pseudo_translate(html: &str, clean_css: &str, id: Uuid) -> bool {
    element_pseudo_decls_use_prop(html, clean_css, id, "translate")
}

fn resolve_pseudo_translate_offset_mode(
    html: &str,
    clean_css: &str,
    id: Uuid,
    resting_decls: Option<&std::collections::BTreeMap<String, String>>,
) -> Result<OffsetMode> {
    let cannot_compose = || {
        Error(
            "This layer uses CSS translate on hover or focus with positioning that cannot be moved safely on canvas. Move it in Code to keep its authored interaction."
                .into(),
        )
    };
    if element_pseudo_decls_use_prop(html, clean_css, id, "left")
        || element_pseudo_decls_use_prop(html, clean_css, id, "top")
    {
        return Err(cannot_compose());
    }
    let Some(decls) = resting_decls else {
        return Ok(OffsetMode::RelativeOffset);
    };
    let resting_pos = decls
        .get("position")
        .map(|s| strip_important(s).trim().to_ascii_lowercase());
    let inset = decls.get("inset").and_then(|v| expand_inset_shorthand(v));
    let non_auto = |raw: Option<&str>| -> Option<String> {
        let clean = strip_important(raw?).trim();
        (!clean.is_empty() && !clean.eq_ignore_ascii_case("auto")).then(|| clean.to_owned())
    };
    let left = non_auto(
        decls
            .get("left")
            .map(String::as_str)
            .or_else(|| inset.as_ref().map(|(_, _, _, l)| l.as_str())),
    );
    let top = non_auto(
        decls
            .get("top")
            .map(String::as_str)
            .or_else(|| inset.as_ref().map(|(t, _, _, _)| t.as_str())),
    );
    let right = non_auto(
        decls
            .get("right")
            .map(String::as_str)
            .or_else(|| inset.as_ref().map(|(_, r, _, _)| r.as_str())),
    );
    let bottom = non_auto(
        decls
            .get("bottom")
            .map(String::as_str)
            .or_else(|| inset.as_ref().map(|(_, _, b, _)| b.as_str())),
    );

    match resting_pos.as_deref() {
        None | Some("static") => Ok(OffsetMode::RelativeOffset),
        Some("relative") => {
            if left.is_none() && top.is_none() && right.is_none() && bottom.is_none() {
                Ok(OffsetMode::RelativeOffset)
            } else if right.is_none() && bottom.is_none() {
                Ok(OffsetMode::PositionedOffset {
                    base_left: normalize_calc_base(left.as_deref().unwrap_or("0px")),
                    base_top: normalize_calc_base(top.as_deref().unwrap_or("0px")),
                })
            } else {
                Err(cannot_compose())
            }
        }
        Some("absolute" | "fixed") => match (left, right, top, bottom) {
            (Some(l), None, Some(t), None) => Ok(OffsetMode::PositionedOffset {
                base_left: normalize_calc_base(&l),
                base_top: normalize_calc_base(&t),
            }),
            (Some(l), None, None, Some(b)) => Ok(OffsetMode::AnchoredOffset {
                x_prop: "left".into(),
                base_x: normalize_calc_base(&l),
                y_prop: "bottom".into(),
                base_y: normalize_calc_base(&b),
            }),
            (None, Some(r), Some(t), None) => Ok(OffsetMode::AnchoredOffset {
                x_prop: "right".into(),
                base_x: normalize_calc_base(&r),
                y_prop: "top".into(),
                base_y: normalize_calc_base(&t),
            }),
            (None, Some(r), None, Some(b)) => Ok(OffsetMode::AnchoredOffset {
                x_prop: "right".into(),
                base_x: normalize_calc_base(&r),
                y_prop: "bottom".into(),
                base_y: normalize_calc_base(&b),
            }),
            _ => Err(cannot_compose()),
        },
        _ => Err(cannot_compose()),
    }
}

fn stylesheet_without_placement_rules(css: &str) -> String {
    let blocks = scan_placement_blocks(css);
    if blocks.is_empty() {
        return css.to_owned();
    }
    let mut clean = String::with_capacity(css.len());
    let mut cursor = 0;
    for block in blocks {
        if block.range.start >= cursor {
            clean.push_str(&css[cursor..block.range.start]);
            cursor = block.range.end;
        }
    }
    clean.push_str(&css[cursor..]);
    clean
}

fn find_visual_id_rule(css: &str, id: Uuid) -> Option<PlacementBlock> {
    let mut found = None;
    for block in crate::page_code::scan_blocks(css) {
        let header = &css[block.header_start..block.header_end];
        if header.trim_start().starts_with('@') {
            continue;
        }
        let Some((sel_id, _)) = placement_selector(header) else {
            continue;
        };
        if sel_id != id {
            continue;
        }
        let before = &css[..block.header_start];
        if before.trim_end().ends_with(crate::page_code::INSPECTOR_MARKER) {
            continue;
        }
        let body = &css[block.body_start..block.body_end];
        let (placement, extras, _) = Placement::from_declarations(body);
        if extras.is_empty() {
            continue;
        }
        let leading_len = if block.header_start >= 2 && &css[block.header_start - 2..block.header_start] == "\r\n" {
            2
        } else if block.header_start >= 1 && css.as_bytes()[block.header_start - 1] == b'\n' {
            1
        } else {
            0
        };
        found = Some(PlacementBlock {
            id: sel_id,
            placement,
            extras,
            range: (block.header_start - leading_len)..block.block_end,
            block_header_start: block.header_start,
            block_end: block.block_end,
            leading_newline: leading_len > 0,
            marked: false,
        });
    }
    found
}

#[cfg(test)]
pub(crate) fn place(code: &mut PageCode, id: Uuid, before: Rect, after: Rect) -> Result<()> {
    place_for_width(code, id, before, after, DEFAULT_VIEWPORT_WIDTH_PX)
}

pub(crate) fn place_for_width(
    code: &mut PageCode,
    id: Uuid,
    before: Rect,
    after: Rect,
    layout_width: f64,
) -> Result<()> {
    place_in_document(code, id, before, after, layout_width, false)
}

pub(crate) fn place_in_document(
    code: &mut PageCode,
    id: Uuid,
    before: Rect,
    after: Rect,
    layout_width: f64,
    preserve_source: bool,
) -> Result<()> {
    let after=crate::document_ratio::constrain_ratio_resize(&code.css,id,before,after);
    if before == after || hook(&code.html, id)? != Hook::Author {
        return Ok(());
    }
    if preserve_source && crate::document_stack::place_ignored_stack(code,id,before,after,layout_width)? {
        return Ok(());
    }
    let matching_blocks: Vec<_> = scan_placement_blocks(&code.css)
        .into_iter()
        .filter(|block| block.id == id && (!preserve_source || block.marked))
        .collect();
    let stale_duplicate_ranges: Vec<std::ops::Range<usize>> = matching_blocks
        .iter()
        .take(matching_blocks.len().saturating_sub(1))
        .map(|block| block.range.clone())
        .collect();
    let existing = matching_blocks
        .into_iter()
        .last()
        .or_else(|| {
            if preserve_source { None } else { find_visual_id_rule(&code.css, id) }
        });
    let (mut placement, extras, old, leading_newline, marked) = match existing {
        Some(block) => (
            block.placement,
            block.extras,
            Some(block.range),
            block.leading_newline,
            block.marked,
        ),
        None => (Placement::default(), Vec::new(), None, true, true),
    };
    placement.moved(before, after);
    if !placement.x.is_finite() || !placement.y.is_finite() {
        return Err(Error("The canvas position must be finite.".into()));
    }
    if before.x != after.x || before.y != after.y {
        let clean_css = if preserve_source {
            let mut css = code.css.clone();
            if let Some(range) = &old {
                css.replace_range(range.clone(), "");
            }
            for stale in stale_duplicate_ranges.iter().rev() {
                css.replace_range(stale.clone(), "");
            }
            css
        } else {
            let mut base_css = code.css.clone();
            let mut adjusted_old = old.clone();
            for stale in stale_duplicate_ranges.iter().rev() {
                let len = stale.len();
                base_css.replace_range(stale.clone(), "");
                if let Some(ref mut r) = adjusted_old
                    && stale.end <= r.start
                {
                    r.start -= len;
                    r.end -= len;
                }
            }
            strip_replaced_and_placement_css(&base_css, adjusted_old.as_ref())
        };
        let (has_resting_translate, mut resting_decls) =
            element_uses_authored_translate(&code.html, &clean_css, id, layout_width);
        if has_resting_translate {
            return Err(Error("This layer uses CSS translate. Move it in Code to keep its authored positioning or animation.".into()));
        }
        if matches!(placement.offset_mode, OffsetMode::Translate)
            && element_uses_pseudo_translate(&code.html, &clean_css, id)
        {
            if preserve_source && let Some(resting) = resting_decls.as_mut() {
                let raw = cascade_declarations_for_width(&code.html, &clean_css, layout_width, false);
                if let Some(raw) = raw.get(&id) {
                    for property in ["left", "top"] {
                        if let Some(value) = resting.get_mut(property)
                            && !strip_important(value).eq_ignore_ascii_case("auto")
                            && let Some(authored) = raw.get(property)
                        {
                            *value = authored.clone();
                        }
                    }
                }
            }
            placement.offset_mode = resolve_pseudo_translate_offset_mode(
                &code.html,
                &clean_css,
                id,
                resting_decls.as_ref(),
            )?;
        }
    }
    let rendered = placement.rule_with_extras(id, &extras, leading_newline, marked);
    if let Some(old) = old {
        code.css.replace_range(old, &rendered);
    } else {
        code.css.push_str(&rendered);
    }
    for stale in stale_duplicate_ranges.into_iter().rev() {
        code.css.replace_range(stale, "");
    }
    if !preserve_source && !code.html.trim().is_empty() {
        let (folded, count) =
            crate::web_codegen::consolidate_generated_blocks(&code.html, &code.css);
        if count > 0 {
            code.css = folded;
        }
    }
    Ok(())
}

pub(crate) fn verify_document_placements(
    code: &crate::SharedPageCode, changes: &[crate::DocumentPlacement], width: f64,
) -> Result<()> {
    let changes: Vec<_> = changes.iter().filter(|change| change.before != change.after).collect();
    if changes.is_empty() { return Ok(()); }
    let blocks: std::collections::BTreeMap<_, _> = scan_placement_blocks(&code.css)
        .into_iter().filter(|block| block.marked)
        .map(|block| (block.id, block.placement)).collect();
    if blocks.is_empty() { return Ok(()); }
    let winners = cascade_declarations_from_ast(&code.html, &code.combined_css_ast(), width, false, true, None, None, None);
    let normalized = |name:&str,value:&str| {
        crate::css_ast::parse_inline_style_declarations(&format!("{name}:{value}"))
            .into_iter().find(|decl|decl.property==name).map(|decl|decl.value)
    };
    let normalized_px = |name:&str,value:f64| normalized(name,&format!("{value}px"))
        .and_then(|value|parse_px(&value));
    let near_pixels = |actual: f64, expected: f64| (actual - expected).abs() < 0.001;
    for change in changes {
        if crate::document_stack::stack_modifier_parent(&code.css,change.id).is_some() {continue;}

        let Some(placement) = blocks.get(&change.id) else {
            continue;
        };
        let winning = |name| winners.get(&change.id).and_then(|decls| decls.get(name))
            .map(|css| strip_important(css));
        let blocked = |property| Error(format!(
            "An authored {property} rule prevents this canvas edit. Change it in Code first. No artwork was changed."
        ));
        let keyword = |name, value: &str| -> Result<()> {
            if winning(name) == Some(value) { Ok(()) } else { Err(blocked(name)) }
        };
        let pixels = |name, value| -> Result<()> {
            if winning(name).and_then(parse_px).zip(normalized_px(name,value))
                .is_some_and(|(actual,expected)| near_pixels(actual,expected)) {
                Ok(())
            } else {
                Err(blocked(name))
            }
        };
        if (change.before.x != change.after.x || change.before.y != change.after.y)
            && (placement.x != 0. || placement.y != 0.)
        {
            match &placement.offset_mode {
                OffsetMode::Translate => {
                    let expected=normalized("translate",&format!("{}px {}px",placement.x,placement.y))
                        .and_then(|value|parse_translate(&value));
                    if !winning("translate").and_then(parse_translate).zip(expected)
                        .is_some_and(|((x,y),(expected_x,expected_y))|
                            near_pixels(x,expected_x)&&near_pixels(y,expected_y)) {
                        return Err(blocked("translate"));
                    }
                }
                OffsetMode::RelativeOffset => {
                    keyword("position", "relative")?;
                    pixels("left", placement.x)?;
                    pixels("top", placement.y)?;
                }
                OffsetMode::PositionedOffset { base_left, base_top } => {
                    for (name, base, offset) in [
                        ("left", base_left, placement.x), ("top", base_top, placement.y),
                    ] {
                        let declaration = format!("{name}:{}", format_calc_offset(base, offset));
                        let parsed = crate::css_ast::parse_inline_style_declarations(&declaration);
                        let expected = parsed.first().map(|decl| decl.value.as_str());
                        if expected.is_none() || winning(name) != expected {
                            return Err(blocked(name));
                        }
                    }
                }
                OffsetMode::AnchoredOffset { x_prop, base_x, y_prop, base_y } => {
                    let dx = if x_prop == "right" { -placement.x } else { placement.x };
                    let dy = if y_prop == "bottom" { -placement.y } else { placement.y };
                    for (name, base, offset) in [
                        (x_prop.as_str(), base_x, dx), (y_prop.as_str(), base_y, dy),
                    ] {
                        let declaration = format!("{name}:{}", format_calc_offset(base, offset));
                        let parsed = crate::css_ast::parse_inline_style_declarations(&declaration);
                        let expected = parsed.first().map(|decl| decl.value.as_str());
                        if expected.is_none() || winning(name) != expected {
                            return Err(blocked(name));
                        }
                    }
                }
            }
        }
        let after=crate::document_ratio::constrain_ratio_resize(&code.css,change.id,change.before,change.after);
        for (before, after, size, min, max) in [
            (change.before.width, after.width, "width", "min-width", "max-width"),
            (change.before.height, after.height, "height", "min-height", "max-height"),
        ] {
            if before != after {
                keyword("box-sizing", "border-box")?;
                pixels(size, after)?;
                let normalized_after=normalized_px(size,after).ok_or_else(||blocked(size))?;
                if !winning(min).and_then(parse_px).is_some_and(|value| value <= normalized_after || near_pixels(value, normalized_after)) {
                    return Err(blocked(min));
                }
                let max_value = winning(max);
                if max_value != Some("none")
                    && !max_value.and_then(parse_px).is_some_and(|value| value >= normalized_after || near_pixels(value, normalized_after))
                {
                    return Err(blocked(max));
                }
            }
        }
    }
    Ok(())
}

fn named_css_color(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "black" => Some("#000000"),
        "white" => Some("#ffffff"),
        "red" => Some("#ff0000"),
        "green" => Some("#008000"),
        "blue" => Some("#0000ff"),
        "yellow" => Some("#ffff00"),
        "cyan" | "aqua" => Some("#00ffff"),
        "magenta" | "fuchsia" => Some("#ff00ff"),
        "gray" | "grey" => Some("#808080"),
        "silver" => Some("#c0c0c0"),
        "maroon" => Some("#800000"),
        "olive" => Some("#808000"),
        "lime" => Some("#00ff00"),
        "teal" => Some("#008080"),
        "navy" => Some("#000080"),
        "purple" => Some("#800080"),
        "orange" => Some("#ffa500"),
        "pink" => Some("#ffc0cb"),
        "indigo" => Some("#4b0082"),
        "coral" => Some("#ff7f50"),
        "crimson" => Some("#dc143c"),
        "gold" => Some("#ffd700"),
        "ivory" => Some("#fffff0"),
        "khaki" => Some("#f0e68c"),
        "lavender" => Some("#e6e6fa"),
        "linen" => Some("#faf0e6"),
        "mintcream" => Some("#f5fffa"),
        "plum" => Some("#dda0dd"),
        "salmon" => Some("#fa8072"),
        "sienna" => Some("#a0522d"),
        "skyblue" => Some("#87ceeb"),
        "slateblue" => Some("#6a5acd"),
        "slategray" | "slategrey" => Some("#708090"),
        "snow" => Some("#fffafa"),
        "steelblue" => Some("#4682b4"),
        "tan" => Some("#d2b48c"),
        "tomato" => Some("#ff6347"),
        "turquoise" => Some("#40e0d0"),
        "violet" => Some("#ee82ee"),
        "wheat" => Some("#f5deb3"),
        "whitesmoke" => Some("#f5f5f5"),
        "darkgray" | "darkgrey" => Some("#a9a9a9"),
        "lightgray" | "lightgrey" => Some("#d3d3d3"),
        "dimgray" | "dimgrey" => Some("#696969"),
        "darkblue" => Some("#00008b"),
        "darkgreen" => Some("#006400"),
        "darkred" => Some("#8b0000"),
        "lightblue" => Some("#add8e6"),
        "lightgreen" => Some("#90ee90"),
        "midnightblue" => Some("#191970"),
        "royalblue" => Some("#4169e1"),
        "dodgerblue" => Some("#1e90ff"),
        "rebeccapurple" => Some("#663399"),
        _ => None,
    }
}

fn linear_to_srgb_u8(c: f64) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let srgb = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0).round().clamp(0.0, 255.0) as u8
}

fn format_rgba_hex(r: u8, g: u8, b: u8, alpha: Option<f64>) -> Option<String> {
    if let Some(a) = alpha {
        if !a.is_finite() {
            return None;
        }
        let a_byte = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        if a_byte < 255 {
            return Some(format!("#{r:02x}{g:02x}{b:02x}{a_byte:02x}"));
        }
    }
    Some(format!("#{r:02x}{g:02x}{b:02x}"))
}

fn parse_css_alpha(token: &str) -> Option<f64> {
    let a = if let Some(pct) = token.strip_suffix('%') {
        pct.parse::<f64>().ok()? / 100.0
    } else if token == "none" {
        0.0
    } else {
        token.parse::<f64>().ok()?
    };
    a.is_finite().then_some(a)
}

pub(crate) fn parse_css_angle_deg(token: &str) -> Option<f64> {
    if token == "none" {
        return Some(0.0);
    }
    let deg = if let Some(v) = token.strip_suffix("deg") {
        v.parse::<f64>().ok()?
    } else if let Some(v) = token.strip_suffix("rad") {
        v.parse::<f64>().ok()?.to_degrees()
    } else if let Some(v) = token.strip_suffix("grad") {
        v.parse::<f64>().ok()? * 0.9
    } else if let Some(v) = token.strip_suffix("turn") {
        v.parse::<f64>().ok()? * 360.0
    } else {
        token.parse::<f64>().ok()?
    };
    deg.is_finite().then_some(deg)
}

fn oklab_to_srgb_hex(l: f64, a: f64, b: f64, alpha: Option<f64>) -> Option<String> {
    if !(l.is_finite() && a.is_finite() && b.is_finite()) {
        return None;
    }
    let l_ = l + 0.396_337_777_4 * a + 0.215_803_757_3 * b;
    let m_ = l - 0.105_561_345_8 * a - 0.063_854_172_8 * b;
    let s_ = l - 0.089_484_177_5 * a - 1.291_485_548_0 * b;
    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;
    let r_lin = 4.076_741_662_1 * l3 - 3.307_711_591_3 * m3 + 0.230_969_929_2 * s3;
    let g_lin = -1.268_438_004_6 * l3 + 2.609_757_401_1 * m3 - 0.341_319_396_5 * s3;
    let b_lin = -0.004_196_086_3 * l3 - 0.703_418_614_7 * m3 + 1.707_614_701_0 * s3;
    format_rgba_hex(
        linear_to_srgb_u8(r_lin),
        linear_to_srgb_u8(g_lin),
        linear_to_srgb_u8(b_lin),
        alpha,
    )
}

pub(crate) fn parse_css_color(raw: &str) -> Option<Option<String>> {
    let value = strip_important(raw).trim();
    if value.eq_ignore_ascii_case("transparent") || value.eq_ignore_ascii_case("none") {
        return Some(None);
    }
    if let Some(hex) = named_css_color(value) {
        return Some(Some(hex.to_owned()));
    }
    if let Some(hex) = value.strip_prefix('#') {
        let valid = matches!(hex.len(), 3 | 4 | 6 | 8)
            && hex.bytes().all(|b| b.is_ascii_hexdigit());
        if !valid {
            return None;
        }
        let lower = hex.to_ascii_lowercase();
        let expanded = match lower.len() {
            3 | 4 => lower.chars().flat_map(|c| [c, c]).collect::<String>(),
            _ => lower,
        };
        return Some(Some(format!("#{expanded}")));
    }
    let lower_val = value.to_ascii_lowercase();
    if let Some(inner) = lower_val
        .strip_prefix("oklch(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
            .filter(|s| !s.is_empty())
            .collect();
        if (3..=4).contains(&parts.len()) {
            let l = if let Some(pct) = parts[0].strip_suffix('%') {
                pct.parse::<f64>().ok()? / 100.0
            } else if parts[0] == "none" {
                0.0
            } else {
                parts[0].parse::<f64>().ok()?
            };
            let c = if let Some(pct) = parts[1].strip_suffix('%') {
                pct.parse::<f64>().ok()? * 0.4 / 100.0
            } else if parts[1] == "none" {
                0.0
            } else {
                parts[1].parse::<f64>().ok()?
            };
            let h_deg = parse_css_angle_deg(parts[2])?;
            let alpha = match parts.get(3) {
                Some(a) => Some(parse_css_alpha(a)?),
                None => None,
            };
            let h_rad = h_deg.to_radians();
            let hex = oklab_to_srgb_hex(l, c * h_rad.cos(), c * h_rad.sin(), alpha)?;
            return Some(Some(hex));
        }
        return None;
    }
    if let Some(inner) = lower_val
        .strip_prefix("oklab(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
            .filter(|s| !s.is_empty())
            .collect();
        if (3..=4).contains(&parts.len()) {
            let l = if let Some(pct) = parts[0].strip_suffix('%') {
                pct.parse::<f64>().ok()? / 100.0
            } else if parts[0] == "none" {
                0.0
            } else {
                parts[0].parse::<f64>().ok()?
            };
            let parse_ab = |tok: &str| -> Option<f64> {
                if let Some(pct) = tok.strip_suffix('%') {
                    Some(pct.parse::<f64>().ok()? * 0.4 / 100.0)
                } else if tok == "none" {
                    Some(0.0)
                } else {
                    tok.parse::<f64>().ok()
                }
            };
            let a = parse_ab(parts[1])?;
            let b = parse_ab(parts[2])?;
            let alpha = match parts.get(3) {
                Some(tok) => Some(parse_css_alpha(tok)?),
                None => None,
            };
            let hex = oklab_to_srgb_hex(l, a, b, alpha)?;
            return Some(Some(hex));
        }
        return None;
    }
    if let Some(inner) = lower_val
        .strip_prefix("color(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
            .filter(|s| !s.is_empty())
            .collect();
        if (4..=5).contains(&parts.len()) {
            let space = parts[0];
            if space == "srgb" || space == "srgb-linear" {
                let parse_unit = |tok: &str| -> Option<f64> {
                    let v = if let Some(pct) = tok.strip_suffix('%') {
                        pct.parse::<f64>().ok()? / 100.0
                    } else if tok == "none" {
                        0.0
                    } else {
                        tok.parse::<f64>().ok()?
                    };
                    v.is_finite().then_some(v)
                };
                let (r, g, b) = (
                    parse_unit(parts[1])?,
                    parse_unit(parts[2])?,
                    parse_unit(parts[3])?,
                );
                let alpha = match parts.get(4) {
                    Some(tok) => Some(parse_css_alpha(tok)?),
                    None => None,
                };
                let (r_u8, g_u8, b_u8) = if space == "srgb-linear" {
                    (
                        linear_to_srgb_u8(r),
                        linear_to_srgb_u8(g),
                        linear_to_srgb_u8(b),
                    )
                } else {
                    (
                        (r.clamp(0.0, 1.0) * 255.0).round() as u8,
                        (g.clamp(0.0, 1.0) * 255.0).round() as u8,
                        (b.clamp(0.0, 1.0) * 255.0).round() as u8,
                    )
                };
                let hex = format_rgba_hex(r_u8, g_u8, b_u8, alpha)?;
                return Some(Some(hex));
            }
        }
        return None;
    }
    if let Some(inner) = lower_val
        .strip_prefix("color-mix(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let mut pct: Option<f64> = None;
        let mut base_hex: Option<String> = None;
        let has_transparent = inner.contains("transparent");
        for part in crate::css_ast::split_top_level_commas(inner) {
            let p = part.trim();
            if p.starts_with("in ") || p == "transparent" {
                continue;
            }
            let mut color_part = p;
            if let Some(last_ws) = p.rfind(char::is_whitespace) {
                let tail = p[last_ws + 1..].trim();
                if let Some(num) = tail.strip_suffix('%').and_then(|n| n.parse::<f64>().ok()) {
                    pct = Some(num.clamp(0.0, 100.0) / 100.0);
                    color_part = p[..last_ws].trim();
                }
            }
            if let Some(first_ws) = color_part.find(char::is_whitespace) {
                let head = color_part[..first_ws].trim();
                if let Some(num) = head.strip_suffix('%').and_then(|n| n.parse::<f64>().ok()) {
                    pct = Some(num.clamp(0.0, 100.0) / 100.0);
                    color_part = color_part[first_ws + 1..].trim();
                }
            }
            if base_hex.is_none()
                && let Some(Some(hex)) = parse_css_color(color_part)
            {
                base_hex = Some(hex);
            }
        }
        if let Some(hex) = base_hex {
            if has_transparent && let Some(alpha) = pct && hex.len() == 7 {
                let a_byte = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                if a_byte < 255 {
                    return Some(Some(format!("{hex}{a_byte:02x}")));
                }
            }
            return Some(Some(hex));
        }
        return None;
    }
    if let Some(inner) = lower_val
        .strip_prefix("hsla(")
        .or_else(|| lower_val.strip_prefix("hsl("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = inner
            .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() >= 3 && parts.len() <= 4 {
            let h = parts[0].trim_end_matches("deg").parse::<f64>().ok()?;
            let s = parts[1].strip_suffix('%')?.parse::<f64>().ok()? / 100.0;
            let l = parts[2].strip_suffix('%')?.parse::<f64>().ok()? / 100.0;
            if h.is_finite() && s.is_finite() && l.is_finite() {
                let h = ((h % 360.0) + 360.0) % 360.0;
                let s = s.clamp(0.0, 1.0);
                let l = l.clamp(0.0, 1.0);
                let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
                let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
                let m = l - c / 2.0;
                let (r1, g1, b1) = match h as u32 {
                    0..=59 => (c, x, 0.0),
                    60..=119 => (x, c, 0.0),
                    120..=179 => (0.0, c, x),
                    180..=239 => (0.0, x, c),
                    240..=299 => (x, 0.0, c),
                    _ => (c, 0.0, x),
                };
                let (r, g, b) = (
                    ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
                    ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
                    ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
                );
                if let Some(alpha) = parts.get(3) {
                    let a = if let Some(pct) = alpha.strip_suffix('%') {
                        pct.parse::<f64>().ok()? / 100.0
                    } else {
                        alpha.parse::<f64>().ok()?
                    };
                    if a.is_finite() {
                        let a_byte = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
                        if a_byte < 255 {
                            return Some(Some(format!("#{r:02x}{g:02x}{b:02x}{a_byte:02x}")));
                        }
                    }
                }
                return Some(Some(format!("#{r:02x}{g:02x}{b:02x}")));
            }
        }
    }
    let inner = lower_val
        .strip_prefix("rgba(")
        .or_else(|| lower_val.strip_prefix("rgb("))
        .and_then(|s| s.strip_suffix(')'))?;
    let parts: Vec<&str> = inner
        .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() < 3 || parts.len() > 4 {
        return None;
    }
    let parse_chan = |s: &str| -> Option<u8> {
        let v = s.parse::<f64>().ok()?;
        v.is_finite().then_some(v.round().clamp(0.0, 255.0) as u8)
    };
    let (r, g, b) = (parse_chan(parts[0])?, parse_chan(parts[1])?, parse_chan(parts[2])?);
    if let Some(alpha) = parts.get(3) {
        let a = if let Some(pct) = alpha.strip_suffix('%') {
            pct.parse::<f64>().ok()? / 100.0
        } else {
            alpha.parse::<f64>().ok()?
        };
        if !a.is_finite() {
            return None;
        }
        let a_byte = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
        if a_byte < 255 {
            return Some(Some(format!("#{r:02x}{g:02x}{b:02x}{a_byte:02x}")));
        }
    }
    Some(Some(format!("#{r:02x}{g:02x}{b:02x}")))
}

pub(crate) fn split_css_tokens(raw: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    for (idx, ch) in raw.char_indices() {
        match ch {
            '(' => {
                if start.is_none() {
                    start = Some(idx);
                }
                depth += 1;
            }
            ')' => {
                depth = depth.saturating_sub(1);
            }
            c if c.is_ascii_whitespace() && depth == 0 => {
                if let Some(s) = start.take() {
                    tokens.push(&raw[s..idx]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(idx);
                }
            }
        }
    }
    if let Some(s) = start {
        tokens.push(&raw[s..]);
    }
    tokens
}

pub(crate) fn parse_css_length_px(token: &str, base_px: f64) -> Option<f64> {
    let token = strip_important(token).trim();
    if let Some(inner) = token
        .strip_prefix("calc(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let design_unit = |value: &str| value.strip_prefix("calc(")
            .and_then(|raw| raw.strip_suffix(')'))
            .and_then(|raw| raw.split_once('/'))
            .is_some_and(|(numerator, denominator)| numerator.trim() == "100cqw"
                && denominator.trim().parse::<u32>().is_ok_and(|width| width > 0));
        if let Some((lhs, rhs)) = inner.split_once('*') {
            let lhs = lhs.trim();
            let rhs = rhs.trim();
            if rhs.contains("--desegnos-unit") || rhs == "1px" || design_unit(rhs) {
                let v = lhs.parse::<f64>().ok()?;
                return v.is_finite().then_some(clean_zero(v));
            }
            if lhs.contains("--desegnos-unit") || lhs == "1px" || design_unit(lhs) {
                let v = rhs.parse::<f64>().ok()?;
                return v.is_finite().then_some(clean_zero(v));
            }
            if let Ok(scale) = lhs.parse::<f64>()
                && scale.is_finite()
                && let Some(unit_px) = parse_css_length_px(rhs, base_px)
            {
                return Some(clean_zero(scale * unit_px));
            }
            if let Ok(scale) = rhs.parse::<f64>()
                && scale.is_finite()
                && let Some(unit_px) = parse_css_length_px(lhs, base_px)
            {
                return Some(clean_zero(scale * unit_px));
            }
        }
        return parse_css_length_px(inner, base_px);
    }
    if let Some(inner) = token
        .strip_prefix("clamp(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let args = crate::css_ast::split_top_level_commas(inner);
        if args.len() == 3 {
            let min_v = parse_css_length_px(&args[0], base_px);
            let max_v = parse_css_length_px(&args[2], base_px);
            let pref_v = parse_css_length_px(&args[1], base_px).or_else(|| {
                let t = args[1].trim();
                t.strip_suffix("vw")
                    .and_then(|n| n.trim().parse::<f64>().ok())
                    .map(|vw| vw * 14.4)
            });
            if let (Some(lo), Some(hi)) = (min_v, max_v) {
                let mid = pref_v.unwrap_or((lo + hi) * 0.5);
                return Some(clean_zero(mid.clamp(lo.min(hi), lo.max(hi))));
            }
            if let Some(v) = max_v.or(min_v) {
                return Some(clean_zero(v));
            }
        }
    }
    if let Some(v) = parse_px(token) {
        return Some(v);
    }
    if token == "0" {
        return Some(0.0);
    }
    if let Some(rem) = token.strip_suffix("rem") {
        let v = rem.trim().parse::<f64>().ok()?;
        return v.is_finite().then_some(clean_zero(v * 16.0));
    }
    if let Some(em) = token.strip_suffix("em") {
        let v = em.trim().parse::<f64>().ok()?;
        return v.is_finite().then_some(clean_zero(v * base_px));
    }
    None
}

fn parse_css_length_px_with_pct(token: &str, base_px: f64, pct_base_px: f64) -> Option<f64> {
    if let Some(px_val) = parse_css_length_px(token, base_px) {
        return Some(px_val);
    }
    let token = strip_important(token).trim();
    if let Some(pct) = token.strip_suffix('%') {
        let v = pct.trim().parse::<f64>().ok()?;
        if v.is_finite() && pct_base_px.is_finite() && pct_base_px > 0.0 {
            return Some(clean_zero((v / 100.0) * pct_base_px));
        }
    }
    None
}

fn extract_background_gradient(raw: &str) -> Option<String> {
    let value = strip_important(raw).trim();
    if value.is_empty() || crate::css_ast::split_top_level_commas(value).len() > 1 {
        return None;
    }
    if let Some(grad) = crate::elements::CssGradient::parse(value) {
        return Some(grad.to_css());
    }
    let lower = value.to_ascii_lowercase();
    if lower.contains("conic-gradient(")
        || lower.contains("repeating-linear-gradient(")
        || lower.contains("repeating-radial-gradient(")
    {
        return None;
    }
    let (start, prefix_len) = if let Some(idx) = lower.find("linear-gradient(") {
        (idx, "linear-gradient(".len())
    } else if let Some(idx) = lower.find("radial-gradient(") {
        (idx, "radial-gradient(".len())
    } else {
        return None;
    };
    let end = find_balanced_paren(value, start + prefix_len - 1)?;
    let slice = &value[start..=end];
    crate::elements::CssGradient::parse(slice).map(|grad| grad.to_css())
}

fn extract_background_shorthand_color(raw: &str) -> Option<Option<String>> {
    use lightningcss::{
        properties::{Property, PropertyId},
        stylesheet::{ParserOptions, PrinterOptions},
        traits::ToCss,
        values::{color::CssColor, image::Image},
    };
    let value = strip_important(raw).trim();
    if value.is_empty() {
        return None;
    }
    if let Ok(Property::Background(layers)) =
        Property::parse_string(PropertyId::Background, value, ParserOptions::default())
        && let Some(last) = layers.last()
    {
        let is_zero_alpha_black = matches!(
            &last.color,
            CssColor::RGBA(rgba)
                if rgba.red == 0 && rgba.green == 0 && rgba.blue == 0 && rgba.alpha == 0
        );
        if is_zero_alpha_black {
            let has_image = layers.iter().any(|l| !matches!(l.image, Image::None));
            return if has_image { None } else { Some(None) };
        }
        if let Ok(color_css) = last.color.to_css_string(PrinterOptions::default())
            && let Some(parsed) = parse_css_color(&color_css)
        {
            return Some(parsed);
        }
    }
    None
}

fn extract_background_color(raw: &str) -> Option<Option<String>> {
    let value = strip_important(raw).trim();
    if let Some(parsed) = parse_css_color(value) {
        return Some(parsed);
    }
    if let Some(parsed) = extract_background_shorthand_color(value) {
        return Some(parsed);
    }
    if !crate::elements::is_css_dot_pattern(value)
        && crate::css_ast::split_top_level_commas(value).len() <= 1
        && let Some(grad) = extract_background_gradient(value)
    {
        return Some(Some(grad));
    }
    let lower = value.to_ascii_lowercase();
    if lower.contains("gradient(") || crate::css_ast::split_top_level_commas(value).len() > 1 {
        return None;
    }
    if let Some(start) = value.find('#') {
        let end = value[start + 1..]
            .find(|c: char| !c.is_ascii_hexdigit())
            .map_or(value.len(), |i| start + 1 + i);
        if let Some(parsed) = parse_css_color(&value[start..end]) {
            return Some(parsed);
        }
    }
    for prefix in [
        "color-mix(",
        "oklch(",
        "oklab(",
        "color(",
        "rgba(",
        "rgb(",
        "hsla(",
        "hsl(",
    ] {
        if let Some(start) = lower.find(prefix)
            && let Some(end) = find_balanced_paren(value, start + prefix.len() - 1)
            && let Some(parsed) = parse_css_color(&value[start..=end])
        {
            return Some(parsed);
        }
    }
    for token in split_css_tokens(value) {
        if let Some(parsed) = parse_css_color(token) {
            return Some(parsed);
        }
    }
    None
}

fn find_balanced_paren(s: &str, open_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (rel, ch) in s[open_idx..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open_idx + rel);
                }
            }
            _ => {}
        }
    }
    None
}

pub(crate) fn css_var_function_start(raw: &str) -> Option<usize> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut quote = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' { i = (i + 2).min(bytes.len()); continue; }
            if b == q { quote = None; }
        } else if matches!(b, b'\'' | b'"') {
            quote = Some(b);
        } else if b == b'/' && bytes.get(i+1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && &bytes[i..i+2] != b"*/" { i += 1; }
            i = (i + 2).min(bytes.len());
            continue;
        } else if b == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        } else if bytes.get(i..i+4).is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"var("))
            && (i == 0 || !matches!(bytes[i-1], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | 0x80..=0xff))
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

pub(crate) fn has_css_var_function(raw: &str) -> bool {
    css_var_function_start(raw).is_some()
}

pub(crate) fn resolve_css_vars(raw: &str, vars: &std::collections::BTreeMap<String, String>) -> String {
    let mut out = raw.to_owned();
    for _ in 0..6 {
        let Some(start) = css_var_function_start(&out) else {
            break;
        };
        let Some(end) = find_balanced_paren(&out, start + 3) else {
            break;
        };
        let inner = &out[start + 4..end];
        let (name, fallback) = match inner.split_once(',') {
            Some((n, f)) => (n.trim(), Some(f.trim())),
            None => (inner.trim(), None),
        };
        let Some(replacement) = vars
            .get(name)
            .map(String::as_str)
            .or(fallback)
            .map(str::to_owned)
        else {
            break;
        };
        out.replace_range(start..=end, &replacement);
    }
    out
}

fn parse_layout_html_doc(html: &str) -> Option<std::rc::Rc<dom_query::Document>> {
    let trimmed = html.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower_start = trimmed
        .get(..16)
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    if html.contains("desegnos-page")
        || lower_start.starts_with("<!doctype")
        || lower_start.starts_with("<html")
    {
        return Some(crate::page_code::cached_dom_for_html(html));
    }
    let wrapped =
        format!("<div class=\"desegnos-viewport\"><div class=\"desegnos-page\">{html}</div></div>");
    Some(crate::page_code::cached_dom_for_html(wrapped.as_str()))
}

pub(crate) type DeclarationsMap = std::collections::BTreeMap<Uuid, std::collections::BTreeMap<String, String>>;

const DEFAULT_VIEWPORT_WIDTH_PX: f64 = 1280.0;

struct CachedDeclarationsEntry {
    html_hash: u64,
    css_hash: u64,
    viewport_width_bits: u64,
    html: String,
    css: String,
    declarations: std::rc::Rc<DeclarationsMap>,
}

thread_local! {
    static DECLARATIONS_CACHE: std::cell::RefCell<Vec<CachedDeclarationsEntry>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn hash_text(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn normalized_viewport_width(viewport_width_px: f64) -> f64 {
    if viewport_width_px.is_finite() && viewport_width_px > 0.0 {
        viewport_width_px
    } else {
        DEFAULT_VIEWPORT_WIDTH_PX
    }
}

pub(crate) fn inline_style_css(html: &str) -> Option<String> {
    let doc = parse_layout_html_doc(html)?;
    let mut combined = String::new();
    for style_node in doc.select("style").nodes() {
        combined.push_str(&style_node.text());
        combined.push('\n');
    }
    (!combined.trim().is_empty()).then_some(combined)
}

pub(crate) fn inline_style_ast(html: &str) -> Option<crate::css_ast::CssDocument> {
    let doc = parse_layout_html_doc(html)?;
    let mut sheets = Vec::new();
    for style in doc.select("style").nodes() {
        let css = style.text();
        if css.trim().is_empty() { continue; }
        let implicit = style.parent().filter(|parent| parent.is_element()).map(scope_node_selector);
        sheets.push(crate::css_ast::CssDocument::parse_with_implicit_scope(&css, implicit.as_deref()));
    }
    (!sheets.is_empty()).then(|| crate::css_ast::CssDocument::merge_ordered(sheets.iter()))
}

#[cfg(test)]
fn declarations_by_id_cached(html: &str, css: &str) -> std::rc::Rc<DeclarationsMap> {
    declarations_by_id_cached_for_width(html, css, DEFAULT_VIEWPORT_WIDTH_PX)
}

fn declarations_by_id_cached_for_width(
    html: &str,
    css: &str,
    viewport_width_px: f64,
) -> std::rc::Rc<DeclarationsMap> {
    const MAX_ENTRIES: usize = 8;
    let width = normalized_viewport_width(viewport_width_px);
    let viewport_width_bits = width.to_bits();
    let html_hash = hash_text(html);
    let css_hash = hash_text(css);
    if let Some(cached) = DECLARATIONS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(pos) = cache.iter().position(|entry| {
            entry.html_hash == html_hash
                && entry.css_hash == css_hash
                && entry.viewport_width_bits == viewport_width_bits
                && entry.html.len() == html.len()
                && entry.css.len() == css.len()
                && entry.html == html
                && entry.css == css
        }) {
            if pos > 0 {
                let entry = cache.remove(pos);
                cache.insert(0, entry);
            }
            return Some(std::rc::Rc::clone(&cache[0].declarations));
        }
        None
    }) {
        return cached;
    }
    let declarations = std::rc::Rc::new(declarations_by_id_for_width(html, css, width));
    DECLARATIONS_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.insert(
            0,
            CachedDeclarationsEntry {
                html_hash,
                css_hash,
                viewport_width_bits,
                html: html.to_owned(),
                css: css.to_owned(),
                declarations: std::rc::Rc::clone(&declarations),
            },
        );
        cache.truncate(MAX_ENTRIES);
    });
    declarations
}

pub(crate) type CascadePriority = (bool, bool, i64, (u32, u32, u32), usize, (usize, usize));
pub(crate) type CascadeMap = std::collections::BTreeMap<String, (CascadePriority, String)>;

fn insert_cascaded(
    target: &mut CascadeMap,
    prop: String,
    val: &str,
    important: bool,
    inline: bool,
    layer: Option<usize>,
    specificity: (u32, u32, u32),
    order: (usize, usize),
) {
    insert_cascaded_with_scope(target, prop, val, important, inline, layer, specificity, 0, order);
}

fn insert_cascaded_with_scope(
    target: &mut CascadeMap, prop: String, val: &str, important: bool,
    inline: bool, layer: Option<usize>, specificity: (u32,u32,u32),
    scope_rank: usize, order: (usize, usize),
) {
    let layer_prio = match (important, layer) {
        (false, None) => i64::MAX,
        (false, Some(rank)) => rank as i64,
        (true, None) => i64::MIN,
        (true, Some(rank)) => -(rank as i64),
    };
    let prio: CascadePriority = (important, inline, layer_prio, specificity, scope_rank, order);
    let value = crate::css_ast::strip_css_important(val).to_owned();
    if value.eq_ignore_ascii_case("revert-layer") {
        if target
            .get(&prop)
            .is_some_and(|(existing_prio, _)| {
                existing_prio.0 == important && existing_prio.2 == layer_prio
            })
        {
            target.remove(&prop);
        }
        return;
    }
    match target.get(&prop) {
        Some((existing_prio, _)) if *existing_prio > prio => {}
        _ => {
            target.insert(prop, (prio, value));
        }
    }
}

fn is_wrapper_propagated_property(key: &str) -> bool {
    matches!(
        key,
        "box-shadow"
            | "filter"
            | "backdrop-filter"
            | "-webkit-backdrop-filter"
            | "object-fit"
            | "object-position"
            | "clip-path"
            | "background"
            | "background-image"
            | "background-color"
            | "color"
            | "border"
            | "border-width"
            | "border-style"
            | "border-color"
            | "border-top"
            | "border-right"
            | "border-bottom"
            | "border-left"
            | "border-top-width"
            | "border-right-width"
            | "border-bottom-width"
            | "border-left-width"
            | "border-top-style"
            | "border-right-style"
            | "border-bottom-style"
            | "border-left-style"
            | "border-top-color"
            | "border-right-color"
            | "border-bottom-color"
            | "border-left-color"
            | "border-radius"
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
            | "white-space"
            | "text-wrap"
            | "text-wrap-mode"
            | "opacity"
    ) || key.starts_with("--")
}

#[cfg(test)]
fn declarations_by_id(html: &str, css: &str) -> DeclarationsMap {
    declarations_by_id_for_width(html, css, DEFAULT_VIEWPORT_WIDTH_PX)
}

pub(crate) fn declarations_by_id_for_width(
    html: &str,
    css: &str,
    viewport_width_px: f64,
) -> DeclarationsMap {
    cascade_declarations_for_width(html, css, viewport_width_px, true)
}

pub(crate) fn raw_element_declaration(html: &str, css: &str, id: Uuid, width: f64, property: &str) -> Option<String> {
    cascade_declarations_for_width(html, css, width, false).remove(&id)?.remove(property)
}

pub(crate) fn cascade_declarations_for_width(
    html: &str, css: &str, viewport_width_px: f64, resolve_values: bool,
) -> DeclarationsMap {
    cascade_declarations_for_state(html, css, viewport_width_px, resolve_values, None)
}

pub(crate) fn cascade_declarations_for_state(
    html: &str,
    css: &str,
    viewport_width_px: f64,
    resolve_values: bool,
    exclude_state: Option<crate::css_ast::InteractionState>,
) -> DeclarationsMap {
    let base_doc = crate::css_ast::CssDocument::parse(css);
    let merged_holder;
    let css_doc = if let Some(inline_doc) = inline_style_ast(html) {
        merged_holder = crate::css_ast::CssDocument::merge_ordered([&inline_doc, &base_doc]);
        &merged_holder
    } else {
        &base_doc
    };
    cascade_declarations_from_ast_with_state(
        html,
        css_doc,
        viewport_width_px,
        resolve_values,
        true,
        None,
        None,
        None,
        None,
        None,
        exclude_state,
    )
}

pub(crate) type LayerVars = std::collections::BTreeMap<
    Uuid, std::collections::BTreeMap<String, String>,
>;

pub(crate) fn cascade_declarations_priorities_and_vars_for_width(
    html: &str, css: &str, viewport_width_px: f64,
) -> (DeclarationsMap, LayerPriorities, LayerVars) {
    cascade_declarations_priorities_and_vars_for_state(html, css, viewport_width_px, None)
}

pub(crate) fn cascade_declarations_priorities_and_vars_for_state(
    html: &str,
    css: &str,
    viewport_width_px: f64,
    exclude_state: Option<crate::css_ast::InteractionState>,
) -> (DeclarationsMap, LayerPriorities, LayerVars) {
    let base_doc = crate::css_ast::CssDocument::parse(css);
    let merged_holder;
    let css_doc = if let Some(inline_doc) = inline_style_ast(html) {
        merged_holder = crate::css_ast::CssDocument::merge_ordered([&inline_doc, &base_doc]);
        &merged_holder
    } else {
        &base_doc
    };
    let mut priorities = LayerPriorities::new();
    let mut vars = LayerVars::new();
    let values = cascade_declarations_from_ast_with_state(
        html,
        css_doc,
        viewport_width_px,
        true,
        true,
        Some(&mut priorities),
        Some(&mut vars),
        None,
        None,
        None,
        exclude_state,
    );
    (values, priorities, vars)
}

pub(crate) fn declarations_by_id_from_ast(
    html: &str,
    css_doc: &crate::css_ast::CssDocument,
    viewport_width_px: f64,
) -> DeclarationsMap {
    cascade_declarations_from_ast(html, css_doc, viewport_width_px, true, true, None, None, None)
}

pub(crate) type LayerPriorities = std::collections::BTreeMap<
    Uuid, std::collections::BTreeMap<String, CascadePriority>,
>;

#[derive(Debug)]
pub(crate) struct BaseCascadeCache {
    pub(crate) resolved: DeclarationsMap,
    pub(crate) raw: DeclarationsMap,
    pub(crate) priorities: LayerPriorities,
    pub(crate) vars: LayerVars,
}

pub(crate) fn compute_base_cascade(
    code: &crate::SharedPageCode,
    width: f64,
) -> BaseCascadeCache {
    let ast = code.combined_css_ast();
    let mut priorities = LayerPriorities::new();
    let mut vars = LayerVars::new();
    let resolved = cascade_declarations_from_ast(
        &code.html,
        &ast,
        width,
        true,
        true,
        Some(&mut priorities),
        Some(&mut vars),
        None,
    );
    let raw = cascade_declarations_from_ast(&code.html, &ast, width, false, true, None, None, None);
    BaseCascadeCache {
        resolved,
        raw,
        priorities,
        vars,
    }
}

pub(crate) fn layer_base_declarations_priorities_and_vars_from_shared_for_state(
    code: &crate::SharedPageCode,
    width: f64,
    exclude_state: crate::css_ast::InteractionState,
) -> (DeclarationsMap, LayerPriorities, LayerVars) {
    let ast = code.combined_css_ast();
    let mut priorities = LayerPriorities::new();
    let mut vars = LayerVars::new();
    let values = cascade_declarations_from_ast_with_state(
        &code.html,
        &ast,
        width,
        true,
        true,
        Some(&mut priorities),
        Some(&mut vars),
        None,
        None,
        None,
        Some(exclude_state),
    );
    (values, priorities, vars)
}

pub(crate) fn raw_layer_declarations_from_shared_for_state(
    code: &crate::SharedPageCode,
    width: f64,
    exclude_state: crate::css_ast::InteractionState,
) -> DeclarationsMap {
    let ast = code.combined_css_ast();
    cascade_declarations_from_ast_with_state(
        &code.html,
        &ast,
        width,
        false,
        true,
        None,
        None,
        None,
        None,
        None,
        Some(exclude_state),
    )
}

pub(crate) fn raw_layer_declarations_from_shared(
    code: &crate::SharedPageCode, width: f64,
) -> DeclarationsMap {
    cascade_declarations_from_ast(&code.html, &code.combined_css_ast(), width, false, true, None, None, None)
}

pub(crate) fn layer_base_declarations_and_priorities(
    code: &crate::SharedPageCode, width: f64,
) -> (DeclarationsMap, LayerPriorities) {
    let mut priorities = LayerPriorities::new();
    let values = cascade_declarations_from_ast(
        &code.html, &code.combined_css_ast(), width, true, true, Some(&mut priorities), None, None,
    );
    (values, priorities)
}

pub(crate) fn layer_base_declarations_priorities_and_vars(
    code: &crate::SharedPageCode, width: f64,
) -> (DeclarationsMap, LayerPriorities, LayerVars) {
    let mut priorities = LayerPriorities::new();
    let mut vars = LayerVars::new();
    let values = cascade_declarations_from_ast(
        &code.html, &code.combined_css_ast(), width, true, true, Some(&mut priorities), Some(&mut vars), None,
    );
    (values, priorities, vars)
}

pub(crate) fn direct_layer_declarations(code: &crate::SharedPageCode, width: f64) -> DeclarationsMap {
    cascade_declarations_from_ast(&code.html, &code.combined_css_ast(), width, true, false, None, None, None)
}

fn font_length(value: &str, parent: f64, root: f64) -> Option<f64> {
    if let Some(value) = value.strip_suffix("rem") {
        return value.parse::<f64>().ok().map(|number| number * root);
    }
    parse_css_length_px_with_pct(value, parent, parent)
}

fn is_inherited_prop(prop: &str) -> bool {
    matches!(
        prop,
        "font"
            | "font-family"
            | "font-size"
            | "font-weight"
            | "font-style"
            | "line-height"
            | "letter-spacing"
            | "text-align"
            | "color"
    )
}

fn scope_node_selector(mut node: dom_query::Node<'_>) -> String {
    let mut indices = Vec::new();
    while let Some(parent) = node.parent().filter(|p| p.is_element()) {
        let Some(index) = parent.children().iter().filter(|child| child.is_element()).position(|child| child.id == node.id) else { break; };
        indices.push(index + 1);
        node = parent;
    }
    let mut selector = node.node_name().map(|name| name.to_string()).unwrap_or_else(|| "html".into());
    for index in indices.into_iter().rev() { selector.push_str(&format!(" > :nth-child({index})")); }
    selector
}

fn scope_candidate_selector<'a>(rule: &crate::css_ast::CssRuleEntry, selector: &'a str) -> &'a str {
    if !rule.has_scopes() { return selector; }
    let candidate = selector.strip_prefix(":where(:scope) ").unwrap_or(selector);
    if candidate.contains(":scope") || candidate.contains(":root") || candidate.starts_with(['>', '+', '~']) { "*" } else { candidate }
}

fn rooted_scope_selector(selector: &str, root: &str) -> String {
    let root = format!(":where({root})");
    crate::css_ast::split_top_level_commas(selector).into_iter().map(|arm| {
        let arm = arm.trim();
        let bound = crate::css_ast::substitute_scope_selector_tokens(arm, Some(&root), Some(&root), None);
        let explicit = bound != arm;
        let bound = crate::css_ast::substitute_scope_selector_tokens(&bound, None, None, Some("html"));
        if explicit { bound } else { format!("{root} {bound}") }
    }).collect::<Vec<_>>().join(", ")
}

fn scope_rank(
    scopes: &[crate::css_ast::CssScopeContext], doc: &dom_query::Document,
    index: &DomSelectorIndex<'_>, node: dom_query::Node<'_>, selector: &str,
) -> Option<usize> {
    if scopes.is_empty() { return Some(0); }
    let mut chain = Vec::new(); let mut at = Some(node);
    while let Some(current) = at.filter(|n| n.is_element()) { chain.push(current); at = current.parent(); }
    if chain.is_empty() { return None; }
    let mut paths: Vec<Option<String>> = vec![None; chain.len()];
    fn path<'a>(paths: &'a mut [Option<String>], chain: &[dom_query::Node<'_>], at: usize) -> &'a str {
        paths[at].get_or_insert_with(|| scope_node_selector(chain[at])).as_str()
    }
    let mut eligible: Vec<usize> = Vec::new();
    for (level, scope) in scopes.iter().enumerate() {
        let outers: Vec<Option<usize>> = if level == 0 { vec![None] } else { eligible.into_iter().map(Some).collect() };
        let mut next = std::collections::BTreeSet::new();
        for outer in outers {
            let root_selector = if let Some(i) = outer {
                rooted_scope_selector(&scope.root, path(&mut paths, &chain, i))
            } else {
                crate::css_ast::substitute_scope_selector_tokens(&scope.root, Some("html"), Some("html"), Some("html"))
            };
            let roots = index.select(doc, &root_selector);
            let end = outer.map(|i| i + 1).unwrap_or(chain.len());
            for distance in 0..end {
                if next.contains(&distance) || !roots.nodes().iter().any(|candidate| candidate.id == chain[distance].id) { continue; }
                if let Some(limit) = scope.limit.as_deref() {
                    let limit = rooted_scope_selector(limit, path(&mut paths, &chain, distance));
                    let ends = index.select(doc, &limit);
                    if chain[..=distance].iter().any(|ancestor| ends.nodes().iter().any(|end| end.id == ancestor.id)) { continue; }
                }
                next.insert(distance);
            }
        }
        if next.is_empty() { return None; }
        eligible = next.into_iter().collect();
    }
    for distance in eligible {
        let exact = rooted_scope_selector(selector, path(&mut paths, &chain, distance));
        if index.select(doc, &exact).nodes().iter().any(|candidate| candidate.id == node.id) {
            return Some(usize::MAX - distance);
        }
    }
    None
}

pub(crate) fn scroll_source_visible_nodes(
    code: &crate::SharedPageCode,
    doc: &dom_query::Document,
    width: f64,
) -> std::collections::HashSet<dom_query::NodeId> {
    use std::collections::{BTreeMap, HashMap, HashSet};
    const PROPS: [&str; 4] = ["display", "visibility", "opacity", "content-visibility"];
    let relevant = |p: &str| p.starts_with("--") || p == "all" || PROPS.contains(&p);
    let width = normalized_viewport_width(width);
    let css = code.combined_css_ast();
    let dom = DomSelectorIndex::build(doc);
    let mut maps: HashMap<dom_query::NodeId, CascadeMap> = HashMap::new();
    let mut uncertain: HashSet<dom_query::NodeId> = HashSet::new();
    let mut uncertain_vars: HashSet<dom_query::NodeId> = HashSet::new();
    let mut unknown_selector = false;
    let mut unknown_selector_vars = false;
    for (order, rule) in css.rules.iter().enumerate() {
        let decls: Vec<_> = rule.declarations.iter().filter(|d| relevant(&d.property)).collect();
        if decls.is_empty() { continue; }
        let uncertain_media = !rule.visibility_media_is_known();
        if !uncertain_media && !rule.media_applies(width) { continue; }
        let has_visibility = decls.iter().any(|d| !d.property.starts_with("--"));
        let has_vars = decls.iter().any(|d| d.property.starts_with("--"));
        for arm in &rule.selectors {
            if arm.has_non_base_pseudo || !arm.states.is_empty() { continue; }
            if arm.full_selector.is_empty() { continue; }
            let selector = scope_candidate_selector(rule, &arm.full_selector);
            if dom_query::Matcher::new(&selector).is_err() {
                let fallback = arm.base_selector.as_str();
                if fallback != selector && dom_query::Matcher::new(fallback).is_ok() {
                    for node in dom.select(doc, fallback).nodes() {
                        if has_visibility { uncertain.insert(node.id); }
                        if has_vars { uncertain_vars.insert(node.id); }
                    }
                } else {
                    if has_visibility { unknown_selector = true; }
                    if has_vars { unknown_selector_vars = true; }
                }
                continue;
            }
            for node in dom.select(doc, &selector).nodes() {
                if !node.is_element() || is_model_slot(node) { continue; }
                let Some(proximity) = scope_rank(&rule.scopes, doc, &dom, *node, &arm.full_selector) else { continue; };
                if uncertain_media {
                    if has_visibility { uncertain.insert(node.id); }
                    if has_vars { uncertain_vars.insert(node.id); }
                    continue;
                }
                let map = maps.entry(node.id).or_default();
                for (didx, decl) in decls.iter().enumerate() {
                    if matches!(decl.value.trim().to_ascii_lowercase().as_str(), "revert"|"revert-layer") {
                        if decl.property.starts_with("--") { uncertain_vars.insert(node.id); }
                        else { uncertain.insert(node.id); }
                    }
                    if decl.property == "all" {
                        for p in PROPS {
                            insert_cascaded_with_scope(map, p.into(), &decl.value, decl.important,
                                false, rule.layer_rank, arm.specificity, proximity, (order, didx));
                        }
                    } else {
                        insert_cascaded_with_scope(map, decl.property.clone(), &decl.value,
                            decl.important, false, rule.layer_rank, arm.specificity, proximity, (order, didx));
                    }
                }
            }
        }
    }
    if unknown_selector { return HashSet::new(); }
    for node in doc.select("[style]").nodes() {
        let Some(inline) = node.attr("style") else { continue; };
        let map = maps.entry(node.id).or_default();
        for (didx, decl) in crate::css_ast::parse_inline_style_declarations(&inline).into_iter().enumerate() {
            if !relevant(&decl.property) { continue; }
            if matches!(decl.value.trim().to_ascii_lowercase().as_str(), "revert"|"revert-layer") {
                if decl.property.starts_with("--") { uncertain_vars.insert(node.id); }
                else { uncertain.insert(node.id); }
            }
            if decl.property == "all" {
                for p in PROPS {
                    insert_cascaded(map, p.into(), &decl.value, decl.important, true, None,
                        (0,0,0), (css.rules.len(), didx));
                }
            } else {
                insert_cascaded(map, decl.property, &decl.value, decl.important, true, None,
                    (0,0,0), (css.rules.len(), didx));
            }
        }
    }
    let box_display = |v: &str| {
        let allowed = ["block","inline","run-in","flow","flow-root","flex","grid","table",
            "list-item","inline-block","inline-flex","inline-grid","inline-table","table-row-group",
            "table-header-group","table-footer-group","table-row","table-cell","table-column-group",
            "table-column","table-caption","ruby","ruby-base","ruby-text",
            "ruby-base-container","ruby-text-container","initial","unset","inherit"];
        !v.trim().is_empty() && v.split_whitespace().all(|part| allowed.contains(&part))
    };
    let visible = |node: dom_query::NodeRef<'_>| -> bool {
        let mut chain = vec![node];
        chain.extend(node.ancestors_it(None));
        let mut vars = BTreeMap::<String,String>::new();
        let mut unknown_vars = unknown_selector_vars;
        let mut display_contents = false;
        let mut visibility = true;
        for ancestor in chain.into_iter().rev() {
            if !ancestor.is_element() { continue; }
            if ancestor.has_attr("hidden") || ancestor.has_attr("inert") ||
                uncertain.contains(&ancestor.id) { return false; }
            let tag=ancestor.node_name().unwrap_or_default().to_ascii_lowercase();
            if (tag=="input" && ancestor.attr("type").is_some_and(|v|v.eq_ignore_ascii_case("hidden"))) ||
                (tag=="dialog" && !ancestor.has_attr("open")) ||
                ancestor.has_attr("popover") { return false; }
            unknown_vars |= uncertain_vars.contains(&ancestor.id);
            let Some(map) = maps.get(&ancestor.id) else { display_contents=false; continue; };
            for (name, (_,val)) in map.iter().filter(|(name,_)|name.starts_with("--")) {
                vars.insert(name.clone(),val.clone());
            }
            let resolved: Vec<_> = map.keys().filter(|name|name.starts_with("--"))
                .filter_map(|name| Some((name.clone(),resolve_css_vars(vars.get(name)?, &vars))))
                .collect();
            vars.extend(resolved);
            let value = |prop: &str| -> Option<Option<String>> {
                let Some((_,raw)) = map.get(prop) else { return Some(None); };
                if unknown_vars && raw.to_ascii_lowercase().contains("var(") {return None;}
                let val = resolve_css_vars(raw, &vars).trim().to_ascii_lowercase();
                if val.contains("var(") {return None;}
                Some(Some(val))
            };
            let Some(display)=value("display") else{return false;};
            if let Some(v)=display {
                if v=="contents" || (v=="inherit" && display_contents) {
                    display_contents=true;
                    if ancestor.id==node.id{return false;}
                } else if !box_display(&v){return false;}
                else {display_contents=false;}
            } else {display_contents=false;}
            let Some(vis)=value("visibility") else{return false;};
            if let Some(v)=vis {
                match v.as_str(){
                    "visible"|"initial"=>visibility=true,
                    "hidden"|"collapse"=>visibility=false,
                    "inherit"|"unset"=>{},
                    _=>return false,
                }
            }
            let Some(opacity)=value("opacity") else{return false;};
            if let Some(v)=opacity {
                if !matches!(v.as_str(),"initial"|"unset"|"inherit") {
                    let n=v.strip_suffix('%').unwrap_or(&v).parse::<f64>().ok();
                    if !n.is_some_and(|x|x.is_finite()&&x>0.0){return false;}
                }
            }
            let Some(content)=value("content-visibility") else{return false;};
            if let Some(v)=content {
                if !matches!(v.as_str(),"visible"|"auto"|"initial"|"unset"|"inherit"){return false;}
            }
        }
        visibility
    };
    doc.select("[data-d],[data-desegnos-id]").nodes().iter().copied()
        .filter(|node| visible(*node)).map(|node|node.id).collect()
}

pub(crate) fn document_rule_matches<'a>(
    doc:&'a dom_query::Document,rule:&crate::css_ast::CssRuleEntry,selector:&str,
)->Option<Vec<dom_query::NodeRef<'a>>>{
    if !rule.has_scopes(){
        let matcher=dom_query::Matcher::new(selector).ok()?;
        return Some(doc.select_matcher(&matcher).nodes().to_vec());
    }
    let index=DomSelectorIndex::build(doc);
    let candidate=scope_candidate_selector(rule,selector);
    let matcher=dom_query::Matcher::new(candidate).ok()?;
    Some(doc.select_matcher(&matcher).nodes().iter().copied().filter(|node|
        scope_rank(&rule.scopes,doc,&index,*node,selector).is_some()).collect())
}

pub(crate) fn scoped_selector_matches_hook(
    html: &str, scopes: &[crate::css_ast::CssScopeContext], selector: &str,
    id: Uuid, wrapped_visual: bool,
) -> bool {
    let Some(doc) = parse_layout_html_doc(html) else { return false; };
    let index = DomSelectorIndex::build(&doc);
    let query = if selector.contains(":scope") || selector.contains(":root") { "*" } else { selector };
    let layer_id = |node: dom_query::Node<'_>| node.attr("data-d").or_else(||node.attr("data-desegnos-id"))
        .and_then(|value| Uuid::parse_str(&value).ok());
    index.select(&doc,query).nodes().iter().any(|node| {
        (layer_id(*node)==Some(id) || (wrapped_visual
            && ["button","a","input","select","textarea"].iter().any(|tag| node.has_name(tag))
            && node.parent().is_some_and(|parent| layer_id(parent)==Some(id))))
            && scope_rank(scopes,&doc,&index,*node,selector).is_some()
    })
}

fn container_styles(
    doc: &dom_query::Document,
    index: &DomSelectorIndex<'_>,
    css: &crate::css_ast::CssDocument,
    width: f64,
) -> std::collections::HashMap<dom_query::NodeId, CascadeMap> {
    let mut styles = std::collections::HashMap::new();
    if !css.rules.iter().any(|rule| rule.has_container_query()) {
        return styles;
    }
    let is_container_property = |prop: &str| matches!(
        prop, "container" | "container-type" | "container-name" | "width" | "inline-size"
            | "display" | "position" | "transform" | "min-width" | "max-width" | "box-sizing"
            | "margin" | "margin-left" | "margin-right" | "padding" | "padding-left" | "padding-right"
            | "border" | "border-left" | "border-right" | "border-width"
            | "border-left-width" | "border-right-width"
    );
    let store = |entry: &mut CascadeMap, decl: &crate::css_ast::CssDeclaration,
                 inline, layer, specificity, proximity, order| {
        if decl.property == "container" {
            let (name, kind) = decl.value.split_once('/').unwrap_or((&decl.value, "normal"));
            for (prop, value) in [("container-name", name.trim()), ("container-type", kind.trim())] {
                insert_cascaded_with_scope(entry, prop.into(), value, decl.important, inline, layer, specificity, proximity, (order, 0));
            }
        } else {
            insert_cascaded_with_scope(entry, decl.property.clone(), &decl.value, decl.important,
                inline, layer, specificity, proximity, (order, 0));
        }
    };
    for (order, rule) in css.rules.iter().enumerate() {
        if rule.has_container_query() || !rule.media_applies(width) {
            continue;
        }
        let declarations: Vec<_> = rule.declarations.iter()
            .filter(|decl| is_container_property(&decl.property)).collect();
        if declarations.is_empty() { continue; }
        for arm in &rule.selectors {
            if arm.has_non_base_pseudo || arm.full_selector.is_empty() { continue; }
            for node in index.select(doc, scope_candidate_selector(rule, &arm.full_selector)).nodes() {
                let Some(proximity) = scope_rank(&rule.scopes, doc, index, *node, &arm.full_selector) else { continue; };
                let entry = styles.entry(node.id).or_default();
                for decl in &declarations {
                    store(entry, decl, false, rule.layer_rank, arm.specificity, proximity, order);
                }
            }
        }
    }
    for node in doc.select("[style]").nodes() {
        if let Some(inline) = node.attr("style") {
            for decl in crate::css_ast::parse_inline_style_declarations(&inline) {
                if is_container_property(&decl.property) {
                    store(styles.entry(node.id).or_default(), &decl, true, None, (0, 0, 0), 0, css.rules.len());
                }
            }
        }
    }
    styles
}

fn container_property<'a>(style: Option<&'a CascadeMap>, property: &str) -> Option<&'a str> {
    style?.get(property).map(|(_, value)| value.as_str())
}

fn container_content_width(
    node: dom_query::Node<'_>,
    styles: &std::collections::HashMap<dom_query::NodeId, CascadeMap>,
    viewport_width: f64,
) -> Option<f64> {
    let style = styles.get(&node.id);
    let get = |property| container_property(style, property);
    let absolute = matches!(get("position"), Some("absolute" | "fixed"));
    let mut containing = node.parent().filter(|parent| parent.is_element());
    if absolute {
        while let Some(parent) = containing {
            let declarations = styles.get(&parent.id);
            let positioned = get("position") == Some("absolute")
                && container_property(declarations, "position").is_some_and(|value| value != "static");
            let transformed = container_property(declarations, "transform")
                .is_some_and(|value| value != "none");
            let contained = matches!(
                container_property(declarations, "container-type"), Some("size" | "inline-size")
            );
            if positioned || transformed || contained {
                break;
            }
            containing = parent.parent().filter(|parent| parent.is_element());
        }
    }
    let css_width = ["inline-size", "width"].into_iter().filter_map(|property| style?.get(property))
        .max_by_key(|(priority, _)| priority).map(|(_, value)| value.as_str());
    let percentage_base = || {
        containing.map_or(Some(viewport_width), |parent| {
            let parent_width = container_content_width(parent, styles, viewport_width)?;
            if absolute {
                let parent_style = styles.get(&parent.id);
                Some(parent_width + horizontal_lengths(parent_style, "padding", Some(parent_width))?)
            } else {
                Some(parent_width)
            }
        })
    };
    let length = |value: &str| parse_css_length_px(value, 16.0).or_else(|| {
        let percentage = value.trim().strip_suffix('%')?.parse::<f64>().ok()?;
        Some(percentage_base()? * percentage / 100.0)
    });
    let box_width = match css_width {
        Some(value) if value != "auto" => length(value)?,
        _ => {
            if absolute || matches!(get("display"), Some("inline" | "inline-block" | "inline-flex" | "inline-grid"))
                || containing.is_some_and(|parent| matches!(
                    container_property(styles.get(&parent.id), "display"),
                    Some("flex" | "inline-flex" | "grid" | "inline-grid")
                ))
            {
                return None;
            }
            let base = percentage_base()?;
            let default_margin = if node.has_name("body")
                && get("margin").is_none() && get("margin-left").is_none() && get("margin-right").is_none()
            {
                16.0
            } else {
                0.0
            };
            base - default_margin - horizontal_lengths(style, "margin", Some(base))?
                - horizontal_lengths(style, "padding", Some(base))? - horizontal_border_width(style)?
        }
    };
    let max = get("max-width").filter(|value| *value != "none").and_then(length).unwrap_or(f64::INFINITY);
    let min = get("min-width").filter(|value| *value != "auto").and_then(length).unwrap_or(0.0);
    let border_box = css_width.is_some_and(|value| value != "auto") && get("box-sizing") == Some("border-box");
    let extras = if border_box {
        let padding = if ["padding", "padding-left", "padding-right"].iter().any(|prop| get(prop).is_some()) {
            horizontal_lengths(style, "padding", percentage_base())?
        } else {
            0.0
        };
        padding + horizontal_border_width(style)?
    } else {
        0.0
    };
    Some((box_width.min(max).max(min) - extras).max(0.0))
}

fn horizontal_lengths(style: Option<&CascadeMap>, property: &str, base: Option<f64>) -> Option<f64> {
    let shorthand = container_property(style, property).map(split_css_tokens).unwrap_or_default();
    let horizontal = |side, index| {
        let value = container_property(style, side).or_else(|| {
            shorthand.get(index).or_else(|| shorthand.get(1)).or_else(|| shorthand.first()).copied()
        }).unwrap_or("0");
        if value == "auto" {
            return Some(0.0);
        }
        parse_css_length_px(value, 16.0).or_else(|| {
            Some(value.strip_suffix('%')?.parse::<f64>().ok()? * base? / 100.0)
        })
    };
    Some(horizontal(&format!("{property}-left"), 3)? + horizontal(&format!("{property}-right"), 1)?)
}

fn horizontal_border_width(style: Option<&CascadeMap>) -> Option<f64> {
    let get = |prop| container_property(style, prop);
    let common_width = get("border-width").map(split_css_tokens).unwrap_or_default();
    let side = |name, width, index| {
        if let Some(value) = get(width).or_else(|| {
            common_width.get(index).or_else(|| common_width.get(1)).or_else(|| common_width.first()).copied()
        }) {
            return parse_css_length_px(value, 16.0);
        }
        let Some(border) = get(name).or_else(|| get("border")) else { return Some(0.0); };
        let tokens = split_css_tokens(border);
        if tokens.iter().any(|value| matches!(*value, "none" | "hidden")) {
            return Some(0.0);
        }
        tokens.into_iter().find_map(|value| parse_css_length_px(value, 16.0))
    };
    Some(side("border-left", "border-left-width", 3)? + side("border-right", "border-right-width", 1)?)
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct BrowserContainer {
    pub names: Vec<String>,
    pub width: f64,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct BrowserLayerContainers {
    pub outer: Vec<BrowserContainer>,
    pub child: Option<Vec<BrowserContainer>>,
}

type ContainerMeasurement<'a> = Option<(Uuid, &'a BrowserLayerContainers)>;

fn browser_containers_for_node<'a>(
    node: dom_query::Node<'_>, measurement: ContainerMeasurement<'a>,
) -> Option<&'a [BrowserContainer]> {
    let (id, geometry) = measurement?;
    let owns = |node: dom_query::Node<'_>| {
        node.attr("data-d").or_else(|| node.attr("data-desegnos-id"))
            .and_then(|id| Uuid::parse_str(&id).ok()) == Some(id)
    };
    if owns(node) {
        return Some(&geometry.outer);
    }
    if node.parent().is_some_and(owns)
        && ["button", "a", "input", "select", "textarea"].iter().any(|tag| node.has_name(tag))
    {
        return geometry.child.as_deref();
    }
    None
}

fn matches_container_queries(
    rule: &crate::css_ast::CssRuleEntry,
    node: dom_query::Node<'_>,
    styles: &std::collections::HashMap<dom_query::NodeId, CascadeMap>,
    viewport_width: f64,
    measurement: ContainerMeasurement<'_>,
) -> bool {
    if let Some(containers) = browser_containers_for_node(node, measurement) {
        return rule.container_queries_apply(|name| containers.iter()
            .find(|container| name.is_none_or(|name| container.names.iter().any(|candidate| candidate == name)))
            .map(|container| container.width).filter(|width| width.is_finite() && *width >= 0.0));
    }
    rule.container_queries_apply(|name| {
        let mut ancestor = node.parent();
        while let Some(node) = ancestor {
            ancestor = node.parent();
            let Some(style) = styles.get(&node.id) else { continue; };
            let get = |prop| style.get(prop).map(|(_, value)| value.as_str());
            if !matches!(get("container-type"), Some("inline-size" | "size"))
                || matches!(get("display"), Some("none" | "contents" | "inline"))
                || name.is_some_and(|name| !get("container-name")
                    .is_some_and(|names| names.split_whitespace().any(|part| part == name)))
            {
                continue;
            }
            return container_content_width(node, styles, viewport_width);
        }
        None
    })
}

fn cascade_declarations_from_ast(
    html: &str, css_doc: &crate::css_ast::CssDocument, viewport_width_px: f64, resolve_values: bool,
    propagate_wrapper_styles: bool, priorities: Option<&mut LayerPriorities>,
    vars_out: Option<&mut LayerVars>, measurement: ContainerMeasurement<'_>,
) -> DeclarationsMap {
    cascade_declarations_from_ast_with_typography(html, css_doc, viewport_width_px, resolve_values,
        propagate_wrapper_styles, priorities, vars_out, measurement, None, None)
}

pub(crate) fn detached_play_declarations(code: &crate::SharedPageCode, width: u32) -> DeclarationsMap {
    cascade_declarations_from_ast_with_typography(&code.html, &code.combined_css_ast(), f64::from(width),
        true, true, None, None, None, Some(width), None)
}

#[derive(Debug,Clone)]
pub(crate) struct VectorPaintBinding {
    pub raw:String,
    pub resolved:String,
}
#[derive(Debug,Clone,Default)]
pub(crate) struct VectorPaintContext {
    pub managed_align:bool,
    pub vars:std::collections::BTreeMap<String,String>,
    pub bindings:std::collections::BTreeMap<String,VectorPaintBinding>,
}
pub(crate) type VectorPaintContexts=std::collections::BTreeMap<Uuid,VectorPaintContext>;
const VECTOR_PAINT_DEFAULTS:[(&str,&str);6]=[("stroke","none"),("stroke-width","1"),
    ("stroke-dasharray","none"),("stroke-linecap","butt"),("stroke-linejoin","miter"),("fill","black")];

pub(crate) fn vector_paint_contexts_for_width(code:&crate::SharedPageCode,width:f64)->VectorPaintContexts{
    let mut contexts=VectorPaintContexts::new();
    cascade_declarations_from_ast_with_typography(&code.html,&code.combined_css_ast(),width,
        true,false,None,None,None,None,Some(&mut contexts));
    contexts
}

fn responsive_font_expression(value: &str, unit: &str, parent: Option<&str>, root: Option<&str>) -> Option<String> {
    if value.contains(unit) { return Some(value.to_owned()); }
    if matches!(value, "inherit" | "unset") { return parent.map(str::to_owned); }
    let (scale, base) = if let Some(number) = value.strip_suffix("rem") {
        (number.trim().parse::<f64>().ok()?, root?)
    } else if let Some(number) = value.strip_suffix("em") {
        (number.trim().parse::<f64>().ok()?, parent?)
    } else if let Some(number) = value.strip_suffix('%') {
        (number.trim().parse::<f64>().ok()? / 100.0, parent?)
    } else { return None; };
    scale.is_finite().then(|| format!("calc({scale} * ({base}))"))
}

fn cascade_declarations_from_ast_with_typography(
    html: &str, css_doc: &crate::css_ast::CssDocument, viewport_width_px: f64, resolve_values: bool,
    propagate_wrapper_styles: bool, priorities: Option<&mut LayerPriorities>,
    vars_out: Option<&mut LayerVars>, measurement: ContainerMeasurement<'_>,
    responsive_width: Option<u32>,
    vector_vars_out: Option<&mut VectorPaintContexts>,
) -> DeclarationsMap {
    cascade_declarations_from_ast_with_state(
        html,
        css_doc,
        viewport_width_px,
        resolve_values,
        propagate_wrapper_styles,
        priorities,
        vars_out,
        measurement,
        responsive_width,
        vector_vars_out,
        None,
    )
}

#[expect(clippy::too_many_arguments, reason = "Internal cascade engine with state negation support")]
fn cascade_declarations_from_ast_with_state(
    html: &str, css_doc: &crate::css_ast::CssDocument, viewport_width_px: f64, resolve_values: bool,
    propagate_wrapper_styles: bool, mut priorities: Option<&mut LayerPriorities>,
    mut vars_out: Option<&mut LayerVars>, measurement: ContainerMeasurement<'_>,
    responsive_width: Option<u32>,
    vector_vars_out: Option<&mut VectorPaintContexts>,
    exclude_state: Option<crate::css_ast::InteractionState>,
) -> DeclarationsMap {
    let responsive_unit = responsive_width.map(|width| format!("calc(100cqw / {width})"));
    let width = normalized_viewport_width(viewport_width_px);
    let doc = parse_layout_html_doc(html);
    let resolve_authored_pins = vars_out.is_some() || responsive_width.is_some();

    let mut global_vars: CascadeMap = std::collections::BTreeMap::new();
    for (order, rule) in css_doc.rules.iter().enumerate() {
        if rule.has_container_query() || rule.has_scopes() || !rule.media_applies(width) {
            continue;
        }
        let has_vars = rule
            .declarations
            .iter()
            .any(|decl| decl.property.starts_with("--"));
        if !has_vars {
            continue;
        }
        for arm in &rule.selectors {
            if arm.is_root {
                for (didx, decl) in rule.declarations.iter().enumerate() {
                    if decl.property.starts_with("--") {
                        insert_cascaded(
                            &mut global_vars,
                            decl.property.clone(),
                            &decl.value,
                            decl.important,
                            false,
                            rule.layer_rank,
                            arm.specificity,
                            (order, didx),
                        );
                    }
                }
            }
        }
    }

    let node_uuid = |node: dom_query::Node<'_>| {
        node.attr("data-d")
            .or_else(|| node.attr("data-desegnos-id"))
            .and_then(|id| Uuid::parse_str(&id).ok())
    };
    let wrapper_parent_uuid = |node: dom_query::Node<'_>| {
        if !propagate_wrapper_styles { return None; }
        let parent = node.parent()?;
        let id = node_uuid(parent)?;
        if node.has_name("img") && parent.has_name("picture") {
            return Some(id);
        }
        let elem_children = parent.children().into_iter().filter(|n| n.is_element()).count();
        (elem_children == 1).then_some(id)
    };

    let mut direct_map: std::collections::BTreeMap<Uuid, CascadeMap> =
        std::collections::BTreeMap::new();
    let mut wrapper_map: std::collections::BTreeMap<Uuid, CascadeMap> =
        std::collections::BTreeMap::new();
    let mut node_vars: std::collections::HashMap<dom_query::NodeId, CascadeMap> =
        std::collections::HashMap::new();
    let mut node_inherited: std::collections::HashMap<dom_query::NodeId, CascadeMap> =
        std::collections::HashMap::new();
    let vector_paint=vector_vars_out.is_some();
    let collect_inherited=|prop:&str|is_inherited_prop(prop)||vector_paint&&
        (prop=="all"||VECTOR_PAINT_DEFAULTS.iter().any(|(name,_)|*name==prop));

    let dom_index = doc.as_deref().map(DomSelectorIndex::build);
    let containers = doc.as_deref().zip(dom_index.as_ref())
        .map(|(doc, index)| container_styles(doc, index, css_doc, width)).unwrap_or_default();

    for (order, rule) in css_doc.rules.iter().enumerate() {
        if !rule.media_applies(width) {
            continue;
        }
        let inspector_visual_id = (rule.selectors.len() == 1)
            .then(|| rule.selectors[0].inspector_visual_id)
            .flatten();
        if let Some(id) = inspector_visual_id.filter(|_| !rule.has_container_query() && !rule.has_scopes()) {
            let entry = direct_map.entry(id).or_default();
            for (didx, decl) in rule.declarations.iter().enumerate() {
                insert_cascaded(
                    entry,
                    decl.property.clone(),
                    &decl.value,
                    decl.important,
                    false,
                    rule.layer_rank,
                    (0, 3, 1),
                    (order, didx),
                );
            }
            continue;
        }
        let placement_id = rule
            .selectors
            .iter()
            .filter_map(|arm| arm.placement_id)
            .next()
            .filter(|_| rule.selectors.iter().all(|arm| arm.placement_id.is_some()));
        if let Some(id) = placement_id.filter(|_| !rule.has_container_query() && !rule.has_scopes()) {
            let entry = direct_map.entry(id).or_default();
            let spec = rule
                .selectors
                .iter()
                .map(|arm| arm.specificity)
                .max()
                .unwrap_or((0, 1, 0));
            for (didx, decl) in rule.declarations.iter().enumerate() {
                insert_cascaded(
                    entry,
                    decl.property.clone(),
                    &decl.value,
                    decl.important,
                    false,
                    rule.layer_rank,
                    spec,
                    (order, didx),
                );
            }
            let has_vars = rule
                .declarations
                .iter()
                .any(|decl| decl.property.starts_with("--"));
            let has_inherited = rule
                .declarations
                .iter()
                .any(|decl| collect_inherited(&decl.property));
            if (has_vars || has_inherited)
                && let Some(doc) = &doc
            {
                let sel = format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#);
                for node in doc.select(&sel).nodes() {
                    if is_model_slot(node) {
                        continue;
                    }
                    for (didx, decl) in rule.declarations.iter().enumerate() {
                        if decl.property.starts_with("--") {
                            insert_cascaded(
                                node_vars.entry(node.id).or_default(),
                                decl.property.clone(),
                                &decl.value,
                                decl.important,
                                false,
                                rule.layer_rank,
                                spec,
                                (order, didx),
                            );
                        } else if collect_inherited(&decl.property) {
                            insert_cascaded(
                                node_inherited.entry(node.id).or_default(),
                                decl.property.clone(),
                                &decl.value,
                                decl.important,
                                false,
                                rule.layer_rank,
                                spec,
                                (order, didx),
                            );
                        }
                    }
                }
            }
            continue;
        }
        let (Some(doc), Some(dom_index)) = (&doc, &dom_index) else {
            continue;
        };
        let has_vars = rule
            .declarations
            .iter()
            .any(|decl| decl.property.starts_with("--"));
        let has_inherited = rule
            .declarations
            .iter()
            .any(|decl| collect_inherited(&decl.property));
        let mut matched_ids: std::collections::BTreeMap<Uuid, ((u32, u32, u32), usize)> =
            std::collections::BTreeMap::new();
        let mut wrapper_ids: std::collections::BTreeMap<Uuid, ((u32, u32, u32), usize)> =
            std::collections::BTreeMap::new();
        for arm in &rule.selectors {
            if arm.full_selector.is_empty()
                || arm.has_non_base_pseudo
                || exclude_state.is_some_and(|st| arm.negated_states.contains(&st))
            {
                continue;
            }
            let spec = arm.specificity;
            let raw_sel = if arm.negated_states.is_empty() && arm.base_selector == arm.full_selector
            {
                arm.full_selector.as_str()
            } else {
                arm.base_selector.as_str()
            };
            let matches = dom_index.select(doc, scope_candidate_selector(rule, raw_sel));
            for node in matches.nodes() {
                if is_model_slot(node) || !matches_container_queries(rule, *node, &containers, width, measurement) {
                    continue;
                }
                let Some(proximity) = scope_rank(&rule.scopes, doc, dom_index, *node, &arm.full_selector) else { continue; };
                if has_vars {
                    let vars_entry = node_vars.entry(node.id).or_default();
                    for (didx, decl) in rule.declarations.iter().enumerate() {
                        if decl.property.starts_with("--") {
                            insert_cascaded_with_scope(
                                vars_entry,
                                decl.property.clone(),
                                &decl.value,
                                decl.important,
                                false,
                                rule.layer_rank,
                                spec,
                                proximity,
                                (order, didx),
                            );
                        }
                    }
                }
                if has_inherited {
                    let inh_entry = node_inherited.entry(node.id).or_default();
                    for (didx, decl) in rule.declarations.iter().enumerate() {
                        if collect_inherited(&decl.property) {
                            insert_cascaded_with_scope(
                                inh_entry,
                                decl.property.clone(),
                                &decl.value,
                                decl.important,
                                false,
                                rule.layer_rank,
                                spec,
                                proximity,
                                (order, didx),
                            );
                        }
                    }
                }
                if let Some(id) = node_uuid(*node) {
                    matched_ids
                        .entry(id)
                        .and_modify(|best| *best = (*best).max((spec, proximity)))
                        .or_insert((spec, proximity));
                } else if let Some(parent_id) = wrapper_parent_uuid(*node) {
                    wrapper_ids
                        .entry(parent_id)
                        .and_modify(|best| *best = (*best).max((spec, proximity)))
                        .or_insert((spec, proximity));
                }
            }
        }
        for (id, (spec, proximity)) in matched_ids {
            let entry = direct_map.entry(id).or_default();
            for (didx, decl) in rule.declarations.iter().enumerate() {
                insert_cascaded_with_scope(
                    entry,
                    decl.property.clone(),
                    &decl.value,
                    decl.important,
                    false,
                    rule.layer_rank,
                    spec,
                    proximity,
                    (order, didx),
                );
            }
        }
        for (id, (spec, proximity)) in wrapper_ids {
            let entry = wrapper_map.entry(id).or_default();
            for (didx, decl) in rule.declarations.iter().enumerate() {
                if is_wrapper_propagated_property(&decl.property) {
                    insert_cascaded_with_scope(
                        entry,
                        decl.property.clone(),
                        &decl.value,
                        decl.important,
                        false,
                        rule.layer_rank,
                        spec,
                        proximity,
                        (order, didx),
                    );
                }
            }
        }
    }

    let inline_order = css_doc.rules.len();
    let mut id_to_node: std::collections::BTreeMap<Uuid, dom_query::NodeId> =
        std::collections::BTreeMap::new();
    if let Some(doc) = &doc {
        for node in doc.select("[style]").nodes() {
            if is_model_slot(node) {
                continue;
            }
            let Some(inline) = node.attr("style") else {
                continue;
            };
            let parsed = crate::css_ast::parse_inline_style_declarations(&inline);
            for (didx, decl) in parsed.iter().enumerate() {
                if decl.property.starts_with("--") {
                    let vars_entry = node_vars.entry(node.id).or_default();
                    insert_cascaded(
                        vars_entry,
                        decl.property.clone(),
                        &decl.value,
                        decl.important,
                        true,
                        None,
                        (0, 0, 0),
                        (inline_order, didx),
                    );
                } else if collect_inherited(&decl.property) {
                    let inh_entry = node_inherited.entry(node.id).or_default();
                    insert_cascaded(
                        inh_entry,
                        decl.property.clone(),
                        &decl.value,
                        decl.important,
                        true,
                        None,
                        (0, 0, 0),
                        (inline_order, didx),
                    );
                }
            }
            if let Some(id) = node_uuid(*node) {
                let entry = direct_map.entry(id).or_default();
                for (didx, decl) in parsed.iter().enumerate() {
                    insert_cascaded(
                        entry,
                        decl.property.clone(),
                        &decl.value,
                        decl.important,
                        true,
                        None,
                        (0, 0, 0),
                        (inline_order, didx),
                    );
                }
            } else if let Some(parent_id) = wrapper_parent_uuid(*node) {
                let entry = wrapper_map.entry(parent_id).or_default();
                for (didx, decl) in parsed.iter().enumerate() {
                    if is_wrapper_propagated_property(&decl.property) {
                        insert_cascaded(
                            entry,
                            decl.property.clone(),
                            &decl.value,
                            decl.important,
                            true,
                            None,
                            (0, 0, 0),
                            (inline_order, didx),
                        );
                    }
                }
            }
        }
        for node in doc.select("[data-d],[data-desegnos-id]").nodes() {
            if is_model_slot(node) {
                continue;
            }
            if let Some(id) = node_uuid(*node) {
                id_to_node.entry(id).or_insert(node.id);
            }
        }
    }

    if let Some(out)=vector_vars_out && let Some(doc)=&doc {
        for (&id,&owner_node) in &id_to_node {
            let Some(owner)=doc.tree.get(&owner_node)else{continue;};
            let path=if owner.node_name().as_deref()==Some("svg")&&owner.attr("data-d-icon").is_some_and(|value|value.starts_with("lucide:")){Some(owner)}
                else{crate::document_vector::pen_svg(owner).and_then(crate::document_vector::pen_path)};
            let Some(path)=path else{continue;};
            let mut context=global_vars.iter().map(|(k,(_,v))|(k.clone(),v.clone())).collect::<std::collections::BTreeMap<_,_>>();
            let mut chain=vec![path.id];
            chain.extend(path.ancestors_it(None).map(|n|n.id));
            let mut bindings=VECTOR_PAINT_DEFAULTS.iter().map(|(prop,initial)|((*prop).to_string(),VectorPaintBinding{raw:(*initial).into(),resolved:(*initial).into()})).collect::<std::collections::BTreeMap<_,_>>();
            let mut color="black".to_owned();
            for node_id in chain.into_iter().rev(){
                if let Some(vars)=node_vars.get(&node_id){
                    for (key,(_,value)) in vars{
                        match value.trim().to_ascii_lowercase().as_str() {
                            "inherit" | "unset" => {}
                            "initial" => { context.remove(key); }
                            _ => { context.insert(key.clone(),value.clone()); }
                        }
                    }
                    let resolved=vars.keys().filter_map(|key|Some((key.clone(),resolve_css_vars(context.get(key)?,&context)))).collect::<Vec<_>>();
                    context.extend(resolved);
                }
                let declarations=node_inherited.get(&node_id);
                let node=doc.tree.get(&node_id);
                let in_svg=node.as_ref().is_some_and(|n|matches!(n.node_name().as_deref(),Some("svg"|"g"|"path"|"line"|"a")));
                let color_raw=declarations.and_then(|v|v.get("color")).map(|(_,v)|v.clone())
                    .or_else(||node.as_ref().filter(|_|in_svg).and_then(|n|n.attr("color")).map(|v|v.to_string()));
                if let Some(value)=color_raw {
                    let value=resolve_css_vars(&value,&context);
                    match value.to_ascii_lowercase().as_str(){"inherit"|"unset"|"currentcolor"=>{},"initial"=>color="black".into(),_=>color=value}
                }
                for (prop,initial) in VECTOR_PAINT_DEFAULTS {
                    let direct=declarations.and_then(|v|v.get(prop));
                    let all=declarations.and_then(|v|v.get("all")).filter(|(priority,_)|direct.is_none_or(|(other,_)|priority>=other));
                    let raw=all.or(direct).map(|(_,value)|value.clone()).or_else(||node.as_ref().filter(|_|in_svg).and_then(|n|n.attr(prop)).map(|v|v.to_string()));
                    let Some(raw)=raw else{continue};
                    let value=resolve_css_vars(&raw,&context);
                    match value.trim().to_ascii_lowercase().as_str(){
                        "inherit"|"unset"=>{},
                        "initial"=>{bindings.insert(prop.into(),VectorPaintBinding{raw,resolved:initial.into()});},
                        _=>{bindings.insert(prop.into(),VectorPaintBinding{raw,resolved:value});}
                    }
                }
            }
            context.insert("color".into(),color.clone());
            for binding in bindings.values_mut(){if binding.resolved.eq_ignore_ascii_case("currentcolor"){binding.resolved=color.clone();}}
            out.insert(id,VectorPaintContext{managed_align:path.has_attr("data-d-stroke-align"),vars:context,bindings});
        }
        return DeclarationsMap::new();
    }
    for direct in direct_map.values_mut() {
        if let Some((all_prio, all_val)) = direct.get("all").cloned() {
            let v = all_val.trim();
            if v.eq_ignore_ascii_case("unset") || v.eq_ignore_ascii_case("initial") {
                direct.retain(|prop, (prio, _)| {
                    prop == "all" || prop.starts_with("--") || *prio > all_prio
                });
            }
        }
    }

    let mut all_ids: std::collections::BTreeSet<Uuid> = direct_map.keys().copied().collect();
    all_ids.extend(wrapper_map.keys().copied());
    all_ids.extend(id_to_node.keys().copied());

    let mut map: DeclarationsMap = std::collections::BTreeMap::new();
    for id in all_ids {
        let mut merged = std::collections::BTreeMap::new();
        let mut ranked = priorities.as_deref_mut().map(|map| map.entry(id).or_default());
        if let Some(direct) = direct_map.get(&id) {
            for (prop, (priority, val)) in direct {
                merged.insert(prop.clone(), val.clone());
                if let Some(ranked) = &mut ranked { ranked.insert(prop.clone(), *priority); }
            }
        }
        if let Some(wrapped) = wrapper_map.get(&id) {
            for (prop, (priority, val)) in wrapped {
                merged.entry(prop.clone()).or_insert_with(|| val.clone());
                if let Some(ranked) = &mut ranked { ranked.entry(prop.clone()).or_insert(*priority); }
            }
        }
        let skip_inherit = direct_map
            .get(&id)
            .and_then(|m| m.get("all"))
            .is_some_and(|(_, v)| v.trim().eq_ignore_ascii_case("initial"));
        let mut local_vars = global_vars.iter()
            .map(|(key, (_, value))| (key.clone(), value.clone()))
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut inherited = std::collections::BTreeMap::new();
        if let Some(doc) = &doc
            && let Some(&target_node_id) = id_to_node.get(&id)
        {
            let mut chain = Vec::new();
            let mut current = doc.tree.get(&target_node_id);
            while let Some(node) = current {
                chain.push(node.id);
                current = node.parent();
            }
            let mut font_size = 16.0;
            let mut root_font_size = 16.0;
            let mut responsive_font: Option<String> = None;
            let mut responsive_root: Option<String> = None;
            for node_id in chain.into_iter().rev() {
                if let Some(vars) = node_vars.get(&node_id) {
                    for (prop, (_, value)) in vars {
                        match value.trim().to_ascii_lowercase().as_str() {
                            "inherit" | "unset" => {}
                            "initial" => {
                                local_vars.remove(prop);
                            }
                            _ => {
                                local_vars.insert(prop.clone(), value.clone());
                            }
                        }
                    }
                    if resolve_values {
                        let resolved_vars = vars.keys().filter_map(|prop| {
                            let value = resolve_css_vars(local_vars.get(prop)?, &local_vars);
                            Some((prop.clone(), value))
                        }).collect::<Vec<_>>();
                        local_vars.extend(resolved_vars);
                    }
                }
                if !resolve_values {
                    if node_id != target_node_id && let Some(values) = node_inherited.get(&node_id) {
                        inherited.extend(values.iter().map(|(prop, (_, value))| (prop.clone(), value.clone())));
                    }
                    continue;
                }
                let values = if node_id == target_node_id {
                    direct_map.get(&id)
                } else {
                    node_inherited.get(&node_id)
                };
                let Some(values) = values else { continue; };
                let shorthand = values.get("font");
                let size = values.get("font-size").filter(|(priority, _)| {
                    shorthand.is_none_or(|(sh_priority, _)| priority >= sh_priority)
                }).map(|(_, value)| resolve_css_vars(value, &local_vars)).or_else(|| {
                    let (_, value) = shorthand?;
                    let value = resolve_css_vars(value, &local_vars);
                    split_css_tokens(&value).into_iter().map(|token| token.split('/').next().unwrap_or(token))
                        .find(|token| font_length(token, font_size, root_font_size).is_some())
                        .map(str::to_owned)
                });
                if let Some(px) = size.as_deref().and_then(|value| match value {
                    "inherit" | "unset" => Some(font_size),
                    "initial" | "medium" => Some(16.0),
                    _ => font_length(value, font_size, root_font_size),
                }) {
                    font_size = px;
                    responsive_font = responsive_unit.as_deref().and_then(|unit|
                        responsive_font_expression(size.as_deref()?, unit,
                            responsive_font.as_deref(), responsive_root.as_deref()));
                    if doc.tree.get(&node_id).is_some_and(|node| node.has_name("html")) {
                        root_font_size = px;
                        responsive_root = responsive_font.clone();
                    }
                    let computed = responsive_font.clone().unwrap_or_else(|| format!("{px}px"));
                    if node_id == target_node_id {
                        if values.contains_key("font-size") {
                            merged.insert("font-size".into(), computed);
                        }
                    } else {
                        inherited.insert("font-size".into(), computed);
                    }
                }
                for (prop, (_, value)) in values {
                    if !is_inherited_prop(prop) || prop == "font-size" || prop == "line-height" {
                        continue;
                    }
                    if matches!(value.as_str(), "inherit" | "unset")
                        || (prop == "color" && value.eq_ignore_ascii_case("currentcolor"))
                    {
                        if node_id == target_node_id {
                            merged.remove(prop);
                        }
                    } else if node_id != target_node_id {
                        let computed = if parse_colour_var(value).is_none_or(|pin| {
                            resolve_authored_pins && local_vars.contains_key(&format!("--colour-{pin}"))
                        }) {
                            resolve_css_vars(value, &local_vars)
                        } else {
                            value.clone()
                        };
                        inherited.insert(prop.clone(), computed);
                    }
                }
                if let Some((priority, value)) = values.get("line-height")
                    && shorthand.is_none_or(|(sh_priority, _)| priority >= sh_priority)
                {
                    let value = resolve_css_vars(value, &local_vars);
                    let value = if responsive_width.is_some() && matches!(value.as_str(), "inherit" | "unset") {
                        inherited.get("line-height").cloned().unwrap_or_else(|| "normal".into())
                    } else {
                        let expression = responsive_unit.as_deref().and_then(|unit|
                            responsive_font_expression(&value, unit, responsive_font.as_deref(), responsive_root.as_deref()));
                        expression.unwrap_or_else(|| font_length(&value, font_size, root_font_size)
                            .map_or(value, |px| format!("{px}px")))
                    };
                    if node_id == target_node_id {
                        merged.insert("line-height".into(), value);
                    } else {
                        inherited.insert("line-height".into(), value);
                    }
                }
            }
        }
        if !skip_inherit {
            for (prop, value) in inherited {
                merged.entry(prop).or_insert(value);
            }
        }
        if !resolve_values {
            map.insert(id, merged);
            continue;
        }
        for (prop, value) in &merged {
            if prop.starts_with("--") && !local_vars.contains_key(prop) {
                local_vars.insert(prop.clone(), value.clone());
            }
        }
        for val in merged.values_mut() {
            if has_css_var_function(val) && parse_colour_var(val).is_none_or(|pin| {
                resolve_authored_pins && local_vars.contains_key(&format!("--colour-{pin}"))
            }) {
                *val = resolve_css_vars(val, &local_vars);
            }
        }
        if let Some(out) = &mut vars_out {
            out.insert(id, local_vars);
        }
        map.insert(id, merged);
    }
    map
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResolvedBorderSide {
    pub width: Option<f64>,
    pub style: Option<String>,
    pub color: Option<Option<String>>,
    pub color_var: Option<Uuid>,
    pub explicitly_cleared: bool,
}

impl ResolvedBorderSide {
    pub fn is_active(&self) -> bool {
        if self.explicitly_cleared && self.width.unwrap_or(0.0) <= 0.0 {
            return false;
        }
        if self
            .style
            .as_deref()
            .is_some_and(|s| matches!(s, "none" | "hidden"))
        {
            return false;
        }
        if self.width.is_some_and(|w| w <= 0.0) {
            return false;
        }
        self.width.is_some()
            || self.style.is_some()
            || self.color.is_some()
            || self.color_var.is_some()
    }
}

pub(crate) fn is_css_border_style_keyword(lower: &str) -> bool {
    matches!(
        lower,
        "none"
            | "hidden"
            | "solid"
            | "dashed"
            | "dotted"
            | "double"
            | "groove"
            | "ridge"
            | "inset"
            | "outset"
    )
}

pub(crate) fn parse_css_border_width_token(token: &str) -> Option<f64> {
    let clean = strip_important(token).trim();
    match clean.to_ascii_lowercase().as_str() {
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        _ => parse_css_length_px(clean, 16.0).filter(|w| *w >= 0.0),
    }
}

pub(crate) fn expand_box_four_values<'a>(raw: &'a str) -> Option<[&'a str; 4]> {
    let tokens = split_css_tokens(strip_important(raw).trim());
    match tokens.as_slice() {
        [a] => Some([*a, *a, *a, *a]),
        [tb, lr] => Some([*tb, *lr, *tb, *lr]),
        [t, lr, b] => Some([*t, *lr, *b, *lr]),
        [t, r, b, l, ..] => Some([*t, *r, *b, *l]),
        [] => None,
    }
}

fn parse_css_border_shorthand_value(raw: &str) -> ResolvedBorderSide {
    let trimmed = strip_important(raw).trim();
    if trimmed.eq_ignore_ascii_case("none") || trimmed == "0" {
        return ResolvedBorderSide {
            width: Some(0.0),
            style: Some("none".into()),
            color: Some(None),
            color_var: None,
            explicitly_cleared: true,
        };
    }
    let mut parsed = ResolvedBorderSide::default();
    for token in split_css_tokens(trimmed) {
        let lower = token.to_ascii_lowercase();
        if is_css_border_style_keyword(&lower) {
            parsed.explicitly_cleared = matches!(lower.as_str(), "none" | "hidden");
            parsed.style = Some(lower);
        } else if let Some(w) = parse_css_border_width_token(token) {
            parsed.width = Some(w);
        } else if let Some(id) = parse_colour_var(token) {
            parsed.color_var = Some(id);
            parsed.color = None;
        } else if let Some(color) = parse_css_color(token) {
            parsed.color = Some(color);
            parsed.color_var = None;
        }
    }
    if parsed.width == Some(0.0) {
        parsed.explicitly_cleared = true;
    }
    parsed
}

const BORDER_STYLE_KEYS: [&str; 16] = [
    "border",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "border-width",
    "border-top-width",
    "border-right-width",
    "border-bottom-width",
    "border-left-width",
    "border-style",
    "border-top-style",
    "border-right-style",
    "border-bottom-style",
    "border-left-style",
    "border-color",
];

const BORDER_COLOR_SIDE_KEYS: [&str; 4] = [
    "border-top-color",
    "border-right-color",
    "border-bottom-color",
    "border-left-color",
];

fn border_key_specificity_rank(key: &str) -> u8 {
    match key {
        "border" => 0,
        "border-top" | "border-right" | "border-bottom" | "border-left" => 1,
        "border-width" | "border-style" | "border-color" => 2,
        _ => 3,
    }
}

fn has_mixed_shorthand_and_longhand(
    decls: &std::collections::BTreeMap<String, String>,
) -> bool {
    if decls.contains_key("background")
        && (decls.contains_key("background-color") || decls.contains_key("background-image"))
    {
        return true;
    }
    let mut border_keys = 0usize;
    let mut has_shorthand = false;
    for key in BORDER_STYLE_KEYS.into_iter().chain(BORDER_COLOR_SIDE_KEYS) {
        if decls.contains_key(key) {
            border_keys += 1;
            if border_key_specificity_rank(key) <= 1 {
                has_shorthand = true;
            }
            if border_keys >= 2 && has_shorthand {
                return true;
            }
        }
    }
    false
}

fn apply_border_key_to_sides(sides: &mut [ResolvedBorderSide; 4], key: &str, raw: &str) {
    match key {
        "border" => {
            let base = parse_css_border_shorthand_value(raw);
            *sides = [base.clone(), base.clone(), base.clone(), base];
        }
        "border-top" => sides[0] = parse_css_border_shorthand_value(raw),
        "border-right" => sides[1] = parse_css_border_shorthand_value(raw),
        "border-bottom" => sides[2] = parse_css_border_shorthand_value(raw),
        "border-left" => sides[3] = parse_css_border_shorthand_value(raw),
        "border-width" => {
            if let Some(vals) = expand_box_four_values(raw) {
                for (idx, tok) in vals.into_iter().enumerate() {
                    if let Some(w) = parse_css_border_width_token(tok) {
                        sides[idx].width = Some(w);
                        if w > 0.0 {
                            sides[idx].explicitly_cleared = false;
                        } else {
                            sides[idx].explicitly_cleared = true;
                        }
                    }
                }
            }
        }
        "border-style" => {
            if let Some(vals) = expand_box_four_values(raw) {
                for (idx, tok) in vals.into_iter().enumerate() {
                    let lower = tok.trim().to_ascii_lowercase();
                    if is_css_border_style_keyword(&lower) {
                        sides[idx].explicitly_cleared = matches!(lower.as_str(), "none" | "hidden");
                        sides[idx].style = Some(lower);
                    }
                }
            }
        }
        "border-color" => {
            if let Some(vals) = expand_box_four_values(raw) {
                for (idx, tok) in vals.into_iter().enumerate() {
                    if let Some(id) = parse_colour_var(tok) {
                        sides[idx].color_var = Some(id);
                        sides[idx].color = None;
                    } else if let Some(color) = parse_css_color(tok) {
                        sides[idx].color = Some(color);
                        sides[idx].color_var = None;
                    }
                }
            }
        }
        _ => {
            for (idx, side) in ["top", "right", "bottom", "left"].into_iter().enumerate() {
                if key == format!("border-{side}-width") {
                    if let Some(first) = split_css_tokens(strip_important(raw).trim())
                        .into_iter()
                        .next()
                        && let Some(w) = parse_css_border_width_token(first)
                    {
                        sides[idx].width = Some(w);
                        sides[idx].explicitly_cleared = w <= 0.0;
                    }
                    return;
                }
                if key == format!("border-{side}-style") {
                    if let Some(first) = split_css_tokens(strip_important(raw).trim())
                        .into_iter()
                        .next()
                    {
                        let lower = first.to_ascii_lowercase();
                        if is_css_border_style_keyword(&lower) {
                            sides[idx].explicitly_cleared =
                                matches!(lower.as_str(), "none" | "hidden");
                            sides[idx].style = Some(lower);
                        }
                    }
                    return;
                }
                if key == format!("border-{side}-color") {
                    let trimmed = strip_important(raw).trim();
                    if let Some(id) = parse_colour_var(trimmed) {
                        sides[idx].color_var = Some(id);
                        sides[idx].color = None;
                    } else if let Some(color) = parse_css_color(trimmed) {
                        sides[idx].color = Some(color);
                        sides[idx].color_var = None;
                    }
                    return;
                }
            }
        }
    }
}

pub(crate) fn resolve_border_sides_with_priorities(
    decls: &std::collections::BTreeMap<String, String>,
    priorities: Option<&std::collections::BTreeMap<String, CascadePriority>>,
) -> [ResolvedBorderSide; 4] {
    let mut keys: Vec<&str> = BORDER_STYLE_KEYS
        .into_iter()
        .chain(BORDER_COLOR_SIDE_KEYS)
        .filter(|key| decls.contains_key(*key))
        .collect();
    if let Some(prios) = priorities {
        keys.sort_by_key(|key| (prios.get(*key).copied(), border_key_specificity_rank(key)));
    } else {
        keys.sort_by_key(|key| border_key_specificity_rank(key));
    }
    let mut sides: [ResolvedBorderSide; 4] = Default::default();
    for key in keys {
        if let Some(raw) = decls.get(key) {
            apply_border_key_to_sides(&mut sides, key, raw);
        }
    }
    sides
}

pub fn resolve_border_sides_from_decls(
    decls: &std::collections::BTreeMap<String, String>,
) -> [ResolvedBorderSide; 4] {
    resolve_border_sides_with_priorities(decls, None)
}

pub fn resolve_border_sides_from_cascade(
    lens: &crate::CascadeLens<'_>,
    id: Uuid,
) -> [ResolvedBorderSide; 4] {
    let (decls, priorities) = lens.declarations_with_priorities(id);
    let mut map = std::collections::BTreeMap::new();
    for key in BORDER_STYLE_KEYS.into_iter().chain(BORDER_COLOR_SIDE_KEYS) {
        if let Some(decl) = decls.get(key) {
            let value = if decl.raw_value.trim().starts_with("var(--colour-") {
                decl.raw_value.clone()
            } else {
                decl.resolved_value.clone()
            };
            map.insert(key.to_owned(), value);
        }
    }
    resolve_border_sides_with_priorities(&map, Some(&priorities))
}

pub fn classify_border_line_style(
    sides: &[ResolvedBorderSide; 4],
) -> Option<crate::BoxBorderLineStyle> {
    let active_styles: Vec<&str> = sides
        .iter()
        .filter(|s| s.is_active())
        .filter_map(|s| s.style.as_deref())
        .collect();
    let &first = active_styles.first()?;
    if active_styles.iter().all(|s| *s == first) {
        Some(
            crate::StrokeStyle::parse(first)
                .map(crate::BoxBorderLineStyle::Uniform)
                .unwrap_or_else(|| crate::BoxBorderLineStyle::Authored(first.to_owned())),
        )
    } else {
        Some(crate::BoxBorderLineStyle::Mixed)
    }
}

pub fn classify_border_line_style_from_decls(
    decls: &std::collections::BTreeMap<String, String>,
) -> Option<crate::BoxBorderLineStyle> {
    let sides = resolve_border_sides_from_decls(decls);
    classify_border_line_style(&sides)
}

pub fn classify_border_sides_from_decls(
    decls: &std::collections::BTreeMap<String, String>,
) -> Option<crate::StrokeSides> {
    let sides = resolve_border_sides_from_decls(decls);
    let measured = crate::StrokeSides {
        top: sides[0].is_active(),
        right: sides[1].is_active(),
        bottom: sides[2].is_active(),
        left: sides[3].is_active(),
    };
    measured.any().then_some(measured)
}

pub(crate) fn parse_colour_var(raw: &str) -> Option<Uuid> {
    let trimmed = raw.trim();
    if !trimmed.get(..4)?.eq_ignore_ascii_case("var(") { return None; }
    let inner = trimmed.get(4..)?.strip_suffix(')')?;
    let name = inner.split(',').next()?.trim();
    let id_str = name.strip_prefix("--colour-")?;
    Uuid::parse_str(id_str.trim()).ok()
}

pub(crate) fn apply_css_style_changes(
    old_decls: Option<&std::collections::BTreeMap<String, String>>,
    new_decls: &std::collections::BTreeMap<String, String>,
    style: &mut crate::ElementStyle,
    rect: Option<crate::Rect>,
) {
    apply_css_style_changes_with_priorities(old_decls, new_decls, None, style, rect);
}

pub(crate) fn apply_css_style_changes_with_priorities(
    old_decls: Option<&std::collections::BTreeMap<String, String>>,
    new_decls: &std::collections::BTreeMap<String, String>,
    priorities: Option<&std::collections::BTreeMap<String, CascadePriority>>,
    style: &mut crate::ElementStyle,
    rect: Option<crate::Rect>,
) {
    let changed = |key: &str| -> Option<&str> {
        let next = new_decls.get(key)?;
        if old_decls.and_then(|m| m.get(key)) == Some(next) {
            None
        } else {
            Some(next.as_str())
        }
    };
    let clip_raw = changed("background-clip").or_else(|| changed("-webkit-background-clip"));
    let clip_layers: Vec<String> = clip_raw
        .map(|v| {
            crate::css_ast::split_top_level_commas(v)
                .into_iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let has_any_text_clip = clip_layers.iter().any(|c| c == "text");
    let all_text_clip = !clip_layers.is_empty() && clip_layers.iter().all(|c| c == "text");
    let bg_color_source = || -> Option<(&str, bool)> {
        let bc = changed("background-color");
        let bg = changed("background");
        match (bc, bg) {
            (Some(c), Some(s)) => {
                let bg_wins = priorities.is_some_and(|p| {
                    matches!(
                        (p.get("background"), p.get("background-color")),
                        (Some(sp), Some(cp)) if sp > cp
                    )
                });
                if bg_wins { Some((s, true)) } else { Some((c, false)) }
            }
            (Some(c), None) => Some((c, false)),
            (None, Some(s)) => Some((s, true)),
            (None, None) => None,
        }
    };
    let bg_img_raw = {
        let bi = changed("background-image");
        let bg = changed("background");
        match (bi, bg) {
            (Some(i), Some(s)) => {
                let bg_wins = priorities.is_some_and(|p| {
                    matches!(
                        (p.get("background"), p.get("background-image")),
                        (Some(sp), Some(ip)) if sp > ip
                    )
                });
                if bg_wins { Some(s) } else { Some(i) }
            }
            (Some(i), None) => Some(i),
            (None, Some(s)) => Some(s),
            (None, None) => None,
        }
    };
    let is_transparent_placeholder = |layer: &str| {
        let compact: String = layer.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        if compact.eq_ignore_ascii_case("linear-gradient(transparent,transparent)") {
            return true;
        }
        crate::elements::CssGradient::parse(layer).is_some_and(|g| {
            !g.stops.is_empty()
                && g.stops.iter().all(|s| {
                    let c = s.color.trim();
                    c.eq_ignore_ascii_case("transparent")
                        || (c.starts_with('#') && c.len() == 9 && c.ends_with("00"))
                        || c.eq_ignore_ascii_case("rgba(0,0,0,0)")
                        || c.eq_ignore_ascii_case("rgba(0, 0, 0, 0)")
                })
        })
    };
    if has_any_text_clip && let Some(raw_img) = bg_img_raw {
        let img_layers = crate::css_ast::split_top_level_commas(raw_img);
        let mut text_grad: Option<String> = None;
        let mut box_grad: Option<String> = None;
        for (i, layer) in img_layers.iter().enumerate() {
            let clip_for_layer = clip_layers
                .get(i % clip_layers.len())
                .map(String::as_str)
                .unwrap_or("border-box");
            if clip_for_layer == "text" {
                if text_grad.is_none() {
                    text_grad = extract_background_gradient(layer);
                }
            } else if box_grad.is_none() && !is_transparent_placeholder(layer) {
                box_grad = extract_background_gradient(layer);
            }
        }
        if let Some(grad) = text_grad {
            style.text_style.color = grad;
            style.references.text_colour = None;
            if all_text_clip {
                style.fill = None;
                style.references.fill = None;
            } else if let Some(bg) = box_grad {
                style.fill = Some(bg);
                style.references.fill = None;
            } else if let Some((raw, is_shorthand)) = bg_color_source() {
                if let Some(id) = parse_colour_var(raw) {
                    style.references.fill = Some(id);
                } else if let Some(parsed) = if is_shorthand {
                    extract_background_shorthand_color(raw).or_else(|| extract_background_color(raw))
                } else {
                    extract_background_color(raw)
                } {
                    style.fill = parsed;
                    style.references.fill = None;
                }
            }
        }
    } else if let Some(grad) = bg_img_raw
        .filter(|raw| {
            !crate::elements::is_css_dot_pattern(raw)
                && crate::css_ast::split_top_level_commas(raw).len() <= 1
        })
        .and_then(extract_background_gradient)
    {
        style.fill = Some(grad);
        style.references.fill = None;
    } else if let Some((raw, is_shorthand)) = bg_color_source() {
        if let Some(id) = parse_colour_var(raw) {
            style.references.fill = Some(id);
        } else if let Some(parsed) = if is_shorthand {
            extract_background_shorthand_color(raw).or_else(|| extract_background_color(raw))
        } else {
            extract_background_color(raw)
        } {
            style.fill = parsed;
            style.references.fill = None;
        }
    }
    if let Some(raw) = changed("color") {
        let is_transparent_color = |val: &str| {
            let t = strip_important(val).trim();
            t.eq_ignore_ascii_case("transparent")
                || crate::Rgba::parse(t).is_some_and(|c| c.a <= 0.001)
                || parse_css_color(t)
                    .flatten()
                    .and_then(|hex| crate::Rgba::parse(&hex))
                    .is_some_and(|c| c.a <= 0.001)
        };
        let webkit_fill_transparent = new_decls
            .get("-webkit-text-fill-color")
            .is_some_and(|v| is_transparent_color(v));
        let keep_gradient_text = has_any_text_clip
            && style.text_style.color.to_ascii_lowercase().contains("gradient(")
            && (is_transparent_color(raw) || webkit_fill_transparent);
        if !keep_gradient_text {
            if let Some(id) = parse_colour_var(raw) {
                style.references.text_colour = Some(id);
            } else if let Some(Some(hex)) = parse_css_color(raw) {
                style.text_style.color = hex;
                style.references.text_colour = None;
            }
        }
    }
    if let Some(raw) = changed("opacity") {
        let parsed = if let Some(pct) = raw.strip_suffix('%') {
            pct.trim().parse::<f64>().ok().map(|v| v / 100.0)
        } else {
            raw.parse::<f64>().ok()
        };
        if let Some(v) = parsed.filter(|v| v.is_finite()) {
            style.opacity = v.clamp(0.0, 1.0);
        }
    }
    let radius_pct_base = rect
        .map(|r| r.width.min(r.height))
        .filter(|d| d.is_finite() && *d > 0.0)
        .or_else(|| {
            let w = new_decls
                .get("width")
                .and_then(|v| parse_css_length_px(v, 16.0))
                .filter(|v| *v > 0.0);
            let h = new_decls
                .get("height")
                .and_then(|v| parse_css_length_px(v, 16.0))
                .filter(|v| *v > 0.0);
            match (w, h) {
                (Some(w), Some(h)) => Some(w.min(h)),
                (Some(d), None) | (None, Some(d)) => Some(d),
                (None, None) => None,
            }
        })
        .unwrap_or(100.0);
    if let Some(raw) = changed("border-radius")
        && let Some(first) = split_css_tokens(raw.split('/').next().unwrap_or(raw))
            .into_iter()
            .next()
        && let Some(r) =
            parse_css_length_px_with_pct(first, 16.0, radius_pct_base).filter(|r| *r >= 0.0)
    {
        style.radius = r;
    }
    let border_changed = BORDER_STYLE_KEYS
        .into_iter()
        .chain(BORDER_COLOR_SIDE_KEYS)
        .any(|key| changed(key).is_some());
    if border_changed {
        let sides = resolve_border_sides_with_priorities(new_decls, priorities);
        let active: [bool; 4] = [
            sides[0].is_active(),
            sides[1].is_active(),
            sides[2].is_active(),
            sides[3].is_active(),
        ];
        if !active.iter().any(|&a| a) {
            style.stroke.width = 0.0;
            style.stroke.color = None;
            style.references.stroke = None;
            style.stroke.sides = crate::StrokeSides::all();
        } else {
            style.stroke.sides = crate::StrokeSides {
                top: active[0],
                right: active[1],
                bottom: active[2],
                left: active[3],
            };
            if let Some(first) = sides.iter().enumerate().find_map(|(i, s)| active[i].then_some(s)) {
                if let Some(w) = first.width {
                    style.stroke.width = w;
                }
                if let Some(id) = first.color_var {
                    style.references.stroke = Some(id);
                } else if let Some(color) = &first.color {
                    style.stroke.color = color.clone();
                    style.references.stroke = None;
                }
                if let Some(st) = first
                    .style
                    .as_deref()
                    .and_then(crate::StrokeStyle::parse)
                {
                    style.stroke.style = st;
                }
            }
        }
    }
    if let Some(raw) = changed("padding") {
        let vals: Vec<f64> = split_css_tokens(raw)
            .into_iter()
            .filter_map(|tok| parse_css_length_px(tok, 16.0))
            .map(|v| v.clamp(0.0, crate::limits::MAX_LAYOUT_SPACING))
            .collect();
        let pad = match vals.as_slice() {
            [a] => Some(crate::ElementPadding {
                top: *a,
                right: *a,
                bottom: *a,
                left: *a,
            }),
            [tb, lr] => Some(crate::ElementPadding {
                top: *tb,
                right: *lr,
                bottom: *tb,
                left: *lr,
            }),
            [t, lr, b] => Some(crate::ElementPadding {
                top: *t,
                right: *lr,
                bottom: *b,
                left: *lr,
            }),
            [t, r, b, l, ..] => Some(crate::ElementPadding {
                top: *t,
                right: *r,
                bottom: *b,
                left: *l,
            }),
            [] => None,
        };
        if let Some(p) = pad {
            style.padding = Some(p);
        }
    }
    {
        let mut side_vals: [Option<(f64, Option<CascadePriority>)>; 4] = [None; 4];
        if let Some(p) = style.padding {
            let base_prio = priorities.and_then(|pr| pr.get("padding").copied());
            side_vals[0] = Some((p.top, base_prio));
            side_vals[1] = Some((p.right, base_prio));
            side_vals[2] = Some((p.bottom, base_prio));
            side_vals[3] = Some((p.left, base_prio));
        }
        let mut record_side = |side: usize, val: f64, prop_key: &str| {
            let prio = priorities.and_then(|p| p.get(prop_key).copied());
            let replace = match (side_vals[side], prio) {
                (None, _) => true,
                (Some((_, Some(prev))), Some(next)) => next >= prev,
                (Some((_, None)), _) => true,
                (Some((_, Some(_))), None) => true,
            };
            if replace {
                side_vals[side] = Some((val.clamp(0.0, crate::limits::MAX_LAYOUT_SPACING), prio));
            }
        };
        let is_rtl = new_decls
            .get("direction")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("rtl"));
        if let Some(raw) = changed("padding-block") {
            let vals: Vec<f64> = split_css_tokens(raw)
                .into_iter()
                .filter_map(|t| parse_css_length_px(t, 16.0))
                .collect();
            if let Some(&first) = vals.first() {
                let second = vals.get(1).copied().unwrap_or(first);
                record_side(0, first, "padding-block");
                record_side(2, second, "padding-block");
            }
        }
        if let Some(raw) = changed("padding-inline") {
            let vals: Vec<f64> = split_css_tokens(raw)
                .into_iter()
                .filter_map(|t| parse_css_length_px(t, 16.0))
                .collect();
            if let Some(&first) = vals.first() {
                let second = vals.get(1).copied().unwrap_or(first);
                if is_rtl {
                    record_side(1, first, "padding-inline");
                    record_side(3, second, "padding-inline");
                } else {
                    record_side(3, first, "padding-inline");
                    record_side(1, second, "padding-inline");
                }
            }
        }
        for (prop, side) in [
            ("padding-block-start", 0usize),
            ("padding-block-end", 2),
            ("padding-inline-start", if is_rtl { 1 } else { 3 }),
            ("padding-inline-end", if is_rtl { 3 } else { 1 }),
            ("padding-top", 0),
            ("padding-right", 1),
            ("padding-bottom", 2),
            ("padding-left", 3),
        ] {
            if let Some(raw) = changed(prop)
                && let Some(v) = parse_css_length_px(raw, 16.0)
            {
                record_side(side, v, prop);
            }
        }
        if side_vals.iter().any(Option::is_some) {
            style.padding = Some(crate::ElementPadding {
                top: side_vals[0].map_or(0.0, |(v, _)| v),
                right: side_vals[1].map_or(0.0, |(v, _)| v),
                bottom: side_vals[2].map_or(0.0, |(v, _)| v),
                left: side_vals[3].map_or(0.0, |(v, _)| v),
            });
        }
    }
    let parse_limit = |raw: &str, is_min: bool| -> Option<Option<f64>> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("none") || trimmed.eq_ignore_ascii_case("auto") {
            return Some(None);
        }
        let v = parse_css_length_px(trimmed, 16.0)?;
        if !(0.0..=40_000.0).contains(&v) {
            return None;
        }
        if is_min && v == 0.0 {
            Some(None)
        } else {
            Some(Some(v))
        }
    };
    let mut next_sizing = style.sizing.clone();
    let mut sizing_changed = false;
    if let Some(raw) = changed("min-width")
        && let Some(limit) = parse_limit(raw, true)
    {
        next_sizing.min_width = limit;
        sizing_changed = true;
    }
    if let Some(raw) = changed("max-width")
        && let Some(limit) = parse_limit(raw, false)
    {
        next_sizing.max_width = limit;
        sizing_changed = true;
    }
    if let Some(raw) = changed("min-height")
        && let Some(limit) = parse_limit(raw, true)
    {
        next_sizing.min_height = limit;
        sizing_changed = true;
    }
    if let Some(raw) = changed("max-height")
        && let Some(limit) = parse_limit(raw, false)
    {
        next_sizing.max_height = limit;
        sizing_changed = true;
    }
    if sizing_changed && next_sizing.validate().is_ok() {
        style.sizing = next_sizing;
    }
    if let Some(raw) = changed("font") {
        let tokens: Vec<&str> = raw.split_whitespace().collect();
        for (i, token) in tokens.iter().enumerate() {
            if token.eq_ignore_ascii_case("italic") || token.eq_ignore_ascii_case("oblique") {
                style.text_style.italic = true;
            } else if token.eq_ignore_ascii_case("bold") {
                style.text_style.weight = 700;
            } else if let Ok(w) = token.parse::<u16>()
                && (100..=900).contains(&w)
            {
                style.text_style.weight = w;
            } else {
                let (size_tok, mut lh_tok) = match token.split_once('/') {
                    Some((s, l)) => (s, Some(l)),
                    None => (*token, None),
                };
                if let Some(size) = parse_css_length_px(size_tok, 16.0).filter(|s| *s > 0.0) {
                    style.text_style.size = size;
                    let mut family_start = i + 1;
                    if lh_tok == Some("") {
                        if let Some(next_lh) = tokens.get(i + 1) {
                            lh_tok = Some(*next_lh);
                            family_start = i + 2;
                        }
                    } else if lh_tok.is_none() {
                        if tokens.get(i + 1) == Some(&"/")
                            && let Some(next_lh) = tokens.get(i + 2)
                        {
                            lh_tok = Some(*next_lh);
                            family_start = i + 3;
                        } else if let Some(stripped) =
                            tokens.get(i + 1).and_then(|t| t.strip_prefix('/'))
                            && !stripped.is_empty()
                        {
                            lh_tok = Some(stripped);
                            family_start = i + 2;
                        }
                    }
                    if let Some(lh) = lh_tok {
                        if let Some(px_lh) = parse_css_length_px(lh, size) {
                            style.text_style.line_height = px_lh / size;
                        } else if let Ok(v) = lh.parse::<f64>()
                            && v.is_finite()
                            && v > 0.0
                        {
                            style.text_style.line_height = v;
                        }
                    }
                    let rest = tokens.get(family_start..).unwrap_or(&[]).join(" ");
                    if let Some(first) = rest.split(',').next() {
                        let cleaned = first.trim().trim_matches(|c| c == '"' || c == '\'').trim();
                        let cleaned = cleaned.strip_prefix("Desegnos ").unwrap_or(cleaned);
                        if !cleaned.is_empty() {
                            style.text_style.font_family = cleaned.to_owned();
                        }
                    }
                    style.references.text = None;
                    break;
                }
            }
        }
    }
    if let Some(raw) = changed("font-family")
        && let Some(first) = raw.split(',').next()
    {
        let cleaned = first.trim().trim_matches(|c| c == '"' || c == '\'').trim();
        let cleaned = cleaned.strip_prefix("Desegnos ").unwrap_or(cleaned);
        if !cleaned.is_empty() {
            style.text_style.font_family = cleaned.to_owned();
            style.references.text = None;
        }
    }
    if let Some(raw) = changed("font-size")
        && let Some(size) = parse_css_length_px(raw, 16.0).filter(|s| *s > 0.0)
    {
        style.text_style.size = size;
        style.references.text = None;
    }
    if let Some(raw) = changed("font-weight") {
        let weight = if raw.eq_ignore_ascii_case("bold") || raw.eq_ignore_ascii_case("bolder") {
            Some(700)
        } else if raw.eq_ignore_ascii_case("normal") {
            Some(400)
        } else if raw.eq_ignore_ascii_case("lighter") {
            Some(300)
        } else {
            raw.parse::<u16>().ok().filter(|w| (100..=900).contains(w))
        };
        if let Some(w) = weight {
            style.text_style.weight = w;
            style.references.text = None;
        }
    }
    if let Some(raw) = changed("font-style") {
        if raw.eq_ignore_ascii_case("italic") || raw.eq_ignore_ascii_case("oblique") {
            style.text_style.italic = true;
            style.references.text = None;
        } else if raw.eq_ignore_ascii_case("normal") {
            style.text_style.italic = false;
            style.references.text = None;
        }
    }
    if let Some(raw) = changed("line-height") {
        let lh = if let Some(px_val) = parse_css_length_px(raw, style.text_style.size) {
            (style.text_style.size > 0.0).then_some(px_val / style.text_style.size)
        } else {
            raw.parse::<f64>().ok()
        };
        if let Some(v) = lh.filter(|v| v.is_finite() && *v > 0.0) {
            style.text_style.line_height = v;
            style.references.text = None;
        }
    }
    if let Some(raw) = changed("letter-spacing")
        && let Some(ls) = parse_css_length_px(raw, style.text_style.size)
    {
        style.text_style.letter_spacing = ls;
        style.references.text = None;
    }
    if let Some(raw) = changed("text-align") {
        let align = if raw.eq_ignore_ascii_case("center") {
            Some(crate::TextAlign::Center)
        } else if raw.eq_ignore_ascii_case("right") || raw.eq_ignore_ascii_case("end") {
            Some(crate::TextAlign::Right)
        } else if raw.eq_ignore_ascii_case("left") || raw.eq_ignore_ascii_case("start") {
            Some(crate::TextAlign::Left)
        } else {
            None
        };
        if let Some(a) = align {
            style.text_style.align = a;
        }
    }
    let is_flex = new_decls
        .get("display")
        .is_some_and(|d| matches!(d.trim().to_ascii_lowercase().as_str(), "flex" | "inline-flex"));
    let is_column = new_decls
        .get("flex-direction")
        .is_some_and(|d| d.trim().eq_ignore_ascii_case("column"));
    if is_flex && is_column && let Some(raw) = changed("justify-content") {
        let v = match raw.trim().to_ascii_lowercase().as_str() {
            "flex-start" | "start" => Some(crate::elements::VerticalAlign::Top),
            "center" => Some(crate::elements::VerticalAlign::Middle),
            "flex-end" | "end" => Some(crate::elements::VerticalAlign::Bottom),
            _ => None,
        };
        if let Some(v) = v {
            style.text_style.vertical_align = v;
        }
    } else if changed("display").is_some_and(|d| d.trim().eq_ignore_ascii_case("block")) {
        style.text_style.vertical_align = crate::elements::VerticalAlign::Top;
    }
    if let Some(raw) = changed("text-decoration").or_else(|| changed("text-decoration-line")) {
        let dec = if raw.to_ascii_lowercase().contains("underline") {
            Some(crate::TextDecoration::Underline)
        } else if raw.to_ascii_lowercase().contains("line-through") {
            Some(crate::TextDecoration::LineThrough)
        } else if raw.eq_ignore_ascii_case("none") {
            Some(crate::TextDecoration::None)
        } else {
            None
        };
        if let Some(d) = dec {
            style.text_style.decoration = Some(d);
        }
    }
    let parse_single_shadow = |shadow_str: &str, fallback_color: &str| -> Option<(f64, f64, f64, f64, String)> {
        let mut lengths = Vec::new();
        let mut color: Option<String> = None;
        let mut rest = shadow_str.to_owned();
        let lower = rest.to_ascii_lowercase();
        for prefix in [
            "color-mix(",
            "oklch(",
            "oklab(",
            "color(",
            "rgba(",
            "rgb(",
            "hsla(",
            "hsl(",
        ] {
            if let Some(idx) = lower.find(prefix)
                && let Some(end) = find_balanced_paren(&rest, idx + prefix.len() - 1)
                && let Some(parsed) = parse_css_color(&rest[idx..=end])
            {
                color = parsed;
                rest.replace_range(idx..=end, " ");
                break;
            }
        }
        for token in split_css_tokens(&rest) {
            if token.eq_ignore_ascii_case("inset") {
                continue;
            }
            if token.eq_ignore_ascii_case("currentcolor") {
                if color.is_none() {
                    color = Some(fallback_color.to_owned());
                }
                continue;
            }
            if let Some(px_val) = parse_css_length_px(token, 16.0) {
                lengths.push(px_val);
            } else if color.is_none()
                && let Some(Some(hex)) = parse_css_color(token)
            {
                color = Some(hex);
            }
        }
        if lengths.len() >= 2 {
            let blur = lengths.get(2).copied().unwrap_or(0.0).max(0.0);
            let spread = lengths.get(3).copied().unwrap_or(0.0);
            let final_color = color.unwrap_or_else(|| fallback_color.to_owned());
            Some((lengths[0], lengths[1], blur, spread, final_color))
        } else {
            None
        }
    };

    let fallback_shadow_color = if style.text_style.color.is_empty() {
        "#000000"
    } else {
        style.text_style.color.as_str()
    };

    if let Some(raw) = changed("mix-blend-mode") {
        let trimmed = raw.trim();
        if let Some((mode, _, _)) = crate::elements::BlendMode::ALL
            .iter()
            .find(|(_, css, _)| css.eq_ignore_ascii_case(trimmed))
        {
            style.blend_mode = *mode;
        }
    }
    if let Some(raw) = changed("overflow")
        && let Some(first) = split_css_tokens(strip_important(raw).trim())
            .into_iter()
            .next()
        && let Some(overflow) = crate::elements::Overflow::parse(first)
    {
        style.overflow = overflow;
    }

    let mut had_box_shadow = false;
    if let Some(raw) = changed("box-shadow") {
        if raw.eq_ignore_ascii_case("none") {
            style.shadow.color = None;
            style.shadows.clear();
        } else {
            let mut shadows = Vec::new();
            let mut depth = 0usize;
            let mut start = 0usize;
            for (idx, ch) in raw.char_indices() {
                match ch {
                    '(' => depth += 1,
                    ')' => depth = depth.saturating_sub(1),
                    ',' if depth == 0 => {
                        shadows.push(raw[start..idx].trim());
                        start = idx + 1;
                    }
                    _ => {}
                }
            }
            shadows.push(raw[start..].trim());
            let parsed_shadows: Vec<crate::ElementShadow> = shadows
                .iter()
                .filter_map(|s| {
                    let is_inset = s.to_ascii_lowercase().contains("inset");
                    let (x, y, blur, spread, color) =
                        parse_single_shadow(s, fallback_shadow_color)?;
                    Some(crate::ElementShadow {
                        x,
                        y,
                        blur,
                        spread,
                        inset: is_inset,
                        color: Some(color),
                        color_style: None,
                    })
                })
                .collect();
            let primary_idx = parsed_shadows
                .iter()
                .position(|s| !s.inset && (s.blur > 0.0 || s.x != 0.0 || s.y != 0.0))
                .or_else(|| parsed_shadows.iter().position(|s| !s.inset))
                .or_else(|| (!parsed_shadows.is_empty()).then_some(0));
            if let Some(primary_idx) = primary_idx {
                had_box_shadow = true;
                style.shadow = parsed_shadows[primary_idx].clone();
                style.shadows = parsed_shadows
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, s)| (i != primary_idx).then_some(s))
                    .take(16)
                    .collect();
            }
        }
    }
    if let Some(raw) = changed("filter") {
        if raw.eq_ignore_ascii_case("none") {
            style.layer_blur = 0.0;
        } else {
            let lower = raw.to_ascii_lowercase();
            style.layer_blur = extract_css_blur_px(raw, &lower).unwrap_or(0.0);
            if !had_box_shadow
                && let Some(idx) = lower.find("drop-shadow(")
                && let Some(end) = find_balanced_paren(raw, idx + "drop-shadow(".len() - 1)
                && let Some((x, y, blur, spread, color)) =
                    parse_single_shadow(&raw[idx + "drop-shadow(".len()..end], fallback_shadow_color)
            {
                style.shadow.x = x;
                style.shadow.y = y;
                style.shadow.blur = blur;
                style.shadow.spread = spread;
                style.shadow.inset = false;
                style.shadow.color = Some(color);
            }
        }
    }
    if let Some(raw) = changed("backdrop-filter").or_else(|| changed("-webkit-backdrop-filter")) {
        if raw.eq_ignore_ascii_case("none") {
            style.backdrop_blur = 0.0;
        } else {
            let lower = raw.to_ascii_lowercase();
            style.backdrop_blur = extract_css_blur_px(raw, &lower).unwrap_or(0.0);
        }
    }
}

fn extract_css_blur_px(raw: &str, lower: &str) -> Option<f64> {
    let mut search = 0usize;
    while let Some(rel) = lower[search..].find("blur(") {
        let idx = search + rel;
        let preceded_by_ident = idx > 0
            && matches!(
                lower.as_bytes()[idx - 1],
                b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'
            );
        let arg_start = idx + "blur(".len();
        if !preceded_by_ident
            && let Some(end) = find_balanced_paren(raw, arg_start - 1)
            && let Some(px) = parse_css_length_px(raw[arg_start..end].trim(), 16.0)
        {
            return Some(px.max(0.0));
        }
        search = arg_start;
    }
    None
}

pub fn strip_css_blur_function(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return "none".to_owned();
    }
    let lower = trimmed.to_ascii_lowercase();
    let mut out = String::with_capacity(trimmed.len());
    let mut cursor = 0usize;
    while cursor < trimmed.len() {
        if let Some(rel) = lower[cursor..].find("blur(") {
            let idx = cursor + rel;
            let preceded_by_ident = idx > 0
                && matches!(
                    lower.as_bytes()[idx - 1],
                    b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'
                );
            let arg_start = idx + "blur(".len();
            if !preceded_by_ident && let Some(end) = find_balanced_paren(trimmed, arg_start - 1) {
                out.push_str(&trimmed[cursor..idx]);
                cursor = end + 1;
                continue;
            }
            out.push_str(&trimmed[cursor..arg_start]);
            cursor = arg_start;
        } else {
            out.push_str(&trimmed[cursor..]);
            break;
        }
    }
    let cleaned = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        "none".to_owned()
    } else {
        cleaned
    }
}

pub fn resolve_element_css_property_for_width(
    html: &str,
    css: &str,
    id: Uuid,
    property: &str,
    viewport_width_px: f64,
) -> Option<String> {
    let decls = declarations_by_id_cached_for_width(html, css, viewport_width_px);
    decls
        .get(&id)
        .and_then(|map| map.get(&property.to_ascii_lowercase()))
        .cloned()
}

pub fn resolve_element_css_property_from_shared_code_for_width(
    code: &crate::SharedPageCode,
    id: Uuid,
    property: &str,
    viewport_width_px: f64,
) -> Option<String> {
    let decls = code.cached_declarations_for_width(viewport_width_px);
    decls
        .get(&id)
        .and_then(|map| map.get(&property.to_ascii_lowercase()))
        .cloned()
}

pub fn document_hook_declares_no_box(code: &crate::SharedPageCode, id: Uuid, width: f64) -> bool {
    if code.logical_groups().contains_key(&id)
        && code
            .layer_index()
            .ok()
            .is_some_and(|idx| idx.get(id).is_some_and(|entry| entry.virtual_group))
    {
        return true;
    }
    resolve_element_css_property_from_shared_code_for_width(code, id, "display", width)
        .is_some_and(|display| {
            let display = strip_important(&display).trim();
            display.eq_ignore_ascii_case("contents") || display.eq_ignore_ascii_case("none")
        })
}

fn parse_grid_columns(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("repeat(")
        .and_then(|s| s.strip_suffix(')'))
        && let Some((count_str, _)) = inner.split_once(',')
        && let Ok(count) = count_str.trim().parse::<u32>()
    {
        return (1..=crate::limits::MAX_GRID_COLUMNS).contains(&count).then_some(count);
    }
    let count = split_css_tokens(trimmed).len() as u32;
    (1..=crate::limits::MAX_GRID_COLUMNS).contains(&count).then_some(count)
}

fn apply_css_layout_changes(
    old_decls: Option<&std::collections::BTreeMap<String, String>>,
    new_decls: &std::collections::BTreeMap<String, String>,
    style: &crate::ElementStyle,
    layout: &mut crate::ElementLayout,
) {
    let changed = |key: &str| -> Option<&str> {
        let next = new_decls.get(key)?;
        if old_decls.and_then(|m| m.get(key)) == Some(next) {
            None
        } else {
            Some(next.as_str())
        }
    };
    let uniform_pad = style.padding.map_or(0.0, |p| p.top);
    if let Some(raw) = changed("display") {
        let display = raw.trim().to_ascii_lowercase();
        match display.as_str() {
            "flex" | "inline-flex" => {
                if !matches!(layout, crate::ElementLayout::Stack { .. }) {
                    *layout = crate::ElementLayout::Stack {
                        direction: crate::StackDirection::Row,
                        gap: 0.0,
                        padding: uniform_pad,
                        align: crate::StackAlign::Stretch,
                        justify: crate::StackJustify::Start,
                        wrap: false,
                    };
                }
            }
            "grid" | "inline-grid" => {
                if !matches!(layout, crate::ElementLayout::Grid { .. }) {
                    let cols = new_decls
                        .get("grid-template-columns")
                        .and_then(|v| parse_grid_columns(v))
                        .unwrap_or(2);
                    *layout = crate::ElementLayout::Grid {
                        columns: cols,
                        gap: 0.0,
                        padding: uniform_pad,
                    };
                }
            }
            "block" | "inline" | "inline-block" | "none" => {
                *layout = crate::ElementLayout::Free;
            }
            _ => {}
        }
    }
    if let Some(raw) = changed("gap")
        .or_else(|| changed("row-gap"))
        .or_else(|| changed("column-gap"))
        && let Some(first) = split_css_tokens(raw).into_iter().next()
        && let Some(gap) = parse_css_length_px(first, 16.0)
    {
        let gap = gap.clamp(0.0, crate::limits::MAX_LAYOUT_SPACING);
        match layout {
            crate::ElementLayout::Stack { gap: g, .. }
            | crate::ElementLayout::Grid { gap: g, .. } => *g = gap,
            crate::ElementLayout::Free => {}
        }
    }
    if let Some(raw) = changed("flex-direction")
        && let crate::ElementLayout::Stack { direction, .. } = layout
    {
        let dir = raw.trim().to_ascii_lowercase();
        if dir.starts_with("column") {
            *direction = crate::StackDirection::Column;
        } else if dir.starts_with("row") {
            *direction = crate::StackDirection::Row;
        }
    }
    if let Some(raw) = changed("align-items")
        && let crate::ElementLayout::Stack { align, .. } = layout
    {
        *align = match raw.trim().to_ascii_lowercase().as_str() {
            "flex-start" | "start" | "self-start" => crate::StackAlign::Start,
            "center" => crate::StackAlign::Center,
            "flex-end" | "end" | "self-end" => crate::StackAlign::End,
            "stretch" | "normal" => crate::StackAlign::Stretch,
            _ => *align,
        };
    }
    if let Some(raw) = changed("justify-content")
        && let crate::ElementLayout::Stack { justify, .. } = layout
    {
        *justify = match raw.trim().to_ascii_lowercase().as_str() {
            "flex-start" | "start" | "left" | "normal" => crate::StackJustify::Start,
            "center" => crate::StackJustify::Center,
            "flex-end" | "end" | "right" => crate::StackJustify::End,
            "space-between" => crate::StackJustify::SpaceBetween,
            _ => *justify,
        };
    }
    if let Some(raw) = changed("flex-wrap")
        && let crate::ElementLayout::Stack { wrap, .. } = layout
    {
        let val = raw.trim().to_ascii_lowercase();
        if val.starts_with("wrap") {
            *wrap = true;
        } else if val == "nowrap" {
            *wrap = false;
        }
    }
    if let Some(raw) = changed("grid-template-columns")
        && let Some(cols) = parse_grid_columns(raw)
        && let crate::ElementLayout::Grid { columns, .. } = layout
    {
        *columns = cols;
    }
    if (changed("padding").is_some()
        || changed("padding-top").is_some()
        || changed("padding-right").is_some()
        || changed("padding-bottom").is_some()
        || changed("padding-left").is_some())
        && let Some(pad) = style.padding
    {
        match layout {
            crate::ElementLayout::Stack { padding, .. }
            | crate::ElementLayout::Grid { padding, .. } => *padding = pad.top,
            crate::ElementLayout::Free => {}
        }
    }
}

pub fn resolve_element_style_from_code(
    html: &str,
    css: &str,
    id: Uuid,
    base: &crate::ElementStyle,
) -> crate::ElementStyle {
    resolve_element_style_from_code_for_width(html, css, id, base, DEFAULT_VIEWPORT_WIDTH_PX)
}

pub fn resolve_element_style_from_code_for_width(
    html: &str,
    css: &str,
    id: Uuid,
    base: &crate::ElementStyle,
    viewport_width_px: f64,
) -> crate::ElementStyle {
    let mut style = base.clone();
    let decls = declarations_by_id_cached_for_width(html, css, viewport_width_px);
    if let Some(map) = decls.get(&id) {
        if has_mixed_shorthand_and_longhand(map) {
            let (_, mut prios, _) =
                cascade_declarations_priorities_and_vars_for_width(html, css, viewport_width_px);
            let id_prios = prios.remove(&id);
            apply_css_style_changes_with_priorities(None, map, id_prios.as_ref(), &mut style, None);
        } else {
            apply_css_style_changes(None, map, &mut style, None);
        }
    }
    style
}

pub fn resolve_element_style_from_shared_code_for_width(
    code: &crate::SharedPageCode,
    id: Uuid,
    base: &crate::ElementStyle,
    viewport_width_px: f64,
) -> crate::ElementStyle {
    let mut style = base.clone();
    let decls = code.cached_declarations_for_width(viewport_width_px);
    if let Some(map) = decls.get(&id) {
        if has_mixed_shorthand_and_longhand(map) {
            let cached = code.cached_base_cascade(viewport_width_px);
            let id_prios = cached.priorities.get(&id);
            apply_css_style_changes_with_priorities(None, map, id_prios, &mut style, None);
        } else {
            apply_css_style_changes(None, map, &mut style, None);
        }
    }
    style
}

fn parse_css_len_norm(tok: &str, axis_px: f64) -> Option<f64> {
    let s = tok.trim();
    if let Some(p) = s.strip_suffix('%') {
        p.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|v| v / 100.0)
    } else if let Some(p) = s.strip_suffix("px") {
        p.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|v| v / axis_px.max(1.0))
    } else if s == "0" {
        Some(0.0)
    } else {
        None
    }
}

fn ellipse_vector_path(cx: f64, cy: f64, rx: f64, ry: f64) -> crate::elements::VectorPath {
    use crate::elements::{PathNode, VectorPath};
    const K: f64 = 0.552_284_749_830_793_6;
    let kx = rx * K;
    let ky = ry * K;
    VectorPath {
        nodes: vec![
            PathNode {
                x: cx,
                y: cy - ry,
                in_handle: Some([cx - kx, cy - ry]),
                out_handle: Some([cx + kx, cy - ry]),
            },
            PathNode {
                x: cx + rx,
                y: cy,
                in_handle: Some([cx + rx, cy - ky]),
                out_handle: Some([cx + rx, cy + ky]),
            },
            PathNode {
                x: cx,
                y: cy + ry,
                in_handle: Some([cx + kx, cy + ry]),
                out_handle: Some([cx - kx, cy + ry]),
            },
            PathNode {
                x: cx - rx,
                y: cy,
                in_handle: Some([cx - rx, cy + ky]),
                out_handle: Some([cx - rx, cy - ky]),
            },
        ],
        closed: true,
    }
}

pub fn supports_css_clip_path(raw: &str, w: f64, h: f64) -> bool {
    let Some(vp) = parse_css_clip_path(raw, w, h) else {
        return false;
    };
    if raw.trim().to_ascii_lowercase().starts_with("polygon(") {
        let n = vp.nodes.len();
        for i in 0..n {
            let a = &vp.nodes[i];
            let b = &vp.nodes[(i + 1) % n];
            let same_x = (a.x - b.x).abs() <= 1e-4;
            let same_y = (a.y - b.y).abs() <= 1e-4;
            if !same_x && !same_y {
                return false;
            }
        }
    }
    true
}

pub(crate) fn svg_clip_shape_element(
    raw: &str,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) -> Option<String> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let w = w.max(1.0);
    let h = h.max(1.0);
    if let Some(inner) = lower
        .strip_prefix("circle(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let (rad_part, pos_part) = inner
            .split_once(" at ")
            .map_or((inner.trim(), ""), |(r, p)| (r.trim(), p.trim()));
        let (cx_norm, cy_norm) = if pos_part.is_empty() {
            (0.5, 0.5)
        } else {
            let mut parts = pos_part.split_whitespace();
            let px = parts
                .next()
                .and_then(|t| match t {
                    "left" => Some(0.0),
                    "center" => Some(0.5),
                    "right" => Some(1.0),
                    _ => parse_css_len_norm(t, w),
                })
                .unwrap_or(0.5);
            let py = parts
                .next()
                .and_then(|t| match t {
                    "top" => Some(0.0),
                    "center" => Some(0.5),
                    "bottom" => Some(1.0),
                    _ => parse_css_len_norm(t, h),
                })
                .unwrap_or(0.5);
            (px, py)
        };
        let r_px = if rad_part.is_empty() || rad_part == "closest-side" {
            let dx = (cx_norm * w).min((1.0 - cx_norm) * w).max(0.0);
            let dy = (cy_norm * h).min((1.0 - cy_norm) * h).max(0.0);
            dx.min(dy)
        } else if rad_part == "farthest-side" {
            let dx = (cx_norm * w).max((1.0 - cx_norm) * w).max(0.0);
            let dy = (cy_norm * h).max((1.0 - cy_norm) * h).max(0.0);
            dx.max(dy)
        } else if let Some(p) = rad_part.strip_suffix('%') {
            let pct = p.trim().parse::<f64>().ok().filter(|n| n.is_finite())? / 100.0;
            pct * w.hypot(h) / std::f64::consts::SQRT_2
        } else if let Some(p) = rad_part.strip_suffix("px") {
            p.trim().parse::<f64>().ok().filter(|n| n.is_finite())?
        } else {
            return None;
        };
        if r_px <= 0.0 {
            return None;
        }
        let cx = x + cx_norm * w;
        let cy = y + cy_norm * h;
        return Some(format!(
            "<circle cx=\"{cx:.4}\" cy=\"{cy:.4}\" r=\"{r_px:.4}\"/>"
        ));
    }
    if let Some(inner) = lower
        .strip_prefix("ellipse(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let (rad_part, pos_part) = inner
            .split_once(" at ")
            .map_or((inner.trim(), ""), |(r, p)| (r.trim(), p.trim()));
        let (cx_norm, cy_norm) = if pos_part.is_empty() {
            (0.5, 0.5)
        } else {
            let mut parts = pos_part.split_whitespace();
            let px = parts.next().and_then(|t| parse_css_len_norm(t, w)).unwrap_or(0.5);
            let py = parts.next().and_then(|t| parse_css_len_norm(t, h)).unwrap_or(0.5);
            (px, py)
        };
        let mut rparts = rad_part.split_whitespace();
        let rx_norm = rparts.next().and_then(|t| parse_css_len_norm(t, w)).unwrap_or(0.5);
        let ry_norm = rparts.next().and_then(|t| parse_css_len_norm(t, h)).unwrap_or(0.5);
        if rx_norm <= 0.0 || ry_norm <= 0.0 {
            return None;
        }
        let cx = x + cx_norm * w;
        let cy = y + cy_norm * h;
        let rx = rx_norm * w;
        let ry = ry_norm * h;
        return Some(format!(
            "<ellipse cx=\"{cx:.4}\" cy=\"{cy:.4}\" rx=\"{rx:.4}\" ry=\"{ry:.4}\"/>"
        ));
    }
    let vp = parse_css_clip_path(raw, w, h)?;
    let data = vp.to_svg_path_data(w, h, x, y);
    Some(format!("<path d=\"{data}\"/>"))
}

pub(crate) fn parse_css_clip_path(raw: &str, w: f64, h: f64) -> Option<crate::elements::VectorPath> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let w = w.max(1.0);
    let h = h.max(1.0);
    if let Some(inner) = lower
        .strip_prefix("circle(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let (rad_part, pos_part) = inner
            .split_once(" at ")
            .map_or((inner.trim(), ""), |(r, p)| (r.trim(), p.trim()));
        let (cx, cy) = if pos_part.is_empty() {
            (0.5, 0.5)
        } else {
            let mut parts = pos_part.split_whitespace();
            let px = parts
                .next()
                .and_then(|t| match t {
                    "left" => Some(0.0),
                    "center" => Some(0.5),
                    "right" => Some(1.0),
                    _ => parse_css_len_norm(t, w),
                })
                .unwrap_or(0.5);
            let py = parts
                .next()
                .and_then(|t| match t {
                    "top" => Some(0.0),
                    "center" => Some(0.5),
                    "bottom" => Some(1.0),
                    _ => parse_css_len_norm(t, h),
                })
                .unwrap_or(0.5);
            (px, py)
        };
        let r_px = if rad_part.is_empty() || rad_part == "closest-side" {
            let dx = (cx * w).min((1.0 - cx) * w).max(0.0);
            let dy = (cy * h).min((1.0 - cy) * h).max(0.0);
            dx.min(dy)
        } else if rad_part == "farthest-side" {
            let dx = (cx * w).max((1.0 - cx) * w).max(0.0);
            let dy = (cy * h).max((1.0 - cy) * h).max(0.0);
            dx.max(dy)
        } else if let Some(p) = rad_part.strip_suffix('%') {
            let pct = p.trim().parse::<f64>().ok().filter(|n| n.is_finite())? / 100.0;
            pct * w.hypot(h) / std::f64::consts::SQRT_2
        } else if let Some(p) = rad_part.strip_suffix("px") {
            p.trim().parse::<f64>().ok().filter(|n| n.is_finite())?
        } else {
            return None;
        };
        if r_px <= 0.0 {
            return None;
        }
        return Some(ellipse_vector_path(cx, cy, r_px / w, r_px / h));
    }
    if let Some(inner) = lower
        .strip_prefix("ellipse(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let (rad_part, pos_part) = inner
            .split_once(" at ")
            .map_or((inner.trim(), ""), |(r, p)| (r.trim(), p.trim()));
        let (cx, cy) = if pos_part.is_empty() {
            (0.5, 0.5)
        } else {
            let mut parts = pos_part.split_whitespace();
            let px = parts.next().and_then(|t| parse_css_len_norm(t, w)).unwrap_or(0.5);
            let py = parts.next().and_then(|t| parse_css_len_norm(t, h)).unwrap_or(0.5);
            (px, py)
        };
        let mut rparts = rad_part.split_whitespace();
        let rx = rparts.next().and_then(|t| parse_css_len_norm(t, w)).unwrap_or(0.5);
        let ry = rparts.next().and_then(|t| parse_css_len_norm(t, h)).unwrap_or(0.5);
        if rx <= 0.0 || ry <= 0.0 {
            return None;
        }
        return Some(ellipse_vector_path(cx, cy, rx, ry));
    }
    if let Some(inner) = lower
        .strip_prefix("inset(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let box_part = inner
            .split_once(" round ")
            .map_or(inner.trim(), |(b, _)| b.trim());
        let tokens: Vec<&str> = box_part.split_whitespace().collect();
        if !tokens.is_empty() && tokens.len() <= 4 {
            let (t_tok, r_tok, b_tok, l_tok) = match tokens.len() {
                1 => (tokens[0], tokens[0], tokens[0], tokens[0]),
                2 => (tokens[0], tokens[1], tokens[0], tokens[1]),
                3 => (tokens[0], tokens[1], tokens[2], tokens[1]),
                _ => (tokens[0], tokens[1], tokens[2], tokens[3]),
            };
            let t = parse_css_len_norm(t_tok, h)?.clamp(0.0, 1.0);
            let r = parse_css_len_norm(r_tok, w)?.clamp(0.0, 1.0);
            let b = parse_css_len_norm(b_tok, h)?.clamp(0.0, 1.0);
            let l = parse_css_len_norm(l_tok, w)?.clamp(0.0, 1.0);
            let x0 = l;
            let y0 = t;
            let x1 = (1.0 - r).max(x0);
            let y1 = (1.0 - b).max(y0);
            return Some(crate::elements::VectorPath {
                nodes: vec![
                    crate::elements::PathNode { x: x0, y: y0, in_handle: None, out_handle: None },
                    crate::elements::PathNode { x: x1, y: y0, in_handle: None, out_handle: None },
                    crate::elements::PathNode { x: x1, y: y1, in_handle: None, out_handle: None },
                    crate::elements::PathNode { x: x0, y: y1, in_handle: None, out_handle: None },
                ],
                closed: true,
            });
        }
    }
    if let Some(inner) = lower
        .strip_prefix("polygon(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let mut nodes = Vec::new();
        for pair in inner.split(',') {
            let mut parts = pair.split_whitespace();
            let x = parts.next().and_then(|t| parse_css_len_norm(t, w))?;
            let y = parts.next().and_then(|t| parse_css_len_norm(t, h))?;
            nodes.push(crate::elements::PathNode {
                x,
                y,
                in_handle: None,
                out_handle: None,
            });
        }
        if nodes.len() >= 3 {
            return Some(crate::elements::VectorPath {
                nodes,
                closed: true,
            });
        }
    }
    None
}

fn parse_css_drop_shadow(raw: &str) -> Option<crate::elements::ElementShadow> {
    let lower = raw.to_ascii_lowercase();
    let start = lower.find("drop-shadow(")?;
    let rest = &raw[start + "drop-shadow(".len()..];
    let mut depth = 1usize;
    let mut end = None;
    for (i, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let inner = rest[..end?].trim();
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut p = 0usize;
    for ch in inner.chars() {
        match ch {
            '(' => {
                p += 1;
                cur.push(ch);
            }
            ')' => {
                p = p.saturating_sub(1);
                cur.push(ch);
            }
            c if c.is_whitespace() && p == 0 => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    let mut lengths = Vec::new();
    let mut color = None;
    for tok in tokens {
        if let Some(px) = tok.strip_suffix("px").and_then(|v| v.parse::<f64>().ok()) {
            lengths.push(px);
        } else if tok == "0" {
            lengths.push(0.0);
        } else if color.is_none() {
            color = Some(tok);
        }
    }
    if lengths.len() < 2 {
        return None;
    }
    Some(crate::elements::ElementShadow {
        x: lengths[0],
        y: lengths[1],
        blur: lengths.get(2).copied().unwrap_or(0.0).max(0.0),
        spread: 0.0,
        inset: false,
        color: Some(color.unwrap_or_else(|| "rgba(0,0,0,0.35)".into())),
        color_style: None,
    })
}

pub fn apply_authored_export_overrides(
    html: &str,
    css: &str,
    element: &mut crate::Element,
    viewport_width_px: f64,
    bounds: crate::Rect,
) {
    let decls = declarations_by_id_cached_for_width(html, css, viewport_width_px);
    let Some(map) = decls.get(&element.id) else {
        return;
    };
    if let Some(clip) = map.get("clip-path")
        && let Some(vp) = parse_css_clip_path(clip, bounds.width, bounds.height)
    {
        element.style.clip_path = Some(vp);
    }
    if element.rotation.abs() < 1e-6 {
        if let Some(rot) = map.get("rotate").and_then(|v| parse_css_angle_deg(v)) {
            element.rotation = rot;
        } else if let Some(tf) = map.get("transform") {
            let lower = tf.to_ascii_lowercase();
            if let Some(idx) = lower.find("rotate(")
                && let Some(end) = tf[idx + "rotate(".len()..].find(')')
                && let Some(deg) = parse_css_angle_deg(&tf[idx + "rotate(".len()..idx + "rotate(".len() + end])
            {
                element.rotation = deg;
            }
        }
    }
    if element.style.shadow.color.is_none()
        && let Some(filter) = map.get("filter")
        && let Some(shadow) = parse_css_drop_shadow(filter)
    {
        element.style.shadow = shadow;
    }
}

pub fn resolve_element_layout_from_code_for_width(
    html: &str,
    css: &str,
    id: Uuid,
    style: &crate::ElementStyle,
    base: &crate::ElementLayout,
    viewport_width_px: f64,
) -> crate::ElementLayout {
    let mut layout = base.clone();
    let decls = declarations_by_id_cached_for_width(html, css, viewport_width_px);
    if let Some(map) = decls.get(&id) {
        apply_css_layout_changes(None, map, style, &mut layout);
    }
    layout
}

pub fn resolve_element_layout_from_shared_code_for_width(
    code: &crate::SharedPageCode,
    id: Uuid,
    style: &crate::ElementStyle,
    base: &crate::ElementLayout,
    viewport_width_px: f64,
) -> crate::ElementLayout {
    let mut layout = base.clone();
    let decls = code.cached_declarations_for_width(viewport_width_px);
    if let Some(map) = decls.get(&id) {
        apply_css_layout_changes(None, map, style, &mut layout);
    }
    layout
}

pub fn apply_computed_css_style(
    decls: &std::collections::BTreeMap<String, String>,
    base: &crate::ElementStyle,
) -> crate::ElementStyle {
    let mut style = base.clone();
    apply_css_style_changes(None, decls, &mut style, None);
    if base.text_style.color.to_ascii_lowercase().contains("gradient(")
        && !decls.contains_key("background-clip")
        && !decls.contains_key("-webkit-background-clip")
        && decls.get("color").is_some_and(|c| {
            let t = strip_important(c).trim();
            t.eq_ignore_ascii_case("transparent")
                || crate::Rgba::parse(t).is_some_and(|rgba| rgba.a <= 0.001)
                || parse_css_color(t)
                    .flatten()
                    .and_then(|hex| crate::Rgba::parse(&hex))
                    .is_some_and(|rgba| rgba.a <= 0.001)
        })
    {
        style.text_style.color = base.text_style.color.clone();
    }
    if style.fill.is_some() {
        style.references.fill = base.references.fill;
    }
    if style.stroke.color.is_some() {
        style.references.stroke = base.references.stroke;
    }
    style.references.text_colour = base.references.text_colour;
    style.references.text = base.references.text;
    style
}

pub fn apply_computed_css_layout(
    decls: &std::collections::BTreeMap<String, String>,
    style: &crate::ElementStyle,
    base: &crate::ElementLayout,
) -> crate::ElementLayout {
    let mut layout = base.clone();
    apply_css_layout_changes(None, decls, style, &mut layout);
    layout
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ControlStateCapabilities {
    pub native_disabled: bool,
    pub aria_disabled: bool,
    pub native_checked: bool,
    pub aria_checked: bool,
}

impl ControlStateCapabilities {
    pub fn supports_disabled(self) -> bool {
        self.native_disabled || self.aria_disabled
    }

    pub fn supports_checked(self) -> bool {
        self.native_checked || self.aria_checked
    }

    pub fn selector_suffix(self, state: &str) -> &'static str {
        match state {
            "hover" => ":hover",
            "focus" => ":focus",
            "focus-visible" => ":focus-visible",
            "active" => ":active",
            "disabled" => {
                if self.native_disabled {
                    ":disabled"
                } else {
                    "[aria-disabled=\"true\"]"
                }
            }
            "checked" => {
                if self.native_checked {
                    ":checked"
                } else {
                    "[aria-checked=\"true\"]"
                }
            }
            _ => "",
        }
    }
}

pub fn element_html_control_capabilities(html: &str, id: Uuid) -> ControlStateCapabilities {
    let Some(doc) = parse_layout_html_doc(html) else {
        return ControlStateCapabilities::default();
    };
    let child = crate::page_code::WRAPPED_CONTROL_CHILD_SUFFIX;
    let selector = format!(
        r#"[data-d="{id}"], [data-desegnos-id="{id}"], [data-d="{id}"]{child}, [data-desegnos-id="{id}"]{child}"#
    );
    let mut caps = ControlStateCapabilities::default();
    for node in doc.select(&selector).nodes() {
        let Some(tag) = node.node_name() else {
            continue;
        };
        let tag = tag.to_ascii_lowercase();
        if matches!(
            tag.as_str(),
            "button" | "input" | "select" | "textarea" | "fieldset" | "option" | "optgroup"
        ) {
            caps.native_disabled = true;
        }
        if tag == "input"
            && node.attr("type").is_some_and(|t| {
                t.eq_ignore_ascii_case("checkbox") || t.eq_ignore_ascii_case("radio")
            })
        {
            caps.native_checked = true;
        }
        if node.attr("aria-checked").is_some()
            || node.attr("role").is_some_and(|r| {
                matches!(
                    r.to_ascii_lowercase().as_str(),
                    "checkbox" | "radio" | "switch"
                )
            })
        {
            caps.aria_checked = true;
        }
        if node.attr("aria-disabled").is_some() {
            caps.aria_disabled = true;
        }
    }
    caps
}

pub fn read_state_declarations(
    html: &str,
    css: &str,
    id: Uuid,
    state: &str,
) -> std::collections::BTreeMap<String, String> {
    read_state_declarations_for_width(html, css, id, state, DEFAULT_VIEWPORT_WIDTH_PX)
}

pub fn read_state_declarations_for_width(
    html: &str,
    css: &str,
    id: Uuid,
    state: &str,
    viewport_width_px: f64,
) -> std::collections::BTreeMap<String, String> {
    let Some(target_state) = crate::css_ast::InteractionState::from_str_name(state) else {
        return std::collections::BTreeMap::new();
    };
    let width = normalized_viewport_width(viewport_width_px);
    let state_code = match target_state {
        crate::css_ast::InteractionState::Hover => 0u8,
        crate::css_ast::InteractionState::Focus => 1u8,
        crate::css_ast::InteractionState::Active => 2u8,
        crate::css_ast::InteractionState::FocusVisible => 3u8,
        crate::css_ast::InteractionState::Disabled => 4u8,
        crate::css_ast::InteractionState::Checked => 5u8,
    };
    let key: StateDeclCacheKey = (str_fingerprint(html), str_fingerprint(css), id, state_code);
    if (width - DEFAULT_VIEWPORT_WIDTH_PX).abs() < 1e-6
        && let Some(cached) = STATE_DECL_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if let Some(pos) = cache.iter().position(|(k, _)| *k == key) {
                if pos > 0 {
                    let entry = cache.remove(pos);
                    cache.insert(0, entry);
                }
                Some(cache[0].1.clone())
            } else {
                None
            }
        })
    {
        return cached;
    }
    let base_doc = crate::css_ast::CssDocument::parse(css);
    let merged_holder;
    let css_doc = if let Some(inline_doc) = inline_style_ast(html) {
        merged_holder = crate::css_ast::CssDocument::merge_ordered([&inline_doc, &base_doc]);
        &merged_holder
    } else {
        &base_doc
    };
    let out = read_state_declarations_from_ast(html, css_doc, id, target_state, width);
    if (width - DEFAULT_VIEWPORT_WIDTH_PX).abs() < 1e-6 {
        STATE_DECL_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            cache.insert(0, (key, out.clone()));
            if cache.len() > STATE_DECL_CACHE_CAPACITY {
                cache.truncate(STATE_DECL_CACHE_CAPACITY);
            }
        });
    }
    out
}

pub fn read_state_declarations_from_shared_code(
    code: &crate::SharedPageCode,
    id: Uuid,
    state: &str,
    viewport_width_px: f64,
) -> std::collections::BTreeMap<String, String> {
    let Some(target_state) = crate::css_ast::InteractionState::from_str_name(state) else {
        return std::collections::BTreeMap::new();
    };
    let css_doc = code.combined_css_ast();
    read_state_declarations_from_ast(
        &code.html,
        &css_doc,
        id,
        target_state,
        normalized_viewport_width(viewport_width_px),
    )
}

type StateDeclarations = std::collections::BTreeMap<
    (Uuid, crate::css_ast::InteractionState),
    std::collections::BTreeMap<String, String>,
>;
pub(crate) type RankedLayerStates =
    std::collections::BTreeMap<(Uuid, crate::css_ast::InteractionState), CascadeMap>;

fn state_values(declarations: CascadeMap) -> std::collections::BTreeMap<String, String> {
    declarations.into_iter().map(|(prop, (_, value))| (prop, value)).collect()
}

pub(crate) fn measured_layer_declarations(
    code: &crate::SharedPageCode, id: Uuid, width: f64, geometry: &BrowserLayerContainers,
) -> (DeclarationsMap, LayerPriorities, LayerVars) {
    let mut priorities = LayerPriorities::new();
    let mut vars = LayerVars::new();
    let declarations = cascade_declarations_from_ast(
        &code.html, &code.combined_css_ast(), width, true, true,
        Some(&mut priorities), Some(&mut vars), Some((id, geometry)),
    );
    (declarations, priorities, vars)
}

pub(crate) fn measured_raw_layer_declarations(
    code: &crate::SharedPageCode, id: Uuid, width: f64, geometry: &BrowserLayerContainers,
) -> DeclarationsMap {
    cascade_declarations_from_ast(
        &code.html, &code.combined_css_ast(), width, false, true, None, None, Some((id, geometry)),
    )
}

pub(crate) fn measured_ranked_layer_states(
    code: &crate::SharedPageCode, id: Uuid, width: f64, geometry: &BrowserLayerContainers,
) -> RankedLayerStates {
    cascade_layer_states(&code.html, &code.combined_css_ast(), &std::collections::BTreeSet::from([id]),
        None, normalized_viewport_width(width), Some((id, geometry)), None)
}

pub(crate) fn ranked_layer_states_for_width(
    code: &crate::SharedPageCode, ids: &std::collections::BTreeSet<Uuid>, width: f64,
) -> RankedLayerStates {
    if ids.is_empty() { return RankedLayerStates::new(); }
    cascade_layer_states(&code.html, &code.combined_css_ast(), ids, None, normalized_viewport_width(width), None, None)
}

pub(crate) fn read_ranked_layer_states_for_width(
    html: &str,
    css: &str,
    ids: &std::collections::BTreeSet<Uuid>,
    width: f64,
) -> RankedLayerStates {
    if ids.is_empty() {
        return RankedLayerStates::new();
    }
    let base = crate::css_ast::CssDocument::parse(css);
    let combined;
    let ast = if let Some(embedded) = inline_style_ast(html) {
        combined = crate::css_ast::CssDocument::merge_ordered([&embedded, &base]);
        &combined
    } else {
        &base
    };
    cascade_layer_states(html, ast, ids, None, normalized_viewport_width(width), None, None)
}

pub(crate) fn read_layer_states_for_width(
    html: &str,
    css: &str,
    ids: &std::collections::BTreeSet<Uuid>,
    width: f64,
) -> StateDeclarations {
    if ids.is_empty() {
        return StateDeclarations::new();
    }
    let base = crate::css_ast::CssDocument::parse(css);
    let combined;
    let ast = if let Some(embedded) = inline_style_ast(html) {
        combined = crate::css_ast::CssDocument::merge_ordered([&embedded, &base]);
        &combined
    } else {
        &base
    };
    cascade_layer_states(html, ast, ids, None, normalized_viewport_width(width), None, None)
        .into_iter().map(|(key, declarations)| (key, state_values(declarations))).collect()
}

fn read_state_declarations_from_ast(
    html: &str,
    css_doc: &crate::css_ast::CssDocument,
    id: Uuid,
    target_state: crate::css_ast::InteractionState,
    viewport_width_px: f64,
) -> std::collections::BTreeMap<String, String> {
    cascade_layer_states(html, css_doc, &std::collections::BTreeSet::from([id]),
        Some(target_state), viewport_width_px, None, None).remove(&(id, target_state))
        .map_or_else(Default::default, state_values)
}

pub(crate) fn wrapped_state_subjects(
    code: &crate::SharedPageCode, id: Uuid, state: crate::css_ast::InteractionState,
    width: f64, geometry: Option<&BrowserLayerContainers>,
) -> (CascadeMap,CascadeMap) {
    let ids=std::collections::BTreeSet::from([id]);
    let ast=code.combined_css_ast();
    let rank = |child| cascade_layer_states(&code.html,&ast,&ids,Some(state),
        normalized_viewport_width(width),geometry.map(|value|(id,value)),Some(child))
        .remove(&(id,state)).unwrap_or_default();
    (rank(false),rank(true))
}

fn cascade_layer_states(
    html: &str,
    css_doc: &crate::css_ast::CssDocument,
    ids: &std::collections::BTreeSet<Uuid>,
    only_state: Option<crate::css_ast::InteractionState>,
    viewport_width_px: f64,
    measurement: ContainerMeasurement<'_>,
    only_subject: Option<bool>,
) -> RankedLayerStates {
    use std::collections::BTreeMap;

    let doc = parse_layout_html_doc(html);
    let dom_index = doc.as_deref().map(DomSelectorIndex::build);
    let containers = doc.as_deref().zip(dom_index.as_ref())
        .map(|(doc, index)| container_styles(doc, index, css_doc, viewport_width_px)).unwrap_or_default();
    let mut cascaded = BTreeMap::<_, CascadeMap>::new();
    for (order, rule) in css_doc.rules.iter().enumerate() {
        if !rule.media_applies(viewport_width_px) { continue; }
        let mut rule_matches = BTreeMap::<_, (crate::css_ast::Specificity, usize)>::new();
        for arm in &rule.selectors {
            if arm.base_selector.is_empty() || arm.states.is_empty()
                || only_state.is_some_and(|state| !arm.states.contains(&state))
            {
                continue;
            }
            let mut insert = |id: Uuid, visual_child: bool, proximity: usize| {
                if !ids.contains(&id) { return; }
                for &state in &arm.states {
                    if only_state.is_none_or(|wanted| wanted == state) {
                        let specificity = rule_matches.entry(((id, state), visual_child)).or_default();
                        *specificity = (*specificity).max((arm.specificity, proximity));
                    }
                }
            };
            if let Some(id) = arm.state_placement_id.filter(|_| !rule.has_container_query() && !rule.has_scopes()) {
                insert(id, false, 0);
                if ids.len() == 1 && ids.contains(&id) { continue; }
            }
            if let (Some(doc), Some(index)) = (&doc, &dom_index) {
                for node in index.select(doc, scope_candidate_selector(rule, &arm.base_selector)).nodes() {
                    if is_model_slot(node) || !matches_container_queries(rule, *node, &containers, viewport_width_px, measurement) { continue; }
                    let Some(proximity) = scope_rank(&rule.scopes, doc, index, *node, &arm.base_selector) else { continue; };
                    let layer_id = |node: dom_query::Node<'_>| {
                        node.attr("data-d").or_else(|| node.attr("data-desegnos-id"))
                            .and_then(|value| Uuid::parse_str(&value).ok())
                    };
                    if let Some(id) = layer_id(*node) {
                        insert(id, false, proximity);
                    } else if node.has_name("img")
                        && let Some(parent) = node.parent()
                        && parent.has_name("picture")
                        && let Some(id) = layer_id(parent)
                    {
                        insert(id, true, proximity);
                    } else if ["button", "a", "input", "select", "textarea"].iter()
                        .any(|name| node.has_name(name))
                        && let Some(parent) = node.parent()
                        && parent.children().iter().filter(|child| child.is_element()).count() == 1
                        && let Some(id) = layer_id(parent)
                    {
                        insert(id, true, proximity);
                    }
                }
            }
        }
        for ((key, visual_child), (specificity, proximity)) in rule_matches {
            if only_subject.is_some_and(|subject| subject != visual_child) { continue; }
            let target = cascaded.entry(key).or_default();
            for (didx, decl) in rule.declarations.iter().enumerate() {
                if visual_child && !is_wrapper_propagated_property(&decl.property)
                    && !matches!(decl.property.as_str(),"transform"|"scale"|"translate"|"rotate") { continue; }
                insert_cascaded_with_scope(target, decl.property.clone(), &decl.value, decl.important,
                    false, rule.layer_rank, specificity, proximity, (order, didx));
            }
        }
    }
    cascaded
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PseudoDecoration {
    pub pseudo: &'static str,
    pub hover_triggered: bool,
    pub enabled: bool,
}

pub fn read_pseudo_decorations(html: &str, css: &str, id: Uuid) -> Vec<PseudoDecoration> {
    let doc = parse_layout_html_doc(html);
    let mut combined_css = String::new();
    if let Some(doc) = &doc {
        for style_node in doc.select("style").nodes() {
            combined_css.push_str(&style_node.text());
            combined_css.push('\n');
        }
    }
    combined_css.push_str(css);
    let node_matches = |node: dom_query::Node<'_>| {
        ["data-d", "data-desegnos-id"].into_iter().any(|attr| {
            node.attr(attr)
                .and_then(|v| Uuid::parse_str(&v).ok())
                == Some(id)
        })
    };
    let mut dom_index: Option<DomSelectorIndex<'_>> = None;
    let mut found = [(false, false), (false, false)];

    for block in crate::page_code::scan_blocks(&combined_css) {
        let header = combined_css[block.header_start..block.header_end].trim();
        if header.starts_with('@') {
            continue;
        }
        let decls = crate::page_code::parse_declarations(
            &combined_css[block.body_start..block.body_end],
        );
        if decls.is_empty() {
            continue;
        }
        let is_suppression_only = decls.iter().all(|(prop, val)| {
            matches!(prop.to_ascii_lowercase().as_str(), "display" | "content")
                && strip_important(val).eq_ignore_ascii_case("none")
        });
        for part in header.split(',') {
            let trimmed = part.trim();
            let (rest, idx) = if let Some(r) = trimmed
                .strip_suffix("::before")
                .or_else(|| trimmed.strip_suffix(":before"))
            {
                (r.trim(), 0usize)
            } else if let Some(r) = trimmed
                .strip_suffix("::after")
                .or_else(|| trimmed.strip_suffix(":after"))
            {
                (r.trim(), 1usize)
            } else {
                continue;
            };
            if rest.is_empty() {
                continue;
            }
            let (base_sel, is_hover) = if let Some(r) = rest.strip_suffix(":hover") {
                (r.trim(), true)
            } else if let Some(r) = rest
                .strip_suffix(":focus-visible")
                .or_else(|| rest.strip_suffix(":focus-within"))
                .or_else(|| rest.strip_suffix(":focus"))
                .or_else(|| rest.strip_suffix(":active"))
            {
                (r.trim(), false)
            } else {
                (rest, false)
            };
            if base_sel.is_empty() {
                continue;
            }
            let direct = placement_selector(base_sel).is_some_and(|(sel_id, _)| sel_id == id);
            if direct && is_suppression_only {
                continue;
            }
            let applies = if direct {
                true
            } else if let Some(doc) = &doc {
                let idx_dom = dom_index.get_or_insert_with(|| DomSelectorIndex::build(doc));
                idx_dom
                    .select(doc, base_sel)
                    .nodes()
                    .iter()
                    .any(|n| !is_model_slot(n) && node_matches(*n))
            } else {
                false
            };
            if applies {
                found[idx].0 = true;
                found[idx].1 |= is_hover;
            }
        }
    }

    let mut out = Vec::new();
    for (idx, pseudo) in [(0usize, "before"), (1usize, "after")] {
        if !found[idx].0 {
            continue;
        }
        let managed = crate::page_code::read_managed_css(css, &format!("{id}::{pseudo}"), None);
        let disabled = managed
            .get("display")
            .is_some_and(|v| strip_important(v).eq_ignore_ascii_case("none"))
            || managed
                .get("content")
                .is_some_and(|v| strip_important(v).eq_ignore_ascii_case("none"));
        out.push(PseudoDecoration {
            pseudo,
            hover_triggered: found[idx].1,
            enabled: !disabled,
        });
    }
    out
}

fn hover_effect_from_decls(decls: &std::collections::BTreeMap<String, String>) -> &'static str {
    let transform = decls
        .get("transform")
        .map(|v| v.to_ascii_lowercase())
        .unwrap_or_default();
    if transform.contains("translatey(-") {
        return "lift";
    }
    if decls
        .get("translate")
        .is_some_and(|v| v.split_whitespace().nth(1).is_some_and(|y| y.starts_with('-')))
    {
        return "lift";
    }
    if transform.contains("scale(1.")
        || decls
            .get("scale")
            .is_some_and(|v| v.trim().starts_with("1.") || v.trim().starts_with("10"))
    {
        return "scale";
    }
    if decls.contains_key("opacity") {
        return "fade";
    }
    if !decls.is_empty() { "custom" } else { "none" }
}

pub fn read_hover_effect_for_element(html: &str, css: &str, id: Uuid) -> &'static str {
    let exact = crate::page_code::read_hover_effect(css, &id.to_string());
    if exact != "none" {
        return exact;
    }
    let decls = read_state_declarations(html, css, id, "hover");
    hover_effect_from_decls(&decls)
}

pub fn read_hover_effect_from_shared_code(
    code: &crate::SharedPageCode,
    id: Uuid,
    viewport_width_px: f64,
) -> &'static str {
    let exact = crate::page_code::read_hover_effect(&code.css, &id.to_string());
    if exact != "none" {
        return exact;
    }
    let decls = read_state_declarations_from_shared_code(code, id, "hover", viewport_width_px);
    hover_effect_from_decls(&decls)
}

pub(crate) fn is_element_absolutely_positioned(
    html: &str,
    css: &str,
    id: Uuid,
    viewport_width_px: f64,
) -> bool {
    let decls = declarations_by_id_cached_for_width(html, css, viewport_width_px);
    decls
        .get(&id)
        .and_then(|map| map.get("position"))
        .is_some_and(|v| {
            matches!(
                strip_important(v).trim().to_ascii_lowercase().as_str(),
                "absolute" | "fixed"
            )
        })
}

pub(crate) fn inherited_placement_css(css: &str, html: &str, elements: &[Element]) -> String {
    use std::collections::BTreeMap;
    use std::fmt::Write as _;

    let moved: BTreeMap<_, _> = placements_by_id(css)
        .into_iter()
        .filter_map(|(id, placement)| {
            (placement.x != 0. || placement.y != 0.).then_some((id, [placement.x, placement.y]))
        })
        .collect();
    if moved.is_empty() {
        return String::new();
    }

    fn offsets(
        elements: &[Element],
        moved: &BTreeMap<Uuid, [f64; 2]>,
        parent: [f64; 2],
        nodes: &mut BTreeMap<Uuid, [f64; 2]>,
        has_moved_parent: &mut bool,
    ) {
        for layer in elements {
            let [x, y] = moved.get(&layer.id).copied().unwrap_or_default();
            let total = [parent[0] + x, parent[1] + y];
            nodes.insert(layer.id, total);
            *has_moved_parent |= total != [0., 0.] && !layer.children.is_empty();
            offsets(&layer.children, moved, total, nodes, has_moved_parent);
        }
    }
    let mut expected = BTreeMap::new();
    let mut has_moved_parent = false;
    offsets(elements, &moved, [0., 0.], &mut expected, &mut has_moved_parent);
    if !has_moved_parent {
        return String::new();
    }

    let id_for = |node: dom_query::Node<'_>| {
        node.attr("data-d").or_else(|| node.attr("data-desegnos-id"))
            .and_then(|id| Uuid::parse_str(&id).ok())
    };
    let document = dom_query::Document::from(html);
    let mut additions = String::new();
    for node in document.select("[data-d],[data-desegnos-id]").nodes() {
        let Some((id, [x, y])) = id_for(*node).and_then(|id| expected.get(&id).map(|at| (id, *at))) else {
            continue;
        };
        let parent = node.ancestors_it(None)
            .find_map(|ancestor| id_for(ancestor).and_then(|id| expected.get(&id)))
            .copied().unwrap_or_default();
        let offset = [x - parent[0], y - parent[1]];
        if offset != moved.get(&id).copied().unwrap_or_default() {
            writeln!(additions,
                "\n[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]{{translate:{}px {}px!important;}}",
                offset[0], offset[1],
            ).expect("writing to a string");
        }
    }
    additions
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AuthoredButtonCopy {
    model: Element,
    markup: String,
    parent: Vec<ParentTag>,
    semantic: String,
    rules: Vec<String>,
    listener: Option<String>,
    placement: Placement,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct ParentTag {
    name: String,
    attrs: Vec<(String, String)>,
}

impl ParentTag {
    fn of(node: dom_query::Node<'_>) -> Option<Self> {
        let name = node.node_name()?.to_string();
        let mut attrs: Vec<_> = node.attrs().iter()
            .map(|attr| (attr.name.local.to_string(), attr.value.to_string()))
            .collect();
        attrs.sort_unstable();
        Some(Self { name, attrs })
    }
}

fn parent_path(mut node: dom_query::Node<'_>) -> Option<Vec<ParentTag>> {
    let mut path = Vec::new();
    loop {
        let tag = ParentTag::of(node)?;
        let body = tag.name == "body";
        path.push(tag);
        if body {
            path.reverse();
            return Some(path);
        }
        node = node.parent()?;
    }
}

fn cannot_copy() -> Error {
    Error("This artwork depends on authored HTML, CSS, or JavaScript that can’t be copied safely. Duplicate it in Code.".into())
}

fn authored_selector(id: Uuid) -> String {
    format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#)
}

fn copy_button_node(node: dom_query::Node<'_>, source: Uuid) -> bool {
    node.node_name().as_deref() == Some("button")
        && node.attrs().iter().all(|attr| matches!(attr.name.local.as_ref(),
            "id" | "class" | "data-d" | "data-desegnos-id" | "type" | "disabled" | "title" | "aria-label"))
        && !node.descendants_it().any(|child| child.node_name().is_some_and(|name|
            !matches!(name.as_ref(), "span" | "strong" | "em" | "b" | "i" | "small")
            || child.attrs().iter().any(|attr| attr.name.local.as_ref() != "class")))
        && ["data-d", "data-desegnos-id"].iter().all(|attr| {
            node.attr(attr).is_none_or(|value| value.as_ref() == source.to_string())
        })
}

impl crate::Project {
    pub fn copy_has_authored_markup(&self, id: Uuid) -> bool {
        let Some((_, layout, _)) = self.element_with_size(id) else {
            return false;
        };
        let Some(code) = layout
            .code()
            .filter(|code| !code.html.trim().is_empty())
        else {
            return false;
        };
        any_author_hook(&code.html, &self.element_subtree_ids(id))
    }

    pub fn capture_authored_button(
        &self,
        page: Uuid,
        size: Uuid,
        source: Uuid,
    ) -> Result<AuthoredButtonCopy> {
        let layout = self.page(page)?.size(size).ok_or_else(cannot_copy)?;
        let model = layout.elements().iter().find(|e| e.id == source).ok_or_else(cannot_copy)?;
        if !model.children.is_empty() || model.link.is_some() || model.image.is_some() {
            return Err(cannot_copy());
        }
        let code = layout.code().ok_or_else(cannot_copy)?;
        let doc = dom_query::Document::from(code.html.as_str());
        let nodes = doc.select(&authored_selector(source));
        let [node] = nodes.nodes() else { return Err(cannot_copy()); };
        if !copy_button_node(*node, source)
            || doc.select("script,style,link[rel=stylesheet],form,template:not([data-desegnos-model]),noscript").exists()
        {
            return Err(cannot_copy());
        }
        let parent = node.parent().and_then(parent_path).ok_or_else(cannot_copy)?;
        let semantic = node.attr("id").ok_or_else(cannot_copy)?.to_string();
        if !valid_semantic_id(&semantic) || mentions_id(&code.html, &semantic) != 1 {
            return Err(cannot_copy());
        }

        use lightningcss::{rules::CssRule, stylesheet::StyleSheet, traits::ToCss};
        let (placement, placed) = Placement::read(&code.css, source);
        let mut cloneable_css = code.css.clone();
        if let Some(placed) = placed {
            cloneable_css.replace_range(placed, "");
        }
        let sheet = StyleSheet::parse(&cloneable_css, Default::default())
            .map_err(|_| cannot_copy())?;
        let selector = format!("#{semantic}");
        let mut rules = Vec::new();
        for rule in &sheet.rules.0 {
            if let CssRule::Style(style) = rule
                && style.selectors.to_css_string(Default::default()).map_err(|_| cannot_copy())? == selector
            {
                rules.push(rule.to_css_string(Default::default()).map_err(|_| cannot_copy())?);
            }
        }
        let normalized = sheet.to_css(Default::default()).map_err(|_| cannot_copy())?.code;
        if mentions_id(&normalized, &semantic) != rules.len() || cloneable_css.contains(&source.to_string()) {
            return Err(cannot_copy());
        }
        let listener = clone_click_binding(&code.js, &semantic, &semantic).ok_or_else(cannot_copy)?;
        Ok(AuthoredButtonCopy {
            model: model.clone(),
            markup: node.html().to_string(),
            parent,
            semantic,
            rules,
            listener,
            placement,
        })
    }

    #[cfg(feature = "legacy-layout-fixtures")]
    pub(crate) fn paste_authored_button(
        &mut self,
        page: Uuid,
        size: Uuid,
        artwork: AuthoredButtonCopy,
        copy: Uuid,
        offset: f64,
    ) -> Result<()> {
        let AuthoredButtonCopy { mut model, markup, parent, semantic, rules, listener, mut placement } =
            artwork;
        let layout = self.page(page)?.size(size).ok_or_else(cannot_copy)?;
        let document_only = layout.document_source().is_some();
        let before = layout.code().ok_or_else(cannot_copy)?.clone();
        let mut code = (*before).clone();
        let source = model.id;
        if !valid_semantic_id(&semantic)
            || !model.children.is_empty() || model.link.is_some() || model.image.is_some()
            || copy.is_nil()
        {
            return Err(cannot_copy());
        }
        let cloned_id = format!("{semantic}-{}", copy.simple());
        let snapshot = dom_query::Document::from(markup.as_str());
        let button = snapshot.select(&authored_selector(source));
        let [button] = button.nodes() else { return Err(cannot_copy()); };
        if !copy_button_node(*button, source) || button.attr("id").as_deref() != Some(semantic.as_str()) {
            return Err(cannot_copy());
        }
        button.set_attr("id", &cloned_id);
        for attr in ["data-d", "data-desegnos-id"] {
            if button.attr(attr).is_some() {
                button.set_attr(attr, &copy.to_string());
            }
        }

        let markup = button.html();
        let html = insert_button_html(&code.html, &markup, source, copy, &cloned_id, &parent)?;
        let script = listener.as_deref().map(|script| {
            let script = clone_click_binding(script, &semantic, &cloned_id)
                .flatten().ok_or_else(cannot_copy)?;
            bind_before_page_script(&code.js, &script)
        }).transpose()?;
        let before_rect = model.rect;
        model.id = copy;
        model.rect.x += offset;
        model.rect.y += offset;
        crate::elements::validate_element_rect(&model.rect)?;
        placement.moved(before_rect, model.rect);

        let selector = format!("#{semantic}");
        let new = format!("#{cloned_id}");
        for rule in rules {
            code.css.push('\n');
            code.css.push_str(&rule.replacen(&selector, &new, 1));
        }
        code.css.push_str(&placement.rule(copy));
        if let Some(script) = script {
            code.js = script;
        }
        code.html = html;
        let index = layout.elements().iter().position(|e| e.id == source)
            .map_or(layout.elements().len(), |i| i + 1);
        if document_only {
            self.publish_legacy_clipboard_document(page, size, &before, code, vec![
                crate::CanvasInsertion {
                    page_id: page, size_id: Some(size), parent_id: None, index,
                    elements: vec![model],
                },
            ])
        } else {
            let layout = self.page_mut(page)?.size_mut(size).ok_or_else(cannot_copy)?;
            layout.try_replace_file_code(Some(code.into()))?;
            layout.legacy_model_mut().ok_or_else(cannot_copy)?.insert(index, model);
            Ok(())
        }
    }
}

#[cfg(feature = "legacy-layout-fixtures")]
fn insert_button_html(
    html: &str,
    markup: &str,
    source: Uuid,
    copy: Uuid,
    semantic: &str,
    parents: &[ParentTag],
) -> Result<String> {
    let doc = dom_query::Document::from(html);
    let missing = || Error("The original HTML container changed. Restore it or paste this artwork in Code.".into());
    if doc.select(&authored_selector(copy)).exists() || doc.select(&format!("#{semantic}")).exists() {
        return Err(cannot_copy());
    }
    let hook = doc.select(&authored_selector(source));
    let anchor = match hook.nodes() {
        [node] if node.parent().and_then(parent_path).as_deref() == Some(parents) => Some(*node),
        _ => None,
    };
    let offset = if let Some(node) = anchor {
        node.after_html(markup);
        crate::focused_page_html(html, &[source]).first().map(|focused| {
            focused.element.as_ptr() as usize - html.as_ptr() as usize + focused.element.len()
        })
    } else {
        let [body, rest @ ..] = parents else { return Err(missing()); };
        let roots = doc.select("body");
        let [root] = roots.nodes() else { return Err(missing()); };
        if ParentTag::of(*root).as_ref() != Some(body) {
            return Err(missing());
        }
        let mut candidates = vec![*root];
        for expected in rest {
            candidates = candidates.into_iter().flat_map(|node| node.children())
                .filter(|node| ParentTag::of(*node).as_ref() == Some(expected))
                .collect();
        }
        let [parent] = candidates.as_slice() else { return Err(missing()); };
        parent.append_html(markup);
        html.to_ascii_lowercase().rfind(&format!("</{}", parents.last().ok_or_else(missing)?.name))
    };
    let expected = doc.html();
    let matches = |candidate: &str| {
        let parsed = dom_query::Document::from(candidate);
        parsed.quirks_mode.get() == doc.quirks_mode.get() && parsed.html() == expected
    };
    if let Some(at) = offset {
        let mut candidate = html.to_owned();
        candidate.insert_str(at, markup);
        if matches(&candidate) {
            return Ok(candidate);
        }
    }
    if !doc.select("noscript,template:not([data-desegnos-model])").exists() && matches(expected.as_ref()) {
        return Ok(expected.to_string());
    }
    Err(missing())
}

pub(crate) fn bind_before_page_script(js: &str, script: &str) -> Result<String> {
    use swc_common::{FileName, SourceMap, Spanned};
    use swc_ecma_ast::{Expr, Lit, Stmt};
    let map = SourceMap::default();
    let file = map.new_source_file(FileName::Custom("authored.js".into()).into(), js.to_owned());
    let mut errors = Vec::new();
    let parsed = swc_ecma_parser::parse_file_as_script(
        &file, swc_ecma_parser::Syntax::Es(Default::default()),
        swc_ecma_ast::EsVersion::latest(), None, &mut errors,
    ).map_err(|_| cannot_copy())?;
    if !errors.is_empty() {
        return Err(cannot_copy());
    }
    let directive = parsed.body.iter().take_while(|stmt| {
        matches!(stmt, Stmt::Expr(expr) if matches!(&*expr.expr, Expr::Lit(Lit::Str(_))))
    }).last();
    let at = directive.map(|stmt| stmt.span_hi().0.saturating_sub(file.start_pos.0) as usize)
        .or_else(|| parsed.shebang.is_some().then(|| js.find('\n').map_or(js.len(), |at| at + 1)))
        .unwrap_or(0);
    let mut output = js.to_owned();
    output.insert_str(at, script);
    Ok(output)
}

fn is_id_character(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
}

fn mentions_id(text: &str, id: &str) -> usize {
    text.match_indices(id)
        .filter(|(at, _)| {
            !text[..*at].bytes().next_back().is_some_and(is_id_character)
                && !text[*at + id.len()..]
                    .bytes()
                    .next()
                    .is_some_and(is_id_character)
        })
        .count()
}

fn listener_receiver(expr: &swc_ecma_ast::Expr) -> Option<(&swc_ecma_ast::MemberExpr, &[swc_ecma_ast::ExprOrSpread])> {
    use swc_ecma_ast::{Callee, Expr, OptChainBase};
    match expr {
        Expr::OptChain(chain) => {
            let OptChainBase::Call(call) = &*chain.base else { return None };
            let Expr::OptChain(receiver) = &*call.callee else { return None };
            let OptChainBase::Member(member) = &*receiver.base else { return None };
            Some((member, &call.args))
        }
        Expr::Call(call) => {
            let Callee::Expr(callee) = &call.callee else { return None };
            let Expr::Member(member) = &**callee else { return None };
            Some((member, &call.args))
        }
        _ => None,
    }
}

fn literal_dom_query(expr: &swc_ecma_ast::Expr) -> Option<(&str, &swc_ecma_ast::ExprOrSpread)> {
    use swc_ecma_ast::{Callee, Expr};
    let Expr::Call(query) = expr else { return None };
    let Callee::Expr(callee) = &query.callee else { return None };
    let Expr::Member(method) = &**callee else { return None };
    let [selector] = query.args.as_slice() else { return None };
    (method.obj.as_ident()?.sym.as_ref() == "document").then_some((member_name(method)?, selector))
}

pub(crate) fn remove_layer_listeners(
    js: &str, hooks: &crate::page_code::RemovedHooks<'_>, removed: &mut dyn FnMut(&str),
) -> Option<String> {
    use swc_common::{FileName, SourceMap, Spanned};
    use swc_ecma_ast::{Expr, Lit, Stmt};
    if !js.contains("addEventListener") {
        return None;
    }
    let map = SourceMap::default();
    let file = map.new_source_file(FileName::Custom("authored.js".into()).into(), js.to_owned());
    let mut errors = Vec::new();
    let script = swc_ecma_parser::parse_file_as_script(
        &file, swc_ecma_parser::Syntax::Es(Default::default()),
        swc_ecma_ast::EsVersion::latest(), None, &mut errors,
    ).ok()?;
    if !errors.is_empty() {
        return None;
    }
    let mut spans = Vec::new();
    for (i, stmt) in script.body.iter().enumerate() {
        let Stmt::Expr(expr) = stmt else { continue };
        let Some((listener, [event, callback])) = listener_receiver(&expr.expr) else { continue };
        if member_name(listener) != Some("addEventListener") || string_arg(event).is_none()
            || callback.spread.is_some() || !matches!(&*callback.expr, Expr::Arrow(_) | Expr::Fn(_))
        {
            continue;
        }
        let Some((query, selector)) = literal_dom_query(&listener.obj) else { continue };
        let Some(selector) = string_arg(selector) else { continue };
        let owned = match query {
            "getElementById" => hooks.html_ids.contains(selector),
            "querySelector" => hooks.owns_query(selector),
            _ => false,
        };
        if owned {
            let start = stmt.span_lo().0.checked_sub(file.start_pos.0)? as usize;
            let end = stmt.span_hi().0.checked_sub(file.start_pos.0)? as usize;
            removed(js.get(start..end)?);
            let separator = if i == 0 && script.body.get(1).is_none_or(|stmt| {
                !matches!(stmt, Stmt::Expr(expr) if matches!(&*expr.expr, Expr::Lit(Lit::Str(_))))
            }) || i + 1 == script.body.len() { "" } else { ";" };
            spans.push((start..end, separator));
        }
    }
    if spans.is_empty() { return None; }
    let mut clean = js.to_owned();
    for (range, separator) in spans.into_iter().rev() {
        clean.replace_range(range, separator);
    }
    Some(clean)
}

fn valid_semantic_id(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && id.bytes().all(is_id_character)
}

fn clone_click_binding(js: &str, original: &str, copy: &str) -> Option<Option<String>> {
    use swc_common::{FileName, SourceMap, Span};
    use swc_ecma_ast::{Expr, Lit, Stmt};
    let map = SourceMap::default();
    let file = map.new_source_file(FileName::Custom("authored.js".into()).into(), js.to_owned());
    let mut errors = Vec::new();
    let script = swc_ecma_parser::parse_file_as_script(
        &file,
        swc_ecma_parser::Syntax::Es(Default::default()),
        swc_ecma_ast::EsVersion::latest(),
        None,
        &mut errors,
    )
    .ok()?;
    if !errors.is_empty() {
        return None;
    }

    let range = |span: Span| {
        let start = span.lo.0.checked_sub(file.start_pos.0)? as usize;
        let end = span.hi.0.checked_sub(file.start_pos.0)? as usize;
        js.get(start..end)?;
        Some(start..end)
    };
    let mut duplicate = None;
    for stmt in script.body {
        if matches!(stmt, Stmt::Empty(_)) {
            continue;
        }
        let Stmt::Expr(stmt) = stmt else {
            return None;
        };
        if matches!(&*stmt.expr, Expr::Lit(Lit::Str(_))) {
            continue;
        }
        let (listener, args) = listener_receiver(&stmt.expr)?;
        let [event, callback] = args else {
            return None;
        };
        if member_name(listener)? != "addEventListener"
            || string_arg(event)? != "click"
            || callback.spread.is_some()
            || !independent_click_handler(&callback.expr)
        {
            return None;
        }
        let (method, selector) = literal_dom_query(&listener.obj)?;
        if method != "querySelector" {
            return None;
        }
        let id = string_arg(selector)?.strip_prefix('#')?;
        if !valid_semantic_id(id) {
            return None;
        }
        if id == original {
            if duplicate.is_some() {
                return None;
            }
            let Expr::Lit(Lit::Str(selector)) = &*selector.expr else {
                return None;
            };
            let stmt = range(stmt.span)?;
            let selector = range(selector.span)?;
            let copy_literal = serde_json::to_string(&format!("#{copy}")).ok()?;
            duplicate = Some(format!(
                "\n;{}{}{};",
                &js[stmt.start..selector.start],
                copy_literal,
                js[selector.end..stmt.end].trim_end_matches(';')
            ));
        }
    }
    Some(duplicate)
}

pub(crate) fn capture_element_js_listeners(
    js: &str,
    html_ids: &[String],
) -> Vec<(String, String)> {
    use swc_common::{FileName, SourceMap, Span};
    use swc_ecma_ast::{Expr, Stmt};
    if js.trim().is_empty() || html_ids.is_empty() || !js.contains("addEventListener") {
        return Vec::new();
    }
    let map = SourceMap::default();
    let file = map.new_source_file(FileName::Custom("authored.js".into()).into(), js.to_owned());
    let mut errors = Vec::new();
    let Ok(script) = swc_ecma_parser::parse_file_as_script(
        &file,
        swc_ecma_parser::Syntax::Es(Default::default()),
        swc_ecma_ast::EsVersion::latest(),
        None,
        &mut errors,
    ) else {
        return Vec::new();
    };
    if !errors.is_empty() {
        return Vec::new();
    }
    let range = |span: Span| {
        let start = span.lo.0.checked_sub(file.start_pos.0)? as usize;
        let end = span.hi.0.checked_sub(file.start_pos.0)? as usize;
        js.get(start..end)?;
        Some(start..end)
    };
    let mut out = Vec::new();
    for stmt in script.body {
        let Stmt::Expr(stmt) = stmt else {
            continue;
        };
        let Some((listener, args)) = listener_receiver(&stmt.expr) else {
            continue;
        };
        if member_name(listener) != Some("addEventListener") || args.len() < 2 {
            continue;
        }
        if string_arg(&args[0]).is_none()
            || args[1].spread.is_some()
            || !matches!(&*args[1].expr, Expr::Arrow(_) | Expr::Fn(_))
        {
            continue;
        }
        let Some((query, selector)) = literal_dom_query(&listener.obj) else {
            continue;
        };
        let Some(raw_sel) = string_arg(selector) else {
            continue;
        };
        let id = match query {
            "getElementById" => Some(raw_sel),
            "querySelector" => raw_sel.strip_prefix('#').filter(|s| valid_semantic_id(s)),
            _ => None,
        };
        if let Some(id) = id
            && html_ids.iter().any(|h| h == id)
            && let Some(stmt_range) = range(stmt.span)
        {
            out.push((id.to_owned(), js[stmt_range].to_owned()));
        }
    }
    out
}

pub(crate) fn remap_element_js_listener(
    stmt_js: &str,
    old_id: &str,
    new_id: &str,
) -> Option<String> {
    use swc_common::{FileName, SourceMap, Span};
    use swc_ecma_ast::{Expr, Lit, Stmt};
    let map = SourceMap::default();
    let file = map.new_source_file(
        FileName::Custom("authored.js".into()).into(),
        stmt_js.to_owned(),
    );
    let mut errors = Vec::new();
    let script = swc_ecma_parser::parse_file_as_script(
        &file,
        swc_ecma_parser::Syntax::Es(Default::default()),
        swc_ecma_ast::EsVersion::latest(),
        None,
        &mut errors,
    )
    .ok()?;
    if !errors.is_empty() {
        return None;
    }
    let range = |span: Span| {
        let start = span.lo.0.checked_sub(file.start_pos.0)? as usize;
        let end = span.hi.0.checked_sub(file.start_pos.0)? as usize;
        stmt_js.get(start..end)?;
        Some(start..end)
    };
    for stmt in script.body {
        let Stmt::Expr(stmt) = stmt else {
            continue;
        };
        let (listener, _) = listener_receiver(&stmt.expr)?;
        let (query, selector) = literal_dom_query(&listener.obj)?;
        let Expr::Lit(Lit::Str(sel_lit)) = &*selector.expr else {
            return None;
        };
        let expected = match query {
            "getElementById" => old_id.to_owned(),
            "querySelector" => format!("#{old_id}"),
            _ => return None,
        };
        if sel_lit.value.as_str() != Some(expected.as_str()) {
            return None;
        }
        let stmt_range = range(stmt.span)?;
        let sel_range = range(sel_lit.span)?;
        let replacement = match query {
            "getElementById" => new_id.to_owned(),
            "querySelector" => format!("#{new_id}"),
            _ => return None,
        };
        let copy_literal = serde_json::to_string(&replacement).ok()?;
        return Some(format!(
            "\n;{}{}{};",
            &stmt_js[stmt_range.start..sel_range.start],
            copy_literal,
            stmt_js[sel_range.end..stmt_range.end].trim_end_matches(';')
        ));
    }
    None
}

pub(crate) fn remap_group_listener_ids(
    js: &str, ids: &std::collections::BTreeMap<String, String>,
) -> Option<String> {
    use swc_common::{FileName, SourceMap, Span};
    use swc_ecma_ast::{CallExpr, Callee, Expr, Lit};
    use swc_ecma_visit::{Visit, VisitWith};
    let map = SourceMap::default();
    let file = map.new_source_file(FileName::Custom("clipboard-listener.js".into()).into(), js.to_owned());
    let mut errors = Vec::new();
    let script = swc_ecma_parser::parse_file_as_script(&file,
        swc_ecma_parser::Syntax::Es(Default::default()),
        swc_ecma_ast::EsVersion::latest(), None, &mut errors).ok()?;
    if !errors.is_empty() { return None; }
    struct Queries<'a> {
        ids: &'a std::collections::BTreeMap<String, String>,
        replacements: Vec<(Span, String)>,
        shadowed_document: bool,
        uncertain_query: bool,
    }
    impl Visit for Queries<'_> {
        fn visit_binding_ident(&mut self, ident: &swc_ecma_ast::BindingIdent) {
            self.shadowed_document |= ident.id.sym.as_ref() == "document";
        }
        fn visit_fn_decl(&mut self, decl: &swc_ecma_ast::FnDecl) {
            self.shadowed_document |= decl.ident.sym.as_ref() == "document";
            decl.visit_children_with(self);
        }
        fn visit_call_expr(&mut self, call: &CallExpr) {
            if let Callee::Expr(callee) = &call.callee
                && let Expr::Member(method) = &**callee
                && method.obj.as_ident().is_some_and(|ident| ident.sym.as_ref() == "document")
                && let Some(kind @ ("getElementById" | "querySelector" | "querySelectorAll")) = member_name(method)
            {
                let literal = if let [selector] = call.args.as_slice()
                    && selector.spread.is_none()
                    && let Expr::Lit(Lit::Str(literal)) = &*selector.expr
                { Some(literal) } else { None };
                if let Some(literal) = literal && let Some(raw) = literal.value.as_str() {
                    let token = if kind == "getElementById" {
                        Some((raw, ""))
                    } else {
                        raw.strip_prefix('#').filter(|id| valid_semantic_id(id)).map(|id| (id, "#"))
                    };
                    if let Some((id, prefix)) = token {
                        if let Some(new) = self.ids.get(id) && new != id {
                            self.replacements.push((literal.span, format!("{prefix}{new}")));
                        }
                    } else if self.ids.iter().any(|(old,new)| old != new && raw.contains(&format!("#{old}"))) {
                        self.uncertain_query = true;
                    }
                } else {
                    self.uncertain_query |= self.ids.iter().any(|(old,new)| old != new);
                }
            }
            call.visit_children_with(self);
        }
    }
    let mut queries = Queries { ids, replacements: vec![], shadowed_document: false, uncertain_query: false };
    script.visit_with(&mut queries);
    if queries.uncertain_query || queries.shadowed_document && !queries.replacements.is_empty() { return None; }
    queries.replacements.sort_unstable_by_key(|(span, _)| std::cmp::Reverse(span.lo));
    let mut out = js.to_owned();
    for (span, literal) in queries.replacements {
        let lo = span.lo.0.checked_sub(file.start_pos.0)? as usize;
        let hi = span.hi.0.checked_sub(file.start_pos.0)? as usize;
        out.get(lo..hi)?;
        out.replace_range(lo..hi, &serde_json::to_string(&literal).ok()?);
    }
    Some(format!("
;{};", out.trim().trim_end_matches(';')))
}

fn member_name(member: &swc_ecma_ast::MemberExpr) -> Option<&str> {
    Some(member.prop.as_ident()?.sym.as_ref())
}

fn string_arg(arg: &swc_ecma_ast::ExprOrSpread) -> Option<&str> {
    if arg.spread.is_some() {
        return None;
    }
    arg.expr.as_lit()?.as_str()?.value.as_str()
}

fn independent_click_handler(expr: &swc_ecma_ast::Expr) -> bool {
    use swc_ecma_ast::{
        ArrowFunctionBody, AssignOp, AssignTarget, Callee, Expr, Lit, Pat, SimpleAssignTarget, Stmt,
    };
    let Expr::Arrow(handler) = expr else {
        return false;
    };
    if handler.is_async || handler.is_generator {
        return false;
    }
    let parameter = match handler.params.as_slice() {
        [] => None,
        [Pat::Ident(id)] => Some(id.sym.as_ref()),
        _ => return false,
    };
    let action = |expr: &Expr| {
        if let Expr::Assign(assign) = expr
            && let AssignTarget::Simple(SimpleAssignTarget::Member(member)) = &assign.left
        {
            return assign.op == AssignOp::Assign
                && matches!(&*assign.right, Expr::Lit(Lit::Str(_)))
                && member_name(member) == Some("title")
                && member
                    .obj
                    .as_ident()
                    .is_some_and(|id| id.sym.as_ref() == "document");
        }
        let Expr::Call(call) = expr else {
            return false;
        };
        let Callee::Expr(callee) = &call.callee else {
            return false;
        };
        let Expr::Member(method) = &**callee else {
            return false;
        };
        let fn_name = member_name(method);
        if fn_name == Some("preventDefault") {
            return call.args.is_empty()
                && method
                    .obj
                    .as_ident()
                    .is_some_and(|id| Some(id.sym.as_ref()) == parameter);
        }
        let Expr::Member(classes) = &*method.obj else {
            return false;
        };
        let Expr::Member(target) = &*classes.obj else {
            return false;
        };
        member_name(classes) == Some("classList")
            && member_name(target) == Some("currentTarget")
            && target
                .obj
                .as_ident()
                .is_some_and(|id| Some(id.sym.as_ref()) == parameter)
            && matches!(fn_name, Some("add" | "remove" | "toggle"))
            && !call.args.is_empty()
            && (fn_name != Some("toggle") || call.args.len() == 1)
            && call.args.iter().all(|arg| string_arg(arg).is_some())
    };
    match &*handler.body {
        ArrowFunctionBody::Expr(expr) => action(expr),
        ArrowFunctionBody::FunctionBody(body) => body
            .stmts
            .iter()
            .all(|stmt| matches!(stmt, Stmt::Expr(expr) if action(&expr.expr))),
    }
}


#[cfg(test)]
mod placement_tests {
    use super::*;
    use crate::ElementKind;

    #[test]
    fn flat_html_children_add_parent_placement_but_nested_children_do_not() {
        let rect = Rect { x: 0., y: 0., width: 80., height: 80. };
        let mut parent = crate::empty_element(ElementKind::Box, rect);
        let child = crate::empty_element(ElementKind::Box, rect);
        let ids = (parent.id, child.id);
        parent.children.push(child);
        let parent_rule = Placement { x: 544., y: 8., ..Default::default() }.rule(ids.0);
        let child_rule = Placement { x: 12., y: -3., ..Default::default() }.rule(ids.1);
        let css = format!("{parent_rule}{child_rule}");
        let (a, b) = ids;
        let nested = format!("<div data-d=\"{a}\"><span data-desegnos-id=\"{b}\"></span></div>");
        let flat = format!("<div data-d=\"{a}\"></div><span data-desegnos-id=\"{b}\"></span>");
        assert!(inherited_placement_css(&css, &nested, &[parent.clone()]).is_empty());
        let extra = inherited_placement_css(&css, &flat, &[parent]);
        assert_eq!(extra, format!("\n[data-d=\"{b}\"],[data-desegnos-id=\"{b}\"]{{translate:556px 5px!important;}}\n"));
    }

    #[test]
    fn resolve_element_style_imports_box_shadow_variants_and_drop_shadow() {
        let base = crate::empty_element(
            ElementKind::Button,
            Rect { x: 0., y: 0., width: 120., height: 40. },
        )
        .style;
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let html = format!(
            "<button data-d=\"{a}\" class=\"ring-btn\">A</button>\
             <div data-d=\"{b}\"><button class=\"wrapped-btn\">B</button></div>\
             <button data-d=\"{c}\" class=\"drop-btn\">C</button>"
        );
        let css = "\
            .desegnos-page .ring-btn { --glow: color-mix(in srgb, #6366f1 40%, transparent); box-shadow: 0 0 0 1px rgba(255,255,255,0.1), 0 8px 24px var(--glow); }\
            @layer components { .desegnos-page .wrapped-btn { box-shadow: var(--missing, 2px 6px 16px rgba(0, 0, 0, 0.25)); } }\
            .desegnos-page .drop-btn { filter: drop-shadow(0 4px 12px rgba(15, 23, 42, 0.5)); }\
        ";
        let sa = resolve_element_style_from_code(&html, css, a, &base);
        assert_eq!(sa.shadow.x, 0.0);
        assert_eq!(sa.shadow.y, 8.0);
        assert_eq!(sa.shadow.blur, 24.0);
        assert_eq!(sa.shadow.color.as_deref(), Some("#6366f166"));

        let sb = resolve_element_style_from_code(&html, css, b, &base);
        assert_eq!(sb.shadow.x, 2.0);
        assert_eq!(sb.shadow.y, 6.0);
        assert_eq!(sb.shadow.blur, 16.0);
        assert_eq!(sb.shadow.color.as_deref(), Some("#00000040"));

        let sc = resolve_element_style_from_code(&html, css, c, &base);
        assert_eq!(sc.shadow.x, 0.0);
        assert_eq!(sc.shadow.y, 4.0);
        assert_eq!(sc.shadow.blur, 12.0);
        assert_eq!(sc.shadow.color.as_deref(), Some("#0f172a80"));
    }

    #[test]
    fn place_merges_translate_into_existing_visual_id_rule() {
        let id = Uuid::new_v4();
        let mut code = PageCode {
            html: format!("<button data-d=\"{id}\">Download</button>"),
            css: format!(
                "[data-d=\"{id}\"] {{\n  background: #9ed4a8;\n  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.3);\n}}"
            ),
            js: String::new(),
        };
        let r1 = Rect { x: 100., y: 100., width: 140., height: 44. };
        let r2 = Rect { x: 160., y: 120., width: 140., height: 44. };
        let r3 = Rect { x: 200., y: 90., width: 140., height: 44. };
        place(&mut code, id, r1, r2).unwrap();
        assert!(!code.css.contains("desegnos-position:"), "should merge into visual rule");
        assert!(code.css.contains("background: #9ed4a8;"));
        assert!(code.css.contains("box-shadow: 0 8px 24px rgba(0, 0, 0, 0.3);"));
        assert!(code.css.contains("translate: 60px 20px !important;"));

        place(&mut code, id, r2, r3).unwrap();
        assert!(!code.css.contains("desegnos-position:"));
        assert!(code.css.contains("background: #9ed4a8;"));
        assert!(code.css.contains("translate: 100px -10px !important;"));
    }

    #[test]
    fn declarations_cache_reuses_identical_code_and_invalidates_on_edit() {
        let id = Uuid::new_v4();
        let html = format!("<button class=\"cta\" data-d=\"{id}\">Launch</button>");
        let css = ".cta { background-color: #224466; color: #ffffff; }";
        let first = declarations_by_id_cached(&html, css);
        let second = declarations_by_id_cached(&html, css);
        assert!(std::rc::Rc::ptr_eq(&first, &second));
        assert_eq!(*first, declarations_by_id(&html, css));

        let updated_css = ".cta { background-color: #aa1122; color: #ffffff; }";
        let third = declarations_by_id_cached(&html, updated_css);
        assert!(!std::rc::Rc::ptr_eq(&first, &third));
        assert_eq!(*third, declarations_by_id(&html, updated_css));
        assert_eq!(
            third.get(&id).and_then(|m| m.get("background-color")).map(String::as_str),
            Some("#aa1122")
        );
    }

    #[test]
    fn resolve_style_imports_oklch_oklab_color_srgb_and_percent_radius() {
        let base = crate::empty_element(
            ElementKind::Box,
            Rect { x: 0., y: 0., width: 48., height: 48. },
        )
        .style;
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let html = format!(
            "<div data-d=\"{a}\" class=\"avatar\">A</div>\
             <div data-d=\"{b}\" class=\"pill\">B</div>\
             <div data-d=\"{c}\" class=\"badge\">C</div>"
        );
        let css = "\
            .avatar { width: 48px; height: 48px; border-radius: 50%; background: oklch(0.62 0.21 255); color: oklab(1 0 0); }\
            .pill { background-color: color(srgb 1 0.5 0); border-radius: 50%; }\
            .badge { background-color: oklch(0.5 0.15 145 / 50%); }\
        ";
        let sa = resolve_element_style_from_code(&html, css, a, &base);
        assert_eq!(sa.radius, 24.0);
        assert!(sa.fill.as_deref().is_some_and(|h| h.starts_with('#') && h.len() == 7));
        assert_eq!(sa.text_style.color, "#ffffff");

        let sb = resolve_element_style_from_code(&html, css, b, &base);
        assert_eq!(sb.fill.as_deref(), Some("#ff8000"));
        assert_eq!(sb.radius, 50.0);

        let sc = resolve_element_style_from_code(&html, css, c, &base);
        assert!(sc.fill.as_deref().is_some_and(|h| h.starts_with('#') && h.len() == 9));
    }

    #[test]
    fn declarations_respect_media_specificity_and_scoped_css_vars() {
        let base = crate::empty_element(
            ElementKind::Box,
            Rect { x: 0., y: 0., width: 200., height: 100. },
        )
        .style;
        let id = Uuid::new_v4();
        let html = format!(
            "<!doctype html><html class=\"dark\"><body>\
             <section data-theme=\"dark\">\
               <div id=\"card\" class=\"panel\" data-d=\"{id}\">Hello</div>\
             </section></body></html>"
        );
        let css = "\
            :root { --surface: #ffffff; --ink: #111111; }\
            .dark { --surface: #0f172a; }\
            [data-theme=\"dark\"] { --ink: #f8fafc; }\
            #card.panel { background-color: var(--surface); color: var(--ink); }\
            div { background-color: #ef4444; color: #000000; }\
            @media (min-width: 768px) { .panel { border-radius: 16px; } }\
            @media print { .panel { border-radius: 0px; } }\
        ";
        let style = resolve_element_style_from_code(&html, css, id, &base);
        assert_eq!(style.fill.as_deref(), Some("#0f172a"));
        assert_eq!(style.text_style.color, "#f8fafc");
        assert_eq!(style.radius, 16.0);
    }

    #[test]
    fn resolve_style_reads_patched_wrapped_control_inspector_css() {
        let base = crate::empty_element(
            ElementKind::Button,
            Rect { x: 0., y: 0., width: 140., height: 44. },
        )
        .style;
        let id = Uuid::new_v4();
        let html = format!("<div data-d=\"{id}\"><button class=\"cta\">Buy</button></div>");
        let mut css = ".cta { background-color: #111111; border-radius: 4px; }\n".to_owned();
        let mut changes = std::collections::BTreeMap::new();
        changes.insert("background-color".into(), Some("#2563eb".into()));
        changes.insert("border-radius".into(), Some("calc(12 * var(--desegnos-unit,1px))".into()));
        crate::page_code::patch_inspector_css(&mut css, id, changes);

        let style = resolve_element_style_from_code(&html, &css, id, &base);
        assert_eq!(style.fill.as_deref(), Some("#2563eb"));
        assert_eq!(style.radius, 12.0);
    }

    #[test]
    fn resolve_style_imports_shadow_stack_spread_and_layer_backdrop_blur() {
        let base = crate::empty_element(
            ElementKind::Button,
            Rect { x: 0., y: 0., width: 160., height: 48. },
        )
        .style;
        let direct_id = Uuid::new_v4();
        let wrapped_id = Uuid::new_v4();
        let html = format!(
            "<button data-d=\"{direct_id}\" class=\"download primary\">Go</button>\
             <div data-d=\"{wrapped_id}\"><button class=\"glass primary\">Glass</button></div>"
        );
        let css = "\
            .download.primary {\
                box-shadow: 0px 4px 12px 3px #00000055, inset 0px 0px 6px 2px #444444cc;\
                filter: brightness(1.1) blur(18px);\
            }\
            .glass.primary {\
                backdrop-filter: saturate(1.4) blur(18px);\
                opacity: .55;\
            }\
        ";

        let direct = resolve_element_style_from_code(&html, css, direct_id, &base);
        assert_eq!(direct.shadow.x, 0.0);
        assert_eq!(direct.shadow.y, 4.0);
        assert_eq!(direct.shadow.blur, 12.0);
        assert_eq!(direct.shadow.spread, 3.0);
        assert!(!direct.shadow.inset);
        assert_eq!(direct.shadow.color.as_deref(), Some("#00000055"));
        assert_eq!(direct.shadows.len(), 1);
        assert!(direct.shadows[0].inset);
        assert_eq!(direct.shadows[0].blur, 6.0);
        assert_eq!(direct.shadows[0].spread, 2.0);
        assert_eq!(direct.shadows[0].color.as_deref(), Some("#444444cc"));
        assert_eq!(direct.layer_blur, 18.0);
        assert_eq!(strip_css_blur_function("brightness(1.1) blur(18px)"), "brightness(1.1)");
        assert_eq!(strip_css_blur_function("blur(18px)"), "none");

        let wrapped = resolve_element_style_from_code(&html, css, wrapped_id, &base);
        assert_eq!(wrapped.backdrop_blur, 18.0);
        assert!((wrapped.opacity - 0.55).abs() < 1e-6);

        let mut patched_css = css.to_owned();
        let mut changes = std::collections::BTreeMap::new();
        changes.insert("opacity".into(), Some("0.27".into()));
        crate::page_code::patch_inspector_css(&mut patched_css, wrapped_id, changes);
        assert!(
            patched_css.contains(":not(:has(> :is("),
            "opacity edit must use visual selector:\n{patched_css}"
        );
        let after = resolve_element_style_from_code(&html, &patched_css, wrapped_id, &base);
        assert!((after.opacity - 0.27).abs() < 1e-6);
    }

    #[test]
    fn state_declarations_read_back_hover_focus_active_across_class_and_id_rules() {
        let id = Uuid::new_v4();
        let html = format!("<button class=\"btn\" data-d=\"{id}\">Save</button>");
        let mut css = ".btn:hover { background-color: #1d4ed8; }\n.btn:focus { border-color: #60a5fa; }\n".to_owned();
        let active_patch = std::collections::BTreeMap::from([
            ("opacity".into(), Some("0.85".into())),
        ]);
        css = crate::page_code::patch_state_css(&css, &id.to_string(), "active", None, &active_patch);

        let hover = read_state_declarations(&html, &css, id, "hover");
        assert_eq!(hover.get("background-color").map(String::as_str), Some("#1d4ed8"));

        let focus = read_state_declarations(&html, &css, id, "focus");
        assert_eq!(focus.get("border-color").map(String::as_str), Some("#60a5fa"));

        let active = read_state_declarations(&html, &css, id, "active");
        assert_eq!(active.get("opacity").map(String::as_str), Some("0.85"));
    }

    #[test]
    fn placement_preserves_sticky_position_z_index_and_image_framing_declarations() {
        let id = Uuid::new_v4();
        let html = format!("<img data-d=\"{id}\" src=\"photo.png\">");
        let css = crate::page_code::patch_position_css(
            "",
            &id.to_string(),
            "sticky",
            Some("16px"),
            None,
            Some(30),
        );
        let css = crate::page_code::patch_image_framing_css(
            &css,
            &id.to_string(),
            Some("contain"),
            Some("0% 50%"),
            Some("circle(50% at 50% 50%)"),
        );
        let mut code = PageCode { html, css, js: String::new() };
        let before = Rect { x: 0., y: 0., width: 200., height: 120. };
        let after = Rect { x: 10., y: 20., width: 200., height: 120. };
        place(&mut code, id, before, after).unwrap();

        assert_eq!(
            crate::page_code::read_position_css(&code.css, &id.to_string()),
            ("sticky".into(), Some("16px".into()), None, Some(30))
        );
        assert_eq!(
            crate::page_code::read_image_framing_css(&code.css, &id.to_string()),
            (
                Some("contain".into()),
                Some("0% 50%".into()),
                Some("circle(50% at 50% 50%)".into()),
            )
        );
    }

    #[test]
    fn responsive_media_query_resolves_desktop_and_mobile_gap_and_padding() {
        let card_id = Uuid::new_v4();
        let html = format!(r#"<div data-d="{card_id}" class="card">Hello</div>"#);
        let css = concat!(
            ".card { display: flex; gap: 10px; padding: 12px; }\n",
            "@media (max-width: 600px) { .card { gap: 30px; padding: 32px; } }\n",
        );

        let base_style = crate::empty_element(
            crate::ElementKind::Box,
            crate::Rect { x: 0.0, y: 0.0, width: 200.0, height: 100.0 },
        )
        .style;
        let base_layout = crate::ElementLayout::Free;

        let desktop_style =
            resolve_element_style_from_code_for_width(&html, css, card_id, &base_style, 1440.0);
        let desktop_layout = resolve_element_layout_from_code_for_width(
            &html,
            css,
            card_id,
            &desktop_style,
            &base_layout,
            1440.0,
        );
        assert_eq!(
            desktop_style.padding,
            Some(crate::ElementPadding { top: 12.0, right: 12.0, bottom: 12.0, left: 12.0 })
        );
        assert!(matches!(
            desktop_layout,
            crate::ElementLayout::Stack { gap, padding, .. }
                if (gap - 10.0).abs() < 0.01 && (padding - 12.0).abs() < 0.01
        ));

        let mobile_style =
            resolve_element_style_from_code_for_width(&html, css, card_id, &base_style, 390.0);
        let mobile_layout = resolve_element_layout_from_code_for_width(
            &html,
            css,
            card_id,
            &mobile_style,
            &base_layout,
            390.0,
        );
        assert_eq!(
            mobile_style.padding,
            Some(crate::ElementPadding { top: 32.0, right: 32.0, bottom: 32.0, left: 32.0 })
        );
        assert!(matches!(
            mobile_layout,
            crate::ElementLayout::Stack { gap, padding, .. }
                if (gap - 30.0).abs() < 0.01 && (padding - 32.0).abs() < 0.01
        ));
    }

    #[test]
    fn place_overrides_min_max_constraints_on_animated_authored_rectangle() {
        let id = Uuid::new_v4();
        let mut code = PageCode {
            html: format!(r#"<div data-d="{id}"></div>"#),
            css: format!(
                "[data-d=\"{id}\"] {{\n  min-height: 920px;\n  max-width: 1440px;\n  animation: desegnos-float 1.2s ease-in-out infinite;\n}}\n"
            ),
            js: String::new(),
        };
        let before = Rect { x: 0.0, y: 0.0, width: 1440.0, height: 920.0 };
        let after = Rect { x: 0.0, y: 0.0, width: 800.0, height: 500.0 };
        place(&mut code, id, before, after).unwrap();
        assert!(code.css.contains("width: 800px !important;") || code.css.contains("width:800px!important;"), "{}", code.css);
        assert!(code.css.contains("height: 500px !important;") || code.css.contains("height:500px!important;"), "{}", code.css);
        assert!(code.css.contains("min-height: 0 !important;") || code.css.contains("min-height:0!important;"), "{}", code.css);
        assert!(code.css.contains("max-height: none !important;") || code.css.contains("max-height:none!important;"), "{}", code.css);
        assert!(code.css.contains("min-width: 0 !important;") || code.css.contains("min-width:0!important;"), "{}", code.css);
        assert!(code.css.contains("max-width: none !important;") || code.css.contains("max-width:none!important;"), "{}", code.css);
        assert!(code.css.contains("animation: desegnos-float 1.2s ease-in-out infinite;"), "{}", code.css);

        let after2 = Rect { x: 0.0, y: 0.0, width: 640.0, height: 360.0 };
        place(&mut code, id, after, after2).unwrap();
        assert_eq!(code.css.matches("min-height:").count(), 1, "{}", code.css);
        assert_eq!(code.css.matches("max-width:").count(), 1, "{}", code.css);
    }

    #[test]
    fn html_hook_index_matches_hook_for_all_states() {
        let author_id = Uuid::new_v4();
        let model_id = Uuid::new_v4();
        let both_attrs_id = Uuid::new_v4();
        let dup_id = Uuid::new_v4();
        let missing_id = Uuid::new_v4();
        let html = format!(
            "<div data-d=\"{author_id}\">Author</div><template data-d=\"{model_id}\" {slot}></template><span data-d=\"{both_attrs_id}\" data-desegnos-id=\"{both_attrs_id}\">Single</span><p data-d=\"{dup_id}\">One</p><p data-desegnos-id=\"{dup_id}\">Two</p>",
            slot = MODEL_SLOT,
        );
        let index = HtmlHookIndex::parse(&html);
        assert_eq!(index.hook(author_id).unwrap(), Hook::Author);
        assert_eq!(index.hook(model_id).unwrap(), Hook::Model);
        assert_eq!(index.hook(both_attrs_id).unwrap(), Hook::Author);
        assert_eq!(index.hook(missing_id).unwrap(), Hook::Missing);
        assert!(index.hook(dup_id).is_err());
        assert_eq!(index.hook(author_id).unwrap(), hook(&html, author_id).unwrap());
        assert_eq!(index.hook(both_attrs_id).unwrap(), hook(&html, both_attrs_id).unwrap());
    }

    #[test]
    fn dom_selector_index_and_caches_match_css_and_update_on_change() {
        let id_a = Uuid::new_v4();
        let id_b = Uuid::new_v4();
        let html = format!(
            r#"<section class="wrap"><h2 id="hero" class="title" data-d="{id_a}">Hello</h2><div data-d="{id_b}"></div></section>"#
        );
        let css = concat!(
            "#absent { color: black; }\n",
            ".missing .nested { color: purple; }\n",
            "h2 { font-weight: 700; }\n",
            ".wrap > h2.title { color: #112233; }\n",
            "#hero:hover { color: #ff0000; }\n",
            "h2:not(.skip) { letter-spacing: 2px; }\n",
        );

        let decls = declarations_by_id(&html, css);
        let a_decls = decls.get(&id_a).expect("declarations for id_a");
        assert_eq!(a_decls.get("font-weight").map(String::as_str), Some("700"));
        assert_eq!(a_decls.get("color").map(String::as_str), Some("#112233"));
        assert_eq!(a_decls.get("letter-spacing").map(String::as_str), Some("2px"));

        assert!(authored_element_has_text(&html, id_a));
        assert!(!authored_element_has_text(&html, id_b));
        assert!(authored_element_has_text(&html, id_a));

        let html_updated = format!(r#"<div data-d="{id_a}"></div><div data-d="{id_b}">Now has text</div>"#);
        assert!(!authored_element_has_text(&html_updated, id_a));
        assert!(authored_element_has_text(&html_updated, id_b));

        let hover = read_state_declarations(&html, css, id_a, "hover");
        assert_eq!(hover.get("color").map(String::as_str), Some("#ff0000"));
        let hover_cached = read_state_declarations(&html, css, id_a, ":hover");
        assert_eq!(hover_cached, hover);
        let hover_updated = read_state_declarations(&html, "#hero:hover { color: #00ff00; }", id_a, "hover");
        assert_eq!(hover_updated.get("color").map(String::as_str), Some("#00ff00"));
    }

    #[test]
    fn computed_and_authored_style_overlay_preserves_pinned_colour_references() {
        let id = Uuid::new_v4();
        let pin_a = Uuid::new_v4();
        let pin_b = Uuid::new_v4();
        let html = format!(
            r##"<!doctype html><a class="download" data-d="{id}" href="#dl">Try Desegnos Now</a>"##
        );
        let css_pin_a = format!(".download {{ color: var(--colour-{pin_a}); }}\n");
        let css_pin_b = format!(".download {{ color: var(--colour-{pin_b}); }}\n");
        let css_literal = ".download { color: #96d1aa; }\n";

        let mut base = crate::empty_element(
            crate::ElementKind::Box,
            Rect { x: 0.0, y: 0.0, width: 100.0, height: 40.0 },
        )
        .style;
        base.references.text_colour = Some(pin_a);

        let from_code = resolve_element_style_from_code_for_width(&html, &css_pin_a, id, &base, 1440.0);
        assert_eq!(from_code.references.text_colour, Some(pin_a));
        let mut computed = std::collections::BTreeMap::new();
        computed.insert("color".into(), "rgb(150, 209, 170)".into());
        let overlaid = apply_computed_css_style(&computed, &from_code);
        assert_eq!(overlaid.text_style.color, "#96d1aa");
        assert_eq!(overlaid.references.text_colour, Some(pin_a));

        let from_code_b = resolve_element_style_from_code_for_width(&html, &css_pin_b, id, &base, 1440.0);
        assert_eq!(from_code_b.references.text_colour, Some(pin_b));
        let overlaid_b = apply_computed_css_style(&computed, &from_code_b);
        assert_eq!(overlaid_b.references.text_colour, Some(pin_b));

        let from_code_lit = resolve_element_style_from_code_for_width(&html, css_literal, id, &base, 1440.0);
        assert_eq!(from_code_lit.references.text_colour, None);
        let overlaid_lit = apply_computed_css_style(&computed, &from_code_lit);
        assert_eq!(overlaid_lit.references.text_colour, None);
    }

    #[test]
    fn pseudo_decoration_detects_disables_and_reenables_hover_after_line_without_touching_authored_rules() {
        let id = Uuid::new_v4();
        let other_id = Uuid::new_v4();
        let html = format!(
            r##"<!doctype html><a class="download" data-d="{id}" href="/download">Download</a><a class="download" data-d="{other_id}" href="/other">Other</a>"##
        );
        let css = r##"
.download { color: #111; text-decoration: none; }
.download::after { content: ""; height: 2px; background: currentColor; transform: scaleX(0); transition: transform 0.2s ease; }
.download:hover { color: #2563eb; }
.download:hover::after { transform: scaleX(1); }
"##;

        assert_eq!(
            read_pseudo_decorations(&html, css, id),
            vec![PseudoDecoration {
                pseudo: "after",
                hover_triggered: true,
                enabled: true,
            }]
        );

        let disabled = crate::page_code::patch_pseudo_decoration_enabled(css, id, "after", false);
        assert!(disabled.contains(&format!("[data-d=\"{id}\"]::after")));
        assert!(disabled.contains("display: none !important;"));
        assert!(disabled.contains("content: none !important;"));
        assert!(disabled.contains(".download::after"));
        assert!(disabled.contains(".download:hover::after"));
        assert!(disabled.contains(".download:hover { color: #2563eb; }"));
        assert_eq!(
            read_pseudo_decorations(&html, &disabled, id),
            vec![PseudoDecoration {
                pseudo: "after",
                hover_triggered: true,
                enabled: false,
            }]
        );
        assert_eq!(
            read_pseudo_decorations(&html, &disabled, other_id),
            vec![PseudoDecoration {
                pseudo: "after",
                hover_triggered: true,
                enabled: true,
            }]
        );

        let reenabled =
            crate::page_code::patch_pseudo_decoration_enabled(&disabled, id, "after", true);
        assert!(!reenabled.contains(&format!("[data-d=\"{id}\"]::after")));
        assert!(reenabled.contains(".download::after"));
        assert!(reenabled.contains(".download:hover::after"));
        assert_eq!(
            read_pseudo_decorations(&html, &reenabled, id),
            vec![PseudoDecoration {
                pseudo: "after",
                hover_triggered: true,
                enabled: true,
            }]
        );
    }
}

#[cfg(test)]
mod precision_placement_regression {
    use super::*;

    #[test]
    fn managed_large_subpixel_group_resize_survives_css_printer_precision() {
        let id=Uuid::new_v4();
        let mut code=PageCode {
            html:format!(r#"<main><div data-d="{id}" id="member"></div></main>"#),
            css:"#member{position:absolute;left:0;top:0;width:104px;height:52px}".into(),
            js:String::new(),
        };
        let before=Rect{x:0.,y:0.,width:104.,height:52.};
        let moved=Rect{x:1176.,y:109.99999999999994,..before};
        place_in_document(&mut code,id,before,moved,1440.,true).unwrap();
        let after=Rect{x:-166.30607189408465,y:0.,width:146.81146405194258,height:52.};
        place_in_document(&mut code,id,before,after,1440.,true).unwrap();
        let placements=[crate::DocumentPlacement{id,before,after}];
        let source=crate::SharedPageCode::new(code.clone());
        verify_document_placements(&source,&placements,1440.).unwrap();
        assert!(code.css.contains("1009.6939281059153px"));
        code.css.push_str("#member#member {translate:1009px 110px!important}");
        assert!(verify_document_placements(&code.into(),&placements,1440.).is_err());
    }

    #[test]
    fn des325_border_line_style_sides_and_overflow_roundtrip_in_canonical_css() {
        let mut project = crate::Project::new(
            "DES-325 Border".into(),
            crate::Viewport { width: 1280, height: 800 },
            crate::Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let rect_id = Uuid::new_v4();
        let mixed_id = Uuid::new_v4();
        let double_id = Uuid::new_v4();
        project = project
            .apply(
                project.revision,
                crate::Command::SetLayoutCode {
                    page_id,
                    size_id,
                    code: PageCode {
                        html: format!(
                            "<main>\
                             <div data-d='{rect_id}' class='card'></div>\
                             <div data-d='{mixed_id}' class='mixed'></div>\
                             <div data-d='{double_id}' class='dbl'></div>\
                             </main>"
                        ),
                        css: ".card { border: calc(8 * var(--desegnos-unit, 1px)) solid #d2d2d2 !important; overflow: hidden !important; }\n\
                              .mixed { border-top: 4px solid #112233; border-bottom: 4px dashed #112233; }\n\
                              .dbl { border: 3px double #445566; }\n"
                            .into(),
                        js: String::new(),
                    },
                },
            )
            .unwrap();

        let proj_rect = crate::document_layer_projection(&project, page_id, size_id, rect_id).unwrap();
        assert_eq!(proj_rect.style.stroke.width, 8.0);
        assert_eq!(proj_rect.style.stroke.style, crate::StrokeStyle::Solid);
        assert_eq!(proj_rect.style.stroke.sides, crate::StrokeSides::all());
        assert_eq!(proj_rect.style.overflow, crate::Overflow::Hidden);

        let mut session = crate::Session::new(project).unwrap();
        for next_style in [
            crate::StrokeStyle::Dashed,
            crate::StrokeStyle::Dotted,
            crate::StrokeStyle::Solid,
        ] {
            let mut next = crate::document_layer_projection(session.project(), page_id, size_id, rect_id)
                .unwrap()
                .style;
            next.stroke.style = next_style;
            session
                .execute(
                    session.project().revision,
                    crate::Command::UpdateElements {
                        page_id,
                        patches: vec![crate::ElementPatch {
                            id: rect_id,
                            size_id: Some(size_id),
                            style: Some(next),
                            ..Default::default()
                        }],
                    },
                )
                .unwrap();
            let projected =
                crate::document_layer_projection(session.project(), page_id, size_id, rect_id).unwrap();
            assert_eq!(
                projected.style.stroke.style, next_style,
                "projected stroke style must match {next_style:?}"
            );
            assert_eq!(projected.style.stroke.width, 8.0);
        }

        let mut top_dashed =
            crate::document_layer_projection(session.project(), page_id, size_id, rect_id)
                .unwrap()
                .style;
        top_dashed.stroke.style = crate::StrokeStyle::Dashed;
        top_dashed.stroke.sides = crate::StrokeSides {
            top: true,
            right: false,
            bottom: false,
            left: false,
        };
        session
            .execute(
                session.project().revision,
                crate::Command::UpdateElements {
                    page_id,
                    patches: vec![crate::ElementPatch {
                        id: rect_id,
                        size_id: Some(size_id),
                        style: Some(top_dashed),
                        ..Default::default()
                    }],
                },
            )
            .unwrap();
        let projected_top =
            crate::document_layer_projection(session.project(), page_id, size_id, rect_id).unwrap();
        assert_eq!(projected_top.style.stroke.width, 8.0);
        assert_eq!(projected_top.style.stroke.style, crate::StrokeStyle::Dashed);
        assert_eq!(
            projected_top.style.stroke.sides,
            crate::StrokeSides {
                top: true,
                right: false,
                bottom: false,
                left: false,
            }
        );

        let code = session.project().pages[0].base_size().document_source().unwrap();
        let lens = crate::CascadeLens::from_shared(code, 1280.0);
        let mixed_sides = resolve_border_sides_from_cascade(&lens, mixed_id);
        assert!(mixed_sides[0].is_active() && mixed_sides[0].style.as_deref() == Some("solid"));
        assert!(!mixed_sides[1].is_active());
        assert!(mixed_sides[2].is_active() && mixed_sides[2].style.as_deref() == Some("dashed"));
        assert!(!mixed_sides[3].is_active());
        let double_sides = resolve_border_sides_from_cascade(&lens, double_id);
        assert!(double_sides.iter().all(|s| s.is_active() && s.style.as_deref() == Some("double")));
    }
}
