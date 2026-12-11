use super::*;

pub(super) fn camera_world(camera: [f64; 3], point: Point<Pixels>) -> (f64, f64) {
    camera_world_xy(camera, f64::from(point.x), f64::from(point.y))
}

pub(super) fn camera_world_xy(camera: [f64; 3], x: f64, y: f64) -> (f64, f64) {
    ((x - camera[0]) / camera[2], (y - camera[1]) / camera[2])
}

pub(super) fn drag_world(drag: &Drag, point: Point<Pixels>) -> (f64, f64) {
    camera_world(drag.camera, point)
}

pub(super) fn request_point(camera: [f64; 3], point: Point<Pixels>) -> desegnos_core::RequestPoint {
    let (x, y) = camera_world(camera, point);
    desegnos_core::RequestPoint { x, y }
}

pub(super) fn contains(element: &Element, id: Uuid) -> bool {
    element
        .children
        .iter()
        .any(|child| child.id == id || contains(child, id))
}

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
            let mut cloned = (*hit.element).clone();
            renew_copy(&mut cloned);
            copy.element = ElementHandle::owned(cloned);
            copy
        })
        .collect()
}

pub(super) fn aligned(
    bounds: Rect,
    delta: (f64, f64),
    x_targets: &[f64],
    y_targets: &[f64],
    tolerance: f64,
    locked: (bool, bool),
) -> ((f64, f64), [Option<f64>; 2]) {
    let mut delta = [delta.0, delta.1];
    let mut guides = [None, None];
    let axes = [x_targets, y_targets];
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
        for &coordinate in axes[axis] {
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

pub(super) fn snapped_resize(
    after: Rect,
    corner: (i8, i8),
    x_targets: &[f64],
    y_targets: &[f64],
    tolerance: f64,
) -> (Rect, [Option<f64>; 2]) {
    let mut rect = after;
    let mut guides = [None, None];
    if corner.0 != 0 {
        let edge = if corner.0 < 0 {
            rect.x
        } else {
            rect.x + rect.width
        };
        let mut closest = tolerance;
        let mut snapped = None;
        for &coordinate in x_targets {
            let diff = (coordinate - edge).abs();
            if diff < closest {
                closest = diff;
                snapped = Some(coordinate);
            }
        }
        if let Some(coordinate) = snapped {
            if corner.0 < 0 {
                let right = rect.x + rect.width;
                rect.x = coordinate.min(right - 1.);
                rect.width = (right - rect.x).max(1.);
            } else {
                rect.width = (coordinate - rect.x).max(1.);
            }
            guides[0] = Some(coordinate);
        }
    }
    if corner.1 != 0 {
        let edge = if corner.1 < 0 {
            rect.y
        } else {
            rect.y + rect.height
        };
        let mut closest = tolerance;
        let mut snapped = None;
        for &coordinate in y_targets {
            let diff = (coordinate - edge).abs();
            if diff < closest {
                closest = diff;
                snapped = Some(coordinate);
            }
        }
        if let Some(coordinate) = snapped {
            if corner.1 < 0 {
                let bottom = rect.y + rect.height;
                rect.y = coordinate.min(bottom - 1.);
                rect.height = (bottom - rect.y).max(1.);
            } else {
                rect.height = (coordinate - rect.y).max(1.);
            }
            guides[1] = Some(coordinate);
        }
    }
    (rect, guides)
}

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
pub(super) fn resized_layer(hit: &Hit, rect: Rect, all_sizes: bool) -> ElementPatch {
    let width = &hit.element.style.sizing.width;
    let height = &hit.element.style.sizing.height;
    let takes_width = hit.element.kind == ElementKind::Text
        && *width != desegnos_core::SizingMode::Fill
        && *width != desegnos_core::SizingMode::Fixed
        && rect.width != hit.element.rect.width;
    let takes_height = hit.element.kind == ElementKind::Text
        && *height != desegnos_core::SizingMode::Fill
        && *height != desegnos_core::SizingMode::Fixed
        && rect.height != hit.element.rect.height;
    let style = if takes_width || takes_height {
        let mut style = hit.element.style.clone();
        if takes_width {
            style.sizing.width = desegnos_core::SizingMode::Fixed;
        }
        if takes_height {
            style.sizing.height = desegnos_core::SizingMode::Fixed;
        }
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
    fn draw_points(&self, drag: &Drag) -> ((f64, f64), (f64, f64)) {
        let [x, y, z] = drag.camera;
        let start = (
            (f64::from(drag.start.x) - x) / z,
            (f64::from(drag.start.y) - y) / z,
        );
        let end = (start.0 + drag.dx / z, start.1 + drag.dy / z);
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
    use super::{
        aligned, aligned_rect, copied_hits, distributed, renew_copy, resized, resized_layer,
        snapped_resize,
    };
    use desegnos_core::{ElementKind, Rect, SizingMode, empty_element};
    use std::sync::Arc;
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
        let tx = [target.x, target.x + target.width / 2., target.x + target.width];
        let ty = [target.y, target.y + target.height / 2., target.y + target.height];
        let (delta, guides) = aligned(bounds, (87., 102.), &tx, &ty, 6., (false, false));
        assert_eq!(delta, (90., 100.));
        assert_eq!(guides, [Some(200.), Some(200.)]);
        let (delta, guides) = aligned(bounds, (87., 102.), &tx, &ty, 6., (false, true));
        assert_eq!(delta, (90., 102.));
        assert_eq!(guides, [Some(200.), None]);
        assert_eq!(
            aligned(bounds, (70., 80.), &tx, &ty, 6., (false, false)),
            ((70., 80.), [None, None])
        );

        let logo = Rect {
            x: 120.,
            y: 100.,
            width: 400.,
            height: 80.,
        };
        let lx = [logo.x, logo.x + logo.width / 2., logo.x + logo.width];
        let ly = [logo.y, logo.y + logo.height / 2., logo.y + logo.height];
        let text_after = Rect {
            x: 123.,
            y: 200.,
            width: 394.,
            height: 40.,
        };
        let (snapped_left, g_left) = snapped_resize(text_after, (-1, 0), &lx, &ly, 6.);
        assert_eq!(snapped_left.x, 120.);
        assert_eq!(snapped_left.width, 397.);
        assert_eq!(g_left, [Some(120.), None]);

        let text_right = Rect {
            x: 120.,
            y: 200.,
            width: 397.,
            height: 40.,
        };
        let (snapped_right, g_right) = snapped_resize(text_right, (1, 0), &lx, &ly, 6.);
        assert_eq!(snapped_right.x, 120.);
        assert_eq!(snapped_right.width, 400.);
        assert_eq!(g_right, [Some(520.), None]);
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
            aligned(handle, (17., 9.), &[41.], &[70.], 5., (false, true)),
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
    fn copied_nested_group_keeps_the_shared_hit_and_child_geometry_intact() {
        let group_rect = Rect {
            x: 5.,
            y: 6.,
            width: 70.,
            height: 50.,
        };
        let child_rect = Rect {
            x: 8.,
            y: 9.,
            width: 30.,
            height: 20.,
        };
        let mut group = empty_element(ElementKind::Group, group_rect);
        let mut child = empty_element(ElementKind::Box, child_rect);
        child.children.push(empty_element(
            ElementKind::Text,
            Rect {
                x: 10.,
                y: 11.,
                width: 12.,
                height: 8.,
            },
        ));
        let child_id = child.id;
        let grandchild_id = child.children[0].id;
        group.children.push(child);
        let group_id = group.id;
        let forest = Arc::new(vec![group]);
        let hit = super::Hit {
            page: uuid::Uuid::nil(),
            size: uuid::Uuid::nil(),
            element: super::ElementHandle::shared(forest, &[0usize], group_id),
            rect: group_rect,
            parent: None,
            index: 0,
            painted: true,
            editable: true,
            visual: None,
        };
        let copy = copied_hits(std::slice::from_ref(&hit)).pop().unwrap();
        assert_ne!(copy.element.id, group_id);
        assert_eq!(copy.element.rect, group_rect);
        assert_eq!(copy.element.children[0].rect, child_rect);
        assert_ne!(copy.element.children[0].id, child_id);
        assert_ne!(copy.element.children[0].children[0].id, grandchild_id);
        assert_eq!(hit.element.id, group_id);
        assert_eq!(hit.element.rect, group_rect);
        assert_eq!(hit.element.children[0].id, child_id);
        assert_eq!(hit.element.children[0].rect, child_rect);
        assert_eq!(hit.element.children[0].children[0].id, grandchild_id);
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
            element: super::ElementHandle::owned(element),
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
            visual: None,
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
