use crate::{
    Result, elements::Element, elements::ElementKind, elements::ElementLayout,
    elements::ElementOverride, elements::StackDirection, model::Page, model::Rect,
};
use uuid::Uuid;

pub(crate) fn adapt_with_styles(
    page: &mut Page,
    size_id: Uuid,
    styles: &crate::model::ProjectStyles,
) -> Result<()> {
    adapt_with_styles_prepared(page, size_id, styles, None)
}

fn adapt_with_styles_prepared(
    page: &mut Page,
    size_id: Uuid,
    styles: &crate::model::ProjectStyles,
    prep: Option<&RootPrep>,
) -> Result<()> {
    let base_width = page.base_size().width;
    let size = page
        .size(size_id)
        .ok_or_else(|| crate::Error("This size no longer exists.".into()))?;
    if size.width >= base_width {
        return Ok(());
    }
    let width = f64::from(size.width);
    let minimum_height = f64::from(size.height);
    let mut measure = crate::text_layout::ResponsiveTextMeasure::new(styles.clone());
    measure.set_viewport(width);
    let height = children(
        &mut page.elements,
        size_id,
        f64::from(base_width),
        width,
        &ElementLayout::Free,
        &mut measure,
        prep,
    );
    page.size_mut(size_id).unwrap().height = height
        .ceil()
        .max(minimum_height)
        .min(f64::from(crate::limits::MAX_VIEWPORT_SIDE))
        as u32;
    Ok(())
}

pub(crate) fn adapt_narrower_sizes(page: &mut Page, styles: &crate::model::ProjectStyles) -> Result<()> {
    let base_width = page.base_size().width;
    let ids: Vec<_> = page.sizes.iter().filter(|size| size.width < base_width).map(|size| size.id).collect();
    if let [id] = ids.as_slice() {
        return adapt_with_styles(page, *id, styles);
    }
    if !ids.is_empty() {
        let prep = RootPrep::new(&page.elements, f64::from(base_width));
        for id in ids {
            adapt_with_styles_prepared(page, id, styles, Some(&prep))?;
        }
    }
    Ok(())
}

pub(crate) fn adapt_changed_pages(
    before: &crate::model::Project,
    after: &mut crate::model::Project,
) -> Result<()> {
    for page in &mut after.pages {
        let old = before.pages.iter().find(|p| p.id == page.id);
        fn same_base(a: &[Element], b: &[Element]) -> bool {
            a.len() == b.len()
                && a.iter().zip(b).all(|(a, b)| {
                    a.id == b.id
                        && a.rect == b.rect
                        && a.style == b.style
                        && a.layout == b.layout
                        && a.kind == b.kind
                        && a.text == b.text
                        && a.visible == b.visible
                        && a.rotation == b.rotation
                        && a.link == b.link
                        && same_base(&a.children, &b.children)
                })
        }
        if before.styles == after.styles
            && old.is_some_and(|p| {
                p.base_size().width == page.base_size().width
                    && p.base_size().height == page.base_size().height
                    && ((after.linked.is_empty() && p.elements.ptr_eq(&page.elements))
                        || same_base(&p.elements, &page.elements))
                    && p.sizes
                        .iter()
                        .map(|s| (s.id, s.width))
                        .eq(page.sizes.iter().map(|s| (s.id, s.width)))
            })
        {
            continue;
        }
        adapt_narrower_sizes(page, &after.styles)?;
    }
    Ok(())
}

fn visual_only(e: &Element) -> bool {
    e.text.is_empty()
        && matches!(
            e.kind,
            ElementKind::Box | ElementKind::Ellipse | ElementKind::Line | ElementKind::Group
        )
        && e.children.iter().all(visual_only)
}

const DECORATION_INDEX_THRESHOLD: usize = 64;

fn usable_rect(rect: &Rect) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite()
        && rect.width >= 0.0
        && rect.height >= 0.0
}

fn contains_sibling(e: &Element, siblings: &[Element]) -> bool {
    siblings.iter().any(|s| {
        s.id != e.id
            && s.visible
            && s.rect.x >= e.rect.x
            && s.rect.y >= e.rect.y
            && s.rect.x + s.rect.width <= e.rect.x + e.rect.width
            && s.rect.y + s.rect.height <= e.rect.y + e.rect.height
    })
}

struct DecorationIndex<'a> {
    siblings: &'a [Element],
    by_x: Option<Vec<usize>>,
}

impl<'a> DecorationIndex<'a> {
    fn new(siblings: &'a [Element]) -> Self {
        let by_x = (siblings.len() >= DECORATION_INDEX_THRESHOLD
            && siblings.iter().all(|s| usable_rect(&s.rect)))
        .then(|| {
            let mut order: Vec<usize> = (0..siblings.len()).collect();
            order.sort_unstable_by(|&a, &b| {
                siblings[a]
                    .rect
                    .x
                    .total_cmp(&siblings[b].rect.x)
                    .then(a.cmp(&b))
            });
            order
        });
        Self { siblings, by_x }
    }

    fn contains(&self, e: &Element) -> bool {
        let Some(order) = self.by_x.as_ref().filter(|_| usable_rect(&e.rect)) else {
            return contains_sibling(e, self.siblings);
        };
        let right = e.rect.x + e.rect.width;
        let start = order.partition_point(|&i| self.siblings[i].rect.x < e.rect.x);
        let end = order.partition_point(|&i| self.siblings[i].rect.x <= right);
        order[start..end].iter().any(|&i| {
            let s = &self.siblings[i];
            s.id != e.id
                && s.visible
                && s.rect.x >= e.rect.x
                && s.rect.y >= e.rect.y
                && s.rect.x + s.rect.width <= right
                && s.rect.y + s.rect.height <= e.rect.y + e.rect.height
        })
    }
}

fn decoration(e: &Element, siblings: &DecorationIndex, base_width: f64) -> bool {
    if !visual_only(e) {
        return false;
    }
    e.rect.width >= base_width * 0.8
        || matches!(
            e.kind,
            ElementKind::Ellipse | ElementKind::Line | ElementKind::Group
        )
        || siblings.contains(e)
}

#[cfg(test)]
fn decoration_exhaustive(e: &Element, siblings: &[Element], base_width: f64) -> bool {
    if !visual_only(e) {
        return false;
    }
    e.rect.width >= base_width * 0.8
        || matches!(
            e.kind,
            ElementKind::Ellipse | ElementKind::Line | ElementKind::Group
        )
        || contains_sibling(e, siblings)
}

fn has_text(e: &Element) -> bool {
    !e.text.trim().is_empty() || e.children.iter().any(|c| c.visible && has_text(c))
}

fn intersects(a: &Rect, b: &Rect) -> bool {
    a.x + 2.0 < b.x + b.width
        && b.x + 2.0 < a.x + a.width
        && a.y + 2.0 < b.y + b.height
        && b.y + 2.0 < a.y + a.height
}

fn effective(e: &Element, id: Uuid) -> Rect {
    e.overrides.get(&id).and_then(|o| o.rect).unwrap_or(e.rect)
}
fn manual(e: &Element, id: Uuid) -> bool {
    e.overrides.get(&id).is_some_and(|o| !o.automatic)
}

fn place(
    e: &mut Element,
    id: Uuid,
    mut rect: Rect,
    measure: &mut crate::text_layout::ResponsiveTextMeasure,
) -> Rect {
    if manual(e, id) {
        let rect = effective(e, id);
        let layout = e.overrides[&id]
            .layout
            .clone()
            .unwrap_or_else(|| e.layout.clone());
        children(
            &mut e.children,
            id,
            e.rect.width,
            rect.width,
            &layout,
            measure,
            None,
        );
        return rect;
    }
    let ratio = (rect.width / e.rect.width.max(1.0)).min(1.0);
    let mut style = measure.resolve_style(&e.style);
    style.references.text = None;
    style.sizing.width = crate::elements::SizingMode::Fixed;
    style.sizing.height = crate::elements::SizingMode::Fixed;
    style.sizing.min_width = style.sizing.min_width.map(|v| v.min(rect.width));
    if !e.text.is_empty() {
        let original = style.text_style.size;
        let minimum = if original >= 28.0 {
            (original * 0.6).clamp(22.0, 40.0)
        } else {
            14.0
        };
        let display_cap = (measure.viewport() * 0.16).max(minimum);
        style.text_style.size = (original * ratio).max(minimum).min(display_cap.max(14.0));
        let longest = e
            .text
            .split_whitespace()
            .max_by_key(|word| word.chars().count())
            .unwrap_or("");
        if !longest.is_empty() {
            let mut word = e.clone();
            word.text = longest.to_owned();
            let needed = measure.natural_width(&word, &style);
            if needed > rect.width {
                style.text_style.size = (style.text_style.size * rect.width / needed).max(14.0);
            }
        }
        rect.height = measure.height(e, &style, rect.width).max(
            if matches!(e.kind, ElementKind::Button | ElementKind::Link) {
                40.0
            } else {
                0.0
            },
        );
    } else if matches!(e.kind, ElementKind::Image) {
        rect.height = e.rect.height * ratio;
    }
    if matches!(
        e.kind,
        ElementKind::Button
            | ElementKind::Input { .. }
            | ElementKind::Textarea
            | ElementKind::Select { .. }
            | ElementKind::Checkbox
            | ElementKind::Radio
    ) {
        rect.height = rect.height.max(40.0);
        style.text_style.size = style.text_style.size.max(14.0);
    }
    let mut layout = e.layout.clone();
    match &mut layout {
        ElementLayout::Stack {
            direction,
            gap,
            padding,
            ..
        } => {
            *padding = (*padding * ratio).min(24.0);
            *gap = (*gap * ratio).clamp(8.0, 24.0);
            let needed = e.children.iter().map(|c| c.rect.width).sum::<f64>()
                + *gap * e.children.len().saturating_sub(1) as f64;
            if matches!(direction, StackDirection::Row) && needed > rect.width - 2.0 * *padding {
                *direction = StackDirection::Column;
            }
        }
        ElementLayout::Grid {
            columns,
            gap,
            padding,
        } => {
            *padding = (*padding * ratio).min(24.0);
            *gap = (*gap * ratio).clamp(8.0, 24.0);
            *columns = (*columns).min(
                ((rect.width - 2.0 * *padding + *gap) / (220.0 + *gap))
                    .floor()
                    .max(1.0) as u32,
            );
        }
        _ => {}
    }
    if !e.children.is_empty() {
        let bottom = children(
            &mut e.children,
            id,
            e.rect.width,
            rect.width,
            &layout,
            measure,
            None,
        );
        rect.height = rect.height.max(bottom).max(e.rect.height * ratio);
    }
    e.overrides.insert(
        id,
        ElementOverride {
            automatic: true,
            rect: Some(rect),
            style: Some(style),
            layout: e.kind.holds_children().then_some(layout),
            ..Default::default()
        },
    );
    rect
}

struct RootPrep {
    duplicates: Vec<bool>,
    decor: Vec<bool>,
    decor_art: Vec<usize>,
    indices: Vec<usize>,
    any_decor: bool,
    left: f64,
    right: f64,
}

impl RootPrep {
    fn new(elements: &[Element], base_width: f64) -> Self {
        let duplicates: Vec<bool> = if elements.iter().all(|e| e.text.is_empty()) {
            vec![false; elements.len()]
        } else {
            use std::collections::HashMap;
            let mut by_text: HashMap<&str, Vec<usize>> = HashMap::new();
            for (i, e) in elements.iter().enumerate() {
                if !e.text.is_empty() {
                    by_text.entry(e.text.as_str()).or_default().push(i);
                }
            }
            elements
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    if e.text.is_empty() {
                        return false;
                    }
                    let positions = &by_text[e.text.as_str()];
                    let first = positions.partition_point(|&j| j <= i);
                    positions[first..].iter().any(|&j| {
                        let s = &elements[j];
                        (e.rect.x - s.rect.x).abs() < e.rect.width * 0.1
                            && (e.rect.y - s.rect.y).abs() < e.rect.height * 0.1
                    })
                })
                .collect()
        };
        let decor: Vec<bool> = {
            let index = DecorationIndex::new(elements);
            elements
                .iter()
                .map(|e| decoration(e, &index, base_width))
                .collect()
        };
        let any_decor = decor.iter().any(|&decorated| decorated);
        let decor_art: Vec<usize> = if any_decor {
            (0..elements.len())
                .filter(|&i| decor[i] && !elements[i].children.is_empty())
                .collect()
        } else {
            Vec::new()
        };
        let mut indices: Vec<_> = (0..elements.len())
            .filter(|&i| !decor[i] && !duplicates[i] && elements[i].visible)
            .collect();
        let row_cmp = |a: usize, b: usize| {
            elements[a]
                .rect
                .y
                .total_cmp(&elements[b].rect.y)
                .then(elements[a].rect.x.total_cmp(&elements[b].rect.x))
        };
        if !indices.windows(2).all(|pair| row_cmp(pair[0], pair[1]).is_le()) {
            indices.sort_unstable_by(|&a, &b| row_cmp(a, b).then(a.cmp(&b)));
        }
        let mut left = base_width;
        let mut right = base_width;
        for &i in &indices {
            let rect = elements[i].rect;
            left = left.min(rect.x);
            right = right.min(base_width - rect.x - rect.width);
        }
        Self {
            duplicates,
            decor,
            decor_art,
            indices,
            any_decor,
            left: left.max(0.0),
            right: right.max(0.0),
        }
    }
}

fn children(
    elements: &mut [Element],
    id: Uuid,
    base_width: f64,
    width: f64,
    layout: &ElementLayout,
    measure: &mut crate::text_layout::ResponsiveTextMeasure,
    prep: Option<&RootPrep>,
) -> f64 {
    let ratio = (width / base_width.max(1.0)).min(1.0);
    let mut bottom: f64 = 0.0;
    if !layout.is_free() {
        let (padding, gap, columns) = match layout {
            ElementLayout::Stack {
                padding,
                gap,
                direction,
                ..
            } => (
                *padding,
                *gap,
                if matches!(direction, StackDirection::Row) {
                    elements.len().max(1)
                } else {
                    1
                },
            ),
            ElementLayout::Grid {
                padding,
                gap,
                columns,
            } => (*padding, *gap, *columns as usize),
            _ => unreachable!(),
        };
        let cell = ((width - padding * 2.0 - gap * columns.saturating_sub(1) as f64)
            / columns as f64)
            .max(1.0);
        let mut y = padding;
        for row in elements.chunks_mut(columns) {
            let mut height: f64 = 0.0;
            for (i, e) in row.iter_mut().enumerate() {
                let r = place(
                    e,
                    id,
                    Rect {
                        x: padding + i as f64 * (cell + gap),
                        y,
                        width: cell,
                        height: e.rect.height,
                    },
                    measure,
                );
                height = height.max(r.height);
            }
            y += height + gap;
        }
        return (y - gap + padding).max(1.0);
    }
    let owned;
    let prep = match prep {
        Some(prep) => prep,
        None => {
            owned = RootPrep::new(elements, base_width);
            &owned
        }
    };
    let duplicates = &prep.duplicates;
    let decor = &prep.decor;
    let decor_art = &prep.decor_art;
    let indices = &prep.indices;
    let any_decor = prep.any_decor;
    let left = prep.left;
    let right = prep.right;
    for (i, e) in elements.iter_mut().enumerate() {
        if duplicates[i] && !manual(e, id) {
            e.overrides.insert(
                id,
                ElementOverride {
                    automatic: true,
                    hidden: true,
                    dismissed: true,
                    ..Default::default()
                },
            );
        }
    }
    let inset = |value: f64| (value * ratio).min(value);
    let gutter = inset(left);
    let right_gutter = if base_width >= 600.0 {
        inset(right).min(24.0)
    } else {
        inset(right)
    };
    let available = (width - gutter - right_gutter).max(1.0);
    let mut offset: f64 = 0.0;
    let mut anchors = vec![(0.0, 0.0)];
    let mut cursor = 0;
    while cursor < indices.len() {
        let start = cursor;
        let top = elements[indices[start]].rect.y;
        let mut end = top + elements[indices[start]].rect.height;
        cursor += 1;
        while cursor < indices.len() && elements[indices[cursor]].rect.y < end - 2.0 {
            end = end.max(elements[indices[cursor]].rect.y + elements[indices[cursor]].rect.height);
            cursor += 1;
        }
        let mut row = indices[start..cursor].to_vec();
        row.sort_unstable_by(|&a, &b| {
            elements[a]
                .rect
                .x
                .total_cmp(&elements[b].rect.x)
                .then(elements[a].rect.y.total_cmp(&elements[b].rect.y))
                .then(a.cmp(&b))
        });
        let y = top * ratio + offset;
        let controls: Vec<_> = if row
            .iter()
            .any(|&i| matches!(elements[i].kind, ElementKind::Text))
        {
            row.iter()
                .filter_map(|&label| {
                    let e = &elements[label];
                    if !matches!(e.kind, ElementKind::Text) {
                        return None;
                    }
                    indices[cursor..].iter().copied().find(|&i| {
                        let input = &elements[i];
                        matches!(
                            input.kind,
                            ElementKind::Input { .. }
                                | ElementKind::Select { .. }
                                | ElementKind::Textarea
                        ) && (input.rect.x - e.rect.x).abs() < 2.0
                            && input.rect.y >= e.rect.y + e.rect.height
                            && input.rect.y - e.rect.y - e.rect.height <= 24.0
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        if row.len() > 1
            && controls.len() == row.len()
            && indices
                .get(cursor..cursor + controls.len())
                .is_some_and(|next| next.iter().all(|i| controls.contains(i)))
        {
            cursor += controls.len();
            let columns = (((available + 12.0) / 232.0).floor() as usize)
                .max(1)
                .min(row.len());
            let cell = (available - 12.0 * columns.saturating_sub(1) as f64) / columns as f64;
            let mut line_y = y;
            let mut line_bottom = y;
            for (column, (&label, &input)) in row.iter().zip(&controls).enumerate() {
                if column > 0 && column % columns == 0 {
                    line_y = line_bottom + 12.0;
                }
                let x = gutter + (column % columns) as f64 * (cell + 12.0);
                let e = &mut elements[label];
                let label_rect = place(
                    e,
                    id,
                    Rect {
                        x,
                        y: line_y,
                        width: e.rect.width.min(cell),
                        height: e.rect.height,
                    },
                    measure,
                );
                let e = &mut elements[input];
                end = end.max(e.rect.y + e.rect.height);
                let input_rect = place(
                    e,
                    id,
                    Rect {
                        x,
                        y: label_rect.y + label_rect.height + 8.0,
                        width: cell,
                        height: e.rect.height * ratio,
                    },
                    measure,
                );
                line_bottom = line_bottom.max(input_rect.y + input_rect.height);
            }
            anchors.push((top, y));
            anchors.push((end, line_bottom));
            offset += (line_bottom - (end * ratio + offset)).max(0.0);
            bottom = bottom.max(line_bottom);
            continue;
        }
        let smallest = row
            .iter()
            .map(|&i| elements[i].rect.width)
            .fold(f64::INFINITY, f64::min);
        let largest = row
            .iter()
            .map(|&i| elements[i].rect.width)
            .fold(0.0, f64::max);
        let similar = row.len() >= 2
            && largest <= smallest * 2.0
            && row.iter().all(|&i| {
                !elements[i].children.is_empty() || matches!(elements[i].kind, ElementKind::Image)
            });
        let gap = if row.iter().all(|&i| {
            matches!(elements[i].kind, ElementKind::Button) && elements[i].rect.width <= 180.0
        }) {
            4.0
        } else {
            12.0
        };
        let minimum = if largest <= 180.0 {
            smallest
        } else {
            (smallest * 0.65).clamp(220.0, 280.0)
        };
        let columns = (((available + gap) / (minimum + gap)).floor() as usize)
            .max(1)
            .min(row.len());
        let cell = (available - gap * columns.saturating_sub(1) as f64) / columns as f64;
        let mut line_y = y;
        let mut line_top = top;
        let mut line_bottom = y;
        let mut next_x = gutter;
        let short = |e: &Element| {
            matches!(e.kind, ElementKind::Text)
                && e.children.is_empty()
                && e.text.chars().count() <= 24
        };
        let coincident = |a: &Element, b: &Element| {
            a.text == b.text && (b.rect.x - a.rect.x).abs() < a.rect.width.max(1.0) * 0.5
        };
        let paired = row.len() >= 2
            && row.iter().all(|&i| short(&elements[i]))
            && row.windows(2).all(|pair| {
                let (a, b) = (&elements[pair[0]], &elements[pair[1]]);
                !coincident(a, b) && b.rect.x - (a.rect.x + a.rect.width) <= 24.0
            });
        let mut widths: Vec<_> = row
            .iter()
            .enumerate()
            .map(|(column, &i)| {
                let e = &elements[i];
                let mut w = e.rect.width.min(available);
                if matches!(e.kind, ElementKind::Text) {
                    for &art_i in decor_art {
                        let art = &elements[art_i];
                        if e.rect.x + e.rect.width <= art.rect.x
                            && e.rect.y < art.rect.y + art.rect.height
                            && art.rect.y < e.rect.y + e.rect.height
                        {
                            w = w.min(
                                (art.rect.x * ratio - (e.rect.x * ratio).max(gutter) - 8.0)
                                    .max(40.0),
                            );
                        }
                    }
                }
                if paired {
                    let mut style = measure.resolve_style(&e.style);
                    let original = style.text_style.size;
                    let minimum = if original >= 28.0 {
                        (original * 0.6).clamp(22.0, 40.0)
                    } else {
                        14.0
                    };
                    let display_cap = (measure.viewport() * 0.16).max(minimum).max(14.0);
                    style.text_style.size = (original * ratio).max(minimum).min(display_cap);
                    w = w
                        .max(1.0)
                        .min(available)
                        .min(measure.natural_width(e, &style).max(1.0));
                }
                if let Some(&next) = row.get(column + 1) {
                    let distance = elements[next].rect.x - e.rect.x;
                    let capped = ((distance - 8.0) * ratio).max(1.0);
                    let usable = (e.rect.width * ratio * 0.5).max(24.0);
                    if e.children.is_empty()
                        && distance > 0.0
                        && distance < e.rect.width
                        && capped >= usable
                    {
                        w = w.min(capped);
                    }
                }
                w.max(1.0)
            })
            .collect();
        let packed = widths.iter().sum::<f64>() + gap * row.len().saturating_sub(1) as f64;
        let fits = packed <= available;
        let plain_link = |e: &Element| {
            matches!(e.kind, ElementKind::Link)
                && e.text.chars().count() <= 16
                && e.style
                    .fill
                    .as_deref()
                    .is_none_or(|fill| crate::element_style::visible_colour(fill).is_none())
        };
        let mut links_from = usize::MAX;
        let link_count = row.iter().filter(|&&i| plain_link(&elements[i])).count();
        if !fits && !similar && link_count >= 2 && link_count < row.len() {
            let mut order: Vec<usize> = (0..row.len()).collect();
            order.sort_by_key(|&k| plain_link(&elements[row[k]]));
            row = order.iter().map(|&k| row[k]).collect();
            widths = order.iter().map(|&k| widths[k]).collect();
            links_from = row
                .iter()
                .position(|&i| plain_link(&elements[i]))
                .unwrap_or(usize::MAX);
            for (column, &i) in row.iter().enumerate() {
                let e = &elements[i];
                if (matches!(e.kind, ElementKind::Text) || plain_link(e))
                    && e.children.is_empty()
                    && !e.text.is_empty()
                {
                    let mut style = measure.resolve_style(&e.style);
                    let original = style.text_style.size;
                    let minimum = if original >= 28.0 {
                        (original * 0.6).clamp(22.0, 40.0)
                    } else {
                        14.0
                    };
                    style.text_style.size = (original * ratio).max(minimum);
                    widths[column] = widths[column].min(measure.natural_width(e, &style).max(1.0));
                }
            }
        }
        let raw_gaps: Vec<_> = row
            .windows(2)
            .map(|pair| {
                let a = elements[pair[0]].rect;
                let b = elements[pair[1]].rect;
                ((b.x - a.x - a.width) * ratio).max(gap)
            })
            .collect();
        let gap_sum = raw_gaps.iter().sum::<f64>();
        let gap_budget = (available - widths.iter().sum::<f64>())
            .max(0.0)
            .min(gap_sum);
        for (column, &i) in row.iter().enumerate() {
            if similar && column > 0 && column % columns == 0 {
                line_y = line_bottom + gap;
                let remaining = (row.len() - column).min(columns);
                let used = cell * remaining as f64 + gap * remaining.saturating_sub(1) as f64;
                next_x = gutter + (available - used) / 2.0;
            }
            let e = &mut elements[i];
            let full_bleed =
                e.rect.x.abs() < 1.0 && e.rect.width >= base_width - 1.0 && !e.children.is_empty();
            let w = if full_bleed {
                width
            } else if similar {
                cell
            } else {
                widths[column]
            };
            if !similar
                && next_x > gutter
                && (column == links_from || next_x + w > width - right_gutter + 0.5)
            {
                line_y = line_bottom + gap;
                line_top = e.rect.y;
                next_x = gutter;
            }
            let left_margin = e.rect.x;
            let right_margin = base_width - e.rect.x - e.rect.width;
            let centred = row.len() == 1
                && left_margin > 1.0
                && (left_margin - right_margin).abs() <= (base_width * 0.02).max(4.0)
                && (e.text.is_empty()
                    || e.style.text_style.align == crate::elements::TextAlign::Center);
            let placed = (e.rect.x * ratio).clamp(gutter, (width - right_gutter - w).max(gutter));
            let x = if full_bleed {
                0.0
            } else if centred && (((width - w) / 2.0) - placed).abs() > 1.0 {
                ((width - w) / 2.0).max(0.0)
            } else if row.len() == 1 {
                placed
            } else {
                next_x
            };
            let dy = if similar {
                0.0
            } else {
                (e.rect.y - line_top).max(0.0) * ratio
            };
            let r = place(
                e,
                id,
                Rect {
                    x,
                    y: line_y + dy,
                    width: w,
                    height: e.rect.height * ratio,
                },
                measure,
            );
            line_bottom = line_bottom.max(r.y + r.height);
            let next_gap = if fits && gap_sum > 0.0 {
                raw_gaps.get(column).copied().unwrap_or(0.0) * gap_budget / gap_sum
            } else {
                gap
            };
            next_x = r.x + r.width + next_gap;
        }
        anchors.push((top, y));
        anchors.push((end, line_bottom));
        offset += (line_bottom - (end * ratio + offset)).max(0.0);
        bottom = bottom.max(line_bottom);
    }
    if any_decor {
        let foreground: Vec<_> = elements
            .iter()
            .enumerate()
            .filter(|(i, _)| !decor[*i] && !duplicates[*i])
            .map(|(_, e)| (e.rect, effective(e, id)))
            .collect();
        let readable: Vec<_> = elements
            .iter()
            .enumerate()
            .filter(|(i, e)| !decor[*i] && !duplicates[*i] && e.visible && has_text(e))
            .map(|(_, e)| (e.rect, effective(e, id)))
            .collect();
        let map_y = |y: f64| {
            let mut previous = (0.0, 0.0);
            for &(old, new) in &anchors {
                if old > y {
                    return previous.1 + (y - previous.0) * (new - previous.1) / (old - previous.0);
                }
                previous = (old, new);
            }
            previous.1 + (y - previous.0) * ratio
        };
        for (i, e) in elements.iter_mut().enumerate() {
            if decor[i] && !manual(e, id) {
                fn scale(e: &mut Element, id: Uuid, ratio: f64) {
                    if manual(e, id) {
                        return;
                    }
                    let mut rect = e.rect;
                    rect.x *= ratio;
                    rect.y *= ratio;
                    rect.width *= ratio;
                    rect.height *= ratio;
                    e.overrides.insert(
                        id,
                        ElementOverride {
                            automatic: true,
                            rect: Some(rect),
                            ..Default::default()
                        },
                    );
                    for c in &mut e.children {
                        scale(c, id, ratio);
                    }
                }
                let mut x = e.rect.x * ratio;
                let y = map_y(e.rect.y);
                let height = if matches!(e.kind, ElementKind::Ellipse | ElementKind::Group) {
                    e.rect.height * ratio
                } else {
                    (map_y(e.rect.y + e.rect.height) - y).max(1.0)
                };
                for (base, adapted) in &foreground {
                    if base.x + base.width <= e.rect.x
                        && adapted.y < y + height
                        && y < adapted.y + adapted.height
                    {
                        x = x.max(adapted.x + adapted.width + 28.0);
                    }
                }
                let art_width = (e.rect.width * ratio).min((width - x).max(1.0));
                let scaled_height = e.rect.height * art_width / e.rect.width.max(1.0);
                let art = Rect {
                    x,
                    y,
                    width: art_width,
                    height: if e.children.is_empty() && !matches!(e.kind, ElementKind::Ellipse) {
                        height
                    } else {
                        scaled_height
                    },
                };
                let covers_new_text = !(e.rect.x.abs() < 1.0 && e.rect.width >= base_width - 1.0)
                    && readable
                        .iter()
                        .any(|(base, adapted)| !intersects(&e.rect, base) && intersects(&art, adapted));
                if covers_new_text || art_width < e.rect.width * ratio * 0.35 {
                    e.overrides.insert(
                        id,
                        ElementOverride {
                            automatic: true,
                            hidden: true,
                            ..Default::default()
                        },
                    );
                    continue;
                }
                scale(e, id, art_width / e.rect.width.max(1.0));
                let over = e.overrides.get_mut(&id).unwrap().rect.as_mut().unwrap();
                over.x = x;
                over.y = y;
                if e.rect.x.abs() < 1.0 && e.rect.width >= base_width - 1.0 {
                    over.width = width;
                }
                if e.children.is_empty() && !matches!(e.kind, ElementKind::Ellipse) {
                    over.height = height;
                }

                if e.rect.x.abs() < 1.0
                    && e.rect.y.abs() < 1.0
                    && e.rect.width >= base_width * 0.8
                    && e.rect.height > 2.0
                {
                    e.overrides
                        .get_mut(&id)
                        .unwrap()
                        .rect
                        .as_mut()
                        .unwrap()
                        .height = (e.rect.height * ratio).max(bottom);
                }
            }
        }
    }
    (bottom + gutter).max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0
        }

        fn unit(&mut self) -> f64 {
            ((self.next() >> 11) as f64) / ((1_u64 << 53) as f64)
        }
    }

    fn sibling_fixture(seed: u64, count: usize, invalid: bool) -> Vec<Element> {
        let mut rng = Rng(seed);
        (0..count)
            .map(|i| {
                let kind = match rng.next() % 5 {
                    0 => ElementKind::Box,
                    1 => ElementKind::Ellipse,
                    2 => ElementKind::Line,
                    3 => ElementKind::Group,
                    _ => ElementKind::Text,
                };
                let mut x = (i % 20) as f64 * 70.0 + rng.unit() * 20.0;
                let mut y = (i / 20) as f64 * 60.0 + rng.unit() * 10.0;
                let mut width = 10.0 + rng.unit() * 120.0;
                let mut height = 8.0 + rng.unit() * 80.0;
                if i > 0 && i % 11 == 0 {
                    x = 20.0 + (i % 5) as f64;
                    y = 20.0 + (i % 7) as f64;
                    width = 30.0;
                    height = 20.0;
                }
                if invalid && i % 19 == 0 {
                    width = -1.0;
                }
                if invalid && i % 23 == 0 {
                    x = f64::NAN;
                }
                let mut e = crate::element_edit::empty_element(
                    kind,
                    Rect {
                        x,
                        y,
                        width,
                        height,
                    },
                );
                e.id = Uuid::from_u128(i as u128 + 1);
                e.visible = rng.next() % 9 != 0;
                if matches!(e.kind, ElementKind::Text) {
                    e.text = if i % 4 == 0 {
                        "same".into()
                    } else {
                        format!("t{i}")
                    };
                }
                if matches!(e.kind, ElementKind::Group) {
                    e.children.push(crate::element_edit::empty_element(
                        ElementKind::Box,
                        Rect {
                            x: 1.0,
                            y: 1.0,
                            width: 10.0,
                            height: 10.0,
                        },
                    ));
                }
                e
            })
            .collect()
    }

    fn assert_same_predicate(seed: u64, count: usize, invalid: bool) {
        let siblings = sibling_fixture(seed, count, invalid);
        let index = DecorationIndex::new(&siblings);
        for e in &siblings {
            assert_eq!(
                decoration(e, &index, 1440.0),
                decoration_exhaustive(e, &siblings, 1440.0),
                "seed {seed}, count {count}, invalid {invalid}, element {}",
                e.id
            );
        }
    }

    #[test]
    fn shared_root_prep_matches_recomputing_for_each_size() {
        let mut shared = crate::model::Project::untitled(
            "Shared prep".into(),
            crate::model::Appearance::Light,
            crate::model::CanvasTemplate::Website,
        )
        .unwrap();
        shared.pages[0].elements = sibling_fixture(0x5eed, 200, false).into();
        let ids: Vec<_> = shared.pages[0]
            .sizes
            .iter()
            .filter(|size| size.width < shared.pages[0].base_size().width)
            .map(|size| size.id)
            .collect();
        assert!(ids.len() >= 2);
        let mut recomputed = shared.clone();
        let prep = RootPrep::new(
            &shared.pages[0].elements,
            f64::from(shared.pages[0].base_size().width),
        );
        let (pages, styles) = (&mut shared.pages, &shared.styles);
        for &id in &ids {
            adapt_with_styles_prepared(&mut pages[0], id, styles, Some(&prep)).unwrap();
        }
        let (pages, styles) = (&mut recomputed.pages, &recomputed.styles);
        for &id in &ids {
            adapt_with_styles(&mut pages[0], id, styles).unwrap();
        }
        assert_eq!(
            serde_json::to_vec(&shared.pages).unwrap(),
            serde_json::to_vec(&recomputed.pages).unwrap(),
        );
    }

    #[test]
    fn indexed_decoration_matches_the_exhaustive_predicate() {
        for count in [1, 63, 64, 200, 1000] {
            assert_same_predicate(0x5eed, count, false);
        }
        assert_same_predicate(0xbad, 200, true);
    }

    #[test]
    fn containment_index_handles_exact_edges_and_invisible_siblings() {
        let mut siblings: Vec<Element> = (0..DECORATION_INDEX_THRESHOLD)
            .map(|i| {
                let mut e = crate::element_edit::empty_element(
                    ElementKind::Box,
                    Rect {
                        x: 3000.0 + i as f64,
                        y: 3000.0,
                        width: 10.0,
                        height: 10.0,
                    },
                );
                e.id = Uuid::from_u128(1000 + i as u128);
                e
            })
            .collect();
        let mut outer = crate::element_edit::empty_element(
            ElementKind::Box,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 1000.0,
                height: 1000.0,
            },
        );
        outer.id = Uuid::from_u128(1);
        let mut inner = crate::element_edit::empty_element(
            ElementKind::Box,
            Rect {
                x: 10.0,
                y: 10.0,
                width: 990.0,
                height: 990.0,
            },
        );
        inner.id = Uuid::from_u128(2);
        let outer_at = siblings.len();
        siblings.push(outer);
        siblings.push(inner);
        let index = DecorationIndex::new(&siblings);
        let e = &siblings[outer_at];
        assert!(decoration(e, &index, 2000.0));
        assert_eq!(
            decoration(e, &index, 2000.0),
            decoration_exhaustive(e, &siblings, 2000.0)
        );

        siblings[outer_at + 1].visible = false;
        let index = DecorationIndex::new(&siblings);
        let e = &siblings[outer_at];
        assert!(!decoration(e, &index, 2000.0));
        assert_eq!(
            decoration(e, &index, 2000.0),
            decoration_exhaustive(e, &siblings, 2000.0)
        );
    }
}
