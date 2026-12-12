use super::*;
use desegnos_core::LayerAffine as Matrix;

type Pt = (f64, f64);
type Target = (Uuid, Uuid);

const HANDLE_RADIUS: f64 = 7.;
const ROTATE_STEM: f64 = 23.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Handle {
    Scale(i8, i8),
    ShearX(i8),
    ShearY(i8),
    Rotate,
}

const HANDLES: [Handle; 9] = [
    Handle::Rotate,
    Handle::Scale(-1, -1),
    Handle::Scale(1, -1),
    Handle::Scale(1, 1),
    Handle::Scale(-1, 1),
    Handle::ShearX(-1),
    Handle::ShearX(1),
    Handle::ShearY(-1),
    Handle::ShearY(1),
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
    [
        corner(rect, -1, -1),
        corner(rect, 1, -1),
        corner(rect, 1, 1),
        corner(rect, -1, 1),
    ]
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
    fn point(self, handle: Handle, zoom: f64) -> Pt {
        let at = match handle {
            Handle::Scale(x, y) => corner(self.rect, x, y),
            Handle::ShearX(y) => corner(self.rect, 0, y),
            Handle::ShearY(x) => corner(self.rect, x, 0),
            Handle::Rotate => {
                let p = self.axes.point(corner(self.rect, 0, -1));
                let (dx, dy) = sub(p, self.axes.point(center(self.rect)));
                let offset = ROTATE_STEM / (dx.hypot(dy).max(1e-6) * zoom);
                return (p.0 + dx * offset, p.1 + dy * offset);
            }
        };
        self.axes.point(at)
    }

    fn cursor(self, handle: Handle) -> CursorStyle {
        let [a, b, c, d, _, _] = self.axes.0;
        let direction = match handle {
            Handle::Scale(x, y) => {
                let x = f64::from(x) / a.hypot(b).max(1e-6);
                let y = f64::from(y) / c.hypot(d).max(1e-6);
                (a * x + c * y, b * x + d * y)
            }
            Handle::ShearX(_) => (a, b),
            Handle::ShearY(_) => (c, d),
            Handle::Rotate => return CursorStyle::Crosshair,
        };
        match ((direction.1.atan2(direction.0).to_degrees() / 45.).round() as i32).rem_euclid(4) {
            0 => CursorStyle::ResizeLeftRight,
            1 => CursorStyle::ResizeUpLeftDownRight,
            2 => CursorStyle::ResizeUpDown,
            _ => CursorStyle::ResizeUpRightDownLeft,
        }
    }

    fn operation(self, handle: Handle, start: Pt, now: Pt, snap: bool) -> Matrix {
        if handle == Handle::Rotate {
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
                Matrix([1., 0., k, 1., 0., 0.]).about(corner(self.rect, 0, -y))
            }
            Handle::ShearY(x) => {
                let k = shear_slope(dy * f64::from(x) / self.rect.width.max(1.), snap);
                Matrix([1., k, 0., 1., 0., 0.]).about(corner(self.rect, -x, 0))
            }
            Handle::Rotate => unreachable!(),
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
    Some(before_extra.inverse()?.compose(delta).compose(to_world))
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

    pub(super) fn artwork_drag_cursor(&self) -> Option<CursorStyle> {
        self.artwork_drag
            .as_ref()
            .map(|drag| drag.frame.cursor(drag.handle))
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
        let Some(handle) = HANDLES
            .into_iter()
            .filter_map(|handle| {
                let (x, y) = sub(pointer, frame.point(handle, self.camera[2]));
                let distance = x.hypot(y) * self.camera[2];
                ((x.abs().max(y.abs()) * self.camera[2]) <= HANDLE_RADIUS)
                    .then_some((handle, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|entry| entry.0)
        else {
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
        let Some(drag) = &mut self.artwork_drag else {
            return false;
        };
        drag.preview = drag.frame.operation(
            drag.handle,
            drag.start,
            transform::camera_world(drag.camera, position),
            snap,
        );
        cx.notify();
        true
    }

    pub(super) fn finish_artwork_drag(
        &mut self,
        position: Point<Pixels>,
        snap: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.artwork_drag.take() else {
            return false;
        };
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
        let delta = drag.frame.operation(drag.handle, drag.start, end, snap);
        if delta.is_identity() {
            return true;
        }
        let mut patches = Vec::with_capacity(drag.origins.len());
        for hit in drag.origins {
            let Some(matrix) = style_matrix(&hit, delta).filter(|m| m.is_valid()) else {
                self.set_notice("That transform is too large or too small.", false, cx);
                return true;
            };
            let mut style = hit.element.style.clone();
            style.artwork_transform = (!matrix.is_identity()).then_some(matrix);
            patches.push(ElementPatch {
                id: hit.element.id,
                size_id: Some(hit.size),
                style: Some(style),
                all_sizes: self.edit_all_sizes,
                ..Default::default()
            });
        }
        self.execute(
            Command::TransformCanvas {
                elements: vec![(drag.frame.target.0, patches)],
                reference: vec![],
            },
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

    pub(super) fn artwork_web_draft(&self, target: Target) -> Vec<(Uuid, [f64; 6])> {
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
                let extra = style_matrix(hit, drag.preview).filter(|m| m.is_valid())?;
                Some((
                    hit.element.id,
                    hit.element.artwork_base_transform().compose(extra).0,
                ))
            })
            .collect()
    }

    pub(super) fn transformed_selection_bounds(&self) -> Option<Rect> {
        let (frame, delta) = self.artwork_preview_frame()?;
        let points = corners(frame.rect).map(|p| delta.compose(frame.axes).point(p));
        let min_x = points.iter().map(|&(x, _)| x).fold(f64::INFINITY, f64::min);
        let min_y = points.iter().map(|&(_, y)| y).fold(f64::INFINITY, f64::min);
        let max_x = points.iter().map(|&(x, _)| x).fold(f64::NEG_INFINITY, f64::max);
        let max_y = points.iter().map(|&(_, y)| y).fold(f64::NEG_INFINITY, f64::max);
        Some(Rect { x: min_x, y: min_y, width: max_x - min_x, height: max_y - min_y })
    }

    pub(super) fn render_artwork_handles(&self, cx: &mut Context<Self>) -> Div {
        let mut chrome = div().absolute().inset_0();
        let Some((frame, delta)) = self.artwork_preview_frame() else {
            return chrome;
        };
        let [x, y, zoom] = self.camera;
        let screen = |(wx, wy): Pt| (x - LEFT + wx * zoom, y - TOP + wy * zoom);
        let at = |h| screen(delta.point(frame.point(h, zoom)));
        let edge = corners(frame.rect).map(|p| screen(delta.compose(frame.axes).point(p)));
        let stem = [at(Handle::ShearX(-1)), at(Handle::Rotate)];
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
                    path.move_to(point(stem[0]));
                    path.line_to(point(stem[1]));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, accent);
                    }
                },
            )
            .absolute()
            .inset_0(),
        );
        for (i, handle) in HANDLES.into_iter().enumerate() {
            let (x, y) = at(handle);
            let (w, h, radius, label) = match handle {
                Handle::Rotate => (9., 9., 5., "Rotate · Shift snaps"),
                Handle::Scale(_, _) => (8., 8., 1., "Scale · Shift keeps proportions"),
                Handle::ShearX(_) => (13., 5., 2., "Shear along the edge"),
                Handle::ShearY(_) => (5., 13., 2., "Shear along the edge"),
            };
            let cursor = self
                .artwork_drag_cursor()
                .unwrap_or_else(|| frame.cursor(handle));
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
                        .cursor(cursor)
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
    use super::{Frame, Handle, Hit, Matrix, center, corners, style_matrix};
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
        assert_eq!(frame.cursor(Handle::Scale(1, 1)), ResizeUpLeftDownRight);
        assert_eq!(frame.cursor(Handle::ShearX(-1)), ResizeLeftRight);
        assert_eq!(frame.cursor(Handle::ShearY(1)), ResizeUpDown);
        frame.axes = Matrix::rotate(90.);
        assert_eq!(frame.cursor(Handle::Scale(1, 1)), ResizeUpRightDownLeft);
        assert_eq!(frame.cursor(Handle::ShearX(-1)), ResizeUpDown);
        assert_eq!(frame.cursor(Handle::ShearY(1)), ResizeLeftRight);
        assert_eq!(frame.cursor(Handle::Rotate), Crosshair);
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
        let r = frame.operation(Handle::Rotate, (60., -23.), (113., 30.), true);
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
        element.style.artwork_transform = Some(Matrix([1., 0., 0.25, 1., -10., 7.]));
        let parent = Matrix::rotate(62.).compose(Matrix([1., 0.2, 0.1, 1., 45., 10.]));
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
            hit.element
                .artwork_base_transform()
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
