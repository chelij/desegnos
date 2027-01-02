use crate::limits::{
    DEFAULT_PICTURE_WIDTH, LINE_HEIGHT_MAX, MAX_FONT_FAMILY_CHARS, MAX_FONT_WEIGHT,
    MAX_GRID_COLUMNS, MAX_IMPORT_CAPTURES, MAX_IMPORT_PAGES, MAX_LAYOUT_SPACING,
    MAX_LETTER_SPACING, MAX_RADIUS, MAX_SHADOW_BLUR, MAX_SHADOW_OFFSET, MAX_STROKE_WIDTH,
    TEXT_SIZE_RANGE,
};
use crate::{
    Result, elements::Element, elements::ElementKind, elements::ElementLayout,
    elements::ElementShadow, elements::ElementStroke,
    elements::ElementStyle, elements::ElementTextStyle, elements::InputType, elements::SizingMode,
    elements::StackAlign, elements::StackDirection, elements::StackJustify, elements::TextAlign,
    model::BoundaryKind, model::OutputType, model::Page, model::PageSize, model::Pointer,
    model::PointerSource, model::PointerTarget, model::Project, model::Rect, model::ReferenceItem,
    model::ReferenceKind, stable_uuid, validation::ensure,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use uuid::Uuid;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebCapture {
    pub url: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub route: String,
    pub title: String,
    pub width: f64,
    pub height: f64,
    pub nodes: Vec<WebNode>,
    #[serde(default)]
    pub scripts: Vec<WebScript>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebScript {
    #[serde(default)]
    pub src: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebNode {
    pub tag: String,
    pub rect: Rect,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub src: Option<String>,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub href: Option<String>,
    #[serde(default)]
    pub input_type: Option<String>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub alt: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub attributes: WebAttributes,
    pub styles: WebStyles,
    #[serde(default)]
    pub children: Vec<WebNode>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WebAttributes {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub class_name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub aria_expanded: Option<String>,
    #[serde(default)]
    pub aria_controls: Option<String>,
    #[serde(default)]
    pub data_toggle: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct WebStyles {
    pub background: String,
    pub background_image: String,
    pub background_size: String,
    pub background_position: String,
    pub background_repeat: String,
    pub background_origin: String,
    pub background_clip: String,
    pub background_blend_mode: String,
    pub object_fit: String,
    pub object_position: String,
    pub box_shadow: String,
    pub border_radius_css: String,
    pub border_style: String,
    pub text_transform: String,
    pub text_decoration: String,
    pub overflow: String,
    pub mix_blend_mode: String,
    pub filter: String,
    pub backdrop_filter: String,
    pub padding_top: f64,
    pub padding_right: f64,
    pub padding_bottom: f64,
    pub padding_left: f64,
    pub color: String,
    pub border_color: String,
    pub border_width: f64,
    pub radius: f64,
    pub opacity: f64,
    pub shadow_x: f64,
    pub shadow_y: f64,
    pub shadow_blur: f64,
    pub shadow_color: String,
    pub font_family: String,
    pub font_size: f64,
    pub font_weight: f64,
    pub italic: bool,
    pub line_height: f64,
    pub letter_spacing: f64,
    pub align: String,
    pub display: String,
    pub direction: String,
    pub row_gap: f64,
    pub column_gap: f64,
    pub padding: f64,
    pub columns: u32,
    pub align_items: String,
    pub justify_content: String,
    pub wrap: bool,
}

impl Default for WebStyles {
    fn default() -> Self {
        let text = ElementTextStyle::default();
        Self {
            background: String::new(),
            background_image: String::new(),
            background_size: String::new(),
            background_position: String::new(),
            background_repeat: String::new(),
            background_origin: String::new(),
            background_clip: String::new(),
            background_blend_mode: String::new(),
            object_fit: String::new(),
            object_position: String::new(),
            box_shadow: String::new(),
            border_radius_css: String::new(),
            border_style: String::new(),
            text_transform: String::new(),
            text_decoration: String::new(),
            overflow: String::new(),
            mix_blend_mode: String::new(),
            filter: String::new(),
            backdrop_filter: String::new(),
            padding_top: 0.0,
            padding_right: 0.0,
            padding_bottom: 0.0,
            padding_left: 0.0,
            color: String::new(),
            border_color: String::new(),
            border_width: 0.0,
            radius: 0.0,
            opacity: 1.0,
            shadow_x: 0.0,
            shadow_y: 0.0,
            shadow_blur: 0.0,
            shadow_color: String::new(),
            font_family: String::new(),
            font_size: text.size,
            font_weight: f64::from(text.weight),
            italic: false,
            line_height: text.line_height,
            letter_spacing: 0.0,
            align: String::new(),
            display: String::new(),
            direction: String::new(),
            row_gap: 0.0,
            column_gap: 0.0,
            padding: 0.0,
            columns: 1,
            align_items: String::new(),
            justify_content: String::new(),
            wrap: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ImportedWebsite {
    pub pages: Vec<Page>,
    pub reference: Vec<ReferenceItem>,
    pub pointers: Vec<Pointer>,
    pub warnings: Vec<String>,
}

const MAX_IMPORTED_DATA_IMAGE_URI_BYTES: usize = 12 * 1024 * 1024;

fn valid_imported_image_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("data:") {
        lower.starts_with("data:image/")
            && trimmed.len() <= MAX_IMPORTED_DATA_IMAGE_URI_BYTES
            && trimmed.contains(',')
    } else {
        true
    }
}

pub fn css_background_image_urls(value: &str) -> Vec<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    let urls: Vec<String> = crate::website::raw_css_urls(trimmed)
        .into_iter()
        .map(|url| url.trim().to_owned())
        .filter(|url| valid_imported_image_url(url))
        .collect();
    if !urls.is_empty() {
        return urls;
    }
    if trimmed.to_ascii_lowercase().contains("gradient(") {
        return Vec::new();
    }
    if valid_imported_image_url(trimmed) {
        vec![trimmed.to_owned()]
    } else {
        Vec::new()
    }
}

pub fn css_background_image_url(value: &str) -> Option<String> {
    css_background_image_urls(value).into_iter().next()
}

fn sanitize_imported_css_value(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.contains([';', '{', '}', '\0', '\r', '\n'])
        || trimmed.len() > 2048
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn split_top_level_commas(value: &str) -> Vec<&str> {
    let bytes = value.as_bytes();
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut quote: Option<u8> = None;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                parts.push(value[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    let tail = value[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn rewrite_url_calls_in_layer(layer: &str, picture_ids: &BTreeMap<String, Uuid>) -> Option<String> {
    let bytes = layer.as_bytes();
    let mut out = String::with_capacity(layer.len());
    let mut i = 0usize;
    let mut found_url = false;
    while i < bytes.len() {
        if i + 4 <= bytes.len() && bytes[i..i + 4].eq_ignore_ascii_case(b"url(") {
            found_url = true;
            let mut j = i + 4;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let raw_start;
            let raw_end;
            let close;
            if j < bytes.len() && matches!(bytes[j], b'"' | b'\'') {
                let q = bytes[j];
                j += 1;
                raw_start = j;
                while j < bytes.len() {
                    if bytes[j] == b'\\' && j + 1 < bytes.len() {
                        j += 2;
                        continue;
                    }
                    if bytes[j] == q {
                        break;
                    }
                    j += 1;
                }
                raw_end = j;
                if j < bytes.len() {
                    j += 1;
                }
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                close = if j < bytes.len() && bytes[j] == b')' {
                    j + 1
                } else {
                    return None;
                };
            } else {
                raw_start = j;
                while j < bytes.len() && bytes[j] != b')' {
                    j += 1;
                }
                if j >= bytes.len() {
                    return None;
                }
                raw_end = j;
                close = j + 1;
            }
            let raw_url = layer[raw_start..raw_end].trim();
            let pic_id = picture_ids.get(raw_url).or_else(|| {
                let unescaped = raw_url.replace("\\\"", "\"").replace("\\'", "'").replace("\\ ", " ");
                picture_ids.get(&unescaped)
            })?;
            out.push_str(&format!(r#"url("desegnos-pic://{pic_id}")"#));
            i = close;
        } else {
            let ch = layer[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    if found_url {
        Some(out)
    } else {
        Some(layer.to_owned())
    }
}

fn rewrite_imported_background_image(
    raw: &str,
    picture_ids: &BTreeMap<String, Uuid>,
) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.contains(['\0', '\r', '\n'])
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("url(") || lower.contains("gradient(") {
        let mut rewritten = Vec::new();
        let mut has_paint = false;
        for layer in split_top_level_commas(trimmed) {
            if layer.is_empty() || layer.eq_ignore_ascii_case("none") {
                rewritten.push("none".to_owned());
                continue;
            }
            if let Some(mapped) = rewrite_url_calls_in_layer(layer, picture_ids)
                && let Some(clean) = sanitize_imported_css_value(&mapped)
            {
                rewritten.push(clean);
                has_paint = true;
            } else {
                rewritten.push("none".to_owned());
            }
        }
        if !has_paint {
            return None;
        }
        let joined = rewritten.join(", ");
        return sanitize_imported_css_value(&joined);
    }
    let pic_id = picture_ids.get(trimmed)?;
    Some(format!(r#"url("desegnos-pic://{pic_id}")"#))
}

fn extract_page_background(nodes: &[WebNode], colours: &Colours) -> Option<String> {
    for node in nodes {
        let tag = node.tag.trim().to_ascii_lowercase();
        if tag == "html" {
            if let Some(bg) = colours.colour(&node.styles.background) {
                return Some(bg);
            }
            for child in &node.children {
                if child.tag.trim().eq_ignore_ascii_case("body")
                    && let Some(bg) = colours.colour(&child.styles.background)
                {
                    return Some(bg);
                }
            }
        } else if tag == "body"
            && let Some(bg) = colours.colour(&node.styles.background)
        {
            return Some(bg);
        }
    }
    None
}

pub fn web_capture_image_sources(captures: &[WebCapture]) -> Vec<String> {
    let mut sources = BTreeSet::new();
    for capture in captures {
        collect_sources(&capture.nodes, &mut sources);
    }
    sources.into_iter().collect()
}

fn collect_sources(nodes: &[WebNode], sources: &mut BTreeSet<String>) {
    for node in nodes {
        let tag = node.tag.trim();
        let source = if tag.eq_ignore_ascii_case("img") {
            node.src.as_deref()
        } else if tag.eq_ignore_ascii_case("video") {
            node.poster.as_deref()
        } else {
            None
        };
        if let Some(source) = source.map(str::trim).filter(|value| !value.is_empty()) {
            sources.insert(source.to_owned());
        }
        for bg_url in css_background_image_urls(&node.styles.background_image) {
            sources.insert(bg_url);
        }
        collect_sources(&node.children, sources);
    }
}

struct PagePlan<'a> {
    url: String,
    desktop: &'a WebCapture,
    phone: Option<&'a WebCapture>,
    path: String,
    name: String,
    page_id: Uuid,
    size_id: Uuid,
    phone_size_id: Uuid,
}

fn normalize_url(value: &str) -> String {
    let mut value = value.trim().to_owned();
    if let Some(index) = value.find(['#', '?']) {
        value.truncate(index);
    }
    for suffix in ["/index.html", "/index.htm"] {
        if value.to_ascii_lowercase().ends_with(suffix) {
            value.truncate(value.len() - suffix.len() + 1);
        }
    }
    let file = value.rfind('/').map_or(0, |slash| slash + 1);
    for extension in [".html", ".htm"] {
        if value.len() > file + extension.len() && value.to_ascii_lowercase().ends_with(extension) {
            value.truncate(value.len() - extension.len());
        }
    }
    while value.len() > 1 && value.ends_with('/') {
        value.pop();
    }
    value
}

fn internal_href(
    href: &str,
    page_url: &str,
    page_paths: &BTreeMap<String, String>,
    own_hosts: &BTreeSet<String>,
) -> Option<String> {
    let target = normalize_url(href);
    let page = normalize_url(page_url);
    if target.is_empty() || target == page {
        return None;
    }
    if let Some(path) = page_paths.get(&target) {
        return Some(path.clone());
    }
    let page_path = served_path(&page)?;
    let linked = url::Url::parse(page_url).ok()?.join(href).ok()?;
    let linked_path = served_path(linked.as_str()).or_else(|| {
        (matches!(linked.scheme(), "http" | "https")
            && linked
                .host_str()
                .is_some_and(|host| own_hosts.contains(&host.to_ascii_lowercase())))
        .then(|| normalize_url(linked.path()))
    })?;
    if linked_path.eq_ignore_ascii_case(&page_path) {
        return None;
    }
    page_paths
        .iter()
        .find(|(url, _)| {
            served_path(url).is_some_and(|path| path.eq_ignore_ascii_case(&linked_path))
        })
        .map(|(_, path)| path.clone())
}

fn own_hosts(captures: &[WebCapture], page_paths: &BTreeMap<String, String>) -> BTreeSet<String> {
    fn hrefs<'a>(nodes: &'a [WebNode], out: &mut Vec<&'a str>) {
        for node in nodes {
            if let Some(href) = node.href.as_deref() {
                out.push(href);
            }
            hrefs(&node.children, out);
        }
    }
    let pages: BTreeSet<String> = page_paths
        .keys()
        .filter_map(|url| served_path(url))
        .filter(|path| path != "/")
        .map(|path| path.to_ascii_lowercase())
        .collect();
    let mut matches: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut by_file = BTreeSet::new();
    for capture in captures {
        let mut links = Vec::new();
        hrefs(&capture.nodes, &mut links);
        for link in links {
            let Ok(url) = url::Url::parse(link) else {
                continue;
            };
            let (Some(host), true) = (url.host_str(), matches!(url.scheme(), "http" | "https"))
            else {
                continue;
            };
            let path = normalize_url(url.path()).to_ascii_lowercase();
            if served_path(url.as_str()).is_none() && pages.contains(&path) {
                let file = url.path().to_ascii_lowercase();
                if file.ends_with(".htm") || file.ends_with(".html") {
                    by_file.insert(host.to_ascii_lowercase());
                }
                matches
                    .entry(host.to_ascii_lowercase())
                    .or_default()
                    .insert(path);
            }
        }
    }
    matches
        .into_iter()
        .filter(|(host, paths)| paths.len() >= 2 || by_file.contains(host))
        .map(|(host, _)| host)
        .collect()
}

fn served_path(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host_str()?;
    if !(host.eq_ignore_ascii_case("127.0.0.1") || host.eq_ignore_ascii_case("localhost")) {
        return None;
    }
    let path = parsed.path().strip_prefix('/')?;
    let suffix = path.find('/').map_or("/", |slash| &path[slash..]);
    Some(normalize_url(suffix))
}

fn parse_colour(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    if value.is_empty() || value == "transparent" {
        return None;
    }
    if let Some(hex) = value.strip_prefix('#') {
        let valid = crate::limits::is_hex_colour(&value);
        return valid.then(|| format!("#{hex}"));
    }
    let start = value.find('(')?;
    if !value.starts_with("rgb") || !value.ends_with(')') {
        return None;
    }
    let parts: Vec<f64> = value[start + 1..value.len() - 1]
        .split(|character: char| character == ',' || character.is_whitespace() || character == '/')
        .filter(|part| !part.is_empty())
        .filter_map(|part| {
            let part = part.trim();
            if let Some(percent) = part.strip_suffix('%') {
                percent.parse::<f64>().ok().map(|value| value * 2.55)
            } else {
                part.parse::<f64>().ok()
            }
        })
        .collect();
    if parts.len() < 3 {
        return None;
    }
    let channel = |value: f64| value.clamp(0.0, 255.0).round() as u8;
    let alpha = parts.get(3).copied().unwrap_or(1.0);
    if alpha <= 0.001 {
        return None;
    }
    let (r, g, b) = (channel(parts[0]), channel(parts[1]), channel(parts[2]));
    if alpha >= 0.999 {
        Some(format!("#{r:02x}{g:02x}{b:02x}"))
    } else {
        Some(format!(
            "#{r:02x}{g:02x}{b:02x}{:02x}",
            (alpha * 255.0).round() as u8
        ))
    }
}

struct ColourEntry {
    raw: [u8; 96],
    len: usize,
    colour: Option<String>,
}

impl Default for ColourEntry {
    fn default() -> Self {
        Self { raw: [0; 96], len: 0, colour: None }
    }
}

#[derive(Default)]
struct Colours(RefCell<[ColourEntry; 16]>);

impl Colours {
    fn map<T>(&self, raw: &str, f: impl FnOnce(&Option<String>) -> T) -> T {
        if raw.is_empty() || raw == "transparent" {
            return f(&None);
        }
        if raw.len() > 96 || raw.starts_with('#') {
            return f(&parse_colour(raw));
        }
        let mut h = DefaultHasher::new();
        raw.hash(&mut h);
        let mut slots = self.0.borrow_mut();
        let i = h.finish() as usize % slots.len();
        let entry = &mut slots[i];
        if raw.as_bytes() != &entry.raw[..entry.len] {
            entry.len = raw.len();
            entry.raw[..entry.len].copy_from_slice(raw.as_bytes());
            entry.colour = parse_colour(raw);
        }
        f(&entry.colour)
    }

    fn colour(&self, raw: &str) -> Option<String> {
        self.map(raw, Clone::clone)
    }

    fn visible(&self, raw: &str) -> bool {
        self.map(raw, Option::is_some)
    }
}

fn text_align(value: &str) -> TextAlign {
    match value.trim().to_ascii_lowercase().as_str() {
        "center" => TextAlign::Center,
        "right" | "end" => TextAlign::Right,
        _ => TextAlign::Left,
    }
}

fn font_family(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        "system-ui".into()
    } else {
        value.chars().take(MAX_FONT_FAMILY_CHARS).collect()
    }
}

fn text_style(styles: &WebStyles, colours: &Colours) -> ElementTextStyle {
    ElementTextStyle {
        font_family: font_family(&styles.font_family),
        size: styles.font_size.clamp(TEXT_SIZE_RANGE.0, TEXT_SIZE_RANGE.1),
        weight: styles
            .font_weight
            .clamp(1.0, f64::from(MAX_FONT_WEIGHT))
            .round() as u16,
        italic: styles.italic,
        line_height: styles.line_height.clamp(0.0, LINE_HEIGHT_MAX),
        letter_spacing: styles
            .letter_spacing
            .clamp(-MAX_LETTER_SPACING, MAX_LETTER_SPACING),
        color: colours.colour(&styles.color).unwrap_or_else(|| ElementTextStyle::default().color),
        align: text_align(&styles.align),
        vertical_align: crate::elements::VerticalAlign::Top,
        decoration: None,
    }
}

fn element_style(styles: &WebStyles, text: bool, colours: &Colours) -> ElementStyle {
    let radius = styles.radius.clamp(0.0, MAX_RADIUS);
    ElementStyle {
        artwork_transform: None,
        flip_x: false,
        flip_y: false,
        sizing: Default::default(),
        padding: None,
        references: Default::default(),
        fill: if text {
            None
        } else {
            colours.colour(&styles.background)
        },
        stroke: if text {
            ElementStroke {
                color: None,
                width: 0.0,
                style: Default::default(),
                sides: Default::default(),
            }
        } else {
            ElementStroke {
                color: colours.colour(&styles.border_color).filter(|_| styles.border_width >= 0.5),
                width: styles.border_width.clamp(0.0, MAX_STROKE_WIDTH),
                style: Default::default(),
                sides: Default::default(),
            }
        },
        radius,
        corner_radii: None,
        opacity: styles.opacity.clamp(0.0, 1.0),
        color_filter: None,
        shadow: ElementShadow {
            x: styles.shadow_x.clamp(-MAX_SHADOW_OFFSET, MAX_SHADOW_OFFSET),
            y: styles.shadow_y.clamp(-MAX_SHADOW_OFFSET, MAX_SHADOW_OFFSET),
            blur: styles.shadow_blur.clamp(0.0, MAX_SHADOW_BLUR),
            spread: 0.0,
            inset: false,
            color: colours.colour(&styles.shadow_color),
            color_style: None,
        },
        shadows: Vec::new(),
        layer_blur: 0.0,
        backdrop_blur: 0.0,
        blend_mode: Default::default(),
        overflow: Default::default(),
        clip_path: None,
        text_style: text_style(styles, colours),
    }
}

fn layout_for(styles: &WebStyles) -> ElementLayout {
    let display = styles.display.trim().to_ascii_lowercase();
    if display.contains("flex") {
        let direction = if styles.direction.trim().eq_ignore_ascii_case("row") {
            StackDirection::Row
        } else if styles.direction.trim().eq_ignore_ascii_case("column") {
            StackDirection::Column
        } else {
            StackDirection::Row
        };
        let gap = if direction == StackDirection::Row {
            styles.column_gap.max(styles.row_gap)
        } else {
            styles.row_gap.max(styles.column_gap)
        };
        let align = match styles.align_items.trim().to_ascii_lowercase().as_str() {
            "center" => StackAlign::Center,
            "end" | "flex-end" => StackAlign::End,
            "stretch" => StackAlign::Stretch,
            _ => StackAlign::Start,
        };
        let justify = match styles.justify_content.trim().to_ascii_lowercase().as_str() {
            "center" => StackJustify::Center,
            "end" | "flex-end" | "right" => StackJustify::End,
            "space-between" | "space-around" | "space-evenly" => StackJustify::SpaceBetween,
            _ => StackJustify::Start,
        };
        return ElementLayout::Stack {
            direction,
            gap: gap.clamp(0.0, MAX_LAYOUT_SPACING),
            padding: styles.padding.clamp(0.0, MAX_LAYOUT_SPACING),
            align,
            justify,
            wrap: styles.wrap,
        };
    }
    if display.contains("grid") {
        return ElementLayout::Grid {
            columns: styles.columns.clamp(1, MAX_GRID_COLUMNS),
            gap: styles
                .row_gap
                .max(styles.column_gap)
                .clamp(0.0, MAX_LAYOUT_SPACING),
            padding: styles.padding.clamp(0.0, MAX_LAYOUT_SPACING),
        };
    }
    ElementLayout::Free
}

fn visual(styles: &WebStyles, colours: &Colours) -> bool {
    let has_bg_image = !styles.background_image.trim().is_empty()
        && !styles.background_image.trim().eq_ignore_ascii_case("none");
    colours.visible(&styles.background)
        || has_bg_image
        || (styles.border_width >= 0.5 && colours.visible(&styles.border_color))
        || styles.shadow_blur > 0.0 && colours.visible(&styles.shadow_color)
        || styles.radius > 0.0
        || styles.opacity < 0.999
}

fn rect_local(rect: Rect, origin: (f64, f64)) -> Rect {
    Rect {
        x: rect.x - origin.0,
        y: rect.y - origin.1,
        width: rect.width,
        height: rect.height,
    }
}

fn is_text_tag(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "span"
            | "strong"
            | "em"
            | "b"
            | "i"
            | "u"
            | "small"
            | "li"
            | "blockquote"
            | "figcaption"
            | "label"
            | "legend"
            | "th"
            | "td"
            | "dt"
            | "dd"
            | "cite"
            | "q"
            | "code"
            | "pre"
            | "summary"
            | "address"
    )
}

fn is_skipped(tag: &str) -> bool {
    matches!(
        tag,
        "script"
            | "style"
            | "link"
            | "meta"
            | "head"
            | "title"
            | "noscript"
            | "template"
            | "br"
            | "option"
            | "optgroup"
            | "col"
            | "colgroup"
            | "source"
            | "track"
            | "wbr"
    )
}

fn clip_text(value: &str) -> String {
    value
        .split('\0')
        .next()
        .unwrap_or_default()
        .chars()
        .take(crate::limits::MAX_PROMPT_CHARS)
        .collect()
}

fn trimmed_text(value: Option<&str>) -> Option<String> {
    let value = value?;
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    (!value.is_empty()).then_some(value)
}

fn descendant_text(nodes: &[WebNode]) -> Option<String> {
    for node in nodes {
        if let Some(text) = trimmed_text(node.text.as_deref()) {
            return Some(text);
        }
        if let Some(text) = descendant_text(&node.children) {
            return Some(text);
        }
    }
    None
}

struct Converter<'a> {
    page: &'a PagePlan<'a>,
    picture_ids: &'a BTreeMap<String, Uuid>,
    page_paths: &'a BTreeMap<String, String>,
    own_hosts: &'a BTreeSet<String>,
    colours: &'a Colours,
    element_count: usize,
    warnings: Vec<String>,
}

impl Converter<'_> {
    fn element_id(&self, path: &[usize], tag: &str) -> Uuid {
        stable_uuid(&format!(
            "website:{}:{}:{}",
            normalize_url(&self.page.url),
            tag,
            path.iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(".")
        ))
    }

    fn map_link(&self, href: Option<&str>) -> Option<String> {
        let href = href?.trim();
        if href.is_empty() {
            return None;
        }
        if let Some(path) = internal_href(href, &self.page.url, self.page_paths, self.own_hosts) {
            return Some(path);
        }
        if let (Ok(page), Ok(target)) = (url::Url::parse(&self.page.url), url::Url::parse(href))
            && page.origin() == target.origin()
        {
            return None;
        }
        let href = href.trim();
        crate::limits::valid_http_url(href).then(|| href.to_owned())
    }

    fn picture(&self, source: Option<&str>) -> Option<Uuid> {
        self.picture_ids.get(source?.trim()).copied()
    }

    fn imported_css_overrides(&self, node: &WebNode, is_img: bool) -> BTreeMap<String, String> {
        let mut overrides = BTreeMap::new();
        if is_img {
            let fit = node.styles.object_fit.trim().to_ascii_lowercase();
            if matches!(fit.as_str(), "fill" | "contain" | "cover" | "none" | "scale-down") {
                overrides.insert("object-fit".into(), fit);
            }
            if let Some(pos) = sanitize_imported_css_value(&node.styles.object_position) {
                overrides.insert("object-position".into(), pos);
            }
        }
        if let Some(bg_image) =
            rewrite_imported_background_image(&node.styles.background_image, self.picture_ids)
        {
            overrides.insert("background-image".into(), bg_image);
            for (prop, raw) in [
                ("background-size", &node.styles.background_size),
                ("background-position", &node.styles.background_position),
                ("background-repeat", &node.styles.background_repeat),
                ("background-origin", &node.styles.background_origin),
                ("background-clip", &node.styles.background_clip),
            ] {
                if let Some(val) = sanitize_imported_css_value(raw) {
                    overrides.insert(prop.into(), val);
                }
            }
            if let Some(blend) = sanitize_imported_css_value(&node.styles.background_blend_mode)
                && split_top_level_commas(&blend)
                    .iter()
                    .any(|m| !m.eq_ignore_ascii_case("normal"))
            {
                overrides.insert("background-blend-mode".into(), blend);
            }
        }
        for (prop, raw, default_kw) in [
            ("box-shadow", &node.styles.box_shadow, "none"),
            ("text-transform", &node.styles.text_transform, "none"),
            ("text-decoration", &node.styles.text_decoration, "none"),
            ("overflow", &node.styles.overflow, "visible"),
            ("mix-blend-mode", &node.styles.mix_blend_mode, "normal"),
            ("filter", &node.styles.filter, "none"),
            ("backdrop-filter", &node.styles.backdrop_filter, "none"),
        ] {
            if let Some(val) = sanitize_imported_css_value(raw)
                && !val.eq_ignore_ascii_case(default_kw)
            {
                if prop == "backdrop-filter" {
                    overrides.insert("-webkit-backdrop-filter".into(), val.clone());
                }
                overrides.insert(prop.into(), val);
            }
        }
        if let Some(val) = sanitize_imported_css_value(&node.styles.border_radius_css)
            && val.contains([' ', '/'])
            && val != "0px"
        {
            overrides.insert("border-radius".into(), val);
        }
        if node.styles.border_width >= 0.5
            && let Some(val) = sanitize_imported_css_value(&node.styles.border_style)
            && !matches!(val.to_ascii_lowercase().as_str(), "none" | "solid")
        {
            overrides.insert("border-style".into(), val);
        }
        let pad = [
            node.styles.padding_top,
            node.styles.padding_right,
            node.styles.padding_bottom,
            node.styles.padding_left,
        ];
        if pad.iter().all(|v| v.is_finite() && *v >= 0.0)
            && pad.iter().any(|&v| v > 0.0)
            && pad.windows(2).any(|w| (w[0] - w[1]).abs() > 0.01)
        {
            let fmt = |v: f64| {
                let c = v.clamp(0.0, MAX_LAYOUT_SPACING);
                if (c - c.round()).abs() < 0.01 {
                    format!("{}px", c.round() as i64)
                } else {
                    format!("{c:.2}px")
                }
            };
            overrides.insert(
                "padding".into(),
                format!("{} {} {} {}", fmt(pad[0]), fmt(pad[1]), fmt(pad[2]), fmt(pad[3])),
            );
        }
        overrides
    }

    fn node_style(&self, node: &WebNode, text: bool) -> ElementStyle {
        let mut style = element_style(&node.styles, text, self.colours);
        let limit = node.rect.width.min(node.rect.height) / 2.0;
        if limit.is_finite() {
            style.radius = style.radius.min(limit.max(0.0));
        }
        style
    }

    fn elements(
        &self,
        node: &WebNode,
        origin: (f64, f64),
        path: &mut Vec<usize>,
        depth: usize,
    ) -> Vec<Element> {
        if depth > crate::limits::MAX_ELEMENT_DEPTH.saturating_sub(4)
            || self.element_count >= crate::limits::MAX_ELEMENTS
        {
            return vec![];
        }
        let tag = node.tag.trim().to_ascii_lowercase();
        if is_skipped(&tag) || node.styles.opacity <= 0.001 {
            return vec![];
        }
        if !node.rect.width.is_finite()
            || !node.rect.height.is_finite()
            || node.rect.width < 1.0
            || node.rect.height < 1.0
        {
            return vec![];
        }
        let local = rect_local(node.rect, origin);
        let text = trimmed_text(node.text.as_deref());
        let mut children = Vec::new();
        for (index, child) in node.children.iter().enumerate() {
            path.push(index);
            children.extend(self.elements(child, (node.rect.x, node.rect.y), path, depth + 1));
            path.pop();
        }

        if tag == "img" {
            let Some(image) = self.picture(node.src.as_deref()) else {
                return vec![];
            };
            let mut element = Element {
                id: self.element_id(path, &tag),
                style: self.node_style(node, false),
                text: clip_text(node.alt.as_deref().unwrap_or_default()),
                image: Some(image),
                ..crate::element_edit::empty_element(ElementKind::Image, local)
            };
            element.meta.imported_css = self.imported_css_overrides(node, true);
            return [element].into();
        }
        if tag == "video" {
            if let Some(url) = self.map_link(node.src.as_deref()) {
                return [self.base_element(
                    &tag,
                    path,
                    local,
                    node,
                    ElementKind::Video,
                    &text,
                    Some(url),
                    children,
                )]
                .into();
            }
            let Some(image) = self.picture(node.poster.as_deref()) else {
                return vec![];
            };
            let mut element = self.base_element(
                &tag,
                path,
                local,
                node,
                ElementKind::Image,
                &text,
                None,
                vec![],
            );
            element.image = Some(image);
            return [element].into();
        }
        if tag == "audio" {
            let Some(url) = self.map_link(node.src.as_deref()) else {
                return vec![];
            };
            return [self.base_element(
                &tag,
                path,
                local,
                node,
                ElementKind::Audio,
                &text,
                Some(url),
                children,
            )]
            .into();
        }
        if tag == "iframe" || tag == "embed" || tag == "object" {
            let Some(url) = self.map_link(node.src.as_deref()) else {
                return vec![];
            };
            return [self.base_element(
                &tag,
                path,
                local,
                node,
                ElementKind::Embed,
                &text,
                Some(url),
                children,
            )]
            .into();
        }
        if tag == "input" {
            let kind = node
                .input_type
                .as_deref()
                .unwrap_or("text")
                .trim()
                .to_ascii_lowercase();
            if kind == "hidden" {
                return vec![];
            }
            let value = if matches!(kind.as_str(), "checkbox" | "radio") {
                trimmed_text(node.alt.as_deref())
                    .or_else(|| trimmed_text(node.attributes.name.as_deref()))
            } else {
                trimmed_text(node.value.as_deref())
                    .or_else(|| trimmed_text(node.placeholder.as_deref()))
            };
            let element_kind = match kind.as_str() {
                "checkbox" => ElementKind::Checkbox,
                "radio" => ElementKind::Radio,
                "submit" | "button" | "reset" | "image" => ElementKind::Button,
                _ => ElementKind::Input {
                    input_type: InputType::from_html_keyword(&kind),
                },
            };
            return [self.base_element(
                &tag,
                path,
                local,
                node,
                element_kind,
                &value,
                None,
                vec![],
            )]
            .into();
        }
        if tag == "textarea" {
            let value = trimmed_text(node.value.as_deref())
                .or_else(|| trimmed_text(node.placeholder.as_deref()));
            return [self.base_element(
                &tag,
                path,
                local,
                node,
                ElementKind::Textarea,
                &value,
                None,
                vec![],
            )]
            .into();
        }
        if tag == "select" {
            let element = self.base_element(
                &tag,
                path,
                local,
                node,
                ElementKind::Select {
                    options: node.options.clone(),
                },
                &text,
                None,
                vec![],
            );
            return [element].into();
        }
        if tag == "a" {
            let url = self.map_link(node.href.as_deref());
            let inline_children = node
                .children
                .iter()
                .all(|child| is_text_tag(&child.tag.trim().to_ascii_lowercase()));
            let label = text.clone().or_else(|| {
                inline_children
                    .then(|| descendant_text(&node.children))
                    .flatten()
            });
            if let Some(label) = label.filter(|_| children.is_empty() || inline_children) {
                if url.is_some() {
                    return [self.base_element(
                        &tag,
                        path,
                        local,
                        node,
                        ElementKind::Link,
                        &Some(label),
                        url,
                        vec![],
                    )]
                    .into();
                }
                return [self.text_element(&tag, path, local, node, &label)].into();
            }
            let element = self.base_element(
                &tag,
                path,
                local,
                node,
                ElementKind::Box,
                &text,
                url,
                children,
            );
            return [element].into();
        }
        if tag == "button" {
            let value = text
                .or_else(|| descendant_text(&node.children))
                .or_else(|| trimmed_text(node.value.as_deref()))
                .or_else(|| trimmed_text(node.alt.as_deref()))
                .unwrap_or_else(|| "Button".into());
            return [self.base_element(
                &tag,
                path,
                local,
                node,
                ElementKind::Button,
                &Some(value),
                None,
                vec![],
            )]
            .into();
        }
        if is_text_tag(&tag)
            && let Some(text) = text.clone()
        {
            let has_bg_picture =
                rewrite_imported_background_image(&node.styles.background_image, self.picture_ids)
                    .is_some();
            if children.is_empty() && !has_bg_picture {
                return [self.text_element(&tag, path, local, node, &text)].into();
            }
            let mut merged = children;
            let mut text_element = self.text_element(
                &tag,
                path,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: local.width,
                    height: local.height,
                },
                node,
                &text,
            );
            text_element.id = stable_uuid(&format!(
                "{}:{}:text",
                self.element_id(path, &tag),
                path.len()
            ));
            merged.insert(0, text_element);
            let layout = layout_for(&node.styles);
            if !visual(&node.styles, self.colours) && matches!(layout, ElementLayout::Free) {
                return merged
                    .into_iter()
                    .map(|mut child| {
                        child.rect.x += node.rect.x - origin.0;
                        child.rect.y += node.rect.y - origin.1;
                        child
                    })
                    .collect();
            }
            let boxed = self.base_element(
                &tag,
                path,
                local,
                node,
                ElementKind::Box,
                &None,
                None,
                merged,
            );
            return [boxed].into();
        }

        let layout = layout_for(&node.styles);
        let keep = visual(&node.styles, self.colours) || !matches!(layout, ElementLayout::Free);
        if !keep {
            if let Some(text) = text {
                let mut merged = children;
                merged.insert(0, self.text_element(&tag, path, local, node, &text));
                return merged;
            }
            return children
                .into_iter()
                .map(|mut child| {
                    child.rect.x += node.rect.x - origin.0;
                    child.rect.y += node.rect.y - origin.1;
                    child
                })
                .collect();
        }
        let element = self.base_element(
            &tag,
            path,
            local,
            node,
            ElementKind::Box,
            &text,
            None,
            children,
        );
        [element].into()
    }

    fn children_elements(
        &self,
        node: &WebNode,
        path: &mut Vec<usize>,
        depth: usize,
        origin: (f64, f64),
    ) -> Vec<Element> {
        let mut elements = Vec::new();
        for (index, child) in node.children.iter().enumerate() {
            path.push(index);
            elements.extend(self.elements(child, origin, path, depth + 1));
            path.pop();
        }
        elements
    }

    fn body_elements(&self, nodes: &[WebNode], width: f64, height: u32) -> Vec<Element> {
        let mut adjusted = nodes.to_vec();
        let has_canvas_paint = |styles: &WebStyles| {
            self.colours.visible(&styles.background)
                || rewrite_imported_background_image(&styles.background_image, self.picture_ids)
                    .is_some()
        };
        let clear_bg_fields = |styles: &mut WebStyles| {
            styles.background.clear();
            styles.background_image.clear();
            styles.background_size.clear();
            styles.background_position.clear();
            styles.background_repeat.clear();
            styles.background_origin.clear();
            styles.background_clip.clear();
            styles.background_blend_mode.clear();
        };
        let mut propagated_canvas: Option<WebStyles> = None;
        for root in &mut adjusted {
            let tag = root.tag.trim().to_ascii_lowercase();
            if tag == "html" {
                if has_canvas_paint(&root.styles) {
                    if rewrite_imported_background_image(
                        &root.styles.background_image,
                        self.picture_ids,
                    )
                    .is_some()
                    {
                        propagated_canvas = Some(root.styles.clone());
                        clear_bg_fields(&mut root.styles);
                    }
                    break;
                }
                for child in &mut root.children {
                    if child.tag.trim().eq_ignore_ascii_case("body") {
                        if rewrite_imported_background_image(
                            &child.styles.background_image,
                            self.picture_ids,
                        )
                        .is_some()
                        {
                            propagated_canvas = Some(child.styles.clone());
                            clear_bg_fields(&mut child.styles);
                        }
                        break;
                    }
                }
                break;
            } else if tag == "body" {
                if rewrite_imported_background_image(
                    &root.styles.background_image,
                    self.picture_ids,
                )
                .is_some()
                {
                    propagated_canvas = Some(root.styles.clone());
                    clear_bg_fields(&mut root.styles);
                }
                break;
            }
        }

        let mut path = Vec::new();
        let mut out = self.children_elements(
            &WebNode {
                tag: "body".into(),
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width,
                    height: height as f64,
                },
                text: None,
                src: None,
                poster: None,
                href: None,
                input_type: None,
                placeholder: None,
                value: None,
                alt: None,
                options: vec![],
                attributes: WebAttributes::default(),
                styles: WebStyles::default(),
                children: adjusted,
            },
            &mut path,
            0,
            (0.0, 0.0),
        );
        if let Some(canvas_styles) = propagated_canvas {
            let canvas_rect = Rect {
                x: 0.0,
                y: 0.0,
                width,
                height: f64::from(height),
            };
            let canvas_node = WebNode {
                tag: "div".into(),
                rect: canvas_rect,
                text: None,
                src: None,
                poster: None,
                href: None,
                input_type: None,
                placeholder: None,
                value: None,
                alt: None,
                options: vec![],
                attributes: WebAttributes::default(),
                styles: canvas_styles,
                children: vec![],
            };
            let mut backdrop = Element {
                id: stable_uuid(&format!(
                    "website:{}:canvas-backdrop",
                    normalize_url(&self.page.url)
                )),
                name: Some("Canvas background".into()),
                style: self.node_style(&canvas_node, false),
                ..crate::element_edit::empty_element(ElementKind::Box, canvas_rect)
            };
            backdrop.meta.imported_css = self.imported_css_overrides(&canvas_node, false);
            backdrop.image = css_background_image_url(&canvas_node.styles.background_image)
                .and_then(|url| self.picture(Some(&url)));
            out.insert(0, backdrop);
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn base_element(
        &self,
        tag: &str,
        path: &[usize],
        rect: Rect,
        node: &WebNode,
        kind: ElementKind,
        text: &Option<String>,
        url: Option<String>,
        children: Vec<Element>,
    ) -> Element {
        let layout = if kind.holds_children() {
            layout_for(&node.styles)
        } else {
            ElementLayout::Free
        };
        let image = if kind == ElementKind::Box {
            css_background_image_url(&node.styles.background_image)
                .and_then(|url| self.picture(Some(&url)))
        } else {
            None
        };
        let mut element = Element {
            id: self.element_id(path, tag),
            style: self.node_style(node, false),
            text: clip_text(text.as_deref().unwrap_or_default()),
            url,
            image,
            layout,

            children,
            ..crate::element_edit::empty_element(kind, rect)
        };
        element.meta.imported_css = self.imported_css_overrides(node, false);
        element
    }

    fn text_element(
        &self,
        tag: &str,
        path: &[usize],
        rect: Rect,
        node: &WebNode,
        text: &str,
    ) -> Element {
        Element {
            id: self.element_id(path, &format!("{tag}:text")),
            style: {
                let mut style = self.node_style(node, true);
                if node.children.is_empty()
                    && rect.height <= style.text_style.size * style.text_style.line_height * 1.5
                    && !text.contains('\n')
                {
                    style.sizing.width = SizingMode::Fit;
                }
                style
            },
            text: clip_text(text),
            ..crate::element_edit::empty_element(ElementKind::Text, rect)
        }
    }
}

fn page_plans<'a>(captures: &'a [WebCapture], project: &Project) -> Result<Vec<PagePlan<'a>>> {
    ensure(
        !captures.is_empty(),
        "Render at least one page before importing it.",
    )?;
    ensure(
        captures.len() <= MAX_IMPORT_CAPTURES,
        format!("A website import renders at most {MAX_IMPORT_PAGES} pages at two widths."),
    )?;
    let mut grouped: BTreeMap<String, (&WebCapture, Option<&WebCapture>)> = BTreeMap::new();
    for capture in captures {
        let key = normalize_url(&capture.url);
        let entry = grouped.entry(key).or_insert((capture, None));
        if capture.width >= 700.0 {
            if entry.0.width < 700.0 {
                entry.0 = capture;
            }
        } else if entry.1.is_none() {
            entry.1 = Some(capture);
        }
    }
    let remaining = crate::limits::MAX_PAGES.saturating_sub(project.pages.len());
    ensure(
        remaining > 0,
        "This project already holds the maximum number of boundaries.",
    )?;
    let limit = remaining.min(MAX_IMPORT_PAGES);
    let existing: BTreeSet<String> = project
        .pages
        .iter()
        .map(|page| page.path.to_ascii_lowercase())
        .collect();
    let first = grouped
        .keys()
        .next()
        .and_then(|url| url::Url::parse(url).ok());
    let base = captures
        .first()
        .map(|capture| capture.site.trim())
        .filter(|site| !site.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            first
                .as_ref()
                .and_then(|url| url.host_str())
                .map(|host| host.trim_start_matches("www.").to_owned())
        })
        .unwrap_or_else(|| "website".into())
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_owned();
    let base = if base.is_empty() {
        "website".into()
    } else {
        base
    };
    let mut paths = existing;
    let mut plans = Vec::new();
    for (key, (desktop, phone)) in grouped {
        let parsed = url::Url::parse(&key).ok();
        let raw_path = if desktop.route.is_empty() {
            parsed.as_ref().map(|url| url.path()).unwrap_or("/")
        } else {
            desktop.route.as_str()
        };
        let slug = path_slug(raw_path, &base);
        let mut path = slug.clone();
        let mut suffix = 2;
        while paths.contains(&path.to_ascii_lowercase()) {
            path = format!("{slug}-{suffix}");
            suffix += 1;
        }
        paths.insert(path.to_ascii_lowercase());
        let title = desktop.title.trim();
        let name = if title.is_empty() {
            if raw_path == "/" || raw_path.is_empty() {
                "Imported home".into()
            } else {
                segment_name(raw_path)
            }
        } else {
            title.chars().take(120).collect()
        };
        let page_id = stable_uuid(&format!("website:page:{key}"));
        let size_id = stable_uuid(&format!("website:size:{key}:desktop"));
        let phone_size_id = stable_uuid(&format!("website:size:{key}:phone"));
        plans.push(PagePlan {
            url: key,
            desktop,
            phone,
            path,
            name,
            page_id,
            size_id,
            phone_size_id,
        });
        if plans.len() >= limit {
            break;
        }
    }
    Ok(plans)
}

fn snake(value: &str) -> String {
    let lowered = value.trim().to_ascii_lowercase();
    let mut slug = lowered
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
                character
            } else {
                '-'
            }
        })
        .collect::<String>();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    slug.trim_matches('-').to_owned()
}

fn reserved_segment(segment: &str) -> bool {
    crate::limits::RESERVED_ROUTE_NAMES.contains(&segment)
}

fn path_slug(raw_path: &str, base: &str) -> String {
    let base = snake(base);
    let base = if base.is_empty() {
        "website".to_owned()
    } else if reserved_segment(&base) {
        format!("{base}-site")
    } else {
        base
    };
    let mut segments: Vec<String> = raw_path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| {
            let without_extension = segment
                .rsplit_once('.')
                .filter(|(_, extension)| {
                    matches!(extension.to_ascii_lowercase().as_str(), "html" | "htm")
                })
                .map_or(segment, |(stem, _)| stem);
            let slug = snake(without_extension);
            if slug.is_empty() || slug == "index" {
                String::new()
            } else {
                let slug: String = slug.chars().take(60).collect();
                if reserved_segment(&slug) {
                    format!("{slug}-page")
                } else {
                    slug
                }
            }
        })
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.last().is_some_and(|segment| segment == "index") {
        segments.pop();
    }
    if segments.is_empty() {
        format!("/{base}")
    } else {
        format!("/{base}/{}", segments.join("/"))
    }
}

fn segment_name(raw_path: &str) -> String {
    raw_path
        .trim_matches('/')
        .rsplit('/')
        .next()
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .rsplit_once('.')
                .map_or(value, |(stem, _)| stem)
                .replace(['-', '_'], " ")
        })
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "Page".into())
}

#[cfg(feature = "legacy-layout-fixtures")]
pub fn import_website(
    captures: &[WebCapture],
    picture_ids: &BTreeMap<String, Uuid>,
    project: &Project,
) -> Result<ImportedWebsite> {
    let (mut imported, mut artwork) = import_website_document(captures, picture_ids, project)?;
    for page in &mut imported.pages {
        for layout in &mut page.sizes {
            layout.replace_file_code(None);
            layout.replace_legacy_elements(artwork.remove(&layout.id).unwrap_or_default().into());
        }
    }
    Ok(imported)
}

pub fn import_website_document(
    captures: &[WebCapture],
    picture_ids: &BTreeMap<String, Uuid>,
    project: &Project,
) -> Result<(ImportedWebsite, BTreeMap<Uuid, Vec<Element>>)> {
    let plans = page_plans(captures, project)?;
    let page_paths: BTreeMap<String, String> = plans
        .iter()
        .map(|plan| (normalize_url(&plan.url), plan.path.clone()))
        .collect();
    let own_hosts = own_hosts(captures, &page_paths);
    let mut right = project
        .pages
        .iter()
        .flat_map(|page| page.sizes.iter().map(|size| size.x + size.width as f64))
        .chain(
            project
                .reference
                .iter()
                .map(|item| item.rect.x + item.rect.width),
        )
        .fold(0.0_f64, f64::max);
    if right <= 0.0 {
        right = 0.0;
    }
    let top = project
        .pages
        .iter()
        .flat_map(|page| page.sizes.iter().map(|size| size.y))
        .fold(0.0_f64, f64::min);
    right += 160.0;
    let mut imported = ImportedWebsite::default();
    let mut artwork = BTreeMap::new();
    let mut element_total = project
        .pages
        .iter()
        .flat_map(|page| &page.sizes)
        .map(|layout| count_elements(&layout.elements()))
        .sum::<usize>();
    let pointer_room = crate::limits::MAX_POINTERS.saturating_sub(project.pointers.len());
    let mut pointer_total = 0usize;
    let mut reference_room =
        crate::limits::MAX_REFERENCE_ITEMS.saturating_sub(project.reference.len());
    let mut script_ranges = Vec::new();
    let colours = Colours::default();
    for plan in &plans {
        let page_x = right;
        let page_y = top;
        let desktop_height = plan.desktop.height.clamp(1.0, 100_000.0).round() as u32;
        let make_converter = |warnings| Converter {
            page: plan,
            picture_ids,
            page_paths: &page_paths,
            own_hosts: &own_hosts,
            colours: &colours,
            element_count: 0,
            warnings,
        };
        let converter = make_converter(Vec::new());
        let base_elements =
            converter.body_elements(&plan.desktop.nodes, plan.desktop.width, desktop_height);
        let mut layouts = vec![PageSize::new_document(
            plan.size_id, "Desktop".into(), DEFAULT_PICTURE_WIDTH, desktop_height,
            BoundaryKind::Page, page_x, page_y,
        )];
        let mut drafts = vec![(plan.size_id, base_elements)];
        if let Some(phone) = plan.phone {
            let phone_height = phone.height.clamp(1.0, 100_000.0).round() as u32;
            let phone_converter = make_converter(Vec::new());
            let mut elements = phone_converter.body_elements(&phone.nodes, phone.width, phone_height);
            assign_layout_ids(&mut elements, plan.phone_size_id);
            layouts.push(PageSize::new_document(
                plan.phone_size_id, "Phone".into(), 390, phone_height, BoundaryKind::Page,
                page_x + f64::from(DEFAULT_PICTURE_WIDTH) + 160.0, page_y,
            ));
            drafts.push((plan.phone_size_id, elements));
            imported.warnings.extend(converter.warnings.iter().cloned());
            imported.warnings.extend(phone_converter.warnings.iter().cloned());
        }
        let width = if plan.phone.is_some() {
            f64::from(DEFAULT_PICTURE_WIDTH) + 160.0 + 390.0
        } else {
            f64::from(DEFAULT_PICTURE_WIDTH)
        };
        right = page_x + width + 160.0;

        let page_elements = drafts.iter().map(|(_, elements)| count_elements(elements)).sum::<usize>();
        if element_total + page_elements > crate::limits::MAX_ELEMENTS {
            imported.warnings.push(
                "The remaining pages were left out to stay inside the project element limit."
                    .into(),
            );
            break;
        }
        element_total += page_elements;

        let script_start = imported.reference.len();
        let mut note_x = page_x;
        let mut note_y = page_y + f64::from(desktop_height) + 24.0;
        for (index, script) in plan
            .desktop
            .scripts
            .iter()
            .take(12.min(reference_room))
            .enumerate()
        {
            let label = script
                .src
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    script
                        .text
                        .as_deref()
                        .and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty()))
                        .map(str::to_owned)
                });
            let Some(label) = label else { continue };
            let text = format!("Script: {}", label.chars().take(220).collect::<String>());
            if reference_room == 0 {
                break;
            }
            reference_room -= 1;
            imported.reference.push(ReferenceItem {
                id: stable_uuid(&format!("website:script:{}:{index}", plan.url)),
                rect: Rect {
                    x: note_x,
                    y: note_y,
                    width: 280.0,
                    height: 96.0,
                },
                kind: ReferenceKind::Note { text },
            });
            note_x += 300.0;
            if index % 3 == 2 {
                note_x = page_x;
                note_y += 110.0;
            }
        }

        let pointers = behaviour_pointers(plan.desktop, plan);
        script_ranges.push(script_start..imported.reference.len());
        let page_background = extract_page_background(&plan.desktop.nodes, &colours)
            .unwrap_or_else(|| "#ffffff".into());
        let page = Page {
            id: plan.page_id,
            name: plan.name.clone(),
            path: plan.path.clone(),
            included: true,
            output: OutputType::Webpage,
            sizes: layouts.into(),
            background: page_background,
            appearance: None,
        };
        for pointer in pointers {
            if pointer_total >= pointer_room {
                imported.warnings.push(
                    "Some recognisable behaviours were left out at the project pointer limit."
                        .into(),
                );
                break;
            }
            pointer_total += 1;
            imported.pointers.push(pointer);
        }
        imported.pages.push(page);
        artwork.extend(drafts);
    }
    layout_sitemap(&mut imported, &artwork, &plans, &script_ranges, project);
    Ok((imported, artwork))
}

fn layout_sitemap(
    imported: &mut ImportedWebsite,
    artwork: &BTreeMap<Uuid, Vec<Element>>,
    plans: &[PagePlan<'_>],
    script_ranges: &[std::ops::Range<usize>],
    project: &Project,
) {
    fn links(elements: &[Element], paths: &BTreeMap<&str, usize>, out: &mut Vec<usize>) {
        for element in elements {
            if matches!(
                element.kind,
                ElementKind::Link | ElementKind::Button | ElementKind::Box
            ) && let Some(target) = element.url.as_deref().and_then(|url| paths.get(url))
            {
                out.push(*target);
            }
            links(&element.children, paths, out);
        }
    }

    if imported.pages.is_empty() {
        return;
    }
    let routes: Vec<String> = plans
        .iter()
        .take(imported.pages.len())
        .map(|plan| {
            if plan.desktop.route.is_empty() {
                url::Url::parse(&plan.url)
                    .map(|url| normalize_url(url.path()))
                    .unwrap_or_else(|_| "/".into())
            } else {
                normalize_url(&plan.desktop.route)
            }
        })
        .collect();
    let sections: Vec<String> = routes
        .iter()
        .map(|route| {
            let segments: Vec<_> = route
                .split('/')
                .filter(|segment| !segment.is_empty())
                .collect();
            if segments.len() > 1 {
                segments[0].to_owned()
            } else {
                String::new()
            }
        })
        .collect();
    let labelled = sections.iter().collect::<BTreeSet<_>>().len() > 1;
    let paths = imported
        .pages
        .iter()
        .enumerate()
        .map(|(index, page)| (page.path.as_str(), index))
        .collect();
    let mut edges = Vec::new();
    for page in &imported.pages {
        let mut targets = Vec::new();
        for layout in &page.sizes {
            if let Some(elements) = artwork.get(&layout.id) {
                links(elements, &paths, &mut targets);
            }
        }
        edges.push(targets);
    }
    let home = routes.iter().position(|route| route == "/").unwrap_or(0);
    let mut depths = vec![usize::MAX; imported.pages.len()];
    let mut order = vec![usize::MAX; imported.pages.len()];
    let mut queue = VecDeque::from([home]);
    depths[home] = 0;
    order[home] = 0;
    let mut next_order = 1;
    while let Some(source) = queue.pop_front() {
        for &target in &edges[source] {
            if depths[target] == usize::MAX {
                depths[target] = depths[source] + 1;
                order[target] = next_order;
                next_order += 1;
                queue.push_back(target);
            }
        }
    }
    let mut rows: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (index, depth) in depths.into_iter().enumerate() {
        rows.entry(depth).or_default().push(index);
    }
    let left = project
        .pages
        .iter()
        .flat_map(|page| &page.sizes)
        .map(|size| size.x + f64::from(size.width))
        .chain(
            project
                .reference
                .iter()
                .map(|item| item.rect.x + item.rect.width),
        )
        .fold(0.0_f64, f64::max)
        + 160.0;
    let mut top = project
        .pages
        .iter()
        .flat_map(|page| &page.sizes)
        .map(|size| size.y)
        .fold(0.0_f64, f64::min);
    const PAGES_PER_LINE: usize = 6;
    let label_room = if labelled { 120.0 } else { 0.0 };
    for (depth, mut row) in rows {
        row.sort_by_key(|&index| (&sections[index], order[index], index));
        let mut page_y = top + label_room;
        let mut x = left;
        let mut bottom = page_y;
        let mut previous_section = None;
        for (position, index) in row.into_iter().enumerate() {
            if position > 0 && position % PAGES_PER_LINE == 0 {
                x = left;
                page_y = bottom + 240.0 + label_room;
                previous_section = None;
            }
            let section = &sections[index];
            if previous_section != Some(section) {
                if previous_section.is_some() {
                    x += 240.0;
                }
                if labelled
                    && project.reference.len() + imported.reference.len()
                        < crate::limits::MAX_REFERENCE_ITEMS
                {
                    let label = if section.is_empty() {
                        "Top level".to_owned()
                    } else {
                        let name = section.replace(['-', '_'], " ");
                        let mut chars = name.chars();
                        chars.next().unwrap().to_uppercase().collect::<String>() + chars.as_str()
                    };
                    imported.reference.push(ReferenceItem {
                        id: stable_uuid(&format!(
                            "website:section:{}:{depth}:{}:{section}",
                            plans[home].url,
                            position / PAGES_PER_LINE
                        )),
                        rect: Rect {
                            x,
                            y: page_y - label_room,
                            width: 280.0,
                            height: 80.0,
                        },
                        kind: ReferenceKind::Note { text: label },
                    });
                }
                previous_section = Some(section);
            }
            let page = &mut imported.pages[index];
            let dx = x - page.sizes[0].x;
            let dy = page_y - page.sizes[0].y;
            let mut right = x;
            let mut page_bottom = page_y;
            for size in &mut page.sizes {
                size.x += dx;
                size.y += dy;
                right = right.max(size.x + f64::from(size.width));
                page_bottom = page_bottom.max(size.y + f64::from(size.height));
            }
            let notes = &mut imported.reference[script_ranges[index].clone()];
            if let Some(first) = notes.first() {
                let note_dy = page_bottom + 24.0 - first.rect.y;
                for note in notes {
                    note.rect.x += dx;
                    note.rect.y += note_dy;
                    bottom = bottom.max(note.rect.y + note.rect.height);
                }
            }
            bottom = bottom.max(page_bottom);
            x = right + 160.0;
        }
        top = bottom + 240.0;
    }
}

fn count_elements(elements: &[Element]) -> usize {
    elements
        .iter()
        .map(|element| 1 + count_elements(&element.children))
        .sum()
}

fn assign_layout_ids(elements: &mut [Element], layout: Uuid) {
    for element in elements {
        element.id = stable_uuid(&format!("website:layout:{layout}:{}", element.id));
        assign_layout_ids(&mut element.children, layout);
    }
}

fn behaviour_pointers(capture: &WebCapture, plan: &PagePlan<'_>) -> Vec<Pointer> {
    let mut pointers = Vec::new();
    let mut path = Vec::new();
    walk_behaviours(&capture.nodes, &mut path, plan, &mut pointers);
    pointers
}

fn walk_behaviours(
    nodes: &[WebNode],
    path: &mut Vec<usize>,
    plan: &PagePlan<'_>,
    pointers: &mut Vec<Pointer>,
) {
    for (index, node) in nodes.iter().enumerate() {
        path.push(index);
        let tag = node.tag.trim().to_ascii_lowercase();
        let class = node.attributes.class_name.to_ascii_lowercase();
        let id = node.attributes.id.to_ascii_lowercase();
        let role = node.attributes.role.to_ascii_lowercase();
        let controls = node.attributes.aria_controls.clone().unwrap_or_default();
        let expanded = node.attributes.aria_expanded.is_some();
        let toggle = node
            .attributes
            .data_toggle
            .clone()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let menuish = class.contains("menu")
            || class.contains("nav")
            || class.contains("hamburger")
            || id.contains("menu")
            || id.contains("nav")
            || toggle.contains("collapse")
            || toggle.contains("menu");
        let tabish = role == "tab" || (class.contains("tab") && (expanded || !controls.is_empty()));
        let accordion = class.contains("accordion") || toggle.contains("collapse");
        let visible =
            node.rect.width >= 1.0 && node.rect.height >= 1.0 && node.styles.opacity > 0.001;
        if visible
            && (tag == "button" || tag == "a" || role == "button")
            && (menuish || tabish || accordion)
        {
            let comment = if tabish {
                "Switches to the tab panel this control names."
            } else if accordion {
                "Expands and collapses this section."
            } else {
                "Toggles the navigation menu."
            };
            let element_id = stable_uuid(&format!(
                "website:{}:{}:{}",
                normalize_url(&plan.url),
                tag,
                path.iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(".")
            ));
            pointers.push(Pointer {
                id: stable_uuid(&format!(
                    "website:pointer:{}:{}",
                    plan.url,
                    path.iter()
                        .map(usize::to_string)
                        .collect::<Vec<_>>()
                        .join(".")
                )),
                from: PointerSource::Element {
                    page_id: plan.page_id,
                    element_id,
                    size_id: Some(plan.size_id),
                },
                to: PointerTarget::Boundary {
                    page_id: plan.page_id,
                    size_id: Some(plan.size_id),
                },
                comment: comment.into(),
                kind: crate::model::PointerKind::Reference,
                wiring: None,
                play: None,
                play_comment: String::new(),
            });
        }
        walk_behaviours(&node.children, path, plan, pointers);
        path.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::{internal_href, normalize_url};
    use std::collections::{BTreeMap, BTreeSet};

    fn own() -> BTreeSet<String> {
        ["www.oldsite.example".to_string()].into()
    }

    fn page_paths() -> BTreeMap<String, String> {
        [
            ("http://127.0.0.1:9/token/", "/site"),
            ("http://127.0.0.1:9/token/pages/p002", "/site/pages/p002"),
            ("http://127.0.0.1:9/token/main.htm", "/site/main"),
        ]
        .into_iter()
        .map(|(url, path)| (normalize_url(url), path.to_owned()))
        .collect()
    }

    #[test]
    fn absolute_links_on_the_original_domain_find_the_imported_page() {
        let pages = page_paths();
        let page = "http://127.0.0.1:9/token/pages/p001";
        assert_eq!(
            internal_href(
                "http://www.oldsite.example/pages/P002.HTM",
                page,
                &pages,
                &own()
            )
            .as_deref(),
            Some("/site/pages/p002")
        );
        assert_eq!(
            internal_href(
                "https://www.oldsite.example/pages/p002.html",
                page,
                &pages,
                &own()
            )
            .as_deref(),
            Some("/site/pages/p002")
        );
        assert_eq!(
            internal_href(
                "http://www.oldsite.example/pages/p999.htm",
                page,
                &pages,
                &own()
            ),
            None
        );
        assert_eq!(
            internal_href("https://social.example/", page, &pages, &own()),
            None
        );
        assert_eq!(
            internal_href("https://social.example/pages/p002", page, &pages, &own()),
            None
        );
    }

    #[test]
    fn page_files_match_with_a_different_letter_case() {
        let pages = page_paths();
        let page = "http://127.0.0.1:9/token/pages/p002";
        assert_eq!(
            internal_href("../MAIN.HTM", page, &pages, &own()).as_deref(),
            Some("/site/main")
        );
        assert_eq!(
            internal_href("http://127.0.0.1:9/token/MAIN.htm", page, &pages, &own()).as_deref(),
            Some("/site/main")
        );
        assert_eq!(
            internal_href(
                "http://www.oldsite.example/MAIN.htm",
                "http://127.0.0.1:9/token/main.htm",
                &pages,
                &own()
            ),
            None
        );
    }

    #[test]
    fn public_url_imports_keep_their_links_external() {
        let pages: BTreeMap<String, String> = [
            ("https://oldsite.example/pages/p001", "/site/pages/p001"),
            ("https://oldsite.example/pages/p002", "/site/pages/p002"),
        ]
        .into_iter()
        .map(|(url, path)| (normalize_url(url), path.to_owned()))
        .collect();
        let page = "https://oldsite.example/pages/p001";
        assert_eq!(
            internal_href(
                "https://www.oldsite.example/pages/P002.HTM",
                page,
                &pages,
                &own()
            ),
            None
        );
        assert_eq!(
            internal_href(
                "https://www.oldsite.example/pages/p002.html",
                page,
                &pages,
                &own()
            ),
            None
        );
    }
}
