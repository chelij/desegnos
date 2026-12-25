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
        let include_center = length > tolerance * 3.0;
        let mut closest = tolerance;
        let mut snapped_delta = None;
        for &coordinate in axes[axis] {
            for (index, edge_offset) in [0., length, length / 2.].into_iter().enumerate() {
                if index == 2 && !include_center {
                    continue;
                }
                let moving = start + edge_offset + delta[axis];
                let difference = coordinate - moving;
                if difference.abs() < closest {
                    closest = difference.abs();
                    snapped_delta = Some(coordinate - edge_offset - start);
                    guides[axis] = Some(coordinate);
                }
            }
        }
        if let Some(exact) = snapped_delta {
            delta[axis] = exact;
        }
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Redline {
    pub(super) from: (f64, f64),
    pub(super) to: (f64, f64),
    pub(super) distance: f64,
    pub(super) horizontal: bool,
    pub(super) guide: Option<((f64, f64), (f64, f64))>,
}

fn rect_contains_rect(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x - 1e-6
        && inner.y >= outer.y - 1e-6
        && inner.x + inner.width <= outer.x + outer.width + 1e-6
        && inner.y + inner.height <= outer.y + outer.height + 1e-6
}

fn nested_redlines(inner: Rect, outer: Rect) -> Vec<Redline> {
    let mut lines = Vec::with_capacity(4);
    let cx = inner.x + inner.width / 2.;
    let cy = inner.y + inner.height / 2.;
    let left = inner.x - outer.x;
    if left > 0.5 {
        lines.push(Redline {
            from: (outer.x, cy),
            to: (inner.x, cy),
            distance: left,
            horizontal: true,
            guide: None,
        });
    }
    let right = (outer.x + outer.width) - (inner.x + inner.width);
    if right > 0.5 {
        lines.push(Redline {
            from: (inner.x + inner.width, cy),
            to: (outer.x + outer.width, cy),
            distance: right,
            horizontal: true,
            guide: None,
        });
    }
    let top = inner.y - outer.y;
    if top > 0.5 {
        lines.push(Redline {
            from: (cx, outer.y),
            to: (cx, inner.y),
            distance: top,
            horizontal: false,
            guide: None,
        });
    }
    let bottom = (outer.y + outer.height) - (inner.y + inner.height);
    if bottom > 0.5 {
        lines.push(Redline {
            from: (cx, inner.y + inner.height),
            to: (cx, outer.y + outer.height),
            distance: bottom,
            horizontal: false,
            guide: None,
        });
    }
    lines
}

pub(super) fn redlines_between(source: Rect, target: Rect) -> Vec<Redline> {
    if (source.x - target.x).abs() < 1e-6
        && (source.y - target.y).abs() < 1e-6
        && (source.width - target.width).abs() < 1e-6
        && (source.height - target.height).abs() < 1e-6
    {
        return vec![];
    }
    if rect_contains_rect(target, source) {
        return nested_redlines(source, target);
    }
    if rect_contains_rect(source, target) {
        return nested_redlines(target, source);
    }
    let (s_left, s_right) = (source.x, source.x + source.width);
    let (s_top, s_bottom) = (source.y, source.y + source.height);
    let (t_left, t_right) = (target.x, target.x + target.width);
    let (t_top, t_bottom) = (target.y, target.y + target.height);
    let (s_cx, s_cy) = ((s_left + s_right) / 2., (s_top + s_bottom) / 2.);
    let mut lines = Vec::new();

    let y_lo = s_top.max(t_top);
    let y_hi = s_bottom.min(t_bottom);
    let h_y = if y_hi > y_lo { (y_lo + y_hi) / 2. } else { s_cy };
    let h_guide = |tx: f64| -> Option<((f64, f64), (f64, f64))> {
        if h_y < t_top {
            Some(((tx, h_y), (tx, t_top)))
        } else if h_y > t_bottom {
            Some(((tx, t_bottom), (tx, h_y)))
        } else {
            None
        }
    };
    let h_disjoint = if s_right < t_left - 0.5 {
        lines.push(Redline {
            from: (s_right, h_y),
            to: (t_left, h_y),
            distance: t_left - s_right,
            horizontal: true,
            guide: h_guide(t_left),
        });
        true
    } else if t_right < s_left - 0.5 {
        lines.push(Redline {
            from: (t_right, h_y),
            to: (s_left, h_y),
            distance: s_left - t_right,
            horizontal: true,
            guide: h_guide(t_right),
        });
        true
    } else {
        false
    };

    let x_lo = s_left.max(t_left);
    let x_hi = s_right.min(t_right);
    let v_x = if x_hi > x_lo { (x_lo + x_hi) / 2. } else { s_cx };
    let v_guide = |ty: f64| -> Option<((f64, f64), (f64, f64))> {
        if v_x < t_left {
            Some(((v_x, ty), (t_left, ty)))
        } else if v_x > t_right {
            Some(((t_right, ty), (v_x, ty)))
        } else {
            None
        }
    };
    let v_disjoint = if s_bottom < t_top - 0.5 {
        lines.push(Redline {
            from: (v_x, s_bottom),
            to: (v_x, t_top),
            distance: t_top - s_bottom,
            horizontal: false,
            guide: v_guide(t_top),
        });
        true
    } else if t_bottom < s_top - 0.5 {
        lines.push(Redline {
            from: (v_x, t_bottom),
            to: (v_x, s_top),
            distance: s_top - t_bottom,
            horizontal: false,
            guide: v_guide(t_bottom),
        });
        true
    } else {
        false
    };

    if !h_disjoint && !v_disjoint {
        let left_delta = (s_left - t_left).abs();
        if left_delta > 0.5 {
            lines.push(Redline {
                from: (s_left.min(t_left), s_cy),
                to: (s_left.max(t_left), s_cy),
                distance: left_delta,
                horizontal: true,
                guide: None,
            });
        }
        let top_delta = (s_top - t_top).abs();
        if top_delta > 0.5 {
            lines.push(Redline {
                from: (s_cx, s_top.min(t_top)),
                to: (s_cx, s_top.max(t_top)),
                distance: top_delta,
                horizontal: false,
                guide: None,
            });
        }
    }
    lines
}

pub(super) fn pointer_angle_degrees(pivot: (f64, f64), point: (f64, f64)) -> f64 {
    (point.1 - pivot.1).atan2(point.0 - pivot.0).to_degrees()
}

pub(super) fn snapped_rotation_degrees(base: f64, delta: f64, snap: bool) -> f64 {
    let raw = base + delta;
    let angle = if snap {
        (raw / 15.).round() * 15.
    } else {
        (raw * 10.).round() / 10.
    };
    let mut wrapped = ((angle % 360.) + 360.) % 360.;
    if wrapped > 180. {
        wrapped -= 360.;
    }
    let rounded = (wrapped * 100.).round() / 100.;
    if rounded == 0. { 0. } else { rounded }
}

pub(super) fn matched_size_rects(
    rects: &[Rect],
    reference_index: usize,
    match_width: bool,
) -> Vec<(usize, Rect)> {
    if rects.len() < 2 || reference_index >= rects.len() {
        return vec![];
    }
    let target = if match_width {
        rects[reference_index].width
    } else {
        rects[reference_index].height
    }
    .max(1.);
    rects
        .iter()
        .copied()
        .enumerate()
        .filter_map(|(index, rect)| {
            let next = if match_width {
                Rect { width: target, ..rect }
            } else {
                Rect { height: target, ..rect }
            };
            ((next.width - rect.width).abs() > 1e-6 || (next.height - rect.height).abs() > 1e-6)
                .then_some((index, next))
        })
        .collect()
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
pub(super) fn resize_keeps_ratio(
    (hx, hy): (i8, i8),
    locked: bool,
    shift: bool,
    multiple: bool,
    picture: bool,
) -> bool {
    locked || if multiple {
        // Corners still scale the selection uniformly by default, but an
        // unlocked side is deliberately a one-axis resize.
        shift || (hx != 0 && hy != 0)
    } else {
        shift ^ picture
    }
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
    let scale = if center { 2. } else { 1. };
    let mut width = if hx == 0 {
        before.width
    } else {
        (before.width + scale * if hx < 0 { -dx } else { dx }).max(1.)
    };
    let mut height = if hy == 0 {
        before.height
    } else {
        (before.height + scale * if hy < 0 { -dy } else { dy }).max(1.)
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
pub(super) fn resized_layer(hit: &Hit, rect: Rect) -> ElementPatch {
    let sizing = &hit.element.style.sizing;
    let width_changed = rect.width != hit.element.rect.width;
    let height_changed = rect.height != hit.element.rect.height;
    let takes_text_width = hit.element.kind == ElementKind::Text
        && sizing.width != desegnos_core::SizingMode::Fill
        && (sizing.width != desegnos_core::SizingMode::Fixed || !sizing.fixed_text_width)
        && width_changed;
    let takes_text_height = hit.element.kind == ElementKind::Text
        && sizing.height != desegnos_core::SizingMode::Fill
        && (sizing.height != desegnos_core::SizingMode::Fixed || !sizing.fixed_text_height)
        && height_changed;
    let fixes_fit_width = hit.element.kind != ElementKind::Text
        && sizing.width == desegnos_core::SizingMode::Fit
        && width_changed;
    let fixes_fit_height = hit.element.kind != ElementKind::Text
        && sizing.height == desegnos_core::SizingMode::Fit
        && height_changed;
    let style = if takes_text_width || takes_text_height || fixes_fit_width || fixes_fit_height {
        let mut style = hit.element.style.clone();
        if takes_text_width || takes_text_height {
            style.sizing.fix_text_dimensions(takes_text_width, takes_text_height);
        }
        if fixes_fit_width {
            style.sizing.width = desegnos_core::SizingMode::Fixed;
        }
        if fixes_fit_height {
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
        ..Default::default()
    }
}

pub(super) fn parametric_draw_intent(kind:desegnos_core::ParametricKind,rect:Rect,drag:&Drag,click:bool)->desegnos_core::ParametricShape{
    let mut intent=desegnos_core::ParametricShape::new(kind,rect.width,rect.height);
    if drag.modifiers.shift&&!click{
        intent.rotation=((drag.dy.atan2(drag.dx).to_degrees()-45.)/15.).round()*15.;
    }
    intent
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
            ) || (drag.modifiers.alt && matches!(drag.item,Some(DragItem::Draw("insert")))
                && self.cache.get("insert-kind").and_then(Value::as_str).is_some_and(|kind|matches!(kind,"polygon"|"star")))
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
        let (x_guides, y_guides) = if drag.modifiers.control
            || drag.modifiers.platform
            || !self.session.project().grid_settings.snap
        {
            (vec![], vec![])
        } else {
            self.ruler_guide_targets()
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
                x_guides: &x_guides,
                y_guides: &y_guides,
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

pub(super) const CORNER_RADIUS_MIN_SCREEN_SIZE: f64 = 48.0;
pub(super) const CORNER_RADIUS_DOT_INSET: f64 = 14.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CornerRadiusHandle {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

impl CornerRadiusHandle {
    pub(super) const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomRight,
        Self::BottomLeft,
    ];

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::TopLeft => "tl",
            Self::TopRight => "tr",
            Self::BottomRight => "br",
            Self::BottomLeft => "bl",
        }
    }

    pub(super) fn from_str(value: &str) -> Option<Self> {
        match value {
            "tl" => Some(Self::TopLeft),
            "tr" => Some(Self::TopRight),
            "br" => Some(Self::BottomRight),
            "bl" => Some(Self::BottomLeft),
            _ => None,
        }
    }

    pub(super) const fn inward_sign(self) -> (f64, f64) {
        match self {
            Self::TopLeft => (1.0, 1.0),
            Self::TopRight => (-1.0, 1.0),
            Self::BottomRight => (-1.0, -1.0),
            Self::BottomLeft => (1.0, -1.0),
        }
    }

    pub(super) fn value(self, radii: desegnos_core::CornerRadii) -> f64 {
        match self {
            Self::TopLeft => radii.top_left,
            Self::TopRight => radii.top_right,
            Self::BottomRight => radii.bottom_right,
            Self::BottomLeft => radii.bottom_left,
        }
    }
}

pub(super) fn supports_corner_radius_handles(kind: &ElementKind) -> bool {
    matches!(kind, ElementKind::Box | ElementKind::Image | ElementKind::Button)
}

pub(super) fn corner_radius_dot_screen_pos(
    screen_rect: Rect,
    corner: CornerRadiusHandle,
    radius_px: f64,
) -> (f64, f64) {
    let max_inset = (screen_rect.width.min(screen_rect.height) / 2.0 - 4.0).max(0.0);
    let inset = (CORNER_RADIUS_DOT_INSET + radius_px.max(0.0) * 0.25).min(max_inset);
    let (sx, sy) = corner.inward_sign();
    let cx = if sx > 0.0 {
        screen_rect.x + inset
    } else {
        screen_rect.x + screen_rect.width - inset
    };
    let cy = if sy > 0.0 {
        screen_rect.y + inset
    } else {
        screen_rect.y + screen_rect.height - inset
    };
    (cx, cy)
}

pub(super) fn apply_corner_radius_drag(
    initial: desegnos_core::CornerRadii,
    rect: Rect,
    corner: CornerRadiusHandle,
    delta_world: (f64, f64),
    uniform: bool,
) -> desegnos_core::CornerRadii {
    let max_r = (rect.width.min(rect.height) / 2.0).clamp(0.0, 4096.0);
    let (sx, sy) = corner.inward_sign();
    let delta = (delta_world.0 * sx + delta_world.1 * sy) * 0.5;
    let next_r = (corner.value(initial) + delta).round().clamp(0.0, max_r);
    if uniform {
        desegnos_core::CornerRadii::uniform(next_r)
    } else {
        let mut next = initial;
        match corner {
            CornerRadiusHandle::TopLeft => next.top_left = next_r,
            CornerRadiusHandle::TopRight => next.top_right = next_r,
            CornerRadiusHandle::BottomRight => next.bottom_right = next_r,
            CornerRadiusHandle::BottomLeft => next.bottom_left = next_r,
        }
        next
    }
}

pub(super) fn apply_radii_to_style(
    style: &mut desegnos_core::ElementStyle,
    radii: desegnos_core::CornerRadii,
) {
    if let Some(u) = radii.is_uniform() {
        style.radius = u;
        style.corner_radii = None;
    } else {
        style.radius = radii.top_left;
        style.corner_radii = Some(radii);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unlocked_selection_side_does_not_force_the_corner_resize_policy() {
        use super::resize_keeps_ratio as ratio;
        assert!(!ratio((1, 0), false, false, true, false));
        assert!(!ratio((0, -1), false, false, true, false));
        assert!(ratio((1, -1), false, false, true, false));
        assert!(ratio((1, 0), true, false, true, false));
        assert!(ratio((1, 0), false, true, false, false));
        assert!(ratio((1, 0), false, false, false, true));
        assert!(!ratio((1, 0), false, true, false, true));
    }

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
        assert_eq!(
            (centre.x, centre.y, centre.width, centre.height),
            (-10., 10., 240., 120.)
        );
        let right_edge = resized(before, (1, 0), (20., 0.), false, true);
        assert_eq!(
            (right_edge.x, right_edge.x + right_edge.width),
            (before.x - 20., before.x + before.width + 20.)
        );
        let left_edge = resized(before, (-1, 0), (-20., 0.), false, true);
        assert_eq!(
            (left_edge.x, left_edge.x + left_edge.width),
            (before.x - 20., before.x + before.width + 20.)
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
        let patch = resized_layer(&hit(text.clone()), wider);
        let style = patch.style.expect("hug text keeps the width it was given");
        assert_eq!(style.sizing.width, SizingMode::Fixed);
        assert!(style.sizing.fixed_text_width);
        assert!(!style.sizing.fixed_text_height);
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
        let patch = resized_layer(&hit(text.clone()), narrower);
        assert_eq!(
            patch
                .style
                .expect("narrowing gives text the width it was dragged to")
                .sizing
                .width,
            SizingMode::Fixed
        );
        assert_eq!(patch.rect, Some(narrower));
        let mut legacy = text.clone();
        legacy.style.sizing.width = SizingMode::Fixed;
        let patch = resized_layer(&hit(legacy.clone()), narrower);
        assert!(patch.style.unwrap().sizing.fixed_text_width,
            "an explicit drag fixes a legacy text width that appeared as Fixed but still hugged");
        assert_eq!(patch.rect, Some(narrower));
        let mut authored = legacy;
        authored.style.sizing.fixed_text_width = true;
        let patch = resized_layer(&hit(authored.clone()), narrower);
        assert!(
            patch.style.is_none(),
            "narrowing an authored text keeps its width, so the dragged width is saved"
        );
        assert_eq!(patch.rect, Some(narrower));
        assert!(
            resized_layer(&hit(authored), wider).style.is_none(),
            "a wider authored text keeps the width it has"
        );
        assert!(
            resized_layer(&hit(text.clone()), text.rect)
                .style
                .is_none()
        );
        let mut box_element = empty_element(ElementKind::Box, text.rect);
        box_element.style.sizing.width = SizingMode::Fit;
        box_element.style.sizing.height = SizingMode::Fit;
        let box_patch = resized_layer(&hit(box_element), wider);
        let box_style = box_patch
            .style
            .expect("resizing a Fit box switches the dragged axis to Fixed");
        assert_eq!(box_style.sizing.width, SizingMode::Fixed);
        assert_eq!(box_style.sizing.height, SizingMode::Fit);
        assert!(!box_style.sizing.fixed_text_width);
    }

    #[test]
    fn redlines_measure_parent_insets_and_sibling_gaps_with_extension_guides() {
        use super::redlines_between;

        let parent = Rect {
            x: 0.,
            y: 0.,
            width: 200.,
            height: 160.,
        };
        let child = Rect {
            x: 20.,
            y: 30.,
            width: 80.,
            height: 50.,
        };
        let nested = redlines_between(child, parent);
        assert_eq!(nested.len(), 4);
        assert_eq!(nested[0].distance, 20.);
        assert_eq!(nested[1].distance, 100.);
        assert_eq!(nested[2].distance, 30.);
        assert_eq!(nested[3].distance, 80.);
        assert!(nested.iter().all(|line| line.guide.is_none()));

        let right_sibling = Rect {
            x: 140.,
            y: 40.,
            width: 50.,
            height: 60.,
        };
        let h_gap = redlines_between(child, right_sibling);
        assert_eq!(h_gap.len(), 1);
        assert!(h_gap[0].horizontal);
        assert_eq!(h_gap[0].distance, 40.);
        assert!(h_gap[0].guide.is_none());

        let diagonal = Rect {
            x: 130.,
            y: 120.,
            width: 40.,
            height: 40.,
        };
        let diag_lines = redlines_between(child, diagonal);
        assert_eq!(diag_lines.len(), 2);
        assert_eq!(diag_lines[0].distance, 30.);
        assert!(diag_lines[0].guide.is_some());
        assert_eq!(diag_lines[1].distance, 40.);
        assert!(diag_lines[1].guide.is_some());

        assert!(redlines_between(child, child).is_empty());
    }

    #[test]
    fn rotation_snapping_uses_15_degree_increments_and_wraps_to_signed_range() {
        use super::snapped_rotation_degrees;

        assert_eq!(snapped_rotation_degrees(0., 8., true), 15.);
        assert_eq!(snapped_rotation_degrees(0., 7., true), 0.);
        assert_eq!(snapped_rotation_degrees(7., 10., true), 15.);
        assert_eq!(snapped_rotation_degrees(175., 15., true), -165.);
        assert_eq!(snapped_rotation_degrees(0., -180., true), 180.);
        assert_eq!(snapped_rotation_degrees(12., 3.24, false), 15.2);
        assert_eq!(snapped_rotation_degrees(0., -0.01, false), 0.);
    }

    #[test]
    fn match_size_computes_uniform_multi_selection_geometry() {
        use super::matched_size_rects;

        let rects = [
            Rect {
                x: 10.,
                y: 20.,
                width: 100.,
                height: 40.,
            },
            Rect {
                x: 130.,
                y: 20.,
                width: 60.,
                height: 80.,
            },
            Rect {
                x: 240.,
                y: 20.,
                width: 100.,
                height: 50.,
            },
        ];
        assert_eq!(
            matched_size_rects(&rects, 0, true),
            vec![(1, Rect { width: 100., ..rects[1] })]
        );
        assert_eq!(
            matched_size_rects(&rects, 1, false),
            vec![
                (0, Rect { height: 80., ..rects[0] }),
                (2, Rect { height: 80., ..rects[2] }),
            ]
        );
    }

    #[test]
    fn corner_radius_drag_edits_single_corner_and_shift_edits_uniformly() {
        use super::{
            CornerRadiusHandle, apply_corner_radius_drag, apply_radii_to_style,
            supports_corner_radius_handles,
        };
        use desegnos_core::{CornerRadii, ElementKind, empty_element};

        assert!(supports_corner_radius_handles(&ElementKind::Box));
        assert!(supports_corner_radius_handles(&ElementKind::Image));
        assert!(supports_corner_radius_handles(&ElementKind::Button));
        assert!(!supports_corner_radius_handles(&ElementKind::Text));
        assert!(!supports_corner_radius_handles(&ElementKind::Line));

        let rect = Rect {
            x: 0.,
            y: 0.,
            width: 120.,
            height: 80.,
        };
        let initial = CornerRadii {
            top_left: 4.,
            top_right: 8.,
            bottom_right: 12.,
            bottom_left: 16.,
        };

        // Dragging top-left inward by (10, 10) increases ONLY top_left by 10.
        let tl = apply_corner_radius_drag(
            initial,
            rect,
            CornerRadiusHandle::TopLeft,
            (10., 10.),
            false,
        );
        assert_eq!(tl.top_left, 14.);
        assert_eq!(tl.top_right, 8.);
        assert_eq!(tl.bottom_right, 12.);
        assert_eq!(tl.bottom_left, 16.);

        // Dragging bottom-right inward past half the short side clamps to 40 (min(120,80)/2).
        let br = apply_corner_radius_drag(
            initial,
            rect,
            CornerRadiusHandle::BottomRight,
            (-100., -100.),
            false,
        );
        assert_eq!(br.top_left, 4.);
        assert_eq!(br.top_right, 8.);
        assert_eq!(br.bottom_right, 40.);
        assert_eq!(br.bottom_left, 16.);

        // Shift (uniform) updates all 4 corners to the same value.
        let uniform = apply_corner_radius_drag(
            initial,
            rect,
            CornerRadiusHandle::TopRight,
            (-12., 12.),
            true,
        );
        assert_eq!(uniform, CornerRadii::uniform(20.));

        let mut style = empty_element(ElementKind::Box, rect).style;
        apply_radii_to_style(&mut style, tl);
        assert_eq!(style.corner_radii, Some(tl));
        assert_eq!(style.radius, 14.);

        apply_radii_to_style(&mut style, uniform);
        assert_eq!(style.corner_radii, None);
        assert_eq!(style.radius, 20.);
    }
}
