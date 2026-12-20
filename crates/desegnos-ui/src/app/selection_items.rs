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
        self.transform_bar_hidden_for = None;
        if self.tool == "transform" {
            self.set_tool("select");
        }
        self.web_preview_css = None;
    }

    pub(super) fn clear_elements(&mut self) {
        self.selected = None;
        self.additional.clear();
        self.selected_items.clear();
        self.transform_bar_hidden_for = None;
        if self.tool == "transform" {
            self.set_tool("select");
        }
        self.web_preview_css = None;
    }

    pub(super) fn clear_links(&mut self) {
        self.reference = None;
        self.pointer = None;
    }

    pub(super) fn replace_selected(&mut self, target: Option<(Uuid, Uuid, Uuid)>) {
        self.selected = target;
        self.additional.clear();
        self.selected_items.clear();
        if target.is_none() {
            self.transform_bar_hidden_for = None;
            if self.tool == "transform" {
                self.set_tool("select");
            }
        }
        self.sync_interaction_state_preview();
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
            .filter(|item| self.reference_selected(item.id))
            .cloned()
            .map(|mut item| {
                if self.drag.is_none()
                    && self.reference_resize.is_none()
                    && let Some(rect) = self.released_selection.as_ref()
                        .and_then(|release| release.references.get(&item.id))
                {
                    item.rect = *rect;
                }
                item
            })
            .collect()
    }
    pub(super) fn reference_selected(&self, id: Uuid) -> bool {
        self.reference == Some(id) || self.selected_items.contains(&CanvasItem::Reference(id))
    }
    fn live_select_rotations(&self) -> BTreeMap<(Uuid, Uuid, Uuid), f64> {
        self.cache
            .get("select-rotate-drag")
            .and_then(|drag| drag["origins"].as_array())
            .map(|origins| {
                origins
                    .iter()
                    .filter_map(|o| {
                        let page = o["page"].as_str().and_then(|s| Uuid::parse_str(s).ok())?;
                        let size = o["size"].as_str().and_then(|s| Uuid::parse_str(s).ok())?;
                        let id = o["id"].as_str().and_then(|s| Uuid::parse_str(s).ok())?;
                        let rot = o["nextRotation"]
                            .as_f64()
                            .or_else(|| o["rotation"].as_f64())?;
                        Some(((page, size, id), rot))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// True unrotated world rect for `hit`, preferring live unrotated CSS dimensions from CEF
    /// when available so CSS-sized authored elements match their visible box at any rotation.
    pub(super) fn unrotated_world_rect_for(&self, hit: &Hit) -> Rect {
        let live_size = self
            .cef_canvas
            .live_unrotated_size((hit.page, hit.size), hit.element.id);
        unrotated_world_rect_with_live_size(hit, live_size)
    }

    /// Oriented bounding box `(unrotated_world_rect, rotation_degrees)` for the active selection.
    /// For a single rotated element, the box rotates tightly with the element instead of expanding.
    pub(super) fn selection_obb(&self) -> Option<(Rect, f64)> {
        let editable: Vec<Hit> = self.selection().into_iter().filter(|h| h.editable).collect();
        if editable.len() == 1 && self.selected_references().is_empty() {
            let hit = &editable[0];
            let live = self.live_select_rotations();
            let rot = live
                .get(&(hit.page, hit.size, hit.element.id))
                .copied()
                .unwrap_or(hit.element.rotation);
            return Some((self.unrotated_world_rect_for(hit), rot));
        }
        self.selection_bounds().map(|bounds| (bounds, 0.0))
    }

    pub(super) fn selection_bounds(&self) -> Option<Rect> {
        let live_rotations = self.live_select_rotations();
        transform::bounds_rects(
            self.selection()
                .iter()
                .filter(|h| h.editable)
                .map(|h| {
                    let rot = live_rotations
                        .get(&(h.page, h.size, h.element.id))
                        .copied()
                        .unwrap_or(h.element.rotation);
                    rotated_aabb(self.unrotated_world_rect_for(h), rot)
                })
                .chain(self.selected_references().iter().map(|r| r.rect)),
        )
    }
}

/// True unrotated world rect for `hit`, centered at the live `hit.rect` center.
/// Prefers `live_unrotated_size` (DOM `offsetWidth`/`offsetHeight`) when present, falls back to
/// `hit.rect` when unrotated, and finally to `hit.element.rect` for rotated native elements.
pub(super) fn unrotated_world_rect_with_live_size(
    hit: &Hit,
    live_unrotated_size: Option<(f64, f64)>,
) -> Rect {
    let (width, height) = match live_unrotated_size {
        Some((w, h)) if w > 0. && h > 0. => (w, h),
        _ if hit.element.rotation.abs() < 1e-4 && hit.rect.width > 0. && hit.rect.height > 0. => {
            (hit.rect.width, hit.rect.height)
        }
        _ => (
            if hit.element.rect.width > 0. {
                hit.element.rect.width
            } else {
                hit.rect.width
            },
            if hit.element.rect.height > 0. {
                hit.element.rect.height
            } else {
                hit.rect.height
            },
        ),
    };
    let cx = hit.rect.x + hit.rect.width * 0.5;
    let cy = hit.rect.y + hit.rect.height * 0.5;
    Rect {
        x: cx - width * 0.5,
        y: cy - height * 0.5,
        width,
        height,
    }
}

pub(super) fn rotate_point_deg(
    point: (f64, f64),
    center: (f64, f64),
    degrees: f64,
) -> (f64, f64) {
    if !degrees.is_finite() || degrees.abs() < 1e-4 {
        return point;
    }
    let rad = degrees.to_radians();
    let (sin, cos) = rad.sin_cos();
    let dx = point.0 - center.0;
    let dy = point.1 - center.1;
    (center.0 + dx * cos - dy * sin, center.1 + dx * sin + dy * cos)
}

pub(super) fn rotated_aabb(rect: Rect, degrees: f64) -> Rect {
    if !degrees.is_finite() || degrees.abs() < 1e-4 {
        return rect;
    }
    let rad = degrees.to_radians();
    let cos = rad.cos().abs();
    let sin = rad.sin().abs();
    let width = rect.width * cos + rect.height * sin;
    let height = rect.width * sin + rect.height * cos;
    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + rect.height * 0.5;
    Rect {
        x: cx - width * 0.5,
        y: cy - height * 0.5,
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::{rotated_aabb, unrotated_world_rect_with_live_size};
    use crate::app::Hit;
    use desegnos_core::{ElementKind, Rect, empty_element};
    use uuid::Uuid;

    #[test]
    fn rotated_aabb_updates_bounding_box_around_same_center() {
        let r = Rect {
            x: 100.0,
            y: 200.0,
            width: 200.0,
            height: 60.0,
        };
        assert_eq!(rotated_aabb(r, 0.0), r);
        let r90 = rotated_aabb(r, 90.0);
        assert!((r90.width - 60.0).abs() < 1e-6);
        assert!((r90.height - 200.0).abs() < 1e-6);
        assert!((r90.x + r90.width * 0.5 - 200.0).abs() < 1e-6);
        assert!((r90.y + r90.height * 0.5 - 230.0).abs() < 1e-6);
    }

    #[test]
    fn unrotated_world_rect_uses_live_css_size_for_rotated_authored_elements() {
        let mut el = empty_element(
            ElementKind::Box,
            Rect {
                x: 100.0,
                y: 100.0,
                width: 360.0,
                height: 180.0,
            },
        );
        el.rotation = 45.0;
        let css_box = Rect {
            x: 100.0,
            y: 100.0,
            width: 410.0,
            height: 200.0,
        };
        // On CEF, hit.rect is getBoundingClientRect() of the 45°-rotated 410x200 CSS box.
        let cef_aabb = rotated_aabb(css_box, 45.0);
        let hit = Hit {
            page: Uuid::new_v4(),
            size: Uuid::new_v4(),
            parent: None,
            index: 0,
            element: crate::app::ElementHandle::owned(el),
            rect: cef_aabb,
            painted: true,
            editable: true,
            visual: None,
        };
        let resolved = unrotated_world_rect_with_live_size(&hit, Some((410.0, 200.0)));
        assert!((resolved.width - 410.0).abs() < 1e-6);
        assert!((resolved.height - 200.0).abs() < 1e-6);
        assert!((resolved.x - css_box.x).abs() < 1e-6);
        assert!((resolved.y - css_box.y).abs() < 1e-6);

        // Native element without CEF live_unrotated_size uses stored 360x180 centered on hit.rect.
        let native = unrotated_world_rect_with_live_size(&hit, None);
        assert!((native.width - 360.0).abs() < 1e-6);
        assert!((native.height - 180.0).abs() < 1e-6);
    }
}
