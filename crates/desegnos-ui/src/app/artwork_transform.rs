use super::*;
use desegnos_core::{ArtworkTransform as Matrix, LayerAffine};

type Pt = (f64, f64);
type Target = (Uuid, Uuid);

const HANDLE_RADIUS: f64 = 7.;
const ROTATE_REACH: f64 = 25.;

// GPUI has no rotation cursor. Paint a scale-independent, outlined
// two-headed arrow at the pointer while its native cursor is hidden.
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
}

impl Mode {
    pub(super) const ALL: [Self; 5] = [
        Self::Free,
        Self::Rotate,
        Self::Shear,
        Self::Distort,
        Self::Perspective,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Free => "Free Transform",
            Self::Rotate => "Rotate",
            Self::Shear => "Shear",
            Self::Distort => "Distort",
            Self::Perspective => "Perspective",
        }
    }

    fn handles(self) -> [Handle; 4] {
        if self == Self::Shear {
            return [
                Handle::ShearX(-1),
                Handle::ShearY(1),
                Handle::ShearX(1),
                Handle::ShearY(-1),
            ];
        }
        CORNERS.map(|(x, y)| match self {
            Self::Free => Handle::Scale(x, y),
            Self::Rotate => Handle::RotateCorner(x, y),
            Self::Distort => Handle::Warp(x, y, false),
            Self::Perspective => Handle::Warp(x, y, true),
            Self::Shear => unreachable!(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    Move,
    Scale(i8, i8),
    ShearX(i8),
    ShearY(i8),
    RotateCorner(i8, i8),
    Warp(i8, i8, bool),
}

const CORNERS: [(i8, i8); 4] = [(-1, -1), (1, -1), (1, 1), (-1, 1)];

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
}

impl Frame {
    fn point(self, handle: Handle) -> Pt {
        let at = match handle {
            Handle::Scale(x, y) | Handle::RotateCorner(x, y) | Handle::Warp(x, y, _) => {
                corner(self.rect, x, y)
            }
            Handle::ShearX(y) => corner(self.rect, 0, y),
            Handle::ShearY(x) => corner(self.rect, x, 0),
            Handle::Move => center(self.rect),
        };
        self.axes.point(at)
    }

    fn handle_at(self, mode: Mode, pointer: Pt, zoom: f64) -> Option<Handle> {
        let distance = |p| {
            let (dx, dy) = sub(pointer, p);
            dx.hypot(dy) * zoom
        };
        if let Some((handle, _)) = mode
            .handles()
            .into_iter()
            .map(|handle| (handle, distance(self.point(handle))))
            .filter(|&(_, distance)| distance <= HANDLE_RADIUS)
            .min_by(|a, b| a.1.total_cmp(&b.1))
        {
            return Some(handle);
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
            Handle::Scale(x, y) => {
                let x = f64::from(x) / a.0.hypot(a.1).max(1e-6);
                let y = f64::from(y) / b.0.hypot(b.1).max(1e-6);
                (a.0 * x + b.0 * y, a.1 * x + b.1 * y)
            }
            Handle::ShearX(_) => a,
            Handle::ShearY(_) => b,
            Handle::Move => return Pointer::Native(CursorStyle::OpenHand),
            Handle::RotateCorner(x, y) => {
                let here = self.point(handle);
                let along_x = sub(here, self.point(Handle::RotateCorner(-x, y)));
                let along_y = sub(here, self.point(Handle::RotateCorner(x, -y)));
                let len_x = along_x.0.hypot(along_x.1).max(1e-6);
                let len_y = along_y.0.hypot(along_y.1).max(1e-6);
                let outward_x = along_x.0 / len_x + along_y.0 / len_y;
                let outward_y = along_x.1 / len_x + along_y.1 / len_y;
                // The unrotated glyph hugs the top-left corner.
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

    fn operation(self, handle: Handle, start: Pt, now: Pt, snap: bool) -> Matrix {
        if matches!(handle, Handle::RotateCorner(_, _)) {
            let pivot = self.axes.point(center(self.rect));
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
                let anchor = corner(self.rect, -x, -y);
                let (w, h) = sub(corner(self.rect, x, y), anchor);
                let (sx, sy) = if snap {
                    let factor = 1. + (dx * w + dy * h) / (w * w + h * h).max(1.);
                    (factor, factor)
                } else {
                    (
                        1. + dx / if w.abs() < 1. { f64::from(x) } else { w },
                        1. + dy / if h.abs() < 1. { f64::from(y) } else { h },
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
            Handle::Move | Handle::RotateCorner(_, _) => unreachable!(),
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

pub(super) struct ArtworkDrag {
    frame: Frame,
    handle: Handle,
    start: Pt,
    camera: [f64; 3],
    project: Uuid,
    revision: u64,
    origins: Vec<Hit>,
    preview: Matrix,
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
        self.artwork_drag
            .as_ref()
            .map(|drag| drag.frame.pointer(drag.handle))
            .or_else(|| {
                (self.tool == "transform"
                    && self
                        .drag
                        .as_ref()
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
            .filter(|h| h.editable && (h.page, h.size) == (page, size))
            .collect();
        hits.iter()
            .filter(|h| {
                !hits
                    .iter()
                    .any(|p| transform::contains(&p.element, h.element.id))
            })
            .cloned()
            .collect()
    }

    fn artwork_frame(origins: &[Hit]) -> Option<Frame> {
        let first = origins.first()?;
        let target = (first.page, first.size);
        if origins.len() == 1 {
            return Some(Frame {
                target,
                rect: first.rect,
                axes: first.visual_matrix(),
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
        })
    }

    pub(super) fn artwork_context_at(&self, pointer: Pt) -> bool {
        if self.tool != "transform" {
            return false;
        }
        let origins = self.artwork_origins();
        Self::artwork_frame(&origins).is_some_and(|frame| {
            frame
                .handle_at(self.artwork_mode, pointer, self.camera[2])
                .is_some()
                || origins.iter().any(|h| h.contains_world(pointer))
        })
    }

    pub(super) fn update_artwork_hover(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.tool != "transform" {
            return;
        }
        let pointer = transform::camera_world(self.camera, position);
        let origins = self.artwork_origins();
        let cursor = Self::artwork_frame(&origins).and_then(|frame| {
            frame
                .handle_at(self.artwork_mode, pointer, self.camera[2])
                .or_else(|| {
                    origins
                        .iter()
                        .any(|h| h.contains_world(pointer))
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
        if self.artwork_drag.is_some() {
            return true;
        }
        let origins = self.artwork_origins();
        let Some(frame) = Self::artwork_frame(&origins) else {
            return false;
        };
        let pointer = transform::camera_world(self.camera, position);
        let Some(handle) = frame.handle_at(self.artwork_mode, pointer, self.camera[2]) else {
            return false;
        };
        let project = self.session.project();
        self.artwork_drag = Some(ArtworkDrag {
            frame,
            handle,
            start: pointer,
            camera: self.camera,
            project: project.id,
            revision: project.revision,
            origins,
            preview: Matrix::IDENTITY,
        });
        cx.notify();
        true
    }

    pub(super) fn move_artwork_drag(
        &mut self,
        position: Point<Pixels>,
        snap: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let aspect_locked = self.aspect_ratio_locked();
        let Some(drag) = &mut self.artwork_drag else {
            return false;
        };
        let preview = drag.frame.operation(
            drag.handle,
            drag.start,
            transform::camera_world(drag.camera, position),
            snap || (aspect_locked && matches!(drag.handle, Handle::Scale(_, _))),
        );
        if preview.is_identity()
            || drag
                .origins
                .iter()
                .all(|hit| style_matrix(hit, preview).is_some())
        {
            drag.preview = preview;
        }
        cx.notify();
        true
    }

    pub(super) fn finish_artwork_drag(
        &mut self,
        position: Point<Pixels>,
        snap: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.artwork_drag.take() else {
            return false;
        };
        self.artwork_hover = None;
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
        let snap = snap || (self.aspect_ratio_locked() && matches!(drag.handle, Handle::Scale(_, _)));
        let delta = drag.frame.operation(drag.handle, drag.start, end, snap);
        if delta.is_identity() {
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
        if let Some(drag) = &self.artwork_drag {
            return Some((drag.frame, drag.preview));
        }
        Some((
            Self::artwork_frame(&self.artwork_origins())?,
            Matrix::IDENTITY,
        ))
    }

    pub(super) fn artwork_web_draft(&self, target: Target) -> Vec<(Uuid, String)> {
        let Some(drag) = self
            .artwork_drag
            .as_ref()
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
                let extra = style_matrix(hit, drag.preview)?;
                Some((
                    hit.element.id,
                    Matrix::from(hit.element.artwork_base_transform())
                        .compose(extra)
                        .css(),
                ))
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
        let [x, y, zoom] = self.camera;
        let screen = |(wx, wy): Pt| (x - LEFT + wx * zoom, y - TOP + wy * zoom);
        let at = |h| screen(delta.point(frame.point(h)));
        let edge = corners(frame.rect).map(|p| screen(delta.compose(frame.axes).point(p)));
        let theme = crate::theme::tokens(cx);
        let accent = theme.accent;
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
        for (i, handle) in self.artwork_mode.handles().into_iter().enumerate() {
            let (x, y) = at(handle);
            let (w, h, radius, label) = match handle {
                Handle::RotateCorner(_, _) => (9., 9., 5., "Rotate · Shift snaps"),
                Handle::Warp(_, _, false) => (8., 8., 1., "Distort corner"),
                Handle::Warp(_, _, true) => (8., 8., 1., "Adjust perspective along this edge"),
                Handle::Move => unreachable!(),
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
        chrome
    }
}

#[cfg(test)]
mod tests {
    use super::{Frame, Handle, Hit, LayerAffine, Matrix, Mode, Pointer, center, corners, style_matrix};
    use crate::app::ElementHandle;
    use desegnos_core::{ElementKind, Rect};
    use uuid::Uuid;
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
}
