use super::*;
use crate::theme::{RADIUS_XS, SPACE_1, SPACE_3, TEXT_XS, WEIGHT_MEDIUM, tokens};
use desegnos_core::{RequestShape, RequestTarget};

fn outline(shape: &RequestShape, camera: [f64; 3]) -> Option<gpui::Path<Pixels>> {
    let path = PathBuilder::stroke(px(1.)).dash_array(&[px(5.), px(3.)]);
    trace(shape, camera, path).build().ok()
}

/// The request's outline geometry, in screen pixels, for a translucent fill.
fn area(shape: &RequestShape, camera: [f64; 3]) -> Option<gpui::Path<Pixels>> {
    trace(shape, camera, PathBuilder::fill()).build().ok()
}

/// `color-mix(in srgb, var(--annotation) 68%, var(--text))`, the marker border.
fn border_color(annotation: Rgba, text: Rgba) -> Rgba {
    let mix = |fg: f32, bg: f32| fg * 0.68 + bg * 0.32;
    Rgba {
        r: mix(annotation.r, text.r),
        g: mix(annotation.g, text.g),
        b: mix(annotation.b, text.b),
        a: 1.,
    }
}

fn trace(shape: &RequestShape, camera: [f64; 3], mut path: PathBuilder) -> PathBuilder {
    let [x, y, z] = camera;
    let p = |x0: f64, y0: f64| point(px((x + x0 * z) as f32), px((y + y0 * z) as f32));
    match shape {
        RequestShape::Rect { rect: r } => {
            path.move_to(p(r.x, r.y));
            path.line_to(p(r.x + r.width, r.y));
            path.line_to(p(r.x + r.width, r.y + r.height));
            path.line_to(p(r.x, r.y + r.height));
        }
        RequestShape::Ellipse { rect: r } => {
            let (rx, ry) = (r.width / 2., r.height / 2.);
            let (cx, cy) = (r.x + rx, r.y + ry);
            let k = 0.5522847498307936;
            path.move_to(p(cx + rx, cy));
            path.cubic_bezier_to(
                p(cx, cy + ry),
                p(cx + rx, cy + ry * k),
                p(cx + rx * k, cy + ry),
            );
            path.cubic_bezier_to(
                p(cx - rx, cy),
                p(cx - rx * k, cy + ry),
                p(cx - rx, cy + ry * k),
            );
            path.cubic_bezier_to(
                p(cx, cy - ry),
                p(cx - rx, cy - ry * k),
                p(cx - rx * k, cy - ry),
            );
            path.cubic_bezier_to(
                p(cx + rx, cy),
                p(cx + rx * k, cy - ry),
                p(cx + rx, cy - ry * k),
            );
        }
        RequestShape::Polygon { points } | RequestShape::Freehand { points } => {
            for (i, pt) in points.iter().enumerate() {
                if i == 0 {
                    path.move_to(p(pt.x, pt.y));
                } else {
                    path.line_to(p(pt.x, pt.y));
                }
            }
        }
    }
    path.close();
    path
}
impl AppView {
    /// The world rectangle a request target covers, when it is on screen.
    pub(super) fn request_target_rect(&self, target: &RequestTarget) -> Option<Rect> {
        match target {
            RequestTarget::Element { page, size, id } => self
                .hits
                .iter()
                .find(|h| {
                    h.page == *page && h.element.id == *id && size.is_none_or(|s| s == h.size)
                })
                .map(|h| h.rect),
            RequestTarget::Boundary { page, size } => self
                .session
                .project()
                .page(*page)
                .ok()
                .and_then(|p| p.sizes.iter().find(|s| size.is_none_or(|id| s.id == id)))
                .map(|s| Rect {
                    x: s.x,
                    y: s.y,
                    width: s.width as f64,
                    height: s.height as f64,
                }),
            RequestTarget::Reference { id } => self
                .session
                .project()
                .reference
                .iter()
                .find(|r| r.id == *id)
                .map(|r| r.rect),
            RequestTarget::Pointer { id } => self
                .session
                .project()
                .pointers
                .iter()
                .find(|p| p.id == *id)
                .and_then(|p| self.pointer_points(p))
                .map(|(a, b)| Rect {
                    x: (a.x + b.x) / 2.,
                    y: (a.y + b.y) / 2.,
                    width: 1.,
                    height: 1.,
                }),
        }
    }
    pub(super) fn finish_polygon(&mut self, cx: &mut Context<Self>) {
        if self.polygon_points.len() < 3 {
            return;
        }
        let points = std::mem::take(&mut self.polygon_points);
        self.request_cursor = None;
        self.begin_request_area(RequestShape::Polygon { points }, cx);
        self.tool = "select";
    }
    pub(super) fn render_requests(&self, cx: &Context<Self>) -> Div {
        let [x, y, z] = self.camera;
        let t = tokens(cx);
        let mut root = div().absolute().inset_0();
        let mut shapes = vec![];
        let mut highlights: Vec<Rect> = vec![];
        for request in &self.session.project().requests {
            let rect = if let Some(area) = &request.area {
                shapes.push(area.shape.clone());
                Some(area.shape.bounds())
            } else {
                request
                    .targets
                    .iter()
                    .find_map(|target| self.request_target_rect(target))
            }
            .unwrap_or(Rect {
                x: 0.,
                y: -40.,
                width: 1.,
                height: 1.,
            });
            let id = request.id;
            let selected = self.selected_items.contains(&CanvasItem::Request(id));
            if selected {
                // A selected request outlines every layer it targets, area or not.
                highlights.extend(
                    request
                        .targets
                        .iter()
                        .filter(|target| !matches!(target, RequestTarget::Pointer { .. }))
                        .filter_map(|target| self.request_target_rect(target)),
                );
            }
            let label = request
                .text
                .lines()
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("Request");
            if selected && request.area.is_some() {
                root = root.child(
                    div()
                        .absolute()
                        .left(px((x - LEFT + rect.x * z) as f32))
                        .top(px((y - TOP + rect.y * z) as f32))
                        .w(px((rect.width * z) as f32))
                        .h(px((rect.height * z) as f32))
                        .border_1()
                        .border_color(rgb(0x0d99ff)),
                );
                for (hx, hy) in [(0., 0.), (1., 0.), (0., 1.), (1., 1.)] {
                    root = root.child(
                        div()
                            .absolute()
                            .left(px((x - LEFT + (rect.x + rect.width * hx) * z - 3.) as f32))
                            .top(px((y - TOP + (rect.y + rect.height * hy) * z - 3.) as f32))
                            .w(px(6.))
                            .h(px(6.))
                            .bg(rgb(0xffffff))
                            .border_1()
                            .border_color(rgb(0x0d99ff)),
                    );
                }
            }
            let marker = div()
                .id(SharedString::from(format!("request-marker-{id}")))
                .absolute()
                .left(px((x - LEFT + rect.x * z) as f32))
                .top(px((y - TOP + rect.y * z - 20.) as f32))
                .max_w(px((rect.width.max(80.) * z) as f32))
                .px(px(SPACE_3))
                .py(px(SPACE_1))
                .border_1()
                .border_color(if selected {
                    t.annotation
                } else {
                    border_color(t.annotation, t.text)
                })
                .rounded(px(RADIUS_XS))
                .bg(Rgba {
                    a: 0.88,
                    ..t.canvas_bed
                })
                .text_color(t.text)
                .text_size(px(TEXT_XS))
                .font_weight(WEIGHT_MEDIUM)
                .cursor_pointer()
                .hover(move |d| d.border_color(t.annotation))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |s, _, w, cx| {
                    if w.modifiers().shift {
                        s.select_item(CanvasItem::Request(id), true);
                        cx.notify();
                    } else {
                        s.select_item(CanvasItem::Request(id), false);
                        s.edit_request(id, cx);
                    }
                }))
                .child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .child(SharedString::new(label)),
                );
            root = root.child(if selected {
                marker
            } else {
                marker.border_dashed()
            });
        }
        if let Some(draft) = &self.request_draft {
            // The draft outlines its drawn area, or the targets a click picked.
            match &draft.area {
                Some(area) => shapes.push(area.shape.clone()),
                None => {
                    for target in &draft.targets {
                        if let Some(rect) = self.request_target_rect(target) {
                            shapes.push(RequestShape::Rect { rect });
                        }
                    }
                }
            }
        }
        if !self.polygon_points.is_empty() {
            let mut points = self.polygon_points.clone();
            if let Some(cursor) = self.request_cursor {
                points.push(cursor);
            }
            shapes.push(RequestShape::Polygon { points });
        }
        if let Some(drag) = self
            .drag
            .as_ref()
            .filter(|d| matches!(d.item, Some(DragItem::Draw("request"))))
        {
            let rect = super::transform::drawn(drag);
            shapes.push(match self.request_shape {
                "ellipse" => RequestShape::Ellipse { rect },
                "freehand" => RequestShape::Freehand {
                    points: drag.points.clone(),
                },
                _ => RequestShape::Rect { rect },
            });
        }
        let rect = |rect: Rect| RequestShape::Rect { rect };
        let fills = shapes
            .iter()
            .filter_map(|s| area(s, self.camera))
            .collect::<Vec<_>>();
        let paths = shapes
            .iter()
            .filter_map(|s| outline(s, self.camera))
            .collect::<Vec<_>>();
        let highlight_fills = highlights
            .iter()
            .filter_map(|r| area(&rect(*r), self.camera))
            .collect::<Vec<_>>();
        let highlight_paths = highlights
            .iter()
            .filter_map(|r| outline(&rect(*r), self.camera))
            .collect::<Vec<_>>();
        let fill = Rgba {
            a: 0.06,
            ..t.annotation
        };
        let highlight_fill = Rgba {
            a: 0.07,
            ..t.annotation
        };
        root.child(
            gpui::canvas(
                |_, _, _| {},
                move |_, _, w, _| {
                    for path in fills {
                        w.paint_path(path, fill);
                    }
                    for path in highlight_fills {
                        w.paint_path(path, highlight_fill);
                    }
                    for path in paths {
                        w.paint_path(path, t.annotation);
                    }
                    for path in highlight_paths {
                        w.paint_path(path, t.annotation);
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }
}
