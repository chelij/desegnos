//! Deterministic linked-size layout. Base geometry remains the source of truth.
use crate::{
    Result, elements::Element, elements::ElementKind, elements::ElementLayout,
    elements::ElementOverride, elements::StackDirection, model::Page, model::Rect,
};
use uuid::Uuid;

/// Rebuild automatic overrides, retaining every manually authored override.
pub(crate) fn adapt_with_styles(
    page: &mut Page,
    size_id: Uuid,
    styles: &crate::model::ProjectStyles,
) -> Result<()> {
    let base = page.base_size().clone();
    let size = page
        .size(size_id)
        .ok_or_else(|| crate::Error("This size no longer exists.".into()))?;
    if size.width >= base.width {
        return Ok(());
    }
    let width = f64::from(size.width);
    let minimum_height = f64::from(size.height);
    let mut measure = crate::text_layout::ResponsiveTextMeasure::new(styles.clone());
    measure.set_viewport(width);
    let height = children(
        &mut page.elements,
        size_id,
        f64::from(base.width),
        width,
        &ElementLayout::Free,
        &mut measure,
    );
    page.size_mut(size_id).unwrap().height = height
        .ceil()
        .max(minimum_height)
        .min(f64::from(crate::limits::MAX_VIEWPORT_SIDE))
        as u32;
    Ok(())
}

pub(crate) fn adapt_changed_pages(
    before: &crate::model::Project,
    after: &mut crate::model::Project,
) -> Result<()> {
    for page in &mut after.pages {
        let old = before.pages.iter().find(|p| p.id == page.id);
        // Request history, names and size-only edits do not invalidate base geometry.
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
                    && same_base(&p.elements, &page.elements)
                    && p.sizes
                        .iter()
                        .map(|s| (s.id, s.width))
                        .eq(page.sizes.iter().map(|s| (s.id, s.width)))
            })
        {
            continue;
        }
        let ids: Vec<_> = page
            .sizes
            .iter()
            .filter(|s| s.width < page.base_size().width)
            .map(|s| s.id)
            .collect();
        for id in ids {
            adapt_with_styles(page, id, &after.styles)?;
        }
    }
    Ok(())
}

fn decoration(e: &Element, siblings: &[Element], base_width: f64) -> bool {
    fn visual_only(e: &Element) -> bool {
        e.text.is_empty()
            && matches!(
                e.kind,
                ElementKind::Box | ElementKind::Ellipse | ElementKind::Line | ElementKind::Group
            )
            && e.children.iter().all(visual_only)
    }
    if !visual_only(e) {
        return false;
    }
    e.rect.width >= base_width * 0.8
        || matches!(
            e.kind,
            ElementKind::Ellipse | ElementKind::Line | ElementKind::Group
        )
        || siblings.iter().any(|s| {
            s.id != e.id
                && s.visible
                && s.rect.x >= e.rect.x
                && s.rect.y >= e.rect.y
                && s.rect.x + s.rect.width <= e.rect.x + e.rect.width
                && s.rect.y + s.rect.height <= e.rect.y + e.rect.height
        })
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
        // Display text is capped by the viewport too, not only by its own box: a headline
        // built from one box per letter keeps each box's width but not its desktop size.
        let display_cap = (measure.viewport() * 0.16).max(minimum);
        style.text_style.size = (original * ratio).max(minimum).min(display_cap.max(14.0));
        // Shrink only as far as the longest word needs to fit the box; never below 14 px.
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

fn children(
    elements: &mut [Element],
    id: Uuid,
    base_width: f64,
    width: f64,
    layout: &ElementLayout,
    measure: &mut crate::text_layout::ResponsiveTextMeasure,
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
    // Coincident copies of the same text are decorative shadow/glitch layers. Keep the
    // frontmost copy at narrow sizes rather than turning a single heading into repeated text.
    let duplicates: Vec<_> = elements
        .iter()
        .enumerate()
        .map(|(i, e)| {
            !e.text.is_empty()
                && elements[i + 1..].iter().any(|s| {
                    e.text == s.text
                        && (e.rect.x - s.rect.x).abs() < e.rect.width * 0.1
                        && (e.rect.y - s.rect.y).abs() < e.rect.height * 0.1
                })
        })
        .collect();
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
    let decor: Vec<_> = elements
        .iter()
        .map(|e| decoration(e, elements, base_width))
        .collect();
    let mut indices: Vec<_> = (0..elements.len())
        .filter(|&i| !decor[i] && !duplicates[i] && elements[i].visible)
        .collect();
    indices.sort_by(|&a, &b| {
        elements[a]
            .rect
            .y
            .total_cmp(&elements[b].rect.y)
            .then(elements[a].rect.x.total_cmp(&elements[b].rect.x))
    });
    // Use the containing design's content insets, including inside small cards. A
    // wrap starts at this inset, never at an unrelated global gutter or at x=0.
    let left = indices
        .iter()
        .map(|&i| elements[i].rect.x)
        .fold(base_width, f64::min)
        .max(0.0);
    let right = indices
        .iter()
        .map(|&i| base_width - elements[i].rect.x - elements[i].rect.width)
        .fold(base_width, f64::min)
        .max(0.0);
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
        row.sort_by(|&a, &b| {
            elements[a]
                .rect
                .x
                .total_cmp(&elements[b].rect.x)
                .then(elements[a].rect.y.total_cmp(&elements[b].rect.y))
        });
        let y = top * ratio + offset;
        // A label row immediately followed by a matching input row is a run
        // of fields. Wrap each label/input pair together without changing the tree.
        let controls: Vec<_> = row
            .iter()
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
            .collect();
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
        // Repeated containers get equal cells, rather than a ragged sequence of
        // natural widths. Stat tiles keep a smaller minimum than content cards.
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
        // Overlapping desktop text boxes (a price and its suffix, for example)
        // can share a line when their distinct left edges leave enough space.
        let mut widths: Vec<_> = row
            .iter()
            .enumerate()
            .map(|(column, &i)| {
                let e = &elements[i];
                let mut w = e.rect.width.min(available);
                for (art, is_decor) in elements.iter().zip(&decor) {
                    if *is_decor
                        && !art.children.is_empty()
                        && matches!(e.kind, ElementKind::Text)
                        && e.rect.x + e.rect.width <= art.rect.x
                        && e.rect.y < art.rect.y + art.rect.height
                        && art.rect.y < e.rect.y + e.rect.height
                    {
                        w = w.min(
                            (art.rect.x * ratio - (e.rect.x * ratio).max(gutter) - 8.0).max(40.0),
                        );
                    }
                }
                // Short text in a shared row (a price and its "/ MO", an icon label) packs at
                // the width its words need, so a wide desktop text box does not push its
                // neighbour across the line.
                let short = |e: &Element| {
                    matches!(e.kind, ElementKind::Text)
                        && e.children.is_empty()
                        && e.text.chars().count() <= 24
                };
                // Pasted copies sit almost on top of each other; they keep their own box
                // instead of packing as two distinct labels on one line.
                let coincident = |a: &Element, b: &Element| {
                    a.text == b.text
                        && (b.rect.x - a.rect.x).abs() < a.rect.width.max(1.0) * 0.5
                };
                // Only text that sits together at the base size packs together: touching or
                // overlapping boxes. A label and an icon pushed to the far edge stay apart.
                let paired = row.len() >= 2
                    && row.iter().all(|&i| short(&elements[i]))
                    && row.windows(2).all(|pair| {
                        let (a, b) = (&elements[pair[0]], &elements[pair[1]]);
                        !coincident(a, b) && b.rect.x - (a.rect.x + a.rect.width) <= 24.0
                    });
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
                    // A cap only helps when the next left edge leaves a usable box. Near-
                    // coincident layers (pasted copies) would otherwise collapse to a strip.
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
        // A header that cannot fit on one line keeps its nav links together on a line of
        // their own, after the logo and call to action, instead of splitting them.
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
            // Header text (logo, links) packs at the width its words need at its final size.
            for (column, &i) in row.iter().enumerate() {
                let e = &elements[i];
                // Filled links are buttons: they keep their designed padding.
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
            // Content centred in its parent stays centred (stat digits, centred headings).
            // Left-aligned text in an evenly inset box is not centred content.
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
    let foreground: Vec<_> = elements
        .iter()
        .enumerate()
        .filter(|(i, _)| !decor[*i] && !duplicates[*i])
        .map(|(_, e)| (e.rect, effective(e, id)))
        .collect();
    // Readable content: text-bearing foreground boxes. Art that stayed clear of one at the
    // base size must stay clear of it here too.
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
            // Keep art beside content that it did not cover at desktop. Text can
            // gain readable width, so simply scaling the art's x would cross it.
            for (base, adapted) in &foreground {
                if base.x + base.width <= e.rect.x
                    && adapted.y < y + height
                    && y < adapted.y + adapted.height
                {
                    // Leave a motion gutter for small decorative translations.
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
                // No clear room left beside the text at this size: drop the ornament here.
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
    (bottom + gutter).max(1.0)
}
