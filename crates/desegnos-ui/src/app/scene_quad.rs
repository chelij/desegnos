use desegnos_core::{ArtworkTransform as Matrix2D, LayerAffine, Rect};

/// Whether a DOM or native layer can be picked directly on canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PickEligibility {
    Pickable,
    PassiveArtwork,
    HiddenInDom,
}

/// Authoritative oriented quad geometry for a layer in world coordinates.
///
/// Browser-backed layers populate this directly from Blink's layout dimensions
/// and cumulative 2D world transform matrix; native shapes construct it from
/// their model rect and transform until Stage 2b/3a migrate them to CEF.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SceneQuad {
    /// Exact local pre-transform border-box dimensions `(width, height)`.
    pub(super) local_size: (f64, f64),
    /// Oriented world-space corners in `[TL, TR, BR, BL]` order.
    pub(super) corners: [(f64, f64); 4],
    /// Cumulative 2D affine matrix `[a, b, c, d, e, f]` mapping local
    /// `(0..local_size.0, 0..local_size.1)` directly to world space.
    pub(super) matrix: [f64; 6],
    /// Element's own 2×2 linear transform `[sa, sb, sc, sd]` (excluding ancestors),
    /// needed to separate parent-space `translate` from element-local `width`/`height`
    /// when resizing a transformed child inside a transformed parent.
    pub(super) self_linear: [f64; 4],
    /// Normalized CSS `transform-origin` `(ox, oy)` in `[0..1]` local coordinates
    /// (defaults to `(0.5, 0.5)` for `transform-origin: center`, `(0.0, 0.0)` for `0 0`).
    pub(super) origin_frac: (f64, f64),
    /// Whether Blink measured an affine basis, not just an axis-aligned fallback.
    pub(super) basis_exact: bool,
    /// Absolute child positioning starts at the padding edge, adjusted for scrolling.
    pub(super) inner_origin_offset: Option<(f64, f64)>,
    pub(super) own_origin_shift: Option<(f64,f64)>,
    pub(super) containing_origin: Option<(f64,f64)>,
    pub(super) eligibility: PickEligibility,
    pub(super) paint_rank: u32,
    /// Browser packet-local immediate DOM parent identity, only populated
    /// for absolute/fixed layers. No CSS/layout reasoning in the snap solver.
    pub(super) free_sibling_group: Option<u32>,
}

impl SceneQuad {
    pub(super) fn from_local_and_matrix(
        local_size: (f64, f64),
        matrix: [f64; 6],
        eligibility: PickEligibility,
        paint_rank: u32,
    ) -> Self {
        let [a, b, c, d, e, f] = matrix;
        let (lw, lh) = local_size;
        let map = |x: f64, y: f64| (a * x + c * y + e, b * x + d * y + f);
        let corners = [map(0., 0.), map(lw, 0.), map(lw, lh), map(0., lh)];
        Self {
            local_size,
            corners,
            matrix,
            self_linear: [a, b, c, d],
            origin_frac: (0.5, 0.5),
            basis_exact: true,
            inner_origin_offset: None,
            own_origin_shift: None,
            containing_origin: None,
            eligibility,
            paint_rank,
            free_sibling_group: None,
        }
    }

    pub(super) fn with_self_linear(mut self, self_linear: [f64; 4]) -> Self {
        self.self_linear = self_linear;
        self
    }

    pub(super) fn with_origin_frac(mut self, origin_frac: (f64, f64)) -> Self {
        if origin_frac.0.is_finite() && origin_frac.1.is_finite() {
            self.origin_frac = origin_frac;
        }
        self
    }

    pub(super) fn with_document_metrics(mut self, exact: bool, offset: (f64, f64)) -> Self {
        self.basis_exact = exact;
        self.inner_origin_offset = Some(offset);
        self
    }

    fn with_original_metrics(mut self, original: &Self) -> Self {
        self.basis_exact = original.basis_exact;
        self.inner_origin_offset = original.inner_origin_offset;
        self.own_origin_shift = original.own_origin_shift;
        self.containing_origin = original.containing_origin;
        self.free_sibling_group = original.free_sibling_group;
        self
    }

    pub(super) fn from_corners(
        corners: [(f64, f64); 4],
        local_size: (f64, f64),
        eligibility: PickEligibility,
        paint_rank: u32,
    ) -> Self {
        let (lw, lh) = local_size;
        let [tl, tr, _br, bl] = corners;
        let matrix = if lw > 1e-6 && lh > 1e-6 {
            [
                (tr.0 - tl.0) / lw,
                (tr.1 - tl.1) / lw,
                (bl.0 - tl.0) / lh,
                (bl.1 - tl.1) / lh,
                tl.0,
                tl.1,
            ]
        } else {
            [1., 0., 0., 1., tl.0, tl.1]
        };
        Self {
            local_size,
            corners,
            matrix,
            self_linear: [matrix[0], matrix[1], matrix[2], matrix[3]],
            origin_frac: (0.5, 0.5),
            basis_exact: true,
            inner_origin_offset: None,
            own_origin_shift: None,
            containing_origin: None,
            eligibility,
            paint_rank,
            free_sibling_group: None,
        }
    }

    pub(super) fn from_rect(
        rect: Rect,
        eligibility: PickEligibility,
        paint_rank: u32,
    ) -> Self {
        Self::from_local_and_matrix(
            (rect.width, rect.height),
            [1., 0., 0., 1., rect.x, rect.y],
            eligibility,
            paint_rank,
        )
    }

    pub(super) fn from_rect_and_matrix(
        rect: Rect,
        world_from_rect: Matrix2D,
        eligibility: PickEligibility,
        paint_rank: u32,
    ) -> Self {
        let corners = [
            world_from_rect.point((rect.x, rect.y)),
            world_from_rect.point((rect.x + rect.width, rect.y)),
            world_from_rect.point((rect.x + rect.width, rect.y + rect.height)),
            world_from_rect.point((rect.x, rect.y + rect.height)),
        ];
        Self::from_corners(corners, (rect.width, rect.height), eligibility, paint_rank)
    }

    pub(super) fn from_rect_and_rotation(
        rect: Rect,
        rotation_deg: f64,
        eligibility: PickEligibility,
        paint_rank: u32,
    ) -> Self {
        if !rotation_deg.is_finite() || rotation_deg.abs() < 1e-4 {
            return Self::from_rect(rect, eligibility, paint_rank);
        }
        let cx = rect.x + rect.width * 0.5;
        let cy = rect.y + rect.height * 0.5;
        let world_from_rect = Matrix2D::rotate(rotation_deg).about((cx, cy));
        Self::from_rect_and_matrix(rect, world_from_rect, eligibility, paint_rank)
    }

    pub(super) fn aabb(&self) -> Rect {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for (x, y) in self.corners {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
        Rect {
            x: min_x,
            y: min_y,
            width: (max_x - min_x).max(0.),
            height: (max_y - min_y).max(0.),
        }
    }

    pub(super) fn center(&self) -> (f64, f64) {
        (
            (self.corners[0].0 + self.corners[2].0) * 0.5,
            (self.corners[0].1 + self.corners[2].1) * 0.5,
        )
    }

    pub(super) fn local_rect(&self) -> Rect {
        Rect {
            x: 0.,
            y: 0.,
            width: self.local_size.0,
            height: self.local_size.1,
        }
    }

    pub(super) fn visual_matrix(&self) -> Matrix2D {
        Matrix2D::Affine(LayerAffine(self.matrix))
    }

    /// Unrotated world rect with `self.local_size` centered at `self.center()`.
    pub(super) fn unrotated_rect_about_center(&self) -> Rect {
        let (cx, cy) = self.center();
        let (w, h) = self.local_size;
        Rect {
            x: cx - w * 0.5,
            y: cy - h * 0.5,
            width: w,
            height: h,
        }
    }

    /// Exact world-space point for any of the 8 resize handles `(-1|0|1, -1|0|1)` on this quad,
    /// preserving sheared/parallelogram geometry without re-orthogonalizing.
    pub(super) fn handle_point(&self, corner: (i8, i8)) -> (f64, f64) {
        let [tl, tr, br, bl] = self.corners;
        let u = f64::from(corner.0 + 1) * 0.5;
        let v = f64::from(corner.1 + 1) * 0.5;
        let top = (tl.0 + (tr.0 - tl.0) * u, tl.1 + (tr.1 - tl.1) * u);
        let bot = (bl.0 + (br.0 - bl.0) * u, bl.1 + (br.1 - bl.1) * u);
        (top.0 + (bot.0 - top.0) * v, top.1 + (bot.1 - top.1) * v)
    }

    pub(super) fn is_axis_aligned(&self) -> bool {
        let [tl, tr, br, bl] = self.corners;
        (tl.1 - tr.1).abs() < 1e-3
            && (tr.0 - br.0).abs() < 1e-3
            && (br.1 - bl.1).abs() < 1e-3
            && (bl.0 - tl.0).abs() < 1e-3
            && tr.0 >= tl.0
            && bl.1 >= tl.1
    }

    pub(super) fn contains_world(&self, point: (f64, f64)) -> bool {
        if let Some(inv) = self.visual_matrix().inverse() {
            let (lx, ly) = inv.point(point);
            return lx >= 0. && lx <= self.local_size.0 && ly >= 0. && ly <= self.local_size.1;
        }
        let r = self.aabb();
        point.0 >= r.x && point.0 <= r.x + r.width && point.1 >= r.y && point.1 <= r.y + r.height
    }

    /// Hit-tests `world` against the 8 actual handle points of this quad within `radius_world`,
    /// picking the closest handle so thin shapes still hit their side midpoints cleanly.
    pub(super) fn handle_at(
        &self,
        world: (f64, f64),
        radius_world: f64,
        edges: bool,
    ) -> Option<(i8, i8)> {
        const CORNERS: [(i8, i8); 8] = [
            (-1, -1),
            (1, -1),
            (1, 1),
            (-1, 1),
            (0, -1),
            (1, 0),
            (0, 1),
            (-1, 0),
        ];
        let mut best: Option<(f64, (i8, i8))> = None;
        for c in CORNERS {
            let is_edge = c.0 == 0 || c.1 == 0;
            if is_edge && !edges {
                continue;
            }
            let (hx, hy) = self.handle_point(c);
            let dist = (world.0 - hx).hypot(world.1 - hy);
            if dist <= radius_world && best.is_none_or(|(best_dist, _)| dist < best_dist) {
                best = Some((dist, c));
            }
        }
        best.map(|(_, c)| c)
    }

    /// Hit-tests the outside-corner rotate zones of this quad in screen pixels (`7..=24 px`
    /// outside any corner, and not inside the quad itself).
    pub(super) fn rotate_corner_at(&self, world: (f64, f64), zoom: f64) -> Option<(i8, i8)> {
        if self.contains_world(world) {
            return None;
        }
        let zoom = zoom.max(0.01);
        const CORNERS: [(i8, i8); 4] = [(-1, -1), (1, -1), (1, 1), (-1, 1)];
        let mut best: Option<(f64, (i8, i8))> = None;
        for c in CORNERS {
            let (hx, hy) = self.handle_point(c);
            let dist_px = (world.0 - hx).hypot(world.1 - hy) * zoom;
            if (7.0..=24.0).contains(&dist_px) && best.is_none_or(|(d, _)| dist_px < d) {
                best = Some((dist_px, c));
            }
        }
        best.map(|(_, c)| c)
    }

    /// Rotates this quad in element-local space (`L' = L * R(delta_deg)`) about its
    /// `transform-origin` (`self.origin_frac`, defaulting to `(0.5, 0.5)` for center),
    /// matching CSS `transform: <base> rotate(delta_deg)` identically even under
    /// non-uniformly scaled ancestors, child own scale, or off-center `transform-origin`.
    pub(super) fn rotated_about_center(&self, delta_deg: f64) -> Self {
        if !delta_deg.is_finite() || delta_deg.abs() < 1e-4 {
            return *self;
        }
        let (lw, lh) = self.local_size;
        let (ox, oy) = self.origin_frac;
        let (px, py) = self.map_local_point(lw * ox, lh * oy);
        let [a, b, c, d, _, _] = self.matrix;
        let (sin, cos) = delta_deg.to_radians().sin_cos();
        let na = a * cos + c * sin;
        let nb = b * cos + d * sin;
        let nc = -a * sin + c * cos;
        let nd = -b * sin + d * cos;
        let ne = px - (na * lw * ox + nc * lh * oy);
        let nf = py - (nb * lw * ox + nd * lh * oy);
        let [sa, sb, sc, sd] = self.self_linear;
        let nsa = sa * cos + sc * sin;
        let nsb = sb * cos + sd * sin;
        let nsc = -sa * sin + sc * cos;
        let nsd = -sb * sin + sd * cos;
        Self::from_local_and_matrix(
            self.local_size,
            [na, nb, nc, nd, ne, nf],
            self.eligibility,
            self.paint_rank,
        )
        .with_self_linear([nsa, nsb, nsc, nsd])
        .with_origin_frac(self.origin_frac)
        .with_original_metrics(self)
    }

    /// Same world-space transformation used by the live CSS gesture.
    pub(super) fn transformed_world(&self, gesture: Matrix2D) -> Option<Self> {
        let matrix = gesture.compose(self.visual_matrix()).affine()?.0;
        Some(Self::from_local_and_matrix(self.local_size,matrix,self.eligibility,self.paint_rank)
            .with_self_linear(self.self_linear)
            .with_origin_frac(self.origin_frac)
            .with_original_metrics(self))
    }

    pub(super) fn top_edge_angle_rad(&self) -> f64 {
        let [tl, tr, _, _] = self.corners;
        (tr.1 - tl.1).atan2(tr.0 - tl.0)
    }

    pub(super) fn is_plain_identity_linear(&self) -> bool {
        let [a, b, c, d, _, _] = self.matrix;
        (a - 1.).abs() < 1e-3 && b.abs() < 1e-3 && c.abs() < 1e-3 && (d - 1.).abs() < 1e-3
    }

    /// CSS translate acts before ancestor transforms and after the local
    /// box. Convert a world delta through the inverse of that ancestor basis.
    pub(super) fn parent_delta_for_world(&self, (x, y): (f64, f64)) -> Option<(f64, f64)> {
        let [a, b, c, d, _, _] = self.matrix;
        let det = a * d - b * c;
        if det.abs() < 1e-9 {
            return None;
        }
        let local_x = (d * x - c * y) / det;
        let local_y = (-b * x + a * y) / det;
        let [sa, sb, sc, sd] = self.self_linear;
        Some((sa * local_x + sc * local_y, sb * local_x + sd * local_y))
    }

    /// Resizes this quad by projecting a world-space drag delta `(dx, dy)` into the element's
    /// local affine basis, keeping the opposite edge anchored.
    ///
    /// Returns `(next_quad, (parent_dx, parent_dy), (next_w, next_h))` where `(parent_dx, parent_dy)`
    /// is the exact parent-space CSS `translate` delta needed so CSS `width: next_w; height: next_h`
    /// with `transform-origin: center` matches `next_quad` identically both in live draft preview
    /// and after commit.
    pub(super) fn resize_from_world_delta(
        &self,
        corner: (i8, i8),
        world_delta: (f64, f64),
        keep_ratio: bool,
        from_centre: bool,
    ) -> (Self, (f64, f64), (f64, f64)) {
        let [a, b, c, d, _, _] = self.matrix;
        let det = a * d - b * c;
        let (local_dx, local_dy) = if det.abs() > 1e-6 {
            (
                (d * world_delta.0 - c * world_delta.1) / det,
                (-b * world_delta.0 + a * world_delta.1) / det,
            )
        } else {
            world_delta
        };
        let (lw, lh) = self.local_size;
        let before = Rect {
            x: 0.,
            y: 0.,
            width: lw,
            height: lh,
        };
        let after = super::transform::resized(before, corner, (local_dx, local_dy), keep_ratio, from_centre);
        let d_local_x = after.x;
        let d_local_y = after.y;
        let next_w = after.width.max(1.);
        let next_h = after.height.max(1.);
        let dw = next_w - lw;
        let dh = next_h - lh;
        let (origin_x, origin_y) = self.map_local_point(d_local_x, d_local_y);
        let next_quad = Self::from_local_and_matrix(
            (next_w, next_h),
            [a, b, c, d, origin_x, origin_y],
            self.eligibility,
            self.paint_rank,
        )
        .with_self_linear(self.self_linear)
        .with_origin_frac(self.origin_frac)
        .with_original_metrics(self);
        // Compute parent-space translate delta `(px, py)` so CSS `width/height` around
        // `transform-origin: (ox, oy)` + `self_linear` lands on the exact same corners:
        // `(px, py) = R_self * (d_local_x + ox * dw, d_local_y + oy * dh) - (ox * dw, oy * dh)`.
        let [sa, sb, sc, sd] = self.self_linear;
        let (ox, oy) = self.origin_frac;
        let cx_shift = d_local_x + dw * ox;
        let cy_shift = d_local_y + dh * oy;
        let parent_dx = sa * cx_shift + sc * cy_shift - dw * ox;
        let parent_dy = sb * cx_shift + sd * cy_shift - dh * oy;
        (next_quad, (parent_dx, parent_dy), (next_w, next_h))
    }

    /// Optimistically projects this quad across a parent-space `(parent_dx, parent_dy)` move
    /// and optional new element-local `(next_w, next_h)` size, preserving exact corners on
    /// the first released frame and across Undo before CEF posts fresh DOM quads.
    pub(super) fn projected_by_parent_delta(
        &self,
        parent_dx: f64,
        parent_dy: f64,
        next_size: Option<(f64, f64)>,
    ) -> Self {
        let (lw, lh) = self.local_size;
        let (next_w, next_h) = next_size.unwrap_or((lw, lh));
        let next_w = next_w.max(1.);
        let next_h = next_h.max(1.);
        let dw = next_w - lw;
        let dh = next_h - lh;
        let (ox, oy) = self.origin_frac;
        let p_cx = parent_dx + dw * ox;
        let p_cy = parent_dy + dh * oy;
        // M_parent = L * R_self^-1 maps parent-space pivot delta into world space.
        let [a, b, c, d, _, _] = self.matrix;
        let [sa, sb, sc, sd] = self.self_linear;
        let sdet = sa * sd - sb * sc;
        let (world_dpivot_x, world_dpivot_y) = if sdet.abs() > 1e-6 {
            let rx = (sd * p_cx - sc * p_cy) / sdet;
            let ry = (-sb * p_cx + sa * p_cy) / sdet;
            (a * rx + c * ry, b * rx + d * ry)
        } else {
            (p_cx, p_cy)
        };
        let (old_px, old_py) = self.map_local_point(lw * ox, lh * oy);
        let new_px = old_px + world_dpivot_x;
        let new_py = old_py + world_dpivot_y;
        let e = new_px - (a * next_w * ox + c * next_h * oy);
        let f = new_py - (b * next_w * ox + d * next_h * oy);
        Self::from_local_and_matrix(
            (next_w, next_h),
            [a, b, c, d, e, f],
            self.eligibility,
            self.paint_rank,
        )
        .with_self_linear(self.self_linear)
        .with_origin_frac(self.origin_frac)
        .with_original_metrics(self)
    }

    pub(super) fn map_local_point(&self, lx: f64, ly: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.matrix;
        (a * lx + c * ly + e, b * lx + d * ly + f)
    }

    /// Oriented bounding box `(rect_about_center, rotation_degrees)` whose rotated corners
    /// land directly on `self.corners` for any 2D rotation/scale/translation transform
    /// (including CSS `rotate: 45deg`, `transform: rotate(45deg)`, and nested transforms).
    pub(super) fn oriented_box(&self) -> (Rect, f64) {
        let [tl, tr, _br, bl] = self.corners;
        let ux = tr.0 - tl.0;
        let uy = tr.1 - tl.1;
        let vx = bl.0 - tl.0;
        let vy = bl.1 - tl.1;
        let w = ux.hypot(uy);
        let h = vx.hypot(vy);
        if !w.is_finite() || !h.is_finite() || w < 1e-6 || h < 1e-6 {
            return (self.unrotated_rect_about_center(), 0.0);
        }
        let rot = uy.atan2(ux).to_degrees();
        let rot = if rot.abs() < 1e-4 { 0.0 } else { rot };
        let (cx, cy) = self.center();
        (
            Rect {
                x: cx - w * 0.5,
                y: cy - h * 0.5,
                width: w,
                height: h,
            },
            rot,
        )
    }

    pub(super) fn translated(&self, dx: f64, dy: f64) -> Self {
        let mut next = *self;
        for corner in &mut next.corners {
            corner.0 += dx;
            corner.1 += dy;
        }
        next.matrix[4] += dx;
        next.matrix[5] += dy;
        next
    }

    pub(super) fn with_local_size_delta(&self, dx: f64, dy: f64, dw: f64, dh: f64) -> Self {
        let next_w = (self.local_size.0 + dw).max(1.);
        let next_h = (self.local_size.1 + dh).max(1.);
        let (old_cx, old_cy) = self.center();
        let new_cx = old_cx + dx + dw * 0.5;
        let new_cy = old_cy + dy + dh * 0.5;
        let [a, b, c, d, _, _] = self.matrix;
        let e = new_cx - (a * next_w + c * next_h) * 0.5;
        let f = new_cy - (b * next_w + d * next_h) * 0.5;
        Self::from_local_and_matrix(
            (next_w, next_h),
            [a, b, c, d, e, f],
            self.eligibility,
            self.paint_rank,
        )
    }

    /// Combines multiple child quads into an axis-aligned enclosing `SceneQuad`
    /// (used for auto-fit `ElementKind::Group` bounds derived from surviving children).
    pub(super) fn union_aabb(
        quads: impl IntoIterator<Item = SceneQuad>,
        eligibility: PickEligibility,
        paint_rank: u32,
    ) -> Option<Self> {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        let mut any = false;
        for quad in quads {
            if quad.eligibility == PickEligibility::HiddenInDom {
                continue;
            }
            for (x, y) in quad.corners {
                if x.is_finite() && y.is_finite() {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                    any = true;
                }
            }
        }
        if !any {
            return None;
        }
        Some(Self::from_rect(
            Rect {
                x: min_x,
                y: min_y,
                width: (max_x - min_x).max(0.),
                height: (max_y - min_y).max(0.),
            },
            eligibility,
            paint_rank,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn scene_quad_maps_rotated_and_translated_corners_without_aabb_inversion() {
        // Element at (100, 50) sized 410x200 with a corner-anchored resize + 45deg rotation.
        let rect = Rect {
            x: 100.,
            y: 50.,
            width: 410.,
            height: 200.,
        };
        let center = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
        let local = Matrix2D::translate(37., -19.)
            .compose(Matrix2D::rotate(45.0))
            .compose(Matrix2D::scale(1.25, 0.8));
        let world_from_rect = local.about(center);
        let quad = SceneQuad::from_rect_and_matrix(
            rect,
            world_from_rect,
            PickEligibility::Pickable,
            3,
        );
        let expected = [
            world_from_rect.point((rect.x, rect.y)),
            world_from_rect.point((rect.x + rect.width, rect.y)),
            world_from_rect.point((rect.x + rect.width, rect.y + rect.height)),
            world_from_rect.point((rect.x, rect.y + rect.height)),
        ];
        let vm = quad.visual_matrix();
        let lr = quad.local_rect();
        let mapped = [
            vm.point((lr.x, lr.y)),
            vm.point((lr.x + lr.width, lr.y)),
            vm.point((lr.x + lr.width, lr.y + lr.height)),
            vm.point((lr.x, lr.y + lr.height)),
        ];
        for i in 0..4 {
            assert!(approx(quad.corners[i].0, expected[i].0));
            assert!(approx(quad.corners[i].1, expected[i].1));
            assert!(approx(mapped[i].0, expected[i].0));
            assert!(approx(mapped[i].1, expected[i].1));
        }
    }

    #[test]
    fn scene_quad_from_corners_reconstructs_exact_affine_matrix_for_nested_and_mirrored() {
        let local_size = (240., 120.);
        // Mirrored X + 30 deg rotation + world translation
        let rad = 30_f64.to_radians();
        let (s, c) = rad.sin_cos();
        let matrix = [-c, -s, -s, c, 320., 180.];
        let original = SceneQuad::from_local_and_matrix(
            local_size,
            matrix,
            PickEligibility::Pickable,
            7,
        );
        let rebuilt = SceneQuad::from_corners(
            original.corners,
            local_size,
            PickEligibility::Pickable,
            7,
        );
        for i in 0..6 {
            assert!(approx(original.matrix[i], rebuilt.matrix[i]));
        }
        assert!(approx(rebuilt.center().0, original.center().0));
        assert!(approx(rebuilt.center().1, original.center().1));
    }

    #[test]
    fn scene_quad_union_aabb_shrinks_when_outermost_child_removed() {
        let a = SceneQuad::from_rect(
            Rect { x: 40., y: 50., width: 100., height: 60. },
            PickEligibility::Pickable,
            1,
        );
        let b = SceneQuad::from_rect(
            Rect { x: 260., y: 180., width: 80., height: 40. },
            PickEligibility::Pickable,
            2,
        );
        let full = SceneQuad::union_aabb([a, b], PickEligibility::Pickable, 0).unwrap();
        assert_eq!(
            full.aabb(),
            Rect { x: 40., y: 50., width: 300., height: 170. }
        );
        let shrunk = SceneQuad::union_aabb([a], PickEligibility::Pickable, 0).unwrap();
        assert_eq!(
            shrunk.aabb(),
            Rect { x: 40., y: 50., width: 100., height: 60. }
        );
    }

    #[test]
    fn oriented_box_recovers_css_rotation_and_corners_for_select_handles() {
        let css_rect = Rect { x: 490., y: 470., width: 240., height: 160. };
        let center = (css_rect.x + css_rect.width * 0.5, css_rect.y + css_rect.height * 0.5);
        let quad = SceneQuad::from_rect_and_matrix(
            css_rect,
            Matrix2D::rotate(45.0).about(center),
            PickEligibility::Pickable,
            0,
        );
        let (obb, rot) = quad.oriented_box();
        assert!(approx(rot, 45.0));
        assert!(approx(obb.x, css_rect.x));
        assert!(approx(obb.y, css_rect.y));
        assert!(approx(obb.width, css_rect.width));
        assert!(approx(obb.height, css_rect.height));
    }

    #[test]
    fn nested_nonuniform_scale_and_child_rotation_preserves_parallelogram_handles() {
        // Parent: rotate(20deg) scale(1.7, 1); Child: 240.5x160 rotate(30deg).
        let parent = Matrix2D::rotate(20.0).compose(Matrix2D::scale(1.7, 1.0));
        let child_local = Matrix2D::rotate(30.0);
        let combined = parent.compose(child_local);
        let child_rect = Rect { x: 40., y: 35., width: 240.5, height: 160. };
        let quad = SceneQuad::from_rect_and_matrix(
            child_rect,
            combined,
            PickEligibility::Pickable,
            1,
        );
        // Adjacent edges must NOT be orthogonal (it is a sheared parallelogram).
        let [tl, tr, br, bl] = quad.corners;
        let dot = (tr.0 - tl.0) * (bl.0 - tl.0) + (tr.1 - tl.1) * (bl.1 - tl.1);
        assert!(dot.abs() > 1000.0, "expected sheared parallelogram, got dot={dot}");
        // All 4 corner handles and 4 edge midpoints must match the exact parallelogram corners/midpoints.
        assert_eq!(quad.handle_point((-1, -1)), tl);
        assert_eq!(quad.handle_point((1, -1)), tr);
        assert_eq!(quad.handle_point((1, 1)), br);
        assert_eq!(quad.handle_point((-1, 1)), bl);
        assert!(approx(quad.handle_point((0, -1)).0, (tl.0 + tr.0) * 0.5));
        assert!(approx(quad.handle_point((0, -1)).1, (tl.1 + tr.1) * 0.5));
        assert_eq!(quad.handle_at(tl, 4.0, true), Some((-1, -1)));
        assert_eq!(quad.handle_at(br, 4.0, true), Some((1, 1)));
        // Thin bar at low zoom: clicking right midpoint must pick (1, 0), not top-right (1, -1).
        let thin = SceneQuad::from_rect(
            Rect { x: 180., y: 240., width: 320., height: 28. },
            PickEligibility::Pickable,
            0,
        );
        assert_eq!(thin.handle_at((500., 254.), 7. / 0.32, true), Some((1, 0)));
    }

    #[test]
    fn nested_parallelogram_side_resize_anchors_opposite_edge_and_matches_projection() {
        // Parent: rotate(20deg) scale(1.7, 1); Child: 240.5x160 rotate(30deg).
        let parent = Matrix2D::rotate(20.0).compose(Matrix2D::scale(1.7, 1.0));
        let child_own = Matrix2D::rotate(30.0);
        let combined = parent.compose(child_own);
        let child_rect = Rect { x: 40., y: 35., width: 240.5, height: 160. };
        let own_rad = 30.0_f64.to_radians();
        let (os, oc) = own_rad.sin_cos();
        let quad = SceneQuad::from_rect_and_matrix(
            child_rect,
            combined,
            PickEligibility::Pickable,
            1,
        )
        .with_self_linear([oc, os, -os, oc]);

        // Pull right edge (1, 0) outward along its local +X world direction by +40 local px.
        let world_delta = (quad.matrix[0] * 40.0, quad.matrix[1] * 40.0);
        let (resized, (pdx, pdy), (nw, nh)) =
            quad.resize_from_world_delta((1, 0), world_delta, false, false);
        assert!(approx(nw, 280.5));
        assert!(approx(nh, 160.0));
        // Opposite (left) edge corners TL and BL must remain anchored to < 1e-4 px.
        assert!(approx(resized.corners[0].0, quad.corners[0].0));
        assert!(approx(resized.corners[0].1, quad.corners[0].1));
        assert!(approx(resized.corners[3].0, quad.corners[3].0));
        assert!(approx(resized.corners[3].1, quad.corners[3].1));
        // Optimistic projection from (pdx, pdy, nw, nh) must match `resized` identically!
        let projected = quad.projected_by_parent_delta(pdx, pdy, Some((nw, nh)));
        for i in 0..4 {
            assert!(approx(projected.corners[i].0, resized.corners[i].0));
            assert!(approx(projected.corners[i].1, resized.corners[i].1));
        }

        // Pull bottom edge (0, 1) inward along local -Y by -30 local px.
        let inward_y = (-quad.matrix[2] * 30.0, -quad.matrix[3] * 30.0);
        let (shrunk, (pdx2, pdy2), (nw2, nh2)) =
            quad.resize_from_world_delta((0, 1), inward_y, false, false);
        assert!(approx(nw2, 240.5));
        assert!(approx(nh2, 130.0));
        // Top edge (TL, TR) stays anchored.
        assert!(approx(shrunk.corners[0].0, quad.corners[0].0));
        assert!(approx(shrunk.corners[0].1, quad.corners[0].1));
        assert!(approx(shrunk.corners[1].0, quad.corners[1].0));
        assert!(approx(shrunk.corners[1].1, quad.corners[1].1));
        let projected2 = quad.projected_by_parent_delta(pdx2, pdy2, Some((nw2, nh2)));
        for i in 0..4 {
            assert!(approx(projected2.corners[i].0, shrunk.corners[i].0));
            assert!(approx(projected2.corners[i].1, shrunk.corners[i].1));
        }

        // Local-space rotation preview must match M_parent * R(30) * R(45) around the same center.
        let rot_preview = quad.rotated_about_center(45.0);
        let expected_rot = parent
            .compose(Matrix2D::rotate(75.0))
            .about((child_rect.x + child_rect.width * 0.5, child_rect.y + child_rect.height * 0.5));
        let expected_quad = SceneQuad::from_rect_and_matrix(
            child_rect,
            expected_rot,
            PickEligibility::Pickable,
            1,
        );
        // Same center and same relative edge vectors as CSS rotate(30deg) + transform: rotate(45deg).
        let (rcx, rcy) = rot_preview.center();
        let (ecx, ecy) = expected_quad.center();
        for i in 0..4 {
            assert!(approx(rot_preview.corners[i].0 - rcx, expected_quad.corners[i].0 - ecx));
            assert!(approx(rot_preview.corners[i].1 - rcy, expected_quad.corners[i].1 - ecy));
        }

        // Off-center transform-origin (0, 0) + child nonuniform scale(1.5, 0.75):
        // top-left corner (0, 0) must stay fixed under local rotation.
        let scaled_combined = parent
            .compose(child_own)
            .compose(Matrix2D::scale(1.5, 0.75));
        let origin_zero = SceneQuad::from_rect_and_matrix(
            child_rect,
            scaled_combined,
            PickEligibility::Pickable,
            1,
        )
        .with_origin_frac((0.0, 0.0));
        let rot_zero = origin_zero.rotated_about_center(45.0);
        assert!(approx(rot_zero.corners[0].0, origin_zero.corners[0].0));
        assert!(approx(rot_zero.corners[0].1, origin_zero.corners[0].1));
    }
}
