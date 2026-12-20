// A manual drag offsets authored artwork without rewriting its markup, semantic
// IDs, CSS transforms, or JS. The common live/export stylesheet carries the edit.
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
    let doc = dom_query::Document::from(html);
    let selection = doc.select(&format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]"));
    match selection.nodes() {
        [] => Ok(Hook::Missing),
        [node] if node.node_name().as_deref() == Some("template") && node.attr(MODEL_SLOT).is_some() => Ok(Hook::Model),
        [_] => Ok(Hook::Author),
        _ => Err(Error("This layer has more than one HTML element. Give it one HTML hook in Code before editing it.".into())),
    }
}

pub(crate) struct HtmlHookIndex {
    hooks: std::collections::HashMap<Uuid, Result<Hook>>,
}

impl HtmlHookIndex {
    pub(crate) fn parse(html: &str) -> Self {
        let doc = dom_query::Document::from(html);
        let mut hooks = std::collections::HashMap::new();
        for node in doc.select("[data-d], [data-desegnos-id]").nodes() {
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
    let doc = dom_query::Document::from(html);
    doc.select("[data-d], [data-desegnos-id]")
        .nodes()
        .iter()
        .any(|node| {
            !is_model_slot(node)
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
        let doc = dom_query::Document::from(html);
        let mut ids_with_text = std::collections::HashSet::new();
        for node in doc.select("[data-d], [data-desegnos-id]").nodes() {
            if !is_model_slot(node) && !node.text().trim().is_empty() {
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
struct Placement {
    x: f64,
    y: f64,
    width: Option<f64>,
    height: Option<f64>,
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
        let mut has_parsed_translate = false;
        for (prop, val) in crate::page_code::parse_declarations(body) {
            if prop.eq_ignore_ascii_case("translate") {
                if let Some((x, y)) = parse_translate(&val) {
                    placement.x = x;
                    placement.y = y;
                    has_parsed_translate = true;
                } else {
                    extras.push((prop, val));
                }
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
        (placement, extras, has_parsed_translate)
    }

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
                writeln!(rule, "  translate: {x}px {y}px !important;").unwrap();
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
            write!(rule, "translate:{x}px {y}px!important;").unwrap();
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

fn declares_translate(text: &str) -> bool {
    text.to_ascii_lowercase()
        .match_indices("translate")
        .any(|(start, word)| {
            let preceding = text[..start].bytes().next_back();
            !preceding.is_some_and(is_id_character)
                && text[start + word.len()..].trim_start().starts_with(':')
        })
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

pub(crate) fn place(code: &mut PageCode, id: Uuid, before: Rect, after: Rect) -> Result<()> {
    if before == after || hook(&code.html, id)? != Hook::Author {
        return Ok(());
    }
    let existing = scan_placement_blocks(&code.css)
        .into_iter()
        .rfind(|block| block.id == id)
        .or_else(|| find_visual_id_rule(&code.css, id));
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
    if (before.x != after.x || before.y != after.y)
        && (declares_translate(&stylesheet_without_placement_rules(&code.css))
            || declares_translate(&code.html))
    {
        return Err(Error("This layout uses CSS translate. Move this layer in Code to keep the authored positioning or animation.".into()));
    }
    let rendered = placement.rule_with_extras(id, &extras, leading_newline, marked);
    if let Some(old) = old {
        code.css.replace_range(old, &rendered);
    } else {
        code.css.push_str(&rendered);
    }
    if !code.html.trim().is_empty() {
        let (folded, count) =
            crate::web_codegen::consolidate_generated_blocks(&code.html, &code.css);
        if count > 0 {
            code.css = folded;
        }
    }
    Ok(())
}

/// Sync manual edits to canvas position rules in Code back into the layer model
/// so selection outlines, Properties, and subsequent canvas drags stay in sync.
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

fn parse_css_angle_deg(token: &str) -> Option<f64> {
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

fn parse_css_color(raw: &str) -> Option<Option<String>> {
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
        // e.g. `color-mix(in srgb, #6366f1 35%, transparent)`
        let mut pct: Option<f64> = None;
        let mut base_hex: Option<String> = None;
        let has_transparent = inner.contains("transparent");
        for part in inner.split(',') {
            let p = part.trim();
            if p.starts_with("in ") || p == "transparent" {
                continue;
            }
            for tok in p.split_whitespace() {
                if let Some(num) = tok.strip_suffix('%').and_then(|n| n.parse::<f64>().ok()) {
                    pct = Some(num.clamp(0.0, 100.0) / 100.0);
                } else if base_hex.is_none()
                    && let Some(Some(hex)) = parse_css_color(tok)
                {
                    base_hex = Some(hex);
                }
            }
            if base_hex.is_none()
                && let Some(Some(hex)) = parse_css_color(p)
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

fn split_css_tokens(raw: &str) -> Vec<&str> {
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

fn parse_css_length_px(token: &str, base_px: f64) -> Option<f64> {
    let token = strip_important(token).trim();
    if let Some(inner) = token
        .strip_prefix("calc(")
        .and_then(|s| s.strip_suffix(')'))
    {
        if let Some((lhs, rhs)) = inner.split_once('*') {
            let lhs = lhs.trim();
            let rhs = rhs.trim();
            if rhs.contains("--desegnos-unit") || rhs == "1px" {
                let v = lhs.parse::<f64>().ok()?;
                return v.is_finite().then_some(clean_zero(v));
            }
            if lhs.contains("--desegnos-unit") || lhs == "1px" {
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
    let lower = value.to_ascii_lowercase();
    let (kind, start, prefix_len) = if let Some(idx) = lower.find("linear-gradient(") {
        (crate::elements::GradientKind::Linear, idx, "linear-gradient(".len())
    } else if let Some(idx) = lower.find("radial-gradient(") {
        (crate::elements::GradientKind::Radial, idx, "radial-gradient(".len())
    } else {
        return None;
    };
    let end = find_balanced_paren(value, start + prefix_len - 1)?;
    let inner = value[start + prefix_len..end].trim();
    // Split top-level comma-separated arguments (respecting parentheses inside rgb()/rgba()/etc.).
    let mut parts: Vec<&str> = Vec::new();
    let mut depth = 0usize;
    let mut seg_start = 0usize;
    for (idx, ch) in inner.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                let seg = inner[seg_start..idx].trim();
                if !seg.is_empty() {
                    parts.push(seg);
                }
                seg_start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = inner[seg_start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    if parts.len() < 2 {
        return None;
    }
    let mut angle = 180.0;
    match kind {
        crate::elements::GradientKind::Linear => {
            let first = parts[0].trim().to_ascii_lowercase();
            let parsed_angle = if let Some(deg) = first.strip_suffix("deg") {
                deg.trim().parse::<f64>().ok().filter(|v| v.is_finite())
            } else if let Some(turn) = first.strip_suffix("turn") {
                turn.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v * 360.0)
            } else if let Some(rad) = first.strip_suffix("rad") {
                rad.trim().parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| v.to_degrees())
            } else {
                match first.split_whitespace().collect::<Vec<_>>().as_slice() {
                    ["to", "top"] => Some(0.0),
                    ["to", "right"] => Some(90.0),
                    ["to", "bottom"] => Some(180.0),
                    ["to", "left"] => Some(270.0),
                    ["to", "top", "right"] | ["to", "right", "top"] => Some(45.0),
                    ["to", "bottom", "right"] | ["to", "right", "bottom"] => Some(135.0),
                    ["to", "bottom", "left"] | ["to", "left", "bottom"] => Some(225.0),
                    ["to", "top", "left"] | ["to", "left", "top"] => Some(315.0),
                    _ => None,
                }
            };
            if let Some(a) = parsed_angle {
                angle = a;
                parts.remove(0);
            }
        }
        crate::elements::GradientKind::Radial => {
            let first = parts[0].trim().to_ascii_lowercase();
            if first.starts_with("circle")
                || first.starts_with("ellipse")
                || first.starts_with("at ")
                || first.contains(" at ")
            {
                parts.remove(0);
            }
        }
    }
    if !(2..=16).contains(&parts.len()) {
        return None;
    }
    let count = parts.len();
    let mut stops = Vec::with_capacity(count);
    for (index, part) in parts.into_iter().enumerate() {
        let tokens = split_css_tokens(part);
        let mut color: Option<String> = None;
        let mut pos: Option<f64> = None;
        for tok in tokens {
            if pos.is_none()
                && let Some(pct) = tok.strip_suffix('%')
                && let Ok(v) = pct.trim().parse::<f64>()
                && v.is_finite()
            {
                pos = Some(v.clamp(0.0, 100.0));
                continue;
            }
            if color.is_none()
                && let Some(parsed) = parse_css_color(tok)
            {
                color = Some(parsed.unwrap_or_else(|| "transparent".into()));
            }
        }
        let color = color?;
        let position = pos.unwrap_or_else(|| (index as f64 / (count - 1) as f64) * 100.0);
        stops.push(crate::elements::GradientStop { color, position });
    }
    let grad = crate::elements::CssGradient { kind, angle, stops };
    Some(grad.to_css())
}

fn extract_background_color(raw: &str) -> Option<Option<String>> {
    if let Some(grad) = extract_background_gradient(raw) {
        return Some(Some(grad));
    }
    let value = strip_important(raw).trim();
    if let Some(parsed) = parse_css_color(value) {
        return Some(parsed);
    }
    // Extract solid colour from shorthand `background: #hex ...` or first gradient stop.
    if let Some(start) = value.find('#') {
        let end = value[start + 1..]
            .find(|c: char| !c.is_ascii_hexdigit())
            .map_or(value.len(), |i| start + 1 + i);
        if let Some(parsed) = parse_css_color(&value[start..end]) {
            return Some(parsed);
        }
    }
    let lower = value.to_ascii_lowercase();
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

fn resolve_css_vars(raw: &str, vars: &std::collections::BTreeMap<String, String>) -> String {
    let mut out = raw.to_owned();
    for _ in 0..6 {
        let Some(start) = out.find("var(") else {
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

fn has_pseudo_selector(selector: &str) -> bool {
    let mut in_quotes: Option<char> = None;
    let mut bracket_depth = 0usize;
    let bytes = selector.as_bytes();
    for (idx, ch) in selector.char_indices() {
        if let Some(q) = in_quotes {
            if ch == q {
                in_quotes = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_quotes = Some(ch),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            ':' if bracket_depth == 0 => {
                if bytes.get(idx + 1) == Some(&b':') {
                    return true;
                }
                let rest = selector[idx + 1..].to_ascii_lowercase();
                let name = rest
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
                    .next()
                    .unwrap_or("");
                if matches!(
                    name,
                    "hover"
                        | "focus"
                        | "focus-visible"
                        | "focus-within"
                        | "active"
                        | "visited"
                        | "disabled"
                        | "checked"
                        | "target"
                        | "before"
                        | "after"
                ) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn parse_layout_html_doc(html: &str) -> Option<dom_query::Document> {
    let trimmed = html.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower_start = trimmed
        .get(..16)
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    let wrapped = if html.contains("desegnos-page")
        || lower_start.starts_with("<!doctype")
        || lower_start.starts_with("<html")
    {
        html.to_owned()
    } else {
        format!("<div class=\"desegnos-viewport\"><div class=\"desegnos-page\">{html}</div></div>")
    };
    Some(dom_query::Document::from(wrapped.as_str()))
}

type DeclarationsMap = std::collections::BTreeMap<Uuid, std::collections::BTreeMap<String, String>>;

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
    let width = if viewport_width_px.is_finite() && viewport_width_px > 0.0 {
        viewport_width_px
    } else {
        DEFAULT_VIEWPORT_WIDTH_PX
    };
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

fn is_important_decl(raw: &str) -> bool {
    let trimmed = raw.trim_end();
    let len = trimmed.len();
    len >= 10 && trimmed[len - 10..].eq_ignore_ascii_case("!important")
}

fn media_query_applies(header: &str, viewport_width_px: f64) -> bool {
    let cond = header
        .trim()
        .strip_prefix("@media")
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if cond.is_empty() {
        return true;
    }
    cond.split(',').any(|branch| {
        let branch = branch.trim();
        if branch.is_empty() {
            return false;
        }
        if branch.contains("print") && !branch.contains("screen") && !branch.contains("all") {
            return false;
        }
        let check_bound = |needle: &str, is_min: bool| -> bool {
            let mut rest = branch;
            while let Some(pos) = rest.find(needle) {
                let after = &rest[pos + needle.len()..];
                let end = after.find([')', ';']).unwrap_or(after.len());
                if let Some(limit) = parse_css_length_px(after[..end].trim(), 16.0) {
                    if is_min && viewport_width_px < limit {
                        return false;
                    }
                    if !is_min && viewport_width_px > limit {
                        return false;
                    }
                }
                rest = &after[end..];
            }
            true
        };
        check_bound("min-width:", true) && check_bound("max-width:", false)
    })
}

fn selector_specificity(selector: &str) -> (u32, u32, u32) {
    let bytes = selector.as_bytes();
    let mut i = 0usize;
    let mut ids = 0u32;
    let mut classes = 0u32;
    let mut tags = 0u32;
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b >= 0x80;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let q = bytes[i];
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                        continue;
                    }
                    if bytes[i] == q {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'#' => {
                i += 1;
                let start = i;
                while i < bytes.len() && is_ident(bytes[i]) {
                    i += 1;
                }
                if i > start {
                    ids += 1;
                }
            }
            b'.' => {
                i += 1;
                let start = i;
                while i < bytes.len() && is_ident(bytes[i]) {
                    i += 1;
                }
                if i > start {
                    classes += 1;
                }
            }
            b'[' => {
                classes += 1;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'"' || bytes[i] == b'\'' {
                        let q = bytes[i];
                        i += 1;
                        while i < bytes.len() && bytes[i] != q {
                            if bytes[i] == b'\\' {
                                i += 1;
                            }
                            i += 1;
                        }
                    } else if bytes[i] == b']' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b':' => {
                let is_double = bytes.get(i + 1) == Some(&b':');
                i += if is_double { 2 } else { 1 };
                let start = i;
                while i < bytes.len() && is_ident(bytes[i]) {
                    i += 1;
                }
                let name = selector[start..i].to_ascii_lowercase();
                if i < bytes.len() && bytes[i] == b'(' {
                    if let Some(close) = find_balanced_paren(selector, i) {
                        let inner = &selector[i + 1..close];
                        if name == "where" {
                            // :where() always has zero specificity.
                        } else if matches!(name.as_str(), "is" | "not" | "has") {
                            let best = inner
                                .split(',')
                                .map(|arm| selector_specificity(arm.trim()))
                                .max()
                                .unwrap_or((0, 0, 0));
                            ids += best.0;
                            classes += best.1;
                            tags += best.2;
                        } else if is_double {
                            tags += 1;
                        } else {
                            classes += 1;
                        }
                        i = close + 1;
                    } else {
                        i += 1;
                    }
                } else if is_double {
                    tags += 1;
                } else if i > start {
                    classes += 1;
                }
            }
            b'*' | b'>' | b'+' | b'~' | b' ' | b'\t' | b'\n' | b'\r' | b',' => {
                i += 1;
            }
            b if is_ident(b) => {
                while i < bytes.len() && is_ident(bytes[i]) {
                    i += 1;
                }
                tags += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    (ids, classes, tags)
}

fn register_layer_name(layer_order: &mut Vec<String>, name: &str) -> usize {
    if let Some(pos) = layer_order.iter().position(|existing| existing == name) {
        pos
    } else {
        layer_order.push(name.to_owned());
        layer_order.len() - 1
    }
}

fn register_layer_statements_in_range(
    source: &str,
    range_start: usize,
    range_end: usize,
    layer_order: &mut Vec<String>,
) {
    let slice = &source[range_start..range_end];
    let bytes = slice.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'@'
            && slice[i..].len() >= 6
            && slice[i..i + 6].eq_ignore_ascii_case("@layer")
            && slice
                .as_bytes()
                .get(i + 6)
                .is_some_and(|b| b.is_ascii_whitespace())
        {
            let start = i + 6;
            if let Some(semi) = slice[start..].find(';') {
                let names = &slice[start..start + semi];
                if !names.contains('{') && !names.contains('}') {
                    for part in names.split(',') {
                        let name = part.trim();
                        if !name.is_empty() {
                            register_layer_name(layer_order, name);
                        }
                    }
                    i = start + semi + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
}

fn collect_css_blocks(
    source: &str,
    viewport_width_px: f64,
    current_layer: Option<usize>,
    layer_order: &mut Vec<String>,
    out: &mut Vec<(String, Option<usize>, Vec<(String, String)>)>,
) {
    let mut cursor = 0usize;
    for block in crate::page_code::scan_blocks(source) {
        if current_layer.is_none() && cursor < block.header_start {
            register_layer_statements_in_range(source, cursor, block.header_start, layer_order);
        }
        cursor = block.block_end;
        let header = source[block.header_start..block.header_end].trim();
        let body = &source[block.body_start..block.body_end];
        let lower_header = header.to_ascii_lowercase();
        if lower_header.starts_with("@layer") {
            let raw_name = header[6..].trim();
            let layer_name = if raw_name.is_empty() {
                format!("__anon_{}", layer_order.len())
            } else {
                raw_name.to_owned()
            };
            let rank = register_layer_name(layer_order, &layer_name);
            collect_css_blocks(body, viewport_width_px, Some(rank), layer_order, out);
            continue;
        }
        if lower_header.starts_with("@supports") {
            collect_css_blocks(body, viewport_width_px, current_layer, layer_order, out);
            continue;
        }
        if lower_header.starts_with("@media") {
            if media_query_applies(header, viewport_width_px) {
                collect_css_blocks(body, viewport_width_px, current_layer, layer_order, out);
            }
            continue;
        }
        if header.starts_with('@') {
            continue;
        }
        let decls = crate::page_code::parse_declarations(body);
        if !decls.is_empty() {
            out.push((header.to_owned(), current_layer, decls));
        }
    }
}

type CascadePriority = (bool, bool, i64, (u32, u32, u32), usize);
type CascadeMap = std::collections::BTreeMap<String, (CascadePriority, String)>;

fn insert_cascaded(
    target: &mut CascadeMap,
    prop: String,
    raw_val: &str,
    inline: bool,
    layer: Option<usize>,
    specificity: (u32, u32, u32),
    order: usize,
) {
    let important = is_important_decl(raw_val);
    let layer_prio = match (important, layer) {
        (false, None) => i64::MAX,
        (false, Some(rank)) => rank as i64,
        (true, None) => i64::MIN,
        (true, Some(rank)) => -(rank as i64),
    };
    let prio: CascadePriority = (important, inline, layer_prio, specificity, order);
    let value = strip_important(raw_val).to_owned();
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
            | "background"
            | "background-image"
            | "background-color"
            | "color"
            | "border"
            | "border-width"
            | "border-color"
            | "border-top"
            | "border-right"
            | "border-bottom"
            | "border-left"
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
            | "opacity"
    ) || key.starts_with("--")
}

#[cfg(test)]
fn declarations_by_id(html: &str, css: &str) -> DeclarationsMap {
    declarations_by_id_for_width(html, css, DEFAULT_VIEWPORT_WIDTH_PX)
}

fn declarations_by_id_for_width(
    html: &str,
    css: &str,
    viewport_width_px: f64,
) -> DeclarationsMap {
    let doc = parse_layout_html_doc(html);
    let mut combined_css = String::new();
    if let Some(doc) = &doc {
        for style_node in doc.select("style").nodes() {
            combined_css.push_str(&style_node.text());
            combined_css.push('\n');
        }
    }
    combined_css.push_str(css);

    let mut flat_blocks: Vec<(String, Option<usize>, Vec<(String, String)>)> = Vec::new();
    let mut layer_order: Vec<String> = Vec::new();
    collect_css_blocks(
        &combined_css,
        viewport_width_px,
        None,
        &mut layer_order,
        &mut flat_blocks,
    );

    let mut global_vars: CascadeMap = std::collections::BTreeMap::new();
    for (order, (header, layer, decls)) in flat_blocks.iter().enumerate() {
        let has_vars = decls.iter().any(|(prop, _)| prop.starts_with("--"));
        if !has_vars {
            continue;
        }
        for part in header.split(',') {
            let sel = part.trim();
            if sel == ":root" || sel == "html" || sel == "body" {
                let spec = selector_specificity(sel);
                for (prop, val) in decls {
                    if prop.starts_with("--") {
                        insert_cascaded(&mut global_vars, prop.clone(), val, false, *layer, spec, order);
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
        let parent = node.parent()?;
        let id = node_uuid(parent)?;
        let elem_children = parent.children().into_iter().filter(|n| n.is_element()).count();
        (elem_children == 1).then_some(id)
    };

    let mut direct_map: std::collections::BTreeMap<Uuid, CascadeMap> =
        std::collections::BTreeMap::new();
    let mut wrapper_map: std::collections::BTreeMap<Uuid, CascadeMap> =
        std::collections::BTreeMap::new();
    let mut node_vars: std::collections::HashMap<dom_query::NodeId, CascadeMap> =
        std::collections::HashMap::new();

    let dom_index = doc.as_ref().map(DomSelectorIndex::build);

    for (order, (header, layer, decls)) in flat_blocks.iter().enumerate() {
        if let Some(id) = crate::page_code::inspector_visual_selector_id(header) {
            let entry = direct_map.entry(id).or_default();
            for (prop, val) in decls {
                insert_cascaded(
                    entry,
                    prop.to_ascii_lowercase(),
                    val,
                    false,
                    *layer,
                    (0, 3, 1),
                    order,
                );
            }
            continue;
        }
        if let Some((id, _)) = placement_selector(header) {
            let entry = direct_map.entry(id).or_default();
            let spec = header
                .split(',')
                .map(|arm| selector_specificity(arm.trim()))
                .max()
                .unwrap_or((0, 1, 0));
            for (prop, val) in decls {
                insert_cascaded(entry, prop.to_ascii_lowercase(), val, false, *layer, spec, order);
            }
            continue;
        }
        let (Some(doc), Some(dom_index)) = (&doc, &dom_index) else {
            continue;
        };
        let has_vars = decls.iter().any(|(prop, _)| prop.starts_with("--"));
        let mut matched_ids: std::collections::BTreeMap<Uuid, (u32, u32, u32)> =
            std::collections::BTreeMap::new();
        let mut wrapper_ids: std::collections::BTreeMap<Uuid, (u32, u32, u32)> =
            std::collections::BTreeMap::new();
        for part in header.split(',') {
            let sel = part.trim();
            if sel.is_empty() || has_pseudo_selector(sel) {
                continue;
            }
            let spec = selector_specificity(sel);
            let matches = dom_index.select(doc, sel);
            for node in matches.nodes() {
                if is_model_slot(node) {
                    continue;
                }
                if has_vars {
                    let vars_entry = node_vars.entry(node.id).or_default();
                    for (prop, val) in decls {
                        if prop.starts_with("--") {
                            insert_cascaded(vars_entry, prop.clone(), val, false, *layer, spec, order);
                        }
                    }
                }
                if let Some(id) = node_uuid(*node) {
                    matched_ids
                        .entry(id)
                        .and_modify(|best| *best = (*best).max(spec))
                        .or_insert(spec);
                } else if let Some(parent_id) = wrapper_parent_uuid(*node) {
                    wrapper_ids
                        .entry(parent_id)
                        .and_modify(|best| *best = (*best).max(spec))
                        .or_insert(spec);
                }
            }
        }
        for (id, spec) in matched_ids {
            let entry = direct_map.entry(id).or_default();
            for (prop, val) in decls {
                insert_cascaded(entry, prop.to_ascii_lowercase(), val, false, *layer, spec, order);
            }
        }
        for (id, spec) in wrapper_ids {
            let entry = wrapper_map.entry(id).or_default();
            for (prop, val) in decls {
                let key = prop.to_ascii_lowercase();
                if is_wrapper_propagated_property(&key) {
                    insert_cascaded(entry, key, val, false, *layer, spec, order);
                }
            }
        }
    }

    let inline_order = flat_blocks.len();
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
            let parsed = crate::page_code::parse_declarations(&inline);
            for (prop, val) in &parsed {
                if prop.starts_with("--") {
                    let vars_entry = node_vars.entry(node.id).or_default();
                    insert_cascaded(
                        vars_entry,
                        prop.clone(),
                        val,
                        true,
                        None,
                        (0, 0, 0),
                        inline_order,
                    );
                }
            }
            if let Some(id) = node_uuid(*node) {
                let entry = direct_map.entry(id).or_default();
                for (prop, val) in &parsed {
                    insert_cascaded(
                        entry,
                        prop.to_ascii_lowercase(),
                        val,
                        true,
                        None,
                        (0, 0, 0),
                        inline_order,
                    );
                }
            } else if let Some(parent_id) = wrapper_parent_uuid(*node) {
                let entry = wrapper_map.entry(parent_id).or_default();
                for (prop, val) in &parsed {
                    let key = prop.to_ascii_lowercase();
                    if is_wrapper_propagated_property(&key) {
                        insert_cascaded(entry, key, val, true, None, (0, 0, 0), inline_order);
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

    let mut all_ids: std::collections::BTreeSet<Uuid> = direct_map.keys().copied().collect();
    all_ids.extend(wrapper_map.keys().copied());

    let mut map: DeclarationsMap = std::collections::BTreeMap::new();
    for id in all_ids {
        let mut merged = std::collections::BTreeMap::new();
        if let Some(direct) = direct_map.get(&id) {
            for (prop, (_, val)) in direct {
                merged.insert(prop.clone(), val.clone());
            }
        }
        if let Some(wrapped) = wrapper_map.get(&id) {
            for (prop, (_, val)) in wrapped {
                merged.entry(prop.clone()).or_insert_with(|| val.clone());
            }
        }

        let mut local_vars: std::collections::BTreeMap<String, String> = global_vars
            .iter()
            .map(|(k, (_, v))| (k.clone(), v.clone()))
            .collect();
        if let Some(doc) = &doc
            && let Some(&target_node_id) = id_to_node.get(&id)
        {
            let mut chain = Vec::new();
            let mut cur = doc.tree.get(&target_node_id);
            while let Some(n) = cur {
                chain.push(n.id);
                cur = n.parent();
            }
            chain.reverse();
            for ancestor_id in chain {
                if let Some(vars) = node_vars.get(&ancestor_id) {
                    for (prop, (_, val)) in vars {
                        local_vars.insert(prop.clone(), val.clone());
                    }
                }
            }
        }
        for (prop, val) in &merged {
            if prop.starts_with("--") {
                local_vars.insert(prop.clone(), val.clone());
            }
        }
        for val in merged.values_mut() {
            if val.contains("var(") {
                *val = resolve_css_vars(val, &local_vars);
            }
        }
        map.insert(id, merged);
    }
    map
}

fn parse_css_border_shorthand(raw: &str, style: &mut crate::ElementStyle) {
    if raw.eq_ignore_ascii_case("none") || raw == "0" {
        style.stroke.color = None;
        style.stroke.width = 0.0;
        style.references.stroke = None;
    } else {
        for token in split_css_tokens(raw) {
            if let Some(w) = parse_css_length_px(token, 16.0).filter(|w| *w >= 0.0) {
                style.stroke.width = w;
            } else if let Some(color) = parse_css_color(token) {
                style.stroke.color = color;
                style.references.stroke = None;
            }
        }
    }
}

fn parse_colour_var(raw: &str) -> Option<Uuid> {
    let trimmed = raw.trim();
    let inner = trimmed.strip_prefix("var(")?.strip_suffix(')')?;
    let name = inner.split(',').next()?.trim();
    let id_str = name.strip_prefix("--colour-")?;
    Uuid::parse_str(id_str.trim()).ok()
}

fn apply_css_style_changes(
    old_decls: Option<&std::collections::BTreeMap<String, String>>,
    new_decls: &std::collections::BTreeMap<String, String>,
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
    if let Some(grad) = changed("background-image")
        .or_else(|| changed("background"))
        .and_then(extract_background_gradient)
    {
        style.fill = Some(grad);
        style.references.fill = None;
    } else if let Some(raw) = changed("background-color").or_else(|| changed("background")) {
        if let Some(id) = parse_colour_var(raw) {
            style.references.fill = Some(id);
        } else if let Some(parsed) = extract_background_color(raw) {
            style.fill = parsed;
            style.references.fill = None;
        }
    }
    if let Some(raw) = changed("color") {
        if let Some(id) = parse_colour_var(raw) {
            style.references.text_colour = Some(id);
        } else if let Some(Some(hex)) = parse_css_color(raw) {
            style.text_style.color = hex;
            style.references.text_colour = None;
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
    if let Some(raw) = changed("border") {
        parse_css_border_shorthand(raw, style);
    } else {
        for side in ["border-top", "border-right", "border-bottom", "border-left"] {
            if let Some(raw) = changed(side) {
                parse_css_border_shorthand(raw, style);
            }
        }
    }
    if let Some(raw) = changed("border-width")
        .or_else(|| changed("border-top-width"))
        .or_else(|| changed("border-right-width"))
        .or_else(|| changed("border-bottom-width"))
        .or_else(|| changed("border-left-width"))
        && let Some(first) = split_css_tokens(raw).into_iter().next()
        && let Some(w) = parse_css_length_px(first, 16.0).filter(|w| *w >= 0.0)
    {
        style.stroke.width = w;
    }
    if let Some(raw) = changed("border-color")
        .or_else(|| changed("border-top-color"))
        .or_else(|| changed("border-right-color"))
        .or_else(|| changed("border-bottom-color"))
        .or_else(|| changed("border-left-color"))
    {
        if let Some(id) = parse_colour_var(raw) {
            style.references.stroke = Some(id);
        } else if let Some(color) = parse_css_color(raw) {
            style.stroke.color = color;
            style.references.stroke = None;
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
    for (prop, side) in [
        ("padding-top", 0usize),
        ("padding-right", 1),
        ("padding-bottom", 2),
        ("padding-left", 3),
    ] {
        if let Some(raw) = changed(prop)
            && let Some(v) = parse_css_length_px(raw, 16.0)
        {
            let v = v.clamp(0.0, crate::limits::MAX_LAYOUT_SPACING);
            let pad = style.padding.get_or_insert(crate::ElementPadding {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            });
            match side {
                0 => pad.top = v,
                1 => pad.right = v,
                2 => pad.bottom = v,
                _ => pad.left = v,
            }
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
        // Parse shorthand `font: [italic] [weight] <size>[/<line-height>] <family...>`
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
                let (size_tok, lh_tok) = match token.split_once('/') {
                    Some((s, l)) => (s, Some(l)),
                    None => (*token, None),
                };
                if let Some(size) = parse_css_length_px(size_tok, 16.0).filter(|s| *s > 0.0) {
                    style.text_style.size = size;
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
                    let rest = tokens[i + 1..].join(" ");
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
        for token in rest.split_whitespace() {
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

/// Remove only `blur(...)` function calls from a CSS `filter` or `backdrop-filter`
/// value, preserving unrelated filters (e.g. `brightness(...)`, `drop-shadow(...)`).
/// Returns `"none"` if no filter functions remain.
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

/// Read the raw authored CSS declaration value for `property` (e.g. `"filter"`,
/// `"backdrop-filter"`, `"border-radius"`) on `id` at `viewport_width_px`.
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

/// Overlay resolved HTML/CSS declarations for `id` onto `base` so Properties
/// always reflects authored styles (class rules, inline styles, CSS variables,
/// shadows, font modifiers, backgrounds) even on already-saved projects.
pub fn resolve_element_style_from_code(
    html: &str,
    css: &str,
    id: Uuid,
    base: &crate::ElementStyle,
) -> crate::ElementStyle {
    resolve_element_style_from_code_for_width(html, css, id, base, DEFAULT_VIEWPORT_WIDTH_PX)
}

/// Width-aware variant of [`resolve_element_style_from_code`] that evaluates
/// `@media (min-width / max-width)` queries against `viewport_width_px`.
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
        apply_css_style_changes(None, map, &mut style, None);
    }
    style
}

/// Overlay resolved HTML/CSS layout declarations (`display`, `gap`, `padding`,
/// flex/grid alignment) for `id` onto `base`, evaluating `@media` rules at
/// `viewport_width_px`.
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

/// Overlay browser-computed CSS declarations (from live CEF `getComputedStyle`)
/// onto `base` so Properties always reflects the exact rendered styles.
pub fn apply_computed_css_style(
    decls: &std::collections::BTreeMap<String, String>,
    base: &crate::ElementStyle,
) -> crate::ElementStyle {
    let mut style = base.clone();
    apply_css_style_changes(None, decls, &mut style, None);
    // Browser `getComputedStyle` always resolves CSS custom properties
    // (`var(--colour-...)`) to literal `rgb()` values, so it cannot tell whether
    // a colour still references a pinned project style. Preserve `base.references`
    // while keeping the browser's resolved colour values.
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

/// Overlay browser-computed CSS layout declarations (`gap`, `padding`) onto `base`.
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

    /// Returns the CSS state selector suffix that actually matches in browsers
    /// for this control (e.g. `:checked` for `<input type="checkbox">` vs
    /// `[aria-checked="true"]` for `<div role="switch" aria-checked="...">`).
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

/// Returns native vs ARIA `disabled`/`checked` capabilities for the authored HTML node
/// associated with `id`.
pub fn element_html_control_capabilities(html: &str, id: Uuid) -> ControlStateCapabilities {
    let Some(doc) = parse_layout_html_doc(html) else {
        return ControlStateCapabilities::default();
    };
    let selector = format!(r#"[data-d="{id}"], [data-desegnos-id="{id}"]"#);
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

/// Reads authored CSS declarations for `:hover`, `:focus`, or `:active` on `id`,
/// matching both direct `[data-d="<id>"]:<state>` rules and class/tag `:<state>` rules.
pub fn read_state_declarations(
    html: &str,
    css: &str,
    id: Uuid,
    state: &str,
) -> std::collections::BTreeMap<String, String> {
    let (suffixes, state_code): (&[&str], u8) = match state.trim().to_ascii_lowercase().as_str() {
        "hover" | ":hover" => (&[":hover"], 0u8),
        "focus" | ":focus" => (&[":focus"], 1u8),
        "active" | ":active" => (&[":active"], 2u8),
        "focus-visible" | ":focus-visible" => (&[":focus-visible"], 3u8),
        "disabled" | ":disabled" => (
            &[":disabled", "[aria-disabled=\"true\"]", "[aria-disabled='true']"],
            4u8,
        ),
        "checked" | ":checked" => (
            &[":checked", "[aria-checked=\"true\"]", "[aria-checked='true']"],
            5u8,
        ),
        _ => return std::collections::BTreeMap::new(),
    };
    let key: StateDeclCacheKey = (str_fingerprint(html), str_fingerprint(css), id, state_code);
    if let Some(cached) = STATE_DECL_CACHE.with(|cache| {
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
    }) {
        return cached;
    }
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
    let mut out = std::collections::BTreeMap::new();
    for block in crate::page_code::scan_blocks(&combined_css) {
        let header = combined_css[block.header_start..block.header_end].trim();
        if header.starts_with('@') || !suffixes.iter().any(|s| header.contains(s)) {
            continue;
        }
        let mut applies = false;
        for part in header.split(',') {
            let trimmed_part = part.trim();
            let Some(base_sel) = suffixes
                .iter()
                .find_map(|s| trimmed_part.strip_suffix(s))
            else {
                continue;
            };
            let base_sel = base_sel.trim();
            if base_sel.is_empty() {
                continue;
            }
            if placement_selector(base_sel).is_some_and(|(sel_id, _)| sel_id == id) {
                applies = true;
                break;
            }
            if let Some(doc) = &doc {
                let idx = dom_index.get_or_insert_with(|| DomSelectorIndex::build(doc));
                if idx
                    .select(doc, base_sel)
                    .nodes()
                    .iter()
                    .any(|n| !is_model_slot(n) && node_matches(*n))
                {
                    applies = true;
                    break;
                }
            }
        }
        if applies {
            for (prop, val) in crate::page_code::parse_declarations(
                &combined_css[block.body_start..block.body_end],
            ) {
                out.insert(prop.to_ascii_lowercase(), strip_important(&val).to_owned());
            }
        }
    }
    STATE_DECL_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.insert(0, (key, out.clone()));
        if cache.len() > STATE_DECL_CACHE_CAPACITY {
            cache.truncate(STATE_DECL_CACHE_CAPACITY);
        }
    });
    out
}

/// Summary of an authored `::before` or `::after` decorative pseudo-element on an element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PseudoDecoration {
    pub pseudo: &'static str,
    pub hover_triggered: bool,
    pub enabled: bool,
}

/// Detects authored `::before` / `::after` decorative pseudo-elements targeting `id`
/// (such as `.download::after` / `.download:hover::after`) and whether each is currently enabled.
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
    let mut found = [(false, false), (false, false)]; // [before, after]: (present, hover_triggered)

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

/// Detect hover effects on `id` across both `[data-d="..."] :hover` and class/tag `:hover` rules.
pub fn read_hover_effect_for_element(html: &str, css: &str, id: Uuid) -> &'static str {
    let exact = crate::page_code::read_hover_effect(css, &id.to_string());
    if exact != "none" {
        return exact;
    }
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
    let mut found_custom = false;
    for block in crate::page_code::scan_blocks(&combined_css) {
        let header = combined_css[block.header_start..block.header_end].trim();
        if header.starts_with('@') || !header.contains(":hover") {
            continue;
        }
        let mut applies = false;
        for part in header.split(',') {
            let Some(base_sel) = part.trim().strip_suffix(":hover") else {
                continue;
            };
            let base_sel = base_sel.trim();
            if base_sel.is_empty() {
                continue;
            }
            if placement_selector(base_sel).is_some_and(|(sel_id, _)| sel_id == id) {
                applies = true;
                break;
            }
            if let Some(doc) = &doc
                && let Some(selection) = doc.try_select(base_sel)
                && selection.nodes().iter().any(|n| !is_model_slot(n) && node_matches(*n))
            {
                applies = true;
                break;
            }
        }
        if !applies {
            continue;
        }
        let body = &combined_css[block.body_start..block.body_end];
        let lower = body.to_ascii_lowercase();
        if lower.contains("translatey(-") {
            return "lift";
        }
        if lower.contains("scale(1.") {
            return "scale";
        }
        if lower.contains("opacity:") || lower.contains("opacity :") {
            return "fade";
        }
        if !body.trim().is_empty() {
            found_custom = true;
        }
    }
    if found_custom { "custom" } else { "none" }
}

#[cfg(test)]
pub(crate) fn sync_from_code(
    old_html: &str,
    old_css: &str,
    new_html: &str,
    new_css: &str,
    elements: &mut [Element],
) {
    sync_from_code_for_width(
        old_html,
        old_css,
        new_html,
        new_css,
        DEFAULT_VIEWPORT_WIDTH_PX,
        elements,
    );
}

pub(crate) fn sync_from_code_for_width(
    old_html: &str,
    old_css: &str,
    new_html: &str,
    new_css: &str,
    viewport_width_px: f64,
    elements: &mut [Element],
) {
    if old_html == new_html && old_css == new_css {
        return;
    }
    let old_map = placements_by_id(old_css);
    let new_map = placements_by_id(new_css);
    let old_decls = declarations_by_id_cached_for_width(old_html, old_css, viewport_width_px);
    let new_decls = declarations_by_id_cached_for_width(new_html, new_css, viewport_width_px);
    if old_map == new_map && old_decls == new_decls {
        return;
    }
    fn decl_coord_px(
        decls: Option<&std::collections::BTreeMap<String, String>>,
        prop: &str,
        viewport_width_px: f64,
    ) -> Option<f64> {
        let raw = decls?.get(prop)?.trim();
        if let Some(inner) = raw.strip_prefix("calc(").and_then(|s| s.strip_suffix(')'))
            && let Some((num, rest)) = inner.split_once('*')
        {
            let rest = rest.trim();
            if rest.contains("--desegnos-unit")
                || rest == "1px"
                || (rest.starts_with("calc(") && rest.contains("100cqw"))
            {
                return num.trim().parse::<f64>().ok().filter(|n| n.is_finite());
            }
        }
        parse_css_length_px(raw, viewport_width_px).or_else(|| parse_px(raw))
    }
    fn walk(
        elements: &mut [Element],
        old_map: &std::collections::BTreeMap<Uuid, Placement>,
        new_map: &std::collections::BTreeMap<Uuid, Placement>,
        old_decls: &std::collections::BTreeMap<Uuid, std::collections::BTreeMap<String, String>>,
        new_decls: &std::collections::BTreeMap<Uuid, std::collections::BTreeMap<String, String>>,
        viewport_width_px: f64,
    ) {
        for element in elements {
            let old_p = old_map.get(&element.id).cloned().unwrap_or_default();
            let new_p = new_map.get(&element.id).cloned().unwrap_or_default();
            let od = old_decls.get(&element.id);
            let nd = new_decls.get(&element.id);
            let left_dx = match (
                decl_coord_px(od, "left", viewport_width_px),
                decl_coord_px(nd, "left", viewport_width_px),
            ) {
                (Some(a), Some(b)) => b - a,
                _ => 0.0,
            };
            let top_dy = match (
                decl_coord_px(od, "top", viewport_width_px),
                decl_coord_px(nd, "top", viewport_width_px),
            ) {
                (Some(a), Some(b)) => b - a,
                _ => 0.0,
            };
            let dx = clean_zero((new_p.x - old_p.x) + left_dx);
            let dy = clean_zero((new_p.y - old_p.y) + top_dy);
            if dx != 0.0 || dy != 0.0 || new_p.width != old_p.width || new_p.height != old_p.height {
                let mut next = element.rect;
                next.x = clean_zero(next.x + dx);
                next.y = clean_zero(next.y + dy);
                if new_p.width != old_p.width
                    && let Some(width) = new_p.width
                {
                    next.width = width;
                }
                if new_p.height != old_p.height
                    && let Some(height) = new_p.height
                {
                    next.height = height;
                }
                if crate::elements::validate_element_rect(&next).is_ok() {
                    element.rect = next;
                }
            }
            if let Some(decls) = nd {
                apply_css_style_changes(od, decls, &mut element.style, Some(element.rect));
                if element.kind.holds_children() {
                    apply_css_layout_changes(od, decls, &element.style, &mut element.layout);
                }
            }
            walk(&mut element.children, old_map, new_map, old_decls, new_decls, viewport_width_px);
        }
    }
    walk(elements, &old_map, &new_map, &old_decls, &new_decls, viewport_width_px);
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

/// A model child can be a sibling in saved HTML (including HTML from Code
/// mode). Keep its inherited canvas translation in the rendered stylesheet,
/// without rewriting the user's source or the older placement rules.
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

/// A self-contained, supported clipboard selection frozen when Copy was pressed.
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
    /// Detect custom markup even when only its containing model layer is copied.
    pub fn copy_has_authored_markup(&self, id: Uuid) -> bool {
        let Some((_, layout, _)) = self.element_with_size(id) else {
            return false;
        };
        let Some(code) = layout
            .code
            .as_ref()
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
        // Model-root buttons only: author containers are retained in the original
        // artwork, not bundled along with their sibling nodes or dependencies.
        let model = layout.elements.iter().find(|e| e.id == source).ok_or_else(cannot_copy)?;
        if !model.children.is_empty() || model.link.is_some() || model.image.is_some() {
            return Err(cannot_copy());
        }
        let code = layout.code.as_ref().ok_or_else(cannot_copy)?;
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
        let layout = self.page_mut(page)?.size_mut(size).ok_or_else(cannot_copy)?;
        let code = layout.code.as_mut().ok_or_else(cannot_copy)?;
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
        let before = model.rect;
        model.id = copy;
        model.rect.x += offset;
        model.rect.y += offset;
        crate::elements::validate_element_rect(&model.rect)?;
        placement.moved(before, model.rect);

        let selector = format!("#{semantic}");
        let new = format!("#{cloned_id}");
        for rule in rules {
            // Each stored rule is a single validated selector and declaration block.
            code.css.push('\n');
            code.css.push_str(&rule.replacen(&selector, &new, 1));
        }
        code.css.push_str(&placement.rule(copy));
        if let Some(script) = script {
            code.js = script;
        }
        code.html = html;
        let index = layout.elements.iter().position(|e| e.id == source)
            .map_or(layout.elements.len(), |i| i + 1);
        layout.elements.insert(index, model);
        Ok(())
    }
}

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
        // The source may have been deleted. Use the original container only
        // when this DOM still has a unique, equivalent parent.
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
        // Source spelling stays byte-for-byte for common, explicitly closed
        // containers, provided reparsing reproduces exactly the intended DOM.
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
    // Keep shebang/directives; bind before author code so a listener
    // referring to a since-deleted original cannot block the copied listener.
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

/// Remove only direct listener registrations that cannot bind after deletion.
/// Leave arbitrary JS, shared callbacks/setup, and effectful arguments intact.
pub(crate) fn remove_layer_listeners(js: &str, hooks: &crate::page_code::RemovedHooks<'_>) -> Option<String> {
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
            js.get(start..end)?;
            // Keep a statement boundary where dropping it could join adjacent
            // expressions or turn a later string into a directive.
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

// Preserve only statically independent listeners. Parse statement and literal
// boundaries with SWC so comments, quotes, formatting, and ASI don't change the
// scope of the cloned handler. Never duplicate arbitrary page initializers.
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
        // Directives and standalone string literals need not be duplicated
        // to rebind an independently validated click handler.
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

/// Extract supported top-level direct event listener statements targeting any of
/// `html_ids` via `document.querySelector("#id")` or `document.getElementById("id")`.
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

/// Rewrite a captured direct event listener statement from `old_id` to `new_id`.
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
    fn sync_from_code_imports_class_var_and_inline_styles_for_ai_buttons() {
        let rect = Rect { x: 20., y: 20., width: 140., height: 44. };
        let button = crate::empty_element(ElementKind::Button, rect);
        let id = button.id;
        let html = format!(
            "<button data-d=\"{id}\" class=\"cta-btn\" style=\"opacity: 0.9;\">Get Started</button>"
        );
        let css = ":root { --brand: #2563eb; } .cta-btn { background: var(--brand); color: white; font-family: 'Inter', sans-serif; font-size: 1rem; font-weight: 600; font-style: italic; letter-spacing: 0.5px; border-radius: 10px; border: 2px solid #1d4ed8; }";
        let mut elements = vec![button];
        sync_from_code("", "", &html, css, &mut elements);
        let style = &elements[0].style;
        assert_eq!(style.fill.as_deref(), Some("#2563eb"));
        assert_eq!(style.text_style.color, "#ffffff");
        assert_eq!(style.text_style.font_family, "Inter");
        assert_eq!(style.text_style.size, 16.0);
        assert_eq!(style.text_style.weight, 600);
        assert!(style.text_style.italic);
        assert_eq!(style.text_style.letter_spacing, 0.5);
        assert_eq!(style.radius, 10.0);
        assert_eq!(style.stroke.width, 2.0);
        assert_eq!(style.stroke.color.as_deref(), Some("#1d4ed8"));
        assert!((style.opacity - 0.9).abs() < 1e-6);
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
    fn sync_from_code_keeps_bounding_box_when_translate_is_baked_into_left_top() {
        let mut btn = crate::empty_element(
            ElementKind::Button,
            Rect { x: 736., y: 640., width: 248., height: 80. },
        );
        btn.name = Some("See More".into());
        let id = btn.id;
        let old_html = format!("<button class=\"d-{}\" data-d=\"{id}\">SEE MORE</button>", id.simple());
        let old_css = format!(
            ".d-{} {{ position: absolute; left: calc(808 * var(--desegnos-unit)); top: calc(646 * var(--desegnos-unit)); width: calc(248 * var(--desegnos-unit)); height: calc(80 * var(--desegnos-unit)); }}\n\
             /* desegnos-position:{id} */\n[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"] {{ translate: -72px -6px !important; }}\n/* end desegnos-position */\n",
            id.simple()
        );
        let (humanized, _) = crate::humanize_class_names(
            &PageCode { html: old_html.clone(), css: old_css.clone(), js: String::new() },
            std::slice::from_ref(&btn),
        );
        let mut elements = vec![btn];
        sync_from_code(&old_html, &old_css, &humanized.html, &humanized.css, &mut elements);
        assert_eq!(elements[0].rect, Rect { x: 736., y: 640., width: 248., height: 80. });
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
    fn sync_from_code_imports_layout_padding_limits_and_border_sides() {
        let stack_el = crate::empty_element(
            ElementKind::Box,
            Rect { x: 0., y: 0., width: 320., height: 200. },
        );
        let grid_el = crate::empty_element(
            ElementKind::Box,
            Rect { x: 0., y: 0., width: 480., height: 240. },
        );
        let s_id = stack_el.id;
        let g_id = grid_el.id;
        let html = format!(
            "<div data-d=\"{s_id}\" class=\"stack-card\">A</div>\
             <div data-d=\"{g_id}\" class=\"grid-card\">B</div>"
        );
        let css = "\
            .stack-card {\
                display: flex;\
                flex-direction: column;\
                align-items: center;\
                justify-content: space-between;\
                flex-wrap: wrap;\
                gap: 16px;\
                padding: 12px 20px;\
                min-width: 180px;\
                max-width: 640px;\
                min-height: 80px;\
                max-height: 400px;\
                border-bottom: 2px solid #334155;\
            }\
            .grid-card {\
                display: grid;\
                grid-template-columns: repeat(3, minmax(0, 1fr));\
                gap: 24px;\
                padding: 16px;\
            }\
        ";
        let mut elements = vec![stack_el, grid_el];
        sync_from_code("", "", &html, css, &mut elements);

        assert_eq!(
            elements[0].style.padding,
            Some(crate::ElementPadding { top: 12., right: 20., bottom: 12., left: 20. })
        );
        assert_eq!(elements[0].style.sizing.min_width, Some(180.));
        assert_eq!(elements[0].style.sizing.max_width, Some(640.));
        assert_eq!(elements[0].style.sizing.min_height, Some(80.));
        assert_eq!(elements[0].style.sizing.max_height, Some(400.));
        assert_eq!(elements[0].style.stroke.width, 2.);
        assert_eq!(elements[0].style.stroke.color.as_deref(), Some("#334155"));
        assert_eq!(
            elements[0].layout,
            crate::ElementLayout::Stack {
                direction: crate::StackDirection::Column,
                gap: 16.,
                padding: 12.,
                align: crate::StackAlign::Center,
                justify: crate::StackJustify::SpaceBetween,
                wrap: true,
            }
        );
        assert_eq!(
            elements[1].layout,
            crate::ElementLayout::Grid {
                columns: 3,
                gap: 24.,
                padding: 16.,
            }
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

        // Patching opacity on a wrapped control must target the visual selector (inner button),
        // not the outer wrapper, so effective opacity is 0.27 rather than 0.27 * 0.55.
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

        // Desktop 1440px reads base 10px gap / 12px padding.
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

        // Mobile 390px reads @media (max-width: 600px) 30px gap / 32px padding.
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
    fn sync_from_code_ignores_flex_layout_on_non_container_elements() {
        let mut button = crate::empty_element(
            crate::ElementKind::Button,
            crate::Rect { x: 40.0, y: 60.0, width: 200.0, height: 64.0 },
        );
        button.name = Some("Download".into());
        let mut tagline = crate::empty_element(
            crate::ElementKind::Text,
            crate::Rect { x: 40.0, y: 140.0, width: 320.0, height: 40.0 },
        );
        tagline.name = Some("Tagline".into());
        let mut box_el = crate::empty_element(
            crate::ElementKind::Box,
            crate::Rect { x: 40.0, y: 200.0, width: 400.0, height: 120.0 },
        );
        box_el.name = Some("Row".into());

        let btn_id = button.id;
        let tag_id = tagline.id;
        let box_id = box_el.id;
        let html = format!(
            r#"<button class="download" data-d="{btn_id}">Download</button>
<p class="tagline" data-d="{tag_id}">Design software</p>
<div class="row" data-d="{box_id}"></div>"#
        );
        let new_css = ".download { display: inline-flex; gap: 10px; }\n.tagline { display: flex; flex-direction: column; }\n.row { display: flex; gap: 16px; }\n";
        let mut elements = vec![button, tagline, box_el];
        sync_from_code_for_width(&html, "", &html, new_css, 1440.0, &mut elements);

        assert!(
            elements[0].layout.is_free(),
            "Button with display: inline-flex must stay Free so Project::validate passes"
        );
        assert!(
            elements[1].layout.is_free(),
            "Text with display: flex must stay Free so Project::validate passes"
        );
        assert!(
            matches!(elements[2].layout, crate::ElementLayout::Stack { gap, .. } if (gap - 16.0).abs() < 0.01),
            "Box with display: flex should still sync its Stack layout"
        );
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

        // Resizing a second time must not duplicate min/max declarations.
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
        // Second call hits cache with identical result.
        assert!(authored_element_has_text(&html, id_a));

        // Changed HTML returns updated result.
        let html_updated = format!(r#"<div data-d="{id_a}"></div><div data-d="{id_b}">Now has text</div>"#);
        assert!(!authored_element_has_text(&html_updated, id_a));
        assert!(authored_element_has_text(&html_updated, id_b));

        // State declarations cache hit + update on CSS change.
        let hover = read_state_declarations(&html, css, id_a, "hover");
        assert_eq!(hover.get("color").map(String::as_str), Some("#ff0000"));
        let hover_cached = read_state_declarations(&html, css, id_a, ":hover");
        assert_eq!(hover_cached, hover);
        let hover_updated = read_state_declarations(&html, "#hero:hover { color: #00ff00; }", id_a, "hover");
        assert_eq!(hover_updated.get("color").map(String::as_str), Some("#00ff00"));
    }

    #[test]
    fn folding_position_translate_into_resolved_cqw_left_top_preserves_element_rect() {
        let id = Uuid::new_v4();
        let html = format!(
            r#"<!doctype html><html><body><div class="desegnos-page"><main><div class="text-1" data-desegnos-layer data-d="{id}">Hello</div></main></div></body></html>"#
        );
        let old_css = format!(
            ":root {{ --desegnos-unit: calc(100cqw / 1440); }}\n\
             .text-1 {{ position: absolute; left: calc(848 * var(--desegnos-unit)); top: calc(384 * var(--desegnos-unit)); width: calc(308 * var(--desegnos-unit)); height: calc(379 * var(--desegnos-unit)); }}\n\
             /* desegnos-position:{id} */\n\
             [data-d=\"{id}\"]{{translate:-20px -32px!important;}}\n\
             /* end desegnos-position */\n"
        );
        let new_css = ":root { --desegnos-unit: calc(100cqw / 1440); }\n\
             .text-1 { position: absolute; left: calc(828 * var(--desegnos-unit)); top: calc(352 * var(--desegnos-unit)); width: calc(308 * var(--desegnos-unit)); height: calc(379 * var(--desegnos-unit)); }\n";
        let mut el = crate::empty_element(
            crate::ElementKind::Text,
            Rect { x: 828.0, y: 352.0, width: 308.0, height: 379.0 },
        );
        el.id = id;
        let mut elements = vec![el];
        sync_from_code_for_width(&html, &old_css, &html, new_css, 1440.0, &mut elements);
        assert_eq!(
            elements[0].rect,
            Rect { x: 828.0, y: 352.0, width: 308.0, height: 379.0 }
        );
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

        // Authored CSS with `var(--colour-<pin_a>)` keeps pin_a, and live CEF
        // `getComputedStyle` returning `rgb(150, 209, 170)` preserves pin_a.
        let from_code = resolve_element_style_from_code_for_width(&html, &css_pin_a, id, &base, 1440.0);
        assert_eq!(from_code.references.text_colour, Some(pin_a));
        let mut computed = std::collections::BTreeMap::new();
        computed.insert("color".into(), "rgb(150, 209, 170)".into());
        let overlaid = apply_computed_css_style(&computed, &from_code);
        assert_eq!(overlaid.text_style.color, "#96d1aa");
        assert_eq!(overlaid.references.text_colour, Some(pin_a));

        // A second pin with the exact same hex resolves to its own UUID (pin_b).
        let from_code_b = resolve_element_style_from_code_for_width(&html, &css_pin_b, id, &base, 1440.0);
        assert_eq!(from_code_b.references.text_colour, Some(pin_b));
        let overlaid_b = apply_computed_css_style(&computed, &from_code_b);
        assert_eq!(overlaid_b.references.text_colour, Some(pin_b));

        // An independent literal with the same hex clears the reference (Custom).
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
        // Other elements sharing .download stay enabled.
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
