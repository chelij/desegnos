use super::actions::{keymap, normalized};
use super::*;
use gpui_component::{
    Colorize as _,
    color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState},
    input::{Input, InputEvent},
    tooltip::Tooltip,
};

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

const CONTEXT_ROW_HEIGHT: f32 = 28.;

fn popup_surface<D: Styled>(frame: D, radius: f32, cx: &App) -> D {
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
    all_sizes: bool,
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
            all_sizes,
            ..Default::default()
        });
        scale_children(&child.children, scale_x, scale_y, size, all_sizes, patches);
    }
}

pub(super) struct FlowDrag {
    parent: Uuid,
    bounds: Rect,
    layout: desegnos_core::ElementLayout,
    siblings: Vec<(usize, Rect)>,
}

impl AppView {
    pub(super) fn selection(&self) -> Vec<Hit> {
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
        self.hits
            .iter()
            .filter(|h| {
                if let Some(drag) = copies {
                    return drag.copies.iter().any(|copy| {
                        copy.page == h.page
                            && copy.size == h.size
                            && copy.element.id == h.element.id
                    });
                }
                self.selected == Some((h.page, h.element.id, h.size))
                    || self.additional.contains(&(h.page, h.element.id, h.size))
            })
            .cloned()
            .map(|mut h| {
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
                    }
                } else if self.drag.is_none()
                    && let Some(settled) = self
                        .drag_sprite
                        .as_ref()
                        .and_then(|s| s.settled_bounds.as_ref())
                    && let Some((_, _, _, rect)) = settled
                        .iter()
                        .find(|&&(p, id, s, _)| p == h.page && id == h.element.id && s == h.size)
                {
                    h.rect = *rect;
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
        self.down_at(e, None, window, cx);
    }

    pub(super) fn down_at(
        &mut self,
        e: &MouseDownEvent,
        browser_hit: Option<Option<(Uuid, Uuid, Uuid)>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let middle = e.button == MouseButton::Middle;
        let panel_blocks =
            self.panel == Some("settings") || (!middle && self.panel == Some("menu"));
        let overlay_blocks = middle
            && (self.palette_open || self.paste_choice.is_some() || self.choosing_file());
        if self.modal.is_some() || self.web.is_some() || panel_blocks || overlay_blocks {
            return;
        }
        if !middle
            && let Some(dropper) = self.eyedropper.take()
        {
            let world = transform::camera_world(self.camera, e.position);
            if let Some(hex) = self.sample_canvas_hex(world.0, world.1) {
                self.remember_colour(dropper.kind, &hex);
                (dropper.commit)(self, Some(hex), cx);
            }
            cx.notify();
            return;
        }
        self.context_menu = None;
        self.paste_choice = None;
        self.cache.remove("ai-float-focused");
        self.cache.remove("inline-bar-focused");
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
                "rectangle" | "text" | "ellipse" | "line" | "boundary" | "request" | "note"
            )
        {
            self.begin_item_drag(e, DragItem::Draw(self.tool));
            cx.notify();
            return;
        }
        let (wx, wy) = transform::camera_world(self.camera, e.position);
        if self.tool == "select"
            && e.button == MouseButton::Left
            && e.click_count == 2
            && let Some(hit) = self.hits.iter().rev().find(|h| {
                h.editable
                    && super::properties::is_text_kind(&h.element.kind)
                    && browser_hit.map_or_else(
                        || h.contains_world((wx, wy)),
                        |hit| hit == Some((h.page, h.element.id, h.size)),
                    )
            })
        {
            let target = (hit.page, hit.element.id, hit.size);
            self.set_selected_element(target);
            self.boundary = Some((target.0, target.2));
            self.inline_text = Some(target);
            self.fields.reset_prefix("inline-text:");
            cx.notify();
            return;
        }
        if !pan && self.tool == "transform" && self.begin_artwork_drag(e.position, cx) {
            return;
        }
        let resize = if pan || self.tool == "transform" {
            None
        } else {
            self.selection_bounds().and_then(|rect| {
                let corner = layer_handle_at(rect, (wx, wy), 7. / self.camera[2]);
                let elements = !self.selection().is_empty();
                corner.filter(|handle| layer_handle_shown(*handle, elements))
            })
        };
        if resize.is_none() && self.item_tool(e, window, cx) {
            return;
        }
        if resize.is_some() {
            self.reference = None;
            self.pointer = None;
        }
        let mut marquee = false;
        let mut toggle = None;
        if !pan && resize.is_none() {
            let target = browser_hit.unwrap_or_else(|| {
                self.hits
                    .iter()
                    .rev()
                    .find(|h| h.editable && h.contains_world((wx, wy)))
                    .map(|h| (h.page, h.element.id, h.size))
            });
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
                self.replace_selected(target);
            }
            marquee = target.is_none();
            if let Some((page, _, size)) = target {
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
        let copies = transform::copied_hits(&origins);
        let flow = if pan || resize.is_some() {
            None
        } else {
            self.flow_drag(&origins)
        };
        self.drag = Some(Drag {
            modifiers: e.modifiers,
            item: None,
            points: vec![],
            start: e.position,
            camera: self.camera,
            origins,
            copies,
            references: self.selected_references(),
            toggle,
            toggle_item: None,
            resize,
            flow,
            browser: browser_hit.is_some(),
            marquee,
            pan,
            zoom: self.hold_zoom,
            dx: 0.,
            dy: 0.,
        });
        if pan {
            self.hovered_layer = None;
        }
        cx.notify();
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
        if drag.resize.is_none()
            && !drag.modifiers.control
            && !drag.modifiers.platform
            && grid.snap
            && grid.snap_grid
            && let Some(first) = drag.origins.first()
        {
            let (gx, gy, ox, oy) = self.grid_axes(Some(first.size));
            if !locked_x {
                dx = ((first.rect.x + dx - ox) / gx).round() * gx + ox - first.rect.x;
            }
            if !locked_y {
                dy = ((first.rect.y + dy - oy) / gy).round() * gy + oy - first.rect.y;
            }
        }
        let mut guides = [None, None];
        if drag.resize.is_none()
            && !drag.modifiers.control
            && !drag.modifiers.platform
            && grid.snap
            && (grid.snap_elements || grid.snap_page || grid.snap_guides)
            && let Some(first) = drag.origins.first()
            && let Some(bounds) = transform::bounds(&drag.origins)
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
                    x_targets.extend([
                        hit.rect.x,
                        hit.rect.x + hit.rect.width / 2.,
                        hit.rect.x + hit.rect.width,
                    ]);
                    y_targets.extend([
                        hit.rect.y,
                        hit.rect.y + hit.rect.height / 2.,
                        hit.rect.y + hit.rect.height,
                    ]);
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
        if grid.snap_guides {
            for guide in &self.user_guides {
                if guide.horizontal {
                    y_targets.push(guide.position);
                } else {
                    x_targets.push(guide.position);
                }
            }
            #[cfg(target_os = "linux")]
            for &(axis, pos) in self.canvas_guides.lines(self.session.project().id) {
                if axis == 0 {
                    x_targets.push(pos);
                } else {
                    y_targets.push(pos);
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
        let keep_ratio = drag.origins.len() + drag.references.len() > 1
            || drag.modifiers.shift && drag.origins.is_empty()
            || drag.origins.first().is_some_and(|h| {
                if h.element.kind == ElementKind::Image {
                    !drag.modifiers.shift
                } else {
                    drag.modifiers.shift
                }
            });
        let mut after = super::transform::resized(before, corner, (dx, dy), keep_ratio, drag.modifiers.alt);
        let mut guides = [None, None];
        let grid = &self.session.project().grid_settings;
        if !drag.modifiers.control
            && !drag.modifiers.platform
            && grid.snap
            && let Some(first) = drag.origins.first()
        {
            if grid.snap_grid {
                let (gx, gy, ox, oy) = self.grid_axes(Some(first.size));
                if gx > 0. && corner.0 != 0 {
                    if corner.0 < 0 {
                        let right = after.x + after.width;
                        let snapped = ((after.x - ox) / gx).round() * gx + ox;
                        after.x = snapped.min(right - 1.);
                        after.width = (right - after.x).max(1.);
                    } else {
                        let snapped = ((after.x + after.width - ox) / gx).round() * gx + ox;
                        after.width = (snapped - after.x).max(1.);
                    }
                }
                if gy > 0. && corner.1 != 0 {
                    if corner.1 < 0 {
                        let bottom = after.y + after.height;
                        let snapped = ((after.y - oy) / gy).round() * gy + oy;
                        after.y = snapped.min(bottom - 1.);
                        after.height = (bottom - after.y).max(1.);
                    } else {
                        let snapped = ((after.y + after.height - oy) / gy).round() * gy + oy;
                        after.height = (snapped - after.y).max(1.);
                    }
                }
            }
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
                    best = Some((area, page.id, size.clone()));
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

    fn flow_drag(&self, origins: &[Hit]) -> Option<FlowDrag> {
        let [hit] = origins else { return None };
        let parent_id = hit.parent?;
        let parent = self.hits.iter().find(|parent| {
            parent.page == hit.page && parent.size == hit.size && parent.element.id == parent_id
        })?;
        if parent.element.layout.is_free()
            || self.session.project().element(hit.element.id).is_none()
        {
            return None;
        }
        let siblings = self
            .hits
            .iter()
            .filter(|sibling| {
                sibling.page == hit.page
                    && sibling.size == hit.size
                    && sibling.parent == Some(parent_id)
                    && sibling.painted
                    && sibling.element.id != hit.element.id
            })
            .map(|sibling| (sibling.index, sibling.rect))
            .collect();
        Some(FlowDrag {
            parent: parent_id,
            bounds: parent.rect,
            layout: parent.element.layout.clone(),
            siblings,
        })
    }

    fn flow_move(&self, drag: &Drag) -> Option<desegnos_core::ElementMove> {
        use desegnos_core::{ElementLayout, StackDirection};

        let flow = drag.flow.as_ref()?;
        if drag.modifiers.alt {
            return None;
        }
        let hit = &drag.origins[0];
        let [x, y, zoom] = drag.camera;
        let px = (f64::from(drag.start.x) + drag.dx - x) / zoom;
        let py = (f64::from(drag.start.y) + drag.dy - y) / zoom;
        if px < flow.bounds.x
            || px > flow.bounds.x + flow.bounds.width
            || py < flow.bounds.y
            || py > flow.bounds.y + flow.bounds.height
        {
            return None;
        }
        let index = flow_index(hit.index, &flow.siblings, |r| match flow.layout {
            ElementLayout::Stack {
                direction: StackDirection::Column,
                wrap: false,
                ..
            } => py < r.y + r.height / 2.,
            ElementLayout::Stack {
                direction: StackDirection::Row,
                wrap: false,
                ..
            } => px < r.x + r.width / 2.,
            _ => py < r.y || (py < r.y + r.height && px < r.x + r.width / 2.),
        });
        Some(desegnos_core::ElementMove {
            id: hit.element.id,
            to_page_id: hit.page,
            to_parent_id: Some(flow.parent),
            index,
            rect: hit.element.rect,
            size_id: Some(hit.size),
            all_sizes: self.edit_all_sizes,
        })
    }

    pub(super) fn drag_target(&self, drag: &Drag) -> Option<(Uuid, desegnos_core::PageSize)> {
        let ((dx, dy), _) = self.drag_translation(drag);
        self.dragged_target_boundary(drag, dx, dy)
    }

    fn dragged_moves(&self, drag: &Drag) -> Vec<desegnos_core::ElementMove> {
        if let Some(movement) = self.flow_move(drag) {
            return vec![movement];
        }
        let ((dx, dy), _) = self.drag_translation(drag);
        let target = self.dragged_target_boundary(drag, dx, dy);
        let mut moves = Vec::with_capacity(drag.origins.len());
        for hit in &drag.origins {
            if target.is_none() && hit.parent.is_none() {
                continue;
            }
            let page_changed = target.as_ref().is_some_and(|(page, _)| *page != hit.page);
            let page_id = target.as_ref().map_or(hit.page, |(page, _)| *page);
            let size_id = if page_changed {
                None
            } else {
                Some(target.as_ref().map_or(hit.size, |(_, size)| size.id))
            };
            let page = self.session.project().page(page_id).ok();
            let boundary = if page_changed {
                page.and_then(|page| page.sizes.first())
            } else {
                size_id.and_then(|size_id| page.and_then(|page| page.size(size_id)))
            };
            let Some(boundary) = boundary else {
                continue;
            };
            let rect = if page_changed {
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
                to_parent_id: if page_changed { None } else { hit.parent },
                index: if page_changed {
                    page.map_or(0, |page| page.elements.len())
                } else {
                    hit.index
                },
                rect,
                size_id,
                all_sizes: !page_changed
                    && self.edit_all_sizes
                    && target.as_ref().is_none_or(|(_, size)| size.id == hit.size),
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
        if let Some(movement) = self.flow_move(drag) {
            return if drag.origins[0].index == movement.index {
                vec![]
            } else {
                vec![Command::MoveElements {
                    moves: vec![movement],
                }]
            };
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
                        self.edit_all_sizes,
                        patches,
                    );
                }
            } else {
                rect.x += dx;
                rect.y += dy;
            }
            let patch = super::transform::resized_layer(hit, rect, self.edit_all_sizes);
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

    fn track_hover(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (left, top, right, bottom) = self.canvas_bounds.get();
        let (mx, my) = (f64::from(position.x), f64::from(position.y));
        let hovered = if self.play.is_some() || mx < left || mx > right || my < top || my > bottom {
            None
        } else {
            let (wx, wy) = transform::camera_world_xy(self.camera, mx, my);
            self.hits
                .iter()
                .rev()
                .find(|h| {
                    h.parent.is_none() && h.painted && h.contains_world((wx, wy))
                })
                .map(|h| (h.page, h.element.id, h.size))
        };
        if hovered != self.hovered_layer {
            self.hovered_layer = hovered;
            cx.notify();
        }
    }

    pub(super) fn start_guide(&mut self, position: Point<Pixels>, horizontal: bool) {
        let (x, y) = transform::camera_world(self.camera, position);
        let id = Uuid::new_v4();
        self.user_guides.push(UserGuide {
            id,
            horizontal,
            position: (if horizontal { y } else { x }).round(),
        });
        self.guide_drag[usize::from(horizontal)] = Some(id);
    }

    pub(super) fn grab_guide(&mut self, id: Uuid, horizontal: bool, click_count: usize) {
        if click_count >= 2 {
            self.user_guides.retain(|guide| guide.id != id);
            self.guide_drag[usize::from(horizontal)] = None;
        } else {
            self.guide_drag[usize::from(horizontal)] = Some(id);
        }
    }

    fn move_guides(&mut self, position: Point<Pixels>, snap: bool) {
        let (x, y) = transform::camera_world(self.camera, position);
        let step = if snap { 10. } else { 1. };
        for guide in &mut self.user_guides {
            let axis = usize::from(guide.horizontal);
            if self.guide_drag[axis] == Some(guide.id) {
                guide.position = ([x, y][axis] / step).round() * step;
            }
        }
    }

    pub(super) fn movement(
        &mut self,
        e: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(target_os = "linux")]
        if self.canvas_guides.active()
            && self.guide_input(&PlatformInput::MouseMove(e.clone()), window, cx)
        {
            return;
        }
        if self.move_artwork_drag(e.position, e.modifiers.shift, cx) {
            return;
        }
        if self.guide_drag.iter().any(Option::is_some) {
            self.move_guides(e.position, e.modifiers.shift);
            cx.notify();
            return;
        }
        if self.eyedropper.is_some() {
            let world = transform::camera_world(self.camera, e.position);
            let hex = self.sample_canvas_hex(world.0, world.1);
            if let Some(dropper) = &mut self.eyedropper {
                dropper.cursor = Some(e.position);
                dropper.hex = hex;
            }
            cx.notify();
            return;
        }
        if let Some(drag) = self.cache.get("ai-card-drag").cloned()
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
            self.reference_preview_position = Some(e.position);
            self.queue_drag_preview(window, cx);
            return;
        }
        if self.tool == "request" && !self.polygon_points.is_empty() {
            self.request_cursor = Some(transform::request_point(self.camera, e.position));
            cx.notify();
        }
        let Some(drag) = &mut self.drag else { return };
        drag.modifiers = e.modifiers;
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
            #[cfg(target_os = "linux")]
            if self.display_project.is_none()
                && self.canvas_web.can_preview(self.drag.as_ref().unwrap())
            {
                cx.notify();
                return;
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
        let resolved = desegnos_core::resolve_for_size(project, page, size_id);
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
            if let Some(p) = backdrop.pages.iter_mut().find(|p| p.id == page_id) {
                for elem in &mut p.elements {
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
            origin_bounds,
            padded_bounds: world_padded,
            image: None,
            alt,
            settled_rect: None,
            settled_bounds: None,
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
        #[cfg(target_os = "linux")]
        if self.canvas_guides.active()
            && self.guide_input(&PlatformInput::MouseUp(e.clone()), window, cx)
        {
            return;
        }
        if e.button == MouseButton::Left && self.finish_artwork_drag(e.position, e.modifiers.shift, cx) {
            return;
        }
        if e.button == MouseButton::Left && self.guide_drag.iter().any(Option::is_some) {
            let [vertical, horizontal] = std::mem::take(&mut self.guide_drag);
            let ruler = f64::from(view::RULER);
            self.user_guides.retain(|guide| {
                (Some(guide.id) != vertical || f64::from(e.position.x) >= LEFT + ruler)
                    && (Some(guide.id) != horizontal || f64::from(e.position.y) >= TOP + ruler)
            });
            cx.notify();
            return;
        }
        if let Some(drag) = self.cache.remove("ai-card-drag") {
            self.finish_request_draft_drag(&drag, cx);
            cx.notify();
            return;
        }
        if self.reference_resize.is_some() {
            self.finish_reference_resize(e.position, cx);
            return;
        }
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        drag.dx = f64::from(e.position.x - drag.start.x);
        drag.dy = f64::from(e.position.y - drag.start.y);
        drag.modifiers = e.modifiers;
        if let Some(sprite) = self.drag_sprite.as_ref() {
            if sprite.image.is_some() && drag.dx.abs() + drag.dy.abs() > 2. {
                let ((dx, dy), _) = self.drag_translation(&drag);
                let (final_rect, settled_bounds) = if let Some(corner) = drag.resize {
                    let (after, _) =
                        self.drag_resize_rect(&drag, sprite.origin_bounds, corner, dx, dy);
                    let sx = after.width / sprite.origin_bounds.width.max(1.);
                    let sy = after.height / sprite.origin_bounds.height.max(1.);
                    let rect = Rect {
                        x: after.x + (sprite.padded_bounds.x - sprite.origin_bounds.x) * sx,
                        y: after.y + (sprite.padded_bounds.y - sprite.origin_bounds.y) * sy,
                        width: (sprite.padded_bounds.width * sx).max(1.),
                        height: (sprite.padded_bounds.height * sy).max(1.),
                    };
                    let bounds = drag
                        .origins
                        .iter()
                        .map(|o| {
                            (
                                o.page,
                                o.element.id,
                                o.size,
                                Rect {
                                    x: after.x + (o.rect.x - sprite.origin_bounds.x) * sx,
                                    y: after.y + (o.rect.y - sprite.origin_bounds.y) * sy,
                                    width: (o.rect.width * sx).max(1.),
                                    height: (o.rect.height * sy).max(1.),
                                },
                            )
                        })
                        .collect();
                    (rect, bounds)
                } else {
                    let rect = Rect {
                        x: sprite.padded_bounds.x + dx,
                        y: sprite.padded_bounds.y + dy,
                        width: sprite.padded_bounds.width,
                        height: sprite.padded_bounds.height,
                    };
                    let bounds = drag
                        .origins
                        .iter()
                        .map(|o| {
                            (
                                o.page,
                                o.element.id,
                                o.size,
                                Rect {
                                    x: o.rect.x + dx,
                                    y: o.rect.y + dy,
                                    width: o.rect.width,
                                    height: o.rect.height,
                                },
                            )
                        })
                        .collect();
                    (rect, bounds)
                };
                if let Some(sprite) = self.drag_sprite.as_mut() {
                    sprite.settled_rect = Some(final_rect);
                    sprite.settled_bounds = Some(settled_bounds);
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
            let x = (f64::from(drag.start.x) + drag.dx.min(0.) - self.camera[0]) / self.camera[2];
            let y = (f64::from(drag.start.y) + drag.dy.min(0.) - self.camera[1]) / self.camera[2];
            let width = drag.dx.abs() / self.camera[2];
            let height = drag.dy.abs() / self.camera[2];
            for hit in &self.hits {
                if !hit.element.locked
                    && hit.rect.x < x + width
                    && hit.rect.x + hit.rect.width > x
                    && hit.rect.y < y + height
                    && hit.rect.y + hit.rect.height > y
                {
                    self.additional.insert((hit.page, hit.element.id, hit.size));
                }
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
            if let [command] = commands.as_slice()
                && !self.native_busy
                && self.native_queue.is_empty()
                && let Some(page) = command.geometry_page()
                && (self.display_project.is_none() || self.drag_preview_page == Some(page))
                && let Some(preview) = Self::preview_project(self.session.project(), vec![command.clone()])
                && page_local_preview(
                    self.session.project(),
                    &preview,
                    page,
                    self.play.is_some() || self.width_preview.is_some(),
                )
            {
                self.show_preview(preview, Some(page));
                self.released_geometry_preview = Some(page);
            }
            if drag.resize.is_some() || commands.len() > 1 {
                if !self.execute_edit_commands(commands, cx) && self.released_geometry_preview.is_some() {
                    self.refresh();
                }
            } else {
                for command in commands {
                    self.execute(command, cx);
                }
            }
        } else if let Some(item) = drag.toggle_item {
            self.select_item(item, true);
        } else if let Some(target) = drag.toggle {
            if self.selected == Some(target) {
                self.selected = self.additional.pop_first();
            } else {
                self.additional.remove(&target);
            }
        }
        if self.display_project.is_some() && self.released_geometry_preview.is_none() {
            self.refresh();
        }
        if drag.pan {
            self.track_hover(e.position, cx);
        }
        cx.notify();
    }
}

fn flow_index(original: usize, siblings: &[(usize, Rect)], before: impl Fn(Rect) -> bool) -> usize {
    let mut end = original;
    for &(index, rect) in siblings {
        let index = index - usize::from(index > original);
        if before(rect) {
            return index;
        }
        end = index + 1;
    }
    end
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

fn layer_handle_at(rect: Rect, point: (f64, f64), tolerance: f64) -> Option<(i8, i8)> {
    LAYER_CORNERS.into_iter().find(|corner| {
        let (x, y) = handle_point(rect, *corner);
        (point.0 - x).abs() < tolerance && (point.1 - y).abs() < tolerance
    })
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
    fn set_selection_fill(&mut self, value: &str, cx: &mut Context<Self>) {
        let mut pages: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
        for hit in self.selection() {
            let mut style = hit.element.style.clone();
            style.fill = Some(value.to_owned());
            style.references.fill = None;
            pages.entry(hit.page).or_default().push(ElementPatch {
                id: hit.element.id,
                style: Some(style),
                size_id: Some(hit.size),
                all_sizes: self.edit_all_sizes,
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
    fn colour(value: &str) -> Option<Hsla> {
        desegnos_core::Rgba::parse(value).map(|c| {
            rgba(
                (u32::from(c.r) << 24)
                    | (u32::from(c.g) << 16)
                    | (u32::from(c.b) << 8)
                    | (c.a * 255.).round() as u32,
            )
            .into()
        })
    }

    fn resize_cursor((x, y): (i8, i8)) -> gpui::CursorStyle {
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
        let mut chrome = div().absolute().inset_0();
        if let Some(bounds) = self.selection_bounds() {
            let screen = Rect {
                x: x - LEFT + bounds.x * zoom,
                y: y - TOP + bounds.y * zoom,
                width: bounds.width * zoom,
                height: bounds.height * zoom,
            };
            chrome = chrome.child(
                div()
                    .absolute()
                    .left(px(screen.x as f32))
                    .top(px(screen.y as f32))
                    .w(px(screen.width as f32))
                    .h(px(screen.height as f32))
                    .border_1()
                    .border_color(rgb(0x0d99ff)),
            );
            let edges = !self.selection().is_empty();
            for (index, corner) in LAYER_CORNERS.into_iter().enumerate() {
                if !layer_handle_shown(corner, edges) {
                    continue;
                }
                let handle = self.layer_handles[index].clone();
                let focused = handle.is_focused(window);
                let (hx, hy) = handle_point(screen, corner);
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
                            d.rounded(px(2.)).border_1().border_color(rgb(0x0d99ff))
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
                                .border_color(rgb(0x0d99ff))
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
                            rgb(0x0d99ff)
                        } else {
                            crate::theme::tokens(cx).annotation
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
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
        actions: &[(&str, &[(f64, f64, f64, f64)])],
        text: Hsla,
        cx: &Context<Self>,
    ) -> Div {
        let mut row = div()
            .flex_none()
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

    pub(super) fn render_selection_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let transforming = self.tool == "transform";
        if (self.tool != "select" && !transforming)
            || self.artwork_drag.is_some()
            || self.open_element_request.is_some()
            || self.request_draft.is_some()
            || self.drag.is_some()
            || self.play.is_some()
            || self.inline_text.is_some()
            || self.web.is_some()
            || self.modal.is_some()
            || self.selection().is_empty()
        {
            return div().into_any_element();
        }
        let Some(bounds) = self.selection_bounds() else {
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
        let width = 29.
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
        let half = 250_f64.min(0_f64.max(view_width / 2. - 8.));
        let centre = (screen.x + screen.width / 2.)
            .max(half)
            .min((view_width - half).max(half));
        let left = centre - width / 2.;
        let above = screen.y - if transforming { 37. } else { 8. } - SELECTION_BAR_HEIGHT;
        let below = (transforming && screen.y + screen.height + 12. + SELECTION_BAR_HEIGHT <= view_height)
            || screen.y < 52. || self.selection_bar_hits_label(left, above, width);
        let top = if below {
            screen.y + screen.height + if transforming { 12. } else { 8. }
        } else {
            above
        };
        // A native child is above the GPUI scene. Keep the selection toolbar out of its
        // rectangle when it would otherwise be clipped through the middle of its controls.
        #[cfg(target_os = "linux")]
        let top = if let Some([pane_x, pane_y, pane_width, pane_height]) =
            self.canvas_web.visible_bounds()
        {
            let y = f64::from(pane_y) - TOP;
            let bottom = y + f64::from(pane_height);
            let left_edge = f64::from(pane_x) - LEFT;
            let right_edge = left_edge + f64::from(pane_width);
            if top + SELECTION_BAR_HEIGHT > y
                && top < bottom
                && left < right_edge
                && left + width > left_edge
            {
                if y >= SELECTION_BAR_HEIGHT + BOUNDARY_LABEL_HEIGHT + 8. {
                    y - BOUNDARY_LABEL_HEIGHT - 8. - SELECTION_BAR_HEIGHT
                } else if bottom + 8. + SELECTION_BAR_HEIGHT <= self.canvas_view(window).1 {
                    bottom + 8.
                } else {
                    return div().into_any_element();
                }
            } else {
                top
            }
        } else {
            top
        };
        let text: Hsla = crate::theme::tokens(cx).text.into();
        let fill = self.selection_fill();
        let picker = match &self.fill_picker {
            Some(state) => state.clone(),
            None => {
                let state = cx.new(|cx| ColorPickerState::new(window, cx));
                cx.subscribe_in(&state, window, |s, _, event: &ColorPickerEvent, _, cx| {
                    if let ColorPickerEvent::Change(Some(color)) = event {
                        let value = color.to_hex();
                        s.set_selection_fill(&value, cx);
                    }
                })
                .detach();
                self.fill_picker = Some(state.clone());
                state
            }
        };
        let empty = fill.trim().is_empty();
        let desired: Option<Hsla> = if empty {
            let mut unset: Hsla = rgb(0xffffff).into();
            unset.a = 0.;
            Some(unset)
        } else {
            Self::colour(&fill)
        };
        let shown = picker.read(cx).value();
        if let Some(desired) = desired
            && shown.is_none_or(|shown| !shown.to_hex().eq_ignore_ascii_case(&desired.to_hex()))
        {
            picker.update(cx, |state, cx| state.set_value(desired, window, cx));
        }
        let frame = div()
            .id("selection-bar")
            .absolute()
            .left(px(left as f32))
            .top(px(top as f32))
            .h(px(SELECTION_BAR_HEIGHT as f32))
            .flex()
            .items_center()
            .gap(px(1.))
            .p(px(2.));
        let mut bar = popup_surface(frame, crate::theme::RADIUS_XL, cx)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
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
                if empty {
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
                swatch
                    .child(
                        ColorPicker::new(&picker).with_size(gpui_component::Size::Size(px(21.))),
                    )
                    .tooltip(bar_tooltip("Fill colour".into()))
            })
            .child(self.divider(cx));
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
                cx,
            ));
        }
        bar = bar.child(self.divider(cx));
        bar = bar.child(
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
            .tooltip(bar_tooltip(Self::label_of("askAI"))),
        );
        let tokens = crate::theme::tokens(cx);
        let button = self.bar_button(
            "selection-transform".into(), Some(76.), true,
            div().flex().items_center().gap_1()
                .child(icon("tool-transform", 14., tokens.text)).child("Transform"),
            |s, _, cx| { s.toggle_artwork_tool(); cx.notify(); },
            cx,
        ).tooltip(bar_tooltip("Transform · Q".into()));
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
        let keep_ratio = selection.len() > 1
            || selection
                .iter()
                .any(|hit| hit.element.kind == ElementKind::Image);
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
            let patch = super::transform::resized_layer(hit, rect, self.edit_all_sizes);
            patches.push(patch);
            if hit.element.kind == ElementKind::Group {
                scale_children(
                    &hit.element.children,
                    scale_x,
                    scale_y,
                    hit.size,
                    false,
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
        if !grid.snap || !grid.snap_grid {
            return point;
        }
        let (step_x, step_y, origin_x, origin_y) = self.grid_axes(size);
        let snap = |value: f64, step: f64, origin: f64| {
            if step <= 0. {
                value
            } else {
                origin + ((value - origin) / step).round() * step
            }
        };
        (
            snap(point.0, step_x, origin_x),
            snap(point.1, step_y, origin_y),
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
        cx: &mut Context<Self>,
    ) {
        self.reference_preview_position = None;
        let Some((item, hx, hy)) = self.reference_resize.take() else {
            return;
        };
        let point = transform::camera_world(self.camera, position);
        let point = self.snap_point(point, None);
        let rect = corner_resized(item.rect, (hx, hy), point);
        self.execute(
            Command::UpdateReferenceItem {
                item_id: item.id,
                rect: Some(rect),
                text: None,
                url: None,
                title: None,
                color: None,
            },
            cx,
        );
        if self.display_project.is_some() {
            self.refresh();
        }
        cx.notify();
    }

    fn duplicate_focused_boundary(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((page_id, _)) = self.boundary else {
            return false;
        };
        let Ok(page) = self.session.project().page(page_id) else {
            return false;
        };
        let Some(base) = page.sizes.first().cloned() else {
            return false;
        };
        let right = page
            .sizes
            .iter()
            .map(|size| size.x + size.width as f64)
            .fold(f64::NEG_INFINITY, f64::max);
        let size = desegnos_core::PageSize {
            id: Uuid::new_v4(),
            x: right + 160.,
            y: base.y,
            ..base
        };
        let (moves, reference) =
            super::boundary_layout::place(self.session.project(), Uuid::nil(), &size);
        let name = format!("Page {}", self.session.project().pages.len() + 1);
        self.execute(
            Command::AddCanvasPage {
                name,
                path: format!("/page-{}", &Uuid::new_v4().simple().to_string()[..8]),
                size,
                moves,
                reference,
            },
            cx,
        );
        true
    }
    fn point_on_handle(&self, position: Point<Pixels>) -> bool {
        let [x, y, zoom] = self.camera;
        let px = f64::from(position.x) - LEFT;
        let py = f64::from(position.y) - TOP;
        let mut boxes = vec![];
        if let Some(bounds) = self.selection_bounds() {
            let screen = Rect {
                x: x - LEFT + bounds.x * zoom,
                y: y - TOP + bounds.y * zoom,
                width: bounds.width * zoom,
                height: bounds.height * zoom,
            };
            let edges = !self.selection().is_empty();
            for corner in LAYER_CORNERS {
                if !layer_handle_shown(corner, edges) {
                    continue;
                }
                let (hx, hy) = handle_point(screen, corner);
                boxes.push((hx, hy, 6.));
            }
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
            || self.presenting()
        {
            return;
        }
        window.focus(&self.focus);
        let (x, y) = transform::camera_world(self.camera, e.position);
        if let Some(bounds) = self.selection_bounds() {
            let edge = 10. / self.camera[2];
            if x >= bounds.x - edge
                && y >= bounds.y - edge
                && x <= bounds.x + bounds.width + edge
                && y <= bounds.y + bounds.height + edge
            {
                self.open_context_menu(e.position, window);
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
        self.open_context_menu(e.position, window);
        cx.stop_propagation();
        cx.notify();
    }

    fn open_context_menu(&mut self, position: Point<Pixels>, window: &mut Window) {
        self.context_menu = Some(position);
        self.context_search = (String::new(), None);
        if let Some(index) = self
            .context_entries()
            .iter()
            .position(|(_, enabled)| *enabled)
        {
            window.focus(&self.context_handles[index]);
        }
    }

    fn context_entries(&self) -> [(&'static str, bool); 11] {
        let selection = self.selection();
        let copyable = !selection.is_empty()
            || self.reference.is_some()
            || self
                .selected_items
                .iter()
                .any(|item| !matches!(item, CanvasItem::Pointer(_)));
        let same_page =
            !selection.is_empty() && selection.iter().all(|hit| hit.page == selection[0].page);
        let ungroup = self.ungroup_target().is_some();
        let focused_boundary = self.boundary.is_some();
        [
            ("cut", copyable),
            ("copy", copyable),
            ("paste", true),
            ("duplicate", copyable || focused_boundary),
            ("delete", copyable || focused_boundary),
            ("group", same_page && selection.len() >= 2),
            ("ungroup", ungroup),
            ("forward", !selection.is_empty()),
            ("backward", !selection.is_empty()),
            ("renameLayer", selection.len() == 1),
            ("selectAll", true),
        ]
    }

    fn context_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.context_entries();
        let Some((enabled, current)) = Self::menu_enabled(
            entries.len(),
            |index| entries[index].1,
            |index| self.context_handles[index].is_focused(window),
        ) else {
            return;
        };
        let key = normalized(e.keystroke.key.as_str());
        let key = key.as_str();
        if matches!(key, "escape" | "tab") {
            self.context_menu = None;
            window.focus(&self.focus);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if let Some(next) = Self::menu_move(enabled.len(), Some(current), key) {
            window.focus(&self.context_handles[enabled[next]]);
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
                let (label, _) = Self::action_binding(action)
                    .unwrap_or_else(|| (action.to_owned(), String::new()));
                label.to_lowercase().starts_with(typed.as_str())
            });
        if let Some(index) = found {
            window.focus(&self.context_handles[index]);
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(super) fn context_menu_bounds(&self, window: &Window) -> Option<Bounds<Pixels>> {
        let position = self.context_menu?;
        let viewport = window.viewport_size();
        let width = px(220.);
        let rows = self.context_handles.len() as f32;
        let height = px(rows * CONTEXT_ROW_HEIGHT + (rows - 1.) + 10.);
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
        let mut menu = popup_surface(frame, crate::theme::RADIUS_LG, cx)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(Self::context_key));
        for (index, (action, enabled)) in items.into_iter().enumerate() {
            let label =
                Self::action_binding(action).unwrap_or_else(|| (action.to_owned(), String::new()));
            let focused = self.context_handles[index].is_focused(window);
            let name = action.to_owned();
            let mut row = div()
                .id(SharedString::from(format!("context-menu-{action}")))
                .h(px(CONTEXT_ROW_HEIGHT))
                .w_full()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .rounded(px(crate::theme::RADIUS_SM))
                .text_size(px(crate::theme::TEXT_SM))
                .text_color(crate::theme::tokens(cx).text)
                .child(div().w(px(16.)).flex_none())
                .child(div().flex_1().min_w(px(0.)).child(label.0))
                .child(
                    div()
                        .text_size(px(crate::theme::TEXT_XS))
                        .text_color(crate::theme::tokens(cx).muted)
                        .child(label.1),
                );
            if enabled {
                row = row
                    .cursor_pointer()
                    .track_focus(&self.context_handles[index])
                    .when(focused, |d| d.bg(crate::theme::tokens(cx).selected))
                    .hover(|d| d.bg(crate::theme::tokens(cx).selected))
                    .active(|d| d.bg(crate::theme::tokens(cx).accent_tint))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.context_menu = None;
                        w.focus(&s.focus);
                        let nothing_else_selected = s.selection().is_empty()
                            && s.reference.is_none()
                            && s.selected_items.is_empty();
                        if name == "duplicate" && nothing_else_selected {
                            s.duplicate_focused_boundary(cx);
                        } else {
                            s.perform(&name, "", w, cx);
                        }
                        cx.notify();
                    }));
            } else {
                row = row.opacity(0.4);
            }
            menu = menu.child(row);
        }
        Some(self.occlude_canvas(menu).into_any_element())
    }
}
