use super::*;
use desegnos_core::{PendingRequest, RequestArea, RequestPoint, RequestShape, RequestTarget};

pub(super) fn contains(shape: &RequestShape, p: RequestPoint) -> bool {
    match shape {
        RequestShape::Rect { rect: r } => {
            p.x >= r.x && p.y >= r.y && p.x <= r.x + r.width && p.y <= r.y + r.height
        }
        RequestShape::Ellipse { rect: r } => {
            let (rx, ry) = (r.width / 2., r.height / 2.);
            rx > 0.
                && ry > 0.
                && ((p.x - r.x - rx) / rx).powi(2) + ((p.y - r.y - ry) / ry).powi(2) <= 1.
        }
        RequestShape::Polygon { points } | RequestShape::Freehand { points } => {
            let Some(mut previous) = points.last().copied() else {
                return false;
            };
            let mut inside = false;
            for current in points {
                let (dx, dy) = (current.x - previous.x, current.y - previous.y);
                let length = dx * dx + dy * dy;
                let t = if length == 0. {
                    0.
                } else {
                    (((p.x - previous.x) * dx + (p.y - previous.y) * dy) / length).clamp(0., 1.)
                };
                if (p.x - previous.x - t * dx).hypot(p.y - previous.y - t * dy) <= 0.5 {
                    return true;
                }
                if (current.y > p.y) != (previous.y > p.y)
                    && p.x
                        < (previous.x - current.x) * (p.y - current.y) / (previous.y - current.y)
                            + current.x
                {
                    inside = !inside;
                }
                previous = *current;
            }
            inside
        }
    }
}

/// Move every part of an outline by the same world delta.
pub(super) fn translated(shape: &RequestShape, dx: f64, dy: f64) -> RequestShape {
    let point = |point: &RequestPoint| RequestPoint {
        x: point.x + dx,
        y: point.y + dy,
    };
    match shape {
        RequestShape::Rect { rect } => RequestShape::Rect {
            rect: Rect {
                x: rect.x + dx,
                y: rect.y + dy,
                ..*rect
            },
        },
        RequestShape::Ellipse { rect } => RequestShape::Ellipse {
            rect: Rect {
                x: rect.x + dx,
                y: rect.y + dy,
                ..*rect
            },
        },
        RequestShape::Polygon { points } => RequestShape::Polygon {
            points: points.iter().map(point).collect(),
        },
        RequestShape::Freehand { points } => RequestShape::Freehand {
            points: points.iter().map(point).collect(),
        },
    }
}

/// Scale an outline into a new bounding box, keeping its shape.
pub(super) fn scaled_to(shape: &RequestShape, before: Rect, after: Rect) -> RequestShape {
    let sx = if before.width > 0. {
        after.width / before.width
    } else {
        1.
    };
    let sy = if before.height > 0. {
        after.height / before.height
    } else {
        1.
    };
    let point = |point: &RequestPoint| RequestPoint {
        x: after.x + (point.x - before.x) * sx,
        y: after.y + (point.y - before.y) * sy,
    };
    match shape {
        RequestShape::Rect { .. } => RequestShape::Rect { rect: after },
        RequestShape::Ellipse { .. } => RequestShape::Ellipse { rect: after },
        RequestShape::Polygon { points } => RequestShape::Polygon {
            points: points.iter().map(point).collect(),
        },
        RequestShape::Freehand { points } => RequestShape::Freehand {
            points: points.iter().map(point).collect(),
        },
    }
}

pub(super) fn resized(
    shape: &RequestShape,
    corner: (i8, i8),
    delta: (f64, f64),
    ratio: bool,
    centre: bool,
) -> RequestShape {
    let before = shape.bounds();
    let after = super::transform::resized(before, corner, delta, ratio, centre);
    scaled_to(shape, before, after)
}

/// The corner handle under a world point, with the same screen tolerance as layer handles.
pub(super) fn handle_at(bounds: Rect, point: RequestPoint, tolerance: f64) -> Option<(i8, i8)> {
    for corner in [(-1, -1), (1, -1), (-1, 1), (1, 1)] {
        let x = if corner.0 < 0 {
            bounds.x
        } else {
            bounds.x + bounds.width
        };
        let y = if corner.1 < 0 {
            bounds.y
        } else {
            bounds.y + bounds.height
        };
        if (point.x - x).abs() <= tolerance && (point.y - y).abs() <= tolerance {
            return Some(corner);
        }
    }
    None
}

fn mostly_inside(shape: &RequestShape, r: Rect) -> bool {
    let mut covered = 0;
    for dx in [0.1, 0.5, 0.9] {
        for dy in [0.1, 0.5, 0.9] {
            if contains(
                shape,
                RequestPoint {
                    x: r.x + r.width * dx,
                    y: r.y + r.height * dy,
                },
            ) {
                covered += 1;
            }
        }
    }
    if contains(
        shape,
        RequestPoint {
            x: r.x + r.width / 2.,
            y: r.y + r.height / 2.,
        },
    ) {
        covered += 1;
    }
    covered >= 5
}

impl AppView {
    pub(super) fn covered_targets(&self, area: &RequestArea) -> Vec<RequestTarget> {
        let covered = self
            .hits
            .iter()
            .filter(|h| h.painted && mostly_inside(&area.shape, h.rect))
            .map(|h| (h.page, h.element.id, h.size))
            .collect::<BTreeSet<_>>();
        let mut targets = vec![];
        let mut pages = BTreeSet::new();
        for hit in &self.hits {
            if !covered.contains(&(hit.page, hit.element.id, hit.size)) {
                continue;
            }
            let mut parent = hit.parent;
            let mut nested = false;
            while let Some(id) = parent {
                if covered.contains(&(hit.page, id, hit.size)) {
                    nested = true;
                    break;
                }
                parent = self
                    .hits
                    .iter()
                    .find(|h| h.page == hit.page && h.size == hit.size && h.element.id == id)
                    .and_then(|h| h.parent);
            }
            if nested {
                continue;
            }
            pages.insert(hit.page);
            targets.push(RequestTarget::Element {
                page: hit.page,
                size: Some(hit.size),
                id: hit.element.id,
            });
        }
        for page in &self.session.project().pages {
            if pages.contains(&page.id) {
                continue;
            }
            for size in &page.sizes {
                if mostly_inside(
                    &area.shape,
                    Rect {
                        x: size.x,
                        y: size.y,
                        width: size.width as f64,
                        height: size.height as f64,
                    },
                ) {
                    targets.push(RequestTarget::Boundary {
                        page: page.id,
                        size: Some(size.id),
                    });
                }
            }
        }
        for item in &self.session.project().reference {
            if mostly_inside(&area.shape, item.rect) {
                targets.push(RequestTarget::Reference { id: item.id });
            }
        }
        for pointer in &self.session.project().pointers {
            if let Some((from, to)) = self.pointer_points(pointer) {
                let steps = ((to.x - from.x).hypot(to.y - from.y) / 8.)
                    .ceil()
                    .clamp(2., 400.) as usize;
                if (0..=steps).any(|i| {
                    let t = i as f64 / steps as f64;
                    contains(
                        &area.shape,
                        RequestPoint {
                            x: from.x + (to.x - from.x) * t,
                            y: from.y + (to.y - from.y) * t,
                        },
                    )
                }) {
                    targets.push(RequestTarget::Pointer { id: pointer.id });
                }
            }
        }
        if targets.is_empty()
            && let Some(page) = area.page
        {
            targets.push(RequestTarget::Boundary {
                page,
                size: area.size,
            });
        }
        targets
    }
    /// The corner handle of a selected request area under a world point.
    pub(super) fn request_handle_at(&self, x: f64, y: f64) -> Option<(Uuid, RequestArea, (i8, i8))> {
        let point = RequestPoint { x, y };
        let tolerance = 7. / self.camera[2];
        for item in &self.selected_items {
            let CanvasItem::Request(id) = item else {
                continue;
            };
            let Some(area) = self
                .session
                .project()
                .requests
                .iter()
                .find(|request| request.id == *id)
                .and_then(|request| request.area.clone())
            else {
                continue;
            };
            if let Some(corner) = handle_at(area.shape.bounds(), point, tolerance) {
                return Some((*id, area, corner));
            }
        }
        None
    }

    /// A selected request whose real outline contains a world point.
    pub(super) fn selected_request_under(&self, x: f64, y: f64) -> Option<(Uuid, RequestArea)> {
        let point = RequestPoint { x, y };
        for item in &self.selected_items {
            let CanvasItem::Request(id) = item else {
                continue;
            };
            let Some(area) = self
                .session
                .project()
                .requests
                .iter()
                .find(|request| request.id == *id)
                .and_then(|request| request.area.clone())
            else {
                continue;
            };
            if contains(&area.shape, point) {
                return Some((*id, area));
            }
        }
        None
    }

    pub(super) fn request_with_area(&self, id: Uuid) -> Option<PendingRequest> {
        self.session
            .project()
            .requests
            .iter()
            .find(|request| request.id == id)
            .cloned()
    }

    pub(super) fn begin_request_area(&mut self, shape: RequestShape, cx: &mut Context<Self>) {
        let r = shape.bounds();
        let boundary = self.boundary_at(r.x + r.width / 2., r.y + r.height / 2.);
        let (page, size) = boundary
            .map(|(p, s)| (Some(p), Some(s.id)))
            .unwrap_or((None, None));
        let area = RequestArea { page, size, shape };
        let targets = self.covered_targets(&area);
        self.cache.insert("request-targets".into(), json!(targets));
        self.cache.insert("request-area".into(), json!(area));
        // The tool drafts inline on the canvas; only the panel's own actions open a panel.
        self.request_draft = Some(RequestDraft {
            targets,
            area: Some(area),
        });
        self.fields.reset("request-draft");
        cx.notify();
    }
    pub(super) fn request_from_shape(&mut self, cx: &mut Context<Self>) {
        let Some(hit) = self.hit().cloned() else {
            return;
        };
        let shape = if hit.element.kind == ElementKind::Ellipse {
            RequestShape::Ellipse { rect: hit.rect }
        } else {
            RequestShape::Rect { rect: hit.rect }
        };
        let area = RequestArea {
            page: Some(hit.page),
            size: Some(hit.size),
            shape,
        };
        let mut targets = self.covered_targets(&area);
        let target = RequestTarget::Element {
            page: hit.page,
            size: Some(hit.size),
            id: hit.element.id,
        };
        if !targets.contains(&target) {
            targets.push(target);
        }
        self.cache.insert("request-targets".into(), json!(targets));
        self.cache.insert("request-area".into(), json!(area));
        self.show_panel("request", cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{handle_at, scaled_to, translated};
    use desegnos_core::{Rect, RequestPoint, RequestShape};

    fn rect() -> Rect {
        Rect {
            x: 10.,
            y: 20.,
            width: 100.,
            height: 50.,
        }
    }

    #[test]
    fn moving_an_outline_keeps_its_shape() {
        let moved = translated(&RequestShape::Rect { rect: rect() }, 5., -3.);
        assert_eq!(
            moved.bounds(),
            Rect {
                x: 15.,
                y: 17.,
                ..rect()
            }
        );
        let polygon = translated(
            &RequestShape::Polygon {
                points: vec![
                    RequestPoint { x: 0., y: 0. },
                    RequestPoint { x: 10., y: 0. },
                    RequestPoint { x: 0., y: 10. },
                ],
            },
            4.,
            6.,
        );
        assert_eq!(
            polygon,
            RequestShape::Polygon {
                points: vec![
                    RequestPoint { x: 4., y: 6. },
                    RequestPoint { x: 14., y: 6. },
                    RequestPoint { x: 4., y: 16. },
                ],
            }
        );
    }

    #[test]
    fn scaling_moves_every_point_into_the_new_bounds() {
        let shape = RequestShape::Polygon {
            points: vec![
                RequestPoint { x: 10., y: 20. },
                RequestPoint { x: 110., y: 20. },
                RequestPoint { x: 110., y: 70. },
                RequestPoint { x: 10., y: 70. },
            ],
        };
        let after = Rect {
            x: 0.,
            y: 0.,
            width: 50.,
            height: 100.,
        };
        assert_eq!(
            scaled_to(&shape, shape.bounds(), after),
            RequestShape::Polygon {
                points: vec![
                    RequestPoint { x: 0., y: 0. },
                    RequestPoint { x: 50., y: 0. },
                    RequestPoint { x: 50., y: 100. },
                    RequestPoint { x: 0., y: 100. },
                ],
            }
        );
    }

    #[test]
    fn corner_handles_answer_only_near_the_corners() {
        let bounds = rect();
        assert_eq!(
            handle_at(bounds, RequestPoint { x: 10., y: 20. }, 2.),
            Some((-1, -1))
        );
        assert_eq!(
            handle_at(bounds, RequestPoint { x: 110., y: 70. }, 2.),
            Some((1, 1))
        );
        assert_eq!(handle_at(bounds, RequestPoint { x: 60., y: 45. }, 2.), None);
    }
}
