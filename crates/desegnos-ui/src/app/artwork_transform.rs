use super::*;
use desegnos_core::{ArtworkTransform as Matrix, LayerAffine};

type Pt = (f64, f64);
type Target = (Uuid, Uuid);

const HANDLE_RADIUS: f64 = 7.;
const CROP_HANDLE_RADIUS: f64 = 10.;
const CROP_EDGE_HALF: f64 = 7.;
const CROP_MIN_SPAN_PCT: f64 = 2.;
const ROTATE_REACH: f64 = 25.;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct CropInset {
    pub(super) top: f64,
    pub(super) right: f64,
    pub(super) bottom: f64,
    pub(super) left: f64,
}

impl CropInset {
    pub(super) fn is_cropped(self) -> bool {
        self.top > 0.05 || self.right > 0.05 || self.bottom > 0.05 || self.left > 0.05
    }

    fn clamped(self) -> Self {
        let mut left = self.left.clamp(0., 100. - CROP_MIN_SPAN_PCT);
        let mut right = self.right.clamp(0., 100. - CROP_MIN_SPAN_PCT);
        if left + right > 100. - CROP_MIN_SPAN_PCT {
            let excess = left + right - (100. - CROP_MIN_SPAN_PCT);
            left = (left - excess * 0.5).max(0.);
            right = (right - excess * 0.5).max(0.);
        }
        let mut top = self.top.clamp(0., 100. - CROP_MIN_SPAN_PCT);
        let mut bottom = self.bottom.clamp(0., 100. - CROP_MIN_SPAN_PCT);
        if top + bottom > 100. - CROP_MIN_SPAN_PCT {
            let excess = top + bottom - (100. - CROP_MIN_SPAN_PCT);
            top = (top - excess * 0.5).max(0.);
            bottom = (bottom - excess * 0.5).max(0.);
        }
        Self {
            top: (top * 100.).round() / 100.,
            right: (right * 100.).round() / 100.,
            bottom: (bottom * 100.).round() / 100.,
            left: (left * 100.).round() / 100.,
        }
    }

    fn to_vector_path(self) -> desegnos_core::VectorPath {
        let x0 = (self.left / 100.).clamp(0., 1.);
        let y0 = (self.top / 100.).clamp(0., 1.);
        let x1 = (1. - self.right / 100.).clamp(x0, 1.);
        let y1 = (1. - self.bottom / 100.).clamp(y0, 1.);
        desegnos_core::VectorPath {
            nodes: vec![
                desegnos_core::PathNode::corner(x0, y0),
                desegnos_core::PathNode::corner(x1, y0),
                desegnos_core::PathNode::corner(x1, y1),
                desegnos_core::PathNode::corner(x0, y1),
            ],
            closed: true,
        }
    }
}

fn parse_crop_length_pct(token: &str, span: f64) -> Option<f64> {
    let token = token.trim();
    if token == "0" {
        return Some(0.);
    }
    if let Some(pct) = token.strip_suffix('%') {
        return pct.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    }
    if let Some(px) = token.strip_suffix("px") {
        let px = px.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
        return Some(if span > 1e-6 { px / span * 100. } else { 0. });
    }
    None
}

pub(super) fn parse_css_crop_inset(
    raw: &str,
    width: f64,
    height: f64,
) -> Option<(CropInset, Option<String>)> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.is_empty() || lower == "none" {
        return Some((CropInset::default(), None));
    }
    let start = lower.strip_prefix("inset(")?;
    let end_idx = start.rfind(')')?;
    let inner = &trimmed["inset(".len().."inset(".len() + end_idx];
    let lower_inner = inner.to_ascii_lowercase();
    let (box_part, round_part) = if let Some(at) = lower_inner.find(" round ") {
        let round = inner[at + " round ".len()..].trim();
        (
            inner[..at].trim(),
            (!round.is_empty()).then(|| round.to_owned()),
        )
    } else {
        (inner.trim(), None)
    };
    let tokens: Vec<&str> = box_part.split_whitespace().collect();
    if tokens.is_empty() || tokens.len() > 4 {
        return None;
    }
    let (t_tok, r_tok, b_tok, l_tok) = match tokens.len() {
        1 => (tokens[0], tokens[0], tokens[0], tokens[0]),
        2 => (tokens[0], tokens[1], tokens[0], tokens[1]),
        3 => (tokens[0], tokens[1], tokens[2], tokens[1]),
        _ => (tokens[0], tokens[1], tokens[2], tokens[3]),
    };
    let inset = CropInset {
        top: parse_crop_length_pct(t_tok, height)?,
        right: parse_crop_length_pct(r_tok, width)?,
        bottom: parse_crop_length_pct(b_tok, height)?,
        left: parse_crop_length_pct(l_tok, width)?,
    }
    .clamped();
    Some((inset, round_part))
}

fn format_pct(value: f64) -> String {
    let rounded = (value * 100.).round() / 100.;
    if rounded.abs() < 0.005 {
        return "0%".into();
    }
    let text = format!("{rounded:.2}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    format!("{trimmed}%")
}

pub(super) fn format_css_crop_inset(inset: CropInset, round: Option<&str>) -> Option<String> {
    let inset = inset.clamped();
    let round = round.map(str::trim).filter(|s| !s.is_empty());
    if !inset.is_cropped() && round.is_none() {
        return None;
    }
    let core = format!(
        "{} {} {} {}",
        format_pct(inset.top),
        format_pct(inset.right),
        format_pct(inset.bottom),
        format_pct(inset.left)
    );
    Some(match round {
        Some(r) => format!("inset({core} round {r})"),
        None => format!("inset({core})"),
    })
}

fn crop_preview_css(
    id: Uuid,
    inset: CropInset,
    round: Option<&str>,
    picture_wrapped: bool,
) -> String {
    let val = format_css_crop_inset(inset, round).unwrap_or_else(|| "none".into());
    if picture_wrapped {
        format!(
            "[data-d=\"{id}\"] > img,[data-desegnos-id=\"{id}\"] > img{{clip-path:{val}!important;}}"
        )
    } else {
        format!("[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"]{{clip-path:{val}!important;}}")
    }
}

fn point_to_segment_distance(p: Pt, a: Pt, b: Pt) -> f64 {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let len_sq = vx * vx + vy * vy;
    if len_sq < 1e-9 {
        return (p.0 - a.0).hypot(p.1 - a.1);
    }
    let t = (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / len_sq).clamp(0., 1.);
    (p.0 - (a.0 + vx * t)).hypot(p.1 - (a.1 + vy * t))
}

pub(super) fn rotation_pointer(position: Point<Pixels>, angle: f64) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (sin, cos) = (angle as f32).sin_cos();
            let at = |x: f32, y: f32| bounds.origin
                + point(px(11. + x * cos - y * sin), px(11. + x * sin + y * cos));
            for (halo, color) in [(1., rgb(0xffffff)), (0., rgb(0x101010))] {
                let mut arc = PathBuilder::stroke(px(1.65 + halo * 2.));
                arc.move_to(at(-5., 3.5));
                arc.cubic_bezier_to(at(3.5, -5.), at(-5., -1.5), at(-1.5, -5.));
                if let Ok(path) = arc.build() {
                    window.paint_path(path, color);
                }
                let wing = 2. + halo;
                let tail = 2.35 - halo;
                let tip = 6.5 + halo;
                let mut tips = PathBuilder::fill();
                tips.move_to(at(-5. - wing, tail));
                tips.line_to(at(-5., tip));
                tips.line_to(at(-5. + wing, tail));
                tips.close();
                tips.move_to(at(tail, -5. - wing));
                tips.line_to(at(tip, -5.));
                tips.line_to(at(tail, -5. + wing));
                tips.close();
                if let Ok(path) = tips.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .absolute()
    .left(position.x - px(11.))
    .top(position.y - px(11.))
    .size(px(22.))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Pointer {
    Native(CursorStyle),
    Rotate(f64),
}

impl Pointer {
    pub(super) fn native(self) -> CursorStyle {
        match self {
            Self::Native(cursor) => cursor,
            Self::Rotate(_) => CursorStyle::None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Free,
    Rotate,
    Shear,
    Distort,
    Perspective,
    Crop,
}

impl Mode {
    pub(super) const ALL: [Self; 6] = [
        Self::Free,
        Self::Rotate,
        Self::Shear,
        Self::Distort,
        Self::Perspective,
        Self::Crop,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Free => "Free Transform",
            Self::Rotate => "Rotate",
            Self::Shear => "Shear",
            Self::Distort => "Distort",
            Self::Perspective => "Perspective",
            Self::Crop => "Crop",
        }
    }

    pub(super) fn short_label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Rotate => "Rotate",
            Self::Shear => "Shear",
            Self::Distort => "Distort",
            Self::Perspective => "Perspective",
            Self::Crop => "Crop",
        }
    }

    fn handles(self) -> Vec<Handle> {
        if self == Self::Crop {
            return CROP_HANDLES.into_iter().map(|(x, y)| Handle::Crop(x, y)).collect();
        }
        if self == Self::Shear {
            return vec![
                Handle::ShearX(-1),
                Handle::ShearY(1),
                Handle::ShearX(1),
                Handle::ShearY(-1),
            ];
        }
        CORNERS
            .into_iter()
            .map(|(x, y)| match self {
                Self::Free => Handle::Scale(x, y),
                Self::Rotate => Handle::RotateCorner(x, y),
                Self::Distort => Handle::Warp(x, y, false),
                Self::Perspective => Handle::Warp(x, y, true),
                Self::Shear | Self::Crop => unreachable!(),
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    Move,
    Pivot,
    Scale(i8, i8),
    ShearX(i8),
    ShearY(i8),
    RotateCorner(i8, i8),
    Warp(i8, i8, bool),
    Crop(i8, i8),
}

const CORNERS: [(i8, i8); 4] = [(-1, -1), (1, -1), (1, 1), (-1, 1)];
const CROP_HANDLES: [(i8, i8); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
];

pub(super) fn center(rect: Rect) -> Pt {
    (rect.x + rect.width / 2., rect.y + rect.height / 2.)
}

fn corner(rect: Rect, x: i8, y: i8) -> Pt {
    let (cx, cy) = center(rect);
    (
        cx + f64::from(x) * rect.width / 2.,
        cy + f64::from(y) * rect.height / 2.,
    )
}

fn corners(rect: Rect) -> [Pt; 4] {
    CORNERS.map(|(x, y)| corner(rect, x, y))
}

fn sub(a: Pt, b: Pt) -> Pt {
    (a.0 - b.0, a.1 - b.1)
}

impl Hit {
    fn visual_matrix(&self) -> Matrix {
        self.visual.as_deref().copied().unwrap_or(Matrix::IDENTITY)
    }

    pub(super) fn contains_world(&self, point: Pt) -> bool {
        let point = self
            .visual
            .as_deref()
            .and_then(|m| m.inverse())
            .map_or(point, |m| m.point(point));
        super::canvas_edit::world_contains(self.rect, point.0, point.1)
    }
}

#[derive(Clone, Copy)]
struct Frame {
    target: Target,
    rect: Rect,
    axes: Matrix,
    pivot: Option<Pt>,
    pivot_scale: bool,
}

impl Frame {
    fn crop_rect(self, inset: CropInset) -> Rect {
        let inset = inset.clamped();
        let x0 = self.rect.x + self.rect.width * (inset.left / 100.);
        let y0 = self.rect.y + self.rect.height * (inset.top / 100.);
        let w = (self.rect.width * ((100. - inset.left - inset.right) / 100.)).max(1.);
        let h = (self.rect.height * ((100. - inset.top - inset.bottom) / 100.)).max(1.);
        Rect { x: x0, y: y0, width: w, height: h }
    }

    fn crop_point(self, inset: CropInset, x: i8, y: i8) -> Pt {
        self.axes.point(corner(self.crop_rect(inset), x, y))
    }

    fn crop_handle_at(self, inset: CropInset, pointer: Pt, zoom: f64) -> Option<Handle> {
        let distance = |p: Pt| {
            let (dx, dy) = sub(pointer, p);
            dx.hypot(dy) * zoom
        };
        if let Some((handle, _)) = CROP_HANDLES
            .into_iter()
            .map(|(x, y)| (Handle::Crop(x, y), distance(self.crop_point(inset, x, y))))
            .filter(|&(_, d)| d <= CROP_HANDLE_RADIUS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
        {
            return Some(handle);
        }
        let edges = [
            (Handle::Crop(0, -1), (-1, -1), (1, -1)),
            (Handle::Crop(1, 0), (1, -1), (1, 1)),
            (Handle::Crop(0, 1), (1, 1), (-1, 1)),
            (Handle::Crop(-1, 0), (-1, 1), (-1, -1)),
        ];
        edges
            .into_iter()
            .map(|(handle, a, b)| {
                let pa = self.crop_point(inset, a.0, a.1);
                let pb = self.crop_point(inset, b.0, b.1);
                (handle, point_to_segment_distance(pointer, pa, pb) * zoom)
            })
            .filter(|&(_, d)| d <= CROP_EDGE_HALF)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(handle, _)| handle)
    }

    fn crop_operation(
        self,
        initial: CropInset,
        x: i8,
        y: i8,
        start: Pt,
        now: Pt,
        keep_ratio: bool,
        symmetric: bool,
    ) -> CropInset {
        let Some(inverse) = self.axes.inverse() else {
            return initial;
        };
        let (dx, dy) = sub(inverse.point(now), inverse.point(start));
        let dx_pct = if self.rect.width > 1e-6 {
            dx / self.rect.width * 100.
        } else {
            0.
        };
        let dy_pct = if self.rect.height > 1e-6 {
            dy / self.rect.height * 100.
        } else {
            0.
        };
        let mut next = initial;
        if x < 0 {
            let max_left = (100. - CROP_MIN_SPAN_PCT - initial.right).max(0.);
            let delta = (initial.left + dx_pct).clamp(0., max_left) - initial.left;
            next.left = initial.left + delta;
            if symmetric {
                next.right = (initial.right + delta).clamp(0., 100. - CROP_MIN_SPAN_PCT - next.left);
            }
        } else if x > 0 {
            let max_right = (100. - CROP_MIN_SPAN_PCT - initial.left).max(0.);
            let delta = (initial.right - dx_pct).clamp(0., max_right) - initial.right;
            next.right = initial.right + delta;
            if symmetric {
                next.left = (initial.left + delta).clamp(0., 100. - CROP_MIN_SPAN_PCT - next.right);
            }
        }
        if y < 0 {
            let max_top = (100. - CROP_MIN_SPAN_PCT - initial.bottom).max(0.);
            let delta = (initial.top + dy_pct).clamp(0., max_top) - initial.top;
            next.top = initial.top + delta;
            if symmetric {
                next.bottom =
                    (initial.bottom + delta).clamp(0., 100. - CROP_MIN_SPAN_PCT - next.top);
            }
        } else if y > 0 {
            let max_bottom = (100. - CROP_MIN_SPAN_PCT - initial.top).max(0.);
            let delta = (initial.bottom - dy_pct).clamp(0., max_bottom) - initial.bottom;
            next.bottom = initial.bottom + delta;
            if symmetric {
                next.top = (initial.top + delta).clamp(0., 100. - CROP_MIN_SPAN_PCT - next.bottom);
            }
        }
        if keep_ratio && x != 0 && y != 0 && self.rect.width > 1e-6 && self.rect.height > 1e-6 {
            let orig_w = self.rect.width * ((100. - initial.left - initial.right) / 100.).max(0.01);
            let orig_h = self.rect.height * ((100. - initial.top - initial.bottom) / 100.).max(0.01);
            let ratio = orig_w / orig_h;
            let cur_w = self.rect.width * ((100. - next.left - next.right) / 100.).max(0.01);
            let target_h_pct = (cur_w / ratio / self.rect.height * 100.).clamp(CROP_MIN_SPAN_PCT, 100.);
            if symmetric {
                let total_v = (100. - target_h_pct).clamp(0., 100. - CROP_MIN_SPAN_PCT);
                let center_v = (initial.top + (100. - initial.bottom)) * 0.5;
                let half = target_h_pct * 0.5;
                next.top = (center_v - half).clamp(0., total_v);
                next.bottom = (100. - (center_v + half)).clamp(0., 100. - CROP_MIN_SPAN_PCT - next.top);
            } else if y < 0 {
                next.top = (100. - initial.bottom - target_h_pct).clamp(0., 100. - CROP_MIN_SPAN_PCT - initial.bottom);
            } else {
                next.bottom = (100. - initial.top - target_h_pct).clamp(0., 100. - CROP_MIN_SPAN_PCT - initial.top);
            }
        }
        next.clamped()
    }

    fn point(self, handle: Handle) -> Pt {
        let at = match handle {
            Handle::Scale(x, y) | Handle::RotateCorner(x, y) | Handle::Warp(x, y, _) => {
                corner(self.rect, x, y)
            }
            Handle::Crop(x, y) => corner(self.rect, x, y),
            Handle::ShearX(y) => corner(self.rect, 0, y),
            Handle::ShearY(x) => corner(self.rect, x, 0),
            Handle::Move => center(self.rect),
            Handle::Pivot => self.pivot.unwrap_or_else(|| center(self.rect)),
        };
        self.axes.point(at)
    }

    fn handle_at(self, mode: Mode, pointer: Pt, zoom: f64) -> Option<Handle> {
        let distance = |p| {
            let (dx, dy) = sub(pointer, p);
            dx.hypot(dy) * zoom
        };
        if self.pivot.is_some() && mode != Mode::Crop && distance(self.point(Handle::Pivot)) <= HANDLE_RADIUS {
            return Some(Handle::Pivot);
        }
        if let Some((handle, _)) = mode
            .handles()
            .into_iter()
            .map(|handle| (handle, distance(self.point(handle))))
            .filter(|&(_, distance)| distance <= HANDLE_RADIUS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
        {
            return Some(handle);
        }
        if mode == Mode::Crop {
            return None;
        }
        let (x, y) = self.axes.inverse()?.point(pointer);
        if super::canvas_edit::world_contains(self.rect, x, y) {
            return None;
        }
        CORNERS.into_iter().map(|(x, y)| Handle::RotateCorner(x, y))
            .map(|handle| (handle, distance(self.point(handle))))
            .filter(|&(_, distance)| distance <= ROTATE_REACH)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(handle, _)| handle)
    }

    fn pointer(self, handle: Handle) -> Pointer {
        let pivot = self.axes.point(center(self.rect));
        let a = sub(self.axes.point(corner(self.rect, 1, 0)), pivot);
        let b = sub(self.axes.point(corner(self.rect, 0, 1)), pivot);
        let direction = match handle {
            Handle::Scale(x, y) | Handle::Crop(x, y) => {
                let x = f64::from(x) / a.0.hypot(a.1).max(1e-6);
                let y = f64::from(y) / b.0.hypot(b.1).max(1e-6);
                (a.0 * x + b.0 * y, a.1 * x + b.1 * y)
            }
            Handle::ShearX(_) => a,
            Handle::ShearY(_) => b,
            Handle::Move => return Pointer::Native(CursorStyle::OpenHand),
            Handle::Pivot => return Pointer::Native(CursorStyle::Crosshair),
            Handle::RotateCorner(x, y) => {
                let here = self.point(handle);
                let along_x = sub(here, self.point(Handle::RotateCorner(-x, y)));
                let along_y = sub(here, self.point(Handle::RotateCorner(x, -y)));
                let len_x = along_x.0.hypot(along_x.1).max(1e-6);
                let len_y = along_y.0.hypot(along_y.1).max(1e-6);
                let outward_x = along_x.0 / len_x + along_y.0 / len_y;
                let outward_y = along_x.1 / len_x + along_y.1 / len_y;
                return Pointer::Rotate(outward_y.atan2(outward_x) + 3. * std::f64::consts::FRAC_PI_4);
            }
            Handle::Warp(_, _, _) => return Pointer::Native(CursorStyle::Crosshair),
        };
        Pointer::Native(match ((direction.1.atan2(direction.0).to_degrees() / 45.).round() as i32).rem_euclid(4) {
            0 => CursorStyle::ResizeLeftRight,
            1 => CursorStyle::ResizeUpLeftDownRight,
            2 => CursorStyle::ResizeUpDown,
            _ => CursorStyle::ResizeUpRightDownLeft,
        })
    }

    fn pivot_at(self, pointer: Pt, snap: bool) -> Option<Pt> {
        let local = self.axes.inverse()?.point(pointer);
        let fraction = |value: f64, start: f64, extent: f64| {
            let n = ((value-start)/extent.max(0.001)).clamp(-100.,100.);
            if snap { (n*2.).round().clamp(0.,2.)/2. } else { n }
        };
        let x = fraction(local.0,self.rect.x,self.rect.width);
        let y = fraction(local.1,self.rect.y,self.rect.height);
        Some((self.rect.x+x*self.rect.width,self.rect.y+y*self.rect.height))
    }

    fn operation(self, handle: Handle, start: Pt, now: Pt, snap: bool) -> Matrix {
        if matches!(handle, Handle::RotateCorner(_, _)) {
            let pivot = self.point(Handle::Pivot);
            let (x1, y1) = sub(start, pivot);
            let (x2, y2) = sub(now, pivot);
            if x2.hypot(y2) < 1e-6 {
                return Matrix::IDENTITY;
            }
            let angle = (y2.atan2(x2) - y1.atan2(x1)).to_degrees();
            return Matrix::rotate(if snap {
                (angle / 15.).round() * 15.
            } else {
                angle
            })
            .about(pivot);
        }
        let Some(inverse) = self.axes.inverse() else {
            return Matrix::IDENTITY;
        };
        let (dx, dy) = sub(inverse.point(now), inverse.point(start));
        let local = match handle {
            Handle::Scale(x, y) => {
                let anchor = if self.pivot_scale {
                    self.pivot.unwrap_or_else(|| corner(self.rect,-x,-y))
                } else { corner(self.rect, -x, -y) };
                let (w, h) = sub(corner(self.rect, x, y), anchor);
                let (sx, sy) = if snap {
                    let factor = 1. + (dx * w + dy * h) / (w * w + h * h).max(1.);
                    (factor, factor)
                } else {
                    (
                        if self.pivot_scale {
                            if w.abs() < 1e-6 { 1. } else { 1. + dx / w }
                        } else { 1. + dx / if w.abs() < 1. { f64::from(x) } else { w } },
                        if self.pivot_scale {
                            if h.abs() < 1e-6 { 1. } else { 1. + dy / h }
                        } else { 1. + dy / if h.abs() < 1. { f64::from(y) } else { h } },
                    )
                };
                Matrix::scale(sx.clamp(0.05, 20.), sy.clamp(0.05, 20.)).about(anchor)
            }
            Handle::ShearX(y) => {
                let k = shear_slope(dx * f64::from(y) / self.rect.height.max(1.), snap);
                Matrix::from(LayerAffine([1., 0., k, 1., 0., 0.])).about(corner(self.rect, 0, -y))
            }
            Handle::ShearY(x) => {
                let k = shear_slope(dy * f64::from(x) / self.rect.width.max(1.), snap);
                Matrix::from(LayerAffine([1., k, 0., 1., 0., 0.])).about(corner(self.rect, -x, 0))
            }
            Handle::Warp(x, y, perspective) => {
                let mut quad = corners(self.rect);
                let index = CORNERS.iter().position(|&corner| corner == (x, y)).unwrap();
                if !perspective {
                    quad[index].0 += dx;
                    quad[index].1 += dy;
                } else if dx.abs() >= dy.abs() {
                    quad[index].0 += dx;
                    quad[index ^ 1].0 -= dx;
                } else {
                    quad[index].1 += dy;
                    quad[3 - index].1 -= dy;
                }
                let Some(warp) = Matrix::for_quad(self.rect, quad) else {
                    return Matrix::IDENTITY;
                };
                warp
            }
            Handle::Move | Handle::Pivot | Handle::RotateCorner(_, _) | Handle::Crop(_, _) => unreachable!(),
        };
        self.axes.compose(local).compose(inverse)
    }
}

fn shear_slope(value: f64, snap: bool) -> f64 {
    let value = if snap {
        ((value.atan().to_degrees() / 15.).round() * 15.)
            .to_radians()
            .tan()
    } else {
        value
    };
    value.clamp(-2., 2.)
}

#[derive(Clone)]
struct CropDragState {
    initial: CropInset,
    current: CropInset,
    round: Option<String>,
    picture_wrapped: bool,
}

pub(super) struct ArtworkDrag {
    frame: Frame,
    handle: Handle,
    start: Pt,
    camera: [f64; 3],
    project: Uuid,
    revision: u64,
    origins: Vec<Hit>,
    document_quads: Option<BTreeMap<Uuid, super::scene_quad::SceneQuad>>,
    preview: Matrix,
    pivot_preview: Option<Pt>,
    crop: Option<CropDragState>,
}

fn style_matrix(hit: &Hit, delta: Matrix) -> Option<Matrix> {
    let extra = hit
        .element
        .style
        .artwork_transform
        .unwrap_or(Matrix::IDENTITY);
    let (x, y) = center(hit.rect);
    let to_world = hit.visual_matrix().compose(Matrix::translate(x, y));
    let before_extra = to_world.compose(extra.inverse()?);
    before_extra
        .inverse()?
        .compose(delta)
        .compose(to_world)
        .centered()
        .filter(|matrix| matrix.is_valid() && matrix.fits(hit.rect.width, hit.rect.height))
}

pub(super) fn document_delta(quad: &super::scene_quad::SceneQuad, gesture: Matrix) -> Option<Matrix> {
    let (width, height) = quad.local_size;
    if !quad.basis_exact || width <= 0. || height <= 0. {
        return None;
    }
    let world = Matrix::from(LayerAffine(quad.matrix));
    let corners = [(0., 0.), (width, 0.), (width, height), (0., height)];
    if corners.into_iter().zip(quad.corners).any(|(local, expected)| {
        let measured = world.point(local);
        (measured.0 - expected.0).hypot(measured.1 - expected.1) > 0.01
    }) {
        return None;
    }
    let after = world.inverse()?.compose(gesture).compose(world);
    let centered = after.about((-width / 2., -height / 2.)).centered()?;
    if !centered.fits(width, height) {
        return None;
    }
    let origin = (quad.origin_frac.0 * width, quad.origin_frac.1 * height);
    after.about((-origin.0, -origin.1)).centered().filter(|matrix| matrix.is_valid())
}

impl AppView {
    pub(super) fn activate_artwork_tool(&mut self) {
        if self.tool != "transform" && self.selection().iter().any(|h| h.editable) {
            self.set_tool("transform");
        }
    }

    pub(super) fn toggle_artwork_tool(&mut self) {
        if self.tool == "transform" {
            self.set_tool("select");
        } else {
            self.activate_artwork_tool();
        }
    }

    pub(super) fn artwork_drag_pointer(&self) -> Option<Pointer> {
        self.input_router
            .artwork_drag()
            .map(|drag| drag.frame.pointer(drag.handle))
            .or_else(|| {
                self.input_router.select_rotate_drag().and_then(|_| {
                    match self.artwork_hover {
                        Some(Pointer::Rotate(angle)) => Some(Pointer::Rotate(angle)),
                        _ => Some(Pointer::Native(CursorStyle::ClosedHand)),
                    }
                })
            })
            .or_else(|| {
                (self.tool == "transform"
                    && self
                        .input_router
                        .canvas_drag()
                        .is_some_and(|drag| !drag.pan && !drag.marquee && !drag.origins.is_empty()))
                .then_some(Pointer::Native(CursorStyle::ClosedHand))
            })
    }

    pub(super) fn artwork_body_at(&self, point: Pt) -> bool {
        self.artwork_origins()
            .iter()
            .any(|hit| hit.contains_world(point))
    }

    fn artwork_origins(&self) -> Vec<Hit> {
        let Some((page, _, size)) = self.selected else {
            return vec![];
        };
        let hits: Vec<_> = self
            .selection()
            .into_iter()
            .filter(|h| h.editable && !self.is_dormant_hit(h) && (h.page, h.size) == (page, size))
            .collect();
        let roots = hits.iter()
            .filter(|h| !hits.iter().any(|p| transform::contains(&p.element, h.element.id)))
            .cloned().collect::<Vec<_>>();
        let Some(origins) = self.document_motion_origins(&roots) else {
            return vec![];
        };
        origins.into_owned().into_iter().map(|mut h| {
                if self.cef_canvas.live_quad((h.page, h.size), h.element.id).is_some()
                    || h.element.kind == ElementKind::Group
                {
                    let quad = self.scene_quad_for(&h);
                    h.rect = quad.local_rect();
                    h.visual = Some(Box::new(quad.visual_matrix()));
                }
                h
            })
            .collect()
    }

    fn artwork_frame(&self, origins: &[Hit]) -> Option<Frame> {
        let first = origins.first()?;
        let target = (first.page, first.size);
        if origins.len() == 1 {
            let control = self.pivot_control(first);
            let pivot = control.map(|c| {
                let (x,y) = c.value.local(c.quad.local_size);
                (first.rect.x+x,first.rect.y+y)
            });
            return Some(Frame {
                target,
                rect: first.rect,
                axes: first.visual_matrix(),
                pivot,
                pivot_scale: control.is_some_and(|c| c.active),
            });
        }
        let rect = transform::bounds_rects(origins.iter().map(|hit| {
            let quad = corners(hit.rect).map(|p| hit.visual_matrix().point(p));
            let (mut x1, mut y1) = quad[0];
            let (mut x2, mut y2) = quad[0];
            for (x, y) in quad {
                x1 = x1.min(x);
                y1 = y1.min(y);
                x2 = x2.max(x);
                y2 = y2.max(y);
            }
            Rect {
                x: x1,
                y: y1,
                width: x2 - x1,
                height: y2 - y1,
            }
        }))?;
        Some(Frame {
            target,
            rect,
            axes: Matrix::IDENTITY,
            pivot: std::option::Option::None,
            pivot_scale: false,
        })
    }

    pub(super) fn artwork_crop_target(&self) -> Option<Hit> {
        if self.request_locks_selection() {
            return None;
        }
        let origins = self.artwork_origins();
        let [hit] = origins.as_slice() else {
            return None;
        };
        (hit.editable && hit.element.kind == ElementKind::Image).then(|| hit.clone())
    }

    fn effective_artwork_mode(&self) -> Mode {
        if self.artwork_mode == Mode::Crop && self.artwork_crop_target().is_none() {
            Mode::Free
        } else {
            self.artwork_mode
        }
    }

    pub(super) fn read_artwork_crop_inset(&self, hit: &Hit) -> (CropInset, Option<String>) {
        let project = self.session.project();
        if let Some(size) = project.page(hit.page).ok().and_then(|p| p.size(hit.size))
            && let Some(code) = size.code().filter(|c| !c.html.trim().is_empty())
        {
            let lens = desegnos_core::CascadeLens::for_project(project, code, f64::from(size.width));
            let lens = if let Some(g) = self.inspector_containers((hit.page, hit.size), hit.element.id) {
                lens.with_container_geometry(g)
            } else {
                lens
            };
            if let Some(decl) = lens.get(
                hit.element.id,
                desegnos_core::CascadeState::Default,
                "clip-path",
            ) && let Some(parsed) =
                parse_css_crop_inset(&decl.resolved_value, hit.rect.width, hit.rect.height)
                    .or_else(|| parse_css_crop_inset(&decl.raw_value, hit.rect.width, hit.rect.height))
            {
                return parsed;
            }
            let (_, _, framed_clip) =
                desegnos_core::read_image_framing_css(&code.css, &hit.element.id.to_string());
            if let Some(raw) = framed_clip
                && let Some(parsed) = parse_css_crop_inset(&raw, hit.rect.width, hit.rect.height)
            {
                return parsed;
            }
            return (CropInset::default(), None);
        }
        if let Some(path) = &hit.element.style.clip_path
            && path.nodes.len() == 4
        {
            let min_x = path.nodes.iter().map(|n| n.x).fold(f64::INFINITY, f64::min);
            let max_x = path.nodes.iter().map(|n| n.x).fold(f64::NEG_INFINITY, f64::max);
            let min_y = path.nodes.iter().map(|n| n.y).fold(f64::INFINITY, f64::min);
            let max_y = path.nodes.iter().map(|n| n.y).fold(f64::NEG_INFINITY, f64::max);
            return (
                CropInset {
                    top: (min_y * 100.).clamp(0., 98.),
                    right: ((1. - max_x) * 100.).clamp(0., 98.),
                    bottom: ((1. - max_y) * 100.).clamp(0., 98.),
                    left: (min_x * 100.).clamp(0., 98.),
                }
                .clamped(),
                None,
            );
        }
        (CropInset::default(), None)
    }

    pub(super) fn commit_artwork_crop(
        &mut self,
        hit: &Hit,
        inset: CropInset,
        round: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_locked_hits(std::slice::from_ref(hit), cx) {
            return;
        }
        let next_value = format_css_crop_inset(inset, round);
        if self.is_document_hit(hit) {
            let mut code = self.code_for_layout(hit.page, hit.size);
            let layout_width = self
                .session
                .project()
                .page(hit.page)
                .ok()
                .and_then(|p| p.size(hit.size))
                .map(|sz| f64::from(sz.width))
                .unwrap_or(1440.);
            let geometry = self.cef_canvas.inspected_containers(
                (hit.page, hit.size),
                hit.element.id,
                self.session.project().revision,
            );
            let before_css = code.css.clone();
            let mut candidate = code.clone();
            let applied = desegnos_core::CascadeWriter::apply_inspector_declarations_with_geometry(
                &mut candidate,
                hit.element.id,
                layout_width,
                BTreeMap::from([("clip-path".into(), next_value.clone())]),
                geometry,
            );
            if applied.is_ok() {
                code = candidate;
            } else {
                let fallback_val = next_value.as_deref().unwrap_or("none");
                if let Some(css) = self.authored_property_css(
                    (hit.page, hit.size),
                    hit.element.id,
                    layout_width,
                    &code,
                    "clip-path",
                    fallback_val,
                ) {
                    code.css = css;
                } else {
                    self.set_notice(
                        "Could not update clip-path: a stronger rule wins.",
                        false,
                        cx,
                    );
                    return;
                }
            }
            if code.css != before_css {
                self.execute(
                    Command::SetLayoutCode {
                        page_id: hit.page,
                        size_id: hit.size,
                        code,
                    },
                    cx,
                );
            }
            return;
        }
        let mut style = hit.element.style.clone();
        style.clip_path = inset.is_cropped().then(|| inset.to_vector_path());
        self.execute(
            Command::UpdateElements {
                page_id: hit.page,
                patches: vec![ElementPatch {
                    id: hit.element.id,
                    size_id: Some(hit.size),
                    style: Some(style),
                    ..Default::default()
                }],
            },
            cx,
        );
    }

    pub(super) fn reset_artwork_crop(&mut self, cx: &mut Context<Self>) {
        let Some(hit) = self.artwork_crop_target() else {
            return;
        };
        self.commit_artwork_crop(&hit, CropInset::default(), None, cx);
    }

    fn active_crop_inset(&self, hit: &Hit) -> (CropInset, Option<String>) {
        if let Some(drag) = self.input_router.artwork_drag()
            && let Some(crop) = &drag.crop
            && drag.origins.first().is_some_and(|o| o.element.id == hit.element.id)
        {
            return (crop.current, crop.round.clone());
        }
        self.read_artwork_crop_inset(hit)
    }

    pub(super) fn artwork_handle_at(&self, point: Pt) -> bool {
        if self.tool != "transform" || self.request_locks_selection() {
            return false;
        }
        let mode = self.effective_artwork_mode();
        let origins = self.artwork_origins();
        let Some(frame) = self.artwork_frame(&origins) else {
            return false;
        };
        if mode == Mode::Crop {
            let Some(hit) = origins.first() else {
                return false;
            };
            let (inset, _) = self.active_crop_inset(hit);
            return frame.crop_handle_at(inset, point, self.camera[2]).is_some();
        }
        frame.handle_at(mode, point, self.camera[2]).is_some()
    }

    pub(super) fn artwork_context_at(&self, pointer: Pt) -> bool {
        if self.tool != "transform" {
            return false;
        }
        let mode = self.effective_artwork_mode();
        let origins = self.artwork_origins();
        self.artwork_frame(&origins).is_some_and(|frame| {
            let on_handle = if mode == Mode::Crop {
                origins.first().is_some_and(|hit| {
                    let (inset, _) = self.active_crop_inset(hit);
                    frame.crop_handle_at(inset, pointer, self.camera[2]).is_some()
                })
            } else {
                frame.handle_at(mode, pointer, self.camera[2]).is_some()
            };
            on_handle || origins.iter().any(|h| h.contains_world(pointer))
        })
    }

    pub(super) fn update_artwork_hover(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.tool != "transform" {
            return;
        }
        let mode = self.effective_artwork_mode();
        let pointer = transform::camera_world(self.camera, position);
        let origins = self.artwork_origins();
        let cursor = self.artwork_frame(&origins).and_then(|frame| {
            let handle = if mode == Mode::Crop {
                origins.first().and_then(|hit| {
                    let (inset, _) = self.active_crop_inset(hit);
                    frame.crop_handle_at(inset, pointer, self.camera[2])
                })
            } else {
                frame.handle_at(mode, pointer, self.camera[2])
            };
            handle
                .or_else(|| {
                    (mode != Mode::Crop && origins.iter().any(|h| h.contains_world(pointer)))
                        .then_some(Handle::Move)
                })
                .map(|handle| frame.pointer(handle))
        });
        if self.artwork_hover != cursor || matches!(cursor, Some(Pointer::Rotate(_))) {
            self.artwork_hover = cursor;
            cx.notify();
        }
    }

    pub(super) fn begin_artwork_drag(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.input_router.artwork_drag().is_some() {
            return true;
        }
        if self.request_locks_selection() { return false; }
        let mode = self.effective_artwork_mode();
        let origins = self.artwork_origins();
        let Some(frame) = self.artwork_frame(&origins) else {
            return false;
        };
        let pointer = transform::camera_world(self.camera, position);
        if mode == Mode::Crop {
            let Some(hit) = origins.first() else {
                return false;
            };
            if hit.element.kind != ElementKind::Image || !hit.editable {
                return false;
            }
            let (initial, round) = self.read_artwork_crop_inset(hit);
            let Some(handle) = frame.crop_handle_at(initial, pointer, self.camera[2]) else {
                return false;
            };
            let project = self.session.project();
            let picture_wrapped = project
                .page(hit.page)
                .ok()
                .and_then(|p| p.size(hit.size))
                .and_then(|s| s.code())
                .and_then(|c| c.layer_index().ok())
                .and_then(|idx| idx.get(hit.element.id).map(|e| e.tag == "picture"))
                .unwrap_or(false);
            let drag = ArtworkDrag {
                frame,
                handle,
                start: pointer,
                camera: self.camera,
                project: project.id,
                revision: project.revision,
                origins,
                document_quads: None,
                preview: Matrix::IDENTITY,
                pivot_preview: None,
                crop: Some(CropDragState {
                    initial,
                    current: initial,
                    round,
                    picture_wrapped,
                }),
            };
            self.start_gesture(
                MouseButton::Left,
                super::input_router::GestureKind::Artwork(drag),
            );
            cx.notify();
            return true;
        }
        let Some(handle) = frame.handle_at(mode, pointer, self.camera[2]) else {
            return false;
        };
        let project = self.session.project();
        let document_quads = if origins.iter().any(|hit| self.is_document_hit(hit)) {
            let quads = origins.iter().map(|hit| {
                self.cef_canvas.live_quad((hit.page, hit.size), hit.element.id)
                    .filter(|quad| document_delta(quad, Matrix::IDENTITY).is_some())
                    .map(|quad| (hit.element.id, quad))
            }).collect::<Option<BTreeMap<_, _>>>();
            let Some(quads) = quads else {
                self.set_notice("This transform needs settled, planar artwork.", false, cx);
                return true;
            };
            Some(quads)
        } else { None };
        let drag = ArtworkDrag {
            frame,
            handle,
            start: pointer,
            camera: self.camera,
            project: project.id,
            revision: project.revision,
            origins,
            document_quads,
            preview: Matrix::IDENTITY,
            pivot_preview: None,
            crop: None,
        };
        self.start_gesture(
            MouseButton::Left,
            super::input_router::GestureKind::Artwork(drag),
        );
        cx.notify();
        true
    }

    pub(super) fn move_artwork_drag(
        &mut self,
        position: Point<Pixels>,
        snap: bool,
        symmetric: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let aspect_locked = self.aspect_ratio_locked();
        let Some(drag) = self.input_router.artwork_drag_mut() else {
            return false;
        };
        if let (Handle::Crop(hx, hy), Some(crop)) = (drag.handle, drag.crop.as_mut()) {
            let now = transform::camera_world(drag.camera, position);
            let next = drag
                .frame
                .crop_operation(crop.initial, hx, hy, drag.start, now, snap, symmetric);
            crop.current = next;
            let layout = drag.frame.target;
            let hit = drag.origins.first().cloned();
            let round = crop.round.clone();
            let picture_wrapped = crop.picture_wrapped;
            if let Some(hit) = hit {
                if self.is_document_hit(&hit) {
                    self.web_preview_css = Some((
                        layout,
                        crop_preview_css(hit.element.id, next, round.as_deref(), picture_wrapped),
                    ));
                } else {
                    let mut style = hit.element.style.clone();
                    style.clip_path = next.is_cropped().then(|| next.to_vector_path());
                    let cmd = Command::UpdateElements {
                        page_id: hit.page,
                        patches: vec![ElementPatch {
                            id: hit.element.id,
                            size_id: Some(hit.size),
                            style: Some(style),
                            ..Default::default()
                        }],
                    };
                    if let Some(preview) = Self::preview_project(self.session.project(), vec![cmd]) {
                        self.show_preview(preview, None);
                    }
                }
            }
            cx.notify();
            return true;
        }
        if drag.handle == Handle::Pivot {
            drag.pivot_preview = drag.frame.pivot_at(transform::camera_world(drag.camera,position),snap);
            cx.notify();
            return true;
        }
        let preview = drag.frame.operation(
            drag.handle,
            drag.start,
            transform::camera_world(drag.camera, position),
            snap || (aspect_locked && matches!(drag.handle, Handle::Scale(_, _))),
        );
        let valid = drag.document_quads.as_ref().map_or_else(
            || drag.origins.iter().all(|hit| style_matrix(hit, preview).is_some()),
            |quads| quads.values().all(|quad| document_delta(quad, preview).is_some()),
        );
        if preview.is_identity() || valid {
            drag.preview = preview;
        }
        cx.notify();
        true
    }

    pub(super) fn finish_artwork_drag(
        &mut self,
        position: Point<Pixels>,
        snap: bool,
        symmetric: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.input_router.artwork_drag().is_none() {
            return false;
        }
        let Some(session) = self.input_router.take_gesture() else {
            return false;
        };
        let super::input_router::GestureKind::Artwork(drag) = session.kind else {
            return false;
        };
        self.artwork_hover = None;
        if let (Handle::Crop(hx, hy), Some(crop)) = (drag.handle, drag.crop) {
            self.web_preview_css = None;
            if self.display_project.is_some() {
                self.display_project = None;
                self.refresh();
            }
            cx.notify();
            let current = self.session.project();
            if current.id != drag.project || current.revision != drag.revision {
                self.set_notice("The project changed. Drag the crop handle again.", false, cx);
                return true;
            }
            let end = transform::camera_world(drag.camera, position);
            let (dx, dy) = sub(end, drag.start);
            if dx.hypot(dy) * drag.camera[2] < 2. {
                return true;
            }
            let next = drag
                .frame
                .crop_operation(crop.initial, hx, hy, drag.start, end, snap, symmetric);
            if next != crop.initial
                && let Some(hit) = drag.origins.first()
            {
                self.commit_artwork_crop(hit, next, crop.round.as_deref(), cx);
            }
            return true;
        }
        cx.notify();
        let current = self.session.project();
        if current.id != drag.project || current.revision != drag.revision {
            self.set_notice("The project changed. Drag the handle again.", false, cx);
            return true;
        }
        let end = transform::camera_world(drag.camera, position);
        let (dx, dy) = sub(end, drag.start);
        if dx.hypot(dy) * drag.camera[2] < 2. {
            return true;
        }
        if drag.handle == Handle::Pivot {
            if let (Some(point),[hit]) = (drag.frame.pivot_at(end,snap),drag.origins.as_slice()) {
                let rect = drag.frame.rect;
                let pivot = desegnos_core::DocumentPivot::percent(
                    100.*(point.0-rect.x)/rect.width.max(0.001),
                    100.*(point.1-rect.y)/rect.height.max(0.001),
                );
                self.set_transform_origin(hit,Some(pivot),cx);
            }
            return true;
        }
        let snap = snap || (self.aspect_ratio_locked() && matches!(drag.handle, Handle::Scale(_, _)));
        let delta = drag.frame.operation(drag.handle, drag.start, end, snap);
        if delta.is_identity() {
            return true;
        }
        if let Some(quads) = &drag.document_quads {
            let transforms = drag.origins.iter().map(|hit| {
                let id = hit.element.id;
                document_delta(quads.get(&id)?, delta).map(|matrix| (id, matrix))
            }).collect::<Option<Vec<_>>>();
            let Some(transforms) = transforms else {
                self.set_notice("That transform would move artwork outside its editable plane.", false, cx);
                return true;
            };
            let (page, size) = drag.frame.target;
            let edit = current.plan_document_artwork_transform(page, size, &transforms);
            match edit {
                Ok(draft) => self.commit_canvas_gesture(
                    vec![Command::ApplyCodeDrafts { layouts: vec![draft] }], true, window, cx,
                ),
                Err(error) => self.set_notice(&error.to_string(), false, cx),
            }
            return true;
        }
        let mut patches = Vec::with_capacity(drag.origins.len());
        for hit in drag.origins {
            let Some(matrix) = style_matrix(&hit, delta) else {
                self.set_notice("That transform is too large or too small.", false, cx);
                return true;
            };
            let mut style = hit.element.style.clone();
            style.artwork_transform = (!matrix.is_identity()).then_some(matrix);
            patches.push(ElementPatch {
                id: hit.element.id,
                size_id: Some(hit.size),
                style: Some(style),

                ..Default::default()
            });
        }
        self.commit_canvas_gesture(
            vec![Command::TransformCanvas {
                elements: vec![(drag.frame.target.0, patches)],
                reference: vec![],
            }],
            false,
            window,
            cx,
        );
        true
    }

    fn artwork_preview_frame(&self) -> Option<(Frame, Matrix)> {
        if self.tool != "transform" {
            return None;
        }
        if let Some(drag) = self.input_router.artwork_drag() {
            let mut frame = drag.frame;
            if let Some(pivot) = drag.pivot_preview { frame.pivot = Some(pivot); }
            return Some((frame, drag.preview));
        }
        Some((
            self.artwork_frame(&self.artwork_origins())?,
            Matrix::IDENTITY,
        ))
    }

    pub(super) fn artwork_web_draft(&self, target: Target) -> Vec<(Uuid, String, bool)> {
        let Some(drag) = self
            .input_router
            .artwork_drag()
            .filter(|drag| drag.frame.target == target)
        else {
            return vec![];
        };
        if drag.preview.is_identity() {
            return vec![];
        }
        drag.origins
            .iter()
            .filter_map(|hit| {
                let id = hit.element.id;
                if let Some(quads) = &drag.document_quads {
                    return Some((id, document_delta(quads.get(&id)?, drag.preview)?.css(), true));
                }
                let extra = style_matrix(hit, drag.preview)?;
                Some((id, Matrix::from(hit.element.artwork_base_transform()).compose(extra).css(), false))
            })
            .collect()
    }

    pub(super) fn transformed_selection_bounds(&self) -> Option<Rect> {
        let (frame, delta) = self.artwork_preview_frame()?;
        let points = corners(frame.rect).map(|p| delta.compose(frame.axes).point(p));
        let min_x = points.iter().map(|&(x, _)| x).fold(f64::INFINITY, f64::min);
        let min_y = points.iter().map(|&(_, y)| y).fold(f64::INFINITY, f64::min);
        let max_x = points
            .iter()
            .map(|&(x, _)| x)
            .fold(f64::NEG_INFINITY, f64::max);
        let max_y = points
            .iter()
            .map(|&(_, y)| y)
            .fold(f64::NEG_INFINITY, f64::max);
        Some(Rect {
            x: min_x,
            y: min_y,
            width: max_x - min_x,
            height: max_y - min_y,
        })
    }

    pub(super) fn render_artwork_handles(&self, cx: &mut Context<Self>) -> Div {
        let mut chrome = div().absolute().inset_0();
        let Some((frame, delta)) = self.artwork_preview_frame() else {
            return chrome;
        };
        let mode = self.effective_artwork_mode();
        let [x, y, zoom] = self.camera;
        let screen = |(wx, wy): Pt| (x - LEFT + wx * zoom, y - TOP + wy * zoom);
        let theme = crate::theme::tokens(cx);
        let accent = theme.accent;
        if mode == Mode::Crop {
            let origins = self.artwork_origins();
            let Some(hit) = origins.first() else {
                return chrome;
            };
            let (inset, _) = self.active_crop_inset(hit);
            let outer = corners(frame.rect).map(|p| screen(frame.axes.point(p)));
            let inner = corners(frame.crop_rect(inset)).map(|p| screen(frame.axes.point(p)));
            let dragging = self.input_router.artwork_drag().is_some();
            let thirds = [
                (
                    screen(frame.axes.point((
                        frame.crop_rect(inset).x + frame.crop_rect(inset).width / 3.,
                        frame.crop_rect(inset).y,
                    ))),
                    screen(frame.axes.point((
                        frame.crop_rect(inset).x + frame.crop_rect(inset).width / 3.,
                        frame.crop_rect(inset).y + frame.crop_rect(inset).height,
                    ))),
                ),
                (
                    screen(frame.axes.point((
                        frame.crop_rect(inset).x + frame.crop_rect(inset).width * 2. / 3.,
                        frame.crop_rect(inset).y,
                    ))),
                    screen(frame.axes.point((
                        frame.crop_rect(inset).x + frame.crop_rect(inset).width * 2. / 3.,
                        frame.crop_rect(inset).y + frame.crop_rect(inset).height,
                    ))),
                ),
                (
                    screen(frame.axes.point((
                        frame.crop_rect(inset).x,
                        frame.crop_rect(inset).y + frame.crop_rect(inset).height / 3.,
                    ))),
                    screen(frame.axes.point((
                        frame.crop_rect(inset).x + frame.crop_rect(inset).width,
                        frame.crop_rect(inset).y + frame.crop_rect(inset).height / 3.,
                    ))),
                ),
                (
                    screen(frame.axes.point((
                        frame.crop_rect(inset).x,
                        frame.crop_rect(inset).y + frame.crop_rect(inset).height * 2. / 3.,
                    ))),
                    screen(frame.axes.point((
                        frame.crop_rect(inset).x + frame.crop_rect(inset).width,
                        frame.crop_rect(inset).y + frame.crop_rect(inset).height * 2. / 3.,
                    ))),
                ),
            ];
            let mask_quads = [
                [outer[0], outer[1], inner[1], inner[0]],
                [outer[1], outer[2], inner[2], inner[1]],
                [outer[2], outer[3], inner[3], inner[2]],
                [outer[3], outer[0], inner[0], inner[3]],
            ];
            chrome = chrome.child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let pt = |(px_x, px_y): Pt| {
                            bounds.origin + gpui::point(px(px_x as f32), px(px_y as f32))
                        };
                        for quad in mask_quads {
                            let mut fill = PathBuilder::fill();
                            fill.move_to(pt(quad[0]));
                            fill.line_to(pt(quad[1]));
                            fill.line_to(pt(quad[2]));
                            fill.line_to(pt(quad[3]));
                            fill.close();
                            if let Ok(path) = fill.build() {
                                window.paint_path(path, rgba(0x00000066));
                            }
                        }
                        let mut outer_stroke = PathBuilder::stroke(px(1.));
                        outer_stroke.move_to(pt(outer[0]));
                        for p in [outer[1], outer[2], outer[3], outer[0]] {
                            outer_stroke.line_to(pt(p));
                        }
                        if let Ok(path) = outer_stroke.build() {
                            window.paint_path(path, rgba(0xffffff66));
                        }
                        if dragging {
                            let mut grid = PathBuilder::stroke(px(1.));
                            for (a, b) in thirds {
                                grid.move_to(pt(a));
                                grid.line_to(pt(b));
                            }
                            if let Ok(path) = grid.build() {
                                window.paint_path(path, rgba(0xffffff55));
                            }
                        }
                        let mut crop_stroke = PathBuilder::stroke(px(1.5));
                        crop_stroke.move_to(pt(inner[0]));
                        for p in [inner[1], inner[2], inner[3], inner[0]] {
                            crop_stroke.line_to(pt(p));
                        }
                        if let Ok(path) = crop_stroke.build() {
                            window.paint_path(path, accent);
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
            for (i, (hx, hy)) in CROP_HANDLES.into_iter().enumerate() {
                let handle = Handle::Crop(hx, hy);
                let (cx_px, cy_px) = screen(frame.crop_point(inset, hx, hy));
                let (w, h, radius, label) = if hx == 0 {
                    (18., 5., 2.5, "Crop edge (Alt symmetric)")
                } else if hy == 0 {
                    (5., 18., 2.5, "Crop edge (Alt symmetric)")
                } else {
                    (10., 10., 2., "Crop corner (Shift ratio, Alt symmetric)")
                };
                let cursor = self
                    .artwork_drag_pointer()
                    .unwrap_or_else(|| frame.pointer(handle))
                    .native();
                chrome = chrome.child(
                    div()
                        .id(("artwork-crop-handle", i))
                        .absolute()
                        .left(px(cx_px as f32 - 10.))
                        .top(px(cy_px as f32 - 10.))
                        .w(px(20.))
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(cursor != CursorStyle::None, |el| el.cursor(cursor))
                        .tooltip(crate::ui::tip(label))
                        .child(
                            div()
                                .w(px(w))
                                .h(px(h))
                                .rounded(px(radius))
                                .bg(theme.surface_raised)
                                .border_1()
                                .border_color(accent),
                        ),
                );
            }
            return chrome;
        }
        let at = |h| screen(delta.point(frame.point(h)));
        let edge = corners(frame.rect).map(|p| screen(delta.compose(frame.axes).point(p)));
        chrome = chrome.child(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let point =
                        |(x, y): Pt| bounds.origin + gpui::point(px(x as f32), px(y as f32));
                    let mut path = PathBuilder::stroke(px(1.));
                    path.move_to(point(edge[0]));
                    for p in [edge[1], edge[2], edge[3], edge[0]] {
                        path.line_to(point(p));
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, accent);
                    }
                },
            )
            .absolute()
            .inset_0(),
        );
        for (i, handle) in mode.handles().into_iter().enumerate() {
            let (x, y) = at(handle);
            let (w, h, radius, label) = match handle {
                Handle::RotateCorner(_, _) => (9., 9., 5., "Rotate · Shift snaps"),
                Handle::Warp(_, _, false) => (8., 8., 1., "Distort corner"),
                Handle::Warp(_, _, true) => (8., 8., 1., "Adjust perspective along this edge"),
                Handle::Move | Handle::Pivot | Handle::Crop(_, _) => unreachable!(),
                Handle::Scale(_, _) => (8., 8., 1., "Scale · Shift keeps proportions"),
                Handle::ShearX(_) => (13., 5., 2., "Shear along the edge"),
                Handle::ShearY(_) => (5., 13., 2., "Shear along the edge"),
            };
            let cursor = self
                .artwork_drag_pointer()
                .unwrap_or_else(|| frame.pointer(handle))
                .native();
            chrome = chrome.child(
                div()
                    .id(("artwork-handle", i))
                    .absolute()
                    .left(px(x as f32 - 7.))
                    .top(px(y as f32 - 7.))
                    .w(px(14.))
                    .h(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(cursor != CursorStyle::None, |handle| handle.cursor(cursor))
                    .tooltip(crate::ui::tip(label))
                    .child(
                        div()
                            .w(px(w))
                            .h(px(h))
                            .rounded(px(radius))
                            .bg(theme.surface_raised)
                            .border_1()
                            .border_color(accent),
                    ),
            );
        }
        if frame.pivot.is_some() {
            let (x,y) = at(Handle::Pivot);
            chrome = chrome.child(div().id("artwork-pivot").absolute().left(px(x as f32-8.)).top(px(y as f32-8.))
                .size(px(16.)).flex().items_center().justify_center().cursor_crosshair()
                .tooltip(crate::ui::tip("Drag transform origin · Shift snaps"))
                .child(div().absolute().left(px(0.)).top(px(7.)).w(px(16.)).h(px(2.)).bg(accent))
                .child(div().absolute().left(px(7.)).top(px(0.)).w(px(2.)).h(px(16.)).bg(accent))
                .child(div().size(px(8.)).rounded_full().bg(theme.surface_raised).border_1().border_color(accent)));
        }
        chrome
    }

    pub(super) fn render_artwork_mode_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.tool != "transform"
            || self.input_router.has_active_gesture()
            || self.image_crop.is_some()
            || self.input_router.overlays.open_element_request().is_some()
            || self.request_draft.is_some()
            || self.play.is_some()
            || self.inline_text.is_some()
            || self.preview_cef.is_some()
            || self.modal.is_some()
        {
            return div().into_any_element();
        }
        let origins = self.artwork_origins();
        if origins.is_empty() {
            return div().into_any_element();
        }
        let Some(bounds) = self.transformed_selection_bounds().or_else(|| self.selection_bounds()) else {
            return div().into_any_element();
        };
        let crop_target = self.artwork_crop_target();
        let crop_available = crop_target.is_some();
        let active_mode = self.effective_artwork_mode();
        let is_cropped = crop_target
            .as_ref()
            .is_some_and(|hit| self.read_artwork_crop_inset(hit).0.is_cropped());
        let [x, y, zoom] = self.camera;
        let (view_width, view_height) = self.canvas_view(window);
        let screen = Rect {
            x: x - LEFT + bounds.x * zoom,
            y: y - TOP + bounds.y * zoom,
            width: bounds.width * zoom,
            height: bounds.height * zoom,
        };
        let est_width = 340. + if crop_available { 52. } else { 0. } + if active_mode == Mode::Crop && is_cropped { 56. } else { 0. };
        let left = (screen.x + (screen.width - est_width) * 0.5)
            .clamp(8., (view_width - est_width - 8.).max(8.));
        let top = if screen.y >= 46. {
            (screen.y - 40.).clamp(8., (view_height - 40.).max(8.))
        } else {
            (screen.y + screen.height + 12.).clamp(8., (view_height - 40.).max(8.))
        };
        self.selection_bar_bounds.set(Some((
            LEFT + left,
            TOP + top,
            LEFT + left + est_width,
            TOP + top + 32.,
        )));
        let tokens = crate::theme::tokens(cx);
        let frame = div()
            .id("artwork-transform-bar")
            .absolute()
            .left(px(left as f32))
            .top(px(top as f32))
            .h(px(32.))
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(2.));
        let mut bar = super::canvas_edit::popup_surface(frame, crate::theme::RADIUS_XL, cx)
            .occlude()
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|s, _, _, cx| {
                if !s.input_router.has_active_gesture() {
                    s.clear_canvas_hover_over_toolbar(cx);
                    cx.stop_propagation();
                }
            }))
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        for mode in Mode::ALL {
            if mode == Mode::Crop && !crop_available {
                continue;
            }
            let selected = active_mode == mode;
            let id = SharedString::from(format!("transform-mode-{}", mode.short_label().to_ascii_lowercase()));
            let btn = div()
                .id(id)
                .h(px(26.))
                .px(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::theme::RADIUS_SM))
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.text)
                .cursor_pointer()
                .when(!selected, move |d| d.hover(move |d| d.bg(tokens.surface_muted)))
                .child(mode.short_label())
                .on_click(cx.listener(move |s, _, window, cx| {
                    s.artwork_mode = mode;
                    s.update_artwork_hover(window.mouse_position(), cx);
                    cx.notify();
                }));
            bar = bar.child(if selected { crate::ui::active(btn, cx) } else { btn });
        }
        if active_mode == Mode::Crop && is_cropped {
            bar = bar.child(
                div()
                    .id("transform-crop-reset")
                    .h(px(26.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(tokens.muted)
                    .cursor_pointer()
                    .hover(move |d| d.bg(tokens.surface_muted).text_color(tokens.text))
                    .child("Reset")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.reset_artwork_crop(cx);
                    })),
            );
        }
        bar = bar.child(
            div()
                .id("transform-mode-done")
                .h(px(26.))
                .px(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::theme::RADIUS_SM))
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tokens.muted)
                .cursor_pointer()
                .hover(move |d| d.bg(tokens.surface_muted).text_color(tokens.text))
                .child("Done")
                .on_click(cx.listener(|s, _, _, cx| {
                    s.set_tool("select");
                    cx.notify();
                })),
        );
        bar.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Frame, Handle, Hit, LayerAffine, Matrix, Mode, Pointer, center, corners, document_delta, style_matrix};
    use crate::app::ElementHandle;
    use desegnos_core::{ElementKind, Rect};
    use uuid::Uuid;
    #[test]
    fn custom_pivot_rotation_and_scaling_pin_the_world_pivot() {
        let rect=Rect{x:0.,y:0.,width:200.,height:100.};
        let frame=Frame{target:(Uuid::nil(),Uuid::nil()),rect,axes:Matrix::translate(40.,80.).compose(Matrix::rotate(25.)),pivot:Some((30.,72.)),pivot_scale:true};
        let pivot=frame.point(Handle::Pivot);
        let start=frame.point(Handle::Scale(1,1));
        let end=frame.axes.point((275.,120.));
        let scale=frame.operation(Handle::Scale(1,1),start,end,false);
        let after=scale.point(start);let fixed=scale.point(pivot);
        assert!((after.0-end.0).hypot(after.1-end.1)<1e-8);
        assert!((fixed.0-pivot.0).hypot(fixed.1-pivot.1)<1e-8);
        let rotate_end=(pivot.0-(start.1-pivot.1),pivot.1+start.0-pivot.0);
        let rotation=frame.operation(Handle::RotateCorner(1,1),start,rotate_end,false);
        let after=rotation.point(start);let fixed=rotation.point(pivot);
        assert!((after.0-rotate_end.0).hypot(after.1-rotate_end.1)<1e-8);
        assert!((fixed.0-pivot.0).hypot(fixed.1-pivot.1)<1e-8);
        assert_eq!(frame.handle_at(Mode::Free,pivot,1.),Some(Handle::Pivot));
        assert_eq!(frame.pivot_at(frame.axes.point((95.,55.)),true),Some((100.,50.)));
    }

    #[test]
    fn resize_and_shear_cursors_follow_the_on_screen_axes() {
        use gpui::CursorStyle::*;
        let mut frame = Frame {
            target: (Uuid::nil(), Uuid::nil()),
            rect: Rect {
                x: 0.,
                y: 0.,
                width: 1000.,
                height: 60.,
            },
            axes: Matrix::IDENTITY,
            pivot: std::option::Option::None,
            pivot_scale: false,
        };
        assert_eq!(frame.pointer(Handle::Scale(1, 1)).native(), ResizeUpLeftDownRight);
        assert_eq!(frame.pointer(Handle::ShearX(-1)).native(), ResizeLeftRight);
        assert_eq!(frame.pointer(Handle::ShearY(1)).native(), ResizeUpDown);
        frame.axes = Matrix::rotate(90.);
        assert_eq!(frame.pointer(Handle::Scale(1, 1)).native(), ResizeUpRightDownLeft);
        assert_eq!(frame.pointer(Handle::ShearX(-1)).native(), ResizeUpDown);
        assert_eq!(frame.pointer(Handle::ShearY(1)).native(), ResizeLeftRight);
        assert_eq!(frame.pointer(Handle::RotateCorner(1, -1)).native(), None);
        assert_eq!(frame.pointer(Handle::Warp(1, -1, false)).native(), Crosshair);
    }

    #[test]
    fn rotation_pointer_follows_corner_even_on_a_wide_or_rotated_frame() {
        let mut frame = Frame {
            target: (Uuid::nil(), Uuid::nil()),
            rect: Rect { x: 0., y: 0., width: 500., height: 20. },
            axes: Matrix::IDENTITY,
            pivot: std::option::Option::None,
            pivot_scale: false,
        };
        let angle = |frame: Frame, x, y| match frame.pointer(Handle::RotateCorner(x, y)) {
            Pointer::Rotate(angle) => angle,
            _ => panic!("Expected the rotation pointer"),
        };
        for (step, (x, y)) in super::CORNERS.into_iter().enumerate() {
            let expected = step as f64 * std::f64::consts::FRAC_PI_2;
            assert!((angle(frame, x, y) - expected).cos() > 1. - 1e-10);
        }
        frame.axes = Matrix::rotate(30.);
        assert!((angle(frame, 1, -1) - 120_f64.to_radians()).cos() > 1. - 1e-10);
    }

    #[test]
    fn document_transform_composes_after_the_authored_matrix_at_the_actual_pivot() {
        use super::super::scene_quad::{PickEligibility, SceneQuad};
        let (w, h) = (190., 88.);
        let pivot = (0.17 * w, 0.82 * h);
        let author = Matrix::rotate(26.).compose(Matrix::scale(0.8, 1.3)).about(pivot);
        let parent = Matrix::translate(80., 230.).compose(Matrix::rotate(-31.));
        let start = parent.compose(author);
        let quad = SceneQuad::from_local_and_matrix(
            (w, h), start.affine().unwrap().0, PickEligibility::Pickable, 0,
        ).with_origin_frac((0.17, 0.82));
        let gesture = Matrix::rotate(41.).about((140., 270.)).compose(Matrix::translate(27., -12.));
        let appended = document_delta(&quad, gesture).unwrap();
        for corner in [(0., 0.), (w, 0.), (w, h), (0., h)] {
            let expected = gesture.compose(start).point(corner);
            let got = start.compose(appended.about(pivot)).point(corner);
            assert!((got.0 - expected.0).hypot(got.1 - expected.1) < 1e-9);
        }
    }

    #[test]
    fn rotate_zone_is_outside_the_corners_and_constant_in_screen_pixels() {
        let frame = Frame {
            target: (Uuid::nil(), Uuid::nil()),
            rect: Rect {
                x: 0.,
                y: 0.,
                width: 120.,
                height: 60.,
            },
            axes: Matrix::IDENTITY,
            pivot: std::option::Option::None,
            pivot_scale: false,
        };
        assert_eq!(
            frame.handle_at(Mode::Free, (120., 0.), 1.),
            Some(Handle::Scale(1, -1))
        );
        assert_eq!(
            frame.handle_at(Mode::Free, (130., -10.), 1.),
            Some(Handle::RotateCorner(1, -1))
        );
        assert_eq!(
            frame.handle_at(Mode::Free, (125., -5.), 2.),
            Some(Handle::RotateCorner(1, -1))
        );
        assert_eq!(frame.handle_at(Mode::Free, (130., -10.), 2.), None);
        assert_eq!(frame.handle_at(Mode::Free, (60., -16.), 1.), None);
        assert_eq!(frame.handle_at(Mode::Free, (106., 12.), 1.), None);
        assert_eq!(
            frame.handle_at(Mode::Shear, (60., 0.), 1.),
            Some(Handle::ShearX(-1))
        );
    }

    #[test]
    fn perspective_moves_matching_corner_but_leaves_the_other_edge_anchored() {
        let frame = Frame {
            target: (Uuid::nil(), Uuid::nil()),
            rect: Rect {
                x: 0.,
                y: 0.,
                width: 120.,
                height: 80.,
            },
            axes: Matrix::IDENTITY,
            pivot: std::option::Option::None,
            pivot_scale: false,
        };
        let warp = frame.operation(Handle::Warp(1, -1, true), (120., 0.), (100., 4.), false);
        let expected: [(f64, f64); 4] = [(20., 0.), (100., 0.), (120., 80.), (0., 80.)];
        for (point, (x, y)) in corners(frame.rect).into_iter().zip(expected) {
            let actual = warp.point(point);
            assert!((actual.0 - x).hypot(actual.1 - y) < 1e-8);
        }
    }

    #[test]
    fn alternate_handle_keeps_the_opposite_anchor_fixed() {
        let rect = Rect {
            x: 0.,
            y: 0.,
            width: 120.,
            height: 60.,
        };
        let frame = Frame {
            target: (Uuid::nil(), Uuid::nil()),
            rect,
            axes: Matrix::IDENTITY,
            pivot: std::option::Option::None,
            pivot_scale: false,
        };
        let p = frame.operation(Handle::ShearX(-1), (60., 0.), (90., 0.), false);
        assert_eq!(p.point((60., 0.)), (90., 0.));
        assert_eq!(p.point((60., 60.)), (60., 60.));
        let q = frame.operation(Handle::Scale(1, 1), (120., 60.), (180., 90.), true);
        assert_eq!(q.point((120., 60.)), (180., 90.));
        assert_eq!(q.point((0., 0.)), (0., 0.));
        let r = frame.operation(Handle::RotateCorner(1, -1), (60., -23.), (113., 30.), true);
        let end = r.point((60., -23.));
        assert!((end.0 - 113.).abs() + (end.1 - 30.).abs() < 1e-9);
    }

    #[test]
    fn a_child_gesture_survives_a_rotated_and_sheared_parent() {
        let rect = Rect {
            x: 44.,
            y: 80.,
            width: 65.,
            height: 32.,
        };
        let mut element = desegnos_core::empty_element(ElementKind::Box, rect);
        element.rotation = -12.;
        element.style.artwork_transform = Some(LayerAffine([1., 0., 0.25, 1., -10., 7.]).into());
        let parent = Matrix::rotate(62.).compose(LayerAffine([1., 0.2, 0.1, 1., 45., 10.]).into());
        let visual = parent.compose(element.artwork_transform().about(center(rect)));
        let hit = Hit {
            page: Uuid::nil(),
            size: Uuid::nil(),
            element: ElementHandle::owned(element),
            rect,
            parent: None,
            index: 0,
            painted: true,
            editable: true,
            visual: Some(Box::new(visual)),
        };
        let delta = Matrix::scale(1.2, 1.8).about((50., 80.));
        let new = style_matrix(&hit, delta).unwrap();
        let changed = parent.compose(
            Matrix::from(hit.element.artwork_base_transform())
                .compose(new)
                .about(center(rect)),
        );
        for point in corners(rect) {
            let expected = delta.point(visual.point(point));
            let actual = changed.point(point);
            assert!((actual.0 - expected.0).abs() + (actual.1 - expected.1).abs() < 1e-9);
        }
    }

    #[test]
    fn des361_crop_inset_parse_format_and_edge_drag_handle_math() {
        use super::{CropInset, format_css_crop_inset, parse_css_crop_inset};
        let (parsed, round) = parse_css_crop_inset("inset(10% 20px 15% 5% round 8px)", 200., 100.).unwrap();
        assert_eq!(parsed, CropInset { top: 10., right: 10., bottom: 15., left: 5. });
        assert_eq!(round.as_deref(), Some("8px"));
        assert_eq!(
            format_css_crop_inset(parsed, round.as_deref()).as_deref(),
            Some("inset(10% 10% 15% 5% round 8px)")
        );
        assert_eq!(format_css_crop_inset(CropInset::default(), None), None);

        let frame = Frame {
            target: (Uuid::nil(), Uuid::nil()),
            rect: Rect { x: 0., y: 0., width: 200., height: 100. },
            axes: Matrix::IDENTITY,
            pivot: None,
            pivot_scale: false,
        };
        assert_eq!(
            frame.crop_handle_at(CropInset::default(), (200., 25.), 1.),
            Some(Handle::Crop(1, 0))
        );
        assert_eq!(
            frame.crop_handle_at(CropInset::default(), (100., 50.), 1.),
            None
        );
        let cropped = frame.crop_operation(
            CropInset::default(),
            1,
            0,
            (200., 50.),
            (160., 50.),
            false,
            false,
        );
        assert_eq!(cropped, CropInset { top: 0., right: 20., bottom: 0., left: 0. });
        let sym = frame.crop_operation(
            CropInset::default(),
            1,
            0,
            (200., 50.),
            (180., 50.),
            false,
            true,
        );
        assert_eq!(sym, CropInset { top: 0., right: 10., bottom: 0., left: 10. });
    }
}
