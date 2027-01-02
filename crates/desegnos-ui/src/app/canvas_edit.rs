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

fn artwork_leaves_boundaries(origins: &[Rect], boundaries: &[Rect], dx: f64, dy: f64) -> bool {
    let overlaps = |rect| boundaries.iter().any(|&boundary| overlap_area(rect, boundary) > 0.);
    origins.iter().any(|&rect| overlaps(rect))
        && origins.iter().all(|&rect| !overlaps(Rect {
            x: rect.x + dx,
            y: rect.y + dy,
            ..rect
        }))
}

#[derive(Default)]
struct CopyInsertion {
    index: usize,
    elements: Vec<Element>,
}

type IconSegment = (f64, f64, f64, f64);


#[derive(Clone, Debug)]
pub(super) struct CanvasMenu {
    position: Point<Pixels>,
    pub(super) artwork: bool,
    pub(super) stack: Option<LayerStackMenu>,
}

#[derive(Clone, Debug)]
pub(super) struct LayerStackMenu {
    generation: Uuid,
    pub(super) artboard: (Uuid, Uuid),
    pub(super) world: (f64, f64),
    pub(super) project: Uuid,
    pub(super) revision: u64,
    pub(super) epoch: u64,
    pub(super) request: Option<u64>,
    pub(super) loading: bool,
    pub(super) failed: bool,
    pub(super) candidates: Vec<(Uuid, Uuid, Uuid)>,
    pub(super) cursor: Option<usize>,
    scroll: gpui::ScrollHandle,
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
type SelectionDestinations = BTreeMap<Uuid, (Uuid, Uuid)>;
type SelectionBeforeMove = (Option<SelectionTarget>, BTreeSet<SelectionTarget>, Option<(Uuid, Uuid)>);

fn selection_after_move(before: &SelectionBeforeMove, destinations: &SelectionDestinations) -> SelectionBeforeMove {
    let map = |(page, element, size): SelectionTarget| destinations.get(&element)
        .map_or((page, element, size), |&(next_page, next_size)| (next_page, element, next_size));
    let primary = before.0.map(map);
    let additional = before.1.iter().copied().map(map).collect();
    let boundary = if primary == before.0 { before.2 } else {
        primary.map(|(page, _, size)| (page, size))
    };
    (primary,additional,boundary)
}

pub(super) struct ReleasedSelection {
    pub(super) token: Uuid,
    primary: Option<SelectionTarget>,
    additional: BTreeSet<SelectionTarget>,
    before_move: Option<SelectionBeforeMove>,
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
                let forest = Arc::new(desegnos_core::editor_layout_elements(project, page, size.id));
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
            before_move: None,
            hits,
            references: project.reference.iter()
                .filter(|item| app.reference_selected(item.id))
                .map(|item| (item.id, item.rect))
                .collect(),
        }
    }

    pub(super) fn restore_failed_move(self, app: &mut AppView) {
        if let Some((primary, additional, boundary)) = self.before_move
            && app.selected == self.primary && app.additional == self.additional
        {
            let expected_boundary = self.primary.map(|(page, _, size)| (page, size));
            app.selected = primary;
            app.additional = additional;
            if app.boundary == expected_boundary {
                app.boundary = boundary;
            }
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
        if self.input_router.canvas_drag().is_none()
            && let Some(released) = &self.released_selection
            && self.selected == released.primary
            && self.additional == released.additional
        {
            return released.hits.iter().cloned().map(|mut hit| {
                hit.editable &= !self.request_locks_layer(hit.page, hit.size, hit.element.id);
                hit
            }).collect();
        }
        let copies = self.input_router.canvas_drag().filter(|d| {
            d.modifiers.alt
                && d.resize.is_none()
                && !d.pan
                && !d.origins.is_empty()
                && matches!(d.item, None | Some(DragItem::Reference(_)))
                && d.dx.abs() + d.dy.abs() > 2.
        });
        let live_drag = self.input_router.canvas_drag().filter(|d| {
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
                if self.has_logical_group_resize(d) {
                    return self.logical_group_resize(d, dx, dy).map(|plan| (plan.before, plan.after));
                }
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
            if let (Some((plan, origins, _)), Some(origin)) = (
                self.active_document_drag_copy(drag, self.drag_translation(drag).0),
                drag.origins.first(),
            ) {
                let ((dx, dy), _) = self.drag_translation(drag);
                let mut moved_hits: Vec<Hit> = Vec::new();
                for &(source_id, copy_id) in plan.motion_pairs() {
                    let hit_opt = self
                        .hit_index
                        .get(&(origin.page, copy_id, origin.size))
                        .or_else(|| self.hit_index.get(&(origin.page, source_id, origin.size)))
                        .and_then(|&idx| self.hits.get(idx))
                        .cloned();
                    if let Some(mut h) = hit_opt {
                        h.editable &= !self.request_locks_layer(h.page, h.size, h.element.id);
                        if let Some(&(_, quad)) = origins.iter().find(|&&(cid, _)| cid == copy_id) {
                            h.rect = quad.translated(dx, dy).aabb();
                        } else {
                            let base = self.effective_hit_rect(&h);
                            h.rect = Rect {
                                x: base.x + dx,
                                y: base.y + dy,
                                ..base
                            };
                        }
                        moved_hits.push(h);
                    }
                }
                if !moved_hits.is_empty() {
                    return moved_hits;
                }
                plan.roots().iter().filter_map(|&id| {
                    self.hit_index.get(&(origin.page, id, origin.size)).copied()
                }).collect()
            } else if drag.document_copy.is_none() {
                drag.copies.iter().filter_map(|copy| {
                    self.hit_index.get(&(copy.page, copy.element.id, copy.size)).copied()
                }).collect()
            } else {
                self.selected.into_iter().chain(self.additional.iter().copied())
                    .filter_map(|key| self.hit_index.get(&key).copied()).collect()
            }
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
                h.editable &= !self.request_locks_layer(h.page, h.size, h.element.id);
                if let Some((d, dx, dy, resize)) = live_transform
                    && let Some(origin) = d.origins.iter().find(|o| {
                        o.page == h.page && o.size == h.size && o.element.id == h.element.id
                    })
                {
                    if self.has_logical_group_resize(d) {
                        if let Some((_, after)) = resize {
                            h.rect = after;
                        }
                    } else if let Some((before, after)) = resize {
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

    pub(super) fn selected_ratio_locked(&self) -> bool {
        if self.input_router.canvas_drag().is_none()
            && let Some(released) = &self.released_selection
            && self.selected == released.primary
            && self.additional == released.additional
        {
            return !released.hits.is_empty()
                && released
                    .hits
                    .iter()
                    .all(|hit| hit.element.meta.aspect_ratio_locked);
        }
        let mut any = false;
        for key in self.selected.into_iter().chain(self.additional.iter().copied()) {
            let Some(hit) = self.hit_index.get(&key).and_then(|&idx| self.hits.get(idx)) else {
                continue;
            };
            any = true;
            if !hit.element.meta.aspect_ratio_locked {
                return false;
            }
        }
        any
    }

    pub(super) fn selection_layer_count(&self) -> usize {
        self.selection()
            .iter()
            .map(|hit| (hit.page, hit.size, hit.element.id))
            .collect::<BTreeSet<_>>()
            .len()
    }

    pub(super) fn down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.play.is_some(){if self.cef_play_mouse_down(e,window){cx.stop_propagation();}return;}
        self.reconcile_camera_holds_before_pointer_down(cx);
        self.cef_canvas.cancel_deep_layout_pick();
        if self.vector_edit.is_some() && e.button == MouseButton::Left && !self.hold_pan && !self.hold_zoom {
            self.vector_edit_mouse_down(e, window, cx);
            return;
        }
        if self.cef_inline_mouse_down(e, cx) {
            return;
        }
        if self.tool=="select" && e.button==MouseButton::Left
            && (e.modifiers.control||e.modifiers.platform)
            && !self.hold_pan && !self.hold_zoom && !self.point_on_handle(e.position)
            && self.panel.is_none() && self.modal.is_none() && self.preview_cef.is_none()
            && self.inline_text.is_none() && self.play.is_none() && self.eyedropper.is_none()
            && !self.input_router.has_active_gesture()
        {
            let world=transform::camera_world(self.camera,e.position);
            if let Some(artboard)=self.boundary_at(world.0,world.1).map(|(p,s)|(p,s.id))
                && self.active_layout_in(self.canvas_project()).map(|(p,s)|(p.id,s.id)) != Some(artboard)
            {
                let pick=super::canvas_pane::DeepLayoutPick {
                    generation:Uuid::new_v4(), artboard, world,
                    project:self.session.project().id, revision:self.session.project().revision,
                    epoch:self.input_router.tab_epoch(), request:None, shift:e.modifiers.shift || e.modifiers.control || e.modifiers.platform,
                    previous:self.selected.into_iter().chain(self.additional.iter().copied()).collect(),
                };
                self.cef_canvas.clear_pending_picks();
                self.activate_boundary_without_selection(artboard.0,artboard.1);
                self.refresh();
                window.focus(&self.focus);
                self.begin_item_drag(e,DragItem::DeepLayoutPick(Box::new(pick)));
                cx.notify(); return;
            }
        }
        if self.point_on_handle(e.position) || !self.cef_mouse_down(e, window, cx) {
            self.down_at(e, None, None, false, window, cx);
        }
    }

    pub(super) fn down_at(
        &mut self,
        e: &MouseDownEvent,
        browser_hit: Option<Option<(Uuid, Uuid, Uuid)>>,
        ordinary_browser_hit: Option<(Uuid, Uuid, Uuid)>,
        deferred_inline_pick: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let middle = e.button == MouseButton::Middle;
        let panel_blocks =
            self.panel == Some("settings") || (!middle && self.panel == Some("menu"));
        let overlay_blocks = middle
            && (self.input_router.overlays.is_palette_open()
                || self.input_router.overlays.paste_choice().is_some()
                || self.choosing_file());
        if self.modal.is_some()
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
        self.input_router.overlays.close_canvas_context_menu();
        self.input_router.overlays.take_paste_choice();
        self.cache.remove("inline-bar-focused");
        if self.image_crop.is_some() {
            self.commit_image_crop(window, cx);
        }
        self.input_router.overlays.dismiss_font_pickers();
        self.dismiss_modifier_menus();
        self.dismiss_property_colour_pickers(cx);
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
        let pan = self.tool == "pan" || self.hold_pan || self.hold_zoom || middle;
        let rich_camera=pan&&self.inline_rich_expected.is_some()&&self.cef_inline_editing();
        if !rich_camera {self.flush_properties(cx);}
        {
            if let Some(id) = self.reference {
                self.selected_items.insert(CanvasItem::Reference(id));
            }
            if let Some(id) = self.pointer {
                self.selected_items.insert(CanvasItem::Pointer(id));
            }
        }
        if rich_camera || (pan && self.request_composer_has_focus(window, cx)) {
            window.prevent_default();
        } else if browser_hit.is_some() || !self.point_on_handle(e.position) {
            window.focus(&self.focus);
        }
        if self.play.is_some() {
            self.cef_play_mouse_down(e,window);
            return;
        }
        if !pan && self.tool == "request" && self.request_shape == "polygon" {
            let point = transform::camera_world(self.camera, e.position);
            let size = self.boundary_at(point.0, point.1).map(|(_, size)| size.id);
            let (x, y) = self.snap_point(point, size);
            let p = desegnos_core::RequestPoint { x, y };
            if self.polygon_points.len() < desegnos_core::limits::MAX_REQUEST_SHAPE_POINTS {
                self.polygon_redo.clear();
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
        if !pan && self.tool == "select"
            && e.button == MouseButton::Left
            && e.click_count == 2
            && !e.modifiers.control && !e.modifiers.platform
            && let Some(resolved) = self.resolve_hit_target((wx, wy), browser_hit)
            && let Some(hit) = self.hit_for_target(resolved)
            && hit.editable
            && !self.request_locks_layer(hit.page, hit.size, hit.element.id)
            && (self.editable_text_value(hit).is_some() || self.rich_inline_source_for_target((hit.page,hit.element.id,hit.size)).is_some())
        {
            let target = (hit.page, hit.element.id, hit.size);
            self.set_selected_element(target);
            self.boundary = Some((target.0, target.2));
            self.start_inline_text(target, window, cx);
            cx.notify();
            return;
        }
        if !pan && self.tool == "select"
            && e.button == MouseButton::Left
            && e.click_count == 2
            && !e.modifiers.control && !e.modifiers.platform
            && let Some(hit) = self.hits.iter().rev().find(|h| {
                h.editable
                    && h.painted
                    && !self.request_locks_layer(h.page, h.size, h.element.id)
                    && matches!(h.element.kind, ElementKind::Path { .. } | ElementKind::Line)
                    && browser_hit.map_or_else(
                        || self.effective_hit_contains_world(h, (wx, wy)),
                        |hit| hit == Some((h.page, h.element.id, h.size)),
                    )
            })
        {
            let target = (hit.page, hit.element.id, hit.size);
            self.begin_vector_node_edit(target, false, cx);
            return;
        }
        if !pan && self.tool == "select"
            && e.button == MouseButton::Left
            && e.click_count == 2
            && !e.modifiers.control && !e.modifiers.platform
            && let Some(hit) = self.hits.iter().rev().find(|h| {
                h.editable
                    && h.painted
                    && !self.request_locks_layer(h.page, h.size, h.element.id)
                    && is_croppable_image_element(&h.element)
                    && browser_hit.map_or_else(
                        || self.effective_hit_contains_world(h, (wx, wy)),
                        |hit| hit == Some((h.page, h.element.id, h.size)),
                    )
            })
        {
            let target = (hit.page, hit.element.id, hit.size);
            let rect = self.effective_hit_rect(hit);
            self.begin_image_crop(target, rect, window, cx);
            return;
        }
        let art = !pan && self.tool == "transform";
        let plain = !e.modifiers.shift && !e.modifiers.control && !e.modifiers.platform;
        if art && self.begin_artwork_drag(e.position, cx) {
            return;
        }
        let resize = if pan || self.tool == "transform" || self.request_locks_selection() || deferred_inline_pick {
            None
        } else {
            self.selection_quad().and_then(|quad| {
                quad.handle_at(
                    (wx, wy),
                    RESIZE_HANDLE_HIT_RADIUS_PX / self.camera[2],
                    !self.selection().is_empty(),
                )
            })
        };
        if resize.is_none() && !pan && !deferred_inline_pick && self.begin_select_rotate_drag(e, cx) {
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
                let picked = self.resolve_hit_target((wx, wy), browser_hit);
                if self.tool == "select" && plain && e.click_count == 1 {
                    picked.map(|target| self.editor_group_pick(target))
                } else {
                    picked
                }
            };
            if plain
                && let Some(ordinary) = ordinary_browser_hit
                && Some(ordinary) != target
            {
                click_select = Some(ordinary);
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
                    && !deferred_inline_pick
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
            .filter(|h| h.editable && !self.is_dormant_hit(h))
            .collect::<Vec<_>>();
        let reorder=if !pan&&!marquee&&resize.is_none()&&self.tool=="select"&&!e.modifiers.alt&&!e.modifiers.shift
            && origins.len()==1&&self.selected_references().is_empty(){
            self.plan_stack_reorder(&origins[0]).map(|p|DragItem::StackReorder(Box::new(p)))
        }else{None};
        let mut drag = Drag {
            modifiers: e.modifiers,
            item: reorder,
            points: vec![],
            start: e.position,
            camera: self.camera,
            document_quads: self.document_gesture_quads(&origins),
            spacing_rects: if !pan && !marquee && resize.is_none() && !self.hold_zoom {
                self.move_spacing_rects(&origins)
            } else { Vec::new() },
            document_hidden_bases: self.document_gesture_hidden_bases(&origins),
            document_group_drop_bounds: self.document_group_drop_bounds(&origins),
            document_copy: self.document_copy_candidate(&origins),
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
        if drag.modifiers.alt
            && let Some(plan) = self.prepare_document_drag_copy_with_slop(&drag, true)
        {
            drag.document_copy = Some(Box::new(plan));
        }
        self.start_gesture(e.button, super::input_router::GestureKind::Canvas(drag));
        if pan {
            self.hovered_layer = None;
        }
        cx.notify();
    }

    pub(super) fn drag_translation(&self, drag: &Drag) -> ((f64, f64), [Option<f64>; 2]) {
        let result = self.drag_snap_result(drag);
        (result.delta, result.guides)
    }

    pub(super) fn drag_snap_result(&self, drag: &Drag) -> super::snap_solver::MoveSnapResult {
        let (mut dx, mut dy) = transform::drag_world_delta(self.camera, drag);
        if drag.resize.is_none() && drag.modifiers.shift {
            if dx.abs() >= dy.abs() {
                dy = 0.;
            } else {
                dx = 0.;
            }
        }
        let locked_x = drag.modifiers.shift && dx == 0.;
        let locked_y = drag.modifiers.shift && dy == 0.;
        if drag.resize.is_some() {
            return super::snap_solver::MoveSnapResult::unsnapped((dx, dy));
        }
        let Some(first) = drag.origins.first() else {
            return super::snap_solver::MoveSnapResult::unsnapped((dx, dy));
        };
        let Some(bounds) = transform::bounds_rects(
            drag.origins.iter().map(|hit| {
                drag.document_quads
                    .get(&(hit.page, hit.size, hit.element.id))
                    .copied()
                    .unwrap_or_else(|| self.snap_quad_for(hit))
                    .aabb()
            }),
        ) else {
            return super::snap_solver::MoveSnapResult::unsnapped((dx, dy));
        };
        let targets = self.snap_targets(drag, first);
        let mut moving_x = Vec::new();
        let mut moving_y = Vec::new();
        for hit in &drag.origins {
            if let ElementKind::Path { path } = &hit.element.kind {
                let quad = self.snap_quad_for(hit);
                let unrotated = quad.unrotated_rect_about_center();
                let center = (
                    unrotated.x + unrotated.width * 0.5,
                    unrotated.y + unrotated.height * 0.5,
                );
                for node in path.to_world_nodes(unrotated) {
                    let fx = if hit.element.style.flip_x {
                        2.0 * center.0 - node.x
                    } else {
                        node.x
                    };
                    let fy = if hit.element.style.flip_y {
                        2.0 * center.1 - node.y
                    } else {
                        node.y
                    };
                    let (vx, vy) = super::selection_items::rotate_point_deg(
                        (fx, fy),
                        center,
                        hit.element.rotation,
                    );
                    moving_x.push(vx);
                    moving_y.push(vy);
                }
            }
        }
        let options = super::snap_solver::SnapOptions {
            grid: self.session.project().grid_settings.clone(),
            grid_axes: self.grid_axes(Some(first.size)),
            tolerance: 6. / drag.camera[2].max(0.01),
            bypass: drag.modifiers.control || drag.modifiers.platform,
        };
        super::snap_solver::solve_move_result(
            bounds,
            (dx, dy),
            &targets,
            &options,
            (locked_x, locked_y),
            &moving_x,
            &moving_y,
        )
    }

    fn move_spacing_rects(&self, origins: &[Hit]) -> Vec<Rect> {
        let [first] = origins else { return Vec::new(); };
        let artboard = (first.page, first.size);
        let Some(moving) = self.cef_canvas.live_quad(artboard,first.element.id) else {
            return Vec::new();
        };
        let Some(group) = moving.free_sibling_group else { return Vec::new(); };
        if !moving.basis_exact || !moving.is_axis_aligned()
            || self.cef_canvas.is_invisible_in_dom(artboard,first.element.id)
        { return Vec::new(); }
        self.hits.iter().filter_map(|hit| {
            let id = hit.element.id;
            if !hit.painted || (hit.page,hit.size) != artboard || id == first.element.id
                || self.cef_canvas.is_invisible_in_dom(artboard,id)
                || self.cef_canvas.is_hidden_in_dom(artboard,id)
                || self.is_dormant_hit(hit)
            { return None; }
            let quad = self.cef_canvas.live_quad(artboard,id)?;
            let rect = quad.aabb();
            (quad.free_sibling_group == Some(group) && quad.basis_exact
                && quad.is_axis_aligned() && rect.width > 0. && rect.height > 0.).then_some(rect)
        }).collect()
    }

    fn snap_quad_for(&self, hit: &Hit) -> super::scene_quad::SceneQuad {
        if hit.parent.is_none()
            && hit.element.kind != ElementKind::Text
            && hit.element.kind != ElementKind::Group
            && let Some(size) = self
                .session
                .project()
                .page(hit.page)
                .ok()
                .and_then(|page| page.size(hit.size))
            && size
                .code()
                .is_none_or(|code| code.html.trim().is_empty())
        {
            let rect = Rect {
                x: size.x + hit.element.rect.x,
                y: size.y + hit.element.rect.y,
                width: hit.element.rect.width,
                height: hit.element.rect.height,
            };
            return super::scene_quad::SceneQuad::from_rect_and_rotation(
                rect,
                hit.element.rotation,
                super::scene_quad::PickEligibility::Pickable,
                0,
            );
        }
        self.scene_quad_for(hit)
    }

    fn snap_targets(&self, drag: &Drag, first: &Hit) -> super::snap_solver::SnapTargets {
        let grid = &self.session.project().grid_settings;
        let mut targets = super::snap_solver::SnapTargets::default();
        if grid.snap_elements {
            if drag.resize.is_none() && drag.references.is_empty() {
                targets.spacing_rects.clone_from(&drag.spacing_rects);
                if drag.modifiers.alt
                    && let [only] = drag.origins.as_slice()
                    && let Some(quad) = drag.document_quads.get(&(only.page, only.size, only.element.id))
                    && quad.free_sibling_group.is_some()
                    && quad.basis_exact
                    && quad.is_axis_aligned()
                {
                    let rect = quad.aabb();
                    if rect.width > 0. && rect.height > 0. {
                        targets.spacing_rects.push(rect);
                    }
                }
            }
            for hit in &self.hits {
                if hit.painted
                    && hit.page == first.page
                    && hit.size == first.size
                    && (drag.resize.is_some() || (
                        !self.cef_canvas.is_invisible_in_dom((hit.page,hit.size),hit.element.id)
                        && !self.cef_canvas.is_hidden_in_dom((hit.page,hit.size),hit.element.id)
                        && !self.is_dormant_hit(hit)))
                    && !drag.copies.iter().any(|copy| {
                        copy.element.id == hit.element.id
                            || transform::contains(&copy.element, hit.element.id)
                    })
                    && !matches!(drag.document_copy.as_deref(),
                        Some(DocumentDragCopy::Prepared { plan, .. }) if plan.contains_copy(hit.element.id))
                    && ((drag.modifiers.alt && drag.resize.is_none())
                        || !drag.origins.iter().any(|origin| {
                            origin.element.id == hit.element.id
                                || transform::contains(&origin.element, hit.element.id)
                        }))
                {
                    let quad = self.snap_quad_for(hit);
                    targets.add_quad(&quad);
                    if let ElementKind::Path { path } = &hit.element.kind {
                        let unrotated = quad.unrotated_rect_about_center();
                        let center = (
                            unrotated.x + unrotated.width * 0.5,
                            unrotated.y + unrotated.height * 0.5,
                        );
                        for node in path.to_world_nodes(unrotated) {
                            let fx = if hit.element.style.flip_x {
                                2.0 * center.0 - node.x
                            } else {
                                node.x
                            };
                            let fy = if hit.element.style.flip_y {
                                2.0 * center.1 - node.y
                            } else {
                                node.y
                            };
                            let (vx, vy) = super::selection_items::rotate_point_deg(
                                (fx, fy),
                                center,
                                hit.element.rotation,
                            );
                            targets.add_point((vx, vy));
                        }
                    }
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
            targets.add_rect(size.rect());
        }
        if grid.snap_guides && self.show_guides {
            for guide in self.ruler_guides() {
                if guide.horizontal {
                    targets.add_y_guide(guide.position);
                } else {
                    targets.add_x_guide(guide.position);
                }
            }
        }
        targets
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
        if let Some(first) = drag.origins.first() {
            let targets = self.snap_targets(drag, first);
            let options = super::snap_solver::SnapOptions {
                grid: self.session.project().grid_settings.clone(),
                grid_axes: self.grid_axes(Some(first.size)),
                tolerance: 6. / drag.camera[2].max(0.01),
                bypass: drag.modifiers.control || drag.modifiers.platform,
            };
            (after, guides) = super::snap_solver::solve_resize(after, corner, &targets, &options);
        }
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

    pub(super) fn transformed_resize_quad(
        &self,
        drag: &Drag,
        hit: &Hit,
        corner: (i8, i8),
        dx: f64,
        dy: f64,
    ) -> (super::scene_quad::SceneQuad, (f64, f64), (f64, f64), [Option<f64>; 2]) {
        let quad = drag.document_quads.get(&(hit.page, hit.size, hit.element.id))
            .copied().unwrap_or_else(|| self.scene_quad_for(hit));
        let keep_ratio = transform::resize_keeps_ratio(
            corner,
            self.aspect_ratio_locked(),
            drag.modifiers.shift,
            false,
            hit.element.kind == ElementKind::Image,
        );
        let (candidate, parent_delta, size) =
            quad.resize_from_world_delta(corner, (dx, dy), keep_ratio, drag.modifiers.alt);
        let options = super::snap_solver::SnapOptions {
            grid: self.session.project().grid_settings.clone(),
            grid_axes: self.grid_axes(Some(hit.size)),
            tolerance: 6. / drag.camera[2].max(0.01),
            bypass: drag.modifiers.control || drag.modifiers.platform,
        };
        if !options.active() {
            return (candidate, parent_delta, size, [None, None]);
        }
        let targets = self.snap_targets(drag, hit);
        let handle_pt = candidate.handle_point(corner);
        let is_side = corner.0 == 0 || corner.1 == 0;
        let ((adj_x, adj_y), raw_guides) = if is_side && !keep_ratio {
            let axis = if corner.0 != 0 {
                (quad.matrix[0], quad.matrix[1])
            } else {
                (quad.matrix[2], quad.matrix[3])
            };
            super::snap_solver::solve_ray_axis(handle_pt, axis, &targets, &options)
                .unwrap_or(((0., 0.), [None, None]))
        } else {
            let (snapped_pt, guides) =
                super::snap_solver::solve_point(handle_pt, &targets, &options);
            ((snapped_pt.0 - handle_pt.0, snapped_pt.1 - handle_pt.1), guides)
        };
        if adj_x.abs() > 1e-6 || adj_y.abs() > 1e-6 {
            let (snapped_quad, snapped_parent, snapped_size) = quad.resize_from_world_delta(
                corner,
                (dx + adj_x, dy + adj_y),
                keep_ratio,
                drag.modifiers.alt,
            );
            let landed = snapped_quad.handle_point(corner);
            let verified_guides = [
                raw_guides[0].filter(|&gx| (landed.0 - gx).abs() < 1e-2),
                raw_guides[1].filter(|&gy| (landed.1 - gy).abs() < 1e-2),
            ];
            if verified_guides[0].is_some()
                || verified_guides[1].is_some()
                || (raw_guides[0].is_none() && raw_guides[1].is_none())
            {
                (snapped_quad, snapped_parent, snapped_size, verified_guides)
            } else {
                (candidate, parent_delta, size, [None, None])
            }
        } else {
            (candidate, parent_delta, size, [None, None])
        }
    }

    pub(super) fn drag_guides(&self, drag: &Drag) -> [Option<f64>; 2] {
        let ((dx, dy), guides) = self.drag_translation(drag);
        if let Some(corner) = drag.resize {
            if self.has_logical_group_resize(drag) {
                return self.logical_group_resize(drag, dx, dy).map_or([None, None], |plan| plan.guides);
            }
            if drag.origins.len() == 1
                && drag.references.is_empty()
                && !self.scene_quad_for(&drag.origins[0]).is_plain_identity_linear()
            {
                return self
                    .transformed_resize_quad(drag, &drag.origins[0], corner, dx, dy)
                    .3;
            }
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
        let point = transform::camera_world_xy(
            self.camera,
            f64::from(drag.start.x) + drag.dx,
            f64::from(drag.start.y) + drag.dy,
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
                index: if layout_changed { boundary.elements().len() } else { hit.index },
                rect,
                size_id: Some(size_id),
            });
        }
        moves
    }

    fn document_group_drop_bounds(&self, origins: &[Hit]) -> BTreeMap<(Uuid, Uuid, Uuid), Rect> {
        origins.iter()
            .filter(|hit| hit.parent.is_none() && hit.element.kind == ElementKind::Group
                && self.is_document_hit(hit))
            .filter_map(|hit| {
                self.auto_fit_group_quad(hit).map(|quad| {
                    ((hit.page, hit.size, hit.element.id), quad.aabb())
                })
            })
            .collect()
    }

    fn top_level_document_drag_roots<'a>(&self, drag: &'a Drag) -> Option<Vec<&'a Hit>> {
        if drag.origins.is_empty() || !drag.origins.iter().all(|hit| self.is_document_hit(hit)) {
            return None;
        }
        let roots = drag.origins.iter().filter(|hit| !drag.origins.iter().any(|ancestor| {
            (ancestor.page, ancestor.size) == (hit.page, hit.size)
                && transform::contains(&ancestor.element, hit.element.id)
        })).collect::<Vec<_>>();
        (!roots.is_empty() && roots.iter().all(|hit| hit.parent.is_none())).then_some(roots)
    }

    fn capture_document_reference_drop(&mut self, drag:&Drag, cx:&mut Context<Self>) -> bool {
        if drag.item.is_some() || drag.resize.is_some() || drag.modifiers.alt || !drag.references.is_empty() {
            return false;
        }
        let Some(roots)=self.top_level_document_drag_roots(drag) else { return false; };
        let [hit]=roots.as_slice() else { return false; };
        let (page,size,layer)=(hit.page,hit.size,hit.element.id);
        let scope = self.session.project().page(page).ok().and_then(|page| page.size(size));
        if scope.and_then(|layout| layout.document_source())
            .is_some_and(|code| code.logical_groups().contains_key(&layer))
        {
            return false;
        }
        let ((dx,dy),_)=self.drag_translation(drag);
        let key = (page, size, layer);
        let bounds = drag.document_group_drop_bounds.get(&key).copied()
            .or_else(|| drag.document_quads.get(&key).map(|quad| quad.aabb()))
            .unwrap_or(hit.rect);
        let project=self.session.project().clone();
        let boundaries=project.pages.iter().flat_map(|page|page.sizes.iter().map(|size|size.rect())).collect::<Vec<_>>();
        if !artwork_leaves_boundaries(&[bounds],&boundaries,dx,dy) { return false; }
        let Some(layout)=project.page(page).ok().and_then(|page|page.size(size)) else { return false; };
        let origin=Rect { x:bounds.x-layout.x, y:bounds.y-layout.y, ..bounds };
        let rect=Rect { x:bounds.x+dx,y:bounds.y+dy,..bounds };
        let owner=(project.id,project.revision);
        let original_selection=self.selected;
        let reference_id=Uuid::new_v4();
        self.refresh();
        self.set_notice("Capturing artwork for References…",false,cx);
        cx.spawn(async move |app,cx| {
            let result=cx.background_executor().spawn(async move {
                let png=desegnos_desktop::document_selection_png(&project,page,size,layer,1)?;
                let (width,height)=desegnos_core::Project::picture_dimensions_from_bytes("image/png",&png)
                    .map_err(|error|error.to_string())?;
                if (f64::from(width)-bounds.width).abs()>2. || (f64::from(height)-bounds.height).abs()>2. {
                    return Err("This layer paints outside its selection box. It stayed on the artboard.".into());
                }
                desegnos_core::PictureData::from_bytes("image/png",png)
                    .map(|picture|picture.data_uri().to_string()).map_err(|e|e.to_string())
            }).await;
            let _=app.update(cx, |s,cx| {
                let live=s.session.project();
                if live.id!=owner.0 { return; }
                if live.revision!=owner.1 || s.selected!=original_selection || s.input_router.has_active_gesture() {
                    s.set_notice("The canvas changed before capture finished. Nothing was moved.",false,cx);
                    return;
                }
                match result {
                    Ok(preview_data_uri) => {
                        let command=Command::MoveDocumentToReference {
                            page_id:page,size_id:size,layer,reference_id,origin,rect,preview_data_uri,
                        };
                        if s.execute_edit_commands(vec![command],cx) {
                            s.clear_selection();
                            s.select_item(CanvasItem::Reference(reference_id),false);
                            s.set_notice("Moved artwork to References.",false,cx);
                        } else if let Some(error)=s.error.clone() {
                            s.set_notice(&error,false,cx);
                        }
                    }
                    Err(error) => s.set_notice(&error,true,cx),
                }
            });
        }).detach();
        true
    }

    fn document_drop_rejection(&self, drag: &Drag) -> Option<&'static str> {
        if drag.item.is_some() || drag.resize.is_some() || drag.modifiers.alt
            || !drag.references.is_empty()
        {
            return None;
        }
        let roots = self.top_level_document_drag_roots(drag)?;
        let ((dx, dy), _) = self.drag_translation(drag);
        let origins = roots.iter().map(|hit| {
            let target = (hit.page, hit.size, hit.element.id);
            drag.document_group_drop_bounds.get(&target).copied().unwrap_or_else(|| {
                drag.document_quads.get(&target).map(|quad| quad.aabb()).unwrap_or(hit.rect)
            })
        }).collect::<Vec<_>>();
        let boundaries = self.session.project().pages.iter()
            .flat_map(|page| page.sizes.iter().map(|size| size.rect()))
            .collect::<Vec<_>>();
        if artwork_leaves_boundaries(&origins, &boundaries, dx, dy) {
            return Some("Move one standalone artwork layer to References at a time. Nothing was moved.");
        }
        let first = roots.first()?;
        let (page_id, target) = self.dragged_target_boundary(drag, dx, dy)?;
        if (first.page, first.size) == (page_id, target.id)
            || !roots.iter().all(|hit| (hit.page, hit.size) == (first.page, first.size))
        {
            return None;
        }
        let current = self.session.project();
        let target = current.page(page_id).ok()?.size(target.id)?;
        let source = current.page(first.page).ok()?.size(first.size)?;
        (target.document_source().is_none()
            && artwork_leaves_boundaries(&origins, &[source.rect()], dx, dy))
            .then_some("This layout doesn't support moved document artwork. The artwork stayed in place.")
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

    pub(super) fn is_dormant_hit(&self, hit: &Hit) -> bool {
        self.session.project().page(hit.page).ok().and_then(|page| page.size(hit.size))
            .and_then(|layout| layout.document_source())
            .is_some_and(|code| code.has_dormant_hook(hit.element.id))
    }

    pub(super) fn is_document_hit(&self, hit: &Hit) -> bool {
        self.session.project().page(hit.page).ok()
            .and_then(|page| page.size(hit.size))
            .and_then(|size| size.document_source())
            .and_then(|code| code.layer_index().ok())
            .is_some_and(|index| index.get(hit.element.id).is_some())
    }

    pub(super) fn editor_group_pick(&self, target: (Uuid, Uuid, Uuid)) -> (Uuid, Uuid, Uuid) {
        let (page, layer, size) = target;
        if self.selected == Some(target) && self.additional.is_empty() {
            return target;
        }
        self.session.project().page(page).ok()
            .and_then(|p| p.size(size))
            .and_then(|layout| layout.document_source())
            .filter(|code| !code.logical_groups().is_empty() || code.html.contains("data-d-mask"))
            .and_then(|code| code.layer_index().ok().map(|index|(code,index)))
            .map(|(_code,index)| {
                let mut selected = layer;
                let mut ancestor=index.get(layer).and_then(|node|node.parent);
                while let Some(parent)=ancestor {
                    if index.get(parent).is_some_and(|entry|entry.mask_frame){selected=parent;}
                    ancestor=index.get(parent).and_then(|node|node.parent);
                }
                while let Some(parent) = index.editor_parent(selected) {
                    if index.get(selected).is_none_or(|entry| entry.parent == Some(parent)) {
                        break;
                    }
                    selected = parent;
                }
                (page, selected, size)
            }).unwrap_or(target)
    }

    pub(super) fn document_motion_origins<'a>(&self, origins: &'a [Hit]) -> Option<std::borrow::Cow<'a, [Hit]>> {
        let group = |hit: &Hit| {
            let layout = self.session.project().page(hit.page).ok()?.size(hit.size)?;
            let code = layout.document_source()?;
            code.logical_groups().contains_key(&hit.element.id).then_some((layout, code))
        };
        if !origins.iter().any(|hit| group(hit).is_some()) {
            return Some(std::borrow::Cow::Borrowed(origins));
        }
        let mut real = BTreeMap::new();
        for hit in origins {
            if let Some((layout, code)) = group(hit) {
                let index = code.layer_index().ok()?;
                for id in index.logical_paint_roots(hit.element.id) {
                    let target = (hit.page, id, hit.size);
                    let member = if id == hit.element.id { hit } else { self.hit_for_target(target)? };
                    if !member.editable { return None; }
                    let mut physical = member.clone();
                    if index.logical_members(id).is_some() {
                        if desegnos_core::document_hook_declares_no_box(code, id, f64::from(layout.width)) {
                            continue;
                        }
                        if self.cef_canvas.live_quad((hit.page, hit.size), id).filter(|quad| quad.basis_exact).is_none()
                            && self.cef_canvas.hidden_parent_basis((hit.page, hit.size), id).is_none() {
                            return None;
                        }
                        let mut element = (*physical.element).clone();
                        element.children.clear();
                        physical.element = super::ElementHandle::owned(element);
                    }
                    real.insert(target, physical);
                }
            } else {
                real.insert((hit.page, hit.element.id, hit.size), hit.clone());
            }
        }
        Some(std::borrow::Cow::Owned(real.into_values().collect()))
    }

    pub(super) fn document_gesture_quads(
        &self, origins: &[Hit],
    ) -> BTreeMap<(Uuid, Uuid, Uuid), super::scene_quad::SceneQuad> {
        let Some(origins) = self.document_motion_origins(origins) else { return BTreeMap::new(); };
        origins.iter().filter(|hit| self.is_document_hit(hit)).filter_map(|hit| {
            self.cef_canvas.live_quad((hit.page, hit.size), hit.element.id)
                .filter(|quad| quad.basis_exact)
                .map(|quad| ((hit.page, hit.size, hit.element.id), quad))
        }).collect()
    }

    pub(super) fn document_gesture_hidden_bases(
        &self, origins: &[Hit],
    ) -> BTreeMap<(Uuid, Uuid, Uuid), [f64; 4]> {
        let Some(origins) = self.document_motion_origins(origins) else { return BTreeMap::new(); };
        origins.iter().filter(|hit| self.is_document_hit(hit)).filter_map(|hit| {
            self.cef_canvas.hidden_parent_basis((hit.page, hit.size), hit.element.id)
                .map(|basis| ((hit.page, hit.size, hit.element.id), basis))
        }).collect()
    }

    fn logical_group_resize_root<'a>(&self, drag: &'a Drag) -> Option<&'a Hit> {
        drag.resize?;
        drag.origins.iter().find(|hit| {
            self.session.project().page(hit.page).ok().and_then(|page| page.size(hit.size))
                .and_then(|size| size.document_source())
                .is_some_and(|code| code.logical_groups().contains_key(&hit.element.id))
        })
    }

    pub(super) fn has_logical_group_resize(&self, drag: &Drag) -> bool {
        self.logical_group_resize_root(drag).is_some()
    }

    pub(super) fn logical_group_resize(&self, drag: &Drag, dx: f64, dy: f64) -> Option<LogicalGroupResize> {
        let root = self.logical_group_resize_root(drag)?;
        let corner = drag.resize?;
        if !drag.references.is_empty() || !drag.origins.iter().all(|hit| {
            (hit.page, hit.size) == (root.page, root.size)
                && (hit.element.id == root.element.id || transform::contains(&root.element, hit.element.id))
        }) {
            return None;
        }
        let layout = self.session.project().page(root.page).ok()?.size(root.size)?;
        let code = layout.document_source()?;
        let index=code.layer_index().ok()?;
        let artboard = (root.page, root.size);
        let mut measured = Vec::new();
        for id in index.logical_paint_roots(root.element.id) {
            if index.logical_members(id).is_some()
                && desegnos_core::document_hook_declares_no_box(code,id,f64::from(layout.width)) {
                continue;
            }
            if self.request_locks_layer(root.page, root.size, id) || index.locked_by_ancestry(id) {
                return None;
            }
            let quad=drag.document_quads.get(&(root.page,root.size,id))?;
            let property = |name| desegnos_core::resolve_element_css_property_from_shared_code_for_width(
                code, id, name, f64::from(layout.width),
            ).map(|value| value.split('!').next().unwrap_or("").trim().to_ascii_lowercase());
            let position = property("position");
            let leading_anchor = |lead, trail| property(lead).is_some_and(|value| value != "auto")
                && property(trail).is_none_or(|value| value == "auto");
            let plain_transform = ["transform", "rotate", "scale"].into_iter()
                .all(|name| property(name).is_none_or(|value| matches!(value.as_str(), "none" | "initial")));
            let stable_translate = property("translate").is_none_or(|value| value == "none"
                || value.split_ascii_whitespace().all(|part| {
                    part.strip_suffix("px").is_some_and(|number| number.parse::<f64>().is_ok())
                        || part == "0"
                }));
            let [a,b,c,d,x,y] = quad.matrix;
            if !quad.basis_exact || !quad.is_axis_aligned() || a<=0. || d<=0.
                || b.abs()>1e-3 || c.abs()>1e-3
                || (quad.corners[2].0 - x - a*quad.local_size.0 - c*quad.local_size.1)
                .hypot(quad.corners[2].1 - y - b*quad.local_size.0 - d*quad.local_size.1) > 0.01
                || !matches!(position.as_deref(), Some("absolute" | "fixed"))
                || !leading_anchor("left", "right") || !leading_anchor("top", "bottom")
                || !plain_transform || !stable_translate
            {
                return None;
            }
            measured.push((id, quad));
        }
        let before = drag.document_group_drop_bounds.get(&(root.page, root.size, root.element.id))
            .copied().or_else(|| {
                transform::bounds_rects(measured.iter().filter(|(id, _)| {
                    !self.cef_canvas.is_hidden_in_dom(artboard, *id)
                        && !self.cef_canvas.is_invisible_in_dom(artboard, *id)
                }).map(|(_, quad)| quad.aabb()))
            })?;
        if before.width < 1. || before.height < 1. {
            return None;
        }
        let (after, guides) = self.drag_resize_rect(drag, before, corner, dx, dy);
        let sx = after.width / before.width;
        let sy = after.height / before.height;
        let placements = measured.into_iter().map(|(id, quad)| {
            let [_, _, _, _, x, y] = quad.matrix;
            let dx = after.x + (x - before.x) * sx - x;
            let dy = after.y + (y - before.y) * sy - y;
            let (x, y) = quad.parent_delta_for_world((dx, dy))?;
            let (width, height) = (quad.local_size.0 * sx, quad.local_size.1 * sy);
            if width < 1. || height < 1. {
                return None;
            }
            Some(desegnos_core::DocumentPlacement {
                id, before: quad_local_rect(quad), after: Rect { x, y, width, height },
            })
        }).collect::<Option<Vec<_>>>()?;
        let command = Command::PlaceDocumentLayers { page_id: root.page, size_id: root.size, placements };
        Some(LogicalGroupResize { before, after, guides, command })
    }

    pub(super) fn document_copy_candidate(&self, origins: &[Hit]) -> Option<Box<DocumentDragCopy>> {
        origins.iter().any(|hit| self.is_document_hit(hit))
            .then(|| Box::new(DocumentDragCopy::Pending { revision: self.session.project().revision }))
    }

    fn prepare_document_drag_copy(&self, drag: &Drag) -> Option<DocumentDragCopy> {
        self.prepare_document_drag_copy_with_slop(drag, false)
    }

    fn prepare_document_drag_copy_with_slop(
        &self,
        drag: &Drag,
        allow_within_slop: bool,
    ) -> Option<DocumentDragCopy> {
        let Some(DocumentDragCopy::Pending { revision }) = drag.document_copy.as_deref() else {
            return None;
        };
        if drag.item.is_some()
            || !drag.modifiers.alt
            || drag.pan
            || drag.zoom
            || drag.marquee
            || drag.resize.is_some()
            || (!allow_within_slop && !transform::drag_moved_past_slop(self.camera, drag, 2.))
        {
            return None;
        }
        if *revision != self.session.project().revision {
            return Some(DocumentDragCopy::Unsupported("The project changed during the drag. Try again.".into()));
        }
        let prepare = || -> desegnos_core::Result<_> {
            if drag.item.is_some() || !drag.references.is_empty() {
                return Err(desegnos_core::Error("Alt-drag only artwork inside one layout.".into()));
            }
            let roots: Vec<_> = drag.origins.iter().filter(|hit| {
                !drag.origins.iter().any(|ancestor| {
                    (ancestor.page, ancestor.size) == (hit.page, hit.size)
                        && transform::contains(&ancestor.element, hit.element.id)
                })
            }).collect();
            let first = roots.first().ok_or_else(|| desegnos_core::Error("Select artwork to copy.".into()))?;
            if roots.iter().any(|hit| {
                !hit.editable || (hit.page, hit.size) != (first.page, first.size)
            }) {
                return Err(desegnos_core::Error("Alt-drag document siblings from one layout at a time.".into()));
            }
            let ids: Vec<_> = roots.iter().map(|hit| hit.element.id).collect();
            let resolve_quad = |source: Uuid| -> desegnos_core::Result<super::scene_quad::SceneQuad> {
                drag.document_quads
                    .get(&(first.page, first.size, source))
                    .copied()
                    .filter(|quad| {
                        let [a, b, c, d, x, y] = quad.matrix;
                        let (w, h) = quad.local_size;
                        let expected = (x + a * w + c * h, y + b * w + d * h);
                        let actual = quad.corners[2];
                        (actual.0 - expected.0).hypot(actual.1 - expected.1) < 0.01
                            && quad.parent_delta_for_world((0., 0.)).is_some()
                    })
                    .ok_or_else(|| {
                        desegnos_core::Error(
                            "Wait for the selected artwork to settle before Alt-dragging.".into(),
                        )
                    })
            };
            let source_quads: Vec<(Uuid, super::scene_quad::SceneQuad)> = ids
                .iter()
                .map(|&id| Ok((id, resolve_quad(id)?)))
                .collect::<desegnos_core::Result<Vec<_>>>()?;
            let layout_origin_opt = self
                .session
                .project()
                .page(first.page)
                .ok()
                .and_then(|p| p.size(first.size))
                .map(|l| (l.x, l.y));
            let all_identity_with_containing = layout_origin_opt.is_some()
                && source_quads.iter().all(|&(_, q)| {
                    q.is_plain_identity_linear()
                        && q.containing_origin
                            .is_some_and(|(cx, cy)| cx.is_finite() && cy.is_finite())
                });
            let unhooked_non_root = first.parent.is_none()
                && all_identity_with_containing
                && layout_origin_opt.is_some_and(|(lx, ly)| {
                    source_quads.iter().any(|&(_, q)| {
                        q.containing_origin
                            .is_some_and(|(cx, cy)| (cx - lx).abs() > 0.5 || (cy - ly).abs() > 0.5)
                    }) || self
                        .session
                        .project()
                        .page(first.page)
                        .ok()
                        .and_then(|p| p.size(first.size))
                        .and_then(|l| l.document_source())
                        .is_some_and(|code| {
                            ids.iter().any(|&id| {
                                !desegnos_core::Project::html_layer_is_direct_child_of_page_root(
                                    &code.html, id,
                                )
                            })
                        })
                });
            if unhooked_non_root
                && let Some(layout_origin) = layout_origin_opt
                && let Ok(rplan) = self
                    .session
                    .project()
                    .prepare_document_drag_copy_to_page_root(
                        first.page,
                        first.size,
                        first.parent,
                        &ids,
                    )
            {
                let mut rorigins = Vec::with_capacity(rplan.motion_pairs().len());
                let mut origin_shifts = Vec::with_capacity(rplan.motion_pairs().len());
                for &(source, copy) in rplan.motion_pairs() {
                    let quad = resolve_quad(source)?;
                    let (cx, cy) = quad.containing_origin.unwrap_or(layout_origin);
                    rorigins.push((copy, quad));
                    origin_shifts.push((copy, (cx - layout_origin.0, cy - layout_origin.1)));
                }
                let cell = std::cell::OnceCell::new();
                let _ = cell.set(None);
                return Ok(DocumentDragCopy::Prepared {
                    plan: rplan,
                    origins: rorigins,
                    direct_shifts: Some((origin_shifts, layout_origin)),
                    lazy_root_rehome: cell,
                });
            }

            let plan = self.session.project().prepare_document_drag_copy(
                first.page,
                first.size,
                first.parent,
                &ids,
            )?;
            let origins = plan
                .motion_pairs()
                .iter()
                .map(|&(source, copy)| Ok((copy, resolve_quad(source)?)))
                .collect::<desegnos_core::Result<Vec<_>>>()?;
            let lazy_root_rehome = std::cell::OnceCell::new();
            if first.parent.is_none() || !all_identity_with_containing {
                let _ = lazy_root_rehome.set(None);
            }
            Ok(DocumentDragCopy::Prepared {
                plan,
                origins,
                direct_shifts: None,
                lazy_root_rehome,
            })
        };
        Some(prepare().unwrap_or_else(|error| DocumentDragCopy::Unsupported(error.to_string())))
    }

    #[allow(clippy::type_complexity)]
    pub(super) fn active_document_drag_copy<'a>(
        &self,
        drag: &'a Drag,
        (dx, dy): (f64, f64),
    ) -> Option<(
        &'a desegnos_core::DocumentDragCopyPlan,
        &'a [(Uuid, super::scene_quad::SceneQuad)],
        Option<(&'a [(Uuid, (f64, f64))], (f64, f64))>,
    )> {
        let DocumentDragCopy::Prepared {
            plan,
            origins,
            direct_shifts,
            lazy_root_rehome,
        } = drag.document_copy.as_deref()?
        else {
            return None;
        };
        if let Some((shifts, layout_origin)) = direct_shifts.as_ref() {
            return Some((plan, origins, Some((shifts.as_slice(), *layout_origin))));
        }
        if let Some(first) = drag.origins.first()
            && first.parent.is_some()
            && let Some(bounds) = transform::bounds_rects(
                origins.iter().map(|(_, q)| q.translated(dx, dy).aabb()),
            )
        {
            let cx = bounds.x + bounds.width * 0.5;
            let cy = bounds.y + bounds.height * 0.5;
            let mut escaped_parent = false;
            let mut cur_parent = first.parent;
            while let Some(pid) = cur_parent {
                let parent_rect = self
                    .cef_canvas
                    .live_rect((first.page, first.size), pid)
                    .or_else(|| {
                        self.hit_for_target((first.page, pid, first.size))
                            .map(|h| self.effective_hit_rect(h))
                    });
                if let Some(pr) = parent_rect
                    && !world_contains(pr, cx, cy)
                {
                    escaped_parent = true;
                    break;
                }
                cur_parent = self
                    .hit_for_target((first.page, pid, first.size))
                    .and_then(|h| h.parent);
            }
            if escaped_parent {
                let rehome_opt = lazy_root_rehome.get_or_init(|| {
                    let roots: Vec<_> = drag
                        .origins
                        .iter()
                        .filter(|hit| {
                            !drag.origins.iter().any(|ancestor| {
                                (ancestor.page, ancestor.size) == (hit.page, hit.size)
                                    && transform::contains(&ancestor.element, hit.element.id)
                            })
                        })
                        .collect();
                    let ids: Vec<_> = roots.iter().map(|h| h.element.id).collect();
                    let layout = self
                        .session
                        .project()
                        .page(first.page)
                        .ok()
                        .and_then(|p| p.size(first.size))?;
                    let layout_origin = (layout.x, layout.y);
                    let rplan = self
                        .session
                        .project()
                        .prepare_document_drag_copy_to_page_root(
                            first.page,
                            first.size,
                            first.parent,
                            &ids,
                        )
                        .ok()?;
                    let mut rorigins = Vec::with_capacity(rplan.motion_pairs().len());
                    let mut origin_shifts = Vec::with_capacity(rplan.motion_pairs().len());
                    for &(source, copy) in rplan.motion_pairs() {
                        let quad = drag
                            .document_quads
                            .get(&(first.page, first.size, source))
                            .copied()?;
                        let (qcx, qcy) = quad.containing_origin?;
                        rorigins.push((copy, quad));
                        origin_shifts.push((copy, (qcx - layout_origin.0, qcy - layout_origin.1)));
                    }
                    Some(RootDragCopyRehome {
                        plan: rplan,
                        origins: rorigins,
                        origin_shifts,
                        layout_origin,
                    })
                });
                if let Some(rehome) = rehome_opt.as_ref() {
                    return Some((
                        &rehome.plan,
                        &rehome.origins,
                        Some((&rehome.origin_shifts, rehome.layout_origin)),
                    ));
                }
            }
        }
        Some((plan, origins, None))
    }

    fn document_drag_copy_command(
        &self, drag: &Drag, (dx, dy): (f64, f64),
    ) -> desegnos_core::Result<Option<Command>> {
        match drag.document_copy.as_deref() {
            Some(DocumentDragCopy::Unsupported(why)) => return Err(desegnos_core::Error(why.clone())),
            Some(DocumentDragCopy::Prepared { .. }) => {}
            _ => return Ok(None),
        }
        let Some((plan, origins, rehome_shifts)) = self.active_document_drag_copy(drag, (dx, dy)) else {
            return Ok(None);
        };
        if let Some((page, layout)) = self.dragged_target_boundary(drag, dx, dy)
            && drag.origins.first().is_some_and(|origin| (origin.page, origin.size) != (page, layout.id))
        {
            return Err(desegnos_core::Error("Use Copy and Paste to duplicate artwork into another layout.".into()));
        }
        let placements = origins.iter().map(|&(id, quad)| {
            let before = quad_local_rect(&quad);
            let (sx, sy) = rehome_shifts
                .and_then(|(shifts, _)| shifts.iter().find(|&&(cid, _)| cid == id).map(|&(_, s)| s))
                .unwrap_or((0., 0.));
            let (x, y) = quad.parent_delta_for_world((dx + sx, dy + sy))
                .ok_or_else(|| desegnos_core::Error("This layer cannot be copied at the dragged position.".into()))?;
            Ok(desegnos_core::DocumentPlacement { id, before, after: Rect { x, y, ..before } })
        }).collect::<desegnos_core::Result<_>>()?;
        plan.command(self.session.project(), placements)
    }

    pub(super) fn document_motion_commands(
        &self, origins: &[Hit], dx: f64, dy: f64,
    ) -> Option<Vec<Command>> {
        if !origins.iter().any(|hit| self.is_document_hit(hit)) {
            return None;
        }
        let quads = self.document_gesture_quads(origins);
        let hidden_bases = self.document_gesture_hidden_bases(origins);
        Some(self.document_motion_origins(origins).map_or_else(Vec::new, |real|
            document_motion_placements(&real, &quads, &hidden_bases, dx, dy)))
    }

    pub(super) fn gesture_commands(&self, drag: &Drag, commit: bool) -> Vec<Command> {
        if let Some(item) = &drag.item
            && !matches!(item, DragItem::Reference(_))
        {
            return self.item_gesture(item, drag);
        }
        let ((dx, dy), _) = self.drag_translation(drag);
        if drag.origins.iter().any(|hit| self.is_document_hit(hit)) {
            if drag.modifiers.alt && drag.resize.is_none() {
                return self.document_drag_copy_command(drag, (dx, dy)).ok().flatten()
                    .into_iter().collect();
            }
            if !drag.references.is_empty() {
                return vec![];
            }
            if let Some(corner) = drag.resize {
                if self.has_logical_group_resize(drag) {
                    return self.logical_group_resize(drag, dx, dy).map(|plan| plan.command)
                        .into_iter().collect();
                }
                if let [hit] = drag.origins.as_slice()
                    && let Some(quad) = drag.document_quads.get(&(hit.page, hit.size, hit.element.id))
                {
                    let (_, (px, py), (width, height), _) =
                        self.transformed_resize_quad(drag, hit, corner, dx, dy);
                    return vec![Command::PlaceDocumentLayers {
                        page_id: hit.page,
                        size_id: hit.size,
                        placements: vec![desegnos_core::DocumentPlacement {
                            id: hit.element.id,
                            before: quad_local_rect(quad),
                            after: Rect { x: px, y: py, width, height },
                        }],
                    }];
                }
                return vec![];
            }
            if commit
                && let Some((page_id, target)) = self.dragged_target_boundary(drag, dx, dy)
                && let Some(roots) = self.top_level_document_drag_roots(drag)
                && let Some(first) = roots.first()
                && (page_id, target.id) != (first.page, first.size)
                && self.session.project().page(page_id).ok()
                    .and_then(|page| page.size(target.id)).is_some()
                && roots.iter().all(|hit| hit.editable && (hit.page, hit.size) == (first.page, first.size))
                && let Some(source) = self.session.project().page(first.page).ok()
                    .and_then(|page| page.size(first.size))
            {
                let targets = roots.iter().map(|hit| (hit.page, hit.size, hit.element.id)).collect::<Vec<_>>();
                if let Ok(Some(bundle)) = self.session.project().capture_authored_copy(&targets) {
                    return vec![Command::MoveDocumentClipboard {
                        bundle, page_id, size_id: target.id, parent_id: None, offset: 0.,
                        offset_xy: Some([dx + source.x - target.x, dy + source.y - target.y]),
                    }];
                }
                return vec![];
            }
            return self.document_motion_origins(&drag.origins).map_or_else(Vec::new, |real|
                document_motion_placements(&real, &drag.document_quads, &drag.document_hidden_bases, dx, dy));
        }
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
        if let Some(corner) = drag.resize
            && drag.origins.len() == 1
            && drag.references.is_empty()
            && !drag.origins[0].element.locked
        {
            let hit = &drag.origins[0];
            let quad = self.scene_quad_for(hit);
            if !quad.is_plain_identity_linear() {
                let (_, (parent_dx, parent_dy), (next_w, next_h), _) =
                    self.transformed_resize_quad(drag, hit, corner, dx, dy);
                let mut rect = hit.element.rect;
                rect.x += parent_dx;
                rect.y += parent_dy;
                rect.width = next_w;
                rect.height = next_h;
                let patch = super::transform::resized_layer(hit, rect);
                pages.entry(hit.page).or_default().push(patch);
                return vec![Command::TransformCanvas {
                    elements: pages.into_iter().collect(),
                    reference: vec![],
                }];
            }
        }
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

    pub(super) fn resolve_hit_target(
        &self,
        world: (f64, f64),
        browser_hit: Option<Option<(Uuid, Uuid, Uuid)>>,
    ) -> Option<(Uuid, Uuid, Uuid)> {
        resolve_canvas_hit_target_with(
            &self.hits,
            world,
            browser_hit,
            |h| self.cef_canvas.live_rect((h.page, h.size), h.element.id),
            |h| {
                self.cef_canvas.is_hidden_in_dom((h.page, h.size), h.element.id)
                    || self.cef_canvas.is_invisible_in_dom((h.page, h.size), h.element.id)
            },
        )
    }

    pub(super) fn effective_hit_contains_world(&self, hit: &Hit, world: (f64, f64)) -> bool {
        let mut adjusted = hit.clone();
        adjusted.rect = self.effective_hit_rect(hit);
        adjusted.contains_world(world)
    }

    fn track_hover(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (left, top, right, bottom) = self.canvas_bounds.get();
        let (mx, my) = (f64::from(position.x), f64::from(position.y));
        if self.play.is_some() || mx < left || mx > right || my < top || my > bottom {
            if self.hovered_layer.take().is_some() {
                cx.notify();
            }
            return;
        }
        let (wx, wy) = transform::camera_world_xy(self.camera, mx, my);
        if self.cef_request_hover_pick(position, (wx, wy)) {
            return;
        }
        let hovered = self.resolve_hit_target((wx, wy), None);
        if hovered != self.hovered_layer {
            self.hovered_layer = hovered;
            cx.notify();
        }
    }

    fn committed_or_pending_guides(&self) -> &[desegnos_core::RulerGuide] {
        self.guide_edit.as_ref().map_or(&self.session.project().ruler_guides, |edit| &edit.guides)
    }

    pub(super) fn ruler_guides(&self) -> impl Iterator<Item = &desegnos_core::RulerGuide> {
        let drafts = self.input_router.ruler_guide_drag();
        self.committed_or_pending_guides()
            .iter()
            .filter(move |guide| {
                !drafts
                    .into_iter()
                    .flat_map(|g| g.iter().flatten())
                    .any(|drag| drag.id == guide.id)
            })
            .chain(drafts.into_iter().flat_map(|g| g.iter().flatten()))
    }

    pub(super) fn guides_locked(&self) -> bool {
        guides_locked_in(&self.cache)
    }

    pub(super) fn toggle_guides_locked(&mut self, cx: &mut Context<Self>) {
        let locked = !self.guides_locked();
        if locked {
            self.cache.insert("guides-locked".into(), json!(true));
            if self.input_router.ruler_guide_drag().is_some() {
                self.input_router.take_gesture();
            }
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
            || self.input_router.canvas_drag().is_some()
            || self.eyedropper.is_some()
            || self.point_on_handle(position)
        {
            return false;
        }
        let (x, y) = transform::camera_world(self.camera, position);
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
        let mut guides = self
            .input_router
            .ruler_guide_drag()
            .copied()
            .unwrap_or([None; 2]);
        guides[usize::from(horizontal)] = Some(desegnos_core::RulerGuide {
            id: Uuid::new_v4(),
            horizontal,
            position: snap_guide_position(origin, coord, 1.),
        });
        self.start_gesture(
            MouseButton::Left,
            super::input_router::GestureKind::RulerGuide(guides),
        );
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
            if self.input_router.ruler_guide_drag().is_some() {
                self.input_router.take_gesture();
            }
            let guides = self.committed_or_pending_guides().iter()
                .copied().filter(|item| item.id != id).collect();
            self.commit_ruler_guides(guides, cx);
        } else {
            let mut guides = [None; 2];
            guides[usize::from(horizontal)] = Some(guide);
            self.start_gesture(
                MouseButton::Left,
                super::input_router::GestureKind::RulerGuide(guides),
            );
        }
    }

    pub(super) fn clear_ruler_guides(&mut self, cx: &mut Context<Self>) {
        if self.input_router.ruler_guide_drag().is_some() {
            self.input_router.take_gesture();
        }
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
        if let Some(guides) = self.input_router.ruler_guide_drag_mut() {
            for guide in guides.iter_mut().flatten() {
                let (coordinate, origin) = if guide.horizontal { (y, oy) } else { (x, ox) };
                guide.position = snap_guide_position(origin, coordinate, step);
            }
        }
    }

    fn finish_guides(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        self.move_guides(e.position, e.modifiers.shift);
        let Some(session) = self.input_router.take_gesture() else {
            return;
        };
        let super::input_router::GestureKind::RulerGuide(drafts) = session.kind else {
            return;
        };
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
        if self.play.is_some(){self.cef_mouse_move(e,window,cx);return;}
        if self.vector_edit.is_some() && !self.input_router.canvas_drag().is_some_and(|d| d.pan) {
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
        if self.input_router.artwork_drag().is_some() {
            if !e.dragging() {
                self.cancel_active_gesture(window, cx);
                return;
            }
            if self.move_artwork_drag(e.position, e.modifiers.shift, e.modifiers.alt, cx) {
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
        if !self.hold_pan && !self.hold_zoom && self.input_router.canvas_drag().is_none() {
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
            }
            if self.active_custom_canvas_cursor().is_some() || self.custom_cursor_painted.get() {
                cx.notify();
            }
        }
        if self.input_router.ruler_guide_drag().is_some() {
            if !e.dragging() {
                self.input_router.take_gesture();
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
        if let Some(drag) = self.input_router.request_card_drag().cloned() {
            if !e.dragging() {
                if let Some(session) = self.input_router.take_gesture()
                    && let super::input_router::GestureKind::RequestCard(drag) = session.kind
                {
                    self.finish_request_draft_drag(&drag, cx);
                }
                cx.notify();
                return;
            }
            let (min_x, max_x, min_y, max_y) = drag.bounds;
            let nx = (drag.orig.0 + f64::from(e.position.x) - drag.start.0)
                .clamp(min_x, max_x.max(min_x));
            let ny = (drag.orig.1 + f64::from(e.position.y) - drag.start.1)
                .clamp(min_y, max_y.max(min_y));
            self.cache.insert(drag.key, json!([nx, ny]));
            cx.notify();
            return;
        }
        if !self.input_router.canvas_drag().is_some_and(|drag| drag.pan) {
            self.track_hover(e.position, cx);
        }
        if self.scrub_move(e, window, cx) {
            return;
        }
        if self.resize_dock(e, window, cx) {
            return;
        }
        if self.input_router.reference_resize_drag().is_some() {
            if !e.dragging() {
                self.input_router.take_gesture();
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
        if let Some((is_pan, session_button)) = self.input_router.active_gesture().and_then(|s| {
            match &s.kind {
                super::input_router::GestureKind::Canvas(drag) => Some((drag.pan, s.button)),
                _ => None,
            }
        }) && e.pressed_button != Some(session_button)
        {
            self.input_router.take_gesture();
            if !is_pan && self.display_project.is_some() {
                self.refresh();
            }
            cx.notify();
            return;
        }
        let (is_zoom, is_pan, should_preview, pan_xy) = {
            let Some(drag) = self.input_router.canvas_drag_mut() else {
                return;
            };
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
            let should_preview = !drag.zoom
                && !drag.pan
                && !drag.marquee
                && !matches!(drag.item, Some(DragItem::Draw(_) | DragItem::DeepLayoutPick(_) | DragItem::StackReorder(_)))
                && drag.dx.abs() + drag.dy.abs() > 2.;
            (
                drag.zoom,
                drag.pan,
                should_preview,
                (drag.camera[0] + drag.dx, drag.camera[1] + drag.dy),
            )
        };
        if let Some(plan) = self.input_router.canvas_drag()
            .and_then(|drag| self.prepare_document_drag_copy(drag))
            && let Some(drag) = self.input_router.canvas_drag_mut()
        {
            drag.document_copy = Some(Box::new(plan));
        }
        if is_zoom {
        } else if is_pan {
            self.pan_canvas(pan_xy.0, pan_xy.1);
        } else if should_preview {
            let live_preview = self
                .input_router
                .canvas_drag()
                .is_some_and(|drag| self.cef_canvas.can_preview(drag));
            if live_preview && self.display_project.is_none() {
                cx.notify();
                return;
            }
            self.queue_drag_preview(window, cx);
            cx.notify();
            return;
        }
        cx.notify();
    }

    pub(super) fn modifiers_changed(
        &mut self,
        e: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (changed_alt, past_slop) = if let Some(drag) = self.input_router.canvas_drag_mut()
            && drag.modifiers != e.modifiers
        {
            let changed_alt = drag.modifiers.alt != e.modifiers.alt;
            drag.modifiers = e.modifiers;
            super::gestures::sync_drag_copies(drag);
            let past_slop = !drag.zoom
                && !drag.pan
                && !drag.marquee
                && !matches!(
                    drag.item,
                    Some(DragItem::Draw(_) | DragItem::DeepLayoutPick(_) | DragItem::StackReorder(_))
                )
                && drag.dx.abs() + drag.dy.abs() > 2.;
            (changed_alt, past_slop)
        } else {
            return;
        };
        if let Some(plan) = self
            .input_router
            .canvas_drag()
            .and_then(|drag| self.prepare_document_drag_copy_with_slop(drag, true))
            && let Some(drag) = self.input_router.canvas_drag_mut()
        {
            drag.document_copy = Some(Box::new(plan));
        }
        if changed_alt && past_slop {
            let live_preview = self
                .input_router
                .canvas_drag()
                .is_some_and(|drag| self.cef_canvas.can_preview(drag));
            if live_preview {
                if self.display_project.is_some() {
                    self.display_project = None;
                    self.drag_preview_page = None;
                    self.refresh_canvas_current();
                }
            } else {
                self.queue_drag_preview(window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn refresh_active_drag_after_camera_change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let should_preview = self.input_router.canvas_drag().is_some_and(|drag| {
            !drag.zoom
                && !drag.pan
                && !drag.marquee
                && !matches!(
                    drag.item,
                    Some(DragItem::Draw(_) | DragItem::DeepLayoutPick(_) | DragItem::StackReorder(_))
                )
                && transform::drag_moved_past_slop(self.camera, drag, 2.)
        });
        if let Some(plan) = self
            .input_router
            .canvas_drag()
            .and_then(|drag| self.prepare_document_drag_copy(drag))
            && let Some(drag) = self.input_router.canvas_drag_mut()
        {
            drag.document_copy = Some(Box::new(plan));
        }
        if should_preview {
            let live_preview = self
                .input_router
                .canvas_drag()
                .is_some_and(|drag| self.cef_canvas.can_preview(drag));
            if !live_preview || self.display_project.is_some() {
                self.queue_drag_preview(window, cx);
            }
        }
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
            } else if let Some(drag) = s.input_router.canvas_drag()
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
                s.show_preview(preview, page);
                cx.notify();
            }
        });
        cx.notify();
    }

    pub(super) fn up_out(&mut self,e:&MouseUpEvent,window:&mut Window,cx:&mut Context<Self>){
        if self.play.is_some(){
            self.cef_cancel_play_pointer();
            return;
        }
        self.up(e,window,cx);
    }

    pub(super) fn up(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.play.is_some(){if self.cef_mouse_up(e,window,cx){cx.stop_propagation();}return;}
        if self.vector_edit.is_some()
            && e.button == MouseButton::Left
            && !self.input_router.canvas_drag().is_some_and(|d| d.pan)
        {
            self.vector_edit_mouse_up(e, cx);
            return;
        }
        if self.input_router.floating_panel_drag().is_some() || self.cef_mouse_up(e, window, cx) {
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
        if e.button == MouseButton::Left
            && self.finish_artwork_drag(e.position, e.modifiers.shift, e.modifiers.alt, window, cx)
        {
            return;
        }
        if e.button == MouseButton::Left
            && (self.finish_select_rotate_drag(e, window, cx)
                || self.finish_corner_radius_drag(e, window, cx)
                || self.finish_image_crop_drag(e, cx))
        {
            return;
        }
        if e.button == MouseButton::Left && self.input_router.ruler_guide_drag().is_some() {
            self.finish_guides(e, cx);
            return;
        }
        if self.input_router.request_card_drag().is_some()
            && let Some(session) = self.input_router.take_gesture()
            && let super::input_router::GestureKind::RequestCard(drag) = session.kind
        {
            self.finish_request_draft_drag(&drag, cx);
            cx.notify();
            return;
        }
        if self.input_router.reference_resize_drag().is_some() {
            self.finish_reference_resize(e.position, window, cx);
            return;
        }
        if self.input_router.canvas_drag().is_none() {
            return;
        }
        let Some(session) = self.input_router.take_gesture() else {
            return;
        };
        let super::input_router::GestureKind::Canvas(mut drag) = session.kind else {
            return;
        };
        drag.dx = f64::from(e.position.x - drag.start.x);
        drag.dy = f64::from(e.position.y - drag.start.y);
        drag.modifiers = e.modifiers;
        if let Some(DragItem::DeepLayoutPick(pick))=drag.item.as_ref() {
            if drag.dx.abs()+drag.dy.abs()<=2. {
                self.begin_deep_layout_pick((**pick).clone(),window,cx);
            }
            cx.notify();return;
        }
        if let Some(DragItem::StackReorder(plan))=drag.item.as_ref(){
            if drag.dx.abs()+drag.dy.abs()>2.{
                self.finish_stack_reorder(plan,transform::camera_world(drag.camera,e.position),cx);
            }else if let Some(target)=drag.click_select{
                self.replace_selected(Some(target));
            }
            cx.notify();return;
        }
        super::gestures::sync_drag_copies(&mut drag);
        if let Some(plan) = self.prepare_document_drag_copy(&drag) {
            drag.document_copy = Some(Box::new(plan));
        }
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
            for key in marquee_hit_keys_with(
                &self.hits,
                &drag,
                self.camera,
                |h| self.effective_hit_rect(h),
                |h| {
                    self.cef_canvas.is_hidden_in_dom((h.page, h.size), h.element.id)
                        || self.cef_canvas.is_invisible_in_dom((h.page, h.size), h.element.id)
                },
            ) {
                self.additional.insert(key);
            }
            if self.selected.is_none() {
                self.selected = self.additional.pop_first();
            }
        } else if !drag.pan && transform::drag_moved_past_slop(self.camera, &drag, 2.) {
            if self.capture_document_reference_drop(&drag,cx) { return; }
            if let Some(notice) = self.document_drop_rejection(&drag) {
                self.refresh();
                self.set_notice(notice, false, cx);
                return;
            }
            if drag.modifiers.alt && drag.resize.is_none() && drag.document_copy.is_some() {
                let (delta, _) = self.drag_translation(&drag);
                let keep_preview = match self.document_drag_copy_command(&drag, delta) {
                    Ok(Some(command)) => {
                        if let (Some((plan, origins, rehome_info)), Some(origin)) = (
                            self.active_document_drag_copy(&drag, delta),
                            drag.origins.first(),
                        ) {
                            self.cef_canvas.seed_copied_live_quads(
                                (origin.page, origin.size),
                                origins,
                                delta,
                                rehome_info.map(|(_, layout_origin)| layout_origin),
                            );
                            let mut ids = plan.roots().iter().copied().map(|id| (origin.page, id, origin.size));
                            self.selected = ids.next();
                            self.additional = ids.collect();
                            self.selected_items.clear();
                            self.reference = None;
                        }
                        self.commit_canvas_gesture(vec![command], true, window, cx);
                        self.released_selection.as_ref().is_some_and(|release| release.primary == self.selected)
                    }
                    Ok(None) => false,
                    Err(error) => {
                        self.set_notice(&error.to_string(), false, cx);
                        false
                    }
                };
                if !keep_preview && self.display_project.is_some() {
                    self.refresh();
                }
                cx.notify();
                return;
            }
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
            let dropped = drag.resize.is_none() && !drag.modifiers.alt
                && !drag.origins.iter().any(|hit| self.is_document_hit(hit));
            let moved = if dropped {
                self.dragged_moves(&drag)
            } else {
                vec![]
            };
            let converted = dropped && !self.reference_drops(&drag).is_empty();
            let commands = self.gesture_commands(&drag, true);
            if commands.is_empty() && self.has_logical_group_resize(&drag) {
                self.set_notice("Use Transform to resize this group without changing its layout.", false, cx);
            }
            let mut destinations = BTreeMap::new();
            if let [Command::MoveDocumentClipboard { page_id, size_id, .. }] = commands.as_slice() {
                destinations.extend(drag.origins.iter().map(|hit| (hit.element.id, (*page_id, *size_id))));
            }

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
            let boundary = drag.resize.is_some() || commands.len() > 1;
            self.commit_canvas_gesture_with_destinations(commands, boundary, destinations, window, cx);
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
        self.commit_canvas_gesture_with_destinations(commands, history_boundary, BTreeMap::new(), window, cx);
    }

    fn commit_canvas_gesture_with_destinations(
        &mut self,
        commands: Vec<Command>,
        history_boundary: bool,
        destinations: SelectionDestinations,
        _window: &mut Window,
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
                cx.notify();
                return;
            }
        };
        let before_move = if destinations.is_empty() {
            None
        } else {
            let before = (self.selected, self.additional.clone(), self.boundary);
            let after = selection_after_move(&before,&destinations);
            let changed = before != after;
            (self.selected,self.additional,self.boundary) = after;
            changed.then_some(before)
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
        for command in &commands {
            if let Command::PlaceDocumentLayers { page_id, size_id, placements } = command
                && let Some(index) = preview.page(*page_id).ok()
                    .and_then(|page| page.size(*size_id))
                    .and_then(|layout| layout.document_source())
                    .and_then(|code| code.layer_index().ok())
            {
                self.cef_canvas.project_document_placements((*page_id, *size_id), &index, placements);
            }
        }
        let mut released = if let Some(page) = preview_page {
            self.show_preview(preview, Some(page));
            self.released_geometry_preview = Some(page);
            ReleasedSelection::capture(self, self.canvas_project(), true)
        } else if let [Command::DuplicateDocumentLayers { page_id, .. }] = commands.as_slice() {
            self.show_preview(preview, Some(*page_id));
            self.released_geometry_preview = Some(*page_id);
            ReleasedSelection::capture(self, self.canvas_project(), true)
        } else {
            ReleasedSelection::capture(self, &preview, false)
        };
        released.before_move = before_move;
        let token = released.token;
        self.released_selection = Some(released);
        self.execute_validated_edits(commands, history_boundary, Some(token), cx);
    }
}

const RESIZE_HANDLE_HIT_RADIUS_PX: f64 = 10.;
const RESIZE_EDGE_HIT_HALF_PX: f64 = 7.;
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

#[cfg(test)]
fn layer_handle_at(rect: Rect, point: (f64, f64), tolerance: f64, elements: bool) -> Option<(i8, i8)> {
    if rect.width > 0. && rect.height > 0. {
        let cx = rect.x + rect.width / 2.;
        let cy = rect.y + rect.height / 2.;
        if (point.0 - cx).abs() < rect.width * 0.25 && (point.1 - cy).abs() < rect.height * 0.25 {
            return None;
        }
    }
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
        assert_eq!(select_rotate_corner_at(rect, (150., 140.), 1.), None);
        assert_eq!(select_rotate_corner_at(rect, (100., 100.), 1.), None);
        assert_eq!(select_rotate_corner_at(rect, (96., 96.), 1.), None);
        assert_eq!(select_rotate_corner_at(rect, (88., 88.), 1.), Some((-1, -1)));
        assert_eq!(select_rotate_corner_at(rect, (212., 192.), 1.), Some((1, 1)));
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
        let targets = self.selection();
        self.patch_style(&targets, cx, move |style| {
            style.fill = value.clone();
            style.references.fill = pinned_id;
        });
    }
    fn selection_fill(&self) -> String {
        let project = self.session.project();
        let fills = self
            .selection()
            .iter()
            .map(|hit| {
                let mut style = hit.element.style.clone();
                if let Some((size_width, code)) = project
                    .page(hit.page)
                    .ok()
                    .and_then(|page| page.size(hit.size))
                    .and_then(|size| Some((f64::from(size.width), size.code()?)))
                {
                    style = desegnos_core::CascadeLens::for_project(project, code, size_width)
                        .element_style(hit.element.id, &style);
                }
                super::properties::resolve_pinned_colour_styles(&mut style,&project.styles,
                    project.page(hit.page).ok().and_then(|p|p.appearance).unwrap_or(project.appearance)==desegnos_core::Appearance::Dark);
                style.fill.unwrap_or_default()
            })
            .collect::<BTreeSet<_>>();
        if fills.len() == 1 {
            fills.into_iter().next().unwrap_or_default()
        } else {
            String::new()
        }
    }
    fn selection_linked(&self) -> bool {
        let selection = self.selection();
        !selection.is_empty() && self.selection_link_definitions(&selection).iter().any(Option::is_some)
    }
    fn selection_linkable(&self) -> bool {
        let selection = self.selection();
        !selection.is_empty() && self.selection_link_definitions(&selection).iter().all(Option::is_none)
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
                .focusable()
                .tab_stop(true)
                .focus(move |s| s.border_color(hover.accent))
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
                    super::actions::shortcut_label(action)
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

    pub(super) fn resize_cursor_for_angle((x, y): (i8, i8), angle_rad: f64) -> gpui::CursorStyle {
        if angle_rad.abs() < 1e-4 {
            return Self::resize_cursor((x, y));
        }
        let base = f64::from(y).atan2(f64::from(x));
        match (((base + angle_rad).to_degrees() / 45.).round() as i32).rem_euclid(4) {
            0 => gpui::CursorStyle::ResizeLeftRight,
            1 => gpui::CursorStyle::ResizeUpLeftDownRight,
            2 => gpui::CursorStyle::ResizeUpDown,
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
        if let Some(quad) = self.selection_quad() {
            let to_screen = |(wx, wy): (f64, f64)| (x - LEFT + wx * zoom, y - TOP + wy * zoom);
            if quad.is_axis_aligned() {
                let bounds = quad.aabb();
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
                        .border_color(t.canvas_selection),
                );
            } else {
                let corners = [
                    to_screen(quad.corners[0]),
                    to_screen(quad.corners[1]),
                    to_screen(quad.corners[2]),
                    to_screen(quad.corners[3]),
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
            if edges && !ai_locked && quad.is_axis_aligned() {
                let (tl_x, tl_y) = to_screen(quad.corners[0]);
                let (br_x, br_y) = to_screen(quad.corners[2]);
                let left = tl_x.min(br_x);
                let top = tl_y.min(br_y);
                let width = (br_x - tl_x).abs();
                let height = (br_y - tl_y).abs();
                let inset = RESIZE_HANDLE_HIT_RADIUS_PX;
                let band = RESIZE_EDGE_HIT_HALF_PX * 2.;
                if width > inset * 2. + 2. {
                    for (name, ey) in [("n", top), ("s", top + height)] {
                        chrome = chrome.child(
                            div()
                                .id(SharedString::from(format!("layer-edge-{name}")))
                                .absolute()
                                .left(px((left + inset) as f32))
                                .top(px((ey - RESIZE_EDGE_HIT_HALF_PX) as f32))
                                .w(px((width - inset * 2.) as f32))
                                .h(px(band as f32))
                                .cursor(CursorStyle::ResizeUpDown),
                        );
                    }
                }
                if height > inset * 2. + 2. {
                    for (name, ex) in [("w", left), ("e", left + width)] {
                        chrome = chrome.child(
                            div()
                                .id(SharedString::from(format!("layer-edge-{name}")))
                                .absolute()
                                .left(px((ex - RESIZE_EDGE_HIT_HALF_PX) as f32))
                                .top(px((top + inset) as f32))
                                .w(px(band as f32))
                                .h(px((height - inset * 2.) as f32))
                                .cursor(CursorStyle::ResizeLeftRight),
                        );
                    }
                }
            }
            for (index, corner) in LAYER_CORNERS.into_iter().enumerate() {
                if ai_locked || !layer_handle_shown(corner, edges) {
                    continue;
                }
                let handle = self.layer_handles[index].clone();
                let focused = handle.is_focused(window);
                let (hx, hy) = to_screen(quad.handle_point(corner));
                let cursor = Self::resize_cursor_for_angle(corner, quad.top_edge_angle_rad());
                let hit_size = RESIZE_HANDLE_HIT_RADIUS_PX * 2.;
                chrome = chrome.child(
                    div()
                        .id(SharedString::from(format!(
                            "layer-handle-{}",
                            LAYER_NAMES[index]
                        )))
                        .absolute()
                        .left(px((hx - RESIZE_HANDLE_HIT_RADIUS_PX) as f32))
                        .top(px((hy - RESIZE_HANDLE_HIT_RADIUS_PX) as f32))
                        .w(px(hit_size as f32))
                        .h(px(hit_size as f32))
                        .cursor(cursor)
                        .flex()
                        .items_center()
                        .justify_center()
                        .track_focus(&handle)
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
                                .w(px(12.))
                                .h(px(12.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(focused, |d| {
                                    d.rounded(px(2.)).border_1().border_color(t.canvas_selection)
                                })
                                .child(
                                    div()
                                        .w(px(8.))
                                        .h(px(8.))
                                        .bg(rgb(0xffffff))
                                        .border_1()
                                        .border_color(t.canvas_selection)
                                        .rounded(px(1.)),
                                ),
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
                            (screen.x + if hx < 0 { 0. } else { screen.width } - RESIZE_HANDLE_HIT_RADIUS_PX) as f32
                        ))
                        .top(px(
                            (screen.y + if hy < 0 { 0. } else { screen.height } - RESIZE_HANDLE_HIT_RADIUS_PX) as f32,
                        ))
                        .w(px((RESIZE_HANDLE_HIT_RADIUS_PX * 2.) as f32))
                        .h(px((RESIZE_HANDLE_HIT_RADIUS_PX * 2.) as f32))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(cursor)
                        .track_focus(&handle)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, _: &MouseDownEvent, w, cx| {
                                s.start_gesture(
                                    MouseButton::Left,
                                    super::input_router::GestureKind::ReferenceResize(
                                        super::input_router::ReferenceResizeDrag {
                                            item: origin.clone(),
                                            hx,
                                            hy,
                                        },
                                    ),
                                );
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
                        }))
                        .child(
                            div()
                                .w(px(10.))
                                .h(px(10.))
                                .bg(rgb(0xffffff))
                                .border_1()
                                .border_color(if focused {
                                    t.canvas_selection
                                } else {
                                    t.annotation
                                })
                                .rounded(px(2.)),
                        ),
                );
            }
        }
        if let Some(redlines) = self.render_alt_redlines(window) {
            chrome = chrome.child(redlines);
        }
        if let Some(badge) = self.render_select_rotate_badge() {
            chrome = chrome.child(badge);
        }
        if self.vector_edit.is_none()
            && let Some(handles) = self.render_corner_radius_handles(window, cx)
        {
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
                if s.input_router.canvas_drag().is_none() {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|s, _, _, cx| {
                if !s.input_router.has_active_gesture() {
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

    pub(super) fn clear_canvas_hover_over_toolbar(&mut self, cx: &mut Context<Self>) {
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
            || self.input_router.has_active_gesture()
            || self.image_crop.is_some()
            || self.input_router.overlays.open_element_request().is_some()
            || self.request_draft.is_some()
            || self.play.is_some()
            || self.inline_text.is_some()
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
        let selection=self.selection();
        let combine=self.vector_combine_available(&selection);
        let count = selection.len();
        let wide = count >= 3;
        let layout = selection_bar_layout(
            screen,
            view_width,
            view_height,
            wide,
            self.presenting(),
            self.show_rulers,
            transforming,
            combine,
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
                    if s.properties_busy() && !matches!(event, ColorPickerEvent::Hover(None)) {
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
                if s.input_router.canvas_drag().is_none() {
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_mouse_move(cx.listener(|s, _, _, cx| {
                if !s.input_router.has_active_gesture() {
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
        if combine {
            bar=bar.child(self.bar_button("selection-combine".into(),Some(70.),true,
                div().text_size(px(11.)).child("Combine"),|s,w,cx|{
                    s.open_context_menu(w.mouse_position(),false,w);
                    s.cache.insert("combine-menu".into(),json!(true));
                    s.cache.insert("context-menu-cursor".into(),json!(0));
                    cx.notify();
                },cx));
        }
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
        .tooltip(bar_tooltip(super::actions::action_tooltip("transformTool","Transform")));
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
            false,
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
        self.snap_point_with_guides(point, size, None).0
    }

    pub(super) fn snap_point_with_guides(
        &self,
        point: (f64, f64),
        size: Option<Uuid>,
        exclude_element: Option<Uuid>,
    ) -> ((f64, f64), [Option<f64>; 2]) {
        let grid = &self.session.project().grid_settings;
        if !grid.snap {
            return (point, [None, None]);
        }
        let mut targets = super::snap_solver::SnapTargets::default();
        let (x_guides, y_guides) = self.ruler_guide_targets();
        targets.x_guides = x_guides;
        targets.y_guides = y_guides;
        if grid.snap_elements {
            for hit in &self.hits {
                if !hit.painted
                    || size.is_some_and(|sid| hit.size != sid)
                    || exclude_element == Some(hit.element.id)
                {
                    continue;
                }
                let quad = self.snap_quad_for(hit);
                targets.add_quad(&quad);
                if let ElementKind::Path { path } = &hit.element.kind {
                    let unrotated = quad.unrotated_rect_about_center();
                    let center = (
                        unrotated.x + unrotated.width * 0.5,
                        unrotated.y + unrotated.height * 0.5,
                    );
                    for node in path.to_world_nodes(unrotated) {
                        let fx = if hit.element.style.flip_x {
                            2.0 * center.0 - node.x
                        } else {
                            node.x
                        };
                        let fy = if hit.element.style.flip_y {
                            2.0 * center.1 - node.y
                        } else {
                            node.y
                        };
                        let (vx, vy) = super::selection_items::rotate_point_deg(
                            (fx, fy),
                            center,
                            hit.element.rotation,
                        );
                        targets.add_point((vx, vy));
                    }
                }
            }
        }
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
            targets.add_rect(boundary.rect());
        }
        let options = super::snap_solver::SnapOptions {
            grid: grid.clone(),
            grid_axes: self.grid_axes(size),
            tolerance: 6. / self.camera[2].max(0.01),
            bypass: false,
        };
        super::snap_solver::solve_point(point, &targets, &options)
    }
    pub(super) fn move_reference_resize(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.input_router.reference_resize_drag().cloned() else {
            return;
        };
        let (item, hx, hy) = (drag.item, drag.hx, drag.hy);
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
        if self.input_router.reference_resize_drag().is_none() {
            return;
        }
        let Some(session) = self.input_router.take_gesture() else {
            return;
        };
        let super::input_router::GestureKind::ReferenceResize(drag) = session.kind else {
            return;
        };
        let (item, hx, hy) = (drag.item, drag.hx, drag.hy);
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
        if !self.additional_boundaries.is_empty() {
            return false;
        }
        self.focused_duplicate_layout().is_some_and(|(page, _)| {
            let project = self.session.project();
            project.page(page).is_ok_and(|page| {
                if page.output == desegnos_core::OutputType::Slide && page.sizes.len() == 1 {
                    project.pages.len() < desegnos_core::limits::MAX_PAGES
                } else {
                    page.sizes.len() < desegnos_core::limits::MAX_PAGE_SIZES
                }
            })
        })
    }
    fn point_on_handle(&self, position: Point<Pixels>) -> bool {
        let [x, y, zoom] = self.camera;
        let px = f64::from(position.x) - LEFT;
        let py = f64::from(position.y) - TOP;
        let mut boxes = vec![];
        if self.artwork_handle_at(transform::camera_world(self.camera, position)) {
            return true;
        }
        if !self.request_locks_selection()
            && let Some(quad) = self.selection_quad()
            && {
                let world = transform::camera_world(self.camera, position);
                quad.handle_at(
                    world,
                    RESIZE_HANDLE_HIT_RADIUS_PX / zoom,
                    !self.selection().is_empty(),
                )
                .is_some()
                    || (self.tool == "select"
                        && !self.selection().is_empty()
                        && quad.rotate_corner_at(world, zoom).is_some())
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
            .find(|h| h.painted && h.contains_world((x, y)) && (!h.element.meta.document_compound || self.hit_test_pen_view(h,(x,y),self.camera[2]).is_some()))
            .map(|h| (h.page, h.element.id, h.size))
    }
    pub(super) fn context_click(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.play.is_some(){if self.cef_play_mouse_down(e,window){cx.stop_propagation();}return;}

        self.cef_canvas.cancel_deep_layout_pick();
        self.input_router.overlays.close_canvas_context_menu();
        if self.home
            || self.modal.is_some()
            || matches!(self.panel, Some("settings" | "menu"))
            || self.preview_cef.is_some()
            || self.presenting()
        {
            return;
        }
        if self.defer_inline_exit(super::canvas_pane::InlineExitAction::Context(e.clone()),cx){cx.stop_propagation();return;}
        window.focus(&self.focus);
        if self.width_preview.take().is_some() {
            self.refresh();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let (x, y) = transform::camera_world(self.camera, e.position);
        if self.tool == "select" && e.modifiers.alt && self.input_router.has_active_gesture() {
            cx.stop_propagation(); return;
        }
        if self.tool == "select" && e.modifiers.alt && !self.hold_pan && !self.hold_zoom
            && self.play.is_none() && self.inline_text.is_none()
            && let Some((page, size)) = self.boundary_at(x,y)
        {
            self.open_layer_stack(e.position, (x,y), (page,size.id), window, cx);
            cx.stop_propagation();
            return;
        }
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
        self.cache.remove("combine-menu");
        self.input_router.overlays.push(
            super::input_router::OverlaySurface::CanvasContextMenu(CanvasMenu {
                position,
                artwork,
                stack: None,
            }),
        );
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

    fn open_layer_stack(&mut self, position: Point<Pixels>, world: (f64,f64),
        artboard: (Uuid,Uuid), window: &mut Window, cx: &mut Context<Self>) {
        if self.active_layout_in(self.canvas_project()).map(|(p,s)|(p.id,s.id)) != Some(artboard) {
            self.activate_boundary_without_selection(artboard.0,artboard.1);
            self.refresh();
        }
        self.cef_canvas.clear_pending_picks();
        self.hovered_layer = None;
        let project = self.session.project().id;
        let revision = self.session.project().revision;
        let epoch = self.input_router.tab_epoch();
        let generation=Uuid::new_v4();
        self.cache.remove("ruler-menu");
        self.cache.remove("combine-menu");
        self.cache.remove("context-menu-cursor");
        self.input_router.overlays.push(super::input_router::OverlaySurface::CanvasContextMenu(
            CanvasMenu { position, artwork:false, stack:Some(LayerStackMenu {
                generation, artboard, world, project, revision, epoch, request:None, loading:true,
                failed:false, candidates:Vec::new(), cursor:None, scroll:gpui::ScrollHandle::new(),
            }) }
        ));
        window.focus(&self.context_handles[0]);
        self.cef_request_layer_stack();
        cx.notify();
        cx.spawn_in(window, async move |app,cx| {
            for _ in 0..100 {
                Timer::after(std::time::Duration::from_millis(30)).await;
                let pending = app.update_in(cx, |view,_,_| {
                    let matches = view.input_router.overlays.canvas_context_menu()
                        .and_then(|m|m.stack.as_ref()).is_some_and(|s|
                            s.loading && s.generation==generation);
                    if matches { view.cef_request_layer_stack(); }
                    matches
                });
                if !matches!(pending,Ok(true)) { return; }
            }
            let _ = app.update_in(cx, |view,_,cx| {
                if let Some(s) = view.input_router.overlays.canvas_context_menu_mut()
                    .and_then(|m|m.stack.as_mut())
                    && s.loading && s.generation==generation
                { s.loading=false; s.failed=true; cx.notify(); }
            });
        }).detach();
    }

    pub(super) fn finish_layer_stack(&mut self, request: u64, artboard:(Uuid,Uuid),
        revision: Option<u64>, ids: Vec<String>, cx: &mut Context<Self>) {
        let Some(stack) = self.input_router.overlays.canvas_context_menu().and_then(|m|m.stack.as_ref()) else { return; };
        if !stack.loading || stack.request != Some(request) || stack.artboard != artboard
            || stack.project != self.session.project().id || stack.epoch != self.input_router.tab_epoch()
            || stack.revision != self.session.project().revision
        { return; }
        if revision.is_some_and(|r| r != stack.revision) {
            if let Some(stack)=self.input_router.overlays.canvas_context_menu_mut().and_then(|m|m.stack.as_mut()) {
                stack.request=None;
            }
            return;
        }
        let mut seen = BTreeSet::new();
        let candidates = ids.into_iter().filter_map(|raw| {
            let id = Uuid::parse_str(raw.strip_prefix("d-").unwrap_or(&raw)).ok()?;
            if !seen.insert(id) { return None; }
            let target = (artboard.0,id,artboard.1);
            let hit = self.hit_for_target(target)?;
            (!self.is_dormant_hit(hit)).then_some(target)
        }).collect::<Vec<_>>();
        if let Some(stack) = self.input_router.overlays.canvas_context_menu_mut().and_then(|m|m.stack.as_mut()) {
            stack.cursor = (!candidates.is_empty()).then_some(0);
            stack.candidates = candidates;
            stack.loading = false;
            stack.failed = false;
            cx.notify();
        }
    }

    fn select_layer_stack_target(&mut self, target:(Uuid,Uuid,Uuid), window:&mut Window, cx:&mut Context<Self>) {
        if self.hit_for_target(target).is_some_and(|hit| hit.painted && !self.is_dormant_hit(hit)
            && !self.cef_canvas.is_hidden_in_dom((hit.page,hit.size),hit.element.id)
            && !self.cef_canvas.is_invisible_in_dom((hit.page,hit.size),hit.element.id)) {
            self.set_selected_element(target);
            self.boundary=Some((target.0,target.2));
            self.clear_links();
        }
        self.input_router.overlays.close_canvas_context_menu();
        window.focus(&self.focus);
        cx.notify();
    }

    fn layer_stack_key(&mut self, e:&KeyDownEvent, window:&mut Window, cx:&mut Context<Self>) {
        let key=normalized(e.keystroke.key.as_str());
        if matches!(key.as_str(),"escape"|"tab") {
            self.input_router.overlays.close_canvas_context_menu();
            window.focus(&self.focus);
            cx.stop_propagation(); cx.notify(); return;
        }
        let Some(stack)=self.input_router.overlays.canvas_context_menu_mut().and_then(|m|m.stack.as_mut()) else {return;};
        if matches!(key.as_str(),"enter"|"space") && !e.keystroke.modifiers.control && !e.keystroke.modifiers.platform && !e.keystroke.modifiers.alt {
            if let Some(target)=stack.cursor.and_then(|i|stack.candidates.get(i)).copied() {
                self.select_layer_stack_target(target,window,cx);
            }
            cx.stop_propagation(); return;
        }
        if let Some(next)=Self::menu_move(stack.candidates.len(),stack.cursor,key.as_str()) {
            stack.cursor=Some(next); stack.scroll.scroll_to_item(next); cx.notify();
        }
        cx.stop_propagation();
    }

    fn context_entries(&self) -> Vec<(&'static str, bool)> {
        if self.cache.get("combine-menu").and_then(Value::as_bool)==Some(true){
            return vec![("boolean-union",true),("boolean-subtract",true),("boolean-intersect",true),("boolean-exclude",true),("boolean-back",true)];
        }
        if self
            .input_router
            .overlays
            .canvas_context_menu()
            .is_some_and(|menu| menu.artwork)
        {
            let crop_ok = self.artwork_crop_target().is_some();
            return artwork_transform::Mode::ALL
                .into_iter()
                .map(|mode| (mode.label(), mode != artwork_transform::Mode::Crop || crop_ok))
                .collect();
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
        let same_page = !selection.is_empty()
            && selection
                .iter()
                .all(|hit| hit.page == selection[0].page && hit.size == selection[0].size);
        let ungroup = self.ungroup_target().is_some();
        let focused_boundary = self.boundary.is_some();
        let mut entries=vec![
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
        ];
        if self.vector_combine_available(&selection){entries.insert(9,("combine",true));}
        entries
    }

    fn context_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.input_router.overlays.canvas_context_menu().is_some_and(|m|m.stack.is_some()) {
            self.layer_stack_key(e,window,cx); return;
        }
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
            self.input_router.overlays.close_canvas_context_menu();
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
        if matches!(action,"combine"|"boolean-back"){
            if action=="combine"{self.cache.insert("combine-menu".into(),json!(true));}else{self.cache.remove("combine-menu");}
            self.cache.insert("context-menu-cursor".into(),json!(0));cx.notify();return;
        }
        self.cache.remove("combine-menu");
        let artwork = self.input_router.overlays.canvas_context_menu().is_some_and(|menu|menu.artwork);
        self.input_router.overlays.close_canvas_context_menu();
        self.cache.remove("ruler-menu");
        self.cache.remove("context-menu-cursor");
        window.focus(&self.focus);
        if artwork {
            if let Some(mode) = artwork_transform::Mode::ALL.into_iter().find(|mode| mode.label() == action) {
                if mode == artwork_transform::Mode::Crop && self.artwork_crop_target().is_none() {
                    self.set_notice("Select a single unlocked image to crop.", false, cx);
                } else {
                    self.artwork_mode = mode;
                    self.update_artwork_hover(window.mouse_position(), cx);
                }
            }
        } else if let Some(op)=match action{
            "boolean-union"=>Some(desegnos_core::BooleanCombine::Union),
            "boolean-subtract"=>Some(desegnos_core::BooleanCombine::Subtract),
            "boolean-intersect"=>Some(desegnos_core::BooleanCombine::Intersect),
            "boolean-exclude"=>Some(desegnos_core::BooleanCombine::Exclude),
            _=>None,
        }{self.combine_vectors(op,cx);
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
        let menu = self.input_router.overlays.canvas_context_menu()?;
        let position = menu.position;
        let viewport = window.viewport_size();
        let width = px(crate::ui::CONTEXT_MENU_WIDTH);
        let rows = menu.stack.as_ref().map_or_else(||self.context_entries().len(),|s|s.candidates.len().max(1)) as f32;
        let height = px(rows * crate::ui::CONTEXT_MENU_ROW_HEIGHT + (rows - 1.) + 10.)
            .min(if menu.stack.is_some() { px(360.).min((viewport.height-px(16.)).max(px(40.))) } else { viewport.height });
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
        if let Some(stack)=self.input_router.overlays.canvas_context_menu().and_then(|m|m.stack.as_ref()) {
            let frame=div().id("canvas-layer-stack").absolute().left(bounds.origin.x).top(bounds.origin.y)
                .w(bounds.size.width).h(bounds.size.height).p(px(4.)).flex().flex_col().gap(px(1.));
            let mut menu=popup_surface(frame,crate::theme::RADIUS_LG,cx)
                .track_focus(&self.context_handles[0])
                .on_mouse_down_out(cx.listener(|s,_,window,cx| {
                    if s.input_router.overlays.close_canvas_context_menu() {
                        if s.context_handles[0].is_focused(window) { window.focus(&s.focus); }
                        cx.notify();
                    }
                }))
                .on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle,|_,_,cx|cx.stop_propagation())
                .on_mouse_down(MouseButton::Right,|_,_,cx|cx.stop_propagation())
                .occlude()
                .on_scroll_wheel(|_,_,cx|cx.stop_propagation())
                .on_key_down(cx.listener(Self::context_key));
            let mut rows=div().id("canvas-layer-stack-rows").flex_1().min_h(px(0.)).w_full()
                .flex().flex_col().gap(px(1.)).overflow_y_scroll().track_scroll(&stack.scroll);
            if stack.candidates.is_empty() {
                let text=if stack.loading {"Loading…"} else if stack.failed {"Canvas unavailable"} else {"No visible layers"};
                rows=rows.child(div().px(px(8.)).h(px(crate::ui::CONTEXT_MENU_ROW_HEIGHT))
                    .flex().items_center().text_size(px(crate::theme::TEXT_SM)).text_color(crate::theme::tokens(cx).muted).child(text));
            }
            for (index,target) in stack.candidates.iter().copied().enumerate() {
                let Some(hit)=self.hit_for_target(target) else {continue;};
                let title=hit.element.label();
                let label=if !hit.editable || self.request_locks_layer(hit.page,hit.size,hit.element.id) {"Locked"} else {""};
                let checked=self.selected==Some(target)||self.additional.contains(&target);
                let row=crate::ui::context_menu_row(format!("stack-layer-{}",target.1),title,label,Some(checked),cx)
                    .flex_none().cursor_pointer()
                    .when(stack.cursor==Some(index),|d|d.bg(crate::theme::tokens(cx).selected))
                    .hover(|d|d.bg(crate::theme::tokens(cx).selected))
                    .on_hover(cx.listener(move |s,hovered:&bool,_,cx| {
                        if *hovered && let Some(stack)=s.input_router.overlays.canvas_context_menu_mut().and_then(|m|m.stack.as_mut()) {
                            stack.cursor=Some(index); cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |s,_,window,cx|s.select_layer_stack_target(target,window,cx)));
                rows=rows.child(row);
            }
            menu=menu.child(rows);
            return Some(menu.into_any_element());
        }
        let items = self.context_entries();
        let artwork = self
            .input_router
            .overlays
            .canvas_context_menu()
            .is_some_and(|menu| menu.artwork);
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
                if s.input_router.overlays.close_canvas_context_menu() {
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

#[cfg(test)]
const SELECT_ROTATE_REACH: f64 = 25.;

#[cfg(test)]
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
        let next = if self.input_router.overlays.canvas_context_menu().is_none()
            && self.play.is_none()
            && !self.request_locks_selection()
            && !self.selection().is_empty()
            && self.input_router.corner_radius_drag().is_none()
            && self.image_crop.is_none()
            && let Some(quad) = self.selection_quad()
            && let Some(corner) = {
                let world = transform::camera_world(self.camera, position);
                quad.rotate_corner_at(world, self.camera[2])
            }
        {
            Some(artwork_transform::Pointer::Rotate(
                rotate_corner_angle(corner) + quad.top_edge_angle_rad(),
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
        let Some(quad) = self.selection_quad() else {
            return false;
        };
        let world = transform::camera_world(self.camera, e.position);
        let Some(corner) = quad.rotate_corner_at(world, self.camera[2]) else {
            return false;
        };
        let selection = self.selection();
        let selected_roots = selection.iter().filter(|hit| {
            hit.editable
                && !selection.iter().any(|other| {
                    other.page == hit.page
                        && other.size == hit.size
                        && other.element.id != hit.element.id
                        && transform::contains(&other.element, hit.element.id)
                })
        }).cloned().collect::<Vec<_>>();
        let Some(roots) = self.document_motion_origins(&selected_roots) else {
            self.set_notice("The group needs settled artwork before rotating.", false, cx);
            return true;
        };
        let origins: Vec<super::input_router::SelectRotateOrigin> = roots.iter()
            .map(|hit| {
                let document_quad = if self.is_document_hit(hit) {
                    Some(self.cef_canvas.live_quad((hit.page, hit.size), hit.element.id)
                        .filter(|quad| artwork_transform::document_delta(
                            quad, desegnos_core::ArtworkTransform::IDENTITY,
                        ).is_some())?)
                } else { None };
                let rotation = document_quad.map_or(hit.element.rotation, |quad| {
                    let angle = quad.matrix[1].atan2(quad.matrix[0]).to_degrees();
                    (angle + 180.).rem_euclid(360.) - 180.
                });
                Some(super::input_router::SelectRotateOrigin {
                    page: hit.page, size: hit.size, id: hit.element.id,
                    rotation, next_rotation: rotation,
                    flip_x: hit.element.style.flip_x, flip_y: hit.element.style.flip_y,
                    document_quad,
                })
            })
            .collect::<Option<Vec<_>>>().unwrap_or_default();
        if origins.is_empty() {
            return false;
        }
        let pivot = match origins.as_slice() {
            [origin] => origin.document_quad.map(|q| {
                q.map_local_point(q.local_size.0*q.origin_frac.0,q.local_size.1*q.origin_frac.1)
            }).unwrap_or_else(||quad.center()),
            _ => quad.center(),
        };
        let start_angle = transform::pointer_angle_degrees(pivot, world);
        let initial_angle = origins[0].rotation;
        self.start_gesture(
            MouseButton::Left,
            super::input_router::GestureKind::SelectRotate(
                super::input_router::SelectRotateDrag {
                    source_revision: self.session.project().revision,
                    pivot,
                    start_angle,
                    angle: initial_angle,
                    origins,
                },
            ),
        );
        self.artwork_hover = Some(artwork_transform::Pointer::Rotate(rotate_corner_angle(
            corner,
        )));
        self.reference = None;
        self.pointer = None;
        cx.notify();
        true
    }

    fn select_rotate_commands(
        &self,
        drag: &super::input_router::SelectRotateDrag,
        world: (f64, f64),
        snap: bool,
        commit_document: bool,
    ) -> (desegnos_core::Result<Vec<Command>>, f64) {
        let raw_delta = transform::pointer_angle_degrees(drag.pivot, world) - drag.start_angle;
        let single = drag.origins.len() == 1;
        let multi_delta = if snap {
            (raw_delta / 15.).round() * 15.
        } else {
            (raw_delta * 10.).round() / 10.
        };
        let mut pages: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
        let mut source = BTreeMap::<(Uuid, Uuid), Vec<(Uuid, desegnos_core::ArtworkTransform)>>::new();
        let mut display_angle = 0.;
        for (index, origin) in drag.origins.iter().enumerate() {
            let next = if single {
                transform::snapped_rotation_degrees(origin.rotation, raw_delta, snap)
            } else {
                transform::snapped_rotation_degrees(origin.rotation, multi_delta, false)
            };
            if index == 0 {
                display_angle = if single { next } else { multi_delta };
            }
            if (next - origin.rotation).abs() > 1e-6 {
                if let Some(quad) = &origin.document_quad {
                    if !commit_document { continue; }
                    let world = desegnos_core::ArtworkTransform::rotate(next - origin.rotation).about(drag.pivot);
                    let Some(matrix) = artwork_transform::document_delta(quad, world) else {
                        return (Err(desegnos_core::Error("This artwork can't rotate in its current plane.".into())), display_angle);
                    };
                    source.entry((origin.page, origin.size)).or_default().push((origin.id, matrix));
                } else {
                    pages.entry(origin.page).or_default().push(ElementPatch {
                        id: origin.id, rotation: Some(next), size_id: Some(origin.size),
                        ..Default::default()
                    });
                }
            }
        }
        let mut commands: Vec<_> = pages
            .into_iter()
            .map(|(page_id, patches)| Command::UpdateElements { page_id, patches })
            .collect();
        let document = source.into_iter().map(|((page, size), matrices)| {
            self.session.project().plan_document_artwork_transform(page, size, &matrices)
        }).collect::<desegnos_core::Result<Vec<_>>>();
        match document {
            Ok(layouts) => {
                if !layouts.is_empty() { commands.push(Command::ApplyCodeDrafts { layouts }); }
                (Ok(commands), display_angle)
            }
            Err(error) => (Err(error), display_angle),
        }
    }

    pub(super) fn select_rotate_web_draft(&self, (page, size): (Uuid, Uuid)) -> Vec<(Uuid, String)> {
        let Some(drag) = self.input_router.select_rotate_drag() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for origin in &drag.origins {
            if origin.page != page || origin.size != size {
                continue;
            }
            let mut delta = origin.next_rotation - origin.rotation;
            if let Some(quad) = &origin.document_quad {
                let world = desegnos_core::ArtworkTransform::rotate(delta).about(drag.pivot);
                if let Some(matrix) = artwork_transform::document_delta(quad, world) {
                    out.push((origin.id, matrix.css()));
                }
                continue;
            }
            if origin.flip_x ^ origin.flip_y {
                delta = -delta;
            }
            out.push((origin.id, format!("rotate({delta}deg)")));
        }
        out
    }

    fn move_select_rotate_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(drag_snapshot) = self.input_router.select_rotate_drag().cloned() else {
            return false;
        };
        if !e.dragging() {
            self.input_router.take_gesture();
            self.artwork_hover = None;
            if self.display_project.is_some() {
                self.refresh();
            }
            cx.notify();
            return true;
        }
        let world = transform::camera_world(self.camera, e.position);
        let (commands, angle) =
            self.select_rotate_commands(&drag_snapshot, world, e.modifiers.shift, false);
        let commands = commands.unwrap_or_default();
        let raw_delta =
            transform::pointer_angle_degrees(drag_snapshot.pivot, world) - drag_snapshot.start_angle;
        let single = drag_snapshot.origins.len() == 1;
        let multi_delta = if e.modifiers.shift {
            (raw_delta / 15.).round() * 15.
        } else {
            (raw_delta * 10.).round() / 10.
        };
        let cef_handles_all = !drag_snapshot.origins.is_empty()
            && self.cef_canvas.live_layout().is_some_and(|(page, size)| {
                drag_snapshot
                    .origins
                    .iter()
                    .all(|o| o.page == page && o.size == size)
            });
        if let Some(drag) = self.input_router.select_rotate_drag_mut() {
            drag.angle = angle;
            for origin in &mut drag.origins {
                origin.next_rotation = if single {
                    transform::snapped_rotation_degrees(
                        origin.rotation,
                        raw_delta,
                        e.modifiers.shift,
                    )
                } else {
                    transform::snapped_rotation_degrees(origin.rotation, multi_delta, false)
                };
            }
        }
        let (px, py) = drag_snapshot.pivot;
        let rad = (world.1 - py).atan2(world.0 - px) + 3. * std::f64::consts::FRAC_PI_4;
        self.artwork_hover = Some(artwork_transform::Pointer::Rotate(rad));
        if cef_handles_all {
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
        if self.input_router.select_rotate_drag().is_none() {
            return false;
        }
        let Some(session) = self.input_router.take_gesture() else {
            return false;
        };
        let super::input_router::GestureKind::SelectRotate(drag) = session.kind else {
            return false;
        };
        let world = transform::camera_world(self.camera, e.position);
        let changed = drag.origins.iter().any(|origin| origin.document_quad.is_some())
            && self.session.project().revision != drag.source_revision;
        if changed {
            self.set_notice("The document changed during rotation. Drag the handle again.", false, cx);
        } else {
            let (commands, _) = self.select_rotate_commands(&drag, world, e.modifiers.shift, true);
            match commands {
                Ok(commands) if !commands.is_empty() => self.commit_canvas_gesture(commands, true, window, cx),
                Ok(_) if self.display_project.is_some() => self.refresh(),
                Ok(_) => {},
                Err(error) => self.set_notice(&error.to_string(), false, cx),
            }
        }
        self.update_select_rotate_hover(e.position, cx);
        cx.notify();
        true
    }

    fn render_select_rotate_badge(&self) -> Option<Div> {
        let drag = self.input_router.select_rotate_drag()?;
        let angle = drag.angle;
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
            || self.input_router.has_active_gesture()
            || self.image_crop.is_some()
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
        drag: &super::input_router::CornerRadiusDrag,
        position: Point<Pixels>,
        shift: bool,
    ) -> Option<(Command, desegnos_core::CornerRadii, f64)> {
        let (_, element) = self.session.project().element(drag.element)?;
        let delta_world = (
            (f64::from(position.x) - drag.start.0) / self.camera[2],
            (f64::from(position.y) - drag.start.1) / self.camera[2],
        );
        let radii =
            transform::apply_corner_radius_drag(drag.initial, drag.rect, drag.corner, delta_world, shift);
        let mut style = element.style.clone();
        transform::apply_radii_to_style(&mut style, radii);
        let value = drag.corner.value(radii);
        Some((
            Command::UpdateElements {
                page_id: drag.page,
                patches: vec![ElementPatch {
                    id: drag.element,
                    style: Some(style),
                    size_id: Some(drag.size),
                    ..Default::default()
                }],
            },
            radii,
            value,
        ))
    }

    fn move_corner_radius_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(drag_snapshot) = self.input_router.corner_radius_drag().cloned() else {
            return false;
        };
        if !e.dragging() {
            self.input_router.take_gesture();
            if self.display_project.is_some() {
                self.refresh();
            }
            cx.notify();
            return true;
        }
        if let Some((cmd, _, value)) =
            self.corner_radius_drag_command(&drag_snapshot, e.position, e.modifiers.shift)
        {
            if let Some(drag) = self.input_router.corner_radius_drag_mut() {
                drag.value = value;
            }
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
        if self.input_router.corner_radius_drag().is_none() {
            return false;
        }
        let Some(session) = self.input_router.take_gesture() else {
            return false;
        };
        let super::input_router::GestureKind::CornerRadius(drag) = session.kind else {
            return false;
        };
        if let Some((cmd, radii, _)) =
            self.corner_radius_drag_command(&drag, e.position, e.modifiers.shift)
            && radii != drag.initial
        {
            self.commit_canvas_gesture(vec![cmd], true, window, cx);
        } else if self.display_project.is_some() {
            self.refresh();
        }
        cx.notify();
        true
    }

    fn render_corner_radius_handles(&self, window: &Window, cx: &Context<Self>) -> Option<Div> {
        let active_drag = self.input_router.corner_radius_drag();
        if self.tool != "select"
            || (self.input_router.has_active_gesture() && active_drag.is_none())
            || self.play.is_some()
            || self.modal.is_some()
            || self.request_locks_selection()
            || self.image_crop.is_some()
        {
            return None;
        }
        let selection = self.selection();
        let [hit] = selection.as_slice() else {
            return None;
        };
        if !hit.editable || hit.element.meta.document_icon || hit.element.meta.document_parametric.is_some() || !transform::supports_corner_radius_handles(&hit.element.kind)
            || !self.document_corner_handles_safe(hit)
        {
            return None;
        }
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
        let quad = self.scene_quad_for(hit);
        let [x, y, zoom] = self.camera;
        let screen_w = (quad.corners[1].0 - quad.corners[0].0)
            .hypot(quad.corners[1].1 - quad.corners[0].1)
            * zoom;
        let screen_h = (quad.corners[3].0 - quad.corners[0].0)
            .hypot(quad.corners[3].1 - quad.corners[0].1)
            * zoom;
        if screen_w < transform::CORNER_RADIUS_MIN_SCREEN_SIZE
            || screen_h < transform::CORNER_RADIUS_MIN_SCREEN_SIZE
        {
            return None;
        }
        let radii = hit.element.style.effective_radii();
        let page = hit.page;
        let size = hit.size;
        let element_id = hit.element.id;
        let rect = quad.unrotated_rect_about_center();
        let active_corner = active_drag.map(|d| d.corner);
        let (lw, lh) = quad.local_size;
        let mut layer = div().absolute().inset_0();
        for corner in transform::CornerRadiusHandle::ALL {
            let current_r = corner.value(radii);
            let ux_scale = (quad.corners[1].0 - quad.corners[0].0)
                .hypot(quad.corners[1].1 - quad.corners[0].1)
                / lw.max(1.);
            let uy_scale = (quad.corners[3].0 - quad.corners[0].0)
                .hypot(quad.corners[3].1 - quad.corners[0].1)
                / lh.max(1.);
            let min_inset_x = (14.0 / (zoom * ux_scale).max(0.05)).min(lw * 0.35);
            let min_inset_y = (14.0 / (zoom * uy_scale).max(0.05)).min(lh * 0.35);
            let inset_x = current_r.max(min_inset_x).min(lw * 0.45);
            let inset_y = current_r.max(min_inset_y).min(lh * 0.45);
            let lx = match corner {
                transform::CornerRadiusHandle::TopLeft
                | transform::CornerRadiusHandle::BottomLeft => inset_x,
                transform::CornerRadiusHandle::TopRight
                | transform::CornerRadiusHandle::BottomRight => lw - inset_x,
            };
            let ly = match corner {
                transform::CornerRadiusHandle::TopLeft
                | transform::CornerRadiusHandle::TopRight => inset_y,
                transform::CornerRadiusHandle::BottomLeft
                | transform::CornerRadiusHandle::BottomRight => lh - inset_y,
            };
            let (wx, wy) = quad.map_local_point(lx, ly);
            let (dot_x, dot_y) = (x - LEFT + wx * zoom, y - TOP + wy * zoom);
            let is_active = active_corner == Some(corner);
            let dot_screen = (dot_x, dot_y);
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
                            let click_screen = (
                                f64::from(e.position.x) - LEFT,
                                f64::from(e.position.y) - TOP,
                            );
                            let dot_dist = (click_screen.0 - dot_screen.0)
                                .hypot(click_screen.1 - dot_screen.1);
                            if let Some(sel_quad) = s.selection_quad() {
                                let world = transform::camera_world(s.camera, e.position);
                                if let Some(handle_corner) = sel_quad.handle_at(
                                    world,
                                    RESIZE_HANDLE_HIT_RADIUS_PX / s.camera[2].max(0.01),
                                    !s.selection().is_empty(),
                                ) {
                                    let (hwx, hwy) = sel_quad.handle_point(handle_corner);
                                    let hsx = s.camera[0] - LEFT + hwx * s.camera[2];
                                    let hsy = s.camera[1] - TOP + hwy * s.camera[2];
                                    let handle_dist =
                                        (click_screen.0 - hsx).hypot(click_screen.1 - hsy);
                                    if handle_dist <= dot_dist {
                                        return;
                                    }
                                }
                            }
                            s.start_gesture(
                                MouseButton::Left,
                                super::input_router::GestureKind::CornerRadius(
                                    super::input_router::CornerRadiusDrag {
                                        page,
                                        size,
                                        element: element_id,
                                        corner,
                                        start: (f64::from(e.position.x), f64::from(e.position.y)),
                                        rect,
                                        initial: radii,
                                        value: current_r,
                                    },
                                ),
                            );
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
            if is_active && let Some(val) = active_drag.map(|d| d.value) {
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
            .and_then(|s| s.code())
            .map(|c| c.css.as_str())
            .unwrap_or("");
        let (_, pos, _) = desegnos_core::read_image_framing_css(css, &target.1.to_string());
        let (orig_x, orig_y) = parse_focal_point(pos.as_deref());
        self.set_selected_element(target);
        self.boundary = Some((target.0, target.2));
        if self.input_router.canvas_drag().is_some() {
            self.input_router.take_gesture();
        }
        self.reference = None;
        self.pointer = None;
        self.image_crop = Some(super::input_router::ImageCropSession {
            page: target.0,
            size: target.2,
            element: target.1,
            orig_fx: orig_x,
            orig_fy: orig_y,
            fx: orig_x,
            fy: orig_y,
            history: Default::default(),
            rect,
        });
        window.focus(&self.context_handles[1]);
        cx.notify();
    }

    fn move_image_crop_drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.input_router.image_crop_drag().cloned() else {
            return false;
        };
        if !e.dragging() {
            self.input_router.take_gesture();
            cx.notify();
            return true;
        }
        let Some(rect) = self.image_crop.as_ref().map(|crop| crop.rect)
        else {
            self.input_router.take_gesture();
            return true;
        };
        let delta_world = (
            (f64::from(e.position.x) - drag.start.0) / self.camera[2],
            (f64::from(e.position.y) - drag.start.1) / self.camera[2],
        );
        let (fx, fy) = pan_focal_point((drag.drag_orig_fx, drag.drag_orig_fy), delta_world, rect);
        self.preview_image_crop(fx, fy, cx);
        true
    }

    pub(super) fn preview_image_crop(&mut self, fx: f64, fy: f64, cx: &mut Context<Self>) {
        let Some(crop) = self.image_crop.as_mut() else { return };
        crop.fx = fx;
        crop.fy = fy;
        let (page, size, element_id) = (crop.page, crop.size, crop.element);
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
    }

    fn finish_image_crop_drag(&mut self, _e: &MouseUpEvent, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.input_router.image_crop_drag().cloned() else {
            return false;
        };
        self.input_router.take_gesture();
        if let Some(crop) = self.image_crop.as_mut() {
            crop.history.record((drag.drag_orig_fx, drag.drag_orig_fy), &(crop.fx, crop.fy));
        }
        cx.notify();
        true
    }

    fn commit_image_crop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.input_router.image_crop_drag().is_some() {
            self.input_router.take_gesture();
        }
        let Some(crop) = self.image_crop.take() else {
            return false;
        };
        self.web_preview_css = None;
        if (crop.fx - crop.orig_fx).abs() > 1e-6 || (crop.fy - crop.orig_fy).abs() > 1e-6 {
            let cmd = image_crop_commit_command(
                self.session.project(),
                crop.page,
                crop.size,
                crop.element,
                (crop.fx, crop.fy),
            );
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

    pub(super) fn cancel_image_crop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.input_router.image_crop_drag().is_some() {
            self.input_router.take_gesture();
        }
        if self.image_crop.take().is_none() {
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
        let crop = self.image_crop.as_ref()?;
        let rect = self
            .hit_for_target((crop.page, crop.element, crop.size))
            .map(|h| h.rect)
            .unwrap_or(crop.rect);
        let fx = crop.fx;
        let fy = crop.fy;
        let dragging = self.input_router.image_crop_drag().is_some();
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
                    if let Some((cur_fx, cur_fy)) = s.image_crop.as_ref().map(|c| (c.fx, c.fy)) {
                        s.start_gesture(
                            MouseButton::Left,
                            super::input_router::GestureKind::ImageCrop(
                                super::input_router::ImageCropDrag {
                                    start: (f64::from(e.position.x), f64::from(e.position.y)),
                                    drag_orig_fx: cur_fx,
                                    drag_orig_fy: cur_fy,
                                },
                            ),
                        );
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
    combine: bool,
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
    let content_width=content_width+if combine{72.}else{0.};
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
        .and_then(|s| s.code())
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

pub(super) struct LogicalGroupResize {
    before: Rect,
    pub(super) after: Rect,
    guides: [Option<f64>; 2],
    command: Command,
}

fn quad_local_rect(quad: &super::scene_quad::SceneQuad) -> Rect {
    Rect { x: 0., y: 0., width: quad.local_size.0, height: quad.local_size.1 }
}

fn document_motion_placements(
    origins: &[Hit],
    quads: &BTreeMap<(Uuid, Uuid, Uuid), super::scene_quad::SceneQuad>,
    hidden_bases: &BTreeMap<(Uuid, Uuid, Uuid), [f64; 4]>,
    dx: f64,
    dy: f64,
) -> Vec<Command> {
    let mut layouts = BTreeMap::<_, Vec<_>>::new();
    for hit in origins {
        if origins.iter().any(|parent| parent.page == hit.page && parent.size == hit.size
            && transform::contains(&parent.element, hit.element.id)) {
            continue;
        }
        let key = (hit.page, hit.size, hit.element.id);
        let (before, (x,y)) = if let Some(quad) = quads.get(&key) {
            let Some(delta) = quad.parent_delta_for_world((dx,dy)) else { return vec![]; };
            (quad_local_rect(quad), delta)
        } else if let Some(&[a,b,c,d]) = hidden_bases.get(&key) {
            (Rect {x:0.,y:0.,width:0.,height:0.}, (a*dx+c*dy,b*dx+d*dy))
        } else { return vec![]; };
        if !x.is_finite() || !y.is_finite() { return vec![]; }
        layouts.entry((hit.page, hit.size)).or_default()
            .push(desegnos_core::DocumentPlacement {
                id: hit.element.id, before, after: Rect { x, y, ..before },
            });
    }
    layouts.into_iter().map(|((page_id, size_id), placements)| {
        Command::PlaceDocumentLayers { page_id, size_id, placements }
    }).collect()
}

pub(super) fn resolve_canvas_hit_target_with(
    hits: &[Hit],
    world: (f64, f64),
    browser_hit: Option<Option<(Uuid, Uuid, Uuid)>>,
    live_rect_for: impl Fn(&Hit) -> Option<Rect>,
    is_invisible: impl Fn(&Hit) -> bool,
) -> Option<(Uuid, Uuid, Uuid)> {
    if let Some(browser_hit) = browser_hit {
        return browser_hit.filter(|bh| {
            hits.iter()
                .any(|h| h.editable && (h.page, h.element.id, h.size) == *bh)
        });
    }
    let hit_contains = |h: &Hit| {
        if let Some(live_rect) = live_rect_for(h) {
            world_contains(live_rect, world.0, world.1)
        } else {
            h.contains_world(world)
        }
    };
    hits.iter()
        .rev()
        .find(|h| h.editable && h.painted && !is_invisible(h) && hit_contains(h))
        .map(|h| (h.page, h.element.id, h.size))
}

#[cfg(test)]
pub(super) fn resolve_canvas_hit_target(
    hits: &[Hit],
    world: (f64, f64),
    browser_hit: Option<Option<(Uuid, Uuid, Uuid)>>,
    live_bounds: Option<&BTreeMap<Uuid, Rect>>,
) -> Option<(Uuid, Uuid, Uuid)> {
    resolve_canvas_hit_target_with(
        hits,
        world,
        browser_hit,
        |h| live_bounds.and_then(|map| map.get(&h.element.id)).copied(),
        |_| false,
    )
}

pub(super) fn guides_locked_in(cache: &BTreeMap<String, Value>) -> bool {
    cache
        .get("guides-locked")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn context_action_label(action: &str) -> (String, String) {
    AppView::action_binding(action).unwrap_or_else(|| match action {
        "combine" => ("Combine".into(),String::new()),
        "boolean-union" => ("Union".into(),super::actions::shortcut_label("booleanUnion")),
        "boolean-subtract" => ("Subtract".into(),super::actions::shortcut_label("booleanSubtract")),
        "boolean-intersect" => ("Intersect".into(),super::actions::shortcut_label("booleanIntersect")),
        "boolean-exclude" => ("Exclude".into(),super::actions::shortcut_label("booleanExclude")),
        "boolean-back" => ("Back".into(),String::new()),
        "clearGuides" => ("Clear guides".to_owned(), String::new()),
        "matchWidth" => ("Match width".to_owned(), String::new()),
        "matchHeight" => ("Match height".to_owned(), String::new()),
        "copyAsCss" => ("Copy as CSS".to_owned(), String::new()),
        "copyAsSvg" => ("Copy as SVG".to_owned(), String::new()),
        "copyAsPng" => ("Copy as PNG".to_owned(), String::new()),
        _ => (action.to_owned(), String::new()),
    })
}

#[cfg(test)]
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

#[cfg(test)]
pub(super) fn captured_canvas_move_lost_release(
    window_active: bool,
    pressed_button: Option<MouseButton>,
    x11_primary_down: Option<bool>,
    is_pan: bool,
) -> bool {
    if !window_active {
        return true;
    }
    if drag_button_held(pressed_button, is_pan) {
        return false;
    }
    if is_pan {
        pressed_button.is_none() && x11_primary_down != Some(true)
    } else {
        x11_primary_down == Some(false)
    }
}

#[cfg(test)]
pub(super) fn marquee_hit_keys(
    hits: &[Hit],
    drag: &Drag,
    camera: [f64; 3],
) -> Vec<(Uuid, Uuid, Uuid)> {
    marquee_hit_keys_with(hits, drag, camera, |hit| hit.rect, |_| false)
}

pub(super) fn marquee_hit_keys_with(
    hits: &[Hit],
    drag: &Drag,
    camera: [f64; 3],
    rect_of: impl Fn(&Hit) -> Rect,
    is_invisible: impl Fn(&Hit) -> bool,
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
            let r = rect_of(hit);
            hit.editable
                && hit.painted
                && !is_invisible(hit)
                && r.x < x + width
                && r.x + r.width > x
                && r.y < y + height
                && r.y + r.height > y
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

    #[test]
    fn cross_layout_move_retargets_primary_boundary_without_losing_other_selection() {
        let [old_page,old_size,target,target_size,primary,secondary] = std::array::from_fn(|_| Uuid::new_v4());
        let before = (Some((old_page,primary,old_size)),
            std::collections::BTreeSet::from([(old_page,secondary,old_size)]),Some((old_page,old_size)));
        let destinations = std::collections::BTreeMap::from([(primary,(target,target_size))]);
        let after = super::selection_after_move(&before,&destinations);
        assert_eq!(after.0,Some((target,primary,target_size)));
        assert_eq!(after.1,before.1);
        assert_eq!(after.2,Some((target,target_size)));
        assert_eq!(super::selection_after_move(&before,&Default::default()),before);
    }

    #[test]
    fn document_reference_drop_guard_keeps_partial_and_cross_layout_moves() {
        let rect = |x, y, width, height| Rect { x, y, width, height };
        let layouts = [rect(0., 0., 100., 100.), rect(160., 0., 100., 100.)];
        let first = rect(20., 20., 15., 15.);
        assert!(super::artwork_leaves_boundaries(&[first], &layouts, 100., 0.));
        assert!(super::artwork_leaves_boundaries(&[first], &layouts, -35., 0.));
        assert!(!super::artwork_leaves_boundaries(&[first], &layouts, -30., 0.));
        assert!(!super::artwork_leaves_boundaries(&[first], &layouts, 160., 0.));
        assert!(!super::artwork_leaves_boundaries(&[first], &layouts, 130., 0.));
        assert!(!super::artwork_leaves_boundaries(&[rect(120., 20., 15., 15.)], &layouts, 10., 0.));
        assert!(super::artwork_leaves_boundaries(
            &[first, rect(185., 20., 15., 15.)], &layouts, -80., 0.,
        ));
        assert!(!super::artwork_leaves_boundaries(
            &[first, rect(180., 20., 15., 15.)], &layouts, 160., 0.,
        ));
    }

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
            document_quads: Default::default(),
            spacing_rects: Vec::new(),
            document_hidden_bases: Default::default(),
            document_group_drop_bounds: Default::default(),
            copies: vec![],
            document_copy: None,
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

        assert!(!super::captured_canvas_move_lost_release(
            true,
            Some(MouseButton::Middle),
            Some(false),
            true,
        ));
        assert!(!super::captured_canvas_move_lost_release(
            true,
            Some(MouseButton::Left),
            Some(true),
            true,
        ));
        assert!(super::captured_canvas_move_lost_release(
            true,
            None,
            Some(false),
            true,
        ));
        assert!(super::captured_canvas_move_lost_release(
            true,
            None,
            Some(false),
            false,
        ));
        assert!(!super::captured_canvas_move_lost_release(
            true,
            Some(MouseButton::Left),
            Some(true),
            false,
        ));
        assert!(super::captured_canvas_move_lost_release(
            false,
            Some(MouseButton::Middle),
            Some(false),
            true,
        ));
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

        let dom_hidden = hit(rect, None, false, true, false);
        let css_moved = hit(
            Rect {
                x: 500.,
                y: 500.,
                width: 40.,
                height: 40.,
            },
            None,
            true,
            true,
            false,
        );
        let moved_id = css_moved.element.id;
        let dom_hits = vec![dom_hidden, css_moved.clone()];
        let selected = super::marquee_hit_keys_with(
            &dom_hits,
            &box_drag,
            [0., 0., 1.],
            |h| {
                if h.element.id == moved_id {
                    rect
                } else {
                    h.rect
                }
            },
            |_| false,
        );
        assert_eq!(selected, vec![(css_moved.page, moved_id, css_moved.size)]);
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
        let browser_inner = resolve_canvas_hit_target(
            &hits,
            (50., 50.),
            Some(Some((inner.page, inner.element.id, inner.size))),
            None,
        )
        .map(|(_, id, _)| id);
        assert_eq!(browser_inner, Some(inner.element.id));
        let outer_only =
            resolve_canvas_hit_target(&hits, (10., 10.), None, None).map(|(_, id, _)| id);
        assert_eq!(outer_only, Some(outer.element.id));
    }

    #[test]
    fn browser_hit_is_authoritative_over_higher_invisible_or_lower_z_siblings() {
        let parent_id = Uuid::new_v4();
        let button_rect = Rect {
            x: 555.,
            y: 373.,
            width: 180.,
            height: 80.,
        };
        let button = hit(button_rect, Some(parent_id), true, true, false);
        let button_key = (button.page, button.element.id, button.size);

        let overlay_rects = [
            Rect { x: 575., y: 388., width: 140., height: 50. },
            button_rect,
            Rect { x: 350., y: 290., width: 620., height: 310. },
        ];
        for overlay_rect in overlay_rects {
            let invisible_sibling = hit(overlay_rect, Some(parent_id), true, true, false);
            let hits = vec![button.clone(), invisible_sibling];
            let picked = resolve_canvas_hit_target(
                &hits,
                (645., 413.),
                Some(Some(button_key)),
                None,
            );
            assert_eq!(
                picked,
                Some(button_key),
                "authoritative browser_hit must not be overridden by higher sibling {overlay_rect:?}"
            );
        }

        let smaller_behind = hit(
            Rect { x: 575., y: 388., width: 80., height: 40. },
            Some(parent_id),
            true,
            true,
            false,
        );
        let hits_z = vec![button.clone(), smaller_behind];
        assert_eq!(
            resolve_canvas_hit_target(&hits_z, (615., 408.), Some(Some(button_key)), None),
            Some(button_key),
        );

        assert_eq!(
            resolve_canvas_hit_target(&hits_z, (615., 408.), Some(None), None),
            None,
        );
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
        project.pages[0].sizes[0].legacy_elements_mut().push(parent_el.clone());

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
        project.pages[0].sizes[0].legacy_elements_mut().push(target_el.clone());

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
        let before = desegnos_core::CanvasDocument::for_editor_layout(&project, page_id, size_id).unwrap();
        let mut session = Session::new(project).unwrap();

        let start_focal = parse_focal_point(None);
        assert_eq!(start_focal, (50.0, 50.0));
        let panned = pan_focal_point(start_focal, (40.0, -25.0), frame);
        assert_eq!(panned, (30.0, 75.0));

        let cmd = image_crop_commit_command(session.project(), page_id, size_id, img_id, panned);
        session.execute(session.project().revision, cmd).unwrap();

        let layout = session.project().page(page_id).unwrap().size(size_id).unwrap();
        assert!(layout.document_source().is_some(), "first Crop must keep source-only artwork");
        let updated = desegnos_core::CanvasDocument::for_editor_layout(session.project(), page_id, size_id).unwrap();
        let declaration = |doc: &desegnos_core::CanvasDocument, property| {
            desegnos_core::resolve_element_css_property_for_width(&doc.html, &doc.css, img_id, property, 800.)
        };
        for property in ["left","top","width","height","transform","translate"] {
            assert_eq!(declaration(&updated, property), declaration(&before, property),
                "crop must keep the browser's outer {property} declaration");
        }
        let pictures = before.assets.iter().filter(|(path, _)| path.ends_with(".png")).collect::<Vec<_>>();
        assert_eq!(pictures.len(), 1, "fixture must include its image data");
        for (path, bytes) in pictures {
            assert_eq!(updated.assets.get(path), Some(bytes), "crop must not change the image bytes");
        }
        let css = session
            .project()
            .page(page_id)
            .unwrap()
            .size(size_id)
            .unwrap()
            .code()
            .unwrap()
            .css
            .as_str();
        let (fit, pos, _) = read_image_framing_css(css, &img_id.to_string());
        assert_eq!(fit.as_deref(), Some("cover"));
        assert_eq!(pos.as_deref(), Some("30% 75%"));

        session.undo().unwrap();
        let css_after_undo = session
            .project()
            .page(page_id)
            .unwrap()
            .size(size_id)
            .unwrap()
            .code()
            .map(|c| c.css.as_str())
            .unwrap_or("");
        assert_eq!(read_image_framing_css(css_after_undo, &img_id.to_string()).1, None);
        let reverted = desegnos_core::CanvasDocument::for_editor_layout(session.project(), page_id, size_id).unwrap();
        assert_eq!(reverted, before);
    }

    #[test]
    fn selection_bar_compacts_and_stays_within_narrow_canvas_at_760px_window() {
        use super::selection_bar_layout;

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
                false,
                |_, _, _| false,
            );
            assert!(layout.compact);
            assert!(layout.wrap);
            assert!(layout.left >= min_left);
            assert!(layout.left + layout.width <= canvas_right);
            assert!(layout.max_width <= canvas_right - min_left);
        }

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
        assert!(!should_hide_selection_bar_for_transform(
            "select",
            &hidden_for,
            &BTreeSet::from([a, b]),
        ));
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

        assert_eq!(snap_guide_position(0., 901. / 2., 1.), 451.);
        assert_eq!(snap_guide_position(120., 120. + 1441. / 2., 1.), 841.);
        assert_eq!(snap_guide_position(0., 450.5, 1.), 451.);
        assert_eq!(snap_guide_position(37., 37. + 450.5, 1.), 488.);
        assert_eq!(snap_guide_position(37., 37. + 44.6, 10.), 77.);
        assert_eq!(snap_guide_position(37., 37. + 45.1, 10.), 87.);
        assert!(snap_guide_position(0., -0.2, 1.).is_sign_positive());
    }

    #[test]
    fn pointer_hits_movable_selection_covers_single_multi_live_rect_and_excludes_locked() {
        use super::pointer_hits_movable_selection;

        let a = hit(Rect { x: 100., y: 100., width: 200., height: 100. }, None, true, true, false);
        let b = hit(Rect { x: 400., y: 100., width: 120., height: 80. }, None, true, true, false);
        let locked = hit(Rect { x: 100., y: 100., width: 200., height: 100. }, None, true, false, true);
        let hidden = hit(Rect { x: 100., y: 100., width: 200., height: 100. }, None, false, true, false);

        assert!(pointer_hits_movable_selection(&[a.clone()], (150., 150.), |_| None));
        assert!(!pointer_hits_movable_selection(&[a.clone()], (350., 150.), |_| None));
        assert!(pointer_hits_movable_selection(&[a.clone(), b.clone()], (450., 140.), |_| None));
        assert!(!pointer_hits_movable_selection(&[a.clone(), b], (350., 140.), |_| None));
        assert!(!pointer_hits_movable_selection(&[locked], (150., 150.), |_| None));
        assert!(!pointer_hits_movable_selection(&[hidden], (150., 150.), |_| None));
        let live = Rect { x: 500., y: 500., width: 100., height: 50. };
        assert!(pointer_hits_movable_selection(&[a.clone()], (550., 525.), |_| Some(live)));
        assert!(!pointer_hits_movable_selection(&[a], (150., 150.), |_| Some(live)));
    }

    #[test]
    fn soft_grid_snap_pulls_near_grid_lines_and_allows_small_movements_between_them() {
        use super::super::snap_solver::soft_snap_to_grid;

        assert_eq!(soft_snap_to_grid(61.0, 64.0, 0.0, 6.0), Some(64.0));
        assert_eq!(soft_snap_to_grid(69.5, 64.0, 0.0, 6.0), Some(64.0));
        assert_eq!(soft_snap_to_grid(12.0, 64.0, 0.0, 6.0), None);
        assert_eq!(soft_snap_to_grid(32.0, 64.0, 0.0, 6.0), None);
        assert_eq!(soft_snap_to_grid(52.0, 64.0, 0.0, 6.0), None);
        assert_eq!(soft_snap_to_grid(118.0, 64.0, 50.0, 6.0), Some(114.0));
        assert_eq!(soft_snap_to_grid(130.0, 64.0, 50.0, 6.0), None);
        assert_eq!(soft_snap_to_grid(10.0, 8.0, 0.0, 6.0), Some(8.0));
        assert_eq!(soft_snap_to_grid(12.0, 8.0, 0.0, 6.0), None);
    }

    #[test]
    fn soft_grid_span_snap_matches_left_and_right_sides_without_center_hijacking_thin_elements() {
        use super::super::snap_solver::soft_snap_span_to_grid;

        assert_eq!(soft_snap_span_to_grid(61.0, 100.0, 64.0, 0.0, 6.0), Some(3.0));
        assert_eq!(soft_snap_span_to_grid(23.0, 100.0, 64.0, 0.0, 6.0), Some(5.0));
        assert_eq!(soft_snap_span_to_grid(56.0, 16.0, 64.0, 0.0, 6.0), None);
        assert_eq!(soft_snap_span_to_grid(45.0, 16.0, 64.0, 0.0, 6.0), Some(3.0));
        assert_eq!(soft_snap_span_to_grid(35.0, 100.0, 64.0, 0.0, 6.0), None);
    }
}

pub(super) fn snap_guide_position(origin: f64, coordinate: f64, step: f64) -> f64 {
    super::snap_solver::solve_ruler_guide(origin, coordinate, step)
}
