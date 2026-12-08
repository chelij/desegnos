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
    }

    pub(super) fn clear_selection(&mut self) {
        self.selected = None;
        self.additional.clear();
        self.selected_items.clear();
        self.reference = None;
        self.pointer = None;
    }

    pub(super) fn clear_elements(&mut self) {
        self.selected = None;
        self.additional.clear();
        self.selected_items.clear();
    }

    pub(super) fn clear_links(&mut self) {
        self.reference = None;
        self.pointer = None;
    }

    pub(super) fn replace_selected(&mut self, target: Option<(Uuid, Uuid, Uuid)>) {
        self.selected = target;
        self.additional.clear();
        self.selected_items.clear();
    }

    pub(super) fn set_selected_element(&mut self, target: (Uuid, Uuid, Uuid)) {
        self.replace_selected(Some(target));
    }

    pub(super) fn select_boundary(&mut self, page: Uuid, size: Uuid) {
        self.clear_selection();
        self.boundary = Some((page, size));
    }

    pub(super) fn clear_boundary_selection(&mut self) {
        self.clear_elements();
        self.reference = None;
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
}
