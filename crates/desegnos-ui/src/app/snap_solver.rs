use super::scene_quad::SceneQuad;
use desegnos_core::{GridSettings, Rect};

/// Unified snap configuration shared by Move, Resize, Pen anchors, Guides, and Boundaries.
#[derive(Clone, Debug)]
pub(super) struct SnapOptions {
    pub(super) grid: GridSettings,
    /// `(step_x, step_y, origin_x, origin_y)`
    pub(super) grid_axes: (f64, f64, f64, f64),
    pub(super) tolerance: f64,
    pub(super) bypass: bool,
}

impl SnapOptions {
    pub(super) fn active(&self) -> bool {
        !self.bypass && self.grid.snap
    }
}

/// Candidate snap lines collected from `SceneQuad`s, page boundaries, ruler guides,
/// and vector path anchors.
#[derive(Clone, Debug, Default)]
pub(super) struct SnapTargets {
    pub(super) x_guides: Vec<f64>,
    pub(super) y_guides: Vec<f64>,
    pub(super) x_lines: Vec<f64>,
    pub(super) y_lines: Vec<f64>,
    pub(super) points: Vec<(f64, f64)>,
    pub(super) segments: Vec<((f64, f64), (f64, f64))>,
    /// Visible, free-positioned DOM siblings captured at gesture start.
    pub(super) spacing_rects: Vec<Rect>,
}

impl SnapTargets {
    pub(super) fn add_rect(&mut self, rect: Rect) {
        self.x_lines
            .extend([rect.x, rect.x + rect.width * 0.5, rect.x + rect.width]);
        self.y_lines
            .extend([rect.y, rect.y + rect.height * 0.5, rect.y + rect.height]);
    }

    pub(super) fn add_quad(&mut self, quad: &SceneQuad) {
        self.add_rect(quad.aabb());
        if !quad.is_axis_aligned() {
            let [tl, tr, br, bl] = quad.corners;
            for corner in [tl, tr, br, bl] {
                self.add_point(corner);
            }
            self.segments
                .extend([(tl, tr), (tr, br), (br, bl), (bl, tl)]);
        }
    }

    pub(super) fn add_point(&mut self, point: (f64, f64)) {
        self.x_lines.push(point.0);
        self.y_lines.push(point.1);
        self.points.push(point);
    }

    pub(super) fn add_x_guide(&mut self, x: f64) {
        self.x_guides.push(x);
    }

    pub(super) fn add_y_guide(&mut self, y: f64) {
        self.y_guides.push(y);
    }

    fn iter_x(&self) -> impl Iterator<Item = f64> + '_ {
        self.x_guides.iter().chain(self.x_lines.iter()).copied()
    }

    fn iter_y(&self) -> impl Iterator<Item = f64> + '_ {
        self.y_guides.iter().chain(self.y_lines.iter()).copied()
    }
}

/// Snaps a single coordinate to the nearest grid line only when within `tolerance`
/// of that line, leaving movement smooth between grid lines.
pub(super) fn soft_snap_to_grid(
    value: f64,
    step: f64,
    origin: f64,
    tolerance: f64,
) -> Option<f64> {
    if !step.is_finite() || step <= 0. || !tolerance.is_finite() || tolerance <= 0. {
        return None;
    }
    let nearest = origin + ((value - origin) / step).round() * step;
    let effective_tolerance = tolerance.min(step * 0.45);
    ((nearest - value).abs() <= effective_tolerance).then_some(nearest)
}

/// Returns the smallest delta that soft-snaps either edge (leading or trailing)
/// of a span `[start, start + length]` to a grid line within `tolerance`.
pub(super) fn soft_snap_span_to_grid(
    start: f64,
    length: f64,
    step: f64,
    origin: f64,
    tolerance: f64,
) -> Option<f64> {
    if !step.is_finite() || step <= 0. || !tolerance.is_finite() || tolerance <= 0. {
        return None;
    }
    let effective_tolerance = tolerance.min(step * 0.45);
    let mut best_dist = effective_tolerance + 1e-9;
    let mut best_adjust = None;
    for edge in [start, start + length] {
        let nearest = origin + ((edge - origin) / step).round() * step;
        let diff = nearest - edge;
        let dist = diff.abs();
        if dist <= effective_tolerance && dist < best_dist {
            best_dist = dist;
            best_adjust = Some(diff);
        }
    }
    best_adjust
}

/// Snaps a ruler guide coordinate to a grid step relative to `origin`.
pub(super) fn solve_ruler_guide(origin: f64, coordinate: f64, step: f64) -> f64 {
    let step = if step > 0. { step } else { 1. };
    let snapped = origin + ((coordinate - origin) / step).round() * step;
    if snapped == 0. { 0. } else { snapped }
}

fn best_span_snap(
    start: f64,
    length: f64,
    targets: impl Iterator<Item = f64>,
    tolerance: f64,
) -> Option<(f64, f64)> {
    let edges = [start, start + length * 0.5, start + length];
    let mut best: Option<(f64, f64)> = None;
    for target in targets {
        for edge in edges {
            let diff = target - edge;
            if diff.abs() <= tolerance
                && best.is_none_or(|(best_diff, _)| diff.abs() < best_diff.abs())
            {
                best = Some((diff, target));
            }
        }
    }
    best
}

fn best_edge_snap(
    edge: f64,
    targets: impl Iterator<Item = f64>,
    tolerance: f64,
) -> Option<(f64, f64)> {
    let mut best: Option<(f64, f64)> = None;
    for target in targets {
        let diff = target - edge;
        if diff.abs() <= tolerance
            && best.is_none_or(|(best_diff, _)| diff.abs() < best_diff.abs())
        {
            best = Some((diff, target));
        }
    }
    best
}

fn best_points_snap(
    points: &[f64],
    targets: impl Iterator<Item = f64>,
    tolerance: f64,
) -> Option<(f64, f64)> {
    let mut best: Option<(f64, f64)> = None;
    for target in targets {
        for &pt in points {
            let diff = target - pt;
            if diff.abs() <= tolerance
                && best.is_none_or(|(best_diff, _)| diff.abs() < best_diff.abs())
            {
                best = Some((diff, target));
            }
        }
    }
    best
}

/// Two equally sized, measured edge-to-edge gaps. Coordinates are world-space;
/// the same result drives the held artwork, callouts and committed translation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SpacingGuide {
    pub(super) axis: usize,
    pub(super) cross: f64,
    /// Union of the three cross-axis extents. Only used to place measurement
    /// chrome clear of the selected outline and its transform handles.
    pub(super) cross_extent: (f64, f64),
    pub(super) spans: [(f64, f64); 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MoveSnapResult {
    pub(super) delta: (f64, f64),
    pub(super) guides: [Option<f64>; 2],
    pub(super) spacing: Option<SpacingGuide>,
}

impl MoveSnapResult {
    pub(super) fn unsnapped(delta: (f64, f64)) -> Self {
        Self { delta, guides: [None; 2], spacing: None }
    }
}

fn interval(rect: Rect, axis: usize) -> (f64, f64) {
    if axis == 0 { (rect.x, rect.x + rect.width) } else { (rect.y, rect.y + rect.height) }
}

fn anchors((start, end): (f64, f64)) -> [f64; 3] {
    [start, (start + end) * 0.5, end]
}

/// Equal gaps only between neighbouring, aligned siblings. Sort once, then
/// consider the two extensions of each gap and its centered insertion point.
/// Measure the actual visible edge intervals (not center-to-center distances).
fn spacing_candidate(
    moving: Rect, rects: &[Rect], axis: usize, tolerance: f64,
) -> Option<(f64, SpacingGuide)> {
    const EPS: f64 = 1e-5;
    let (start, end) = interval(moving, axis);
    let length = end - start;
    let cross = interval(moving, 1 - axis);
    if length <= EPS || cross.1 - cross.0 <= EPS { return None; }
    let moving_anchors = anchors(cross);
    let mut row = rects.iter().copied().filter(|r| {
        let c = interval(*r, 1 - axis);
        let p = interval(*r, axis);
        p.1 - p.0 > EPS && c.1.min(cross.1) - c.0.max(cross.0) > EPS
            && anchors(c).into_iter().zip(moving_anchors).any(|(a,b)| (a-b).abs() <= EPS)
    }).collect::<Vec<_>>();
    row.sort_by(|a,b| interval(*a, axis).0.total_cmp(&interval(*b, axis).0));
    let mut best: Option<(f64, SpacingGuide)> = None;
    for pair in row.windows(2) {
        let (a,b) = (pair[0], pair[1]);
        let (a,b) = (interval(a, axis), interval(b, axis));
        let gap = b.0 - a.1;
        if gap <= EPS { continue; }
        let ca = interval(pair[0], 1-axis);
        let cb = interval(pair[1], 1-axis);
        // Require a shared start, center, or end for the whole row.
        if !anchors(ca).into_iter().zip(anchors(cb)).zip(moving_anchors)
            .any(|((a,b),m)| (a-m).abs() <= EPS && (b-m).abs() <= EPS)
        { continue; }
        let low = cross.0.max(ca.0).max(cb.0);
        let high = cross.1.min(ca.1).min(cb.1);
        if high <= low { continue; }
        let center = (low + high) * 0.5;
        let cross_extent = (cross.0.min(ca.0).min(cb.0), cross.1.max(ca.1).max(cb.1));
        let middle_gap = (gap - length) * 0.5;
        for (candidate, spans) in [
            (a.0 - gap - length, [(a.0-gap, a.0), (a.1,b.0)]),
            (b.1 + gap, [(a.1,b.0), (b.1,b.1+gap)]),
            (a.1 + middle_gap, [(a.1,a.1+middle_gap), (b.0-middle_gap,b.0)]),
        ] {
            if spans[0].1 - spans[0].0 <= EPS || spans[1].1-spans[1].0 <= EPS { continue; }
            let diff = candidate - start;
            if diff.abs() > tolerance || best.is_some_and(|(d,_)| d.abs() <= diff.abs()) { continue; }
            // An intervening/overlapping sibling must not invent a gap or
            // indicate a distribution through occupied space. Check all spans.
            let occupied = |r: &Rect| {
                let (s,e) = interval(*r, axis);
                let (cs,ce) = interval(*r, 1-axis);
                let intersects = |l:f64,h:f64| s < h-EPS && e > l+EPS;
                ce > low+EPS && cs < high-EPS && (
                    intersects(candidate,candidate+length) ||
                    spans.into_iter().any(|(l,h)| intersects(l,h)))
            };
            if rects.iter().any(occupied) { continue; }
            best = Some((diff, SpacingGuide { axis, cross: center, cross_extent, spans }));
        }
    }
    best
}

/// Solves snapping for a Move drag on `bounds` with proposed translation `delta` and optional
/// extra moving anchor coordinates `(extra_x, extra_y)` (e.g. slanted `Path` vertices so
/// complementary slanted edges snap flush).
/// Returns `(snapped_delta, [x_guide, y_guide])`.
pub(super) fn solve_move_result(
    bounds: Rect,
    delta: (f64, f64),
    targets: &SnapTargets,
    options: &SnapOptions,
    locked: (bool, bool),
    extra_x: &[f64],
    extra_y: &[f64],
) -> MoveSnapResult {
    if !options.active() {
        return MoveSnapResult::unsnapped(delta);
    }
    let (mut dx, mut dy) = delta;
    let mut guides = [None, None];
    if options.grid.snap_elements || options.grid.snap_page || options.grid.snap_guides {
        if !locked.0 {
            let mut x_pts = Vec::with_capacity(3 + extra_x.len());
            x_pts.extend([
                bounds.x + dx,
                bounds.x + bounds.width * 0.5 + dx,
                bounds.x + bounds.width + dx,
            ]);
            x_pts.extend(extra_x.iter().map(|x| x + dx));
            if let Some((diff, guide)) =
                best_points_snap(&x_pts, targets.iter_x(), options.tolerance)
            {
                dx += diff;
                guides[0] = Some(guide);
            }
        }
        if !locked.1 {
            let mut y_pts = Vec::with_capacity(3 + extra_y.len());
            y_pts.extend([
                bounds.y + dy,
                bounds.y + bounds.height * 0.5 + dy,
                bounds.y + bounds.height + dy,
            ]);
            y_pts.extend(extra_y.iter().map(|y| y + dy));
            if let Some((diff, guide)) =
                best_points_snap(&y_pts, targets.iter_y(), options.tolerance)
            {
                dy += diff;
                guides[1] = Some(guide);
            }
        }
    }
    let mut spacing = None;
    if options.grid.snap_elements && targets.spacing_rects.len() >= 2 {
        // Use the already-aligned perpendicular axis, but rank the equal-gap
        // adjustment against ordinary alignment on the movement axis.
        let horizontal = Rect { x: bounds.x + delta.0, y: bounds.y + dy, ..bounds };
        let vertical = Rect { x: bounds.x + dx, y: bounds.y + delta.1, ..bounds };
        let x = (!locked.0).then(|| spacing_candidate(horizontal, &targets.spacing_rects, 0, options.tolerance))
            .flatten().filter(|(d,_)| guides[0].is_none() || d.abs() <= (dx-delta.0).abs()+1e-6);
        let y = (!locked.1).then(|| spacing_candidate(vertical, &targets.spacing_rects, 1, options.tolerance))
            .flatten().filter(|(d,_)| guides[1].is_none() || d.abs() <= (dy-delta.1).abs()+1e-6);
        // Choose a single row/column so changing one axis cannot invalidate
        // the other guide's shared cross alignment.
        let chosen = match (x,y) {
            (Some(a), Some(b)) => Some(if a.0.abs() <= b.0.abs() { a } else { b }),
            (a,b) => a.or(b),
        };
        if let Some((adjust, guide)) = chosen {
            if guide.axis == 0 { dx = delta.0 + adjust; } else { dy = delta.1 + adjust; }
            guides[guide.axis] = None;
            spacing = Some(guide);
        }
    }
    if options.grid.snap_grid {
        let (gx, gy, ox, oy) = options.grid_axes;
        if !locked.0
            && guides[0].is_none()
            && spacing.is_none()
            && let Some(adjust) =
                soft_snap_span_to_grid(bounds.x + dx, bounds.width, gx, ox, options.tolerance)
        {
            dx += adjust;
        }
        if !locked.1
            && guides[1].is_none()
            && spacing.is_none()
            && let Some(adjust) =
                soft_snap_span_to_grid(bounds.y + dy, bounds.height, gy, oy, options.tolerance)
        {
            dy += adjust;
        }
    }
    MoveSnapResult { delta: (dx,dy), guides, spacing }
}

pub(super) fn solve_move_with_anchors(
    bounds: Rect, delta: (f64,f64), targets: &SnapTargets, options: &SnapOptions,
    locked: (bool,bool), extra_x: &[f64], extra_y: &[f64],
) -> ((f64,f64), [Option<f64>;2]) {
    let solved = solve_move_result(bounds, delta, targets, options, locked, extra_x, extra_y);
    (solved.delta, solved.guides)
}

/// Solves snapping for a Move drag on `bounds` with proposed translation `delta`.
/// Returns `(snapped_delta, [x_guide, y_guide])`.
pub(super) fn solve_move(
    bounds: Rect,
    delta: (f64, f64),
    targets: &SnapTargets,
    options: &SnapOptions,
    locked: (bool, bool),
) -> ((f64, f64), [Option<f64>; 2]) {
    solve_move_with_anchors(bounds, delta, targets, options, locked, &[], &[])
}

/// Solves snapping for a Resize drag on `after` for dragged handle `corner` (`(-1|0|1, -1|0|1)`).
/// Returns `(snapped_rect, [x_guide, y_guide])`.
pub(super) fn solve_resize(
    mut after: Rect,
    corner: (i8, i8),
    targets: &SnapTargets,
    options: &SnapOptions,
) -> (Rect, [Option<f64>; 2]) {
    if !options.active() {
        return (after, [None, None]);
    }
    let mut guides = [None, None];
    if options.grid.snap_elements || options.grid.snap_page || options.grid.snap_guides {
        if corner.0 < 0 {
            let right = after.x + after.width;
            if let Some((_, target)) =
                best_edge_snap(after.x, targets.iter_x(), options.tolerance)
                && right - target >= 1.
            {
                after.x = target;
                after.width = right - target;
                guides[0] = Some(target);
            }
        } else if corner.0 > 0 {
            let right = after.x + after.width;
            if let Some((_, target)) = best_edge_snap(right, targets.iter_x(), options.tolerance)
                && target - after.x >= 1.
            {
                after.width = target - after.x;
                guides[0] = Some(target);
            }
        }
        if corner.1 < 0 {
            let bottom = after.y + after.height;
            if let Some((_, target)) =
                best_edge_snap(after.y, targets.iter_y(), options.tolerance)
                && bottom - target >= 1.
            {
                after.y = target;
                after.height = bottom - target;
                guides[1] = Some(target);
            }
        } else if corner.1 > 0 {
            let bottom = after.y + after.height;
            if let Some((_, target)) =
                best_edge_snap(bottom, targets.iter_y(), options.tolerance)
                && target - after.y >= 1.
            {
                after.height = target - after.y;
                guides[1] = Some(target);
            }
        }
    }
    if options.grid.snap_grid {
        let (gx, gy, ox, oy) = options.grid_axes;
        if gx > 0. && corner.0 != 0 && guides[0].is_none() {
            if corner.0 < 0 {
                let right = after.x + after.width;
                if let Some(snapped) = soft_snap_to_grid(after.x, gx, ox, options.tolerance) {
                    after.x = snapped.min(right - 1.);
                    after.width = (right - after.x).max(1.);
                }
            } else if let Some(snapped) =
                soft_snap_to_grid(after.x + after.width, gx, ox, options.tolerance)
            {
                after.width = (snapped - after.x).max(1.);
            }
        }
        if gy > 0. && corner.1 != 0 && guides[1].is_none() {
            if corner.1 < 0 {
                let bottom = after.y + after.height;
                if let Some(snapped) = soft_snap_to_grid(after.y, gy, oy, options.tolerance) {
                    after.y = snapped.min(bottom - 1.);
                    after.height = (bottom - after.y).max(1.);
                }
            } else if let Some(snapped) =
                soft_snap_to_grid(after.y + after.height, gy, oy, options.tolerance)
            {
                after.height = (snapped - after.y).max(1.);
            }
        }
    }
    (after, guides)
}

fn best_point_snap(
    point: (f64, f64),
    points: &[(f64, f64)],
    tolerance: f64,
) -> Option<(f64, (f64, f64))> {
    let mut best: Option<(f64, (f64, f64))> = None;
    for &p in points {
        let dist = (point.0 - p.0).hypot(point.1 - p.1);
        if dist <= tolerance && best.is_none_or(|(best_dist, _)| dist < best_dist) {
            best = Some((dist, p));
        }
    }
    best
}

fn best_segment_snap(
    point: (f64, f64),
    segments: &[((f64, f64), (f64, f64))],
    tolerance: f64,
) -> Option<(f64, (f64, f64))> {
    let mut best: Option<(f64, (f64, f64))> = None;
    for &(a, b) in segments {
        let abx = b.0 - a.0;
        let aby = b.1 - a.1;
        let len2 = abx * abx + aby * aby;
        if len2 <= 1e-9 {
            continue;
        }
        let t = (((point.0 - a.0) * abx + (point.1 - a.1) * aby) / len2).clamp(0.0, 1.0);
        let proj = (a.0 + abx * t, a.1 + aby * t);
        let dist = (point.0 - proj.0).hypot(point.1 - proj.1);
        if dist <= tolerance && best.is_none_or(|(best_dist, _)| dist < best_dist) {
            best = Some((dist, proj));
        }
    }
    best
}

/// Solves snapping for a 1-DOF constrained handle moving along `origin + s * axis`
/// (e.g. a rotated/sheared side handle) so the handle lands *exactly* on any highlighted
/// vertical or horizontal target line. Returns `((adj_x, adj_y), [x_guide, y_guide])`.
pub(super) fn solve_ray_axis(
    origin: (f64, f64),
    axis: (f64, f64),
    targets: &SnapTargets,
    options: &SnapOptions,
) -> Option<((f64, f64), [Option<f64>; 2])> {
    if !options.active() {
        return None;
    }
    let (hx, hy) = origin;
    let (vx, vy) = axis;
    let max_shift = options.tolerance * 3.0;
    let mut best: Option<(f64, (f64, f64), [Option<f64>; 2])> = None;
    let consider = |best: &mut Option<(f64, (f64, f64), [Option<f64>; 2])>,
                    shift: (f64, f64),
                    guides: [Option<f64>; 2]| {
        let dist = shift.0.hypot(shift.1);
        if dist <= max_shift && best.is_none_or(|(best_dist, ..)| dist < best_dist) {
            *best = Some((dist, shift, guides));
        }
    };
    if options.grid.snap_elements || options.grid.snap_page || options.grid.snap_guides {
        if vx.abs() > 1e-4 {
            for gx in targets.iter_x() {
                if (gx - hx).abs() <= options.tolerance {
                    let s = (gx - hx) / vx;
                    consider(&mut best, (gx - hx, s * vy), [Some(gx), None]);
                }
            }
        }
        if vy.abs() > 1e-4 {
            for gy in targets.iter_y() {
                if (gy - hy).abs() <= options.tolerance {
                    let s = (gy - hy) / vy;
                    consider(&mut best, (s * vx, gy - hy), [None, Some(gy)]);
                }
            }
        }
    }
    if best.is_none() && options.grid.snap_grid {
        let (gx_step, gy_step, ox, oy) = options.grid_axes;
        if vx.abs() > 1e-4
            && let Some(gx) = soft_snap_to_grid(hx, gx_step, ox, options.tolerance)
        {
            let s = (gx - hx) / vx;
            consider(&mut best, (gx - hx, s * vy), [None, None]);
        }
        if vy.abs() > 1e-4
            && let Some(gy) = soft_snap_to_grid(hy, gy_step, oy, options.tolerance)
        {
            let s = (gy - hy) / vy;
            consider(&mut best, (s * vx, gy - hy), [None, None]);
        }
    }
    best.map(|(_, shift, guides)| (shift, guides))
}

/// Solves snapping for a single point (Pen anchor placement, `EditNodes` anchor drag,
/// shape creation origin) against `targets` (including rotated vertices and edge segments)
/// and soft-grid fallback.
pub(super) fn solve_point(
    point: (f64, f64),
    targets: &SnapTargets,
    options: &SnapOptions,
) -> ((f64, f64), [Option<f64>; 2]) {
    if !options.active() {
        return (point, [None, None]);
    }
    let mut snapped_x = None;
    let mut snapped_y = None;
    if options.grid.snap_elements || options.grid.snap_page || options.grid.snap_guides {
        let guide_x = best_edge_snap(point.0, targets.x_guides.iter().copied(), options.tolerance);
        let guide_y = best_edge_snap(point.1, targets.y_guides.iter().copied(), options.tolerance);
        snapped_x = best_edge_snap(point.0, targets.iter_x(), options.tolerance).map(|(_, t)| t);
        snapped_y = best_edge_snap(point.1, targets.iter_y(), options.tolerance).map(|(_, t)| t);
        let both_guides = guide_x.is_some() && guide_y.is_some();
        if !both_guides {
            let axis_dist = match (snapped_x, snapped_y) {
                (Some(sx), Some(sy)) => (sx - point.0).hypot(sy - point.1),
                (Some(sx), None) => (sx - point.0).abs(),
                (None, Some(sy)) => (sy - point.1).abs(),
                (None, None) => f64::INFINITY,
            };
            let min_guide_dist = match (guide_x, guide_y) {
                (Some((dx, _)), None) => dx.abs(),
                (None, Some((dy, _))) => dy.abs(),
                _ => f64::INFINITY,
            };
            if let Some((v_dist, v)) = best_point_snap(point, &targets.points, options.tolerance)
                && v_dist <= axis_dist + 1e-6
                && v_dist <= min_guide_dist + 1e-6
            {
                return (v, [Some(v.0), Some(v.1)]);
            }
            if let Some((seg_dist, proj)) =
                best_segment_snap(point, &targets.segments, options.tolerance)
                && seg_dist < axis_dist
                && seg_dist < min_guide_dist
            {
                return (proj, [Some(proj.0), Some(proj.1)]);
            }
        }
    }
    let (gx, gy, ox, oy) = options.grid_axes;
    let x = snapped_x.unwrap_or_else(|| {
        if options.grid.snap_grid {
            soft_snap_to_grid(point.0, gx, ox, options.tolerance).unwrap_or(point.0)
        } else {
            point.0
        }
    });
    let y = snapped_y.unwrap_or_else(|| {
        if options.grid.snap_grid {
            soft_snap_to_grid(point.1, gy, oy, options.tolerance).unwrap_or(point.1)
        } else {
            point.1
        }
    });
    ((x, y), [snapped_x, snapped_y])
}

/// Solves snapping for a Boundary (artboard/layout frame) move or resize against sibling
/// boundaries and ruler guides, falling back to `fallback` (grid-snapped rect) per axis.
pub(super) fn solve_boundary(
    rect: Rect,
    fallback: Rect,
    corner: Option<(bool, bool)>,
    from_centre: bool,
    targets: &SnapTargets,
    threshold: f64,
) -> Rect {
    let mut result = fallback;
    for axis in 0..2 {
        let (start, length) = if axis == 0 {
            (rect.x, rect.width)
        } else {
            (rect.y, rect.height)
        };
        let direction = match corner {
            Some(c) => {
                let high = if axis == 0 { c.0 } else { c.1 };
                if high { 1. } else { -1. }
            }
            None => 0.,
        };
        let moving: &[f64] = if direction == 0. {
            &[0., 0.5, 1.]
        } else if direction > 0. {
            &[1.]
        } else {
            &[0.]
        };
        let mut best: Option<(f64, f64)> = None;
        let axis_targets: Vec<f64> = if axis == 0 {
            targets.iter_x().collect()
        } else {
            targets.iter_y().collect()
        };
        for value in axis_targets {
            for &moving_edge in moving {
                let offset = value - start - length * moving_edge;
                let growth = offset * direction * if from_centre { 2. } else { 1. };
                if length + growth < 1. {
                    continue;
                }
                if offset.abs() <= threshold
                    && best.is_none_or(|(best_off, _)| offset.abs() < best_off.abs())
                {
                    best = Some((offset, value - length * moving_edge));
                }
            }
        }
        let Some((offset, exact_start)) = best else {
            continue;
        };
        if axis == 0 {
            result.x = rect.x;
            result.width = rect.width;
        } else {
            result.y = rect.y;
            result.height = rect.height;
        }
        if direction == 0. {
            if axis == 0 {
                result.x = exact_start;
            } else {
                result.y = exact_start;
            }
            continue;
        }
        let growth = direction * offset * if from_centre { 2. } else { 1. };
        if axis == 0 {
            result.width += growth;
        } else {
            result.height += growth;
        }
        if from_centre {
            if axis == 0 {
                result.x -= direction * offset;
            } else {
                result.y -= direction * offset;
            }
        } else if direction < 0. {
            if axis == 0 {
                result.x += offset;
            } else {
                result.y += offset;
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::scene_quad::PickEligibility;

    fn default_options() -> SnapOptions {
        SnapOptions {
            grid: GridSettings {
                snap: true,
                snap_elements: true,
                snap_guides: true,
                snap_page: true,
                snap_grid: true,
                ..GridSettings::default()
            },
            grid_axes: (8., 8., 0., 0.),
            tolerance: 6.,
            bypass: false,
        }
    }

    fn rect(x:f64,y:f64,w:f64,h:f64) -> Rect {
        Rect { x, y, width:w, height:h }
    }

    #[test]
    fn equal_gap_append_prepend_center_and_vertical_use_edges_not_centers() {
        let mut opts = default_options();
        opts.grid.snap_grid = false;
        let mut targets = SnapTargets::default();
        let a = rect(100.,200.,200.,100.);
        let b = rect(324.,200.,180.,100.);
        targets.spacing_rects = vec![a,b];
        targets.add_rect(a);
        targets.add_rect(b);
        let solve = |r,d| solve_move_result(r,d,&targets,&opts,(false,false),&[],&[]);
        let appended = solve(rect(800.,200.,190.,100.),(-269.,0.));
        assert_eq!(appended.delta,(-272.,0.));
        let guide = appended.spacing.unwrap();
        assert_eq!(guide.spans,[(300.,324.),(504.,528.)]);
        assert_eq!(guide.cross,250.);
        assert_eq!(guide.cross_extent,(200.,300.));
        let prepended = solve(rect(0.,200.,40.,100.),(39.,0.));
        assert_eq!(prepended.delta,(36.,0.));
        assert_eq!(prepended.spacing.unwrap().spans,[(76.,100.),(300.,324.)]);
        targets = SnapTargets::default();
        let a = rect(100.,100.,80.,60.);
        let b = rect(100.,340.,80.,100.);
        targets.spacing_rects = vec![a,b];
        targets.add_rect(a); targets.add_rect(b);
        let centered = solve_move_result(rect(100.,700.,80.,80.),(0.,-487.),&targets,&opts,(false,false),&[],&[]);
        assert_eq!(centered.delta,(0.,-490.));
        let guide = centered.spacing.unwrap();
        assert_eq!(guide.axis,1);
        assert_eq!(guide.spans,[(160.,210.),(290.,340.)]);
    }

    #[test]
    fn equal_gap_respects_bypass_axis_lock_toggle_alignment_and_obstruction() {
        let mut opts = default_options();
        opts.grid.snap_grid = false;
        let mut targets = SnapTargets::default();
        targets.spacing_rects = vec![rect(100.,200.,200.,100.),rect(324.,200.,180.,100.)];
        for r in targets.spacing_rects.clone() { targets.add_rect(r); }
        let r = rect(800.,200.,190.,100.);
        let raw = (-269.,0.);
        let solve = |t:&SnapTargets,o:&SnapOptions,locked| solve_move_result(r,raw,t,o,locked,&[],&[]);
        assert!(solve(&targets,&opts,(false,false)).spacing.is_some());
        assert!(solve(&targets,&opts,(true,false)).spacing.is_none());
        opts.bypass = true;
        assert_eq!(solve(&targets,&opts,(false,false)),MoveSnapResult::unsnapped(raw));
        opts.bypass = false;
        opts.grid.snap_elements = false;
        assert!(solve(&targets,&opts,(false,false)).spacing.is_none());
        opts.grid.snap_elements = true;
        targets.spacing_rects[1].y += 12.;
        assert!(solve(&targets,&opts,(false,false)).spacing.is_none());
        targets.spacing_rects[1].y -= 12.;
        targets.spacing_rects.push(rect(512.,235.,9.,20.));
        assert!(solve(&targets,&opts,(false,false)).spacing.is_none());
    }

    #[test]
    fn move_snaps_whole_selection_and_respects_locked_axes() {
        let mut targets = SnapTargets::default();
        targets.add_x_guide(200.);
        targets.add_y_guide(150.);
        let bounds = Rect { x: 100., y: 100., width: 80., height: 40. };
        let opts = default_options();
        // Unlocked: right edge 180 + 18 = 198 snaps to 200 (+2), bottom 140 + 12 = 152 snaps to 150 (-2).
        let ((dx, dy), guides) = solve_move(bounds, (18., 12.), &targets, &opts, (false, false));
        assert!((dx - 20.).abs() < 1e-6);
        assert!((dy - 10.).abs() < 1e-6);
        assert_eq!(guides, [Some(200.), Some(150.)]);
        // Locked Y: X snaps, Y remains untouched.
        let ((dx2, dy2), guides2) = solve_move(bounds, (18., 0.), &targets, &opts, (false, true));
        assert!((dx2 - 20.).abs() < 1e-6);
        assert!((dy2 - 0.).abs() < 1e-6);
        assert_eq!(guides2, [Some(200.), None]);
    }

    #[test]
    fn resize_edge_snaps_to_ruler_guide_only_on_moving_axis_and_handles_thin_shapes() {
        let mut targets = SnapTargets::default();
        targets.add_x_guide(300.);
        targets.add_y_guide(200.);
        let opts = default_options();
        // Right edge moving (corner = (1, 0)): right edge 297 snaps to 300; Y untouched.
        let (after, guides) = solve_resize(
            Rect { x: 100., y: 198., width: 197., height: 4. },
            (1, 0),
            &targets,
            &opts,
        );
        assert!((after.width - 200.).abs() < 1e-6);
        assert!((after.y - 198.).abs() < 1e-6);
        assert_eq!(guides, [Some(300.), None]);
        // Thin shape: left edge cannot collapse width below 1px.
        let (thin, _) = solve_resize(
            Rect { x: 298., y: 100., width: 2., height: 20. },
            (-1, 0),
            &targets,
            &opts,
        );
        assert!(thin.width >= 1.);
    }

    #[test]
    fn soft_grid_snaps_near_lines_with_separate_xy_steps_and_guide_precedence() {
        let mut opts = default_options();
        opts.grid_axes = (10., 25., 0., 0.);
        opts.tolerance = 3.;
        let mut targets = SnapTargets::default();
        targets.add_x_guide(12.); // Not on 10px grid, must beat grid on X!
        let (pt, guides) = solve_point((11.5, 26.5), &targets, &opts);
        assert!((pt.0 - 12.).abs() < 1e-6);
        assert!((pt.1 - 25.).abs() < 1e-6);
        assert_eq!(guides, [Some(12.), None]);
        // Far from grid lines (midway): remains unsnapped.
        let (mid, mid_guides) = solve_point((55., 12.5), &SnapTargets::default(), &opts);
        assert!((mid.0 - 55.).abs() < 1e-6);
        assert!((mid.1 - 12.5).abs() < 1e-6);
        assert_eq!(mid_guides, [None, None]);
    }

    #[test]
    fn bypass_disables_all_snapping() {
        let mut targets = SnapTargets::default();
        targets.add_x_guide(200.);
        let mut opts = default_options();
        opts.bypass = true;
        let ((dx, dy), guides) = solve_move(
            Rect { x: 100., y: 100., width: 80., height: 40. },
            (18., 12.),
            &targets,
            &opts,
            (false, false),
        );
        assert_eq!((dx, dy), (18., 12.));
        assert_eq!(guides, [None, None]);
        let (pt, pt_guides) = solve_point((199., 101.), &targets, &opts);
        assert_eq!(pt, (199., 101.));
        assert_eq!(pt_guides, [None, None]);
    }

    #[test]
    fn point_snaps_to_scene_quad_edges_and_vector_anchors() {
        let mut targets = SnapTargets::default();
        let quad = SceneQuad::from_rect(
            Rect { x: 120., y: 80., width: 100., height: 60. },
            PickEligibility::Pickable,
            0,
        );
        targets.add_quad(&quad);
        targets.add_point((255.5, 190.25));
        let mut opts = default_options();
        opts.grid.snap_grid = false;
        let (p1, g1) = solve_point((222., 81.5), &targets, &opts);
        assert!((p1.0 - 220.).abs() < 1e-6);
        assert!((p1.1 - 80.).abs() < 1e-6);
        assert_eq!(g1, [Some(220.), Some(80.)]);
        let (p2, g2) = solve_point((257., 189.), &targets, &opts);
        assert!((p2.0 - 255.5).abs() < 1e-6);
        assert!((p2.1 - 190.25).abs() < 1e-6);
        assert_eq!(g2, [Some(255.5), Some(190.25)]);
    }

    #[test]
    fn boundary_bottom_snaps_precisely_to_ruler_guide_before_grid_fallback() {
        let mut targets = SnapTargets::default();
        targets.add_y_guide(713.5);
        let rect = Rect { x: 0., y: 0., width: 1440., height: 711. };
        let fallback = Rect { x: 0., y: 0., width: 1440., height: 712. };
        let snapped = solve_boundary(rect, fallback, Some((true, true)), false, &targets, 6.);
        assert!((snapped.height - 713.5).abs() < 1e-6);
        assert!((snapped.width - 1440.).abs() < 1e-6);
    }

    #[test]
    fn slanted_pen_paths_snap_flush_and_rotated_box_vertices_are_snap_targets() {
        // 1. Slanted complementary Pen shapes: left top-right vertex at x=468.418,
        //    right moving top-left vertex aiming 2px short at 466.418.
        let mut targets = SnapTargets::default();
        targets.add_rect(Rect { x: 277.978, y: 490.17, width: 228.528, height: 155.24 });
        targets.add_point((468.418, 490.17));
        targets.add_point((506.506, 645.41));
        let moving_bounds = Rect { x: 460.0, y: 490.17, width: 185.15, height: 155.24 };
        let moving_vx = [460.0, 498.088];
        let moving_vy = [490.17, 645.41];
        let mut opts = default_options();
        opts.grid.snap_grid = false;
        opts.tolerance = 6.0 / 0.32;
        let ((dx, dy), guides) = solve_move_with_anchors(
            moving_bounds,
            (6.418, 0.0),
            &targets,
            &opts,
            (false, false),
            &moving_vx,
            &moving_vy,
        );
        assert!(((moving_bounds.x + dx) - 468.418).abs() < 1e-6);
        assert!(dy.abs() < 1e-6);
        assert!(guides[0] == Some(468.418) || guides[0] == Some(506.506));

        // 2. Rotated 35deg box at (320, 490), 260x100: top vertex must be a snap target.
        let box_rect = Rect { x: 320., y: 490., width: 260., height: 100. };
        let quad = SceneQuad::from_rect_and_rotation(box_rect, 35.0, PickEligibility::Pickable, 0);
        let top_vertex = quad
            .corners
            .iter()
            .copied()
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        let mut rot_targets = SnapTargets::default();
        rot_targets.add_quad(&quad);
        let (pt, pt_guides) = solve_point(
            (top_vertex.0 + 4.0, top_vertex.1 - 4.0),
            &rot_targets,
            &opts,
        );
        assert!((pt.0 - top_vertex.0).abs() < 1e-6);
        assert!((pt.1 - top_vertex.1).abs() < 1e-6);
        assert_eq!(pt_guides, [Some(top_vertex.0), Some(top_vertex.1)]);

        // 3. Clicking ~22.5% along the slanted top edge of the 35deg box must project onto the edge.
        let [tl, tr, _, _] = quad.corners;
        let mid_click = (426.06139, 451.09028);
        let (edge_pt, edge_guides) = solve_point(mid_click, &rot_targets, &opts);
        let ex = tr.0 - tl.0;
        let ey = tr.1 - tl.1;
        let elen = ex.hypot(ey);
        let perp_dist = ((edge_pt.0 - tl.0) * ey - (edge_pt.1 - tl.1) * ex).abs() / elen;
        assert!(
            perp_dist < 1e-4,
            "expected snapped point {edge_pt:?} on slanted top edge ({tl:?} -> {tr:?}), perp_dist={perp_dist}"
        );
        assert!(edge_guides[0].is_some() && edge_guides[1].is_some());

        // 4. Clicking directly on the rotated top edge ~43% along it (where center-X=450 and
        //    another corner's Y=506.39 are both within tolerance) must stay on the edge instead
        //    of pulling 22px off to (450, 506.39).
        let on_edge = (tl.0 + ex * 0.43, tl.1 + ey * 0.43);
        let (snapped_on_edge, _) = solve_point(on_edge, &rot_targets, &opts);
        let drift = (snapped_on_edge.0 - on_edge.0).hypot(snapped_on_edge.1 - on_edge.1);
        assert!(
            drift < 1e-4,
            "expected click on rotated edge {on_edge:?} not to pull away, got {snapped_on_edge:?} (drift={drift})"
        );

        // 5. 1-DOF side-handle ray snap lands *exact* on a vertical guide along a sheared/rotated axis.
        let mut guide_targets = SnapTargets::default();
        guide_targets.add_x_guide(715.0);
        let origin = (709.0, 520.0);
        let axis = (1.2, 0.8);
        let (shift, g) = solve_ray_axis(origin, axis, &guide_targets, &opts).unwrap();
        assert!(((origin.0 + shift.0) - 715.0).abs() < 1e-6);
        assert!((shift.1 - (6.0 / 1.2) * 0.8).abs() < 1e-6);
        assert_eq!(g, [Some(715.0), None]);
    }
}
