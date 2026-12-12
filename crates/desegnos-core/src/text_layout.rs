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
pub(crate) fn sized_in(fonts: &mut FontSet, element: &Element, parent: Rect) -> Rect {
    let mut rect = element.rect;
    if element.style.sizing.width == crate::elements::SizingMode::Fill {
        rect.width = (parent.width - rect.x).max(0.0);
    }
    if element.style.sizing.height == crate::elements::SizingMode::Fill {
        rect.height = (parent.height - rect.y).max(0.0);
    }
    resolve_auto_size(fonts, element, rect, (parent.width - rect.x).max(0.0))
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

pub(crate) fn resolve_auto_size(
    fonts: &mut FontSet,
    element: &Element,
    mut at: Rect,
    available_width: f64,
) -> Rect {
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
    } else if fit_width || fit_height {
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
                resolve_auto_size(fonts, c, c.rect, (inner.width - offset).max(0.0))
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
    at
}

pub(crate) fn sync_fit_rects(project: &mut Project) -> bool {
    sync_fit_rects_impl(None, project)
}

/// Re-measure changed layout roots only. A change made on one layout must not
/// normalize older, unchanged stored rectangles on another layout.
pub(crate) fn sync_layout_fit_rects(before: &Project, project: &mut Project) -> bool {
    sync_fit_rects_impl(Some(before), project)
}

fn sync_fit_rects_impl(before: Option<&Project>, project: &mut Project) -> bool {
    fn has_fit(elements: &[Element]) -> bool {
        elements.iter().any(|element| {
            let fits = |style: &crate::elements::ElementStyle| {
                style.sizing.width == crate::elements::SizingMode::Fit
                    || style.sizing.height == crate::elements::SizingMode::Fit
            };
            fits(&element.style)
                || element
                    .overrides
                    .values()
                    .any(|over| over.style.as_ref().is_some_and(fits))
                || has_fit(&element.children)
        })
    }

    let independent = project.independent_layouts();
    if !project.pages.iter().any(|page| {
        if independent {
            page.sizes.iter().any(|size| has_fit(&size.elements))
        } else {
            has_fit(&page.elements)
        }
    })
        && !project
            .linked
            .values()
            .any(|definition| has_fit(std::slice::from_ref(&definition.master)))
    {
        return false;
    }
    fn measure_tree(fonts: &mut FontSet, elements: &mut [Element], parent: Rect, flow: bool) {
        for element in elements {
            let available = (parent.width - if flow { 0.0 } else { element.rect.x }).max(0.0);
            let mut rect = if flow {
                resolve_auto_size(fonts, element, element.rect, available)
            } else {
                sized_in(fonts, element, parent)
            };
            let inner = child_content_rect(element, rect);
            measure_tree(
                fonts,
                &mut element.children,
                inner,
                !element.layout.is_free(),
            );
            rect = resolve_auto_size(fonts, element, rect, available);
            if element.style.sizing.width == crate::elements::SizingMode::Fit {
                element.rect.width = rect.width;
            }
            if element.style.sizing.height == crate::elements::SizingMode::Fit {
                element.rect.height = rect.height;
            }
        }
    }

    fn write_tree(stored: &mut [Element], measured: &[Element], size_id: Option<uuid::Uuid>) {
        for (element, measured) in stored.iter_mut().zip(measured) {
            let fit_width = measured.style.sizing.width == crate::elements::SizingMode::Fit;
            let fit_height = measured.style.sizing.height == crate::elements::SizingMode::Fit;
            if fit_width || fit_height {
                let mut rect = size_id
                    .and_then(|id| element.overrides.get(&id).and_then(|over| over.rect))
                    .unwrap_or(element.rect);
                let previous = rect;
                if fit_width {
                    rect.width = measured.rect.width;
                }
                if fit_height {
                    rect.height = measured.rect.height;
                }
                if rect != previous {
                    if let Some(id) = size_id {
                        element.overrides.entry(id).or_default().rect = Some(rect);
                    } else {
                        element.rect = rect;
                    }
                }
            }
            if element.link.is_none() {
                write_tree(&mut element.children, &measured.children, size_id);
            }
        }
    }

    thread_local! {
        static FONTS: std::cell::RefCell<FontSet> = std::cell::RefCell::new(FontSet::new());
    }
    FONTS.with_borrow_mut(|fonts| {
        let definitions: Vec<_> = project
            .linked
            .iter()
            .filter(|(id, definition)| {
                !independent
                    || before.is_none_or(|before| {
                        before.styles != project.styles || before.linked.get(*id) != Some(*definition)
                    })
            })
            .map(|(id, definition)| {
                let mut elements = crate::elements::resolve_elements(
                    project,
                    std::slice::from_ref(&definition.master),
                );
                crate::elements::resolve_shared_styles(project, &mut elements);
                measure_tree(
                    fonts,
                    &mut elements,
                    Rect {
                        x: 0.0,
                        y: 0.0,
                        width: f64::INFINITY,
                        height: f64::INFINITY,
                    },
                    false,
                );
                (*id, elements)
            })
            .collect();
        for (id, elements) in definitions {
            if let Some(definition) = project.linked.get_mut(&id) {
                write_tree(
                    std::slice::from_mut(&mut definition.master),
                    &elements,
                    None,
                );
            }
        }
        if independent {
            for page_index in 0..project.pages.len() {
                for size_index in 0..project.pages[page_index].sizes.len() {
                    let page = &project.pages[page_index];
                    let size = &page.sizes[size_index];
                    let unchanged = before
                        .and_then(|before| {
                            Some((before, before.page(page.id).ok()?.size(size.id)?))
                        })
                        .is_some_and(|(before, old)| {
                            fn changed_link(before: &Project, after: &Project, roots: &[Element]) -> bool {
                                roots.iter().any(|element| {
                                    element.link.is_some_and(|id| before.linked.get(&id) != after.linked.get(&id))
                                        || changed_link(before, after, &element.children)
                                })
                            }
                            old.width == size.width
                                && old.height == size.height
                                && old.elements.ptr_eq(&size.elements)
                                && before.styles == project.styles
                                && !changed_link(before, project, &size.elements)
                        });
                    if unchanged {
                        continue;
                    }
                    let mut resolved = crate::elements::resolve_for_size(project, page, size.id);
                    if !has_fit(&resolved) {
                        continue;
                    }
                    measure_tree(
                        fonts,
                        &mut resolved,
                        Rect {
                            x: 0.,
                            y: 0.,
                            width: f64::from(size.width),
                            height: f64::from(size.height),
                        },
                        false,
                    );
                    write_tree(
                        &mut project.pages[page_index].sizes[size_index].elements,
                        &resolved,
                        None,
                    );
                }
            }
            return;
        }
        for index in 0..project.pages.len() {
            let page = &project.pages[index];
            let mut base = crate::elements::resolve_elements(project, &page.elements);
            crate::elements::resolve_shared_styles(project, &mut base);
            measure_tree(
                fonts,
                &mut base,
                Rect {
                    x: 0.0,
                    y: 0.0,
                    width: page.base_size().width as f64,
                    height: page.base_size().height as f64,
                },
                false,
            );
            let sizes: Vec<_> = page
                .sizes
                .iter()
                .map(|size| {
                    let mut elements = crate::elements::resolve_for_size(project, page, size.id);
                    measure_tree(
                        fonts,
                        &mut elements,
                        Rect {
                            x: 0.0,
                            y: 0.0,
                            width: size.width as f64,
                            height: size.height as f64,
                        },
                        false,
                    );
                    (size.id, elements)
                })
                .collect();
            let stored = &mut project.pages[index].elements;
            write_tree(stored, &base, None);
            for (id, elements) in sizes {
                write_tree(stored, &elements, Some(id));
            }
        }
    });
    true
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
                && word.chars().next().is_some_and(|first| first.len_utf8() < word.len())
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
                    && word.chars().next().is_some_and(|first| first.len_utf8() < word.len())
                {
                    word.chars()
                        .try_fold(-0.0, |length, character| {
                            let length = length + (fonts.advance(run, character) + style.letter_spacing);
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

pub fn font_families() -> Vec<String> {
    use std::sync::{Mutex, OnceLock};
    static FAMILIES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    let families = FAMILIES.get_or_init(|| {
        let mut database = Database::new();
        database.load_system_fonts();
        let mut names: Vec<String> = database
            .faces()
            .flat_map(|face| face.families.iter().map(|(name, _)| name.clone()))
            .filter(|name| {
                let name = name.trim();
                !name.is_empty() && !name.eq_ignore_ascii_case("Archivo")
            })
            .collect();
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

pub fn resolve_font(family: &str, weight: u16, italic: bool) -> ResolvedFont {
    use std::sync::{Mutex, OnceLock};
    type Requests = BTreeMap<(String, u16, bool), ResolvedFont>;
    static REQUESTS: OnceLock<Mutex<Requests>> = OnceLock::new();
    let mut requests = REQUESTS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    requests
        .entry((family.to_owned(), weight, italic))
        .or_insert_with(|| resolve_font_uncached(family, weight, italic))
        .clone()
}

fn resolve_font_uncached(family: &str, weight: u16, italic: bool) -> ResolvedFont {
    use sha2::{Digest, Sha256};
    use std::sync::{Mutex, OnceLock};
    static DATABASE: OnceLock<Mutex<(Database, BTreeMap<fontdb::ID, ResolvedFont>)>> =
        OnceLock::new();
    let mut database = DATABASE
        .get_or_init(|| Mutex::new((system_fonts(), BTreeMap::new())))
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
        if let Some(face) = database.0.with_face_data(id, |bytes, index| {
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
        }) {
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

struct FaceData {
    bytes: Vec<u8>,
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
    database: Option<Database>,
    families: BTreeMap<(String, u16, bool), usize>,
    resolved: BTreeMap<String, usize>,
    fallbacks: BTreeMap<(usize, char), usize>,
    metrics: Option<HashMap<(usize, u16, char), GlyphMetrics>>,
}

impl FontSet {
    pub(crate) fn new() -> Self {
        Self {
            faces: vec![FaceData {
                bytes: ARCHIVO.to_vec(),
                index: 0,
            }],
            database: None,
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

    fn database(&mut self) -> &Database {
        self.database.get_or_insert_with(|| {
            let mut database = Database::new();
            database.load_system_fonts();
            database
        })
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
            self.faces.push(FaceData {
                bytes: resolved.bytes.as_ref().clone(),
                index: resolved.index,
            });
            let index = self.faces.len() - 1;
            self.resolved.insert(resolved.id, index);
            index
        };
        self.families.insert(key, index);
        index
    }

    fn face_for(&mut self, character: char, primary: usize) -> usize {
        if let Some(index) = self.fallbacks.get(&(primary, character)) {
            return *index;
        }
        if covers(&self.faces[primary], character) {
            return primary;
        }
        let database = self.database();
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
            let Some(id) = database.query(&query) else {
                continue;
            };
            let found = database
                .with_face_data(id, |bytes, index| {
                    let candidate = FaceData {
                        bytes: bytes.to_vec(),
                        index,
                    };
                    covers(&candidate, character).then_some(candidate)
                })
                .flatten();
            if let Some(face) = found {
                self.faces.push(face);
                let index = self.faces.len() - 1;
                self.fallbacks.insert((primary, character), index);
                return index;
            }
        }
        self.fallbacks.insert((primary, character), primary);
        primary
    }

    pub(crate) fn line_metrics(&mut self, run: Run<'_>) -> (f64, f64) {
        let primary = self.primary(run.family, run.weight, run.italic);
        let data = &self.faces[primary];
        let face = weighted_face(data, run.weight);
        let units = f64::from(face.units_per_em().max(1));
        let ascent = f64::from(face.ascender()) / units * run.size;
        let descent = f64::from(face.descender()) / units * run.size;
        (ascent, (ascent - descent).max(run.size * 0.5))
    }

    pub(crate) fn advance(&mut self, run: Run<'_>, character: char) -> f64 {
        let primary = self.primary(run.family, run.weight, run.italic);
        let key = (primary, run.weight, character);
        if let Some(metrics) = self.metrics.as_ref().and_then(|cache| cache.get(&key)) {
            return metrics.advance / metrics.units * run.size;
        }
        let index = self.face_for(character, primary);
        let face = weighted_face(&self.faces[index], run.weight);
        let metrics = GlyphMetrics::read(&face, index, character);
        if let Some(cache) = &mut self.metrics
            && cache.len() < 4096
        {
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
        let cached = self
            .metrics
            .as_ref()
            .and_then(|cache| cache.get(&(primary, run.weight, character)))
            .copied();
        let face_index =
            cached.map_or_else(|| self.face_for(character, primary), |metrics| metrics.face);
        let face = weighted_face(&self.faces[face_index], run.weight);
        let metrics = cached.unwrap_or_else(|| GlyphMetrics::read(&face, face_index, character));
        let Some(glyph) = metrics.id else {
            return (run.size * 0.5, None);
        };
        let advance = metrics.advance / metrics.units * run.size;
        let mut builder = PathBuilder {
            path: Path::default(),
            pen,
            baseline,
            scale: run.size / metrics.units,
            italic: run.italic && !face.is_italic(),
        };
        let outline = face.outline_glyph(glyph, &mut builder).is_some();
        (advance, if outline { Some(builder.path) } else { None })
    }
}

fn weighted_face(data: &FaceData, weight: u16) -> Face<'_> {
    let mut face = Face::parse(&data.bytes, data.index)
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

fn covers(face: &FaceData, character: char) -> bool {
    Face::parse(&face.bytes, face.index).is_ok_and(|face| face.glyph_index(character).is_some())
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


pub(crate) struct ResponsiveTextMeasure(FontSet, crate::model::ProjectStyles, f64);
impl ResponsiveTextMeasure {
    pub(crate) fn new(styles: crate::model::ProjectStyles) -> Self {
        Self(FontSet::new(), styles, f64::INFINITY)
    }
    pub(crate) fn set_viewport(&mut self, width: f64) {
        self.2 = width;
    }
    pub(crate) fn viewport(&self) -> f64 {
        self.2
    }
    pub(crate) fn resolve_style(
        &self,
        base: &crate::elements::ElementStyle,
    ) -> crate::elements::ElementStyle {
        let mut style = base.clone();
        self.1.resolve(&mut style);
        style
    }
    pub(crate) fn height(
        &mut self,
        element: &Element,
        style: &crate::elements::ElementStyle,
        width: f64,
    ) -> f64 {
        let mut measured = element.clone();
        measured.style = style.clone();
        text_height(&mut self.0, &measured, width)
    }
    pub(crate) fn natural_width(
        &mut self,
        element: &Element,
        style: &crate::elements::ElementStyle,
    ) -> f64 {
        let mut measured = element.clone();
        measured.style = style.clone();
        natural_text_width(&mut self.0, &measured)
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
                            let widths: Vec<_> = text.lines().map(|line| {
                                line_width(fonts, line, &style).to_bits()
                            }).collect();
                            let wrapped = [3.0, 40.0, 200.0].map(|width| {
                                wrap_text(fonts, text, &style, width, true)
                            });
                            let outlines: Vec<_> = text.chars().map(|char| {
                                let (advance, outline) = fonts.glyph(run, char, 13.75, 29.25);
                                (advance.to_bits(), outline.map(|outline| outline.svg_data()))
                            }).collect();
                            (widths, wrapped, outlines)
                        };
                        assert_eq!(measure(&mut cached), measure(&mut plain), "{family} {weight} {italic} {size}");
                    }
                }
            }
        }
        assert!(cached.metrics.as_ref().unwrap().len() > 72);
        assert!(FontSet::for_render().metrics.as_ref().unwrap().is_empty());
        assert!(plain.metrics.is_none());
    }
}
