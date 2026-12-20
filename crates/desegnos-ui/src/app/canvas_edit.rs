use super::actions::{keymap, normalized};
use super::*;
use gpui_component::{
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    input::{Input, InputEvent},
    tooltip::Tooltip,
};

fn pointer_hits_movable_selection(
    selection: &[Hit],
    world: (f64, f64),
    live_rect: impl Fn(&Hit) -> Option<Rect>,
) -> bool {
    selection.iter().any(|hit| {
        if !hit.editable || hit.element.locked || !hit.painted {
            return false;
        }
        match live_rect(hit) {
            Some(rect) => world_contains(rect, world.0, world.1),
            None => hit.contains_world(world),
        }
    })
}

pub(super) fn world_contains(rect: Rect, x: f64, y: f64) -> bool {
    x >= rect.x && y >= rect.y && x <= rect.x + rect.width && y <= rect.y + rect.height
}

pub(super) fn overlap_area(a: Rect, b: Rect) -> f64 {
    let aw = a.width.max(1.);
    let ah = a.height.max(1.);
    let bw = b.width.max(1.);
    let bh = b.height.max(1.);
    let x = (a.x + aw).min(b.x + bw) - a.x.max(b.x);
    let y = (a.y + ah).min(b.y + bh) - a.y.max(b.y);
    if x > 0. && y > 0. { x * y } else { 0. }
}

#[derive(Default)]
struct CopyInsertion {
    index: usize,
    elements: Vec<Element>,
}

type IconSegment = (f64, f64, f64, f64);


#[derive(Clone, Copy)]
pub(super) struct CanvasMenu {
    position: Point<Pixels>,
    pub(super) artwork: bool,
}

pub(super) fn popup_surface<D: Styled>(frame: D, radius: f32, cx: &App) -> D {
    let theme = crate::theme::tokens(cx);
    frame
        .rounded(px(radius))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_raised)
        .shadow(theme.shadow_2())
}

fn scale_children(
    elements: &[Element],
    scale_x: f64,
    scale_y: f64,
    size: Uuid,
    patches: &mut Vec<ElementPatch>,
) {
    for child in elements {
        patches.push(ElementPatch {
            id: child.id,
            rect: Some(Rect {
                x: child.rect.x * scale_x,
                y: child.rect.y * scale_y,
                width: child.rect.width * scale_x,
                height: child.rect.height * scale_y,
            }),
            size_id: Some(size),
            ..Default::default()
        });
        scale_children(&child.children, scale_x, scale_y, size, patches);
    }
}

type SelectionTarget = (Uuid, Uuid, Uuid);

pub(super) struct ReleasedSelection {
    pub(super) token: Uuid,
    primary: Option<SelectionTarget>,
    additional: BTreeSet<SelectionTarget>,
    hits: Vec<Hit>,
    pub(super) references: BTreeMap<Uuid, Rect>,
}

impl ReleasedSelection {
    fn capture(app: &AppView, project: &Project, live_hits: bool) -> Self {
        let mut hits = if live_hits {
            app.hits.iter().filter(|hit| app.is_selected_hit(hit)).cloned().collect()
        } else {
            let targets = app.additional.iter().copied().chain(app.selected);
            let layouts: BTreeSet<_> = targets.map(|(page, _, size)| (page, size)).collect();
            let mut hits = vec![];
            for (page_id, size_id) in layouts {
                let Ok(page) = project.page(page_id) else {
                    continue;
                };
                let Some(size) = page.size(size_id) else {
                    continue;
                };
                let forest = Arc::new(desegnos_core::resolve_layout_elements(project, page, size.id));
                let mut layout_hits = vec![];
                AppView::collect_layout_hits(&forest, page_id, size, &mut layout_hits);
                layout_hits.retain(|hit| app.is_selected_hit(hit));
                let bounds = desegnos_core::canvas_layout_bounds(project, page, size, &forest);
                AppView::apply_layout_hit_bounds(&mut layout_hits, size, &bounds);
                hits.extend(layout_hits);
            }
            hits
        };
        for hit in &mut hits {
            hit.rect = app.effective_hit_rect(hit);
        }
        Self {
            token: Uuid::new_v4(),
            primary: app.selected,
            additional: app.additional.clone(),
            hits,
            references: project.reference.iter()
                .filter(|item| app.reference_selected(item.id))
                .map(|item| (item.id, item.rect))
                .collect(),
        }
    }
}

impl AppView {
    fn is_selected_hit(&self, hit: &Hit) -> bool {
        let target = (hit.page, hit.element.id, hit.size);
        self.selected == Some(target) || self.additional.contains(&target)
    }

    pub(super) fn effective_hit_rect(&self, hit: &Hit) -> Rect {
        self.cef_canvas
            .live_rect((hit.page, hit.size), hit.element.id)
            .unwrap_or(hit.rect)
    }

    pub(super) fn selection(&self) -> Vec<Hit> {
        if self.drag.is_none()
            && let Some(released) = &self.released_selection
            && self.selected == released.primary
            && self.additional == released.additional
        {
            return released.hits.iter().cloned().map(|mut hit| {
                hit.editable &= !self.request_locks_layer(hit.element.id);
                hit
            }).collect();
        }
        let copies = self.drag.as_ref().filter(|d| {
            d.modifiers.alt
                && d.resize.is_none()
                && !d.pan
                && !d.origins.is_empty()
                && matches!(d.item, None | Some(DragItem::Reference(_)))
                && d.dx.abs() + d.dy.abs() > 2.
        });
        let live_drag = self.drag.as_ref().filter(|d| {
            !d.pan
                && !d.zoom
                && !d.marquee
                && d.item.is_none()
                && !d.origins.is_empty()
                && d.dx.abs() + d.dy.abs() > 2.
                && !(d.modifiers.alt && d.resize.is_none())
        });
        let live_transform = live_drag.map(|d| {
            let ((dx, dy), _) = self.drag_translation(d);
            let resize = d.resize.and_then(|corner| {
                let before = transform::bounds_rects(
                    d.origins
                        .iter()
                        .map(|h| h.rect)
                        .chain(d.references.iter().map(|r| r.rect)),
                )?;
                let (after, _) = self.drag_resize_rect(d, before, corner, dx, dy);
                Some((before, after))
            });
            (d, dx, dy, resize)
        });
        let mut indices: Vec<usize> = if let Some(drag) = copies {
            drag.copies
                .iter()
                .filter_map(|copy| {
                    self.hit_index
                        .get(&(copy.page, copy.element.id, copy.size))
                        .copied()
                })
                .collect()
        } else {
            self.selected
                .into_iter()
                .chain(self.additional.iter().copied())
                .filter_map(|key| self.hit_index.get(&key).copied())
                .collect()
        };
        indices.sort_unstable();
        indices.dedup();
        indices
            .into_iter()
            .filter_map(|idx| self.hits.get(idx).cloned())
            .map(|mut h| {
                h.rect = self.effective_hit_rect(&h);
                h.editable &= !self.request_locks_layer(h.element.id);
                if let Some((d, dx, dy, resize)) = live_transform
                    && let Some(origin) = d.origins.iter().find(|o| {
                        o.page == h.page && o.size == h.size && o.element.id == h.element.id
                    })
                {
                    if let Some((before, after)) = resize {
                        let sx = after.width / before.width.max(1.);
                        let sy = after.height / before.height.max(1.);
                        h.rect = Rect {
                            x: after.x + (origin.rect.x - before.x) * sx,
                            y: after.y + (origin.rect.y - before.y) * sy,
                            width: (origin.rect.width * sx).max(1.),
                            height: (origin.rect.height * sy).max(1.),
                        };
                    } else {
                        h.rect = Rect {
                            x: origin.rect.x + dx,
                            y: origin.rect.y + dy,
                            width: origin.rect.width,
                            height: origin.rect.height,
                        };
                        if let Some(visual) = &mut h.visual {
                            use desegnos_core::ArtworkTransform as Matrix;
                            **visual = Matrix::translate(dx, dy)
                                .compose(**visual)
                                .compose(Matrix::translate(-dx, -dy));
                        }
                    }
                }
                h
            })
            .collect()
    }

    pub(super) fn selection_layer_count(&self) -> usize {
        self.selection()
            .iter()
            .map(|hit| (hit.page, hit.element.id))
            .collect::<BTreeSet<_>>()
            .len()
    }

    pub(super) fn down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.vector_edit.is_some() && e.button == MouseButton::Left && !self.hold_pan {
            self.vector_edit_mouse_down(e, window, cx);
            return;
        }
        if self.cef_inline_mouse_down(e, cx) {
            return;
        }
        if self.point_on_handle(e.position) || !self.cef_mouse_down(e, window, cx) {
            self.down_at(e, None, false, window, cx);
        }
    }

    pub(super) fn down_at(
        &mut self,
        e: &MouseDownEvent,
        browser_hit: Option<Option<(Uuid, Uuid, Uuid)>>,
        browser_hit_passive: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let middle = e.button == MouseButton::Middle;
        let panel_blocks =
            self.panel == Some("settings") || (!middle && self.panel == Some("menu"));
        let overlay_blocks = middle
            && (self.palette_open || self.paste_choice.is_some() || self.choosing_file());
        if self.modal.is_some()
            || self.web.is_some()
            || self.preview_cef.is_some()
            || panel_blocks
            || overlay_blocks
        {
            return;
        }
        if !middle
            && let Some(dropper) = self.eyedropper.take()
        {
            if let Some(hex) = self.sample_canvas_hex(e.position) {
                self.remember_colour(dropper.kind, &hex);
                (dropper.commit)(self, Some(hex), cx);
            }
            cx.notify();
            return;
        }
        self.context_menu = None;
        self.paste_choice = None;
        self.cache.remove("inline-bar-focused");
        if self.cache.contains_key("image-crop") {
            self.commit_image_crop(window, cx);
        }
        let closed_popover = self
            .cache
            .keys()
            .filter(|k| k.starts_with("property:") && k.ends_with(":fonts"))
            .cloned()
            .collect::<Vec<_>>();
        for key in closed_popover {
            self.cache.remove(&key);
        }
        if self.cache.remove("property-hover-preview").is_some()
            || self.web_preview_css.take().is_some()
        {
            self.refresh();
        }
        if !middle && self.released_geometry_preview.is_some() {
            self.refresh();
        }
        if self.width_preview.take().is_some() {
            self.refresh();
            cx.notify();
            return;
        }
        self.flush_properties(cx);
        {
            if let Some(id) = self.reference {
                self.selected_items.insert(CanvasItem::Reference(id));
            }
            if let Some(id) = self.pointer {
                self.selected_items.insert(CanvasItem::Pointer(id));
            }
        }
        if browser_hit.is_some() || !self.point_on_handle(e.position) {
            window.focus(&self.focus);
        }
        if self.play.is_some() {
            self.play_click(e.position, window, cx);
            return;
        }
        let pan = self.tool == "pan"
            || self.hold_pan
            || self.hold_zoom
            || e.button == MouseButton::Middle;
        if !pan && self.tool == "request" && self.request_shape == "polygon" {
            let point = transform::camera_world(self.camera, e.position);
            let size = self.boundary_at(point.0, point.1).map(|(_, size)| size.id);
            let (x, y) = self.snap_point(point, size);
            let p = desegnos_core::RequestPoint { x, y };
            if self.polygon_points.len() < desegnos_core::limits::MAX_REQUEST_SHAPE_POINTS {
                self.polygon_points.push(p);
            }
            if e.click_count >= 2 && self.polygon_points.len() >= 3 {
                self.finish_polygon(cx);
            }
            cx.notify();
            return;
        }
        if !pan
            && matches!(
                self.tool,
                "rectangle" | "text" | "ellipse" | "line" | "boundary" | "request" | "note" | "insert"
            )
        {
            self.begin_item_drag(e, DragItem::Draw(self.tool));
            cx.notify();
            return;
        }
        let (wx, wy) = transform::camera_world(self.camera, e.position);
        if !pan && self.tool == "points" && e.button == MouseButton::Left {
            if let Some((target, is_clip)) = self.pick_vector_target_at((wx, wy), browser_hit) {
                self.begin_vector_node_edit(target, is_clip, cx);
                return;
            }
            self.clear_selection();
            cx.notify();
            return;
        }
        if self.tool == "select"
            && e.button == MouseButton::Left
            && e.click_count == 2
            && let Some(resolved) = self.resolve_hit_target((wx, wy), browser_hit, false)
            && let Some(hit) = self.hit_for_target(resolved)
            && hit.editable
            && !self.request_locks_layer(hit.element.id)
            && self.editable_text_value(hit).is_some()
        {
            let target = (hit.page, hit.element.id, hit.size);
            self.set_selected_element(target);
            self.boundary = Some((target.0, target.2));
            self.start_inline_text(target, window, cx);
            cx.notify();
            return;
        }
        if self.tool == "select"
            && e.button == MouseButton::Left
            && e.click_count == 2
            && let Some(hit) = self.hits.iter().rev().find(|h| {
                h.editable
                    && !self.request_locks_layer(h.element.id)
                    && matches!(h.element.kind, ElementKind::Path { .. })
                    && browser_hit.map_or_else(
                        || h.contains_world((wx, wy)),
                        |hit| hit == Some((h.page, h.element.id, h.size)),
                    )
            })
        {
            let target = (hit.page, hit.element.id, hit.size);
            self.begin_vector_node_edit(target, false, cx);
            return;
        }
        if self.tool == "select"
            && e.button == MouseButton::Left
            && e.click_count == 2
            && let Some(hit) = self.hits.iter().rev().find(|h| {
                h.editable
                    && !self.request_locks_layer(h.element.id)
                    && is_croppable_image_element(&h.element)
                    && browser_hit.map_or_else(
                        || h.contains_world((wx, wy)),
                        |hit| hit == Some((h.page, h.element.id, h.size)),
                    )
            })
        {
            let target = (hit.page, hit.element.id, hit.size);
            let rect = hit.rect;
            self.begin_image_crop(target, rect, window, cx);
            return;
        }
        let art = !pan && self.tool == "transform";
        let plain = !e.modifiers.shift && !e.modifiers.control && !e.modifiers.platform;
        if art && self.begin_artwork_drag(e.position, cx) {
            return;
        }
        let resize = if pan || self.tool == "transform" || self.request_locks_selection() {
            None
        } else {
            self.selection_obb().and_then(|(rect, rot)| {
                let center = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
                let local = super::selection_items::rotate_point_deg((wx, wy), center, -rot);
                layer_handle_at(rect, local, 7. / self.camera[2], !self.selection().is_empty())
            })
        };
        if resize.is_none() && !pan && self.begin_select_rotate_drag(e, cx) {
            return;
        }
        if resize.is_none() && self.item_tool(e, window, cx) {
            return;
        }
        if resize.is_some() {
            self.reference = None;
            self.pointer = None;
        }
        let mut marquee = false;
        let mut toggle = None;
        let mut click_select = None;
        if !pan && resize.is_none() {
            let target = if art && plain && self.artwork_body_at((wx, wy)) {
                self.selected
            } else {
                self.resolve_hit_target((wx, wy), browser_hit, browser_hit_passive)
            };
            if browser_hit_passive && plain {
                let ordinary = self.resolve_hit_target((wx, wy), browser_hit, false);
                if ordinary.is_some() && ordinary != target {
                    click_select = ordinary;
                }
            }
            if e.modifiers.shift || e.modifiers.control || e.modifiers.platform {
                if let Some(target) = target {
                    if self.selected == Some(target) || self.additional.contains(&target) {
                        toggle = Some(target);
                    } else {
                        self.additional.insert(target);
                        if self.selected.is_none() {
                            self.selected = self.additional.pop_first();
                        }
                    }
                }
            } else if target
                .is_none_or(|t| self.selected != Some(t) && !self.additional.contains(&t))
            {
                let defer_front_select = self.tool == "select"
                    && !self.paint_format
                    && plain
                    && !e.modifiers.alt
                    && !self.request_locks_selection()
                    && target.is_some()
                    && pointer_hits_movable_selection(&self.selection(), (wx, wy), |hit| {
                        self.cef_canvas
                            .live_rect((hit.page, hit.size), hit.element.id)
                    });
                if defer_front_select {
                    click_select = click_select.or(target);
                } else {
                    self.replace_selected(target);
                }
            }
            marquee = target.is_none();
            if click_select != target
                && let Some((page, _, size)) = target
            {
                self.boundary = Some((page, size));
                self.reference = None;
                self.pointer = None;
            }
        }
        if self.paint_format && self.selected.is_some() {
            self.paste_style(cx);
            self.paint_format = false;
            return;
        }
        let origins = self
            .selection()
            .into_iter()
            .filter(|h| h.editable)
            .collect::<Vec<_>>();
        let mut drag = Drag {
            modifiers: e.modifiers,
            item: None,
            points: vec![],
            start: e.position,
            camera: self.camera,
            origins,
            copies: vec![],
            references: self.selected_references(),
            toggle,
            toggle_item: None,
            click_select,
            resize,
            marquee,
            pan,
            zoom: self.hold_zoom,
            dx: 0.,
            dy: 0.,
        };
        super::gestures::sync_drag_copies(&mut drag);
        self.drag = Some(drag);
        if pan {
            self.hovered_layer = None;
        }
        cx.notify();
    }

    fn authored_world_rect(&self, hit: &Hit) -> Rect {
        if hit.element.rect.width <= 0. || hit.element.rect.height <= 0. {
            return hit.rect;
        }
        let Ok(page) = self.session.project().page(hit.page) else {
            return hit.rect;
        };
        let Some(size) = page.size(hit.size) else {
            return hit.rect;
        };
        let mut x = size.x + hit.element.rect.x;
        let mut y = size.y + hit.element.rect.y;
        let mut parent = hit.parent;
        while let Some(parent_id) = parent {
            let Some(ancestor) = self
                .hits
                .iter()
                .find(|h| h.page == hit.page && h.size == hit.size && h.element.id == parent_id)
            else {
                return hit.rect;
            };
            x += ancestor.element.rect.x;
            y += ancestor.element.rect.y;
            parent = ancestor.parent;
        }
        Rect {
            x,
            y,
            width: hit.element.rect.width,
            height: hit.element.rect.height,
        }
    }

    pub(super) fn drag_translation(&self, drag: &Drag) -> ((f64, f64), [Option<f64>; 2]) {
        let mut dx = drag.dx / drag.camera[2];
        let mut dy = drag.dy / drag.camera[2];
        if drag.resize.is_none() && drag.modifiers.shift {
            if dx.abs() >= dy.abs() {
                dy = 0.;
            } else {
                dx = 0.;
            }
        }
        let locked_x = drag.modifiers.shift && dx == 0.;
        let locked_y = drag.modifiers.shift && dy == 0.;
        let grid = &self.session.project().grid_settings;
        let mut guides = [None, None];
        let moving_bounds = || {
            transform::bounds_rects(drag.origins.iter().map(|hit| {
                super::selection_items::rotated_aabb(
                    self.authored_world_rect(hit),
                    hit.element.rotation,
                )
            }))
        };
        if drag.resize.is_none()
            && !drag.modifiers.control
            && !drag.modifiers.platform
            && grid.snap
            && (grid.snap_elements || grid.snap_page || grid.snap_guides)
            && let Some(first) = drag.origins.first()
            && let Some(bounds) = moving_bounds()
        {
            let (x_targets, y_targets) = self.snap_targets(drag, first);
            ((dx, dy), guides) = transform::aligned(
                bounds,
                (dx, dy),
                &x_targets,
                &y_targets,
                6. / drag.camera[2],
                (locked_x, locked_y),
            );
        }
        if drag.resize.is_none()
            && !drag.modifiers.control
            && !drag.modifiers.platform
            && grid.snap
            && grid.snap_grid
            && let Some(first) = drag.origins.first()
            && let Some(bounds) = moving_bounds()
        {
            let (gx, gy, ox, oy) = self.grid_axes(Some(first.size));
            let tolerance = 6. / drag.camera[2].max(0.01);
            if !locked_x
                && guides[0].is_none()
                && let Some(adjust) =
                    soft_snap_span_to_grid(bounds.x + dx, bounds.width, gx, ox, tolerance)
            {
                dx += adjust;
            }
            if !locked_y
                && guides[1].is_none()
                && let Some(adjust) =
                    soft_snap_span_to_grid(bounds.y + dy, bounds.height, gy, oy, tolerance)
            {
                dy += adjust;
            }
        }
        ((dx, dy), guides)
    }

    fn snap_targets(&self, drag: &Drag, first: &Hit) -> (Vec<f64>, Vec<f64>) {
        let grid = &self.session.project().grid_settings;
        let mut x_targets = Vec::new();
        let mut y_targets = Vec::new();
        if grid.snap_elements {
            for hit in &self.hits {
                if hit.painted
                    && hit.page == first.page
                    && hit.size == first.size
                    && !drag.copies.iter().any(|copy| {
                        copy.element.id == hit.element.id
                            || transform::contains(&copy.element, hit.element.id)
                    })
                    && (drag.modifiers.alt
                        || !drag.origins.iter().any(|origin| {
                            origin.element.id == hit.element.id
                                || transform::contains(&origin.element, hit.element.id)
                        }))
                {
                    let rect = super::selection_items::rotated_aabb(
                        self.unrotated_world_rect_for(hit),
                        hit.element.rotation,
                    );
                    x_targets.extend([rect.x, rect.x + rect.width / 2., rect.x + rect.width]);
                    y_targets.extend([rect.y, rect.y + rect.height / 2., rect.y + rect.height]);
                }
            }
        }
        if grid.snap_page
            && let Some(size) = self
                .session
                .project()
                .page(first.page)
                .ok()
                .and_then(|p| p.size(first.size))
        {
            let r = size.rect();
            x_targets.extend([r.x, r.x + r.width / 2., r.x + r.width]);
            y_targets.extend([r.y, r.y + r.height / 2., r.y + r.height]);
        }
        if grid.snap_guides && self.show_guides {
            for guide in self.ruler_guides() {
                if guide.horizontal {
                    y_targets.push(guide.position);
                } else {
                    x_targets.push(guide.position);
                }
            }
        }
        (x_targets, y_targets)
    }

    pub(super) fn drag_resize_rect(
        &self,
        drag: &Drag,
        before: Rect,
        corner: (i8, i8),
        dx: f64,
        dy: f64,
    ) -> (Rect, [Option<f64>; 2]) {
        let keep_ratio = transform::resize_keeps_ratio(
            corner,
            self.aspect_ratio_locked(),
            drag.modifiers.shift,
            drag.origins.len() + drag.references.len() > 1,
            drag.origins.first().is_some_and(|h| h.element.kind == ElementKind::Image),
        );
        let mut after = super::transform::resized(before, corner, (dx, dy), keep_ratio, drag.modifiers.alt);
        let mut guides = [None, None];
        let grid = &self.session.project().grid_settings;
        if !drag.modifiers.control
            && !drag.modifiers.platform
            && grid.snap
            && let Some(first) = drag.origins.first()
        {
            if grid.snap_elements || grid.snap_page || grid.snap_guides {
                let (x_targets, y_targets) = self.snap_targets(drag, first);
                (after, guides) = transform::snapped_resize(
                    after,
                    corner,
                    &x_targets,
                    &y_targets,
                    6. / drag.camera[2],
                );
            }
            if grid.snap_grid {
                let (gx, gy, ox, oy) = self.grid_axes(Some(first.size));
                let tolerance = 6. / drag.camera[2].max(0.01);
                if gx > 0. && corner.0 != 0 && guides[0].is_none() {
                    if corner.0 < 0 {
                        let right = after.x + after.width;
                        if let Some(snapped) = soft_snap_to_grid(after.x, gx, ox, tolerance) {
                            after.x = snapped.min(right - 1.);
                            after.width = (right - after.x).max(1.);
                        }
                    } else if let Some(snapped) =
                        soft_snap_to_grid(after.x + after.width, gx, ox, tolerance)
                    {
                        after.width = (snapped - after.x).max(1.);
                    }
                }
                if gy > 0. && corner.1 != 0 && guides[1].is_none() {
                    if corner.1 < 0 {
                        let bottom = after.y + after.height;
                        if let Some(snapped) = soft_snap_to_grid(after.y, gy, oy, tolerance) {
                            after.y = snapped.min(bottom - 1.);
                            after.height = (bottom - after.y).max(1.);
                        }
                    } else if let Some(snapped) =
                        soft_snap_to_grid(after.y + after.height, gy, oy, tolerance)
                    {
                        after.height = (snapped - after.y).max(1.);
                    }
                }
            }
        }
        // Snapping a dragged edge must not desynchronise the coupled axis.
        if keep_ratio && (corner.0 == 0 || corner.1 == 0) && before.width > 0. && before.height > 0. {
            if corner.0 != 0 {
                after.height = after.width * before.height / before.width;
                if drag.modifiers.alt {
                    after.y = before.y + (before.height - after.height) / 2.;
                }
            } else {
                after.width = after.height * before.width / before.height;
                if drag.modifiers.alt {
                    after.x = before.x + (before.width - after.width) / 2.;
                }
            }
        }
        (after, guides)
    }

    pub(super) fn drag_guides(&self, drag: &Drag) -> [Option<f64>; 2] {
        let ((dx, dy), guides) = self.drag_translation(drag);
        if let Some(corner) = drag.resize {
            let before = transform::bounds_rects(
                drag.origins
                    .iter()
                    .map(|h| h.rect)
                    .chain(drag.references.iter().map(|r| r.rect)),
            );
            if let Some(before) = before {
                return self.drag_resize_rect(drag, before, corner, dx, dy).1;
            }
        }
        guides
    }

    pub(super) fn boundary_for_rect(&self, rect: Rect) -> Option<(Uuid, desegnos_core::PageSize)> {
        let mut best: Option<(f64, Uuid, desegnos_core::PageSize)> = None;
        for page in &self.canvas_project().pages {
            for size in &page.sizes {
                let area = overlap_area(rect, size.rect());
                if area > 0. && best.as_ref().is_none_or(|(best_area, ..)| area > *best_area) {
                    best = Some((area, page.id, super::boundary_layout::geometry(size)));
                }
            }
        }
        best.map(|(_, page, size)| (page, size))
    }

    fn dragged_target_boundary(
        &self,
        drag: &Drag,
        dx: f64,
        dy: f64,
    ) -> Option<(Uuid, desegnos_core::PageSize)> {
        if let Some(bounds) = transform::bounds(&drag.origins) {
            let moved = Rect {
                x: bounds.x + dx,
                y: bounds.y + dy,
                width: bounds.width,
                height: bounds.height,
            };
            return self.boundary_for_rect(moved);
        }
        let [offset_x, offset_y, zoom] = drag.camera;
        let point = (
            (f64::from(drag.start.x) - offset_x + drag.dx) / zoom,
            (f64::from(drag.start.y) - offset_y + drag.dy) / zoom,
        );
        self.boundary_at(point.0, point.1)
    }

    pub(super) fn drag_target(&self, drag: &Drag) -> Option<(Uuid, desegnos_core::PageSize)> {
        let ((dx, dy), _) = self.drag_translation(drag);
        self.dragged_target_boundary(drag, dx, dy)
    }

    fn dragged_moves(&self, drag: &Drag) -> Vec<desegnos_core::ElementMove> {
        let ((dx, dy), _) = self.drag_translation(drag);
        let target = self.dragged_target_boundary(drag, dx, dy);
        let mut moves = Vec::with_capacity(drag.origins.len());
        for hit in &drag.origins {
            if target.is_none() && hit.parent.is_none() {
                continue;
            }
            let (page_id, size_id) = target
                .as_ref()
                .map_or((hit.page, hit.size), |(page, size)| (*page, size.id));
            let layout_changed = (page_id, size_id) != (hit.page, hit.size);
            let Some(boundary) = self.session.project().page(page_id).ok().and_then(|page| page.size(size_id))
            else {
                continue;
            };
            let rect = if layout_changed {
                Rect {
                    x: hit.rect.x + dx - boundary.x,
                    y: hit.rect.y + dy - boundary.y,
                    width: hit.element.rect.width,
                    height: hit.element.rect.height,
                }
            } else {
                let from = self
                    .session
                    .project()
                    .page(hit.page)
                    .ok()
                    .and_then(|page| page.size(hit.size))
                    .map_or((0., 0.), |size| (size.x, size.y));
                Rect {
                    x: hit.element.rect.x + dx + from.0 - boundary.x,
                    y: hit.element.rect.y + dy + from.1 - boundary.y,
                    width: hit.element.rect.width,
                    height: hit.element.rect.height,
                }
            };
            moves.push(desegnos_core::ElementMove {
                id: hit.element.id,
                to_page_id: page_id,
                to_parent_id: if layout_changed { None } else { hit.parent },
                index: if layout_changed { boundary.elements.len() } else { hit.index },
                rect,
                size_id: Some(size_id),
            });
        }
        moves
    }

    fn reference_drops(&self, drag: &Drag) -> Vec<Command> {
        if drag.resize.is_some() {
            return vec![];
        }
        let ((dx, dy), _) = self.drag_translation(drag);
        if self.dragged_target_boundary(drag, dx, dy).is_some() {
            return vec![];
        }
        drag.origins
            .iter()
            .filter(|hit| hit.parent.is_none())
            .map(|hit| Command::ElementToReference {
                page_id: hit.page,
                element_id: hit.element.id,
                rect: Rect {
                    x: hit.rect.x + dx,
                    y: hit.rect.y + dy,
                    ..hit.rect
                },
                size_id: Some(hit.size),
            })
            .collect()
    }

    pub(super) fn gesture_commands(&self, drag: &Drag, commit: bool) -> Vec<Command> {
        if let Some(item) = &drag.item
            && !matches!(item, DragItem::Reference(_))
        {
            return self.item_gesture(item, drag);
        }
        let ((dx, dy), _) = self.drag_translation(drag);
        if drag.modifiers.alt && drag.resize.is_none() && !drag.origins.is_empty() {
            let mut groups: BTreeMap<(Uuid, Option<Uuid>, Uuid), CopyInsertion> = BTreeMap::new();
            for hit in &drag.copies {
                let mut element = hit.element.clone();
                element.rect.x += dx;
                element.rect.y += dy;
                let insertion = groups.entry((hit.page, hit.parent, hit.size)).or_default();
                insertion.index = insertion.index.max(hit.index + 1);
                insertion.elements.push(element);
            }
            let insertions = groups
                .into_iter()
                .map(
                    |((page_id, parent_id, size_id), insertion)| desegnos_core::CanvasInsertion {
                        page_id,
                        parent_id,
                        index: insertion.index,
                        elements: insertion.elements,
                        size_id: Some(size_id),
                    },
                )
                .collect();
            return vec![Command::PasteCanvas {
                insertions,
                reference: vec![],
                requests: vec![],
                pictures: BTreeMap::new(),
            }];
        }
        if drag.resize.is_none() && commit {
            let moves = self.dragged_moves(drag);
            let reference = drag
                .references
                .iter()
                .map(|reference| {
                    (
                        reference.id,
                        Rect {
                            x: reference.rect.x + dx,
                            y: reference.rect.y + dy,
                            ..reference.rect
                        },
                    )
                })
                .collect::<Vec<_>>();
            let mut commands = self.reference_drops(drag);
            if !moves.is_empty() {
                commands.push(Command::MoveElements { moves });
            }
            if !reference.is_empty() {
                commands.push(Command::TransformCanvas {
                    elements: vec![],
                    reference,
                });
            }
            return commands;
        }
        let mut pages: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
        let before = transform::bounds_rects(
            drag.origins
                .iter()
                .map(|h| h.rect)
                .chain(drag.references.iter().map(|r| r.rect)),
        );
        let after = before
            .zip(drag.resize)
            .map(|(before, corner)| self.drag_resize_rect(drag, before, corner, dx, dy).0);
        for hit in &drag.origins {
            if hit.element.locked
                || drag.origins.iter().any(|other| {
                    other.page == hit.page
                        && other.size == hit.size
                        && transform::contains(&other.element, hit.element.id)
                })
            {
                continue;
            }
            let patches = pages.entry(hit.page).or_default();
            let mut rect = hit.element.rect;
            if let (Some(before), Some(after)) = (before, after) {
                let sx = after.width / before.width.max(1.);
                let sy = after.height / before.height.max(1.);
                rect.x = after.x + (hit.rect.x - before.x) * sx - hit.rect.x + hit.element.rect.x;
                rect.y = after.y + (hit.rect.y - before.y) * sy - hit.rect.y + hit.element.rect.y;
                rect.width = hit.element.rect.width * sx;
                rect.height = hit.element.rect.height * sy;
                if hit.element.kind == ElementKind::Group {
                    scale_children(
                        &hit.element.children,
                        sx,
                        sy,
                        hit.size,
                        patches,
                    );
                }
            } else {
                rect.x += dx;
                rect.y += dy;
            }
            let patch = super::transform::resized_layer(hit, rect);
            patches.push(patch);
        }
        let mut reference_transforms = vec![];
        for reference in &drag.references {
            let rect = if let (Some(before), Some(after)) = (before, after) {
                let (sx, sy) = (
                    after.width / before.width.max(1.),
                    after.height / before.height.max(1.),
                );
                Rect {
                    x: after.x + (reference.rect.x - before.x) * sx,
                    y: after.y + (reference.rect.y - before.y) * sy,
                    width: reference.rect.width * sx,
                    height: reference.rect.height * sy,
                }
            } else {
                Rect {
                    x: reference.rect.x + dx,
                    y: reference.rect.y + dy,
                    ..reference.rect
                }
            };
            reference_transforms.push((reference.id, rect));
        }
        if pages.is_empty() && reference_transforms.is_empty() {
            return vec![];
        }
        vec![Command::TransformCanvas {
            elements: pages.into_iter().collect(),
            reference: reference_transforms,
        }]
    }

    fn resolve_hit_target(
        &self,
        world: (f64, f64),
        browser_hit: Option<Option<(Uuid, Uuid, Uuid)>>,
        browser_hit_passive: bool,
    ) -> Option<(Uuid, Uuid, Uuid)> {
        resolve_canvas_hit_target_with(&self.hits, world, browser_hit, browser_hit_passive, |h| {
            self.cef_canvas.live_rect((h.page, h.size), h.element.id)
        })
    }

    fn track_hover(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (left, top, right, bottom) = self.canvas_bounds.get();
        let (mx, my) = (f64::from(position.x), f64::from(position.y));
        let hovered = if self.play.is_some() || mx < left || mx > right || my < top || my > bottom {
            None
        } else {
            let (wx, wy) = transform::camera_world_xy(self.camera, mx, my);
            self.resolve_hit_target((wx, wy), None, false)
        };
        if hovered != self.hovered_layer {
            self.hovered_layer = hovered;
            cx.notify();
        }
    }

    fn committed_or_pending_guides(&self) -> &[desegnos_core::RulerGuide] {
        self.guide_edit.as_ref().map_or(&self.session.project().ruler_guides, |edit| &edit.guides)
    }

    pub(super) fn ruler_guides(&self) -> impl Iterator<Item = &desegnos_core::RulerGuide> {
        self.committed_or_pending_guides().iter()
            .filter(|guide| !self.guide_drag.iter().flatten().any(|drag| drag.id == guide.id))
            .chain(self.guide_drag.iter().flatten())
    }

    pub(super) fn guides_locked(&self) -> bool {
        guides_locked_in(&self.cache)
    }

    pub(super) fn toggle_guides_locked(&mut self, cx: &mut Context<Self>) {
        let locked = !self.guides_locked();
        if locked {
            self.cache.insert("guides-locked".into(), json!(true));
            self.guide_drag = [None; 2];
        } else {
            self.cache.remove("guides-locked");
        }
        cx.notify();
    }

    pub(super) fn can_grab_canvas_guide(&self, position: Point<Pixels>) -> bool {
        if self.guides_locked()
            || self.tool != "select"
            || self.hold_pan
            || self.hold_zoom
            || self.drag.is_some()
            || self.eyedropper.is_some()
            || self.point_on_handle(position)
        {
            return false;
        }
        let (x, y) = transform::camera_world(self.camera, position);
        // The live browser can put artwork anywhere on the artboard. Don't
        // use model bounds to decide if a guide can take a click there.
        let project = self.canvas_project();
        let pad = 7. / self.camera[2];
        let title = BOUNDARY_LABEL_HEIGHT / self.camera[2];
        !project.pages.iter().flat_map(|page| &page.sizes).any(|size| {
            x >= size.x - pad && x <= size.x + f64::from(size.width) + pad
                && y >= size.y - title - pad && y <= size.y + f64::from(size.height) + pad
        }) && !self.hits.iter().any(|hit| hit.painted && hit.contains_world((x, y)))
            && !project.reference.iter().any(|item| world_contains(item.rect, x, y))
    }

    pub(super) fn canvas_guide_hover_at(&self, position: Point<Pixels>) -> Option<bool> {
        if !self.show_guides || !self.can_grab_canvas_guide(position) {
            return None;
        }
        let (left, top, right, bottom) = self.canvas_bounds.get();
        let ruler_inset = if self.show_rulers { 20. } else { 0. };
        let px = f64::from(position.x);
        let py = f64::from(position.y);
        if px < left + ruler_inset || px > right || py < top + ruler_inset || py > bottom {
            return None;
        }
        let [cam_x, cam_y, zoom] = self.camera;
        let (ox, oy) = self.ruler_origin();
        for guide in self.ruler_guides() {
            let origin = if guide.horizontal { oy } else { ox };
            let pos = snap_guide_position(origin, guide.position, 1.);
            let screen = if guide.horizontal {
                cam_y + pos * zoom
            } else {
                cam_x + pos * zoom
            };
            let coord = if guide.horizontal { py } else { px };
            if (coord - screen).abs() <= 3.5 {
                return Some(guide.horizontal);
            }
        }
        None
    }

    pub(super) fn ruler_guide_targets(&self) -> (Vec<f64>, Vec<f64>) {
        let mut x_targets = Vec::new();
        let mut y_targets = Vec::new();
        if self.session.project().grid_settings.snap_guides && self.show_guides {
            let (ox, oy) = self.ruler_origin();
            for guide in self.ruler_guides() {
                if guide.horizontal {
                    y_targets.push(snap_guide_position(oy, guide.position, 1.));
                } else {
                    x_targets.push(snap_guide_position(ox, guide.position, 1.));
                }
            }
        }
        (x_targets, y_targets)
    }

    fn ruler_origin(&self) -> (f64, f64) {
        self.canvas_project()
            .pages
            .first()
            .map(|p| {
                let s = p.base_size();
                (s.x, s.y)
            })
            .unwrap_or((0., 0.))
    }

    pub(super) fn start_guide(&mut self, position: Point<Pixels>, horizontal: bool) {
        if self.ruler_guides().count() >= desegnos_core::limits::MAX_RULER_GUIDES {
            return;
        }
        let (x, y) = transform::camera_world(self.camera, position);
        let (ox, oy) = self.ruler_origin();
        let (coord, origin) = if horizontal { (y, oy) } else { (x, ox) };
        self.guide_drag[usize::from(horizontal)] = Some(desegnos_core::RulerGuide {
            id: Uuid::new_v4(),
            horizontal,
            position: snap_guide_position(origin, coord, 1.),
        });
    }

    pub(super) fn grab_guide(&mut self, id: Uuid, horizontal: bool, click_count: usize, cx: &mut Context<Self>) {
        if self.guides_locked() {
            return;
        }
        let Some(guide) = self.committed_or_pending_guides().iter().find(|guide| guide.id == id).copied()
        else {
            return;
        };
        if click_count >= 2 {
            self.guide_drag = [None; 2];
            let guides = self.committed_or_pending_guides().iter()
                .copied().filter(|item| item.id != id).collect();
            self.commit_ruler_guides(guides, cx);
        } else {
            self.guide_drag[usize::from(horizontal)] = Some(guide);
        }
    }

    pub(super) fn clear_ruler_guides(&mut self, cx: &mut Context<Self>) {
        self.guide_drag = [None; 2];
        self.commit_ruler_guides(vec![], cx);
        cx.notify();
    }

    pub(super) fn add_ruler_guide(
        &mut self,
        horizontal: bool,
        position: f64,
        cx: &mut Context<Self>,
    ) {
        if !position.is_finite()
            || self.committed_or_pending_guides().len() >= desegnos_core::limits::MAX_RULER_GUIDES
        {
            return;
        }
        let (ox, oy) = self.ruler_origin();
        let origin = if horizontal { oy } else { ox };
        let position = snap_guide_position(origin, position, 1.);
        let mut guides = self.committed_or_pending_guides().to_vec();
        guides.push(desegnos_core::RulerGuide {
            id: Uuid::new_v4(),
            horizontal,
            position,
        });
        self.show_guides = true;
        self.commit_ruler_guides(guides, cx);
        cx.notify();
    }

    pub(super) fn update_ruler_guide(
        &mut self,
        id: Uuid,
        horizontal: bool,
        position: f64,
        cx: &mut Context<Self>,
    ) {
        if !position.is_finite() {
            return;
        }
        let (ox, oy) = self.ruler_origin();
        let origin = if horizontal { oy } else { ox };
        let position = snap_guide_position(origin, position, 1.);
        let mut guides = self.committed_or_pending_guides().to_vec();
        let Some(guide) = guides.iter_mut().find(|g| g.id == id) else {
            return;
        };
        guide.horizontal = horizontal;
        guide.position = position;
        self.commit_ruler_guides(guides, cx);
        cx.notify();
    }

    pub(super) fn remove_ruler_guide(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let guides: Vec<_> = self
            .committed_or_pending_guides()
            .iter()
            .copied()
            .filter(|g| g.id != id)
            .collect();
        self.commit_ruler_guides(guides, cx);
        cx.notify();
    }

    fn commit_ruler_guides(&mut self, mut guides: Vec<desegnos_core::RulerGuide>, cx: &mut Context<Self>) {
        let (ox, oy) = self.ruler_origin();
        for guide in &mut guides {
            let origin = if guide.horizontal { oy } else { ox };
            guide.position = snap_guide_position(origin, guide.position, 1.);
        }
        if self.committed_or_pending_guides() == guides {
            return;
        }
        let token = Uuid::new_v4();
        let args = json!({
            "command": Command::SetRulerGuides { guides: guides.clone() },
            "_guideEdit": token,
            "_guideOwner": self.workspace["requestOwner"],
        });
        self.guide_edit = Some(GuideEdit { token, guides });
        self.invoke("edit_project", args, cx);
        cx.notify();
    }

    fn move_guides(&mut self, position: Point<Pixels>, snap: bool) {
        let (x, y) = transform::camera_world(self.camera, position);
        let (ox, oy) = self.ruler_origin();
        let step = if snap { 10. } else { 1. };
        for guide in self.guide_drag.iter_mut().flatten() {
            let (coordinate, origin) = if guide.horizontal { (y, oy) } else { (x, ox) };
            guide.position = snap_guide_position(origin, coordinate, step);
        }
    }

    fn finish_guides(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        self.move_guides(e.position, e.modifiers.shift);
        let drafts = std::mem::take(&mut self.guide_drag);
        let mut guides = self.committed_or_pending_guides().to_vec();
        let ruler = f64::from(view::RULER);
        for draft in drafts.into_iter().flatten() {
            let index = guides.iter().position(|guide| guide.id == draft.id);
            let inside_canvas = if draft.horizontal {
                f64::from(e.position.y) >= TOP + ruler
            } else {
                f64::from(e.position.x) >= LEFT + ruler
            };
            match (index, inside_canvas) {
                (Some(index), true) => guides[index] = draft,
                (Some(index), false) => { guides.remove(index); }
                (None, true) => guides.push(draft),
                (None, false) => {}
            }
        }
        self.commit_ruler_guides(guides, cx);
        cx.notify();
    }

    pub(super) fn movement(
        &mut self,
        e: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.vector_edit.is_some() && !self.drag.as_ref().is_some_and(|d| d.pan) {
            self.vector_edit_mouse_move(e, cx);
            return;
        }
        if !self.cef_mouse_move(e, window, cx) {
            self.canvas_movement(e, window, cx);
        }
    }

    pub(super) fn canvas_movement(
        &mut self,
        e: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.artwork_drag.is_some() {
            if !e.dragging() {
                self.artwork_drag = None;
                self.artwork_hover = None;
                cx.notify();
                return;
            }
            if self.move_artwork_drag(e.position, e.modifiers.shift, cx) {
                return;
            }
        }
        if self.move_select_rotate_drag(e, cx)
            || self.move_corner_radius_drag(e, cx)
            || self.move_image_crop_drag(e, cx)
        {
            return;
        }
        if !cx.has_active_drag() && self.cache.remove("file-drop-target").is_some() {
            cx.notify();
        }
        if !self.hold_pan && !self.hold_zoom && self.drag.is_none() {
            if self.pointer_over_floating_toolbar(e.position) {
                self.clear_canvas_hover_over_toolbar(cx);
            } else {
                self.update_artwork_hover(e.position, cx);
                self.update_select_rotate_hover(e.position, cx);
                self.update_canvas_hover_chrome(e.position, e.modifiers.alt, cx);
                let next_guide_hover = self.canvas_guide_hover_at(e.position);
                if self.guide_hover != next_guide_hover {
                    self.guide_hover = next_guide_hover;
                    cx.notify();
                }
                if self.cursor_tool_icon().is_some() {
                    cx.notify();
                }
            }
        }
        if self.guide_drag.iter().any(Option::is_some) {
            if !e.dragging() {
                self.guide_drag = [None; 2];
                cx.notify();
                return;
            }
            self.move_guides(e.position, e.modifiers.shift);
            cx.notify();
            return;
        }
        if let Some(dropper) = &mut self.eyedropper {
            let (left, top, right, bottom) = self.canvas_bounds.get();
            let cursor = ((left..right).contains(&f64::from(e.position.x))
                && (top..bottom).contains(&f64::from(e.position.y)))
                .then_some(e.position);
            if dropper.cursor != cursor {
                dropper.cursor = cursor;
                cx.notify();
            }
            return;
        }
        if let Some(drag) = self.cache.get("request-card-drag").cloned()
            && let (
                Some(key),
                Some(sx),
                Some(sy),
                Some(ox),
                Some(oy),
                Some(min_x),
                Some(max_x),
                Some(min_y),
                Some(max_y),
            ) = (
                drag["key"].as_str(),
                drag["startX"].as_f64(),
                drag["startY"].as_f64(),
                drag["origX"].as_f64(),
                drag["origY"].as_f64(),
                drag["minX"].as_f64(),
                drag["maxX"].as_f64(),
                drag["minY"].as_f64(),
                drag["maxY"].as_f64(),
            )
        {
            if !e.dragging() {
                if let Some(drag) = self.cache.remove("request-card-drag") {
                    self.finish_request_draft_drag(&drag, cx);
                }
                cx.notify();
                return;
            }
            let nx = (ox + f64::from(e.position.x) - sx).clamp(min_x, max_x.max(min_x));
            let ny = (oy + f64::from(e.position.y) - sy).clamp(min_y, max_y.max(min_y));
            self.cache.insert(key.to_owned(), json!([nx, ny]));
            cx.notify();
            return;
        }
        if !self.drag.as_ref().is_some_and(|drag| drag.pan) {
            self.track_hover(e.position, cx);
        }
        if self.scrub_move(e, window, cx) {
            return;
        }
        if self.resize_dock(e, window, cx) {
            return;
        }
        if self.reference_resize.is_some() {
            if !e.dragging() {
                self.reference_resize = None;
                self.reference_preview_position = None;
                if self.display_project.is_some() {
                    self.refresh();
                }
                cx.notify();
                return;
            }
            self.reference_preview_position = Some(e.position);
            self.queue_drag_preview(window, cx);
            return;
        }
        if self.tool == "request" && !self.polygon_points.is_empty() {
            self.request_cursor = Some(transform::request_point(self.camera, e.position));
            cx.notify();
        }
        if let Some(is_pan) = self.drag.as_ref().map(|drag| drag.pan)
            && !drag_button_held(e.pressed_button, is_pan)
        {
            self.drag = None;
            self.clear_drag_sprite(Some(window));
            self.drag_dirty_rect = None;
            if !is_pan && self.display_project.is_some() {
                self.refresh();
            }
            cx.notify();
            return;
        }
        let Some(drag) = &mut self.drag else { return };
        drag.modifiers = e.modifiers;
        super::gestures::sync_drag_copies(drag);
        drag.dx = f64::from(e.position.x - drag.start.x);
        drag.dy = f64::from(e.position.y - drag.start.y);
        if matches!(drag.item, Some(DragItem::Draw("request")))
            && self.request_shape == "freehand"
            && drag.points.len() < desegnos_core::limits::MAX_REQUEST_SHAPE_POINTS
        {
            let point = transform::request_point(drag.camera, e.position);
            if drag
                .points
                .last()
                .is_none_or(|p| (p.x - point.x).hypot(p.y - point.y) > 2. / drag.camera[2])
            {
                drag.points.push(point);
            }
        }
        if drag.zoom {
        } else if drag.pan {
            let x = drag.camera[0] + drag.dx;
            let y = drag.camera[1] + drag.dy;
            self.pan_canvas(x, y);
        } else if !drag.marquee
            && !matches!(drag.item, Some(DragItem::Draw(_)))
            && drag.dx.abs() + drag.dy.abs() > 2.
        {
            let drag = self.drag.as_ref().unwrap();
            let live_preview = self.cef_canvas.can_preview(drag);
            if live_preview {
                if self.drag_sprite.is_some() {
                    self.clear_drag_sprite(Some(window));
                }
                if self.display_project.is_none() {
                    cx.notify();
                    return;
                }
            }
            if self.can_use_drag_sprite() {
                let alt = self.drag.as_ref().is_some_and(|d| d.modifiers.alt);
                if self.drag_sprite.as_ref().is_none_or(|s| s.alt != alt) {
                    self.start_drag_sprite(window, cx);
                }
            } else {
                self.queue_drag_preview(window, cx);
            }
            cx.notify();
            return;
        }
        cx.notify();
    }

    fn can_use_drag_sprite(&self) -> bool {
        let Some(drag) = &self.drag else {
            return false;
        };
        if drag.pan
            || drag.zoom
            || drag.marquee
            || drag.item.is_some()
            || !drag.references.is_empty()
            || drag.origins.is_empty()
        {
            return false;
        }
        let first = &drag.origins[0];
        let artboard = (first.page, first.size);
        // Never composite an SVG fallback drag sprite on top of a CEF-rendered web layout;
        // authored CSS/hover/fonts are painted live by CEF and an SVG sprite would double-draw text.
        if self.active_cef_web_artwork(self.canvas_project()) == Some(artboard)
            || self.cef_canvas.can_preview(drag)
        {
            return false;
        }
        drag.origins.iter().all(|o| {
            o.parent.is_none() && o.page == first.page && o.size == first.size
        })
    }

    pub(super) fn clear_drag_sprite(&mut self, window: Option<&mut Window>) {
        self.drag_sprite_epoch = self.drag_sprite_epoch.wrapping_add(1);
        if let Some(sprite) = self.drag_sprite.take()
            && let (Some(img), Some(window)) = (sprite.image, window)
        {
            let _ = window.drop_image(img);
        }
    }

    fn start_drag_sprite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_drag_sprite(Some(window));
        let Some(drag) = self.drag.as_ref() else {
            return;
        };
        let Some(first) = drag.origins.first() else {
            return;
        };
        let (page_id, size_id, alt) = (first.page, first.size, drag.modifiers.alt);
        let Some(origin_bounds) = transform::bounds(&drag.origins) else {
            return;
        };
        let selected_ids: BTreeSet<Uuid> = drag.origins.iter().map(|o| o.element.id).collect();
        let project = self.session.project();
        let Ok(page) = project.page(page_id) else {
            return;
        };
        let Some(size) = page.size(size_id) else {
            return;
        };
        const SPRITE_PAD: f64 = 32.0;
        let padded_bounds = Rect {
            x: origin_bounds.x - SPRITE_PAD,
            y: origin_bounds.y - SPRITE_PAD,
            width: origin_bounds.width + SPRITE_PAD * 2.0,
            height: origin_bounds.height + SPRITE_PAD * 2.0,
        };
        let local_region = Rect {
            x: (padded_bounds.x - size.x).max(0.),
            y: (padded_bounds.y - size.y).max(0.),
            width: ((padded_bounds.x + padded_bounds.width - size.x).min(size.width as f64)
                - (padded_bounds.x - size.x).max(0.))
                .max(1.),
            height: ((padded_bounds.y + padded_bounds.height - size.y).min(size.height as f64)
                - (padded_bounds.y - size.y).max(0.))
                .max(1.),
        };
        let world_padded = Rect {
            x: size.x + local_region.x,
            y: size.y + local_region.y,
            width: local_region.width,
            height: local_region.height,
        };
        let resolved = desegnos_core::resolve_layout_elements(project, page, size_id);
        let sprite_elements: Vec<Element> = resolved
            .into_iter()
            .filter(|e| selected_ids.contains(&e.id))
            .collect();
        let mut sprite_project = project.clone();
        if let Some(p) = sprite_project.pages.iter_mut().find(|p| p.id == page_id) {
            p.background = "transparent".into();
        }
        let Ok(snapshot) = desegnos_core::canvas_snapshot_for_elements_borrowed(
            &sprite_project,
            page_id,
            size_id,
            &sprite_elements,
        ) else {
            return;
        };
        if !alt {
            let mut backdrop = project.clone();
            if let Some(layout) = backdrop.pages.iter_mut().find(|p| p.id == page_id)
                .and_then(|p| p.size_mut(size_id))
            {
                for elem in &mut layout.elements {
                    if selected_ids.contains(&elem.id) {
                        elem.visible = false;
                    }
                }
            }
            self.drag_dirty_rect = Some((page_id, world_padded));
            self.show_preview(backdrop, Some(page_id));
        }
        let epoch = self.drag_sprite_epoch;
        self.drag_sprite = Some(canvas_tiles::DragSprite {
            artboard: (page_id, size_id),
            origin_bounds,
            padded_bounds: world_padded,
            image: None,
            alt,
            settled_rect: None,
        });
        let svg = snapshot.svg;
        let sprite_scale = (self.camera[2] * f64::from(window.scale_factor())).clamp(1.0, 4.0);
        cx.spawn_in(window, async move |app, cx| {
            let image = cx
                .background_executor()
                .spawn(async move { canvas_tiles::raster_svg_region(&svg, local_region, sprite_scale) })
                .await;
            let _ = app.update_in(cx, |s, window, cx| {
                if s.drag_sprite_epoch != epoch {
                    if let Some(img) = image {
                        let _ = window.drop_image(img);
                    }
                    return;
                }
                if let Some(sprite) = s.drag_sprite.as_mut() {
                    sprite.image = image;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn queue_drag_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag_preview_queued {
            return;
        }
        self.drag_preview_queued = true;
        cx.on_next_frame(window, |s, _, cx| {
            s.drag_preview_queued = false;
            if let Some(position) = s.reference_preview_position.take() {
                s.move_reference_resize(position, cx);
            } else if let Some(drag) = s.drag.as_ref()
                && !drag.pan
                && !drag.zoom
                && !drag.marquee
                && !matches!(drag.item, Some(DragItem::Draw(_)))
                && drag.dx.abs() + drag.dy.abs() > 2.
            {
                let commands = s.gesture_commands(drag, false);
                let page = geometry_command_page(&commands);
                let Some(preview) = Self::preview_project(s.session.project(), commands) else {
                    s.refresh();
                    cx.notify();
                    return;
                };
                let page = page.filter(|page| {
                    page_local_preview(
                        s.session.project(),
                        &preview,
                        *page,
                        s.play.is_some() || s.width_preview.is_some(),
                    )
                });
                if let Some(page_id) = page
                    && let Some(origin_bounds) = transform::bounds(&drag.origins)
                {
                    let ((dx, dy), _) = s.drag_translation(drag);
                    let current_bounds = if let Some(corner) = drag.resize {
                        s.drag_resize_rect(drag, origin_bounds, corner, dx, dy).0
                    } else {
                        Rect {
                            x: origin_bounds.x + dx,
                            y: origin_bounds.y + dy,
                            width: origin_bounds.width,
                            height: origin_bounds.height,
                        }
                    };
                    let mut dirty = transform::bounds_rects([origin_bounds, current_bounds]).unwrap_or(origin_bounds);
                    const PAD: f64 = 48.0;
                    dirty = Rect {
                        x: dirty.x - PAD,
                        y: dirty.y - PAD,
                        width: dirty.width + PAD * 2.0,
                        height: dirty.height + PAD * 2.0,
                    };
                    if let Some((prev_page, prev_rect)) = s.drag_dirty_rect
                        && prev_page == page_id
                    {
                        dirty = transform::bounds_rects([prev_rect, dirty]).unwrap_or(dirty);
                    }
                    s.drag_dirty_rect = Some((page_id, dirty));
                } else {
                    s.drag_dirty_rect = None;
                }
                s.show_preview(preview, page);
                cx.notify();
            }
        });
        cx.notify();
    }

    pub(super) fn up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.vector_edit.is_some()
            && e.button == MouseButton::Left
            && !self.drag.as_ref().is_some_and(|d| d.pan)
        {
            self.vector_edit_mouse_up(e, cx);
            return;
        }
        if self.floating.dragging() || self.cef_mouse_up(e, window, cx) {
            return;
        }
        self.finish_canvas_mouse_up(e, window, cx);
    }

    pub(super) fn finish_canvas_mouse_up(
        &mut self,
        e: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if e.button == MouseButton::Left && self.finish_artwork_drag(e.position, e.modifiers.shift, window, cx) {
            return;
        }
        if e.button == MouseButton::Left
            && (self.finish_select_rotate_drag(e, window, cx)
                || self.finish_corner_radius_drag(e, window, cx)
                || self.finish_image_crop_drag(e, cx))
        {
            return;
        }
        if e.button == MouseButton::Left && self.guide_drag.iter().any(Option::is_some) {
            self.finish_guides(e, cx);
            return;
        }
        if let Some(drag) = self.cache.remove("request-card-drag") {
            self.finish_request_draft_drag(&drag, cx);
            cx.notify();
            return;
        }
        if self.reference_resize.is_some() {
            self.finish_reference_resize(e.position, window, cx);
            return;
        }
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        drag.dx = f64::from(e.position.x - drag.start.x);
        drag.dy = f64::from(e.position.y - drag.start.y);
        drag.modifiers = e.modifiers;
        super::gestures::sync_drag_copies(&mut drag);
        if let Some(sprite) = self.drag_sprite.as_ref() {
            if sprite.image.is_some() && drag.dx.abs() + drag.dy.abs() > 2. {
                let ((dx, dy), _) = self.drag_translation(&drag);
                let final_rect = if let Some(corner) = drag.resize {
                    let (after, _) =
                        self.drag_resize_rect(&drag, sprite.origin_bounds, corner, dx, dy);
                    let sx = after.width / sprite.origin_bounds.width.max(1.);
                    let sy = after.height / sprite.origin_bounds.height.max(1.);
                    Rect {
                        x: after.x + (sprite.padded_bounds.x - sprite.origin_bounds.x) * sx,
                        y: after.y + (sprite.padded_bounds.y - sprite.origin_bounds.y) * sy,
                        width: (sprite.padded_bounds.width * sx).max(1.),
                        height: (sprite.padded_bounds.height * sy).max(1.),
                    }
                } else {
                    Rect {
                        x: sprite.padded_bounds.x + dx,
                        y: sprite.padded_bounds.y + dy,
                        ..sprite.padded_bounds
                    }
                };
                if let Some(sprite) = self.drag_sprite.as_mut() {
                    sprite.settled_rect = Some(final_rect);
                }
            } else {
                self.clear_drag_sprite(Some(window));
            }
        }
        self.drag_dirty_rect = None;
        if drag.zoom {
            self.finish_zoom(&drag, window);
            self.track_hover(e.position, cx);
            cx.notify();
            return;
        }
        if let Some(DragItem::Draw(tool)) = drag.item {
            self.finish_draw(tool, &drag, window, cx);
            cx.notify();
            return;
        }
        if let Some(DragItem::Reference(item)) = &drag.item
            && drag.origins.is_empty()
            && drag.references.len() == 1
            && drag.dx.abs() + drag.dy.abs() > 2.
        {
            let x = item.rect.x + drag.dx / drag.camera[2];
            let y = item.rect.y + drag.dy / drag.camera[2];
            if let Some((page, size)) = self.boundary_for_rect(Rect {
                x,
                y,
                width: item.rect.width,
                height: item.rect.height,
            }) {
                self.execute(
                    Command::ReferenceToElement {
                        item_id: item.id,
                        page_id: page,
                        rect: Rect {
                            x: x - size.x,
                            y: y - size.y,
                            ..item.rect
                        },
                        size_id: Some(size.id),
                    },
                    cx,
                );
                self.reference = None;
                cx.notify();
                return;
            }
        }
        if drag.marquee {
            for key in marquee_hit_keys(&self.hits, &drag, self.camera) {
                self.additional.insert(key);
            }
            if self.selected.is_none() {
                self.selected = self.additional.pop_first();
            }
        } else if !drag.pan && drag.dx.abs() + drag.dy.abs() > 2. {
            if matches!(drag.item, None | Some(DragItem::Reference(_)))
                && drag.modifiers.alt
                && drag.resize.is_none()
                && !drag.origins.is_empty()
            {
                let mut selection = drag
                    .copies
                    .iter()
                    .map(|h| (h.page, h.element.id, h.size))
                    .collect::<BTreeSet<_>>();
                self.selected = selection.pop_first();
                self.additional = selection;
                self.selected_items.clear();
                self.reference = None;
            }
            let dropped = drag.resize.is_none() && !drag.modifiers.alt;
            let moved = if dropped {
                self.dragged_moves(&drag)
            } else {
                vec![]
            };
            let converted = dropped && !self.reference_drops(&drag).is_empty();
            let commands = self.gesture_commands(&drag, true);
            let mut destinations = BTreeMap::new();
            for movement in &moved {
                let size = movement.size_id.or_else(|| {
                    self.session
                        .project()
                        .page(movement.to_page_id)
                        .ok()
                        .and_then(|page| page.sizes.first())
                        .map(|size| size.id)
                });
                if let Some(size) = size {
                    destinations.insert(movement.id, (movement.to_page_id, size));
                }
            }
            if converted {
                self.selected = None;
                self.additional.clear();
                self.selected_items.clear();
                self.reference = None;
                self.pointer = None;
            }
            if let Some((_, element, _)) = self.selected
                && let Some(&(page, size)) = destinations.get(&element)
            {
                self.selected = Some((page, element, size));
            }
            self.additional = self
                .additional
                .iter()
                .map(|&(page, element, size)| {
                    destinations
                        .get(&element)
                        .map_or((page, element, size), |&(page, size)| (page, element, size))
                })
                .collect();
            let boundary = drag.resize.is_some() || commands.len() > 1;
            self.commit_canvas_gesture(commands, boundary, window, cx);
        } else if let Some(item) = drag.toggle_item {
            self.select_item(item, true);
        } else if let Some(target) = drag.toggle {
            if self.selected == Some(target) {
                self.selected = self.additional.pop_first();
            } else {
                self.additional.remove(&target);
            }
        } else if let Some(target) = drag.click_select {
            self.replace_selected(Some(target));
            self.boundary = Some((target.0, target.2));
            self.reference = None;
            self.pointer = None;
        }
        if self.display_project.is_some() && self.released_geometry_preview.is_none() {
            self.refresh();
        }
        if drag.pan {
            self.track_hover(e.position, cx);
        }
        cx.notify();
    }

    pub(super) fn commit_canvas_gesture(
        &mut self,
        commands: Vec<Command>,
        history_boundary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let [first, rest @ ..] = commands.as_slice() else {
            return;
        };
        let from = self.session.project();
        let preview = from.apply(from.revision, first.clone()).and_then(|preview| {
            rest.iter().try_fold(preview, |project, command| {
                project.apply(project.revision, command.clone())
            })
        });
        let preview = match preview {
            Ok(preview) => preview,
            Err(error) => {
                self.error = Some(error.to_string());
                self.clear_drag_sprite(Some(window));
                cx.notify();
                return;
            }
        };
        let preview_page = if let [command] = commands.as_slice()
            && !self.native_busy
            && self.native_queue.is_empty()
            && let Some(page) = command.geometry_page()
            && (self.display_project.is_none() || self.drag_preview_page == Some(page))
            && page_local_preview(
                self.session.project(),
                &preview,
                page,
                self.play.is_some() || self.width_preview.is_some(),
            )
        {
            Some(page)
        } else {
            None
        };
        self.cef_canvas.project_live_rects(self.session.project(), &preview);
        // The fast tile path already rebuilt the hits. For nested or broader
        // edits, hold just the projected selection without rebuilding tiles.
        let released = if let Some(page) = preview_page {
            self.show_preview(preview, Some(page));
            self.released_geometry_preview = Some(page);
            ReleasedSelection::capture(self, self.canvas_project(), true)
        } else {
            ReleasedSelection::capture(self, &preview, false)
        };
        let token = released.token;
        self.released_selection = Some(released);
        self.execute_validated_edits(commands, history_boundary, Some(token), cx);
    }
}

const LAYER_CORNERS: [(i8, i8); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
];
const LAYER_NAMES: [&str; 8] = ["nw", "n", "ne", "e", "se", "s", "sw", "w"];
const HANDLE_CORNERS: [(i8, i8); 4] = [(-1, -1), (1, -1), (-1, 1), (1, 1)];
const CORNER_NAMES: [&str; 4] = ["nw", "ne", "sw", "se"];

fn handle_point(rect: Rect, corner: (i8, i8)) -> (f64, f64) {
    let (hx, hy) = corner;
    (
        rect.x
            + if hx < 0 {
                0.
            } else if hx > 0 {
                rect.width
            } else {
                rect.width / 2.
            },
        rect.y
            + if hy < 0 {
                0.
            } else if hy > 0 {
                rect.height
            } else {
                rect.height / 2.
            },
    )
}

fn layer_handle_shown(corner: (i8, i8), elements: bool) -> bool {
    elements || (corner.0 != 0 && corner.1 != 0)
}

fn layer_handle_at(rect: Rect, point: (f64, f64), tolerance: f64, elements: bool) -> Option<(i8, i8)> {
    // When a small layer's handles overlap its center at low zoom, clicking
    // near the center should drag the layer instead of grabbing a resize handle.
    if rect.width > 0. && rect.height > 0. {
        let cx = rect.x + rect.width / 2.;
        let cy = rect.y + rect.height / 2.;
        if (point.0 - cx).abs() < rect.width * 0.25 && (point.1 - cy).abs() < rect.height * 0.25 {
            return None;
        }
    }
    // A short/wide layer at Fit zoom can have overlapping edge and corner
    // targets. Use the closest visible handle, not the first one drawn.
    LAYER_CORNERS
        .into_iter()
        .filter(|&corner| layer_handle_shown(corner, elements))
        .filter_map(|corner| {
            let (x, y) = handle_point(rect, corner);
            let (dx, dy) = ((point.0 - x).abs(), (point.1 - y).abs());
            (dx < tolerance && dy < tolerance).then_some((corner, dx * dx + dy * dy))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(corner, _)| corner)
}

#[cfg(test)]
mod handle_tests {
    use super::{Rect, layer_handle_at};

    #[test]
    fn short_layer_side_midpoint_wins_over_the_overlapping_corners() {
        let rect = Rect {
            x: 0.,
            y: 0.,
            width: 120.,
            height: 8.,
        };
        assert_eq!(layer_handle_at(rect, (120., 4.), 7., true), Some((1, 0)));
        assert_eq!(layer_handle_at(rect, (120., 0.), 7., true), Some((1, -1)));
        assert_eq!(layer_handle_at(rect, (120., 8.), 7., true), Some((1, 1)));
    }

    #[test]
    fn select_rotate_zone_only_triggers_just_outside_corners() {
        use super::select_rotate_corner_at;

        let rect = Rect {
            x: 100.,
            y: 100.,
            width: 100.,
            height: 80.,
        };
        // Inside the box or on the resize handle must not trigger rotation.
        assert_eq!(select_rotate_corner_at(rect, (150., 140.), 1.), None);
        assert_eq!(select_rotate_corner_at(rect, (100., 100.), 1.), None);
        assert_eq!(select_rotate_corner_at(rect, (96., 96.), 1.), None);
        // Just outside the top-left and bottom-right corners triggers rotation.
        assert_eq!(select_rotate_corner_at(rect, (88., 88.), 1.), Some((-1, -1)));
        assert_eq!(select_rotate_corner_at(rect, (212., 192.), 1.), Some((1, 1)));
        // Far away does not trigger rotation.
        assert_eq!(select_rotate_corner_at(rect, (60., 60.), 1.), None);
    }
}

const BAR_HEIGHT: f64 = 33.;
const SELECTION_BAR_HEIGHT: f64 = 35.;

fn stroke_icon(segments: &[(f64, f64, f64, f64)], color: Hsla) -> Div {
    const SCALE: f64 = 15. / 16.;
    const THICKNESS: f64 = 1.5;
    let mut icon = div().relative().flex_none().w(px(15.)).h(px(15.));
    for (x1, y1, x2, y2) in segments {
        let left = (x1.min(*x2) - THICKNESS / 2.) * SCALE;
        let top = (y1.min(*y2) - THICKNESS / 2.) * SCALE;
        let width = ((x2 - x1).abs() + THICKNESS) * SCALE;
        let height = ((y2 - y1).abs() + THICKNESS) * SCALE;
        icon = icon.child(
            div()
                .absolute()
                .left(px(left as f32))
                .top(px(top as f32))
                .w(px(width as f32))
                .h(px(height as f32))
                .rounded(px((THICKNESS / 2. * SCALE) as f32))
                .bg(color),
        );
    }
    icon
}

fn copy_icon(color: Hsla) -> Div {
    stroke_icon(
        &[
            (5.5, 5.5, 13.5, 5.5),
            (13.5, 5.5, 13.5, 13.5),
            (13.5, 13.5, 5.5, 13.5),
            (5.5, 13.5, 5.5, 5.5),
            (10.5, 5.5, 10.5, 2.5),
            (10.5, 2.5, 2.5, 2.5),
            (2.5, 2.5, 2.5, 10.5),
            (2.5, 10.5, 5.5, 10.5),
        ],
        color,
    )
}

fn link_icon(color: Hsla) -> Div {
    div().relative().flex_none().w(px(15.)).h(px(15.)).child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let scale = f64::from(bounds.size.width) / 16.;
                let at = |x: f64, y: f64| {
                    point(
                        bounds.origin.x + px((x * scale) as f32),
                        bounds.origin.y + px((y * scale) as f32),
                    )
                };
                let mut first = PathBuilder::stroke(px((1.5 * scale) as f32));
                first.move_to(at(6.6, 9.4));
                first.cubic_bezier_to(at(10.6, 9.4), at(7.7, 10.5), at(9.5, 10.5));
                first.line_to(at(12.3, 7.7));
                first.cubic_bezier_to(at(8.3, 3.7), at(13.4, 6.6), at(9.4, 2.6));
                first.line_to(at(7.2, 4.8));
                if let Ok(path) = first.build() {
                    window.paint_path(path, color);
                }
                let mut second = PathBuilder::stroke(px((1.5 * scale) as f32));
                second.move_to(at(9.4, 6.6));
                second.cubic_bezier_to(at(5.4, 6.6), at(8.3, 5.5), at(6.5, 5.5));
                second.line_to(at(3.7, 8.3));
                second.cubic_bezier_to(at(7.7, 12.3), at(2.6, 9.4), at(6.6, 13.4));
                second.line_to(at(8.8, 11.2));
                if let Ok(path) = second.build() {
                    window.paint_path(path, color);
                }
            },
        )
        .absolute()
        .inset_0(),
    )
}

fn linked_copies_icon(color: Hsla) -> Div {
    div()
        .relative()
        .flex_none()
        .w(px(15.))
        .h(px(15.))
        .child(
            div()
                .absolute()
                .left(px(1.5))
                .top(px(1.5))
                .w(px(7.5))
                .h(px(7.5))
                .border_1()
                .border_color(color)
                .rounded(px(1.)),
        )
        .child(
            div()
                .absolute()
                .left(px(6.))
                .top(px(6.))
                .w(px(7.5))
                .h(px(7.5))
                .border_1()
                .border_color(color)
                .rounded(px(1.)),
        )
}

fn bar_tooltip(label: String) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| {
        let label = label.clone();
        cx.new(|_| Tooltip::new(SharedString::from(label))).into()
    }
}

fn arrow_delta(key: &str, shift: bool) -> Option<(f64, f64)> {
    let step = if shift { 10. } else { 1. };
    match key {
        "left" | "arrowleft" => Some((-step, 0.)),
        "right" | "arrowright" => Some((step, 0.)),
        "up" | "arrowup" => Some((0., -step)),
        "down" | "arrowdown" => Some((0., step)),
        _ => None,
    }
}

fn corner_resized(rect: Rect, corner: (i8, i8), point: (f64, f64)) -> Rect {
    let (hx, hy) = corner;
    let left = hx < 0;
    let top = hy < 0;
    let mut x = if left { point.0 } else { rect.x };
    let mut y = if top { point.1 } else { rect.y };
    let mut width = if left {
        rect.x + rect.width - point.0
    } else if hx > 0 {
        point.0 - rect.x
    } else {
        rect.width
    };
    let mut height = if top {
        rect.y + rect.height - point.1
    } else if hy > 0 {
        point.1 - rect.y
    } else {
        rect.height
    };
    if width < 1. {
        if left {
            x = rect.x + rect.width - 1.;
        }
        width = 1.;
    }
    if height < 1. {
        if top {
            y = rect.y + rect.height - 1.;
        }
        height = 1.;
    }
    Rect {
        x,
        y,
        width,
        height,
    }
}

impl AppView {
    fn open_layer_field(&mut self, target: (Uuid, Uuid, Uuid), cx: &mut Context<Self>) {
        self.fields
            .reset(&format!("layer-url:{}:{}", target.1, target.2));
        self.layer_field = Some(target);
        cx.notify();
    }
    pub(super) fn hit_for_target(&self, target: (Uuid, Uuid, Uuid)) -> Option<&Hit> {
        self.hits
            .iter()
            .find(|h| (h.page, h.element.id, h.size) == target)
    }
    fn commit_layer_url(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(target) = self.layer_field.take() else {
            return;
        };
        let Some(hit) = self.hit_for_target(target).cloned() else {
            cx.notify();
            return;
        };
        let original = json!(hit.element.url.clone());
        self.commit_property(target, "/url", &original, text, cx);
        cx.notify();
    }
    fn set_selection_fill(
        &mut self,
        value: Option<String>,
        pinned_id: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        let mut pages: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
        for hit in self.selection() {
            let mut style = hit.element.style.clone();
            style.fill = value.clone();
            style.references.fill = pinned_id;
            pages.entry(hit.page).or_default().push(ElementPatch {
                id: hit.element.id,
                style: Some(style),
                size_id: Some(hit.size),
                ..Default::default()
            });
        }
        for (page_id, patches) in pages {
            self.execute(Command::UpdateElements { page_id, patches }, cx);
        }
    }
    fn selection_fill(&self) -> String {
        let fills = self
            .selection()
            .iter()
            .map(|hit| hit.element.style.fill.clone().unwrap_or_default())
            .collect::<BTreeSet<_>>();
        if fills.len() == 1 {
            fills.into_iter().next().unwrap_or_default()
        } else {
            String::new()
        }
    }
    fn selection_linked(&self) -> bool {
        let selection = self.selection();
        !selection.is_empty() && selection.iter().all(|hit| hit.element.link.is_some())
    }
    fn selection_linkable(&self) -> bool {
        let selection = self.selection();
        !selection.is_empty() && selection.iter().all(|hit| hit.element.link.is_none())
    }
    fn selection_hyperlink(&self) -> bool {
        let selection = self.selection();
        selection.len() == 1
            && matches!(
                selection[0].element.kind,
                ElementKind::Text | ElementKind::Box | ElementKind::Button
            )
    }
    fn bar_button(
        &self,
        id: String,
        width: Option<f64>,
        enabled: bool,
        child: Div,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let mut button = div()
            .id(SharedString::from(id))
            .flex_none()
            .h(px(27.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .border_color(rgba(0x00000000))
            .text_color(crate::theme::tokens(cx).text);
        button = match width {
            Some(width) => button.w(px(width as f32)),
            None => button.px(px(4.)),
        };
        if enabled {
            let hover = crate::theme::tokens(cx);
            button = button
                .cursor_pointer()
                .hover(move |d| d.bg(hover.surface_muted))
                .active(move |d| d.bg(hover.surface_sunken))
                .on_click(cx.listener(move |s, _, w, cx| action(s, w, cx)));
        } else {
            button = button.opacity(0.4);
        }
        button.child(child)
    }
    fn divider(&self, cx: &Context<Self>) -> Div {
        div()
            .flex_none()
            .w(px(1.))
            .h(px(17.))
            .mx(px(crate::theme::SPACE_1))
            .bg(crate::theme::tokens(cx).border_soft)
    }
    fn label_of(action: &str) -> String {
        keymap()
            .iter()
            .find(|binding| binding["action"] == action)
            .map(|binding| {
                format!(
                    "{} · {}",
                    binding["label"].as_str().unwrap_or_default(),
                    binding["display"].as_str().unwrap_or_default()
                )
            })
            .unwrap_or_else(|| action.to_owned())
    }
    pub(super) fn resize_cursor((x, y): (i8, i8)) -> gpui::CursorStyle {
        match (x, y) {
            (0, _) => gpui::CursorStyle::ResizeUpDown,
            (_, 0) => gpui::CursorStyle::ResizeLeftRight,
            _ if x == y => gpui::CursorStyle::ResizeUpLeftDownRight,
            _ => gpui::CursorStyle::ResizeUpRightDownLeft,
        }
    }

    pub(super) fn render_selection_chrome(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let [x, y, zoom] = self.camera;
        let mut chrome = div()
            .absolute()
            .inset_0()
            .on_drag_move::<ExternalPaths>(cx.listener(
                |s, e: &DragMoveEvent<ExternalPaths>, _, cx| {
                    let has_image = e
                        .drag(cx)
                        .paths()
                        .iter()
                        .any(|path| super::files::has_image_extension(path));
                    let next = if has_image {
                        let world = transform::camera_world(s.camera, e.event.position);
                        s.image_drop_target_at(world).map(|(page, id, size)| {
                            json!({
                                "page": page.to_string(),
                                "element": id.to_string(),
                                "size": size.to_string(),
                            })
                        })
                    } else {
                        None
                    };
                    match next {
                        Some(value) if s.cache.get("file-drop-target") != Some(&value) => {
                            s.cache.insert("file-drop-target".into(), value);
                            cx.notify();
                        }
                        None if s.cache.remove("file-drop-target").is_some() => {
                            cx.notify();
                        }
                        _ => {}
                    }
                },
            ));
        if let Some(ring) = self.render_file_drop_ring(cx) {
            chrome = chrome.child(ring);
        }
        let t = crate::theme::tokens(cx);
        if let Some((bounds, rotation)) = self.selection_obb() {
            let screen = Rect {
                x: x - LEFT + bounds.x * zoom,
                y: y - TOP + bounds.y * zoom,
                width: bounds.width * zoom,
                height: bounds.height * zoom,
            };
            let screen_center = (
                screen.x + screen.width * 0.5,
                screen.y + screen.height * 0.5,
            );
            if rotation.abs() < 1e-4 {
                chrome = chrome.child(
                    div()
                        .absolute()
                        .left(px(screen.x as f32))
                        .top(px(screen.y as f32))
                        .w(px(screen.width as f32))
                        .h(px(screen.height as f32))
                        .border_1()
                        .border_color(t.canvas_selection),
                );
            } else {
                let corners = [
                    super::selection_items::rotate_point_deg(
                        (screen.x, screen.y),
                        screen_center,
                        rotation,
                    ),
                    super::selection_items::rotate_point_deg(
                        (screen.x + screen.width, screen.y),
                        screen_center,
                        rotation,
                    ),
                    super::selection_items::rotate_point_deg(
                        (screen.x + screen.width, screen.y + screen.height),
                        screen_center,
                        rotation,
                    ),
                    super::selection_items::rotate_point_deg(
                        (screen.x, screen.y + screen.height),
                        screen_center,
                        rotation,
                    ),
                ];
                let selection_color = t.canvas_selection;
                chrome = chrome.child(
                    gpui::canvas(
                        |_, _, _| {},
                        move |canvas_bounds, _, window, _| {
                            let ox = f64::from(canvas_bounds.origin.x);
                            let oy = f64::from(canvas_bounds.origin.y);
                            let mut builder = gpui::PathBuilder::stroke(px(1.));
                            let pt = |c: (f64, f64)| {
                                gpui::point(px((ox + c.0) as f32), px((oy + c.1) as f32))
                            };
                            builder.move_to(pt(corners[0]));
                            builder.line_to(pt(corners[1]));
                            builder.line_to(pt(corners[2]));
                            builder.line_to(pt(corners[3]));
                            builder.close();
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, selection_color);
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                );
            }
            let edges = !self.selection().is_empty();
            let ai_locked = self.request_locks_selection() || self.inline_text.is_some();
            for (index, corner) in LAYER_CORNERS.into_iter().enumerate() {
                if ai_locked || !layer_handle_shown(corner, edges) {
                    continue;
                }
                let handle = self.layer_handles[index].clone();
                let focused = handle.is_focused(window);
                let (hx, hy) = super::selection_items::rotate_point_deg(
                    handle_point(screen, corner),
                    screen_center,
                    rotation,
                );
                let cursor = Self::resize_cursor(corner);
                chrome = chrome.child(
                    div()
                        .id(SharedString::from(format!(
                            "layer-handle-{}",
                            LAYER_NAMES[index]
                        )))
                        .absolute()
                        .left(px((hx - 6.) as f32))
                        .top(px((hy - 6.) as f32))
                        .w(px(12.))
                        .h(px(12.))
                        .cursor(cursor)
                        .flex()
                        .items_center()
                        .justify_center()
                        .track_focus(&handle)
                        .when(focused, |d| {
                            d.rounded(px(2.)).border_1().border_color(t.canvas_selection)
                        })
                        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                            if let Some((dx, dy)) =
                                arrow_delta(&e.keystroke.key, e.keystroke.modifiers.shift)
                            {
                                s.resize_selection_keys(index, dx, dy, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .child(
                            div()
                                .w(px(8.))
                                .h(px(8.))
                                .bg(rgb(0xffffff))
                                .border_1()
                                .border_color(t.canvas_selection)
                                .rounded(px(1.)),
                        ),
                );
            }
        }
        let references = self.selected_references();
        let sole_reference = references.len() == 1
            && self.selection().is_empty()
            && self
                .selected_items
                .iter()
                .all(|item| matches!(item, CanvasItem::Reference(_)));
        if sole_reference && let Some(item) = references.first().cloned() {
            let screen = Rect {
                x: x - LEFT + item.rect.x * zoom,
                y: y - TOP + item.rect.y * zoom,
                width: item.rect.width * zoom,
                height: item.rect.height * zoom,
            };
            for (index, (hx, hy)) in HANDLE_CORNERS.into_iter().enumerate() {
                let handle = self.reference_handles[index].clone();
                let focused = handle.is_focused(window);
                let origin = item.clone();
                let cursor = Self::resize_cursor((hx, hy));
                chrome = chrome.child(
                    div()
                        .id(SharedString::from(format!(
                            "reference-handle-{}",
                            CORNER_NAMES[index]
                        )))
                        .absolute()
                        .left(px(
                            (screen.x + if hx < 0 { 0. } else { screen.width } - 5.) as f32
                        ))
                        .top(px(
                            (screen.y + if hy < 0 { 0. } else { screen.height } - 5.) as f32,
                        ))
                        .w(px(10.))
                        .h(px(10.))
                        .bg(rgb(0xffffff))
                        .border_1()
                        .border_color(if focused {
                            t.canvas_selection
                        } else {
                            t.annotation
                        })
                        .rounded(px(2.))
                        .cursor(cursor)
                        .track_focus(&handle)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, _: &MouseDownEvent, w, cx| {
                                s.reference_resize = Some((origin.clone(), hx, hy));
                                s.drag = None;
                                w.focus(&s.focus);
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                            if arrow_delta(&e.keystroke.key, e.keystroke.modifiers.shift).is_some()
                            {
                                s.resize_reference(
                                    index,
                                    &e.keystroke.key,
                                    e.keystroke.modifiers.shift,
                                    cx,
                                );
                                cx.stop_propagation();
                            }
                        })),
                );
            }
        }
        if let Some(redlines) = self.render_alt_redlines(window) {
            chrome = chrome.child(redlines);
        }
        if let Some(badge) = self.render_select_rotate_badge() {
            chrome = chrome.child(badge);
        }
        if let Some(handles) = self.render_corner_radius_handles(window, cx) {
            chrome = chrome.child(handles);
        }
        if let Some(crop) = self.render_image_crop_overlay(cx) {
            chrome = chrome.child(crop);
        }
        chrome = chrome.child(self.render_layer_field(window, cx));
        chrome.child(self.render_selection_bar(window, cx))
    }

    fn render_layer_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(target) = self.layer_field else {
            return div().into_any_element();
        };
        let Some(hit) = self.hit_for_target(target).cloned() else {
            return div().into_any_element();
        };
        let key = format!("layer-url:{}:{}", target.1, target.2);
        let fresh = !self.fields.contains(&key);
        let value = hit.element.url.clone().unwrap_or_default();
        let input = self
            .fields
            .state(&key, value, FieldMode::Single, window, cx);
        if fresh {
            cx.subscribe_in(&input, window, |s, input, event, _, cx| {
                if matches!(event, InputEvent::Blur)
                    || matches!(event, InputEvent::PressEnter { secondary: false })
                {
                    let text = input.read(cx).value().to_string();
                    s.commit_layer_url(&text, cx);
                }
            })
            .detach();
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let [x, y, zoom] = self.camera;
        let Some(bounds) = self.selection_bounds() else {
            return div().into_any_element();
        };
        let (view_width, view_height) = self.canvas_view(window);
        let screen = Rect {
            x: x - LEFT + bounds.x * zoom,
            y: y - TOP + bounds.y * zoom,
            width: bounds.width * zoom,
            height: bounds.height * zoom,
        };
        let left = screen.x.max(8.).min((view_width - 328.).max(8.));
        let top = (screen.y + screen.height + 48.)
            .max(8.)
            .min((view_height - 48.).max(8.));
        self.layer_field_bounds.set(Some((
            LEFT + left,
            TOP + top,
            LEFT + left + 320.,
            TOP + top + BAR_HEIGHT,
        )));
        let frame = div()
            .absolute()
            .left(px(left as f32))
            .top(px(top as f32))
            .w(px(320.))
            .h(px(BAR_HEIGHT as f32))
            .flex()
            .items_center()
            .gap_1()
            .p(px(2.));
        let mut field = popup_surface(frame, crate::theme::RADIUS_XL, cx)
            .occlude()
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, cx.listener(|s, _, _, cx| {
                if s.drag.is_none() {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|s, _, _, cx| {
                if s.drag.is_none()
                    && s.artwork_drag.is_none()
                    && !s.cache.contains_key("select-rotate-drag")
                {
                    s.clear_canvas_hover_over_toolbar(cx);
                    cx.stop_propagation();
                }
            }))
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(Input::new(&input).appearance(false)),
            );
        let commit = input.clone();
        field = field.child(self.bar_button(
            "layer-field-save".into(),
            None,
            true,
            div().child("Save"),
            move |s, _, cx| {
                let text = commit.read(cx).value().to_string();
                s.commit_layer_url(&text, cx);
            },
            cx,
        ));
        field.into_any_element()
    }

    fn selection_bar_hits_label(&self, left: f64, top: f64, width: f64) -> bool {
        let [x, y, zoom] = self.camera;
        let right = left + width;
        let bottom = top + SELECTION_BAR_HEIGHT;
        self.canvas_project().pages.iter().any(|page| {
            page.sizes.iter().any(|size| {
                let label_left = x - LEFT + size.x * zoom;
                let label_top = y - TOP + size.y * zoom - BOUNDARY_LABEL_HEIGHT;
                label_left < right
                    && label_left + size.width as f64 * zoom > left
                    && label_top < bottom
                    && label_top + BOUNDARY_LABEL_HEIGHT > top
            })
        })
    }

    fn selection_geometry_buttons(
        &self,
        actions: &[(&str, &[IconSegment])],
        text: Hsla,
        wrap: bool,
        cx: &Context<Self>,
    ) -> Div {
        let mut row = div()
            .when(!wrap, |d| d.flex_none())
            .when(wrap, |d| d.flex_wrap().max_w_full())
            .flex()
            .items_center()
            .gap(px(1.))
            .p(px(1.))
            .rounded(px(crate::theme::RADIUS_SM))
            .bg(crate::theme::tokens(cx).control_track);
        for &(action, segments) in actions {
            let name = action.to_owned();
            row = row.child(
                self.bar_button(
                    format!("selection-{action}"),
                    Some(24.),
                    true,
                    stroke_icon(segments, text),
                    move |s, _, cx| s.edit_selection(&name, cx),
                    cx,
                )
                .tooltip(bar_tooltip(Self::label_of(action))),
            );
        }
        row
    }

    pub(super) fn pointer_over_floating_toolbar(&self, position: Point<Pixels>) -> bool {
        let mx = f64::from(position.x);
        let my = f64::from(position.y);
        [self.selection_bar_bounds.get(), self.layer_field_bounds.get()]
            .into_iter()
            .flatten()
            .any(|(left, top, right, bottom)| (left..=right).contains(&mx) && (top..=bottom).contains(&my))
    }

    fn clear_canvas_hover_over_toolbar(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        if self.hovered_layer.take().is_some() {
            changed = true;
        }
        if self.artwork_hover.take().is_some() {
            changed = true;
        }
        if self.guide_hover.take().is_some() {
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    fn selected_element_keys(&self) -> BTreeSet<(Uuid, Uuid, Uuid)> {
        self.selection()
            .into_iter()
            .map(|hit| (hit.page, hit.element.id, hit.size))
            .collect()
    }

    pub(super) fn render_selection_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let transforming = self.tool == "transform";
        let current_keys = self.selected_element_keys();
        if let Some(hidden_for) = &self.transform_bar_hidden_for {
            if should_hide_selection_bar_for_transform(self.tool, hidden_for, &current_keys) {
                return div().into_any_element();
            }
            self.transform_bar_hidden_for = None;
        }
        if (self.tool != "select" && !transforming)
            || self.artwork_drag.is_some()
            || self.cache.contains_key("select-rotate-drag")
            || self.cache.contains_key("corner-radius-drag")
            || self.cache.contains_key("image-crop")
            || self.open_element_request.is_some()
            || self.request_draft.is_some()
            || self.drag.is_some()
            || self.play.is_some()
            || self.inline_text.is_some()
            || self.web.is_some()
            || self.preview_cef.is_some()
            || self.modal.is_some()
            || current_keys.is_empty()
        {
            return div().into_any_element();
        }
        let Some(bounds) = self.transformed_selection_bounds().or_else(|| self.selection_bounds()) else {
            return div().into_any_element();
        };
        let [x, y, zoom] = self.camera;
        let (view_width, view_height) = self.canvas_view(window);
        let screen = Rect {
            x: x - LEFT + bounds.x * zoom,
            y: y - TOP + bounds.y * zoom,
            width: bounds.width * zoom,
            height: bounds.height * zoom,
        };
        let count = self.selection().len();
        let wide = count >= 3;
        let layout = selection_bar_layout(
            screen,
            view_width,
            view_height,
            wide,
            self.presenting(),
            self.show_rulers,
            transforming,
            |l, t, w| self.selection_bar_hits_label(l, t, w),
        );
        let left = layout.left;
        let top = layout.top;
        let compact = layout.compact;
        let wrap = layout.wrap;
        self.selection_bar_bounds.set(Some((
            LEFT + left,
            TOP + top,
            LEFT + left + layout.width,
            TOP + top + layout.height,
        )));
        let text: Hsla = crate::theme::tokens(cx).text.into();
        let fill = self.selection_fill();
        let picker = match &self.fill_picker {
            Some(state) => state.clone(),
            None => {
                let state = cx.new(|cx| ColorPickerState::new(window, cx));
                cx.subscribe_in(&state, window, |s, _, event: &ColorPickerEvent, _, cx| {
                    if s.properties_busy() {
                        return;
                    }
                    match event {
                        ColorPickerEvent::Change(color) => {
                            s.colour_hover_preview = false;
                            s.set_selection_fill(
                                color.map(super::property_colour::picker_hex),
                                None,
                                cx,
                            );
                        }
                        ColorPickerEvent::ChangePinned(index, color) => {
                            s.colour_hover_preview = false;
                            let pinned = s.project_pinned_colours_with_ids();
                            let pinned_id = pinned.get(*index).map(|(id, _, _)| *id);
                            let hex = pinned_id
                                .and_then(|id| {
                                    s.session
                                        .project()
                                        .styles
                                        .colours
                                        .iter()
                                        .find(|c| c.id == id)
                                        .map(|c| c.value.clone())
                                })
                                .unwrap_or_else(|| super::property_colour::picker_hex(*color));
                            s.set_selection_fill(Some(hex), pinned_id, cx);
                        }
                        ColorPickerEvent::Hover(Some(color)) => {
                            let hex = color.map(super::property_colour::picker_hex);
                            let targets = s.selection();
                            if let Some(project) = s.preview_style_patch(&targets, |style| {
                                style.fill = hex.clone();
                                style.references.fill = None;
                            }) {
                                s.colour_hover_preview = true;
                                s.show_preview(project, None);
                                cx.notify();
                            }
                        }
                        ColorPickerEvent::Hover(None) => {
                            s.clear_colour_hover_preview(cx);
                        }
                    }
                })
                .detach();
                self.fill_picker = Some(state.clone());
                state
            }
        };
        let desired = super::property_colour::colour_hsla(&fill);
        let shown = picker.read(cx).value();
        if shown != desired {
            picker.update(cx, |state, cx| state.set_optional_value(desired, window, cx));
        }
        let frame = div()
            .id("selection-bar")
            .absolute()
            .left(px(left as f32))
            .top(px(top as f32))
            .when(!wrap, |d| d.h(px(SELECTION_BAR_HEIGHT as f32)))
            .when(wrap, |d| {
                d.min_h(px(SELECTION_BAR_HEIGHT as f32))
                    .max_w(px(layout.max_width as f32))
                    .flex_wrap()
            })
            .flex()
            .items_center()
            .gap(px(1.))
            .p(px(2.));
        let mut bar = popup_surface(frame, crate::theme::RADIUS_XL, cx)
            .occlude()
            .cursor(CursorStyle::Arrow)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, cx.listener(|s, _, _, cx| {
                if s.drag.is_none() {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|s, _, _, cx| {
                if s.drag.is_none()
                    && s.artwork_drag.is_none()
                    && !s.cache.contains_key("select-rotate-drag")
                {
                    s.clear_canvas_hover_over_toolbar(cx);
                    cx.stop_propagation();
                }
            }))
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child({
                let t = crate::theme::tokens(cx);
                let mut swatch = div()
                    .id("selection-fill")
                    .relative()
                    .flex_none()
                    .w(px(27.))
                    .h(px(27.))
                    .mx(px(1.))
                    .p(px(2.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.surface_raised)
                    .hover(|d| d.border_color(t.text));
                if desired.is_none() {
                    swatch = swatch.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("line", 21., t.danger)),
                    );
                }
                let pinned = self.project_pinned_colours();
                swatch
                    .child(
                        ColorPicker::new(&picker)
                            .with_size(gpui_component::Size::Size(px(21.)))
                            .pinned_colors(pinned)
                            .allow_none("Clear the fill"),
                    )
                    .tooltip(bar_tooltip("Fill colour".into()))
            });
        if !wrap {
            bar = bar.child(self.divider(cx));
        }
        bar = bar.child(self.selection_geometry_buttons(
            &[
                (
                    "alignLeft",
                    &[(3., 2.5, 3., 13.5), (5., 5., 12., 5.), (5., 10., 9., 10.)][..],
                ),
                (
                    "alignCentre",
                    &[
                        (8., 2.5, 8., 13.5),
                        (4.5, 5., 11.5, 5.),
                        (6., 10., 10., 10.),
                    ][..],
                ),
                (
                    "alignRight",
                    &[
                        (13., 2.5, 13., 13.5),
                        (4., 5., 11., 5.),
                        (7., 10., 11., 10.),
                    ][..],
                ),
                (
                    "alignTop",
                    &[(2.5, 3., 13.5, 3.), (5., 5., 5., 12.), (10., 5., 10., 9.)][..],
                ),
                (
                    "alignMiddle",
                    &[
                        (2.5, 8., 13.5, 8.),
                        (5., 4.5, 5., 11.5),
                        (10., 6., 10., 10.),
                    ][..],
                ),
                (
                    "alignBottom",
                    &[
                        (2.5, 13., 13.5, 13.),
                        (5., 4., 5., 11.),
                        (10., 7., 10., 11.),
                    ][..],
                ),
            ],
            text,
            wrap,
            cx,
        ));
        if wide {
            bar = bar.child(self.selection_geometry_buttons(
                &[
                    (
                        "distributeHorizontal",
                        &[
                            (2., 2., 2., 14.),
                            (14., 2., 14., 14.),
                            (6., 5., 6., 11.),
                            (10., 5., 10., 11.),
                            (2., 8., 14., 8.),
                        ][..],
                    ),
                    (
                        "distributeVertical",
                        &[
                            (2., 2., 14., 2.),
                            (2., 14., 14., 14.),
                            (5., 6., 11., 6.),
                            (5., 10., 11., 10.),
                            (8., 2., 8., 14.),
                        ][..],
                    ),
                ],
                text,
                wrap,
                cx,
            ));
        }
        if !wrap {
            bar = bar.child(self.divider(cx));
        }
        let tokens = crate::theme::tokens(cx);
        let request_btn = if compact {
            self.bar_button(
                "selection-request".into(),
                Some(27.),
                true,
                div().child(icon("tool-request", 14., tokens.text)),
                |s, w, cx| {
                    s.perform("askAI", "", w, cx);
                },
                cx,
            )
        } else {
            self.bar_button(
                "selection-request".into(),
                None,
                true,
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Request"),
                |s, w, cx| {
                    s.perform("askAI", "", w, cx);
                },
                cx,
            )
        };
        bar = bar.child(request_btn.tooltip(bar_tooltip(Self::label_of("askAI"))));
        let button = if compact {
            self.bar_button(
                "selection-transform".into(),
                Some(27.),
                true,
                div().child(icon("tool-transform", 14., tokens.text)),
                |s, _, cx| {
                    s.toggle_artwork_tool();
                    s.transform_bar_hidden_for =
                        (s.tool == "transform").then(|| s.selected_element_keys());
                    cx.notify();
                },
                cx,
            )
        } else {
            self.bar_button(
                "selection-transform".into(),
                Some(76.),
                true,
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(icon("tool-transform", 14., tokens.text))
                    .child("Transform"),
                |s, _, cx| {
                    s.toggle_artwork_tool();
                    s.transform_bar_hidden_for =
                        (s.tool == "transform").then(|| s.selected_element_keys());
                    cx.notify();
                },
                cx,
            )
        }
        .tooltip(bar_tooltip("Transform · Q".into()));
        bar = bar.child(if transforming { crate::ui::active(button, cx) } else { button });
        let hyperlink = self.selection_hyperlink();
        let link_target = self
            .selection()
            .first()
            .map(|hit| (hit.page, hit.element.id, hit.size));
        bar = bar.child(
            self.bar_button(
                "selection-link-to".into(),
                Some(27.),
                hyperlink,
                link_icon(text),
                move |s, _, cx| {
                    if let Some(target) = link_target {
                        s.open_layer_field(target, cx);
                    }
                },
                cx,
            )
            .tooltip(bar_tooltip("Link to…".into())),
        );
        let linked = self.selection_linked();
        let linkable = self.selection_linkable();
        bar = bar.child(
            self.bar_button(
                "selection-link".into(),
                Some(27.),
                linked || linkable,
                linked_copies_icon(text),
                move |s, _, cx| {
                    s.edit_selection(if linked { "unlink" } else { "link" }, cx);
                },
                cx,
            )
            .tooltip(bar_tooltip(Self::label_of(if linked {
                "unlink"
            } else {
                "link"
            }))),
        );
        bar = bar.child(
            self.bar_button(
                "selection-duplicate".into(),
                Some(27.),
                true,
                copy_icon(text),
                |s, w, cx| {
                    s.perform("duplicate", "", w, cx);
                },
                cx,
            )
            .tooltip(bar_tooltip(Self::label_of("duplicate"))),
        );
        bar = bar.child(
            self.bar_button(
                "selection-delete".into(),
                Some(27.),
                true,
                stroke_icon(
                    &[
                        (3., 4.5, 13., 4.5),
                        (6.5, 4.5, 6.5, 3.),
                        (6.5, 3., 9.5, 3.),
                        (9.5, 3., 9.5, 4.5),
                        (4.5, 4.5, 5.1, 13.),
                        (5.1, 13., 10.9, 13.),
                        (10.9, 13., 11.5, 4.5),
                        (6.8, 7., 6.8, 10.5),
                        (9.2, 7., 9.2, 10.5),
                    ],
                    text,
                ),
                |s, w, cx| {
                    s.perform("delete", "", w, cx);
                },
                cx,
            )
            .tooltip(bar_tooltip(Self::label_of("delete"))),
        );
        bar.into_any_element()
    }
}

impl AppView {
    pub(super) fn resize_selection_keys(
        &mut self,
        index: usize,
        dx: f64,
        dy: f64,
        cx: &mut Context<Self>,
    ) {
        if self.request_locks_selection() {
            return;
        }
        let Some(&(hx, hy)) = LAYER_CORNERS.get(index) else {
            return;
        };
        let Some(before) = self.selection_bounds() else {
            return;
        };
        let selection = self.selection();
        if selection.is_empty() {
            return;
        }
        let (x, y) = handle_point(before, (hx, hy));
        let point = (x + dx, y + dy);
        let mut after = corner_resized(before, (hx, hy), point);
        let keep_ratio = transform::resize_keeps_ratio(
            (hx, hy),
            self.aspect_ratio_locked(),
            false, // Shift changes the keyboard step, not the aspect constraint.
            selection.len() > 1,
            selection.iter().any(|hit| hit.element.kind == ElementKind::Image),
        );
        if keep_ratio && before.width > 0. && before.height > 0. {
            if dx != 0. {
                after.height = after.width * before.height / before.width;
            } else if dy != 0. {
                after.width = after.height * before.width / before.height;
            }
            if hx < 0 {
                after.x = before.x + before.width - after.width;
            } else {
                after.x = before.x;
            }
            if hy < 0 {
                after.y = before.y + before.height - after.height;
            } else {
                after.y = before.y;
            }
        }
        let scale_x = after.width / before.width.max(1.);
        let scale_y = after.height / before.height.max(1.);
        let mut pages: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
        for hit in &selection {
            let offset = (
                hit.rect.x - hit.element.rect.x,
                hit.rect.y - hit.element.rect.y,
            );
            let rect = Rect {
                x: after.x + (hit.rect.x - before.x) * scale_x - offset.0,
                y: after.y + (hit.rect.y - before.y) * scale_y - offset.1,
                width: (hit.element.rect.width * scale_x).max(1.),
                height: (hit.element.rect.height * scale_y).max(1.),
            };
            let patches = pages.entry(hit.page).or_default();
            let patch = super::transform::resized_layer(hit, rect);
            patches.push(patch);
            if hit.element.kind == ElementKind::Group {
                scale_children(
                    &hit.element.children,
                    scale_x,
                    scale_y,
                    hit.size,
                    patches,
                );
            }
        }
        let commands: Vec<Command> = pages
            .into_iter()
            .map(|(page_id, patches)| Command::UpdateElements { page_id, patches })
            .collect();
        self.execute_edit_commands(commands, cx);
    }
    pub(super) fn resize_reference(
        &mut self,
        index: usize,
        key: &str,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((dx, dy)) = arrow_delta(key, shift) else {
            return;
        };
        let Some((hx, hy)) = HANDLE_CORNERS.get(index.min(3)).copied() else {
            return;
        };
        let Some(mut item) = self.selected_references().into_iter().next() else {
            return;
        };
        let point = (
            item.rect.x + if hx < 0 { 0. } else { item.rect.width } + dx,
            item.rect.y + if hy < 0 { 0. } else { item.rect.height } + dy,
        );
        item.rect = corner_resized(item.rect, (hx, hy), point);
        self.execute(
            Command::UpdateReferenceItem {
                item_id: item.id,
                rect: Some(item.rect),
                text: None,
                url: None,
                title: None,
                color: None,
            },
            cx,
        );
    }
    pub(super) fn snap_point(&self, point: (f64, f64), size: Option<Uuid>) -> (f64, f64) {
        let grid = &self.session.project().grid_settings;
        if !grid.snap {
            return point;
        }
        let (mut x_targets, mut y_targets) = self.ruler_guide_targets();
        if grid.snap_page
            && let Some(boundary) = size.and_then(|id| {
                self.session
                    .project()
                    .pages
                    .iter()
                    .flat_map(|p| &p.sizes)
                    .find(|s| s.id == id)
            })
        {
            let r = boundary.rect();
            x_targets.extend([r.x, r.x + r.width / 2., r.x + r.width]);
            y_targets.extend([r.y, r.y + r.height / 2., r.y + r.height]);
        }
        let tolerance = 6. / self.camera[2].max(0.01);
        let closest = |value: f64, targets: &[f64]| -> Option<f64> {
            let mut best = tolerance;
            let mut hit = None;
            for &target in targets {
                let diff = (target - value).abs();
                if diff < best {
                    best = diff;
                    hit = Some(target);
                }
            }
            hit
        };
        let snapped_x = closest(point.0, &x_targets);
        let snapped_y = closest(point.1, &y_targets);
        let (step_x, step_y, origin_x, origin_y) = self.grid_axes(size);
        let grid_snap = |value: f64, step: f64, origin: f64| {
            if !grid.snap_grid {
                value
            } else {
                soft_snap_to_grid(value, step, origin, tolerance).unwrap_or(value)
            }
        };
        (
            snapped_x.unwrap_or_else(|| grid_snap(point.0, step_x, origin_x)),
            snapped_y.unwrap_or_else(|| grid_snap(point.1, step_y, origin_y)),
        )
    }
    pub(super) fn move_reference_resize(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some((item, hx, hy)) = self.reference_resize.clone() else {
            return;
        };
        let point = transform::camera_world(self.camera, position);
        let point = self.snap_point(point, None);
        let rect = corner_resized(item.rect, (hx, hy), point);
        let preview = self.session.project().clone();
        let command = Command::UpdateReferenceItem {
            item_id: item.id,
            rect: Some(rect),
            text: None,
            url: None,
            title: None,
            color: None,
        };
        if let Ok(next) = preview.apply(preview.revision, command) {
            self.refresh_canvas(&next);
            self.display_project = Some(next);
        }
        cx.notify();
    }
    pub(super) fn finish_reference_resize(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reference_preview_position = None;
        let Some((item, hx, hy)) = self.reference_resize.take() else {
            return;
        };
        let point = transform::camera_world(self.camera, position);
        let point = self.snap_point(point, None);
        let rect = corner_resized(item.rect, (hx, hy), point);
        self.commit_canvas_gesture(
            vec![Command::UpdateReferenceItem {
                item_id: item.id,
                rect: Some(rect),
                text: None,
                url: None,
                title: None,
                color: None,
            }],
            false,
            window,
            cx,
        );
        if self.display_project.is_some() {
            self.refresh();
        }
        cx.notify();
    }

    pub(super) fn has_copyable_items(&self) -> bool {
        self.reference.is_some()
            || self.selected_items.iter().any(|item| !matches!(item, CanvasItem::Pointer(_)))
    }
    pub(super) fn focused_duplicate_layout(&self) -> Option<(Uuid, Uuid)> {
        let (page, size) = self.boundary?;
        if !self.selection().is_empty()
            || !self.selected_items.is_empty()
            || self.reference.is_some()
            || self.pointer.is_some()
        {
            return None;
        }
        self.session.project().page(page).ok()?.size(size)?;
        Some((page, size))
    }
    pub(super) fn can_duplicate_focused_layout(&self) -> bool {
        self.focused_duplicate_layout().is_some_and(|(page, _)| {
            self.session.project().page(page).is_ok_and(|page| {
                page.sizes.len() < desegnos_core::limits::MAX_PAGE_SIZES
            })
        })
    }
    fn point_on_handle(&self, position: Point<Pixels>) -> bool {
        let [x, y, zoom] = self.camera;
        let px = f64::from(position.x) - LEFT;
        let py = f64::from(position.y) - TOP;
        let mut boxes = vec![];
        if !self.request_locks_selection()
            && let Some((bounds, rot)) = self.selection_obb()
            && {
                let world = transform::camera_world(self.camera, position);
                let center = (bounds.x + bounds.width * 0.5, bounds.y + bounds.height * 0.5);
                let local = super::selection_items::rotate_point_deg(world, center, -rot);
                layer_handle_at(bounds, local, 7. / zoom, !self.selection().is_empty()).is_some()
                    || (self.tool == "select"
                        && !self.selection().is_empty()
                        && select_rotate_corner_at(bounds, local, zoom).is_some())
            }
        {
            return true;
        }
        let references = self.selected_references();
        if references.len() == 1 && self.selection().is_empty() {
            let item = &references[0];
            let screen = Rect {
                x: x - LEFT + item.rect.x * zoom,
                y: y - TOP + item.rect.y * zoom,
                width: item.rect.width * zoom,
                height: item.rect.height * zoom,
            };
            for (hx, hy) in HANDLE_CORNERS {
                boxes.push((
                    screen.x + if hx < 0 { 0. } else { screen.width },
                    screen.y + if hy < 0 { 0. } else { screen.height },
                    5.,
                ));
            }
        }
        boxes
            .into_iter()
            .any(|(cx, cy, reach)| (px - cx).abs() <= reach && (py - cy).abs() <= reach)
    }
    pub(super) fn painted_hit_at(&self, x: f64, y: f64) -> Option<(Uuid, Uuid, Uuid)> {
        self.hits
            .iter()
            .rev()
            .find(|h| h.painted && h.contains_world((x, y)))
            .map(|h| (h.page, h.element.id, h.size))
    }
    pub(super) fn context_click(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        if self.home
            || self.modal.is_some()
            || matches!(self.panel, Some("settings" | "menu"))
            || self.web.is_some()
            || self.preview_cef.is_some()
            || self.presenting()
        {
            return;
        }
        window.focus(&self.focus);
        if self.width_preview.take().is_some() {
            self.refresh();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let (x, y) = transform::camera_world(self.camera, e.position);
        if self.artwork_context_at((x, y)) {
            self.open_context_menu(e.position, true, window);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.tool != "transform" && let Some(bounds) = self.selection_bounds() {
            let edge = 10. / self.camera[2];
            if x >= bounds.x - edge
                && y >= bounds.y - edge
                && x <= bounds.x + bounds.width + edge
                && y <= bounds.y + bounds.height + edge
            {
                self.open_context_menu(e.position, false, window);
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        let element = self.painted_hit_at(x, y);
        let reference = self
            .session
            .project()
            .reference
            .iter()
            .rev()
            .find(|item| world_contains(item.rect, x, y))
            .map(|item| item.id);
        let request = self
            .session
            .project()
            .requests
            .iter()
            .find(|request| {
                request
                    .area
                    .as_ref()
                    .is_some_and(|area| world_contains(area.shape.bounds(), x, y))
            })
            .map(|request| request.id);
        if let Some(target) = element {
            if self.selected != Some(target) && !self.additional.contains(&target) {
                self.set_selected_element(target);
                self.clear_links();
            }
        } else if let Some(id) = reference {
            if !self.reference_selected(id) {
                self.select_item(CanvasItem::Reference(id), false);
            }
        } else if let Some(id) = request {
            if !self.selected_items.contains(&CanvasItem::Request(id)) {
                self.select_item(CanvasItem::Request(id), false);
            }
        } else {
            self.boundary = self.boundary_at(x, y).map(|(page, size)| (page, size.id));
            self.clear_selection();
        }
        self.cache.remove("ruler-menu");
        self.open_context_menu(e.position, self.artwork_context_at((x, y)), window);
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn open_ruler_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cache.insert("ruler-menu".into(), json!(true));
        self.open_context_menu(position, false, window);
        cx.stop_propagation();
        cx.notify();
    }

    fn open_context_menu(&mut self, position: Point<Pixels>, artwork: bool, window: &mut Window) {
        self.context_menu = Some(CanvasMenu { position, artwork });
        self.context_search = (String::new(), None);
        let cursor = self
            .context_entries()
            .iter()
            .position(|(_, enabled)| *enabled)
            .unwrap_or_default();
        self.cache
            .insert("context-menu-cursor".into(), json!(cursor));
        window.focus(&self.context_handles[0]);
    }

    fn context_entries(&self) -> Vec<(&'static str, bool)> {
        if self.context_menu.is_some_and(|menu| menu.artwork) {
            return artwork_transform::Mode::ALL.into_iter().map(|mode| (mode.label(), true)).collect();
        }
        if self
            .cache
            .get("ruler-menu")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let mut entries = vec![
                ("toggleLockGuides", true),
                ("toggleGuides", true),
                ("toggleRulers", true),
            ];
            if self.ruler_guides().next().is_some() && !self.guides_locked() {
                entries.push(("clearGuides", true));
            }
            return entries;
        }
        let selection = self.selection();
        let copyable = !selection.is_empty() || self.has_copyable_items();
        let same_page =
            !selection.is_empty() && selection.iter().all(|hit| hit.page == selection[0].page);
        let ungroup = self.ungroup_target().is_some();
        let focused_boundary = self.boundary.is_some();
        vec![
            ("cut", copyable),
            ("copy", copyable),
            ("copyAsCss", selection.len() == 1),
            ("copyAsSvg", selection.len() == 1),
            ("copyAsPng", selection.len() == 1),
            ("paste", true),
            ("duplicate", copyable || self.can_duplicate_focused_layout()),
            ("delete", copyable || focused_boundary),
            ("group", same_page && selection.len() >= 2),
            ("ungroup", ungroup),
            ("wrapInStack", same_page && !selection.is_empty()),
            ("matchWidth", selection.len() >= 2),
            ("matchHeight", selection.len() >= 2),
            ("forward", !selection.is_empty()),
            ("backward", !selection.is_empty()),
            ("renameLayer", selection.len() == 1),
            ("selectAll", true),
        ]
    }

    fn context_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.context_entries();
        let cursor = self
            .cache
            .get("context-menu-cursor")
            .and_then(Value::as_u64)
            .unwrap_or_default() as usize;
        let Some((enabled, current)) = Self::menu_enabled(
            entries.len(),
            |index| entries[index].1,
            |index| index == cursor,
        ) else {
            return;
        };
        let key = normalized(e.keystroke.key.as_str());
        let key = key.as_str();
        if matches!(key, "escape" | "tab") {
            self.context_menu = None;
            self.cache.remove("ruler-menu");
            self.cache.remove("context-menu-cursor");
            window.focus(&self.focus);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let modifiers = e.keystroke.modifiers;
        if matches!(key, "enter" | "space")
            && !modifiers.control && !modifiers.alt && !modifiers.platform
        {
            self.activate_context_action(entries[enabled[current]].0, window, cx);
            cx.stop_propagation();
            return;
        }
        if let Some(next) = Self::menu_move(enabled.len(), Some(current), key) {
            self.cache
                .insert("context-menu-cursor".into(), json!(enabled[next]));
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if key.chars().count() != 1
            || e.keystroke.modifiers.control
            || e.keystroke.modifiers.alt
            || e.keystroke.modifiers.platform
        {
            return;
        }
        let now = Instant::now();
        let recent = self
            .context_search
            .1
            .is_some_and(|at| now.duration_since(at).as_millis() < 700);
        let typed = if recent {
            format!("{}{}", self.context_search.0, key.to_lowercase())
        } else {
            key.to_lowercase()
        };
        self.context_search = (typed.clone(), Some(now));
        let found = (1..=enabled.len())
            .map(|step| enabled[(current + step) % enabled.len()])
            .find(|index| {
                let action = entries[*index].0;
                let (label, _) = context_action_label(action);
                label.to_lowercase().starts_with(typed.as_str())
            });
        if let Some(index) = found {
            self.cache
                .insert("context-menu-cursor".into(), json!(index));
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn activate_context_action(&mut self, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        let menu = self.context_menu.take();
        self.cache.remove("ruler-menu");
        self.cache.remove("context-menu-cursor");
        window.focus(&self.focus);
        if menu.is_some_and(|menu| menu.artwork) {
            if let Some(mode) = artwork_transform::Mode::ALL.into_iter().find(|mode| mode.label() == action) {
                self.artwork_mode = mode;
                self.update_artwork_hover(window.mouse_position(), cx);
            }
        } else if matches!(action, "matchWidth" | "matchHeight") {
            self.edit_selection(action, cx);
        } else if action == "copyAsCss" {
            self.copy_selection_as_css(cx);
        } else if action == "copyAsSvg" {
            self.copy_selection_as_svg(cx);
        } else if action == "copyAsPng" {
            self.copy_selection_as_png(cx);
        } else {
            self.perform(action, "", window, cx);
        }
        cx.notify();
    }

    pub(super) fn context_menu_bounds(&self, window: &Window) -> Option<Bounds<Pixels>> {
        let position = self.context_menu?.position;
        let viewport = window.viewport_size();
        let width = px(crate::ui::CONTEXT_MENU_WIDTH);
        let rows = self.context_entries().len() as f32;
        let height = px(rows * crate::ui::CONTEXT_MENU_ROW_HEIGHT + (rows - 1.) + 10.);
        let margin = px(8.);
        let left = position.x.min(viewport.width - width - margin).max(margin);
        let top = position.y.min(viewport.height - height - margin).max(margin);
        Some(Bounds::new(point(left, top), size(width, height)))
    }

    pub(super) fn render_context_menu(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let bounds = self.context_menu_bounds(window)?;
        let items = self.context_entries();
        let artwork = self.context_menu.is_some_and(|menu| menu.artwork);
        let frame = div()
            .id("canvas-context-menu")
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .flex()
            .flex_col()
            .gap(px(1.))
            .p(px(4.));
        let menu_focused = self.context_handles[0].is_focused(window);
        let cursor = self
            .cache
            .get("context-menu-cursor")
            .and_then(Value::as_u64)
            .map(|index| index as usize);
        let mut menu = popup_surface(frame, crate::theme::RADIUS_LG, cx)
            .track_focus(&self.context_handles[0])
            .on_mouse_down_out(cx.listener(|s, _, window, cx| {
                // Dismiss during capture so another control can still receive the click.
                if s.context_menu.take().is_some() {
                    s.cache.remove("ruler-menu");
                    s.cache.remove("context-menu-cursor");
                    if s.context_handles[0].is_focused(window) {
                        window.focus(&s.focus);
                    }
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(Self::context_key));
        for (index, (action, enabled)) in items.into_iter().enumerate() {
            let label = context_action_label(action);
            let focused = menu_focused && cursor == Some(index);
            let name = action.to_owned();
            let checked = if artwork {
                Some(name == self.artwork_mode.label())
            } else if action == "toggleLockGuides" {
                Some(self.guides_locked())
            } else {
                None
            };
            let mut row = crate::ui::context_menu_row(
                format!("context-menu-{action}"),
                label.0,
                label.1,
                checked,
                cx,
            );
            if enabled {
                row = row
                    .cursor_pointer()
                    .when(focused, |d| d.bg(crate::theme::tokens(cx).selected))
                    .hover(|d| d.bg(crate::theme::tokens(cx).selected))
                    .active(|d| d.bg(crate::theme::tokens(cx).accent_tint))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.activate_context_action(&name, w, cx);
                    }));
            } else {
                row = row.opacity(0.4);
            }
            menu = menu.child(row);
        }
        Some(menu.into_any_element())
    }
}

const SELECT_ROTATE_REACH: f64 = 25.;

pub(super) fn select_rotate_corner_at(
    bounds: Rect,
    world: (f64, f64),
    zoom: f64,
) -> Option<(i8, i8)> {
    if world_contains(bounds, world.0, world.1)
        || layer_handle_at(bounds, world, 7. / zoom, true).is_some()
    {
        return None;
    }
    HANDLE_CORNERS
        .into_iter()
        .filter_map(|corner| {
            let (hx, hy) = handle_point(bounds, corner);
            let dist = (world.0 - hx).hypot(world.1 - hy) * zoom;
            (dist <= SELECT_ROTATE_REACH).then_some((corner, dist))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(corner, _)| corner)
}

fn rotate_corner_angle((cx, cy): (i8, i8)) -> f64 {
    f64::from(cy).atan2(f64::from(cx)) + 3. * std::f64::consts::FRAC_PI_4
}

fn format_px_label(value: f64) -> String {
    if (value - value.round()).abs() < 0.05 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.1}")
    }
}

impl AppView {
    fn update_select_rotate_hover(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.tool != "select" {
            return;
        }
        let next = if self.context_menu.is_none()
            && self.play.is_none()
            && !self.request_locks_selection()
            && !self.selection().is_empty()
            && !self.cache.contains_key("corner-radius-drag")
            && !self.cache.contains_key("image-crop")
            && let Some((bounds, rot)) = self.selection_obb()
            && let Some(corner) = {
                let world = transform::camera_world(self.camera, position);
                let center = (bounds.x + bounds.width * 0.5, bounds.y + bounds.height * 0.5);
                let local = super::selection_items::rotate_point_deg(world, center, -rot);
                select_rotate_corner_at(bounds, local, self.camera[2])
            }
        {
            Some(artwork_transform::Pointer::Rotate(
                rotate_corner_angle(corner) + rot.to_radians(),
            ))
        } else {
            None
        };
        if self.artwork_hover != next || matches!(next, Some(artwork_transform::Pointer::Rotate(_)))
        {
            self.artwork_hover = next;
            cx.notify();
        }
    }

    fn update_canvas_hover_chrome(
        &mut self,
        position: Point<Pixels>,
        alt: bool,
        cx: &mut Context<Self>,
    ) {
        let mut notify = false;
        let prev_alt = self
            .cache
            .get("alt-redlines")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if alt != prev_alt {
            if alt {
                self.cache.insert("alt-redlines".into(), json!(true));
            } else {
                self.cache.remove("alt-redlines");
            }
            if !self.selection().is_empty() {
                notify = true;
            }
        }
        let in_selection = self.tool == "select"
            && self.selection_bounds().is_some_and(|bounds| {
                let (wx, wy) = transform::camera_world(self.camera, position);
                world_contains(bounds, wx, wy)
            });
        let prev_in_selection = self
            .cache
            .get("handle-zone-hover")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if in_selection != prev_in_selection {
            if in_selection {
                self.cache.insert("handle-zone-hover".into(), json!(true));
            } else {
                self.cache.remove("handle-zone-hover");
            }
            let selection = self.selection();
            let has_hover_handles = selection.len() >= 3
                || (selection.len() == 1
                    && (matches!(
                        selection[0].element.layout,
                        desegnos_core::ElementLayout::Stack { .. }
                    ) || transform::supports_corner_radius_handles(
                        &selection[0].element.kind,
                    )));
            if has_hover_handles {
                notify = true;
            }
        }
        if notify {
            cx.notify();
        }
    }

    fn begin_select_rotate_drag(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        if self.tool != "select" || e.button != MouseButton::Left || self.request_locks_selection()
        {
            return false;
        }
        let Some((bounds, rot)) = self.selection_obb() else {
            return false;
        };
        let world = transform::camera_world(self.camera, e.position);
        let center = (bounds.x + bounds.width * 0.5, bounds.y + bounds.height * 0.5);
        let local = super::selection_items::rotate_point_deg(world, center, -rot);
        let Some(corner) = select_rotate_corner_at(bounds, local, self.camera[2]) else {
            return false;
        };
        let selection = self.selection();
        let origins: Vec<Value> = selection
            .iter()
            .filter(|hit| {
                hit.editable
                    && !selection.iter().any(|other| {
                        other.page == hit.page
                            && other.size == hit.size
                            && other.element.id != hit.element.id
                            && transform::contains(&other.element, hit.element.id)
                    })
            })
            .map(|hit| {
                json!({
                    "page": hit.page.to_string(),
                    "size": hit.size.to_string(),
                    "id": hit.element.id.to_string(),
                    "rotation": hit.element.rotation,
                    "nextRotation": hit.element.rotation,
                    "flipX": hit.element.style.flip_x,
                    "flipY": hit.element.style.flip_y,
                    "artworkMatrix": hit.element.style.artwork_transform.map(|m| m.css()),
                })
            })
            .collect();
        if origins.is_empty() {
            return false;
        }
        let pivot = (bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.);
        let start_angle = transform::pointer_angle_degrees(pivot, world);
        self.cache.insert(
            "select-rotate-drag".into(),
            json!({
                "pivotX": pivot.0,
                "pivotY": pivot.1,
                "startAngle": start_angle,
                "angle": origins[0]["rotation"].as_f64().unwrap_or(0.),
                "origins": origins,
            }),
        );
        self.artwork_hover = Some(artwork_transform::Pointer::Rotate(rotate_corner_angle(
            corner,
        )));
        self.drag = None;
        self.reference = None;
        self.pointer = None;
        cx.notify();
        true
    }

    fn select_rotate_commands(
        &self,
        drag: &Value,
        world: (f64, f64),
        snap: bool,
    ) -> (Vec<Command>, f64) {
        let (Some(px), Some(py), Some(start_angle), Some(origins)) = (
            drag["pivotX"].as_f64(),
            drag["pivotY"].as_f64(),
            drag["startAngle"].as_f64(),
            drag["origins"].as_array(),
        ) else {
            return (vec![], 0.);
        };
        let raw_delta = transform::pointer_angle_degrees((px, py), world) - start_angle;
        let single = origins.len() == 1;
        let multi_delta = if snap {
            (raw_delta / 15.).round() * 15.
        } else {
            (raw_delta * 10.).round() / 10.
        };
        let mut pages: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
        let mut display_angle = 0.;
        for (index, origin) in origins.iter().enumerate() {
            let (Some(page), Some(size), Some(id), Some(base)) = (
                origin["page"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                origin["size"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                origin["id"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                origin["rotation"].as_f64(),
            ) else {
                continue;
            };
            let next = if single {
                transform::snapped_rotation_degrees(base, raw_delta, snap)
            } else {
                transform::snapped_rotation_degrees(base, multi_delta, false)
            };
            if index == 0 {
                display_angle = if single { next } else { multi_delta };
            }
            if (next - base).abs() > 1e-6 {
                pages.entry(page).or_default().push(ElementPatch {
                    id,
                    rotation: Some(next),
                    size_id: Some(size),
                    ..Default::default()
                });
            }
        }
        let commands = pages
            .into_iter()
            .map(|(page_id, patches)| Command::UpdateElements { page_id, patches })
            .collect();
        (commands, display_angle)
    }

    pub(super) fn select_rotate_web_draft(&self, (page, size): (Uuid, Uuid)) -> Vec<(Uuid, String)> {
        let Some(origins) = self
            .cache
            .get("select-rotate-drag")
            .and_then(|d| d["origins"].as_array())
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for origin in origins {
            let (Some(p), Some(s), Some(id), Some(rot)) = (
                origin["page"].as_str().and_then(|v| Uuid::parse_str(v).ok()),
                origin["size"].as_str().and_then(|v| Uuid::parse_str(v).ok()),
                origin["id"].as_str().and_then(|v| Uuid::parse_str(v).ok()),
                origin["nextRotation"]
                    .as_f64()
                    .or_else(|| origin["rotation"].as_f64()),
            ) else {
                continue;
            };
            if p != page || s != size {
                continue;
            }
            let flip_x = origin["flipX"].as_bool().unwrap_or(false);
            let flip_y = origin["flipY"].as_bool().unwrap_or(false);
            let mut css = format!("rotate({rot}deg)");
            if flip_x || flip_y {
                css.push_str(&format!(
                    " scale({},{})",
                    if flip_x { -1 } else { 1 },
                    if flip_y { -1 } else { 1 }
                ));
            }
            if let Some(matrix) = origin["artworkMatrix"].as_str() {
                css.push(' ');
                css.push_str(matrix);
            }
            out.push((id, css));
        }
        out
    }

    fn move_select_rotate_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(mut drag) = self.cache.get("select-rotate-drag").cloned() else {
            return false;
        };
        if !e.dragging() {
            self.cache.remove("select-rotate-drag");
            self.artwork_hover = None;
            if self.display_project.is_some() {
                self.refresh();
            }
            cx.notify();
            return true;
        }
        let world = transform::camera_world(self.camera, e.position);
        let (commands, angle) = self.select_rotate_commands(&drag, world, e.modifiers.shift);
        drag["angle"] = json!(angle);
        if let (Some(px), Some(py), Some(start_angle), Some(origins)) = (
            drag["pivotX"].as_f64(),
            drag["pivotY"].as_f64(),
            drag["startAngle"].as_f64(),
            drag["origins"].as_array_mut(),
        ) {
            let raw_delta = transform::pointer_angle_degrees((px, py), world) - start_angle;
            let single = origins.len() == 1;
            let multi_delta = if e.modifiers.shift {
                (raw_delta / 15.).round() * 15.
            } else {
                (raw_delta * 10.).round() / 10.
            };
            for origin in origins.iter_mut() {
                let base = origin["rotation"].as_f64().unwrap_or(0.);
                let next = if single {
                    transform::snapped_rotation_degrees(base, raw_delta, e.modifiers.shift)
                } else {
                    transform::snapped_rotation_degrees(base, multi_delta, false)
                };
                origin["nextRotation"] = json!(next);
            }
        }
        if let (Some(px), Some(py)) = (drag["pivotX"].as_f64(), drag["pivotY"].as_f64()) {
            let rad = (world.1 - py).atan2(world.0 - px) + 3. * std::f64::consts::FRAC_PI_4;
            self.artwork_hover = Some(artwork_transform::Pointer::Rotate(rad));
        }
        let cef_handles_all = drag["origins"].as_array().is_some_and(|origins| {
            !origins.is_empty()
                && self.cef_canvas.live_layout().is_some_and(|(page, size)| {
                    origins.iter().all(|o| {
                        o["page"].as_str().and_then(|v| Uuid::parse_str(v).ok()) == Some(page)
                            && o["size"].as_str().and_then(|v| Uuid::parse_str(v).ok())
                                == Some(size)
                    })
                })
        });
        self.cache.insert("select-rotate-drag".into(), drag);
        if cef_handles_all {
            // Live CEF applies the CSS transform overlay directly at frame rate without recompiling.
        } else if !commands.is_empty() {
            let page = geometry_command_page(&commands);
            if let Some(preview) = Self::preview_project(self.session.project(), commands) {
                let page = page.filter(|page| {
                    page_local_preview(
                        self.session.project(),
                        &preview,
                        *page,
                        self.play.is_some() || self.width_preview.is_some(),
                    )
                });
                self.show_preview(preview, page);
            }
        } else if self.display_project.is_some() {
            self.refresh();
        }
        cx.notify();
        true
    }

    fn finish_select_rotate_drag(
        &mut self,
        e: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.cache.remove("select-rotate-drag") else {
            return false;
        };
        let world = transform::camera_world(self.camera, e.position);
        let (commands, _) = self.select_rotate_commands(&drag, world, e.modifiers.shift);
        if !commands.is_empty() {
            self.commit_canvas_gesture(commands, true, window, cx);
        } else if self.display_project.is_some() {
            self.refresh();
        }
        self.update_select_rotate_hover(e.position, cx);
        cx.notify();
        true
    }

    fn render_select_rotate_badge(&self) -> Option<Div> {
        let drag = self.cache.get("select-rotate-drag")?;
        let angle = drag["angle"].as_f64()?;
        let bounds = self.selection_bounds()?;
        let [x, y, zoom] = self.camera;
        let cx_screen = x - LEFT + (bounds.x + bounds.width / 2.) * zoom;
        let top_screen = y - TOP + bounds.y * zoom - 24.;
        Some(
            div()
                .absolute()
                .left(px((cx_screen - 22.) as f32))
                .top(px(top_screen.max(4.) as f32))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(4.))
                .bg(rgb(0x1e1e1e))
                .text_color(rgb(0xffffff))
                .text_size(px(10.))
                .font_weight(FontWeight::MEDIUM)
                .child(format!("{}°", format_px_label(angle))),
        )
    }

    fn redline_target_rect(&self, selection: &[Hit], world: (f64, f64)) -> Option<Rect> {
        if let Some((hp, hid, hs)) = self.hovered_layer
            && !selection
                .iter()
                .any(|s| s.page == hp && s.element.id == hid && s.size == hs)
            && let Some(hit) = self
                .hits
                .iter()
                .find(|h| h.page == hp && h.element.id == hid && h.size == hs)
        {
            return Some(self.effective_hit_rect(hit));
        }
        let first = selection.first()?;
        if let Some(parent_id) = first.parent
            && selection
                .iter()
                .all(|h| h.page == first.page && h.size == first.size && h.parent == Some(parent_id))
            && let Some(parent) = self.hits.iter().find(|h| {
                h.page == first.page && h.size == first.size && h.element.id == parent_id
            })
        {
            return Some(self.effective_hit_rect(parent));
        }
        if let Some((_, size)) = self.boundary_at(world.0, world.1) {
            return Some(size.rect());
        }
        self.canvas_project()
            .page(first.page)
            .ok()
            .and_then(|page| page.size(first.size))
            .map(|size| size.rect())
    }

    fn render_alt_redlines(&self, window: &Window) -> Option<Div> {
        if self.tool != "select"
            || self.drag.is_some()
            || self.artwork_drag.is_some()
            || self.cache.contains_key("select-rotate-drag")
            || self.cache.contains_key("corner-radius-drag")
            || self.cache.contains_key("image-crop")
            || self.play.is_some()
            || self.modal.is_some()
            || !window.modifiers().alt
        {
            return None;
        }
        let selection = self.selection();
        if selection.is_empty() {
            return None;
        }
        let source = self.selection_bounds()?;
        let world = transform::camera_world(self.camera, window.mouse_position());
        let target = self.redline_target_rect(&selection, world)?;
        let lines = transform::redlines_between(source, target);
        if lines.is_empty() {
            return None;
        }
        let [x, y, zoom] = self.camera;
        let paint_lines = lines.clone();
        let mut layer = div().absolute().inset_0().child(
            div()
                .absolute()
                .left(px((x - LEFT + target.x * zoom) as f32))
                .top(px((y - TOP + target.y * zoom) as f32))
                .w(px((target.width * zoom) as f32))
                .h(px((target.height * zoom) as f32))
                .border_1()
                .border_color(rgba(0xff4d4f80)),
        );
        layer = layer.child(
            gpui::canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let to_win = |p: (f64, f64)| {
                        point(px((x + p.0 * zoom) as f32), px((y + p.1 * zoom) as f32))
                    };
                    for line in &paint_lines {
                        if let Some((g_from, g_to)) = line.guide {
                            let mut guide = PathBuilder::stroke(px(1.));
                            guide.move_to(to_win(g_from));
                            guide.line_to(to_win(g_to));
                            if let Ok(path) = guide.build() {
                                window.paint_path(path, rgba(0xff4d4f70));
                            }
                        }
                        let p0 = to_win(line.from);
                        let p1 = to_win(line.to);
                        let mut main = PathBuilder::stroke(px(1.));
                        main.move_to(p0);
                        main.line_to(p1);
                        if line.horizontal {
                            main.move_to(point(p0.x, p0.y - px(3.)));
                            main.line_to(point(p0.x, p0.y + px(3.)));
                            main.move_to(point(p1.x, p1.y - px(3.)));
                            main.line_to(point(p1.x, p1.y + px(3.)));
                        } else {
                            main.move_to(point(p0.x - px(3.), p0.y));
                            main.line_to(point(p0.x + px(3.), p0.y));
                            main.move_to(point(p1.x - px(3.), p1.y));
                            main.line_to(point(p1.x + px(3.), p1.y));
                        }
                        if let Ok(path) = main.build() {
                            window.paint_path(path, rgb(0xff4d4f));
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        );
        for line in &lines {
            let mx = x - LEFT + ((line.from.0 + line.to.0) / 2.) * zoom;
            let my = y - TOP + ((line.from.1 + line.to.1) / 2.) * zoom;
            let label = format_px_label(line.distance);
            let pill_w = (label.len() as f64 * 6. + 8.).max(18.);
            layer = layer.child(
                div()
                    .absolute()
                    .left(px((mx - pill_w / 2.) as f32))
                    .top(px((my - 8.) as f32))
                    .px(px(4.))
                    .py(px(1.))
                    .rounded(px(3.))
                    .bg(rgb(0xff4d4f))
                    .text_color(rgb(0xffffff))
                    .text_size(px(10.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label),
            );
        }
        Some(layer)
    }

    fn render_file_drop_ring(&self, cx: &Context<Self>) -> Option<Div> {
        if !cx.has_active_drag() {
            return None;
        }
        let target = self.cache.get("file-drop-target")?;
        let page = target["page"].as_str().and_then(|s| Uuid::parse_str(s).ok())?;
        let id = target["element"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())?;
        let size = target["size"].as_str().and_then(|s| Uuid::parse_str(s).ok())?;
        let hit = self.hit_for_target((page, id, size))?;
        let rect = self.effective_hit_rect(hit);
        let t = crate::theme::tokens(cx);
        let [x, y, zoom] = self.camera;
        Some(
            div()
                .absolute()
                .left(px((x - LEFT + rect.x * zoom) as f32))
                .top(px((y - TOP + rect.y * zoom) as f32))
                .w(px((rect.width * zoom) as f32))
                .h(px((rect.height * zoom) as f32))
                .border_2()
                .border_color(t.canvas_selection)
                .bg(t.canvas_selection_fill),
        )
    }

    fn corner_radius_drag_command(
        &self,
        drag: &Value,
        position: Point<Pixels>,
        shift: bool,
    ) -> Option<(Command, desegnos_core::CornerRadii, f64)> {
        let page = drag["page"].as_str().and_then(|s| Uuid::parse_str(s).ok())?;
        let size = drag["size"].as_str().and_then(|s| Uuid::parse_str(s).ok())?;
        let id = drag["element"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())?;
        let corner = drag["corner"]
            .as_str()
            .and_then(transform::CornerRadiusHandle::from_str)?;
        let start_x = drag["startX"].as_f64()?;
        let start_y = drag["startY"].as_f64()?;
        let rect = Rect {
            x: drag["rect"][0].as_f64()?,
            y: drag["rect"][1].as_f64()?,
            width: drag["rect"][2].as_f64()?,
            height: drag["rect"][3].as_f64()?,
        };
        let initial = desegnos_core::CornerRadii {
            top_left: drag["initial"][0].as_f64()?,
            top_right: drag["initial"][1].as_f64()?,
            bottom_right: drag["initial"][2].as_f64()?,
            bottom_left: drag["initial"][3].as_f64()?,
        };
        let (_, element) = self.session.project().element(id)?;
        let delta_world = (
            (f64::from(position.x) - start_x) / self.camera[2],
            (f64::from(position.y) - start_y) / self.camera[2],
        );
        let radii = transform::apply_corner_radius_drag(initial, rect, corner, delta_world, shift);
        let mut style = element.style.clone();
        transform::apply_radii_to_style(&mut style, radii);
        let value = corner.value(radii);
        Some((
            Command::UpdateElements {
                page_id: page,
                patches: vec![ElementPatch {
                    id,
                    style: Some(style),
                    size_id: Some(size),
                    ..Default::default()
                }],
            },
            radii,
            value,
        ))
    }

    fn move_corner_radius_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(mut drag) = self.cache.get("corner-radius-drag").cloned() else {
            return false;
        };
        if !e.dragging() {
            self.cache.remove("corner-radius-drag");
            if self.display_project.is_some() {
                self.refresh();
            }
            cx.notify();
            return true;
        }
        if let Some((cmd, _, value)) =
            self.corner_radius_drag_command(&drag, e.position, e.modifiers.shift)
        {
            drag["value"] = json!(value);
            self.cache.insert("corner-radius-drag".into(), drag);
            if let Some(preview) = Self::preview_project(self.session.project(), vec![cmd]) {
                self.show_preview(preview, None);
            }
        }
        cx.notify();
        true
    }

    fn finish_corner_radius_drag(
        &mut self,
        e: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(drag) = self.cache.remove("corner-radius-drag") else {
            return false;
        };
        let initial = desegnos_core::CornerRadii {
            top_left: drag["initial"][0].as_f64().unwrap_or(0.),
            top_right: drag["initial"][1].as_f64().unwrap_or(0.),
            bottom_right: drag["initial"][2].as_f64().unwrap_or(0.),
            bottom_left: drag["initial"][3].as_f64().unwrap_or(0.),
        };
        if let Some((cmd, radii, _)) =
            self.corner_radius_drag_command(&drag, e.position, e.modifiers.shift)
            && radii != initial
        {
            self.commit_canvas_gesture(vec![cmd], true, window, cx);
        } else if self.display_project.is_some() {
            self.refresh();
        }
        cx.notify();
        true
    }

    fn render_corner_radius_handles(&self, window: &Window, cx: &Context<Self>) -> Option<Div> {
        if self.tool != "select"
            || self.drag.is_some()
            || self.artwork_drag.is_some()
            || self.play.is_some()
            || self.modal.is_some()
            || self.request_locks_selection()
            || self.cache.contains_key("select-rotate-drag")
            || self.cache.contains_key("image-crop")
        {
            return None;
        }
        let selection = self.selection();
        let [hit] = selection.as_slice() else {
            return None;
        };
        if !hit.editable || !transform::supports_corner_radius_handles(&hit.element.kind) {
            return None;
        }
        let active_drag = self.cache.get("corner-radius-drag");
        let world_mouse = transform::camera_world(self.camera, window.mouse_position());
        let hover_zone = self
            .cache
            .get("handle-zone-hover")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || world_contains(hit.rect, world_mouse.0, world_mouse.1);
        if active_drag.is_none() && !hover_zone {
            return None;
        }
        let [x, y, zoom] = self.camera;
        let screen = Rect {
            x: x - LEFT + hit.rect.x * zoom,
            y: y - TOP + hit.rect.y * zoom,
            width: hit.rect.width * zoom,
            height: hit.rect.height * zoom,
        };
        if screen.width < transform::CORNER_RADIUS_MIN_SCREEN_SIZE
            || screen.height < transform::CORNER_RADIUS_MIN_SCREEN_SIZE
        {
            return None;
        }
        let radii = hit.element.style.effective_radii();
        let page = hit.page;
        let size = hit.size;
        let element_id = hit.element.id;
        let rect = hit.rect;
        let active_corner = active_drag
            .and_then(|d| d["corner"].as_str())
            .and_then(transform::CornerRadiusHandle::from_str);
        let mut layer = div().absolute().inset_0();
        for corner in transform::CornerRadiusHandle::ALL {
            let current_r = corner.value(radii);
            let (dot_x, dot_y) =
                transform::corner_radius_dot_screen_pos(screen, corner, current_r * zoom);
            let is_active = active_corner == Some(corner);
            let corner_key = corner.as_str();
            layer = layer.child(
                div()
                    .id(SharedString::from(format!(
                        "corner-radius-handle-{corner_key}"
                    )))
                    .absolute()
                    .left(px((dot_x - 7.) as f32))
                    .top(px((dot_y - 7.) as f32))
                    .w(px(14.))
                    .h(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::Crosshair)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, _w, cx| {
                            s.cache.insert(
                                "corner-radius-drag".into(),
                                json!({
                                    "page": page.to_string(),
                                    "size": size.to_string(),
                                    "element": element_id.to_string(),
                                    "corner": corner_key,
                                    "startX": f64::from(e.position.x),
                                    "startY": f64::from(e.position.y),
                                    "rect": [rect.x, rect.y, rect.width, rect.height],
                                    "initial": [
                                        radii.top_left,
                                        radii.top_right,
                                        radii.bottom_right,
                                        radii.bottom_left,
                                    ],
                                    "value": current_r,
                                }),
                            );
                            s.drag = None;
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .w(px(8.))
                            .h(px(8.))
                            .rounded_full()
                            .bg(if is_active {
                                crate::theme::tokens(cx).canvas_selection
                            } else {
                                rgb(0xffffff)
                            })
                            .border_1()
                            .border_color(crate::theme::tokens(cx).canvas_selection),
                    ),
            );
            if is_active && let Some(val) = active_drag.and_then(|d| d["value"].as_f64()) {
                layer = layer.child(
                    div()
                        .absolute()
                        .left(px((dot_x + 10.) as f32))
                        .top(px((dot_y - 10.).max(4.) as f32))
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(rgb(0x1e1e1e))
                        .text_color(rgb(0xffffff))
                        .text_size(px(10.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("{}px", format_px_label(val))),
                );
            }
        }
        Some(layer)
    }

    fn begin_image_crop(
        &mut self,
        target: (Uuid, Uuid, Uuid),
        rect: Rect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let css = self
            .session
            .project()
            .page(target.0)
            .ok()
            .and_then(|p| p.size(target.2))
            .and_then(|s| s.code.as_ref())
            .map(|c| c.css.as_str())
            .unwrap_or("");
        let (_, pos, _) = desegnos_core::read_image_framing_css(css, &target.1.to_string());
        let (orig_x, orig_y) = parse_focal_point(pos.as_deref());
        self.set_selected_element(target);
        self.boundary = Some((target.0, target.2));
        self.drag = None;
        self.reference = None;
        self.pointer = None;
        self.cache.insert(
            "image-crop".into(),
            json!({
                "page": target.0.to_string(),
                "size": target.2.to_string(),
                "element": target.1.to_string(),
                "origX": orig_x,
                "origY": orig_y,
                "fx": orig_x,
                "fy": orig_y,
                "dragging": false,
                "dragStartX": 0.0,
                "dragStartY": 0.0,
                "dragOrigFx": orig_x,
                "dragOrigFy": orig_y,
                "rect": [rect.x, rect.y, rect.width, rect.height],
            }),
        );
        window.focus(&self.context_handles[1]);
        cx.notify();
    }

    fn move_image_crop_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(mut crop) = self.cache.get("image-crop").cloned() else {
            return false;
        };
        if !crop["dragging"].as_bool().unwrap_or(false) {
            return false;
        }
        if !e.dragging() {
            crop["dragging"] = json!(false);
            self.cache.insert("image-crop".into(), crop);
            cx.notify();
            return true;
        }
        let (Some(page), Some(size), Some(element_id)) = (
            crop["page"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
            crop["size"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
            crop["element"]
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok()),
        ) else {
            return true;
        };
        let start_x = crop["dragStartX"].as_f64().unwrap_or(0.);
        let start_y = crop["dragStartY"].as_f64().unwrap_or(0.);
        let drag_orig_fx = crop["dragOrigFx"].as_f64().unwrap_or(50.);
        let drag_orig_fy = crop["dragOrigFy"].as_f64().unwrap_or(50.);
        let rect = Rect {
            x: crop["rect"][0].as_f64().unwrap_or(0.),
            y: crop["rect"][1].as_f64().unwrap_or(0.),
            width: crop["rect"][2].as_f64().unwrap_or(100.),
            height: crop["rect"][3].as_f64().unwrap_or(100.),
        };
        let delta_world = (
            (f64::from(e.position.x) - start_x) / self.camera[2],
            (f64::from(e.position.y) - start_y) / self.camera[2],
        );
        let (fx, fy) = pan_focal_point((drag_orig_fx, drag_orig_fy), delta_world, rect);
        crop["fx"] = json!(fx);
        crop["fy"] = json!(fy);
        self.cache.insert("image-crop".into(), crop);
        let pos = format_focal_point(fx, fy);
        let cmd = image_crop_commit_command(self.session.project(), page, size, element_id, (fx, fy));
        self.web_preview_css = Some((
            (page, size),
            desegnos_core::patch_image_framing_css(
                "",
                &element_id.to_string(),
                Some("cover"),
                Some(&pos),
                None,
            ),
        ));
        if let Some(preview) = Self::preview_project(self.session.project(), vec![cmd]) {
            self.show_preview(preview, None);
        }
        cx.notify();
        true
    }

    fn finish_image_crop_drag(&mut self, _e: &MouseUpEvent, cx: &mut Context<Self>) -> bool {
        let Some(mut crop) = self.cache.get("image-crop").cloned() else {
            return false;
        };
        if !crop["dragging"].as_bool().unwrap_or(false) {
            return false;
        }
        crop["dragging"] = json!(false);
        self.cache.insert("image-crop".into(), crop);
        cx.notify();
        true
    }

    fn commit_image_crop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(crop) = self.cache.remove("image-crop") else {
            return false;
        };
        self.web_preview_css = None;
        let orig_x = crop["origX"].as_f64().unwrap_or(50.);
        let orig_y = crop["origY"].as_f64().unwrap_or(50.);
        let fx = crop["fx"].as_f64().unwrap_or(orig_x);
        let fy = crop["fy"].as_f64().unwrap_or(orig_y);
        if ((fx - orig_x).abs() > 1e-6 || (fy - orig_y).abs() > 1e-6)
            && let (Some(page), Some(size), Some(element_id)) = (
                crop["page"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                crop["size"].as_str().and_then(|s| Uuid::parse_str(s).ok()),
                crop["element"]
                    .as_str()
                    .and_then(|s| Uuid::parse_str(s).ok()),
            )
        {
            let cmd =
                image_crop_commit_command(self.session.project(), page, size, element_id, (fx, fy));
            self.commit_canvas_gesture(vec![cmd], true, window, cx);
        } else if self.display_project.is_some() {
            self.refresh();
        }
        if self.context_handles[1].is_focused(window) {
            window.focus(&self.focus);
        }
        cx.notify();
        true
    }

    fn cancel_image_crop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.cache.remove("image-crop").is_none() {
            return false;
        }
        self.web_preview_css = None;
        if self.display_project.is_some() {
            self.refresh();
        }
        if self.context_handles[1].is_focused(window) {
            window.focus(&self.focus);
        }
        cx.notify();
        true
    }

    fn render_image_crop_overlay(&self, cx: &Context<Self>) -> Option<Div> {
        let crop = self.cache.get("image-crop")?;
        let page = crop["page"].as_str().and_then(|s| Uuid::parse_str(s).ok())?;
        let size = crop["size"].as_str().and_then(|s| Uuid::parse_str(s).ok())?;
        let element_id = crop["element"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())?;
        let rect = self
            .hit_for_target((page, element_id, size))
            .map(|h| h.rect)
            .unwrap_or(Rect {
                x: crop["rect"][0].as_f64().unwrap_or(0.),
                y: crop["rect"][1].as_f64().unwrap_or(0.),
                width: crop["rect"][2].as_f64().unwrap_or(100.),
                height: crop["rect"][3].as_f64().unwrap_or(100.),
            });
        let fx = crop["fx"].as_f64().unwrap_or(50.);
        let fy = crop["fy"].as_f64().unwrap_or(50.);
        let dragging = crop["dragging"].as_bool().unwrap_or(false);
        let [x, y, zoom] = self.camera;
        let sx = x - LEFT + rect.x * zoom;
        let sy = y - TOP + rect.y * zoom;
        let sw = (rect.width * zoom).max(1.);
        let sh = (rect.height * zoom).max(1.);

        let mut frame = div()
            .id("image-crop-overlay")
            .absolute()
            .left(px(sx as f32))
            .top(px(sy as f32))
            .w(px(sw as f32))
            .h(px(sh as f32))
            .border_2()
            .border_color(crate::theme::tokens(cx).canvas_selection)
            .track_focus(&self.context_handles[1])
            .cursor(if dragging {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                    if let Some(mut c) = s.cache.get("image-crop").cloned() {
                        let cur_fx = c["fx"].as_f64().unwrap_or(50.);
                        let cur_fy = c["fy"].as_f64().unwrap_or(50.);
                        c["dragging"] = json!(true);
                        c["dragStartX"] = json!(f64::from(e.position.x));
                        c["dragStartY"] = json!(f64::from(e.position.y));
                        c["dragOrigFx"] = json!(cur_fx);
                        c["dragOrigFy"] = json!(cur_fy);
                        s.cache.insert("image-crop".into(), c);
                    }
                    window.focus(&s.context_handles[1]);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, window, cx| {
                match e.keystroke.key.as_str() {
                    "enter" | "return" => {
                        s.commit_image_crop(window, cx);
                        cx.stop_propagation();
                    }
                    "escape" => {
                        s.cancel_image_crop(window, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }));

        for third in [1. / 3., 2. / 3.] {
            frame = frame
                .child(
                    div()
                        .absolute()
                        .left(px((sw * third) as f32))
                        .top_0()
                        .w(px(1.))
                        .h_full()
                        .bg(rgba(0xffffff66)),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px((sh * third) as f32))
                        .w_full()
                        .h(px(1.))
                        .bg(rgba(0xffffff66)),
                );
        }

        frame = frame.child(
            div()
                .absolute()
                .left(px((sw / 2. - 36.).max(4.) as f32))
                .bottom(px(6.))
                .px(px(6.))
                .py(px(2.))
                .rounded(px(4.))
                .bg(rgb(0x1e1e1e))
                .text_color(rgb(0xffffff))
                .text_size(px(10.))
                .font_weight(FontWeight::MEDIUM)
                .child(format!(
                    "{}% · {}%",
                    format_px_label(fx),
                    format_px_label(fy)
                )),
        );

        Some(div().absolute().inset_0().child(frame))
    }
}

const SELECTION_BAR_GAP: f64 = 30.;

fn should_hide_selection_bar_for_transform(
    tool: &str,
    hidden_for: &BTreeSet<(Uuid, Uuid, Uuid)>,
    current_keys: &BTreeSet<(Uuid, Uuid, Uuid)>,
) -> bool {
    tool == "transform"
        && !current_keys.is_empty()
        && hidden_for.iter().all(|key| current_keys.contains(key))
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SelectionBarLayout {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
    max_width: f64,
    compact: bool,
    wrap: bool,
}

#[allow(clippy::too_many_arguments)]
fn selection_bar_layout(
    screen: Rect,
    view_width: f64,
    view_height: f64,
    wide: bool,
    presenting: bool,
    show_rulers: bool,
    transforming: bool,
    hits_label: impl Fn(f64, f64, f64) -> bool,
) -> SelectionBarLayout {
    let full_width = 29.
        + 5.
        + 151.
        + if wide { 51. } else { 0. }
        + 5.
        + 52.
        + 27. * 4.
        + 77.
        + if wide { 9. } else { 8. }
        + 4.
        + 2.;
    let min_left = if presenting { 8. } else { 78. };
    let canvas_right = (view_width - 8.).max(min_left);
    let available_width = (canvas_right - min_left).max(80.);
    let compact = available_width < 280.;
    let compact_content_width = 29. + 151. + if wide { 51. } else { 0. } + 27. * 6. + 10.;
    let content_width = if compact {
        compact_content_width
    } else {
        full_width
    };
    let wrap = available_width < content_width;
    let bar_width = content_width.min(available_width);
    let max_left = (canvas_right - bar_width).max(min_left);
    let left = (screen.x + screen.width / 2. - bar_width / 2.).clamp(min_left, max_left);
    let rows = if wrap {
        (content_width / available_width).ceil().max(1.)
    } else {
        1.
    };
    let bar_height = rows * SELECTION_BAR_HEIGHT;
    let min_top = if show_rulers && !presenting { 28. } else { 8. };
    let gap_above = if transforming { 37. } else { SELECTION_BAR_GAP };
    let gap_below = SELECTION_BAR_GAP;
    let above = screen.y - gap_above - bar_height;
    let below_top = screen.y + screen.height + gap_below;
    let below = (transforming && below_top + bar_height <= view_height - 8.)
        || above < min_top
        || hits_label(left, above, bar_width);
    let raw_top = if below { below_top } else { above };
    let max_top = (view_height - bar_height - 8.).max(min_top);
    let top = raw_top.clamp(min_top, max_top);
    SelectionBarLayout {
        left,
        top,
        width: bar_width,
        height: bar_height,
        max_width: available_width,
        compact,
        wrap,
    }
}

pub(super) fn is_croppable_image_element(element: &Element) -> bool {
    element.kind == ElementKind::Image
        || (element.kind == ElementKind::Box && element.image.is_some())
}

pub(super) fn parse_focal_point(object_position: Option<&str>) -> (f64, f64) {
    let parse_token = |token: &str, horizontal: bool| -> Option<f64> {
        match token.to_ascii_lowercase().as_str() {
            "left" if horizontal => Some(0.0),
            "right" if horizontal => Some(100.0),
            "top" if !horizontal => Some(0.0),
            "bottom" if !horizontal => Some(100.0),
            "center" => Some(50.0),
            raw => raw
                .strip_suffix('%')
                .and_then(|n| n.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite())
                .map(|v| v.clamp(0.0, 100.0)),
        }
    };
    let Some(raw) = object_position.map(str::trim).filter(|s| !s.is_empty()) else {
        return (50.0, 50.0);
    };
    let mut parts = raw.split_whitespace();
    let first = parts.next();
    let second = parts.next();
    let fx = first.and_then(|t| parse_token(t, true)).unwrap_or(50.0);
    let fy = second
        .and_then(|t| parse_token(t, false))
        .or_else(|| first.and_then(|t| parse_token(t, false)))
        .unwrap_or(50.0);
    (fx, fy)
}

pub(super) fn pan_focal_point(
    start: (f64, f64),
    delta_world: (f64, f64),
    frame: Rect,
) -> (f64, f64) {
    let fx = (start.0 - delta_world.0 / frame.width.max(1.0) * 100.0).clamp(0.0, 100.0);
    let fy = (start.1 - delta_world.1 / frame.height.max(1.0) * 100.0).clamp(0.0, 100.0);
    ((fx * 10.0).round() / 10.0, (fy * 10.0).round() / 10.0)
}

pub(super) fn format_focal_point(fx: f64, fy: f64) -> String {
    format!("{}% {}%", format_px_label(fx), format_px_label(fy))
}

pub(super) fn image_crop_commit_command(
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
    element_id: Uuid,
    focal: (f64, f64),
) -> Command {
    let css = project
        .page(page_id)
        .ok()
        .and_then(|p| p.size(size_id))
        .and_then(|s| s.code.as_ref())
        .map(|c| c.css.as_str())
        .unwrap_or("");
    let selector_id = element_id.to_string();
    let (existing_fit, _, _) = desegnos_core::read_image_framing_css(css, &selector_id);
    let mut declarations = BTreeMap::new();
    declarations.insert(
        "object-position".into(),
        Some(format_focal_point(focal.0, focal.1)),
    );
    if existing_fit.is_none() {
        declarations.insert("object-fit".into(), Some("cover".into()));
    }
    Command::PatchLayoutCss {
        page_id,
        size_id,
        selector_id,
        breakpoint_max_width: None,
        declarations,
    }
}

fn is_descendant_hit(hits: &[Hit], candidate: &Hit, ancestor_id: Uuid) -> bool {
    let mut parent = candidate.parent;
    while let Some(pid) = parent {
        if pid == ancestor_id {
            return true;
        }
        parent = hits
            .iter()
            .find(|h| h.page == candidate.page && h.size == candidate.size && h.element.id == pid)
            .and_then(|h| h.parent);
    }
    false
}

pub(super) fn resolve_canvas_hit_target_with(
    hits: &[Hit],
    world: (f64, f64),
    browser_hit: Option<Option<(Uuid, Uuid, Uuid)>>,
    browser_hit_passive: bool,
    live_rect_for: impl Fn(&Hit) -> Option<Rect>,
) -> Option<(Uuid, Uuid, Uuid)> {
    let rect_for = |h: &Hit| live_rect_for(h).unwrap_or(h.rect);
    let hit_contains = |h: &Hit| {
        if let Some(live_rect) = live_rect_for(h) {
            world_contains(live_rect, world.0, world.1)
        } else {
            h.contains_world(world)
        }
    };
    let top_hit = hits
        .iter()
        .enumerate()
        .rev()
        .find(|(_, h)| h.editable && hit_contains(h));
    if let Some(Some(bh)) = browser_hit
        && let Some(bh_idx) = hits
            .iter()
            .position(|h| h.editable && (h.page, h.element.id, h.size) == bh)
    {
        // An explicitly selected passive (`pointer-events: none`) layer must stay
        // draggable even when a higher-layer sibling sits on top of it.
        // For all ordinary hits, a smaller higher-layer editable element (or
        // higher descendant) containing the click point takes precedence so
        // smaller higher layers are always clickable even when a larger element
        // is selected, without letting same-size invisible overlays steal hits.
        if !browser_hit_passive
            && let Some((top_idx, top)) = top_hit
            && top_idx > bh_idx
        {
            let top_live_visible = live_rect_for(top).is_some();
            let bh_rect = rect_for(&hits[bh_idx]);
            let top_rect = rect_for(top);
            let bh_area = bh_rect.width.max(0.) * bh_rect.height.max(0.);
            let top_area = top_rect.width.max(0.) * top_rect.height.max(0.);
            if top_live_visible || top_area < bh_area || is_descendant_hit(hits, top, bh.1) {
                return Some((top.page, top.element.id, top.size));
            }
        }
        return Some(bh);
    }
    top_hit.map(|(_, h)| (h.page, h.element.id, h.size))
}

#[cfg(test)]
pub(super) fn resolve_canvas_hit_target(
    hits: &[Hit],
    world: (f64, f64),
    browser_hit: Option<Option<(Uuid, Uuid, Uuid)>>,
    live_bounds: Option<&BTreeMap<Uuid, Rect>>,
) -> Option<(Uuid, Uuid, Uuid)> {
    resolve_canvas_hit_target_with(hits, world, browser_hit, false, |h| {
        live_bounds.and_then(|map| map.get(&h.element.id)).copied()
    })
}

pub(super) fn guides_locked_in(cache: &BTreeMap<String, Value>) -> bool {
    cache
        .get("guides-locked")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn context_action_label(action: &str) -> (String, String) {
    AppView::action_binding(action).unwrap_or_else(|| match action {
        "clearGuides" => ("Clear guides".to_owned(), String::new()),
        "matchWidth" => ("Match width".to_owned(), String::new()),
        "matchHeight" => ("Match height".to_owned(), String::new()),
        "copyAsCss" => ("Copy as CSS".to_owned(), String::new()),
        "copyAsSvg" => ("Copy as SVG".to_owned(), String::new()),
        "copyAsPng" => ("Copy as PNG".to_owned(), String::new()),
        _ => (action.to_owned(), String::new()),
    })
}

pub(super) fn drag_button_held(pressed_button: Option<MouseButton>, is_pan: bool) -> bool {
    if is_pan {
        matches!(
            pressed_button,
            Some(MouseButton::Left | MouseButton::Middle)
        )
    } else {
        pressed_button == Some(MouseButton::Left)
    }
}

pub(super) fn marquee_hit_keys(
    hits: &[Hit],
    drag: &Drag,
    camera: [f64; 3],
) -> Vec<(Uuid, Uuid, Uuid)> {
    if drag.dx.abs() + drag.dy.abs() <= 2. {
        return Vec::new();
    }
    let x = (f64::from(drag.start.x) + drag.dx.min(0.) - camera[0]) / camera[2];
    let y = (f64::from(drag.start.y) + drag.dy.min(0.) - camera[1]) / camera[2];
    let width = drag.dx.abs() / camera[2];
    let height = drag.dy.abs() / camera[2];
    hits.iter()
        .filter(|hit| {
            hit.editable
                && hit.rect.x < x + width
                && hit.rect.x + hit.rect.width > x
                && hit.rect.y < y + height
                && hit.rect.y + hit.rect.height > y
        })
        .map(|hit| (hit.page, hit.element.id, hit.size))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{drag_button_held, marquee_hit_keys, resolve_canvas_hit_target};
    use crate::app::{Drag, ElementHandle, Hit};
    use desegnos_core::{ElementKind, Rect, empty_element};
    use gpui::{Modifiers, MouseButton, Point, px};
    use uuid::Uuid;

    fn hit(rect: Rect, parent: Option<Uuid>, painted: bool, editable: bool, locked: bool) -> Hit {
        let mut element = empty_element(ElementKind::Box, rect);
        element.visible = painted;
        element.locked = locked;
        Hit {
            page: Uuid::nil(),
            size: Uuid::nil(),
            element: ElementHandle::owned(element),
            rect,
            parent,
            index: 0,
            painted,
            editable,
            visual: None,
        }
    }

    fn marquee_drag(start: (f32, f32), dx: f64, dy: f64) -> Drag {
        Drag {
            modifiers: Modifiers::default(),
            item: None,
            points: vec![],
            start: Point::new(px(start.0), px(start.1)),
            camera: [0., 0., 1.],
            origins: vec![],
            copies: vec![],
            references: vec![],
            toggle: None,
            toggle_item: None,
            click_select: None,
            resize: None,
            marquee: true,
            pan: false,
            zoom: false,
            dx,
            dy,
        }
    }

    #[test]
    fn off_window_button_release_is_detected_for_canvas_drags() {
        assert!(!drag_button_held(None, false));
        assert!(!drag_button_held(None, true));
        assert!(!drag_button_held(Some(MouseButton::Right), false));
        assert!(!drag_button_held(Some(MouseButton::Middle), false));
        assert!(drag_button_held(Some(MouseButton::Left), false));
        assert!(drag_button_held(Some(MouseButton::Left), true));
        assert!(drag_button_held(Some(MouseButton::Middle), true));
    }

    #[test]
    fn marquee_requires_drag_threshold_and_skips_hidden_or_locked_group_children() {
        let rect = Rect {
            x: 10.,
            y: 10.,
            width: 50.,
            height: 50.,
        };
        let visible = hit(rect, None, true, true, false);
        let hidden = hit(rect, None, false, false, false);
        let locked_group_child = hit(rect, Some(Uuid::new_v4()), true, false, false);
        let locked = hit(rect, None, true, false, true);
        let hits = vec![visible.clone(), hidden, locked_group_child, locked];

        let click = marquee_drag((20., 20.), 0., 0.);
        assert!(marquee_hit_keys(&hits, &click, [0., 0., 1.]).is_empty());

        let box_drag = marquee_drag((0., 0.), 100., 100.);
        assert_eq!(
            marquee_hit_keys(&hits, &box_drag, [0., 0., 1.]),
            vec![(visible.page, visible.element.id, visible.size)]
        );
    }

    #[test]
    fn hover_and_click_hit_testing_selects_nested_editable_child() {
        let outer = hit(
            Rect {
                x: 0.,
                y: 0.,
                width: 200.,
                height: 200.,
            },
            None,
            true,
            true,
            false,
        );
        let inner = hit(
            Rect {
                x: 40.,
                y: 40.,
                width: 60.,
                height: 30.,
            },
            Some(outer.element.id),
            true,
            true,
            false,
        );
        let hidden_child = hit(
            Rect {
                x: 40.,
                y: 40.,
                width: 60.,
                height: 30.,
            },
            Some(outer.element.id),
            false,
            false,
            false,
        );
        let hits = vec![outer.clone(), inner.clone(), hidden_child];

        let found = resolve_canvas_hit_target(&hits, (50., 50.), None, None).map(|(_, id, _)| id);
        assert_eq!(found, Some(inner.element.id));
        let higher_over_browser = resolve_canvas_hit_target(
            &hits,
            (50., 50.),
            Some(Some((outer.page, outer.element.id, outer.size))),
            None,
        )
        .map(|(_, id, _)| id);
        assert_eq!(
            higher_over_browser,
            Some(inner.element.id),
            "higher-layer smaller element must win over lower-layer larger browser_hit"
        );
        let outer_only =
            resolve_canvas_hit_target(&hits, (10., 10.), None, None).map(|(_, id, _)| id);
        assert_eq!(outer_only, Some(outer.element.id));
    }

    #[test]
    fn browser_hit_is_not_overridden_by_higher_sibling_box() {
        let parent_id = Uuid::new_v4();
        let rect = Rect {
            x: 100.,
            y: 100.,
            width: 300.,
            height: 200.,
        };
        let visible_passive = hit(rect, Some(parent_id), true, true, false);
        let invisible_sibling = hit(rect, Some(parent_id), true, true, false);
        let hits = vec![visible_passive.clone(), invisible_sibling];
        let picked = resolve_canvas_hit_target(
            &hits,
            (150., 150.),
            Some(Some((
                visible_passive.page,
                visible_passive.element.id,
                visible_passive.size,
            ))),
            None,
        )
        .map(|(_, id, _)| id);
        assert_eq!(
            picked,
            Some(visible_passive.element.id),
            "CEF DOM hit must not be replaced by a higher-indexed sibling (e.g. opacity:0 overlay)"
        );

        // DES-163: a smaller higher-layer element inside a larger element must take
        // precedence over a non-passive browser_hit on the larger element.
        let smaller_higher = hit(
            Rect {
                x: 120.,
                y: 120.,
                width: 80.,
                height: 40.,
            },
            Some(parent_id),
            true,
            true,
            false,
        );
        let hits_smaller = vec![visible_passive.clone(), smaller_higher.clone()];
        let picked_smaller = super::resolve_canvas_hit_target_with(
            &hits_smaller,
            (150., 140.),
            Some(Some((
                visible_passive.page,
                visible_passive.element.id,
                visible_passive.size,
            ))),
            false,
            |_| None,
        )
        .map(|(_, id, _)| id);
        assert_eq!(
            picked_smaller,
            Some(smaller_higher.element.id),
            "smaller higher-layer element must be clickable over a larger lower element"
        );
        // Selected passive layer stays draggable even over a smaller higher layer.
        let picked_passive = super::resolve_canvas_hit_target_with(
            &hits_smaller,
            (150., 140.),
            Some(Some((
                visible_passive.page,
                visible_passive.element.id,
                visible_passive.size,
            ))),
            true,
            |_| None,
        )
        .map(|(_, id, _)| id);
        assert_eq!(picked_passive, Some(visible_passive.element.id));
    }

    #[test]
    fn guides_locked_cache_defaults_false_and_reads_boolean() {
        let mut cache = std::collections::BTreeMap::new();
        assert!(!super::guides_locked_in(&cache));
        cache.insert("guides-locked".into(), serde_json::json!(true));
        assert!(super::guides_locked_in(&cache));
        cache.insert("guides-locked".into(), serde_json::json!(false));
        assert!(!super::guides_locked_in(&cache));
        cache.insert("guides-locked".into(), serde_json::json!("invalid"));
        assert!(!super::guides_locked_in(&cache));
    }

    #[test]
    fn authored_child_with_mismatched_live_and_model_bounds_matches_for_hover_and_click() {
        use super::resolve_canvas_hit_target;
        use crate::app::canvas_pane::CefCanvas;
        use desegnos_core::{Appearance, Project, Viewport};
        use std::collections::BTreeMap;

        let mut project = Project::new(
            "AuthoredHit".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let artboard_world = Rect {
            x: 0.,
            y: 0.,
            width: 800.,
            height: 600.,
        };
        project.pages[0].sizes[0].x = 0.;
        project.pages[0].sizes[0].y = 0.;

        let parent_rect = Rect {
            x: 0.,
            y: 0.,
            width: 240.,
            height: 240.,
        };
        let child_model_rect = Rect {
            x: 10.,
            y: 10.,
            width: 50.,
            height: 50.,
        };
        let mut parent_el = empty_element(ElementKind::Box, parent_rect);
        let child_el = empty_element(ElementKind::Box, child_model_rect);
        let parent_id = parent_el.id;
        let child_id = child_el.id;
        parent_el.children.push(child_el.clone());
        project.pages[0].sizes[0].elements.push(parent_el.clone());

        let parent_hit = Hit {
            page: page_id,
            size: size_id,
            element: ElementHandle::owned(parent_el),
            rect: parent_rect,
            parent: None,
            index: 0,
            painted: true,
            editable: true,
            visual: None,
        };
        let child_hit = Hit {
            page: page_id,
            size: size_id,
            element: ElementHandle::owned(child_el),
            rect: child_model_rect,
            parent: Some(parent_id),
            index: 0,
            painted: true,
            editable: true,
            visual: None,
        };
        let mut hits = vec![parent_hit, child_hit];
        // Live CEF DOM reports the child at (140, 140) while its model rect is still (10, 10).
        let mut cef = CefCanvas::default();
        let mut dom_bounds = BTreeMap::new();
        dom_bounds.insert(parent_id.to_string(), [0., 0., 240., 240.]);
        dom_bounds.insert(child_id.to_string(), [140., 140., 50., 50.]);
        assert!(cef.record_live_bounds(&mut hits, (page_id, size_id), artboard_world, dom_bounds));

        let mut live_bounds = BTreeMap::new();
        for id in [parent_id, child_id] {
            if let Some(rect) = cef.live_rect((page_id, size_id), id) {
                live_bounds.insert(id, rect);
            }
        }
        assert_eq!(
            live_bounds.get(&child_id),
            Some(&Rect {
                x: 140.,
                y: 140.,
                width: 50.,
                height: 50.,
            })
        );

        let child_target = (page_id, child_id, size_id);
        let parent_target = (page_id, parent_id, size_id);

        // Over the child's live CEF DOM rect (160, 160): both hover and click resolve to the child.
        let hover_live =
            resolve_canvas_hit_target(&hits, (160., 160.), None, Some(&live_bounds));
        let click_live_cef = resolve_canvas_hit_target(
            &hits,
            (160., 160.),
            Some(Some(child_target)),
            Some(&live_bounds),
        );
        let click_live_fallback =
            resolve_canvas_hit_target(&hits, (160., 160.), None, Some(&live_bounds));
        assert_eq!(hover_live, Some(child_target));
        assert_eq!(click_live_cef, Some(child_target));
        assert_eq!(click_live_fallback, Some(child_target));

        // Over the child's stale model rect (25, 25): both hover and click resolve to the parent.
        let hover_stale =
            resolve_canvas_hit_target(&hits, (25., 25.), None, Some(&live_bounds));
        let click_stale_cef = resolve_canvas_hit_target(
            &hits,
            (25., 25.),
            Some(Some(parent_target)),
            Some(&live_bounds),
        );
        assert_eq!(hover_stale, Some(parent_target));
        assert_eq!(click_stale_cef, Some(parent_target));
    }

    #[test]
    fn runtime_dom_transform_aligns_hover_click_and_outline_bounds() {
        use super::resolve_canvas_hit_target;
        use crate::app::canvas_pane::CefCanvas;
        use desegnos_core::{Appearance, Project, Viewport};
        use std::collections::BTreeMap;

        let mut project = Project::new(
            "RuntimeTransform".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let artboard_world = Rect {
            x: 100.,
            y: 50.,
            width: 800.,
            height: 600.,
        };
        project.pages[0].sizes[0].x = artboard_world.x;
        project.pages[0].sizes[0].y = artboard_world.y;

        let model_rect = Rect {
            x: artboard_world.x + 40.,
            y: artboard_world.y + 60.,
            width: 120.,
            height: 80.,
        };
        let target_el = empty_element(ElementKind::Box, Rect {
            x: 40.,
            y: 60.,
            width: 120.,
            height: 80.,
        });
        let target_id = target_el.id;
        project.pages[0].sizes[0].elements.push(target_el.clone());

        let mut hits = vec![Hit {
            page: page_id,
            size: size_id,
            element: ElementHandle::owned(target_el),
            rect: model_rect,
            parent: None,
            index: 0,
            painted: true,
            editable: true,
            visual: None,
        }];

        // Simulate runtime `target.style.transform = 'translate(280px, 240px)'`
        // reported from the live DOM in artboard-relative coordinates.
        let mut cef = CefCanvas::default();
        let mut dom_bounds = BTreeMap::new();
        dom_bounds.insert(target_id.to_string(), [40. + 280., 60. + 240., 120., 80.]);
        assert!(cef.record_live_bounds(&mut hits, (page_id, size_id), artboard_world, dom_bounds));

        let shifted_world_rect = Rect {
            x: model_rect.x + 280.,
            y: model_rect.y + 240.,
            width: 120.,
            height: 80.,
        };
        let shifted_center = (
            shifted_world_rect.x + shifted_world_rect.width / 2.,
            shifted_world_rect.y + shifted_world_rect.height / 2.,
        );
        let stale_center = (
            model_rect.x + model_rect.width / 2.,
            model_rect.y + model_rect.height / 2.,
        );

        let mut live_bounds = BTreeMap::new();
        if let Some(rect) = cef.live_rect((page_id, size_id), target_id) {
            live_bounds.insert(target_id, rect);
        }

        let expected_target = (page_id, target_id, size_id);
        assert_eq!(
            resolve_canvas_hit_target(&hits, shifted_center, None, Some(&live_bounds)),
            Some(expected_target),
            "hover at visibly moved center must hit the transformed layer"
        );
        assert_eq!(
            resolve_canvas_hit_target(
                &hits,
                shifted_center,
                Some(Some(expected_target)),
                Some(&live_bounds),
            ),
            Some(expected_target),
            "click at visibly moved center must select the transformed layer"
        );
        assert_eq!(
            resolve_canvas_hit_target(&hits, stale_center, None, Some(&live_bounds)),
            None,
            "stale model bounds must not register a hover hit"
        );

        // Both hover outline (hits[0].rect) and selection outline (effective_hit_rect)
        // must match the exact shifted live rect.
        let hover_outline_rect = hits[0].rect;
        let selection_outline_rect = cef
            .live_rect((page_id, size_id), target_id)
            .unwrap_or(hits[0].rect);
        let merged_outline_rect = live_bounds
            .get(&hits[0].element.id)
            .copied()
            .unwrap_or(hits[0].rect);
        assert_eq!(hover_outline_rect, shifted_world_rect);
        assert_eq!(selection_outline_rect, shifted_world_rect);
        assert_eq!(merged_outline_rect, shifted_world_rect);
    }

    #[test]
    fn double_click_image_crop_pans_focal_point_without_moving_outer_bounds() {
        use super::{
            image_crop_commit_command, is_croppable_image_element, pan_focal_point,
            parse_focal_point,
        };
        use desegnos_core::{Appearance, Project, Session, Viewport, read_image_framing_css};

        let mut project = Project::new(
            "ImageCrop".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.pages[0].id;
        let size_id = project.pages[0].sizes[0].id;
        let frame = Rect {
            x: 40.,
            y: 60.,
            width: 200.,
            height: 100.,
        };
        let img = empty_element(ElementKind::Image, frame);
        let img_id = img.id;
        let mut box_with_img = empty_element(ElementKind::Box, frame);
        box_with_img.image = Some(Uuid::new_v4());
        let empty_box = empty_element(ElementKind::Box, frame);

        assert!(is_croppable_image_element(&img));
        assert!(is_croppable_image_element(&box_with_img));
        assert!(!is_croppable_image_element(&empty_box));

        project = project
            .apply(
                project.revision,
                desegnos_core::Command::InsertElements {
                    page_id,
                    parent_id: None,
                    index: 0,
                    elements: vec![img],
                    picture_data_uri: Some("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=".into()),
                    size_id: Some(size_id),
                },
            )
            .unwrap();
        let mut session = Session::new(project).unwrap();

        let start_focal = parse_focal_point(None);
        assert_eq!(start_focal, (50.0, 50.0));
        let panned = pan_focal_point(start_focal, (40.0, -25.0), frame);
        assert_eq!(panned, (30.0, 75.0));

        let cmd = image_crop_commit_command(session.project(), page_id, size_id, img_id, panned);
        session.execute(session.project().revision, cmd).unwrap();

        let (_, updated) = session.project().element(img_id).unwrap();
        assert_eq!(updated.rect, frame);
        let css = session
            .project()
            .page(page_id)
            .unwrap()
            .size(size_id)
            .unwrap()
            .code
            .as_ref()
            .unwrap()
            .css
            .as_str();
        let (fit, pos, _) = read_image_framing_css(css, &img_id.to_string());
        assert_eq!(fit.as_deref(), Some("cover"));
        assert_eq!(pos.as_deref(), Some("30% 75%"));

        // Undo reverts the crop focal point in one step.
        session.undo().unwrap();
        let css_after_undo = session
            .project()
            .page(page_id)
            .unwrap()
            .size(size_id)
            .unwrap()
            .code
            .as_ref()
            .map(|c| c.css.as_str())
            .unwrap_or("");
        assert_eq!(read_image_framing_css(css_after_undo, &img_id.to_string()).1, None);
    }

    #[test]
    fn selection_bar_compacts_and_stays_within_narrow_canvas_at_760px_window() {
        use super::selection_bar_layout;

        // 760px window with Code + Properties open leaves a 200px canvas.
        let view_width = 200.;
        let view_height = 600.;
        let min_left = 78.;
        let canvas_right = view_width - 8.;
        let screen = Rect {
            x: 90.,
            y: 220.,
            width: 80.,
            height: 60.,
        };
        for wide in [false, true] {
            let layout = selection_bar_layout(
                screen,
                view_width,
                view_height,
                wide,
                false,
                false,
                false,
                |_, _, _| false,
            );
            assert!(layout.compact);
            assert!(layout.wrap);
            assert!(layout.left >= min_left);
            assert!(layout.left + layout.width <= canvas_right);
            assert!(layout.max_width <= canvas_right - min_left);
        }

        // Wide canvas keeps full single-row layout.
        let wide_layout = selection_bar_layout(
            Rect {
                x: 400.,
                y: 220.,
                width: 120.,
                height: 60.,
            },
            1200.,
            800.,
            false,
            false,
            false,
            false,
            |_, _, _| false,
        );
        assert!(!wide_layout.compact);
        assert!(!wide_layout.wrap);
    }

    #[test]
    fn selection_bar_clears_corner_rotation_zone_above_and_below() {
        use super::{SELECT_ROTATE_REACH, selection_bar_layout};

        let above_screen = Rect {
            x: 300.,
            y: 220.,
            width: 140.,
            height: 80.,
        };
        let above = selection_bar_layout(
            above_screen,
            1200.,
            800.,
            false,
            false,
            false,
            false,
            |_, _, _| false,
        );
        assert!(
            above_screen.y - (above.top + above.height) > SELECT_ROTATE_REACH,
            "bar placed above must clear the {SELECT_ROTATE_REACH}px corner rotation reach"
        );

        let near_top = Rect {
            x: 300.,
            y: 40.,
            width: 140.,
            height: 80.,
        };
        let below = selection_bar_layout(
            near_top,
            1200.,
            800.,
            false,
            false,
            false,
            false,
            |_, _, _| false,
        );
        assert!(
            below.top - (near_top.y + near_top.height) > SELECT_ROTATE_REACH,
            "bar flipped below must clear the {SELECT_ROTATE_REACH}px corner rotation reach"
        );
    }

    #[test]
    fn selection_bar_stays_hidden_in_transform_until_escape_or_deselect() {
        use std::collections::BTreeSet;
        use uuid::Uuid;
        use super::should_hide_selection_bar_for_transform;

        let a = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let b = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let hidden_for = BTreeSet::from([a, b]);

        assert!(should_hide_selection_bar_for_transform(
            "transform",
            &hidden_for,
            &BTreeSet::from([a, b]),
        ));
        // Pressing Escape switches tool back to select.
        assert!(!should_hide_selection_bar_for_transform(
            "select",
            &hidden_for,
            &BTreeSet::from([a, b]),
        ));
        // Deselecting one element or all elements reveals the toolbar again.
        assert!(!should_hide_selection_bar_for_transform(
            "transform",
            &hidden_for,
            &BTreeSet::from([a]),
        ));
        assert!(!should_hide_selection_bar_for_transform(
            "transform",
            &hidden_for,
            &BTreeSet::new(),
        ));
    }

    #[test]
    fn ruler_guides_snap_to_whole_pixels_and_10px_shift_steps_relative_to_origin() {
        use super::snap_guide_position;

        // Odd height (901px) base layout at origin 0: + Horizontal midpoint 450.5 -> 451.
        assert_eq!(snap_guide_position(0., 901. / 2., 1.), 451.);
        // Odd width (1441px) base layout at non-zero origin 120: + Vertical midpoint 120 + 720.5 -> 841 (relative 721).
        assert_eq!(snap_guide_position(120., 120. + 1441. / 2., 1.), 841.);
        // Typing 450.5 or loading a pre-existing fractional guide rounds to 451.
        assert_eq!(snap_guide_position(0., 450.5, 1.), 451.);
        assert_eq!(snap_guide_position(37., 37. + 450.5, 1.), 488.);
        // Shift-drag snaps to 10px steps relative to the ruler zero.
        assert_eq!(snap_guide_position(37., 37. + 44.6, 10.), 77.);
        assert_eq!(snap_guide_position(37., 37. + 45.1, 10.), 87.);
        // Signed zero normalizes to +0.0.
        assert!(snap_guide_position(0., -0.2, 1.).is_sign_positive());
    }

    #[test]
    fn pointer_hits_movable_selection_covers_single_multi_live_rect_and_excludes_locked() {
        use super::pointer_hits_movable_selection;

        let a = hit(Rect { x: 100., y: 100., width: 200., height: 100. }, None, true, true, false);
        let b = hit(Rect { x: 400., y: 100., width: 120., height: 80. }, None, true, true, false);
        let locked = hit(Rect { x: 100., y: 100., width: 200., height: 100. }, None, true, false, true);
        let hidden = hit(Rect { x: 100., y: 100., width: 200., height: 100. }, None, false, true, false);

        // Inside selected layer A (even when another layer covers that point).
        assert!(pointer_hits_movable_selection(&[a.clone()], (150., 150.), |_| None));
        // Outside selected layer A.
        assert!(!pointer_hits_movable_selection(&[a.clone()], (350., 150.), |_| None));
        // Multi-select: hitting either member qualifies.
        assert!(pointer_hits_movable_selection(&[a.clone(), b.clone()], (450., 140.), |_| None));
        assert!(!pointer_hits_movable_selection(&[a.clone(), b], (350., 140.), |_| None));
        // Locked or un-painted selections are never treated as movable.
        assert!(!pointer_hits_movable_selection(&[locked], (150., 150.), |_| None));
        assert!(!pointer_hits_movable_selection(&[hidden], (150., 150.), |_| None));
        // Live DOM rect overrides model rect for authored CEF layers.
        let live = Rect { x: 500., y: 500., width: 100., height: 50. };
        assert!(pointer_hits_movable_selection(&[a.clone()], (550., 525.), |_| Some(live)));
        assert!(!pointer_hits_movable_selection(&[a], (150., 150.), |_| Some(live)));
    }

    #[test]
    fn soft_grid_snap_pulls_near_grid_lines_and_allows_small_movements_between_them() {
        use super::soft_snap_to_grid;

        // 64px grid, 6px threshold: near 64 -> snaps to 64.
        assert_eq!(soft_snap_to_grid(61.0, 64.0, 0.0, 6.0), Some(64.0));
        assert_eq!(soft_snap_to_grid(69.5, 64.0, 0.0, 6.0), Some(64.0));
        // Small movement 12px away from 0 or 64 -> does NOT snap, allowing fine positioning.
        assert_eq!(soft_snap_to_grid(12.0, 64.0, 0.0, 6.0), None);
        assert_eq!(soft_snap_to_grid(32.0, 64.0, 0.0, 6.0), None);
        assert_eq!(soft_snap_to_grid(52.0, 64.0, 0.0, 6.0), None);
        // Respects non-zero origin (e.g. percent grid anchored to layout origin).
        assert_eq!(soft_snap_to_grid(118.0, 64.0, 50.0, 6.0), Some(114.0));
        assert_eq!(soft_snap_to_grid(130.0, 64.0, 50.0, 6.0), None);
        // Small 8px grid clamps threshold to < half step (3.6px) so midpoints stay free.
        assert_eq!(soft_snap_to_grid(10.0, 8.0, 0.0, 6.0), Some(8.0));
        assert_eq!(soft_snap_to_grid(12.0, 8.0, 0.0, 6.0), None);
    }

    #[test]
    fn soft_grid_span_snap_matches_left_and_right_sides_without_center_hijacking_thin_elements() {
        use super::soft_snap_span_to_grid;

        // 100px wide box on 64px grid, 6px threshold:
        // Left edge at 61 -> snaps +3 to 64.
        assert_eq!(soft_snap_span_to_grid(61.0, 100.0, 64.0, 0.0, 6.0), Some(3.0));
        // Right edge at 23 + 100 = 123 (5px from 128) -> snaps +5 so right edge hits 128.
        assert_eq!(soft_snap_span_to_grid(23.0, 100.0, 64.0, 0.0, 6.0), Some(5.0));
        // Thin 16px box straddling a grid line at x=56 (left=56, center=64, right=72):
        // neither side is within 6px of 64 -> must NOT snap its center onto 64.
        assert_eq!(soft_snap_span_to_grid(56.0, 16.0, 64.0, 0.0, 6.0), None);
        // Moving thin 16px box so its right edge is at 61 (x=45) -> snaps right edge to 64 (+3).
        assert_eq!(soft_snap_span_to_grid(45.0, 16.0, 64.0, 0.0, 6.0), Some(3.0));
        // None of left (35) or right (135) are within 6px of 0/64/128/192 -> free.
        assert_eq!(soft_snap_span_to_grid(35.0, 100.0, 64.0, 0.0, 6.0), None);
    }
}

pub(super) fn soft_snap_to_grid(value: f64, step: f64, origin: f64, tolerance: f64) -> Option<f64> {
    if !step.is_finite() || step <= 0. || !tolerance.is_finite() || tolerance <= 0. {
        return None;
    }
    let nearest = origin + ((value - origin) / step).round() * step;
    let effective_tolerance = tolerance.min(step * 0.45);
    ((nearest - value).abs() <= effective_tolerance).then_some(nearest)
}

/// Soft-snaps either outer side (start or end) of a bounding-box span to the closest grid line.
pub(super) fn soft_snap_span_to_grid(
    start: f64,
    length: f64,
    step: f64,
    origin: f64,
    tolerance: f64,
) -> Option<f64> {
    if !step.is_finite() || step <= 0. || !tolerance.is_finite() || tolerance <= 0. {
        return None;
    }
    let effective_tolerance = tolerance.min(step * 0.45);
    let mut best_dist = effective_tolerance + 1e-9;
    let mut best_adjust = None;
    for edge in [start, start + length] {
        let nearest = origin + ((edge - origin) / step).round() * step;
        let diff = nearest - edge;
        let dist = diff.abs();
        if dist <= effective_tolerance && dist < best_dist {
            best_dist = dist;
            best_adjust = Some(diff);
        }
    }
    best_adjust
}

pub(super) fn snap_guide_position(origin: f64, coordinate: f64, step: f64) -> f64 {
    let step = if step > 0. { step } else { 1. };
    let snapped = origin + ((coordinate - origin) / step).round() * step;
    if snapped == 0. { 0. } else { snapped }
}
