pub(crate) const BUNDLED_FONT_ID: &str = "archivo";
use crate::element_style::border_width;
use crate::element_style::{control_padding, padding as effective_padding, text_of, wraps};
use crate::geometry::{Path, Point};
use crate::{
    elements::Element, elements::ElementKind, elements::ElementLayout, elements::ElementTextStyle,
    elements::TextAlign, model::Project, model::Rect,
};
use fontdb::{Database, Family, Query, Stretch, Style, Weight};
use std::collections::{BTreeMap, HashMap};
use ttf_parser::{Face, GlyphId, OutlineBuilder};
const ARCHIVO: &[u8] = include_bytes!("../assets/Archivo-variable.ttf");
#[derive(Default)]
pub(crate) struct AutoSizeCache {
    entries: HashMap<uuid::Uuid, Vec<(u64, u64, u64, f64, f64)>>,
    #[cfg(test)]
    pub(crate) hits: usize,
    #[cfg(test)]
    pub(crate) misses: usize,
}

impl AutoSizeCache {
    fn f64_key(value: f64) -> u64 {
        if value == 0.0 {
            0.0_f64.to_bits()
        } else {
            value.to_bits()
        }
    }

    fn get(&mut self, id: uuid::Uuid, at: Rect, available_width: f64) -> Option<(f64, f64)> {
        let w = Self::f64_key(at.width);
        let h = Self::f64_key(at.height);
        let avail = Self::f64_key(available_width);
        let found = self.entries.get(&id).and_then(|list| {
            list.iter()
                .find(|(kw, kh, ka, _, _)| *kw == w && *kh == h && *ka == avail)
                .map(|(_, _, _, rw, rh)| (*rw, *rh))
        });
        #[cfg(test)]
        if found.is_some() {
            self.hits += 1;
        } else {
            self.misses += 1;
        }
        found
    }

    fn insert(&mut self, id: uuid::Uuid, at: Rect, available_width: f64, width: f64, height: f64) {
        let w = Self::f64_key(at.width);
        let h = Self::f64_key(at.height);
        let avail = Self::f64_key(available_width);
        let list = self.entries.entry(id).or_default();
        if let Some(entry) = list
            .iter_mut()
            .find(|(kw, kh, ka, _, _)| *kw == w && *kh == h && *ka == avail)
        {
            entry.3 = width;
            entry.4 = height;
        } else {
            list.push((w, h, avail, width, height));
        }
    }

    pub(crate) fn invalidate(&mut self, id: uuid::Uuid) {
        self.entries.remove(&id);
    }
}

#[cfg(test)]
pub(crate) fn sized_in(fonts: &mut FontSet, element: &Element, parent: Rect) -> Rect {
    let mut cache = AutoSizeCache::default();
    sized_in_cached(fonts, &mut cache, element, parent)
}

pub(crate) fn sized_in_cached(
    fonts: &mut FontSet,
    cache: &mut AutoSizeCache,
    element: &Element,
    parent: Rect,
) -> Rect {
    let mut rect = element.rect;
    if element.style.sizing.width == crate::elements::SizingMode::Fill {
        rect.width = (parent.width - rect.x).max(0.0);
    }
    if element.style.sizing.height == crate::elements::SizingMode::Fill {
        rect.height = (parent.height - rect.y).max(0.0);
    }
    resolve_auto_size_cached(fonts, cache, element, rect, (parent.width - rect.x).max(0.0))
}

pub(crate) fn offset(content: Rect, rect: Rect) -> Rect {
    Rect {
        x: content.x + rect.x,
        y: content.y + rect.y,
        width: rect.width,
        height: rect.height,
    }
}

pub(crate) fn child_content_rect(element: &Element, at: Rect) -> Rect {
    let content = inset(at, border_width(element));
    match element.layout {
        ElementLayout::Free => content,
        ElementLayout::Stack { .. } => inset_sides(content, effective_padding(element)),
        ElementLayout::Grid {
            columns,
            gap,
            padding: _,
        } => {
            let mut inner = inset_sides(content, effective_padding(element));
            inner.width = crate::element_style::grid_column_width(inner.width, columns, gap);
            inner
        }
    }
}

pub(crate) fn inset_sides(rect: Rect, padding: crate::elements::ElementPadding) -> Rect {
    let left = padding.left.max(0.0);
    let right = padding.right.max(0.0);
    let top = padding.top.max(0.0);
    let bottom = padding.bottom.max(0.0);
    Rect {
        x: rect.x + left,
        y: rect.y + top,
        width: (rect.width - left - right).max(0.0),
        height: (rect.height - top - bottom).max(0.0),
    }
}

pub(crate) fn inset(rect: Rect, amount: f64) -> Rect {
    inset_sides(
        rect,
        crate::elements::ElementPadding {
            top: amount,
            right: amount,
            bottom: amount,
            left: amount,
        },
    )
}

pub(crate) fn inflate(rect: Rect, amount: f64) -> Rect {
    let amount = amount.max(0.0);
    Rect {
        x: rect.x - amount,
        y: rect.y - amount,
        width: rect.width + amount * 2.0,
        height: rect.height + amount * 2.0,
    }
}

pub(crate) fn line_height(style: &ElementTextStyle) -> f64 {
    (style.size * style.line_height).max(style.size)
}

fn natural_extent(element: &Element, content: f64, before: f64, after: f64) -> f64 {
    content.ceil() + 1.0 + before + after + border_width(element) * 2.0
}
fn natural_text_width(fonts: &mut FontSet, element: &Element) -> f64 {
    let padding = control_padding(&element.kind);
    let width = text_of(element)
        .unwrap_or_default()
        .split('\n')
        .map(|line| line_width(fonts, line, &element.style.text_style))
        .fold(0.0, f64::max);
    natural_extent(element, width, padding.left, padding.right)
}
fn text_height(fonts: &mut FontSet, element: &Element, width: f64) -> f64 {
    let padding = control_padding(&element.kind);
    let content = text_box(
        element,
        inset(
            Rect {
                x: 0.0,
                y: 0.0,
                width,
                height: 1.0,
            },
            border_width(element),
        ),
    )
    .0;
    let lines = wrap_text(
        fonts,
        text_of(element).unwrap_or_default(),
        &element.style.text_style,
        content.width,
        wraps(&element.kind),
    );
    let content = lines.len().max(1) as f64 * line_height(&element.style.text_style);
    natural_extent(element, content, padding.top, padding.bottom)
}

pub(crate) fn hugs_picture(element: &Element) -> bool {
    use crate::elements::SizingMode::Fit;
    element.kind == ElementKind::Image
        && (element.style.sizing.width == Fit || element.style.sizing.height == Fit)
}

pub(crate) fn fit_picture(element: &mut Element, (width, height): (u32, u32)) {
    use crate::elements::SizingMode::{Fit, Fixed};

    let sizing = &element.style.sizing;
    let natural = (f64::from(width), f64::from(height));
    let ratio = natural.0 / natural.1;
    let (fixed_width, fixed_height) = sizing.constrain(element.rect.width, element.rect.height);
    let wanted_width = if sizing.height == Fixed && fixed_height > 0.0 {
        fixed_height * ratio
    } else {
        natural.0
    };
    let wanted_height = if sizing.width == Fixed && fixed_width > 0.0 {
        fixed_width / ratio
    } else {
        natural.1
    };
    let (width, height) = sizing.constrain(wanted_width, wanted_height);
    if sizing.width == Fit {
        element.rect.width = if width.is_finite() { width } else { natural.0 };
    }
    if sizing.height == Fit {
        element.rect.height = if height.is_finite() { height } else { natural.1 };
    }
}

pub(crate) fn refit_text_element_rect(element: &mut Element, available_width: f64) {
    if element.kind != ElementKind::Text {
        return;
    }
    let sizing = &element.style.sizing;
    let fit_width = sizing.width != crate::elements::SizingMode::Fill && !sizing.fixed_text_width;
    let fit_height = sizing.height != crate::elements::SizingMode::Fill && !sizing.fixed_text_height;
    if !fit_width && !fit_height {
        return;
    }
    let mut fonts = FontSet::new();
    let mut width = element.rect.width;
    if fit_width || width <= 0.0 {
        width = natural_text_width(&mut fonts, element);
        width = sizing.constrain(width, element.rect.height).0;
        if available_width > 0.0 {
            width = width.min(available_width);
        }
    }
    let mut height = element.rect.height;
    if fit_height || height <= 0.0 {
        height = text_height(&mut fonts, element, width);
        height = sizing.constrain(width, height).1;
    }
    if fit_width && width.is_finite() && width > 0.0 {
        element.rect.width = width;
    }
    if fit_height && height.is_finite() && height > 0.0 {
        element.rect.height = height;
    }
}

#[cfg(test)]
pub(crate) fn resolve_auto_size(
    fonts: &mut FontSet,
    element: &Element,
    at: Rect,
    available_width: f64,
) -> Rect {
    let mut cache = AutoSizeCache::default();
    resolve_auto_size_cached(fonts, &mut cache, element, at, available_width)
}

pub(crate) fn resolve_auto_size_cached(
    fonts: &mut FontSet,
    cache: &mut AutoSizeCache,
    element: &Element,
    mut at: Rect,
    available_width: f64,
) -> Rect {
    if let Some((width, height)) = cache.get(element.id, at, available_width) {
        return Rect {
            x: at.x,
            y: at.y,
            width,
            height,
        };
    }
    let input = at;
    let sizing = &element.style.sizing;
    let fit_width = sizing.width == crate::elements::SizingMode::Fit;
    let fit_height = sizing.height == crate::elements::SizingMode::Fit;
    if text_of(element).is_some() {
        if at.width <= 0.0 || fit_width {
            at.width = natural_text_width(fonts, element);
        }
        at.width = sizing.constrain(at.width, at.height).0;
        if fit_width {
            at.width = at.width.min(available_width.max(0.0));
        }
        if at.height <= 0.0 || fit_height {
            at.height = text_height(fonts, element, at.width);
        }
    } else if element.kind != ElementKind::Image && (fit_width || fit_height) {
        let offered = if fit_width {
            Rect {
                width: sizing
                    .max_width
                    .map_or(available_width, |max| max.min(available_width)),
                ..at
            }
        } else {
            at
        };
        let inner = child_content_rect(element, offered);
        let children: Vec<_> = element
            .children
            .iter()
            .filter(|c| c.visible)
            .map(|c| {
                let offset = if element.layout.is_free() {
                    c.rect.x
                } else {
                    0.0
                };
                resolve_auto_size_cached(fonts, cache, c, c.rect, (inner.width - offset).max(0.0))
            })
            .collect();
        let (width, height) = match &element.layout {
            ElementLayout::Free => (
                children.iter().map(|r| r.x + r.width).fold(0.0, f64::max),
                children.iter().map(|r| r.y + r.height).fold(0.0, f64::max),
            ),
            ElementLayout::Stack { direction, gap, .. } => {
                let padding = effective_padding(element);
                let sides = padding.left + padding.right;
                let ends = padding.top + padding.bottom;
                let gaps = gap * children.len().saturating_sub(1) as f64;
                if *direction == crate::elements::StackDirection::Row {
                    (
                        children.iter().map(|r| r.width).sum::<f64>() + gaps + sides,
                        children.iter().map(|r| r.height).fold(0.0, f64::max) + ends,
                    )
                } else {
                    (
                        children.iter().map(|r| r.width).fold(0.0, f64::max) + sides,
                        children.iter().map(|r| r.height).sum::<f64>() + gaps + ends,
                    )
                }
            }
            ElementLayout::Grid {
                columns,
                gap,
                padding: _,
            } => {
                let padding = effective_padding(element);
                let columns = *columns as usize;
                (
                    children.iter().map(|r| r.width).fold(0.0, f64::max) * columns as f64
                        + gap * columns.saturating_sub(1) as f64
                        + padding.left
                        + padding.right,
                    children
                        .chunks(columns)
                        .map(|row| row.iter().map(|r| r.height).fold(0.0, f64::max))
                        .sum::<f64>()
                        + gap * children.len().div_ceil(columns).saturating_sub(1) as f64
                        + padding.top
                        + padding.bottom,
                )
            }
        };
        let border = element
            .style
            .stroke
            .color
            .as_ref()
            .map_or(0.0, |_| element.style.stroke.width * 2.0);
        if fit_width {
            at.width = width + border;
        }
        if fit_height {
            at.height = height + border;
        }
    }
    (at.width, at.height) = sizing.constrain(at.width, at.height);
    if fit_width && text_of(element).is_some() {
        at.width = at.width.min(available_width.max(0.0));
    }
    cache.insert(element.id, input, available_width, at.width, at.height);
    at
}

/// Re-measure only changed layout roots and linked definitions.
pub(crate) fn sync_layout_fit_rects(before: &Project, project: &mut Project) -> bool {
    use crate::elements::SizingMode::Fit;

    fn has_fit(elements: &[Element]) -> bool {
        elements.iter().any(|element| {
            element.style.sizing.width == Fit
                || element.style.sizing.height == Fit
                || has_fit(&element.children)
        })
    }

    fn changed_link(before: &Project, after: &Project, roots: &[Element]) -> bool {
        roots.iter().any(|element| {
            element
                .link
                .is_some_and(|id| before.linked.get(&id) != after.linked.get(&id))
                || changed_link(before, after, &element.children)
        })
    }

    fn measure_tree(
        project: &Project,
        fonts: &mut FontSet,
        pictures: &mut HashMap<uuid::Uuid, Option<(u32, u32)>>,
        auto_size: &mut AutoSizeCache,
        elements: &mut [Element],
        parent: Rect,
        flow: bool,
    ) -> bool {
        let mut any_changed = false;
        for element in elements {
            let before_rect = element.rect;
            if hugs_picture(element)
                && let Some(id) = element.image
                && let Some(size) = *pictures.entry(id).or_insert_with(|| {
                    project.picture_data(id).and_then(|pic| {
                        Project::picture_dimensions_from_bytes(pic.mime(), pic.bytes()).ok()
                    })
                })
            {
                fit_picture(element, size);
                if element.rect != before_rect {
                    auto_size.invalidate(element.id);
                }
            }
            let available = (parent.width - if flow { 0.0 } else { element.rect.x }).max(0.0);
            let mut rect = if flow {
                resolve_auto_size_cached(fonts, auto_size, element, element.rect, available)
            } else {
                sized_in_cached(fonts, auto_size, element, parent)
            };
            let inner = child_content_rect(element, rect);
            let children_changed = measure_tree(
                project,
                fonts,
                pictures,
                auto_size,
                &mut element.children,
                inner,
                !element.layout.is_free(),
            );
            if children_changed {
                auto_size.invalidate(element.id);
            }
            rect = resolve_auto_size_cached(fonts, auto_size, element, rect, available);
            if element.style.sizing.width == Fit {
                element.rect.width = rect.width;
            }
            if element.style.sizing.height == Fit {
                element.rect.height = rect.height;
            }
            if element.rect != before_rect {
                auto_size.invalidate(element.id);
                any_changed = true;
            }
            any_changed |= children_changed;
        }
        any_changed
    }

    fn write_tree(stored: &mut [Element], measured: &[Element]) -> bool {
        let mut changed = false;
        for (element, measured) in stored.iter_mut().zip(measured) {
            let mut rect = element.rect;
            if measured.style.sizing.width == Fit {
                rect.width = measured.rect.width;
            }
            if measured.style.sizing.height == Fit {
                rect.height = measured.rect.height;
            }
            if rect != element.rect {
                element.rect = rect;
                changed = true;
            }
            if element.link.is_none() {
                changed |= write_tree(&mut element.children, &measured.children);
            }
        }
        changed
    }

    with_render_fonts(|fonts| {
        let mut changed = false;
        let styles_changed = before.styles != project.styles;
        let mut pictures = HashMap::new();
        let definitions: Vec<_> = project
            .linked
            .iter()
            .filter(|(id, definition)| {
                styles_changed || before.linked.get(*id) != Some(*definition)
            })
            .filter_map(|(id, definition)| {
                let mut elements = crate::elements::resolve_elements(
                    project,
                    std::slice::from_ref(&definition.master),
                );
                if !has_fit(&elements) {
                    return None;
                }
                crate::elements::resolve_shared_styles(project, &mut elements);
                let mut auto_size = AutoSizeCache::default();
                measure_tree(
                    project,
                    fonts,
                    &mut pictures,
                    &mut auto_size,
                    &mut elements,
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: f64::INFINITY,
                        height: f64::INFINITY,
                    },
                    false,
                );
                Some((*id, elements))
            })
            .collect();
        for (id, elements) in definitions {
            if let Some(definition) = project.linked.get_mut(&id) {
                changed |= write_tree(std::slice::from_mut(&mut definition.master), &elements);
            }
        }

        for page_index in 0..project.pages.len() {
            for layout_index in 0..project.pages[page_index].sizes.len() {
                let page = &project.pages[page_index];
                let layout = &page.sizes[layout_index];
                // Chromium measures document artwork from its live DOM. The
                // native text-fit bridge only belongs to a legacy layout.
                if layout.elements().is_empty() {
                    continue;
                }
                let unchanged = !styles_changed
                    && before
                        .page(page.id)
                        .ok()
                        .and_then(|page| page.size(layout.id))
                        .is_some_and(|old| {
                            old.width == layout.width
                                && old.height == layout.height
                                && old.elements().ptr_eq(&layout.elements())
                                && !changed_link(before, project, &layout.elements())
                        });
                if unchanged
                    || (!has_fit(&layout.elements()) && !layout.elements().iter().any(has_link_in_tree))
                {
                    continue;
                }
                let mut resolved =
                    crate::elements::resolve_layout_elements(project, page, layout.id);
                if !has_fit(&resolved) {
                    continue;
                }
                let mut auto_size = AutoSizeCache::default();
                measure_tree(
                    project,
                    fonts,
                    &mut pictures,
                    &mut auto_size,
                    &mut resolved,
                    Rect {
                        x: 0.,
                        y: 0.,
                        width: f64::from(layout.width),
                        height: f64::from(layout.height),
                    },
                    false,
                );
                if let Some(roots)=project.pages[page_index].sizes[layout_index].legacy_model_mut() {
                    changed |= write_tree(roots,&resolved);
                }
            }
        }
        changed
    })
}

fn has_link_in_tree(element: &Element) -> bool {
    element.link.is_some() || element.children.iter().any(has_link_in_tree)
}

pub(crate) fn text_box(element: &Element, content: Rect) -> (Rect, TextAlign) {
    let style = &element.style.text_style;
    let padding = control_padding(&element.kind);
    let align = style.align;
    let height = line_height(style);
    let top = match element.kind {
        ElementKind::Text | ElementKind::Code { .. } => content.y,
        ElementKind::Textarea => content.y + padding.top,
        _ => content.y + ((content.height - height) / 2.0).max(0.0),
    };
    (
        Rect {
            x: content.x + padding.left,
            y: top,
            width: (content.width - padding.left - padding.right).max(1.0),
            height: content.height,
        },
        align,
    )
}

pub(crate) fn line_width(fonts: &mut FontSet, line: &str, style: &ElementTextStyle) -> f64 {
    let run = Run::of(style);
    line.chars()
        .map(|character| fonts.advance(run, character) + style.letter_spacing)
        .sum()
}

pub(crate) fn wrap_text(
    fonts: &mut FontSet,
    text: &str,
    style: &ElementTextStyle,
    width: f64,
    wrap: bool,
) -> Vec<String> {
    let run = Run::of(style);
    let nonnegative = run.size.is_finite()
        && run.size >= 0.0
        && style.letter_spacing.is_finite()
        && style.letter_spacing >= 0.0;
    let mut lines = Vec::new();
    let mut space = None;
    for paragraph in text.split('\n') {
        if !wrap || width <= 1.0 {
            lines.push(paragraph.to_owned());
            continue;
        }
        let mut line = String::new();
        let mut line_len = 0.0;
        for word in paragraph.split(' ') {
            let mut word = word;
            let mut word_len = line_width(fonts, word, style);
            let space = *space.get_or_insert_with(|| fonts.advance(run, ' '));
            if line_len > 0.0 && line_len + space + word_len > width {
                lines.push(std::mem::take(&mut line));
                line_len = 0.0;
            }
            while word_len > width
                && word
                    .chars()
                    .next()
                    .is_some_and(|first| first.len_utf8() < word.len())
            {
                let mut fitting_len = 0.0;
                let mut split = word.len();
                for (index, character) in word.char_indices() {
                    let advance = fonts.advance(run, character);
                    if index != 0 && fitting_len + advance > width {
                        split = index;
                        break;
                    }
                    fitting_len += advance;
                }
                if split == word.len() {
                    word_len = fitting_len;
                    break;
                }
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                    line_len = 0.0;
                }
                lines.push(word[..split].to_owned());
                word = &word[split..];
                word_len = if nonnegative
                    && word
                        .chars()
                        .next()
                        .is_some_and(|first| first.len_utf8() < word.len())
                {
                    word.chars()
                        .try_fold(-0.0, |length, character| {
                            let length =
                                length + (fonts.advance(run, character) + style.letter_spacing);
                            (length <= width).then_some(length)
                        })
                        .unwrap_or(f64::INFINITY)
                } else {
                    line_width(fonts, word, style)
                };
            }
            if line.is_empty() {
                line = word.to_owned();
                line_len = word_len;
            } else {
                line.push(' ');
                line.push_str(word);
                line_len += space + word_len;
            }
        }
        lines.push(line);
    }
    lines
}

#[derive(Clone)]
pub struct ResolvedFont {
    pub id: String,
    pub bytes: std::sync::Arc<Vec<u8>>,
    pub index: u32,
    pub bundled: bool,
    pub fell_back: bool,
    pub italic: bool,
}

fn system_database() -> &'static std::sync::Mutex<(Database, BTreeMap<fontdb::ID, ResolvedFont>)> {
    use std::sync::{Mutex, OnceLock};
    static DATABASE: OnceLock<Mutex<(Database, BTreeMap<fontdb::ID, ResolvedFont>)>> =
        OnceLock::new();
    DATABASE.get_or_init(|| Mutex::new((system_fonts(), BTreeMap::new())))
}

fn make_resolved_font(bytes: &[u8], index: u32) -> ResolvedFont {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(bytes);
    hash.update(index.to_be_bytes());
    ResolvedFont {
        id: format!("{:x}", hash.finalize()),
        bytes: std::sync::Arc::new(bytes.to_vec()),
        index,
        bundled: false,
        fell_back: false,
        italic: Face::parse(bytes, index).is_ok_and(|face| face.is_italic()),
    }
}

const MAX_CACHED_FACES: usize = 32;
const MAX_WEIGHTED_FACES: usize = 64;
const MAX_CACHED_FAMILIES: usize = 128;
const MAX_CACHED_FALLBACKS: usize = 512;
const MAX_CACHED_METRICS: usize = 4096;
const MAX_INTERNED_FACES: usize = 8;
const MAX_INTERNED_BYTES: usize = 4 * 1024 * 1024;
const MAX_RESOLVED_FONT_REQUESTS: usize = 256;
const MAX_SYSTEM_RESOLVED_FACES: usize = 64;

fn intern_face_data(id: &str, bytes: &std::sync::Arc<Vec<u8>>, index: u32) -> FaceData {
    if id == BUNDLED_FONT_ID {
        return FaceData {
            bytes: FaceBytes::Static(ARCHIVO),
            index: 0,
        };
    }
    use std::sync::{Mutex, OnceLock};
    static FACE_BYTES: OnceLock<Mutex<(HashMap<String, (&'static [u8], u32)>, usize)>> =
        OnceLock::new();
    let mut state = FACE_BYTES
        .get_or_init(|| Mutex::new((HashMap::new(), 0)))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&(static_bytes, stored_index)) = state.0.get(id) {
        return FaceData {
            bytes: FaceBytes::Static(static_bytes),
            index: stored_index,
        };
    }
    if state.0.len() < MAX_INTERNED_FACES
        && state.1.saturating_add(bytes.len()) <= MAX_INTERNED_BYTES
    {
        let leaked: &'static [u8] = Box::leak(bytes.as_slice().to_vec().into_boxed_slice());
        state.1 += leaked.len();
        state.0.insert(id.to_owned(), (leaked, index));
        return FaceData {
            bytes: FaceBytes::Static(leaked),
            index,
        };
    }
    FaceData {
        bytes: FaceBytes::Shared(std::sync::Arc::clone(bytes)),
        index,
    }
}

pub fn font_families() -> Vec<String> {
    use std::sync::{Mutex, OnceLock};
    static FAMILIES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    let families = FAMILIES.get_or_init(|| {
        let database = system_database()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut names: Vec<String> = database
            .0
            .faces()
            .flat_map(|face| face.families.iter().map(|(name, _)| name.clone()))
            .filter(|name| {
                let name = name.trim();
                !name.is_empty() && !name.eq_ignore_ascii_case("Archivo")
            })
            .collect();
        drop(database);
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup_by(|first, second| first.eq_ignore_ascii_case(second));
        let mut result = vec!["Archivo".to_string()];
        result.extend(names);
        Mutex::new(result)
    });
    families
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

fn resolved_font_requests() -> &'static std::sync::Mutex<BTreeMap<(String, u16, bool), ResolvedFont>> {
    use std::sync::{Mutex, OnceLock};
    type Requests = BTreeMap<(String, u16, bool), ResolvedFont>;
    static REQUESTS: OnceLock<Mutex<Requests>> = OnceLock::new();
    REQUESTS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

pub fn resolve_font(family: &str, weight: u16, italic: bool) -> ResolvedFont {
    let mut requests = resolved_font_requests()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = (family.to_owned(), weight, italic);
    if let Some(found) = requests.get(&key) {
        return found.clone();
    }
    if requests.len() >= MAX_RESOLVED_FONT_REQUESTS {
        requests.clear();
    }
    let resolved = resolve_font_uncached(family, weight, italic);
    requests.insert(key, resolved.clone());
    resolved
}

fn resolve_font_uncached(family: &str, weight: u16, italic: bool) -> ResolvedFont {
    let mut database = system_database()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let inferred = crate::element_style::generic_fallback(family);
    let candidates = family
        .split(',')
        .chain((inferred != "sans-serif").then_some(inferred));
    for requested in candidates {
        let name = requested.trim().trim_matches(['"', '\'']).trim();
        if name.eq_ignore_ascii_case("Archivo") {
            return bundled_font(false);
        }
        if name.is_empty() {
            continue;
        }
        let query = Query {
            families: &[generic_family(name)],
            weight: Weight(weight),
            stretch: Stretch::Normal,
            style: if italic { Style::Italic } else { Style::Normal },
        };
        let Some(id) = database.0.query(&query) else {
            continue;
        };
        if let Some(face) = database.1.get(&id) {
            return face.clone();
        }
        if let Some(face) = database.0.with_face_data(id, make_resolved_font) {
            if database.1.len() >= MAX_SYSTEM_RESOLVED_FACES {
                database.1.clear();
            }
            database.1.insert(id, face.clone());
            return face;
        }
    }
    bundled_font(true)
}

pub(crate) fn system_fonts() -> Database {
    let mut database = Database::new();
    database.load_system_fonts();
    let installed = |name: &str| {
        database.faces().any(|face| {
            face.families
                .iter()
                .any(|(family, _)| family.eq_ignore_ascii_case(name))
        })
    };
    let pick = |candidates: &[&str]| {
        candidates
            .iter()
            .find(|name| installed(name))
            .map_or("Desegnos no generic font", |name| *name)
            .to_owned()
    };
    let sans = pick(&[
        "Arial",
        "Helvetica",
        "Liberation Sans",
        "Arimo",
        "DejaVu Sans",
        "Noto Sans",
        "Nimbus Sans",
        "Cantarell",
        "Roboto",
        "Ubuntu",
    ]);
    let serif = pick(&[
        "Times New Roman",
        "Times",
        "Liberation Serif",
        "Tinos",
        "DejaVu Serif",
        "Noto Serif",
        "Nimbus Roman",
        "Georgia",
    ]);
    let mono = pick(&[
        "Courier New",
        "Menlo",
        "Consolas",
        "Liberation Mono",
        "Cousine",
        "DejaVu Sans Mono",
        "Noto Sans Mono",
        "Nimbus Mono PS",
        "Ubuntu Mono",
    ]);
    database.set_sans_serif_family(sans.clone());
    database.set_serif_family(serif);
    database.set_monospace_family(mono);
    database.set_cursive_family(sans.clone());
    database.set_fantasy_family(sans);
    database
}

fn bundled_font(fell_back: bool) -> ResolvedFont {
    ResolvedFont {
        id: BUNDLED_FONT_ID.into(),
        bytes: std::sync::Arc::new(ARCHIVO.to_vec()),
        index: 0,
        bundled: true,
        fell_back,
        italic: false,
    }
}

pub fn standalone_face(bytes: &[u8], index: u32) -> Option<Vec<u8>> {
    if bytes.get(..4)? != b"ttcf" {
        return Some(bytes.to_vec());
    }
    let read_u32 = |at| {
        Some(u32::from_be_bytes(
            bytes
                .get(at..at + 4)?
                .try_into()
                .expect("four-byte font table entry"),
        ))
    };
    let offset = read_u32(12 + index as usize * 4)? as usize;
    let count = u16::from_be_bytes(
        bytes
            .get(offset + 4..offset + 6)?
            .try_into()
            .expect("two-byte font table count"),
    ) as usize;
    let header_len = 12 + count * 16;
    let mut result = bytes.get(offset..offset + header_len)?.to_vec();
    for table in 0..count {
        let at = 12 + table * 16 + 8;
        let original = read_u32(offset + at)?;
        result[at..at + 4].copy_from_slice(&original.checked_add(header_len as u32)?.to_be_bytes());
    }
    result.extend_from_slice(bytes);
    Some(result)
}

#[derive(Clone)]
enum FaceBytes {
    Static(&'static [u8]),
    Shared(std::sync::Arc<Vec<u8>>),
}

impl FaceBytes {
    fn as_slice(&self) -> &[u8] {
        match self {
            Self::Static(bytes) => bytes,
            Self::Shared(bytes) => bytes,
        }
    }
}

#[derive(Clone)]
struct FaceData {
    bytes: FaceBytes,
    index: u32,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Run<'a> {
    family: &'a str,
    weight: u16,
    italic: bool,
    size: f64,
}

impl<'a> Run<'a> {
    pub(crate) fn of(style: &'a ElementTextStyle) -> Self {
        Self {
            family: &style.font_family,
            weight: style.weight,
            italic: style.italic,
            size: style.size,
        }
    }
}

pub(crate) fn generic_family(name: &str) -> Family<'_> {
    match crate::element_style::generic_keyword(name) {
        Some("sans-serif") => Family::SansSerif,
        Some("serif") => Family::Serif,
        Some("monospace") => Family::Monospace,
        Some("cursive") => Family::Cursive,
        Some("fantasy") => Family::Fantasy,
        _ => Family::Name(name),
    }
}

#[derive(Clone, Copy)]
struct GlyphMetrics {
    face: usize,
    id: Option<GlyphId>,
    units: f64,
    advance: f64,
}

impl GlyphMetrics {
    fn read(face: &Face<'_>, index: usize, character: char) -> Self {
        let units = f64::from(face.units_per_em().max(1));
        let id = face.glyph_index(character);
        let advance = id
            .and_then(|glyph| face.glyph_hor_advance(glyph))
            .map_or(units / 2.0, f64::from);
        Self {
            face: index,
            id,
            units,
            advance,
        }
    }
}

pub(crate) struct FontSet {
    faces: Vec<FaceData>,
    next_evict: usize,
    weighted_faces: HashMap<(usize, u16), Face<'static>>,
    families: BTreeMap<(String, u16, bool), usize>,
    resolved: BTreeMap<String, usize>,
    fallbacks: BTreeMap<(usize, char), usize>,
    metrics: Option<HashMap<(usize, u16, char), GlyphMetrics>>,
}

thread_local! {
    static RENDER_FONTS: std::cell::RefCell<FontSet> =
        std::cell::RefCell::new(FontSet::for_render());
}

pub(crate) fn with_render_fonts<R>(f: impl FnOnce(&mut FontSet) -> R) -> R {
    RENDER_FONTS.with(|cell| {
        if let Ok(mut fonts) = cell.try_borrow_mut() {
            f(&mut fonts)
        } else {
            let mut fonts = FontSet::for_render();
            f(&mut fonts)
        }
    })
}

/// Release cached render font faces, metrics, and resolved font handles on the
/// current thread (as well as global resolved-font request caches).
#[allow(dead_code)]
pub fn clear_render_font_cache() {
    RENDER_FONTS.with(|cell| {
        if let Ok(mut fonts) = cell.try_borrow_mut() {
            fonts.reset_to_bundled();
        }
    });
    if let Ok(mut requests) = resolved_font_requests().lock() {
        requests.clear();
    }
    if let Ok(mut database) = system_database().lock() {
        database.1.clear();
    }
}

impl FontSet {
    pub(crate) fn new() -> Self {
        Self {
            faces: vec![FaceData {
                bytes: FaceBytes::Static(ARCHIVO),
                index: 0,
            }],
            next_evict: 1,
            weighted_faces: HashMap::new(),
            families: BTreeMap::new(),
            resolved: BTreeMap::from([(BUNDLED_FONT_ID.into(), 0)]),
            fallbacks: BTreeMap::new(),
            metrics: None,
        }
    }

    pub(crate) fn for_render() -> Self {
        Self {
            metrics: Some(HashMap::new()),
            ..Self::new()
        }
    }

    fn reset_to_bundled(&mut self) {
        self.faces.clear();
        self.faces.push(FaceData {
            bytes: FaceBytes::Static(ARCHIVO),
            index: 0,
        });
        self.next_evict = 1;
        self.weighted_faces.clear();
        self.families.clear();
        self.resolved.clear();
        self.resolved.insert(BUNDLED_FONT_ID.into(), 0);
        self.fallbacks.clear();
        if let Some(metrics) = &mut self.metrics {
            metrics.clear();
        }
    }

    fn evict_face_slot(&mut self, protected: usize) -> Option<usize> {
        let len = self.faces.len();
        if len <= 1 {
            return None;
        }
        let start = self.next_evict.clamp(1, len - 1);
        for offset in 0..(len - 1) {
            let slot = 1 + ((start - 1 + offset) % (len - 1));
            if slot != protected {
                self.next_evict = 1 + (slot % (len - 1));
                self.weighted_faces
                    .retain(|&(face_idx, _), _| face_idx != slot);
                self.resolved.retain(|_, &mut face_idx| face_idx != slot);
                self.families.retain(|_, &mut face_idx| face_idx != slot);
                self.fallbacks
                    .retain(|&(prim, _), &mut face_idx| prim != slot && face_idx != slot);
                if let Some(metrics) = &mut self.metrics {
                    metrics.retain(|&(prim, _, _), m| prim != slot && m.face != slot);
                }
                return Some(slot);
            }
        }
        None
    }

    fn with_weighted_face<R>(
        &mut self,
        face_index: usize,
        weight: u16,
        f: impl FnOnce(&Face<'_>) -> R,
    ) -> R {
        match &self.faces[face_index] {
            FaceData {
                bytes: FaceBytes::Static(bytes),
                index,
            } => {
                let (bytes, index) = (*bytes, *index);
                let key = (face_index, weight);
                if !self.weighted_faces.contains_key(&key) {
                    if self.weighted_faces.len() >= MAX_WEIGHTED_FACES {
                        self.weighted_faces.clear();
                    }
                    self.weighted_faces
                        .insert(key, parse_weighted_face(bytes, index, weight));
                }
                let face = self
                    .weighted_faces
                    .get(&key)
                    .expect("weighted face just inserted");
                f(face)
            }
            FaceData {
                bytes: FaceBytes::Shared(bytes),
                index,
            } => {
                let face = parse_weighted_face(bytes.as_slice(), *index, weight);
                f(&face)
            }
        }
    }

    pub(crate) fn primary(&mut self, family: &str, weight: u16, italic: bool) -> usize {
        let key = (family.trim().to_ascii_lowercase(), weight, italic);
        if let Some(index) = self.families.get(&key) {
            return *index;
        }
        let resolved = resolve_font(family, weight, italic);
        let index = if let Some(index) = self.resolved.get(&resolved.id) {
            *index
        } else {
            let data = intern_face_data(&resolved.id, &resolved.bytes, resolved.index);
            if self.faces.len() < MAX_CACHED_FACES {
                self.faces.push(data);
                let index = self.faces.len() - 1;
                self.resolved.insert(resolved.id, index);
                index
            } else if let Some(slot) = self.evict_face_slot(0) {
                self.faces[slot] = data;
                self.resolved.insert(resolved.id, slot);
                slot
            } else {
                self.reset_to_bundled();
                self.faces.push(data);
                let index = self.faces.len() - 1;
                self.resolved.insert(resolved.id, index);
                index
            }
        };
        if self.families.len() >= MAX_CACHED_FAMILIES {
            self.families.clear();
        }
        self.families.insert(key, index);
        index
    }

    fn face_for(&mut self, character: char, primary: usize, weight: u16) -> usize {
        if let Some(index) = self.fallbacks.get(&(primary, character)) {
            return *index;
        }
        if self.with_weighted_face(primary, weight, |face| {
            face.glyph_index(character).is_some()
        }) {
            return primary;
        }
        let found = {
            let mut database = system_database()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut matched = None;
            for family in [
                Family::SansSerif,
                Family::Serif,
                Family::Monospace,
                Family::Cursive,
                Family::Fantasy,
            ] {
                let query = Query {
                    families: &[family],
                    weight: Weight::NORMAL,
                    stretch: Stretch::Normal,
                    style: Style::Normal,
                };
                let Some(id) = database.0.query(&query) else {
                    continue;
                };
                if let Some(resolved) = database.1.get(&id) {
                    let data = intern_face_data(&resolved.id, &resolved.bytes, resolved.index);
                    if Face::parse(data.bytes.as_slice(), data.index)
                        .is_ok_and(|face| face.glyph_index(character).is_some())
                    {
                        matched = Some((resolved.id.clone(), data));
                        break;
                    }
                    continue;
                }
                let loaded = database
                    .0
                    .with_face_data(id, |bytes, index| {
                        Face::parse(bytes, index)
                            .is_ok_and(|face| face.glyph_index(character).is_some())
                            .then(|| {
                                let resolved = make_resolved_font(bytes, index);
                                let data =
                                    intern_face_data(&resolved.id, &resolved.bytes, index);
                                (resolved, data)
                            })
                    })
                    .flatten();
                if let Some((resolved, data)) = loaded {
                    let resolved_id = resolved.id.clone();
                    if database.1.len() >= MAX_SYSTEM_RESOLVED_FACES {
                        database.1.clear();
                    }
                    database.1.insert(id, resolved);
                    matched = Some((resolved_id, data));
                    break;
                }
            }
            matched
        };
        if let Some((resolved_id, data)) = found {
            let index = if let Some(&existing) = self.resolved.get(&resolved_id) {
                existing
            } else if self.faces.len() < MAX_CACHED_FACES {
                self.faces.push(data);
                let idx = self.faces.len() - 1;
                self.resolved.insert(resolved_id, idx);
                idx
            } else if let Some(slot) = self.evict_face_slot(primary) {
                self.faces[slot] = data;
                self.resolved.insert(resolved_id, slot);
                slot
            } else {
                primary
            };
            if self.fallbacks.len() >= MAX_CACHED_FALLBACKS {
                self.fallbacks.clear();
            }
            self.fallbacks.insert((primary, character), index);
            return index;
        }
        if self.fallbacks.len() >= MAX_CACHED_FALLBACKS {
            self.fallbacks.clear();
        }
        self.fallbacks.insert((primary, character), primary);
        primary
    }

    pub(crate) fn line_metrics(&mut self, run: Run<'_>) -> (f64, f64) {
        let primary = self.primary(run.family, run.weight, run.italic);
        self.with_weighted_face(primary, run.weight, |face| {
            let units = f64::from(face.units_per_em().max(1));
            let ascent = f64::from(face.ascender()) / units * run.size;
            let descent = f64::from(face.descender()) / units * run.size;
            (ascent, (ascent - descent).max(run.size * 0.5))
        })
    }

    pub(crate) fn advance(&mut self, run: Run<'_>, character: char) -> f64 {
        let primary = self.primary(run.family, run.weight, run.italic);
        let key = (primary, run.weight, character);
        if let Some(metrics) = self.metrics.as_ref().and_then(|cache| cache.get(&key)) {
            return metrics.advance / metrics.units * run.size;
        }
        let index = self.face_for(character, primary, run.weight);
        let metrics = self.with_weighted_face(index, run.weight, |face| {
            GlyphMetrics::read(face, index, character)
        });
        if let Some(cache) = &mut self.metrics {
            if cache.len() >= MAX_CACHED_METRICS {
                cache.clear();
            }
            cache.insert(key, metrics);
        }
        metrics.advance / metrics.units * run.size
    }

    pub(crate) fn glyph(
        &mut self,
        run: Run<'_>,
        character: char,
        pen: f64,
        baseline: f64,
    ) -> (f64, Option<Path>) {
        let primary = self.primary(run.family, run.weight, run.italic);
        let key = (primary, run.weight, character);
        let cached = self
            .metrics
            .as_ref()
            .and_then(|cache| cache.get(&key))
            .copied();
        let face_index = cached.map_or_else(
            || self.face_for(character, primary, run.weight),
            |metrics| metrics.face,
        );
        let (metrics, outline) = self.with_weighted_face(face_index, run.weight, |face| {
            let metrics =
                cached.unwrap_or_else(|| GlyphMetrics::read(face, face_index, character));
            let italic = run.italic && !face.is_italic();
            let outline = metrics.id.map(|glyph| {
                let mut builder = PathBuilder {
                    path: Path::default(),
                    pen,
                    baseline,
                    scale: run.size / metrics.units,
                    italic,
                };
                face.outline_glyph(glyph, &mut builder)
                    .is_some()
                    .then_some(builder.path)
            });
            (metrics, outline)
        });
        if cached.is_none()
            && let Some(cache) = &mut self.metrics
        {
            if cache.len() >= MAX_CACHED_METRICS {
                cache.clear();
            }
            cache.insert(key, metrics);
        }
        let Some(outline) = outline else {
            return (run.size * 0.5, None);
        };
        let advance = metrics.advance / metrics.units * run.size;
        (advance, outline)
    }
}

fn parse_weighted_face<'a>(bytes: &'a [u8], index: u32, weight: u16) -> Face<'a> {
    let mut face = Face::parse(bytes, index)
        .unwrap_or_else(|_| Face::parse(ARCHIVO, 0).expect("bundled Archivo face"));
    let tag = ttf_parser::Tag::from_bytes(b"wght");
    if face
        .variation_axes()
        .into_iter()
        .any(|axis| axis.tag == tag)
        && face.set_variation(tag, f32::from(weight)).is_none()
    {
        face = Face::parse(ARCHIVO, 0).expect("bundled Archivo face");
        face.set_variation(tag, f32::from(weight))
            .expect("bundled Archivo weight axis");
    }
    face
}

struct PathBuilder {
    path: Path,
    pen: f64,
    baseline: f64,
    scale: f64,
    italic: bool,
}

impl PathBuilder {
    fn map(&self, x: f32, y: f32) -> Point {
        let x = f64::from(x) * self.scale;
        let y = f64::from(y) * self.scale;
        let screen_y = self.baseline - y;
        let shear = if self.italic { 0.2 * y } else { 0.0 };
        Point {
            x: self.pen + x + shear,
            y: screen_y,
        }
    }
}

impl OutlineBuilder for PathBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        let point = self.map(x, y);
        self.path.move_to(point);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let point = self.map(x, y);
        self.path.line_to(point);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let control = self.map(x1, y1);
        let point = self.map(x, y);
        self.path.quad_to(control, point);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let first = self.map(x1, y1);
        let second = self.map(x2, y2);
        let point = self.map(x, y);
        self.path.cubic_to(first, second, point);
    }

    fn close(&mut self) {
        self.path.close();
    }
}

#[cfg(test)]
mod glyph_metric_cache_tests {
    use super::*;

    #[test]
    fn render_metrics_match_uncached_font_variants_and_geometry() {
        let mut plain = FontSet::new();
        let mut cached = FontSet::for_render();
        let text = "AV fi Café  e\u{301}\u{200d} ก Ω العربية 日 🦀 \u{10ffff}\n  wrap  this  ";
        for family in ["Archivo", "monospace", "serif", "Missing #81 Typeface"] {
            for weight in [100, 400, 800] {
                for italic in [false, true] {
                    for size in [0.0, 11.75, 47.5] {
                        let style = ElementTextStyle {
                            font_family: family.into(),
                            weight,
                            italic,
                            size,
                            letter_spacing: if italic { -1.25 } else { 2.5 },
                            ..Default::default()
                        };
                        let run = Run::of(&style);
                        let measure = |fonts: &mut FontSet| {
                            let widths: Vec<_> = text
                                .lines()
                                .map(|line| line_width(fonts, line, &style).to_bits())
                                .collect();
                            let wrapped = [3.0, 40.0, 200.0]
                                .map(|width| wrap_text(fonts, text, &style, width, true));
                            let outlines: Vec<_> = text
                                .chars()
                                .map(|char| {
                                    let (advance, outline) = fonts.glyph(run, char, 13.75, 29.25);
                                    (advance.to_bits(), outline.map(|outline| outline.svg_data()))
                                })
                                .collect();
                            (widths, wrapped, outlines)
                        };
                        assert_eq!(
                            measure(&mut cached),
                            measure(&mut plain),
                            "{family} {weight} {italic} {size}"
                        );
                    }
                }
            }
        }
        assert!(cached.metrics.as_ref().unwrap().len() > 72);
        assert!(FontSet::for_render().metrics.as_ref().unwrap().is_empty());
        assert!(plain.metrics.is_none());
    }

    #[test]
    fn weighted_face_cache_reuses_parsed_variations_per_face_and_weight() {
        let mut fonts = FontSet::for_render();
        let light = ElementTextStyle {
            font_family: "Archivo".into(),
            weight: 200,
            size: 24.0,
            ..Default::default()
        };
        let bold = ElementTextStyle {
            font_family: "Archivo".into(),
            weight: 800,
            size: 24.0,
            ..Default::default()
        };
        let light_run = Run::of(&light);
        let bold_run = Run::of(&bold);

        let light_outline = fonts.glyph(light_run, 'A', 0.0, 20.0).1.unwrap().svg_data();
        assert_eq!(fonts.weighted_faces.len(), 1);
        for ch in "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz".chars() {
            let _ = fonts.advance(light_run, ch);
            let _ = fonts.glyph(light_run, ch, 0.0, 20.0);
        }
        let _ = fonts.line_metrics(light_run);
        assert_eq!(
            fonts.weighted_faces.len(),
            1,
            "same (face_index, weight) should reuse one cached Face"
        );

        let bold_outline = fonts.glyph(bold_run, 'A', 0.0, 20.0).1.unwrap().svg_data();
        assert_eq!(fonts.weighted_faces.len(), 2);
        assert_ne!(
            light_outline, bold_outline,
            "distinct weights must preserve distinct variable font outlines"
        );
    }

    #[test]
    fn resolve_auto_size_memoization_avoids_exponential_recomputation() {
        use crate::elements::{ElementPadding, SizingMode, StackDirection};

        let mut leaf = crate::element_edit::empty_element(
            ElementKind::Text,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
        );
        leaf.text = "Nested fit content".into();
        leaf.style.sizing.width = SizingMode::Fit;
        leaf.style.sizing.height = SizingMode::Fit;

        let depth = 14usize;
        let mut current = leaf;
        for level in 0..depth {
            let mut container = crate::element_edit::empty_element(
                ElementKind::Box,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 0.0,
                },
            );
            container.style.sizing.width = SizingMode::Fit;
            container.style.sizing.height = SizingMode::Fit;
            container.layout = if level % 2 == 0 {
                ElementLayout::Stack {
                    direction: StackDirection::Column,
                    gap: 4.0,
                    padding: 2.0,
                    align: crate::elements::StackAlign::Start,
                    justify: crate::elements::StackJustify::Start,
                    wrap: false,
                }
            } else {
                ElementLayout::Grid {
                    columns: 1,
                    gap: 4.0,
                    padding: 2.0,
                }
            };
            container.style.padding = Some(ElementPadding {
                top: 2.0,
                right: 2.0,
                bottom: 2.0,
                left: 2.0,
            });
            container.children.push(current);
            current = container;
        }

        let mut fonts = FontSet::for_render();
        let mut cache = AutoSizeCache::default();
        let first = resolve_auto_size_cached(&mut fonts, &mut cache, &current, current.rect, 400.0);
        assert_eq!(cache.misses, depth + 1, "each node measured once on first pass");
        assert_eq!(cache.hits, 0);

        let second = resolve_auto_size_cached(&mut fonts, &mut cache, &current, current.rect, 400.0);
        assert_eq!(first, second);
        assert_eq!(cache.misses, depth + 1, "second pass should incur zero misses");
        assert_eq!(cache.hits, 1);

        let mut child_ref = &current;
        for _ in 0..depth {
            child_ref = &child_ref.children[0];
        }
        let leaf_cached = resolve_auto_size_cached(
            &mut fonts,
            &mut cache,
            child_ref,
            child_ref.rect,
            (400.0 - 4.0 * depth as f64).max(0.0),
        );
        let leaf_fresh = resolve_auto_size(
            &mut fonts,
            child_ref,
            child_ref.rect,
            (400.0 - 4.0 * depth as f64).max(0.0),
        );
        assert_eq!(leaf_cached, leaf_fresh);
        assert!(cache.hits >= 2, "descendant queries reuse cached measurements");
    }

    #[test]
    fn sync_layout_fit_rects_uses_metrics_cache_and_updates_nested_fit() {
        use crate::elements::SizingMode;

        let mut project = Project::new(
            "FitCache".into(),
            crate::model::Viewport {
                width: 800,
                height: 600,
            },
            crate::model::Appearance::Dark,
        )
        .unwrap();
        let before = project.clone();

        let mut text = crate::element_edit::empty_element(
            ElementKind::Text,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
        );
        text.text = "Cached fit measurement".into();
        text.style.sizing.width = SizingMode::Fit;
        text.style.sizing.height = SizingMode::Fit;

        let mut wrapper = crate::element_edit::empty_element(
            ElementKind::Box,
            Rect {
                x: 10.0,
                y: 12.0,
                width: 0.0,
                height: 0.0,
            },
        );
        wrapper.style.sizing.width = SizingMode::Fit;
        wrapper.style.sizing.height = SizingMode::Fit;
        wrapper.children.push(text);
        project.pages[0].sizes[0].legacy_elements_mut().push(wrapper);

        let changed = sync_layout_fit_rects(&before, &mut project);
        assert!(changed);
        let measured = &project.pages[0].sizes[0].elements()[0];
        assert!(measured.rect.width > 0.0);
        assert!(measured.rect.height > 0.0);
        assert_eq!(measured.rect.width, measured.children[0].rect.width);
        assert_eq!(measured.rect.height, measured.children[0].rect.height);

        let metrics_enabled = with_render_fonts(|fonts| {
            fonts
                .metrics
                .as_ref()
                .is_some_and(|cache| !cache.is_empty())
        });
        assert!(
            metrics_enabled,
            "sync_layout_fit_rects must populate the render font metrics cache"
        );
    }

    #[test]
    fn render_font_cache_enforces_caps_and_reclaims_on_clear() {
        clear_render_font_cache();
        with_render_fonts(|fonts| {
            // Exercise more distinct weights and synthetic family queries than the cache caps.
            for i in 0..(MAX_WEIGHTED_FACES + 20) {
                let weight = 100 + (i as u16) * 10;
                let family = format!("SyntheticMissingFont-{i}");
                let _ = fonts.advance(
                    Run {
                        family: &family,
                        weight,
                        italic: false,
                        size: 16.0,
                    },
                    'A',
                );
            }
            assert!(
                fonts.weighted_faces.len() <= MAX_WEIGHTED_FACES,
                "weighted_faces exceeded cap: {}",
                fonts.weighted_faces.len()
            );
            assert!(
                fonts.families.len() <= MAX_CACHED_FAMILIES,
                "families exceeded cap: {}",
                fonts.families.len()
            );
            assert!(
                fonts.faces.len() <= MAX_CACHED_FACES,
                "faces exceeded cap: {}",
                fonts.faces.len()
            );
            assert!(
                fonts
                    .metrics
                    .as_ref()
                    .is_some_and(|m| !m.is_empty() && m.len() <= MAX_CACHED_METRICS)
            );
        });

        clear_render_font_cache();
        with_render_fonts(|fonts| {
            assert_eq!(fonts.faces.len(), 1);
            assert!(fonts.weighted_faces.is_empty());
            assert!(fonts.families.is_empty());
            assert!(fonts.fallbacks.is_empty());
            assert!(fonts.metrics.as_ref().is_some_and(HashMap::is_empty));
        });
    }

    #[test]
    fn legacy_zero_size_fit_image_measures_from_raw_bytes_without_base64() {
        use crate::elements::SizingMode;
        use crate::project_assets::PictureData;

        let mut project = Project::new(
            "LegacyFitImage".into(),
            crate::model::Viewport {
                width: 800,
                height: 600,
            },
            crate::model::Appearance::Light,
        )
        .unwrap();
        // 3x2 GIF89a header
        let gif = b"GIF89a\x03\x00\x02\x00\x00\x00\x00;".to_vec();
        let picture = PictureData::from_bytes("image/gif", gif).unwrap();
        let pic_id = picture.content_id();
        project.pictures.insert(pic_id, picture);

        let mut img = crate::element_edit::empty_element(
            ElementKind::Image,
            Rect {
                x: 10.0,
                y: 20.0,
                width: 0.0,
                height: 0.0,
            },
        );
        img.image = Some(pic_id);
        img.style.sizing.width = SizingMode::Fit;
        img.style.sizing.height = SizingMode::Fit;
        project.pages[0].sizes[0].legacy_elements_mut().push(img);

        let page = &project.pages[0];
        let size_id = page.sizes[0].id;
        let resolved = crate::elements::resolve_layout_elements(&project, page, size_id);
        assert_eq!(resolved[0].rect.width, 3.0);
        assert_eq!(resolved[0].rect.height, 2.0);
        assert!(
            !project.pictures[&pic_id].has_cached_data_uri(),
            "legacy zero-size Fit image resolution must not lazily base64-encode picture bytes"
        );
    }

    #[test]
    fn fallback_glyph_matches_cold_font_set_when_face_cache_is_full() {
        let run = Run {
            family: "Archivo",
            weight: 400,
            italic: false,
            size: 36.0,
        };
        // Pick a character not in bundled Archivo that resolves to a system fallback face.
        let candidates = ['א', 'あ', '漢', 'Ω', '★'];
        let mut cold = FontSet::new();
        let (ch, (cold_adv, cold_outline)) = candidates
            .into_iter()
            .find_map(|c| {
                let res = cold.glyph(run, c, 0.0, 36.0);
                res.1.is_some().then_some((c, res))
            })
            .expect("at least one fallback character should have an outline in system fonts");

        // Fill a render FontSet to MAX_CACHED_FACES with distinct entries before requesting the fallback.
        let mut full = FontSet::for_render();
        while full.faces.len() < MAX_CACHED_FACES {
            let idx = full.faces.len();
            full.faces.push(FaceData {
                bytes: FaceBytes::Static(ARCHIVO),
                index: 0,
            });
            full.resolved.insert(format!("synthetic-face-{idx}"), idx);
        }
        assert_eq!(full.faces.len(), MAX_CACHED_FACES);

        let (full_adv, full_outline) = full.glyph(run, ch, 0.0, 36.0);
        assert_eq!(
            full_adv, cold_adv,
            "full face cache must not alter fallback glyph advance for '{ch}'"
        );
        assert_eq!(
            full_outline.as_ref().map(Path::svg_data),
            cold_outline.as_ref().map(Path::svg_data),
            "full face cache must not alter fallback glyph outline for '{ch}'"
        );
        assert_eq!(
            full.advance(run, ch),
            cold_adv,
            "cached advance must match cold FontSet after eviction"
        );
        assert!(
            full.faces.len() <= MAX_CACHED_FACES,
            "face cache must remain bounded after evicting for fallback"
        );
    }
}
