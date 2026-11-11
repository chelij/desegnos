use super::*;

#[derive(Default)]
struct CopyInsertion {
    index: usize,
    elements: Vec<Element>,
}

impl AppView {
    pub(super) fn selection(&self) -> Vec<Hit> {
        let copies = self.drag.as_ref().filter(|d| {
            d.modifiers.alt
                && d.resize.is_none()
                && !d.pan
                && matches!(d.item, None | Some(DragItem::Reference(_)))
                && d.dx.abs() + d.dy.abs() > 2.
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
            .collect()
    }

    pub(super) fn down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() || self.panel.is_some() || self.web.is_some() {
            return;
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
        window.focus(&self.focus);
        if self.play.is_some() {
            self.play_click(e.position, window, cx);
            return;
        }
        let pan = self.tool == "pan"
            || self.hold_pan
            || self.hold_zoom
            || e.button == MouseButton::Middle;
        if !pan && self.tool == "request" && self.request_shape == "polygon" {
            let p = desegnos_core::RequestPoint {
                x: (f64::from(e.position.x) - self.camera[0]) / self.camera[2],
                y: (f64::from(e.position.y) - self.camera[1]) / self.camera[2],
            };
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
        let wx = (f64::from(e.position.x) - self.camera[0]) / self.camera[2];
        let wy = (f64::from(e.position.y) - self.camera[1]) / self.camera[2];
        if !pan && self.tool == "select" {
            if let Some((id, area, corner)) = self.request_handle_at(wx, wy) {
                self.begin_item_drag(e, DragItem::RequestResize(id, area, corner));
                cx.notify();
                return;
            }
            if let Some((id, area)) = self.selected_request_under(wx, wy) {
                self.begin_item_drag(e, DragItem::RequestArea(id, area));
                cx.notify();
                return;
            }
        }
        if e.click_count >= 2
            && let Some(hit) = self.hits.iter().rev().find(|h| {
                h.editable
                    && wx >= h.rect.x
                    && wx <= h.rect.x + h.rect.width
                    && wy >= h.rect.y
                    && wy <= h.rect.y + h.rect.height
            })
            && hit.element.kind == ElementKind::Text
        {
            let target = (hit.page, hit.element.id, hit.size);
            self.selected = Some(target);
            self.additional.clear();
            self.selected_items.clear();
            self.inline_text = Some(target);
            self.fields.reset_prefix("inline-text:");
            cx.notify();
            return;
        }
        let resize = if pan {
            None
        } else {
            self.selection_bounds().and_then(|rect| {
                let edge = 7. / self.camera[2];
                let horizontal = if (wx - rect.x).abs() < edge {
                    -1
                } else if (wx - rect.x - rect.width).abs() < edge {
                    1
                } else {
                    0
                };
                let vertical = if (wy - rect.y).abs() < edge {
                    -1
                } else if (wy - rect.y - rect.height).abs() < edge {
                    1
                } else {
                    0
                };
                (horizontal != 0 && vertical != 0).then_some((horizontal, vertical))
            })
        };
        if resize.is_none() && self.item_tool(e, window, cx) {
            return;
        }
        if resize.is_some() {
            self.boundary = None;
            self.reference = None;
            self.pointer = None;
        }
        let mut marquee = false;
        let mut toggle = None;
        if !pan && resize.is_none() {
            let target = self
                .hits
                .iter()
                .rev()
                .find(|h| {
                    h.editable
                        && wx >= h.rect.x
                        && wy >= h.rect.y
                        && wx <= h.rect.x + h.rect.width
                        && wy <= h.rect.y + h.rect.height
                })
                .map(|h| (h.page, h.element.id, h.size));
            if e.modifiers.shift {
                if let Some(target) = target {
                    if self.selected == Some(target) || self.additional.contains(&target) {
                        // A click removes it; dragging retains the selection for axis locking.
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
                self.selected = target;
                self.additional.clear();
                self.selected_items.clear();
            }
            marquee = target.is_none();
            if target.is_some() {
                self.boundary = None;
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
        self.drag = Some(Drag {
            modifiers: e.modifiers,
            item: None,
            points: vec![],
            start: e.position,
            camera: self.camera,
            origins,
            copies,
            references: self.selected_references(),
            reference_copies: self.reference_copies(),
            toggle,
            toggle_item: None,
            resize,
            marquee,
            pan,
            zoom: self.hold_zoom,
            dx: 0.,
            dy: 0.,
        });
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
        if drag.resize.is_none()
            && !drag.modifiers.control
            && !drag.modifiers.platform
            && self.session.project().grid_settings.snap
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
            && let Some(first) = drag.origins.first()
            && let Some(bounds) = transform::bounds(&drag.origins)
        {
            let mut targets = self
                .hits
                .iter()
                .filter(|hit| {
                    hit.painted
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
                })
                .map(|hit| hit.rect)
                .collect::<Vec<_>>();
            if let Some(size) = self
                .session
                .project()
                .page(first.page)
                .ok()
                .and_then(|p| p.size(first.size))
            {
                targets.push(Rect {
                    x: size.x,
                    y: size.y,
                    width: size.width as f64,
                    height: size.height as f64,
                });
            }
            ((dx, dy), guides) = transform::aligned(
                bounds,
                (dx, dy),
                &targets,
                6. / drag.camera[2],
                (locked_x, locked_y),
            );
        }
        ((dx, dy), guides)
    }

    fn gesture_commands(&self, drag: &Drag) -> Vec<Command> {
        if let Some(item) = &drag.item
            && !matches!(item, DragItem::Reference(_))
        {
            return self.item_gesture(item, drag);
        }
        let ((dx, dy), _) = self.drag_translation(drag);
        if drag.modifiers.alt && drag.resize.is_none() {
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
            let reference = drag
                .reference_copies
                .iter()
                .map(|reference| {
                    let mut item = reference.clone();
                    item.rect.x += dx;
                    item.rect.y += dy;
                    item
                })
                .collect();
            return vec![Command::PasteCanvas {
                insertions,
                reference,
                requests: vec![],
                pictures: BTreeMap::new(),
            }];
        }
        let mut pages: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
        let before = transform::bounds_rects(
            drag.origins
                .iter()
                .map(|h| h.rect)
                .chain(drag.references.iter().map(|r| r.rect)),
        );
        let after = before.zip(drag.resize).map(|(before, corner)| {
            super::transform::resized(
                before,
                corner,
                (dx, dy),
                drag.origins.len() + drag.references.len() > 1
                    || drag.modifiers.shift && drag.origins.is_empty()
                    || drag.origins.first().is_some_and(|h| {
                        if h.element.kind == ElementKind::Image {
                            !drag.modifiers.shift
                        } else {
                            drag.modifiers.shift
                        }
                    }),
                drag.modifiers.alt,
            )
        });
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
            let mut rect = hit.element.rect;
            if let (Some(before), Some(after)) = (before, after) {
                let sx = after.width / before.width.max(1.);
                let sy = after.height / before.height.max(1.);
                rect.x = after.x + (hit.rect.x - before.x) * sx - hit.rect.x + hit.element.rect.x;
                rect.y = after.y + (hit.rect.y - before.y) * sy - hit.rect.y + hit.element.rect.y;
                rect.width = hit.element.rect.width * sx;
                rect.height = hit.element.rect.height * sy;
                if hit.element.kind == ElementKind::Group {
                    fn scale_children(
                        elements: &[Element],
                        sx: f64,
                        sy: f64,
                        size: Uuid,
                        all_sizes: bool,
                        patches: &mut Vec<ElementPatch>,
                    ) {
                        for child in elements {
                            patches.push(ElementPatch {
                                id: child.id,
                                rect: Some(Rect {
                                    x: child.rect.x * sx,
                                    y: child.rect.y * sy,
                                    width: child.rect.width * sx,
                                    height: child.rect.height * sy,
                                }),
                                size_id: Some(size),
                                all_sizes,
                                ..Default::default()
                            });
                            scale_children(&child.children, sx, sy, size, all_sizes, patches);
                        }
                    }
                    scale_children(
                        &hit.element.children,
                        sx,
                        sy,
                        hit.size,
                        self.edit_all_sizes,
                        pages.entry(hit.page).or_default(),
                    );
                }
            } else {
                rect.x += dx;
                rect.y += dy;
            }
            pages.entry(hit.page).or_default().push(ElementPatch {
                id: hit.element.id,
                rect: Some(rect),
                size_id: Some(hit.size),
                all_sizes: self.edit_all_sizes,
                ..Default::default()
            });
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

    pub(super) fn movement(
        &mut self,
        e: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.resize_dock(e, window, cx) {
            return;
        }
        if self.tool == "request" && !self.polygon_points.is_empty() {
            self.request_cursor = Some(desegnos_core::RequestPoint {
                x: (f64::from(e.position.x) - self.camera[0]) / self.camera[2],
                y: (f64::from(e.position.y) - self.camera[1]) / self.camera[2],
            });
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
            let point = desegnos_core::RequestPoint {
                x: (f64::from(e.position.x) - drag.camera[0]) / drag.camera[2],
                y: (f64::from(e.position.y) - drag.camera[1]) / drag.camera[2],
            };
            if drag
                .points
                .last()
                .is_none_or(|p| (p.x - point.x).hypot(p.y - point.y) > 2. / drag.camera[2])
            {
                drag.points.push(point);
            }
        }
        if drag.zoom {
            let before = drag.camera[2];
            let after = (before * ((drag.dx - drag.dy) * 0.005).exp()).clamp(0.001, 4.);
            let x = f64::from(drag.start.x);
            let y = f64::from(drag.start.y);
            self.camera = [
                x - (x - drag.camera[0]) * after / before,
                y - (y - drag.camera[1]) * after / before,
                after,
            ];
        } else if drag.pan {
            self.camera[0] = drag.camera[0] + drag.dx;
            self.camera[1] = drag.camera[1] + drag.dy;
        } else if !drag.marquee
            && !matches!(drag.item, Some(DragItem::Draw(_)))
            && drag.dx.abs() + drag.dy.abs() > 2.
        {
            let commands = self.gesture_commands(self.drag.as_ref().unwrap());
            let mut preview = self.session.project().clone();
            for command in commands {
                if let Ok(next) = preview.apply(preview.revision, command) {
                    preview = next;
                }
            }
            self.refresh_canvas(&preview);
            self.display_project = Some(preview);
        }
        cx.notify();
    }

    pub(super) fn up(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        drag.dx = f64::from(e.position.x - drag.start.x);
        drag.dy = f64::from(e.position.y - drag.start.y);
        drag.modifiers = e.modifiers;
        if let Some(DragItem::Draw(tool)) = drag.item {
            self.finish_draw(tool, &drag, cx);
            cx.notify();
            return;
        }
        if let Some(DragItem::Reference(item)) = &drag.item
            && drag.origins.is_empty()
            && drag.references.len() == 1
            && !drag.modifiers.alt
            && drag.dx.abs() + drag.dy.abs() > 2.
        {
            let x = item.rect.x + drag.dx / drag.camera[2];
            let y = item.rect.y + drag.dy / drag.camera[2];
            if let Some((page, size)) =
                self.boundary_at(x + item.rect.width / 2., y + item.rect.height / 2.)
            {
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
                    && hit.rect.x >= x
                    && hit.rect.y >= y
                    && hit.rect.x + hit.rect.width <= x + width
                    && hit.rect.y + hit.rect.height <= y + height
                {
                    self.additional.insert((hit.page, hit.element.id, hit.size));
                }
            }
            for item in &self.session.project().reference {
                if item.rect.x >= x
                    && item.rect.y >= y
                    && item.rect.x + item.rect.width <= x + width
                    && item.rect.y + item.rect.height <= y + height
                {
                    self.selected_items.insert(CanvasItem::Reference(item.id));
                }
            }
            for pointer in &self.session.project().pointers {
                if let Some((from, to)) = self.pointer_points(pointer)
                    && [from, to]
                        .iter()
                        .all(|p| p.x >= x && p.y >= y && p.x <= x + width && p.y <= y + height)
                {
                    self.selected_items.insert(CanvasItem::Pointer(pointer.id));
                }
            }
            for request in &self.session.project().requests {
                if let Some(area) = &request.area {
                    let rect = area.shape.bounds();
                    if rect.x >= x
                        && rect.y >= y
                        && rect.x + rect.width <= x + width
                        && rect.y + rect.height <= y + height
                    {
                        self.selected_items.insert(CanvasItem::Request(request.id));
                    }
                }
            }
            if self.selected.is_none() {
                self.selected = self.additional.pop_first();
            }
        } else if !drag.pan && drag.dx.abs() + drag.dy.abs() > 2. {
            if matches!(drag.item, None | Some(DragItem::Reference(_)))
                && drag.modifiers.alt
                && drag.resize.is_none()
            {
                let mut selection = drag
                    .copies
                    .iter()
                    .map(|h| (h.page, h.element.id, h.size))
                    .collect::<BTreeSet<_>>();
                self.selected = selection.pop_first();
                self.additional = selection;
                self.selected_items = drag
                    .reference_copies
                    .iter()
                    .map(|r| CanvasItem::Reference(r.id))
                    .collect();
                self.reference = drag.reference_copies.first().map(|r| r.id);
            }
            if matches!(
                drag.item,
                Some(DragItem::RequestArea(..) | DragItem::RequestResize(..))
            ) {
                // A request update is burstable; clear the last one so each drag is one step.
                self.invoke("end_history_step", json!({}), cx);
            }
            for command in self.gesture_commands(&drag) {
                self.execute(command, cx);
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
        if self.display_project.is_some() {
            self.refresh();
        }
        cx.notify();
    }
}
