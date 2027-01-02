use super::*;

impl AppView {
    pub(super) fn select_item(&mut self, item: CanvasItem, additive: bool) {
        self.selected_boundary = None;
        self.additional_boundaries.clear();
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
        self.selected_boundary = None;
        self.additional_boundaries.clear();
        self.nudge_interrupted |= self.selected.is_some() || !self.additional.is_empty();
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
        self.reset_tint_preview();
    }

    pub(super) fn clear_elements(&mut self) {
        self.selected_boundary = None;
        self.additional_boundaries.clear();
        self.selected = None;
        self.additional.clear();
        self.selected_items.clear();
        self.transform_bar_hidden_for = None;
        if self.tool == "transform" {
            self.set_tool("select");
        }
        self.web_preview_css = None;
        self.reset_tint_preview();
    }

    pub(super) fn clear_links(&mut self) {
        self.reference = None;
        self.pointer = None;
    }

    pub(super) fn replace_selected(&mut self, target: Option<(Uuid, Uuid, Uuid)>) {
        self.selected_boundary = None;
        self.additional_boundaries.clear();
        self.nudge_interrupted |= self.selected != target || !self.additional.is_empty();
        self.selected = target;
        self.additional.clear();
        self.selected_items.clear();
        if target.is_some() {
            self.reference = None;
            self.pointer = None;
        }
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
        self.activate_boundary_without_selection(page, size);
        self.selected_boundary = Some((page, size));
    }

    pub(super) fn select_boundary_additive(&mut self, page: Uuid, size: Uuid) {
        let target = (page, size);
        if !self.selection().is_empty()
            || !self.selected_items.is_empty()
            || self.reference.is_some()
            || self.pointer.is_some()
        {
            self.select_boundary(page, size);
            return;
        }
        let mut current: BTreeSet<(Uuid, Uuid)> = self.additional_boundaries.clone();
        if let Some(primary) = self.selected_boundary.or(self.boundary) {
            current.insert(primary);
        }
        if current.contains(&target) && current.len() > 1 {
            current.remove(&target);
            let next_primary = self
                .boundary
                .filter(|b| *b != target && current.contains(b))
                .or_else(|| current.iter().next().copied());
            self.boundary = next_primary;
            self.selected_boundary = next_primary;
            if let Some(primary) = next_primary {
                current.remove(&primary);
            }
            self.additional_boundaries = current;
        } else {
            current.remove(&target);
            self.boundary = Some(target);
            self.selected_boundary = Some(target);
            self.additional_boundaries = current;
        }
    }

    pub(super) fn selected_boundaries(&self) -> Vec<(Uuid, Uuid)> {
        if !self.selection().is_empty()
            || !self.selected_items.is_empty()
            || self.reference.is_some()
            || self.pointer.is_some()
        {
            return Vec::new();
        }
        let Some(primary) = self.boundary else {
            return Vec::new();
        };
        let mut set = self.additional_boundaries.clone();
        set.insert(primary);
        let mut ordered = Vec::with_capacity(set.len());
        for page in &self.session.project().pages {
            for size in &page.sizes {
                if set.remove(&(page.id, size.id)) {
                    ordered.push((page.id, size.id));
                }
            }
        }
        ordered
    }

    pub(super) fn activate_boundary_without_selection(&mut self, page: Uuid, size: Uuid) {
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
                if self.input_router.canvas_drag().is_none()
                    && self.input_router.reference_resize_drag().is_none()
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
        self.input_router
            .select_rotate_drag()
            .map(|drag| {
                drag.origins
                    .iter()
                    .map(|o| ((o.page, o.size, o.id), o.next_rotation))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn live_document_rotation_quad(&self, hit: &Hit) -> Option<super::scene_quad::SceneQuad> {
        let drag = self.input_router.select_rotate_drag()?;
        let origin = drag.origins.iter().find(|o|(o.page,o.size,o.id)==(hit.page,hit.size,hit.element.id))?;
        let quad = origin.document_quad?;
        let gesture = desegnos_core::ArtworkTransform::rotate(origin.next_rotation-origin.rotation).about(drag.pivot);
        quad.transformed_world(gesture)
    }

    pub(super) fn is_auto_fit_group(&self, hit: &Hit) -> bool {
        hit.element.kind == ElementKind::Group
            && !self.is_mask_frame(hit)
            && !hit.element.children.is_empty()
            && (!self.is_document_hit(hit) || hit.element.layout == desegnos_core::ElementLayout::Free)
    }

    pub(super) fn auto_fit_group_quad(
        &self, hit: &Hit,
    ) -> Option<super::scene_quad::SceneQuad> {
        use super::scene_quad::{PickEligibility, SceneQuad};
        if !self.is_auto_fit_group(hit) {
            return None;
        }
        let layout = (hit.page, hit.size);
        let children = hit.element.children.iter().filter_map(|child| {
            let child = self.hit_for_target((hit.page, child.id, hit.size))?;
            if self.is_auto_fit_group(child) {
                return self.auto_fit_group_quad(child);
            }
            (child.painted
                && !self.cef_canvas.is_hidden_in_dom(layout, child.element.id)
                && !self.cef_canvas.is_invisible_in_dom(layout, child.element.id))
                .then(|| self.scene_quad_for(child))
        });
        let own = self.painted_logical_group_quad(hit);
        SceneQuad::union_aabb(own.into_iter().chain(children), PickEligibility::Pickable, 0)
    }

    pub(super) fn painted_logical_group_quad(&self, hit: &Hit) -> Option<super::scene_quad::SceneQuad> {
        let artboard = (hit.page, hit.size);
        let layout = self.session.project().page(hit.page).ok()?.size(hit.size)?;
        let code = layout.document_source()?;
        let id = hit.element.id;
        if !code.logical_groups().contains_key(&id)
            || desegnos_core::document_hook_declares_no_box(code, id, f64::from(layout.width))
            || self.cef_canvas.is_hidden_in_dom(artboard, id)
            || self.cef_canvas.is_invisible_in_dom(artboard, id)
        {
            return None;
        }
        self.cef_canvas.live_quad(artboard, id).filter(|quad| {
            quad.basis_exact && quad.local_size.0 > 0. && quad.local_size.1 > 0.
        })
    }

    pub(super) fn scene_quad_for(&self, hit: &Hit) -> super::scene_quad::SceneQuad {
        let artboard = (hit.page, hit.size);
        let eligibility = if self.cef_canvas.is_hidden_in_dom(artboard, hit.element.id)
            || !hit.painted
        {
            super::scene_quad::PickEligibility::HiddenInDom
        } else {
            super::scene_quad::PickEligibility::Pickable
        };
        if let Some(quad) = self.auto_fit_group_quad(hit) {
            return quad;
        }
        if let Some(quad) = self.cef_canvas.live_quad(artboard, hit.element.id) {
            return quad;
        }
        if let Some(visual) = hit.visual.as_deref() {
            return super::scene_quad::SceneQuad::from_rect_and_matrix(
                hit.rect,
                *visual,
                eligibility,
                0,
            );
        }
        let rect = if hit.element.rotation.abs() >= 1e-4
            && hit.element.rect.width > 0.
            && hit.element.rect.height > 0.
        {
            let cx = hit.rect.x + hit.rect.width * 0.5;
            let cy = hit.rect.y + hit.rect.height * 0.5;
            Rect {
                x: cx - hit.element.rect.width * 0.5,
                y: cy - hit.element.rect.height * 0.5,
                width: hit.element.rect.width,
                height: hit.element.rect.height,
            }
        } else {
            hit.rect
        };
        super::scene_quad::SceneQuad::from_rect_and_rotation(
            rect,
            hit.element.rotation,
            eligibility,
            0,
        )
    }

    pub(super) fn unrotated_world_rect_for(&self, hit: &Hit) -> Rect {
        self.scene_quad_for(hit).unrotated_rect_about_center()
    }

    pub(super) fn selection_quad(&self) -> Option<super::scene_quad::SceneQuad> {
        if self.vector_edit.is_some() {
            return None;
        }
        if let Some(drag) = self.input_router.canvas_drag().filter(|d| {
            d.modifiers.alt
                && d.resize.is_none()
                && !d.pan
                && !d.zoom
                && !d.marquee
                && d.item.is_none()
                && transform::drag_moved_past_slop(self.camera, d, 2.)
        }) && let Some(DocumentDragCopy::Prepared { origins, .. }) = drag.document_copy.as_deref()
            && !origins.is_empty()
            && self.selected_references().is_empty()
        {
            let ((dx, dy), _) = self.drag_translation(drag);
            if origins.len() == 1 {
                return Some(origins[0].1.translated(dx, dy));
            }
            if let Some(bounds) = transform::bounds_rects(
                origins.iter().map(|(_, quad)| quad.translated(dx, dy).aabb()),
            ) {
                return Some(super::scene_quad::SceneQuad::from_rect(
                    bounds,
                    super::scene_quad::PickEligibility::Pickable,
                    0,
                ));
            }
        }
        if let Some(drag) = self.input_router.canvas_drag()
            && self.has_logical_group_resize(drag)
            && drag.dx.abs() + drag.dy.abs() > 2.
            && let Some(plan) = self.logical_group_resize(drag, drag.dx / drag.camera[2], drag.dy / drag.camera[2])
        {
            return Some(super::scene_quad::SceneQuad::from_rect(
                plan.after, super::scene_quad::PickEligibility::Pickable, 0,
            ));
        }
        let editable: Vec<Hit> = self.selection().into_iter().filter(|h| h.editable && !self.is_dormant_hit(h)).collect();
        if editable.len() == 1 && self.selected_references().is_empty() {
            let hit = &editable[0];
            let mut quad = self.scene_quad_for(hit);
            if let Some(drag) = self.input_router.canvas_drag().filter(|d| {
                !d.pan
                    && !d.zoom
                    && !d.marquee
                    && d.item.is_none()
                    && d.origins.len() == 1
                    && d.references.is_empty()
                    && d.origins[0].element.id == hit.element.id
                    && transform::drag_moved_past_slop(self.camera, d, 2.)
            }) {
                let ((dx, dy), _) = self.drag_translation(drag);
                if let Some(corner) = drag.resize {
                    if self.has_logical_group_resize(drag) {
                        return Some(quad);
                    }
                    if !quad.is_plain_identity_linear() {
                        quad = self
                            .transformed_resize_quad(drag, &drag.origins[0], corner, dx, dy)
                            .0;
                    } else {
                        quad = super::scene_quad::SceneQuad::from_rect(
                            hit.rect,
                            quad.eligibility,
                            quad.paint_rank,
                        );
                    }
                } else {
                    quad = quad.translated(dx, dy);
                }
            }
            if let Some(quad) = self.live_document_rotation_quad(hit) {
                return Some(quad);
            }
            let live = self.live_select_rotations();
            let quad = live
                .get(&(hit.page, hit.size, hit.element.id))
                .copied()
                .map(|next| quad.rotated_about_center(next - hit.element.rotation))
                .unwrap_or(quad);
            return Some(quad);
        }
        self.selection_bounds().map(|bounds| {
            super::scene_quad::SceneQuad::from_rect(
                bounds,
                super::scene_quad::PickEligibility::Pickable,
                0,
            )
        })
    }

    pub(super) fn selection_bounds(&self) -> Option<Rect> {
        if let Some(drag) = self.input_router.canvas_drag().filter(|d| {
            d.modifiers.alt
                && d.resize.is_none()
                && !d.pan
                && !d.zoom
                && !d.marquee
                && d.item.is_none()
                && transform::drag_moved_past_slop(self.camera, d, 2.)
        }) && let Some(DocumentDragCopy::Prepared { origins, .. }) = drag.document_copy.as_deref()
            && !origins.is_empty()
        {
            let ((dx, dy), _) = self.drag_translation(drag);
            return transform::bounds_rects(
                origins
                    .iter()
                    .map(|(_, quad)| quad.translated(dx, dy).aabb())
                    .chain(
                        self.selected_references()
                            .iter()
                            .map(|r| Rect { x: r.rect.x + dx, y: r.rect.y + dy, ..r.rect }),
                    ),
            );
        }
        if let Some(drag) = self.input_router.canvas_drag()
            && drag.dx.abs() + drag.dy.abs() > 2.
            && let Some(plan) = self.logical_group_resize(drag, drag.dx / drag.camera[2], drag.dy / drag.camera[2])
        {
            return Some(plan.after);
        }
        let live_rotations = self.live_select_rotations();
        transform::bounds_rects(
            self.selection()
                .iter()
                .filter(|h| h.editable && !self.is_dormant_hit(h))
                .map(|h| {
                    let quad = self.scene_quad_for(h);
                    if let Some(quad) = self.live_document_rotation_quad(h) {
                        quad.aabb()
                    } else if let Some(&rot) = live_rotations.get(&(h.page, h.size, h.element.id)) {
                        rotated_aabb(quad.unrotated_rect_about_center(), rot)
                    } else {
                        quad.aabb()
                    }
                })
                .chain(self.selected_references().iter().map(|r| r.rect)),
        )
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
    use super::rotated_aabb;
    use crate::app::scene_quad::{PickEligibility, SceneQuad};
    use desegnos_core::{ArtworkTransform as Matrix2D, Rect};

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
    fn scene_quad_preserves_authored_css_dimensions_and_center_under_rotation() {
        let css_box = Rect {
            x: 100.0,
            y: 100.0,
            width: 410.0,
            height: 200.0,
        };
        let center = (css_box.x + css_box.width * 0.5, css_box.y + css_box.height * 0.5);
        let quad = SceneQuad::from_rect_and_matrix(
            css_box,
            Matrix2D::rotate(45.0).about(center),
            PickEligibility::Pickable,
            0,
        );
        let resolved = quad.unrotated_rect_about_center();
        assert!((resolved.width - 410.0).abs() < 1e-6);
        assert!((resolved.height - 200.0).abs() < 1e-6);
        assert!((resolved.x - css_box.x).abs() < 1e-6);
        assert!((resolved.y - css_box.y).abs() < 1e-6);
        let aabb = quad.aabb();
        let expected_aabb = rotated_aabb(css_box, 45.0);
        assert!((aabb.width - expected_aabb.width).abs() < 1e-6);
        assert!((aabb.height - expected_aabb.height).abs() < 1e-6);
    }
}
