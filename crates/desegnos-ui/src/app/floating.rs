use super::*;

const MARGIN: f64 = 8.;
const MIN_WIDTH: f64 = 300.;
const MIN_HEIGHT: f64 = 240.;
const EDGE: f32 = 7.;
const CORNER: f32 = 13.;

#[derive(Clone, Copy)]
struct Limits {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Limits {
    fn new(width: f64, height: f64) -> Self {
        let left = MARGIN.min(width / 2.);
        let top = TOP.min(height);
        Self {
            left,
            top,
            right: (width - MARGIN).max(left),
            bottom: (height - f64::from(crate::theme::STATUS_BAR_HEIGHT)).max(top),
        }
    }

    fn viewport(window: &Window) -> Self {
        let size = window.viewport_size();
        Self::new(size.width.into(), size.height.into())
    }

    fn clamp(self, r: Rect, min_height: f64) -> Rect {
        let max_w = self.right - self.left;
        let max_h = self.bottom - self.top;
        let width = r.width.clamp(MIN_WIDTH.min(max_w), max_w);
        let height = r.height.clamp(min_height.min(max_h), max_h);
        Rect {
            x: r.x.clamp(self.left, (self.right - width).max(self.left)),
            y: r.y.clamp(self.top, (self.bottom - height).max(self.top)),
            width,
            height,
        }
    }
}

#[derive(Clone, Copy)]
enum Handle {
    Move,
    Resize(i8, i8),
}

impl Handle {
    fn cursor(self) -> CursorStyle {
        match self {
            Self::Move => CursorStyle::OpenHand,
            Self::Resize(0, _) => CursorStyle::ResizeUpDown,
            Self::Resize(_, 0) => CursorStyle::ResizeLeftRight,
            Self::Resize(x, y) if x == y => CursorStyle::ResizeUpLeftDownRight,
            Self::Resize(..) => CursorStyle::ResizeUpRightDownLeft,
        }
    }
}

fn resize_axis(
    lo: f64,
    hi: f64,
    delta: f64,
    direction: i8,
    min: f64,
    from: f64,
    to: f64,
) -> (f64, f64) {
    let min = min.min(to - from);
    match direction {
        -1 => ((lo + delta).clamp(from, (hi - min).max(from)), hi),
        1 => (lo, (hi + delta).clamp((lo + min).min(to), to)),
        _ => (lo, hi),
    }
}

fn transform(r: Rect, handle: Handle, delta: [f64; 2], limits: Limits, min_height: f64) -> Rect {
    let r = limits.clamp(r, min_height);
    let [dx, dy] = delta;
    match handle {
        Handle::Move => limits.clamp(
            Rect {
                x: r.x + dx,
                y: r.y + dy,
                ..r
            },
            min_height,
        ),
        Handle::Resize(x, y) => {
            let (left, right) = resize_axis(
                r.x,
                r.x + r.width,
                dx,
                x,
                MIN_WIDTH,
                limits.left,
                limits.right,
            );
            let (top, bottom) = resize_axis(
                r.y,
                r.y + r.height,
                dy,
                y,
                min_height,
                limits.top,
                limits.bottom,
            );
            Rect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Gesture {
    pub(super) panel: &'static str,
    handle: Handle,
    start: Point<Pixels>,
    rect: Rect,
    min_height: f64,
}

impl Gesture {
    pub(super) fn active_cursor(self) -> CursorStyle {
        match self.handle {
            Handle::Move => CursorStyle::ClosedHand,
            handle => handle.cursor(),
        }
    }
}

#[derive(Default)]
pub(super) struct FloatingPanels {
    rects: BTreeMap<&'static str, Rect>,
    resized: std::collections::BTreeSet<&'static str>,
}

impl FloatingPanels {
    fn min_height(panel: &str) -> f64 {
        if panel == "preview-controls" {
            36.
        } else {
            MIN_HEIGHT
        }
    }

    fn resolve(&self, panel: &str, default: Rect, limits: Limits) -> Rect {
        let base = match self.rects.get(panel).copied() {
            Some(stored) if self.resized.contains(panel) => stored,
            Some(stored) => Rect {
                x: stored.x,
                y: stored.y,
                width: default.width,
                height: default.height,
            },
            None => default,
        };
        limits.clamp(base, Self::min_height(panel))
    }

    pub(super) fn rect(&self, panel: &str, default: Rect, window: &Window) -> Rect {
        self.resolve(panel, default, Limits::viewport(window))
    }

    pub(super) fn stored_rect(&self, panel: &str) -> Option<Rect> {
        self.rects.get(panel).copied()
    }

    pub(super) fn is_resized(&self, panel: &str) -> bool {
        self.resized.contains(panel)
    }

    pub(super) fn restore_rect(
        &mut self,
        panel: &'static str,
        prev_rect: Option<Rect>,
        was_resized: bool,
    ) {
        match prev_rect {
            Some(rect) => {
                self.rects.insert(panel, rect);
            }
            None => {
                self.rects.remove(panel);
            }
        }
        if was_resized {
            self.resized.insert(panel);
        } else {
            self.resized.remove(panel);
        }
    }

    fn apply_gesture(&mut self, gesture: Gesture, delta: [f64; 2], limits: Limits) {
        if !matches!(gesture.handle, Handle::Move) {
            self.resized.insert(gesture.panel);
        }
        self.rects.insert(
            gesture.panel,
            transform(
                gesture.rect,
                gesture.handle,
                delta,
                limits,
                gesture.min_height,
            ),
        );
    }

    pub(super) fn apply_pointer(&mut self, gesture: Gesture, at: Point<Pixels>, window: &Window) {
        let delta = at - gesture.start;
        self.apply_gesture(
            gesture,
            [delta.x.into(), delta.y.into()],
            Limits::viewport(window),
        );
    }
}

impl AppView {
    fn float_grip(
        &self,
        el: Div,
        id: &'static str,
        rect: Rect,
        handle: Handle,
        cx: &Context<Self>,
    ) -> Div {
        let cursor = if matches!(handle, Handle::Move)
            && self
                .input_router
                .floating_panel_drag()
                .is_some_and(|d| d.gesture.panel == id && matches!(d.gesture.handle, Handle::Move))
        {
            CursorStyle::ClosedHand
        } else {
            handle.cursor()
        };
        el.cursor(cursor).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                window.focus(&s.focus);
                let prev_rect = s.floating.stored_rect(id);
                let was_resized = s.floating.is_resized(id);
                let gesture = Gesture {
                    panel: id,
                    handle,
                    rect,
                    start: e.position,
                    min_height: FloatingPanels::min_height(id),
                };
                s.start_gesture(
                    MouseButton::Left,
                    super::input_router::GestureKind::FloatingPanel(
                        super::input_router::FloatingPanelDrag {
                            gesture,
                            prev_rect,
                            was_resized,
                        },
                    ),
                );
                cx.stop_propagation();
                cx.notify();
            }),
        )
    }

    pub(super) fn floating_header(
        &self,
        header: Div,
        id: &'static str,
        rect: Rect,
        cx: &Context<Self>,
    ) -> Div {
        self.float_grip(header, id, rect, Handle::Move, cx)
    }

    pub(super) fn floating_card(
        &self,
        id: &'static str,
        rect: Rect,
        resizable: bool,
        body: Div,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let mut card = div()
            .id(ElementId::from((ElementId::from("floating-panel"), id)))
            .absolute()
            .left(px(rect.x as f32))
            .top(px(rect.y as f32))
            .w(px(rect.width as f32))
            .h(px(rect.height as f32))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(crate::theme::RADIUS_MD))
            .bg(t.surface)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(body);
        if resizable {
            for (x, y) in [
                (-1, 0),
                (1, 0),
                (0, -1),
                (0, 1),
                (-1, -1),
                (1, -1),
                (-1, 1),
                (1, 1),
            ] {
                let h = if y == 0 { CORNER } else { EDGE };
                let w = if x == 0 { CORNER } else { EDGE };
                let mut edge = div().absolute();
                if x == 0 {
                    edge = edge.left(px(w)).right(px(w));
                } else if x < 0 {
                    edge = edge.left_0();
                } else {
                    edge = edge.right_0();
                }
                if y == 0 {
                    edge = edge.top(px(h)).bottom(px(h));
                } else if y < 0 {
                    edge = edge.top_0();
                } else {
                    edge = edge.bottom_0();
                }
                if x != 0 {
                    edge = edge.w(px(if y != 0 { CORNER } else { EDGE }));
                }
                if y != 0 {
                    edge = edge.h(px(if x != 0 { CORNER } else { EDGE }));
                }
                card = card.child(self.float_grip(edge, id, rect, Handle::Resize(x, y), cx));
            }
        }
        card
    }
}

#[cfg(test)]
mod tests {
    use super::{Handle, Limits, MIN_HEIGHT, MIN_WIDTH, Rect, TOP, transform};

    fn rect() -> Rect {
        Rect {
            x: 160.,
            y: 120.,
            width: 420.,
            height: 300.,
        }
    }

    #[test]
    fn moving_clamps_the_entire_card_and_keeps_the_header_available() {
        let v = Limits::new(900., 650.);
        let far = transform(rect(), Handle::Move, [4000., 4000.], v, MIN_HEIGHT);
        assert_eq!(far.x + far.width, v.right);
        assert_eq!(far.y + far.height, v.bottom);
        assert_eq!((far.width, far.height), (420., 300.));
        let near = transform(far, Handle::Move, [-4000., -4000.], v, MIN_HEIGHT);
        assert_eq!((near.x, near.y), (v.left, TOP));
    }

    #[test]
    fn resizing_preserves_the_opposite_edge_and_enforces_minimums() {
        let v = Limits::new(900., 650.);
        let r = transform(
            rect(),
            Handle::Resize(-1, -1),
            [1000., 1000.],
            v,
            MIN_HEIGHT,
        );
        assert_eq!((r.width, r.height), (MIN_WIDTH, MIN_HEIGHT));
        assert_eq!((r.x + r.width, r.y + r.height), (580., 420.));
        let r = transform(r, Handle::Resize(1, 1), [1000., 1000.], v, MIN_HEIGHT);
        assert_eq!((r.x + r.width, r.y + r.height), (v.right, v.bottom));
        assert_eq!((r.x, r.y), (280., 180.));
    }

    #[test]
    fn shrinking_window_constrains_geometry_even_below_normal_minimums() {
        let v = Limits::new(270., 225.);
        let r = v.clamp(rect(), MIN_HEIGHT);
        assert_eq!((r.x, r.y), (v.left, TOP));
        assert_eq!((r.x + r.width, r.y + r.height), (v.right, v.bottom));
        let r2 = transform(r, Handle::Resize(-1, 1), [400., -400.], v, MIN_HEIGHT);
        assert_eq!(r, r2);
    }

    #[test]
    fn move_preserves_auto_fit_height_while_explicit_resize_takes_precedence() {
        use super::{FloatingPanels, Gesture};
        let limits = Limits::new(1280., 900.);
        let mut panels = FloatingPanels::default();
        let initial = Rect { x: 500., y: 60., width: 380., height: 540. };
        assert_eq!(panels.resolve("grid", initial, limits).height, 540.);

        // Dragging the title bar moves position only; adding guides still grows height.
        panels.apply_gesture(
            Gesture {
                panel: "grid",
                handle: Handle::Move,
                start: gpui::point(gpui::px(0.), gpui::px(0.)),
                rect: initial,
                min_height: MIN_HEIGHT,
            },
            [-120., 40.],
            limits,
        );
        let with_guides = Rect { x: 500., y: 60., width: 380., height: 648. };
        let after_move = panels.resolve("grid", with_guides, limits);
        assert_eq!((after_move.x, after_move.y), (380., 100.));
        assert_eq!(after_move.height, 648.);

        // Explicit resize locks the user's chosen height even when default auto-fit changes.
        panels.apply_gesture(
            Gesture {
                panel: "grid",
                handle: Handle::Resize(0, 1),
                start: gpui::point(gpui::px(0.), gpui::px(0.)),
                rect: after_move,
                min_height: MIN_HEIGHT,
            },
            [0., -200.],
            limits,
        );
        let after_resize = panels.resolve("grid", with_guides, limits);
        assert_eq!(after_resize.height, 448.);
    }
}
