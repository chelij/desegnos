use super::*;
use desegnos_core::{Rect, RequestShape, RequestTarget};

impl AppView {
    pub(super) fn request_target_rect(&self, target: &RequestTarget) -> Option<Rect> {
        match target {
            RequestTarget::Element { page, size, id } => {
                self.canvas_target_rect(self.session.project(), *page, *size, Some(*id))
            }
            RequestTarget::Boundary { page, size } => {
                self.canvas_target_rect(self.session.project(), *page, *size, None)
            }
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
        self.polygon_redo.clear();
        let points = std::mem::take(&mut self.polygon_points);
        self.request_cursor = None;
        self.begin_request_area(RequestShape::Polygon { points }, cx);
        self.tool = "select";
    }
}
