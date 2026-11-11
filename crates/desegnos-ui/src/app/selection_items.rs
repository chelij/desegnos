use super::*;

impl AppView {
    pub(super) fn select_item(&mut self, item: CanvasItem, additive: bool) {
        if additive {
            if let Some(id) = self.reference {
                self.selected_items.insert(CanvasItem::Reference(id));
            }
            if let Some(id) = self.pointer {
                self.selected_items.insert(CanvasItem::Pointer(id));
            }
            if !self.selected_items.remove(&item) {
                self.selected_items.insert(item);
            }
        } else if !self.selected_items.contains(&item) {
            self.selected_items.clear();
            self.selected_items.insert(item);
            self.selected = None;
            self.additional.clear();
        }
        self.reference = match item {
            CanvasItem::Reference(id) if self.selected_items.contains(&item) => Some(id),
            _ => None,
        };
        self.pointer = match item {
            CanvasItem::Pointer(id) if self.selected_items.contains(&item) => Some(id),
            _ => None,
        };
        self.boundary = None;
    }

    pub(super) fn selected_references(&self) -> Vec<desegnos_core::ReferenceItem> {
        self.canvas_project()
            .reference
            .iter()
            .filter(|r| self.reference_selected(r.id))
            .cloned()
            .collect()
    }
    pub(super) fn reference_selected(&self, id: Uuid) -> bool {
        if let Some(drag) = self.drag.as_ref().filter(|d| {
            d.modifiers.alt
                && d.resize.is_none()
                && !d.pan
                && d.dx.abs() + d.dy.abs() > 2.
                && matches!(d.item, None | Some(DragItem::Reference(_)))
        }) {
            return drag.reference_copies.iter().any(|r| r.id == id);
        }
        self.reference == Some(id) || self.selected_items.contains(&CanvasItem::Reference(id))
    }
    pub(super) fn selection_bounds(&self) -> Option<Rect> {
        transform::bounds_rects(
            self.selection()
                .iter()
                .filter(|h| h.editable)
                .map(|h| h.rect)
                .chain(self.selected_references().iter().map(|r| r.rect)),
        )
    }

    pub(super) fn reference_copies(&self) -> Vec<desegnos_core::ReferenceItem> {
        self.selected_references()
            .into_iter()
            .map(|mut r| {
                r.id = Uuid::new_v4();
                if let desegnos_core::ReferenceKind::Element { element, .. } = &mut r.kind {
                    fn renew(element: &mut Element) {
                        element.id = Uuid::new_v4();
                        for child in &mut element.children {
                            renew(child);
                        }
                    }
                    renew(element);
                }
                r
            })
            .collect()
    }
}
