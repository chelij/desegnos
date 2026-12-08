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
    guide_lines: &[(usize, f64)],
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
        let magnetic = targets
            .iter()
            .flat_map(|target| {
                let (start, length) = if axis == 0 {
                    (target.x, target.width)
                } else {
                    (target.y, target.height)
                };
                [start, start + length / 2., start + length]
            })
            .chain(
                guide_lines
                    .iter()
                    .filter(|(guide_axis, _)| *guide_axis == axis)
                    .map(|&(_, position)| position),
            );
        for coordinate in magnetic {
            for moving in moving {
                let difference = coordinate - moving;
                if difference.abs() < closest {
                    closest = difference.abs();
                    correction = difference;
                    guides[axis] = Some(coordinate);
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
            Rect { x: cursor, ..rect }
        } else {
            Rect { y: cursor, ..rect }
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
    let mut width = if hx == 0 {
        before.width
    } else {
        (before.width + if hx < 0 { -dx } else { dx }).max(1.)
    };
    let mut height = if hy == 0 {
        before.height
    } else {
        (before.height + if hy < 0 { -dy } else { dy }).max(1.)
    };
    if ratio && before.width > 0. && before.height > 0. {
        let aspect = before.width / before.height;
        let width_drives = if hy == 0 {
            true
        } else if hx == 0 {
            false
        } else {
            width / aspect >= height
        };
        if width_drives {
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
/// A Hug width is the text's own measurement, so the core re-measures it after every edit and a
/// resize could never hold one. A layer the pointer gives a different width to keeps that width
/// as an authored one instead, as a drawn text box does, so a narrower drag saves the width it
/// was dragged to rather than the measured text; height always keeps hugging its lines, and a
/// Fill width stays filled. Every other layer keeps the sizing it had.
pub(super) fn resized_layer(hit: &Hit, rect: Rect, all_sizes: bool) -> ElementPatch {
    let width = &hit.element.style.sizing.width;
    let takes_width = hit.element.kind == ElementKind::Text
        && *width != desegnos_core::SizingMode::Fill
        && *width != desegnos_core::SizingMode::Fixed
        && rect.width != hit.element.rect.width;
    let style = if takes_width {
        let mut style = hit.element.style.clone();
        style.sizing.width = desegnos_core::SizingMode::Fixed;
        Some(style)
    } else {
        None
    };
    ElementPatch {
        id: hit.element.id,
        rect: Some(rect),
        style,
        size_id: Some(hit.size),
        all_sizes,
        ..Default::default()
    }
}

impl AppView {
    /// A draw gesture's press and pointer points, in world space and snapped to the grid, as the
    /// reference tool's drawing does; only an element draw leaves Alt unsnapped.
    fn draw_points(&self, drag: &Drag) -> ((f64, f64), (f64, f64)) {
        let [x, y, z] = drag.camera;
        let start = (
            (f64::from(drag.start.x) - x) / z,
            (f64::from(drag.start.y) - y) / z,
        );
        let end = (start.0 + drag.dx / z, start.1 + drag.dy / z);
        // Alt makes elements centre on the press point, which snapped points would fight; a
        // boundary keeps the grid and takes its centre from the snapped press point instead.
        if drag.modifiers.alt
            && matches!(
                drag.item,
                Some(DragItem::Draw("rectangle" | "text" | "ellipse" | "line"))
            )
        {
            return (start, end);
        }
        let size = self.boundary_at(start.0, start.1).map(|(_, size)| size.id);
        (self.snap_point(start, size), self.snap_point(end, size))
    }
    /// The rectangle a draw gesture asks for, from its snapped points.
    pub(super) fn drawn(&self, drag: &Drag) -> Rect {
        let (start, end) = self.draw_points(drag);
        let (sx, sy) = start;
        let (mut dx, mut dy) = (end.0 - start.0, end.1 - start.1);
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
    /// A page boundary being drawn, aligned to the edges of the other boundaries within the
    /// reference threshold before its grid-snapped fallback, as React's boundary tool does.
    pub(super) fn boundary_draw_rect(&self, drag: &Drag) -> Rect {
        let rect = self.drawn(drag);
        let (start, end) = self.draw_points(drag);
        let boundaries = if drag.modifiers.control || drag.modifiers.platform {
            vec![]
        } else {
            super::boundary_layout::boundary_rects(self.session.project())
        };
        super::boundary_layout::snap_boundary_rect(
            rect,
            &boundaries,
            6. / drag.camera[2],
            super::boundary_layout::BoundarySnap {
                exclude: None,
                fallback: rect,
                corner: Some((end.0 >= start.0, end.1 >= start.1)),
                from_centre: drag.modifiers.alt,
            },
        )
    }
    pub(super) fn drawn_line(&self, drag: &Drag) -> (Rect, f64) {
        let (start, end) = self.draw_points(drag);
        let (sx, sy) = start;
        let (dx, dy) = (end.0 - start.0, end.1 - start.1);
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
}

#[cfg(test)]
mod tests {
    use super::{aligned, aligned_rect, distributed, renew_copy, resized, resized_layer};
    use desegnos_core::{ElementKind, Rect, SizingMode, empty_element};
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
        let (delta, guides) = aligned(bounds, (87., 102.), &[target], &[], 6., (false, false));
        assert_eq!(delta, (90., 100.));
        assert_eq!(guides, [Some(200.), Some(200.)]);
        let (delta, guides) = aligned(bounds, (87., 102.), &[target], &[], 6., (false, true));
        assert_eq!(delta, (90., 102.));
        assert_eq!(guides, [Some(200.), None]);
        assert_eq!(
            aligned(bounds, (70., 80.), &[target], &[], 6., (false, false)),
            ((70., 80.), [None, None])
        );
    }

    #[test]
    fn a_resize_edge_snaps_to_a_ruler_guide_only_on_its_moving_axis() {
        let handle = Rect {
            x: 20.,
            y: 60.,
            width: 0.,
            height: 0.,
        };
        assert_eq!(
            aligned(
                handle,
                (17., 9.),
                &[],
                &[(0, 41.), (1, 70.)],
                5.,
                (false, true)
            ),
            ((21., 9.), [Some(41.), None]),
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
        assert_eq!(
            distributed(&rects, true),
            vec![(1, Rect { x: 50., ..rects[1] })]
        );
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
    #[test]
    fn a_resize_gives_hug_text_an_authored_width_and_leaves_other_layers_alone() {
        let mut text = empty_element(
            ElementKind::Text,
            Rect {
                x: 20.,
                y: 30.,
                width: 120.,
                height: 24.,
            },
        );
        text.style.sizing.width = SizingMode::Fit;
        text.style.sizing.height = SizingMode::Fit;
        let hit = |element: desegnos_core::Element| super::Hit {
            page: uuid::Uuid::nil(),
            size: uuid::Uuid::nil(),
            element,
            rect: Rect {
                x: 20.,
                y: 30.,
                width: 120.,
                height: 24.,
            },
            parent: None,
            index: 0,
            painted: true,
            editable: true,
        };
        let wider = Rect {
            width: 240.,
            ..text.rect
        };
        let patch = resized_layer(&hit(text.clone()), wider, false);
        let style = patch.style.expect("hug text keeps the width it was given");
        assert_eq!(style.sizing.width, SizingMode::Fixed);
        assert_eq!(
            style.sizing.height,
            SizingMode::Fit,
            "height keeps hugging its lines"
        );
        assert_eq!(patch.rect, Some(wider));
        assert_eq!(patch.size_id, Some(uuid::Uuid::nil()));
        // Narrowing a text authors the width it was dragged to, so the core keeps it.
        let narrower = Rect {
            width: 60.,
            ..text.rect
        };
        let patch = resized_layer(&hit(text.clone()), narrower, false);
        assert_eq!(
            patch
                .style
                .expect("narrowing gives text the width it was dragged to")
                .sizing
                .width,
            SizingMode::Fixed
        );
        assert_eq!(patch.rect, Some(narrower));
        let mut authored = text.clone();
        authored.style.sizing.width = SizingMode::Fixed;
        let patch = resized_layer(&hit(authored.clone()), narrower, false);
        assert!(
            patch.style.is_none(),
            "narrowing an authored text keeps its width, so the dragged width is saved"
        );
        assert_eq!(patch.rect, Some(narrower));
        assert!(
            resized_layer(&hit(authored), wider, true).style.is_none(),
            "a wider authored text keeps the width it has"
        );
        // A pure move keeps the text hugging, and a box keeps the sizing it had.
        assert!(
            resized_layer(&hit(text.clone()), text.rect, false)
                .style
                .is_none()
        );
        let mut box_element = empty_element(ElementKind::Box, text.rect);
        box_element.style.sizing.width = SizingMode::Fit;
        assert!(
            resized_layer(&hit(box_element), wider, true)
                .style
                .is_none()
        );
    }
}
