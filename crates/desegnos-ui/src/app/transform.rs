use super::*;

pub(super) fn contains(element: &Element, id: Uuid) -> bool {
    element
        .children
        .iter()
        .any(|child| child.id == id || contains(child, id))
}

// Copy the resolved appearance, without retaining per-size patches or linked IDs.
// These IDs live for the entire gesture so preview and committed layers agree.
pub(super) fn renew_copy(element: &mut Element) {
    element.id = Uuid::new_v4();
    element.overrides.clear();
    element.link = None;
    for child in &mut element.children {
        renew_copy(child);
    }
}

pub(super) fn copied_hits(hits: &[Hit]) -> Vec<Hit> {
    hits.iter()
        .filter(|hit| {
            hit.editable
                && !hits.iter().any(|other| {
                    other.page == hit.page
                        && other.size == hit.size
                        && contains(&other.element, hit.element.id)
                })
        })
        .map(|hit| {
            let mut copy = hit.clone();
            renew_copy(&mut copy.element);
            copy
        })
        .collect()
}

pub(super) fn aligned(
    bounds: Rect,
    delta: (f64, f64),
    targets: &[Rect],
    tolerance: f64,
    locked: (bool, bool),
) -> ((f64, f64), [Option<f64>; 2]) {
    let mut delta = [delta.0, delta.1];
    let mut guides = [None, None];
    for axis in 0..2 {
        if [locked.0, locked.1][axis] {
            continue;
        }
        let (start, length) = if axis == 0 {
            (bounds.x, bounds.width)
        } else {
            (bounds.y, bounds.height)
        };
        let moving = [
            start + delta[axis],
            start + length / 2. + delta[axis],
            start + length + delta[axis],
        ];
        let mut closest = tolerance;
        let mut correction = 0.;
        for target in targets {
            let (start, length) = if axis == 0 {
                (target.x, target.width)
            } else {
                (target.y, target.height)
            };
            for coordinate in [start, start + length / 2., start + length] {
                for moving in moving {
                    let difference = coordinate - moving;
                    if difference.abs() < closest {
                        closest = difference.abs();
                        correction = difference;
                        guides[axis] = Some(coordinate);
                    }
                }
            }
        }
        delta[axis] += correction;
    }
    ((delta[0], delta[1]), guides)
}

/// The rectangle an alignment edge asks for, relative to a target box.
pub(super) fn aligned_rect(rect: Rect, bounds: Rect, operation: &str) -> Rect {
    let mut rect = rect;
    match operation {
        "alignLeft" => rect.x = bounds.x,
        "alignCentre" => rect.x = bounds.x + (bounds.width - rect.width) / 2.,
        "alignRight" => rect.x = bounds.x + bounds.width - rect.width,
        "alignTop" => rect.y = bounds.y,
        "alignMiddle" => rect.y = bounds.y + (bounds.height - rect.height) / 2.,
        "alignBottom" => rect.y = bounds.y + bounds.height - rect.height,
        _ => {}
    }
    rect
}

/// Equal edge-to-edge gaps for the rectangles between the two outermost ones.
pub(super) fn distributed(rects: &[Rect], horizontal: bool) -> Vec<(usize, Rect)> {
    if rects.len() < 3 {
        return vec![];
    }
    let mut order = (0..rects.len()).collect::<Vec<_>>();
    order.sort_by(|a, b| {
        let (a, b) = (rects[*a], rects[*b]);
        if horizontal {
            a.x.total_cmp(&b.x)
        } else {
            a.y.total_cmp(&b.y)
        }
    });
    let first = rects[order[0]];
    let last = rects[order[rects.len() - 1]];
    let (start, end, length) = if horizontal {
        (
            first.x,
            last.x + last.width,
            rects.iter().map(|rect| rect.width).sum::<f64>(),
        )
    } else {
        (
            first.y,
            last.y + last.height,
            rects.iter().map(|rect| rect.height).sum::<f64>(),
        )
    };
    let gap = (end - start - length) / (rects.len() - 1) as f64;
    let mut cursor = if horizontal {
        first.x + first.width + gap
    } else {
        first.y + first.height + gap
    };
    let mut moved = vec![];
    for index in &order[1..order.len() - 1] {
        let rect = rects[*index];
        let target = if horizontal {
            Rect {
                x: cursor,
                ..rect
            }
        } else {
            Rect {
                y: cursor,
                ..rect
            }
        };
        if horizontal {
            cursor += rect.width + gap;
        } else {
            cursor += rect.height + gap;
        }
        moved.push((*index, target));
    }
    moved
}

pub(super) fn bounds(hits: &[Hit]) -> Option<Rect> {
    bounds_rects(hits.iter().map(|hit| hit.rect))
}
pub(super) fn bounds_rects(rects: impl IntoIterator<Item = Rect>) -> Option<Rect> {
    let mut rects = rects.into_iter();
    let mut rect = rects.next()?;
    for next in rects {
        let right = (rect.x + rect.width).max(next.x + next.width);
        let bottom = (rect.y + rect.height).max(next.y + next.height);
        rect.x = rect.x.min(next.x);
        rect.y = rect.y.min(next.y);
        rect.width = right - rect.x;
        rect.height = bottom - rect.y;
    }
    Some(rect)
}
pub(super) fn resized(
    before: Rect,
    corner: (i8, i8),
    delta: (f64, f64),
    ratio: bool,
    center: bool,
) -> Rect {
    let (hx, hy) = corner;
    let (dx, dy) = delta;
    let mut width = (before.width + if hx < 0 { -dx } else { dx }).max(1.);
    let mut height = (before.height + if hy < 0 { -dy } else { dy }).max(1.);
    if ratio && before.width > 0. && before.height > 0. {
        let aspect = before.width / before.height;
        if width / aspect >= height {
            height = width / aspect;
        } else {
            width = height * aspect;
        }
    }
    let x = if center {
        before.x + (before.width - width) / 2.
    } else if hx < 0 {
        before.x + before.width - width
    } else {
        before.x
    };
    let y = if center {
        before.y + (before.height - height) / 2.
    } else if hy < 0 {
        before.y + before.height - height
    } else {
        before.y
    };
    Rect {
        x,
        y,
        width,
        height,
    }
}
pub(super) fn drawn(drag: &Drag) -> Rect {
    let [x, y, z] = drag.camera;
    let (sx, sy) = (
        (f64::from(drag.start.x) - x) / z,
        (f64::from(drag.start.y) - y) / z,
    );
    let (mut dx, mut dy) = (drag.dx / z, drag.dy / z);
    if drag.modifiers.shift {
        if matches!(drag.item, Some(DragItem::Draw("line"))) {
            let step = std::f64::consts::PI / 12.;
            let angle = (dy.atan2(dx) / step).round() * step;
            let length = dx.hypot(dy);
            dx = angle.cos() * length;
            dy = angle.sin() * length;
        } else {
            let side = dx.abs().max(dy.abs());
            dx = if dx < 0. { -side } else { side };
            dy = if dy < 0. { -side } else { side };
        }
    }
    if drag.modifiers.alt {
        Rect {
            x: sx - dx.abs(),
            y: sy - dy.abs(),
            width: (dx.abs() * 2.).max(1.),
            height: (dy.abs() * 2.).max(1.),
        }
    } else {
        Rect {
            x: sx + dx.min(0.),
            y: sy + dy.min(0.),
            width: dx.abs().max(1.),
            height: dy.abs().max(1.),
        }
    }
}

pub(super) fn drawn_line(drag: &Drag) -> (Rect, f64) {
    let [x, y, z] = drag.camera;
    let (sx, sy) = (
        (f64::from(drag.start.x) - x) / z,
        (f64::from(drag.start.y) - y) / z,
    );
    let (dx, dy) = (drag.dx / z, drag.dy / z);
    let length = dx.hypot(dy).max(1.);
    let mut angle = dy.atan2(dx);
    if drag.modifiers.shift {
        let step = std::f64::consts::PI / 12.;
        angle = (angle / step).round() * step;
    }
    let (ex, ey) = (sx + angle.cos() * length, sy + angle.sin() * length);
    (
        Rect {
            x: (sx + ex) / 2. - length / 2.,
            y: (sy + ey) / 2.,
            width: length,
            height: 0.,
        },
        angle.to_degrees(),
    )
}

#[cfg(test)]
mod tests {
    use super::{aligned, aligned_rect, distributed, renew_copy, resized};
    use desegnos_core::Rect;
    #[test]
    fn guides_snap_the_whole_selection_and_respect_locked_axes() {
        let bounds = Rect {
            x: 10.,
            y: 20.,
            width: 100.,
            height: 80.,
        };
        let target = Rect {
            x: 200.,
            y: 200.,
            width: 40.,
            height: 40.,
        };
        let (delta, guides) = aligned(bounds, (87., 102.), &[target], 6., (false, false));
        assert_eq!(delta, (90., 100.));
        assert_eq!(guides, [Some(200.), Some(200.)]);
        let (delta, guides) = aligned(bounds, (87., 102.), &[target], 6., (false, true));
        assert_eq!(delta, (90., 102.));
        assert_eq!(guides, [Some(200.), None]);
        assert_eq!(
            aligned(bounds, (70., 80.), &[target], 6., (false, false)),
            ((70., 80.), [None, None])
        );
    }

    #[test]
    fn alignment_edges_place_every_rectangle_inside_the_same_box() {
        let bounds = Rect {
            x: 10.,
            y: 20.,
            width: 100.,
            height: 80.,
        };
        let rect = Rect {
            x: 40.,
            y: 50.,
            width: 20.,
            height: 10.,
        };
        assert_eq!(aligned_rect(rect, bounds, "alignLeft").x, 10.);
        assert_eq!(aligned_rect(rect, bounds, "alignCentre").x, 50.);
        assert_eq!(aligned_rect(rect, bounds, "alignRight").x, 90.);
        assert_eq!(aligned_rect(rect, bounds, "alignTop").y, 20.);
        assert_eq!(aligned_rect(rect, bounds, "alignMiddle").y, 55.);
        assert_eq!(aligned_rect(rect, bounds, "alignBottom").y, 90.);
        assert_eq!(aligned_rect(rect, bounds, "unknown"), rect);
    }

    #[test]
    fn distribution_keeps_the_outer_items_and_equalises_the_gaps() {
        let rects = [
            Rect {
                x: 0.,
                y: 0.,
                width: 10.,
                height: 10.,
            },
            Rect {
                x: 20.,
                y: 0.,
                width: 10.,
                height: 10.,
            },
            Rect {
                x: 100.,
                y: 0.,
                width: 10.,
                height: 10.,
            },
        ];
        assert_eq!(distributed(&rects, true), vec![(1, Rect { x: 50., ..rects[1] })]);
        assert_eq!(distributed(&rects[..2], true), vec![]);
    }

    #[test]
    fn gesture_copies_have_distinct_tree_ids_and_keep_the_resolved_content() {
        use desegnos_core::{ElementKind, empty_element};
        let mut element = empty_element(
            ElementKind::Group,
            Rect {
                x: 0.,
                y: 0.,
                width: 100.,
                height: 100.,
            },
        );
        element
            .children
            .push(empty_element(ElementKind::Text, element.rect));
        element.children[0].text = "Kept text".into();
        let source = element.clone();
        renew_copy(&mut element);
        assert_ne!(element.id, source.id);
        assert_ne!(element.children[0].id, source.children[0].id);
        assert_eq!(element.children[0].text, "Kept text");
        assert_eq!(element.rect, source.rect);
    }
    #[test]
    fn resizing_preserves_the_opposite_corner_or_the_centre() {
        let before = Rect {
            x: 10.,
            y: 20.,
            width: 200.,
            height: 100.,
        };
        let free = resized(before, (-1, -1), (20., 10.), false, false);
        assert_eq!(
            (free.x, free.y, free.width, free.height),
            (30., 30., 180., 90.)
        );
        let ratio = resized(before, (1, 1), (20., 80.), true, false);
        assert_eq!((ratio.width, ratio.height), (360., 180.));
        let centre = resized(before, (1, 1), (20., 10.), true, true);
        assert_eq!(
            (centre.x + centre.width / 2., centre.y + centre.height / 2.),
            (110., 70.)
        );
    }
}
