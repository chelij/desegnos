use super::*;
use desegnos_core::{
    BoundaryKind, PageSize, Pointer, PointerKind, PointerSource, PointerTarget, Project,
    ReferenceKind, RequestPoint,
};

pub(super) fn canvas_insertion_index(layout: &PageSize, parent: Option<Uuid>) -> usize {
    if let Some(source) = layout.document_source() {
        return source.layer_index().map_or(usize::MAX, |index| {
            parent.map_or_else(|| index.roots().len(),
                |id| index.get(id).map_or(0, |layer| layer.children.len()))
        });
    }
    parent.map_or(layout.elements().len(), |id| {
        super::project_panels::find_element(&layout.elements(), id).map_or(0, |element| element.children.len())
    })
}

impl AppView {
    pub(super) fn canvas_target_rect(
        &self,
        project: &Project,
        page: Uuid,
        size: Option<Uuid>,
        element: Option<Uuid>,
    ) -> Option<Rect> {
        if let Some(id) = element {
            let hit = self
                .hits
                .iter()
                .find(|h| h.page == page && h.element.id == id && size.is_none_or(|s| s == h.size))?;
            let key = (hit.page, hit.size);
            if let Some(live) = self.cef_canvas.live_rect(key, id) {
                return Some(live);
            }
            if self.cef_canvas.is_hidden_in_dom(key, id) {
                return self.cef_canvas.last_known_live_rect(key, id);
            }
            Some(hit.rect)
        } else {
            project
                .page(page)
                .ok()
                .and_then(|p| p.sizes.iter().find(|s| size.is_none_or(|id| s.id == id)))
                .map(|s| Rect {
                    x: s.x,
                    y: s.y,
                    width: s.width as f64,
                    height: s.height as f64,
                })
        }
    }

    fn pointer_point(
        &self,
        project: &Project,
        page: Uuid,
        size: Option<Uuid>,
        element: Option<Uuid>,
    ) -> Option<RequestPoint> {
        let r = self.canvas_target_rect(project, page, size, element)?;
        Some(RequestPoint {
            x: r.x + r.width / 2.,
            y: r.y + r.height / 2.,
        })
    }

    fn reference_point(project: &Project, item_id: Uuid) -> Option<RequestPoint> {
        project
            .reference
            .iter()
            .find(|r| r.id == item_id)
            .map(|r| RequestPoint {
                x: r.rect.x + r.rect.width / 2.,
                y: r.rect.y + r.rect.height / 2.,
            })
    }

    fn pointer_from(&self, project: &Project, from: &PointerSource) -> Option<RequestPoint> {
        match from {
            PointerSource::Element {
                page_id,
                element_id,
                size_id,
            } => self.pointer_point(project, *page_id, *size_id, Some(*element_id)),
            PointerSource::Boundary { page_id, size_id } => {
                self.pointer_point(project, *page_id, *size_id, None)
            }
        }
    }

    fn pointer_to(&self, project: &Project, to: &PointerTarget) -> Option<RequestPoint> {
        match to {
            PointerTarget::Element {
                page_id,
                element_id,
                size_id,
            } => self.pointer_point(project, *page_id, *size_id, Some(*element_id)),
            PointerTarget::Boundary { page_id, size_id } => {
                self.pointer_point(project, *page_id, *size_id, None)
            }
            PointerTarget::Reference { item_id } => Self::reference_point(project, *item_id),
            PointerTarget::Url { .. } => None,
        }
    }

    pub(super) fn pointer_points(
        &self,
        pointer: &Pointer,
    ) -> Option<(RequestPoint, RequestPoint)> {
        let from = self.pointer_from(self.canvas_project(), &pointer.from)?;
        let to = match &pointer.to {
            PointerTarget::Url { .. } => Some(RequestPoint {
                x: from.x + 160. / self.camera[2],
                y: from.y + 80. / self.camera[2],
            }),
            to => self.pointer_to(self.canvas_project(), to),
        }?;
        Some((from, to))
    }
    pub(super) fn boundary_at(&self, x: f64, y: f64) -> Option<(Uuid, PageSize)> {
        self.session
            .project()
            .pages
            .iter()
            .rev()
            .flat_map(|p| p.sizes.iter().rev().map(move |s| (p.id, s)))
            .find(|(_, s)| {
                x >= s.x && y >= s.y && x <= s.x + s.width as f64 && y <= s.y + s.height as f64
            })
            .map(|(p, s)| (p, super::boundary_layout::geometry(s)))
    }
    pub(super) fn boundary_target(
        &self,
        fallback: impl FnOnce(&Project) -> Option<&desegnos_core::Page>,
    ) -> Option<(Uuid, Uuid)> {
        let project = self.session.project();
        self.selected_layout_in(project)
            .map(|(page, limited)| (page.id, limited.id))
            .or_else(|| {
                let page = fallback(project)?;
                page.sizes.first().map(|size| (page.id, size.id))
            })
    }

    fn selected_layout_in<'a>(
        &self,
        project: &'a Project,
    ) -> Option<(&'a desegnos_core::Page, &'a PageSize)> {
        self.selected
            .map(|(page, _, size)| (page, size))
            .into_iter()
            .chain(self.boundary)
            .find_map(|(page, size)| {
                let page = project.page(page).ok()?;
                Some((page, page.size(size)?))
            })
    }

    pub(super) fn active_layout_in<'a>(
        &self,
        project: &'a Project,
    ) -> Option<(&'a desegnos_core::Page, &'a PageSize)> {
        self.selected_layout_in(project).or_else(|| {
            let page = project.page(project.home_page_id).ok().or_else(|| project.pages.first())?;
            Some((page, page.sizes.first()?))
        })
    }

    pub(super) fn insertion_index(&self, page: Uuid, size: Uuid) -> usize {
        self.session.project().page(page).ok()
            .and_then(|p| p.size(size))
            .map_or(0, |layout| canvas_insertion_index(layout, None))
    }
    pub(super) fn item_tool(
        &mut self,
        e: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if e.button != MouseButton::Left || self.tool == "pan" || self.hold_pan || self.hold_zoom {
            return false;
        }
        let (x, y) = transform::camera_world(self.camera, e.position);
        if matches!(self.tool, "boundary" | "note" | "request") {
            return false;
        }
        let hit = self
            .hits
            .iter()
            .rev()
            .find(|h| h.painted && h.contains_world((x, y)))
            .cloned();
        let boundary = self.boundary_at(x, y);
        let reference = self
            .session
            .project()
            .reference
            .iter()
            .rev()
            .find(|r| super::canvas_edit::world_contains(r.rect, x, y))
            .map(|r| r.id);
        if self.tool == "pointer" {
            if let Some(from) = self.pointer_start.take() {
                let to = hit
                    .map(|h| PointerTarget::Element {
                        page_id: h.page,
                        element_id: h.element.id,
                        size_id: Some(h.size),
                    })
                    .or_else(|| reference.map(|item_id| PointerTarget::Reference { item_id }))
                    .or_else(|| {
                        boundary.map(|(page_id, size)| PointerTarget::Boundary {
                            page_id,
                            size_id: Some(size.id),
                        })
                    });
                if let Some(to) = to {
                    let id = Uuid::new_v4();
                    let pointer = Pointer {
                        id,
                        from,
                        to,
                        comment: "".into(),
                        kind: PointerKind::Reference,
                        wiring: None,
                        play: None,
                        play_comment: String::new(),
                    };
                    self.execute(
                        Command::AddPointer {
                            pointer: pointer.clone(),
                        },
                        cx,
                    );
                    self.pointer = Some(id);
                    self.selected = None;
                    self.additional.clear();
                    self.tool = "select";
                    self.open_new_pointer_request(&pointer, cx);
                }
            } else {
                self.pointer = None;
                self.input_router.overlays.close_element_request();
                self.pointer_start = hit
                    .map(|h| PointerSource::Element {
                        page_id: h.page,
                        element_id: h.element.id,
                        size_id: Some(h.size),
                    })
                    .or_else(|| {
                        boundary.map(|(page_id, size)| PointerSource::Boundary {
                            page_id,
                            size_id: Some(size.id),
                        })
                    });
            }
            cx.notify();
            return true;
        }
        if let Some(id) = reference {
            let item = CanvasItem::Reference(id);
            let deferred_toggle = e.modifiers.shift
                && (self.reference == Some(id) || self.selected_items.contains(&item));
            if deferred_toggle {
                self.selected_items.insert(item);
            } else {
                self.select_item(item, e.modifiers.shift);
            }
            if let Some(item) = self
                .session
                .project()
                .reference
                .iter()
                .find(|r| Some(r.id) == reference)
                .cloned()
            {
                self.begin_item_drag(e, DragItem::Reference(item));
                if deferred_toggle && let Some(drag) = self.input_router.canvas_drag_mut() {
                    drag.toggle_item = Some(CanvasItem::Reference(id));
                }
            }
            self.pointer = None;
            cx.notify();
            return true;
        }
        if hit.is_none() {
            self.boundary = boundary.map(|(p, s)| (p, s.id));
            self.reference = None;
            self.pointer = None;
        }
        false
    }
    pub(super) fn render_canvas_items(&mut self, window: &mut Window, cx: &Context<Self>) -> Div {
        let [x, y, z] = self.camera;
        let mut layer = div().absolute().inset_0();
        let project = self
            .display_project
            .as_ref()
            .unwrap_or_else(|| self.session.project());
        let viewport = window.viewport_size();
        for item in &project.reference {
            let r = item.rect;
            let left = x + r.x * z;
            let top = y + r.y * z;
            if left >= f64::from(viewport.width)
                || top >= f64::from(viewport.height)
                || left + r.width * z <= LEFT
                || top + r.height * z <= TOP
            {
                continue;
            }
            let mut node = div()
                .text_color(rgb(0x222222))
                .absolute()
                .left(px((left - LEFT) as f32))
                .top(px((top - TOP) as f32))
                .w(px((r.width * z) as f32))
                .h(px((r.height * z) as f32))
                .p_2()
                .overflow_hidden()
                .border_1()
                .border_color(if self.reference_selected(item.id) {
                    crate::theme::tokens(cx).canvas_selection
                } else {
                    crate::theme::tokens(cx).border
                });
            node = match &item.kind {
                ReferenceKind::Note { text } => node.bg(rgb(0xfff5bf)).child(text.clone()),
                ReferenceKind::Link { url, title } => node
                    .bg(rgb(0xffffff))
                    .child(title.clone())
                    .child(url.clone()),
                ReferenceKind::Swatch { color: fill } => node.bg(color(fill)),
                ReferenceKind::Image { picture, .. } => {
                    let image = project.pictures.get(picture).and_then(|source| {
                        let (_, image) = self.reference_images.entry(*picture).or_insert_with(|| {
                            let image = project.picture_bytes(*picture).and_then(|(mime, bytes)| {
                                ImageFormat::from_mime_type(&mime)
                                    .map(|format| Arc::new(Image::from_bytes(format, bytes)))
                            });
                            (source.clone(), image)
                        });
                        image.clone()
                    });
                    if let Some(image) = image {
                        node.child(img(image).size_full().object_fit(ObjectFit::Contain))
                    } else {
                        node
                    }
                }
                ReferenceKind::Element { .. } => node,
            };
            layer = layer.child(node);
        }
        let screen = |p: RequestPoint| {
            point(
                px((x + p.x * z) as f32),
                px((y + p.y * z) as f32),
            )
        };
        for pointer in &self.canvas_project().pointers {
            let from = self
                .pointer_from(self.session.project(), &pointer.from)
                .map(screen);
            let to = match &pointer.to {
                PointerTarget::Url { .. } => {
                    from.map(|p| point(p.x + px(160.), p.y + px(80.)))
                }
                to => self.pointer_to(self.session.project(), to).map(screen),
            };
            let (Some(from), Some(to)) = (from, to) else {
                let Some((anchor, tip_text)) = (match (from, to) {
                    (Some(p), None) => Some((p, "Pointer target hidden")),
                    (None, Some(p)) => Some((p, "Pointer source hidden")),
                    _ => None,
                }) else {
                    continue;
                };
                let selected = self.pointer == Some(pointer.id)
                    || self
                        .selected_items
                        .contains(&CanvasItem::Pointer(pointer.id));
                let id = pointer.id;
                let px_x = (f64::from(anchor.x) - LEFT) as f32;
                let px_y = (f64::from(anchor.y) - TOP) as f32;
                let dot = if selected { 10. } else { 8. };
                layer = layer.child(
                    div()
                        .id(SharedString::from(format!("pointer-hidden-{id}")))
                        .tooltip(crate::ui::tip(tip_text))
                        .absolute()
                        .left(px(px_x - 8.))
                        .top(px(px_y - 8.))
                        .w(px(16.))
                        .h(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(
                            div()
                                .w(px(dot))
                                .h(px(dot))
                                .rounded_full()
                                .border_2()
                                .border_color(rgb(0x8366cc)),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                                if s.tool == "request" {
                                    if e.modifiers.shift {
                                        s.toggle_request_draft_target(
                                            desegnos_core::RequestTarget::Pointer { id },
                                            window,
                                            cx,
                                        );
                                    } else {
                                        s.open_pointer_request(id, window, cx);
                                    }
                                    if s.input_router.canvas_drag().is_some() { s.input_router.take_gesture(); }
                                    cx.stop_propagation();
                                    cx.notify();
                                    return;
                                }
                                s.select_item(CanvasItem::Pointer(id), e.modifiers.shift);
                                if s.input_router.canvas_drag().is_some() { s.input_router.take_gesture(); }
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        ),
                );
                continue;
            };
            let selected = self.pointer == Some(pointer.id)
                || self
                    .selected_items
                    .contains(&CanvasItem::Pointer(pointer.id));
            layer = layer.child(
                gpui::canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let mut path = PathBuilder::stroke(px(if selected { 3. } else { 1.5 }));
                        path.move_to(from);
                        path.line_to(to);
                        if let Ok(path) = path.build() {
                            window.paint_path(path, rgb(0x8366cc));
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
            let id = pointer.id;
            let mid_x = (f64::from(from.x + to.x) / 2. - LEFT) as f32;
            let mid_y = (f64::from(from.y + to.y) / 2. - TOP) as f32;
            let dot = if selected { 8. } else { 6. };
            layer = layer.child(
                div()
                    .id(SharedString::from(format!("pointer-{id}")))
                    .absolute()
                    .left(px(mid_x - 7.))
                    .top(px(mid_y - 7.))
                    .w(px(14.))
                    .h(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .w(px(dot))
                            .h(px(dot))
                            .rounded_full()
                            .bg(rgb(0x8366cc)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                            if s.tool == "request" {
                                if e.modifiers.shift {
                                    s.toggle_request_draft_target(
                                        desegnos_core::RequestTarget::Pointer { id },
                                        window,
                                        cx,
                                    );
                                } else {
                                    s.open_pointer_request(id, window, cx);
                                }
                                if s.input_router.canvas_drag().is_some() { s.input_router.take_gesture(); }
                                cx.stop_propagation();
                                cx.notify();
                                return;
                            }
                            s.select_item(CanvasItem::Pointer(id), e.modifiers.shift);
                            if s.input_router.canvas_drag().is_some() { s.input_router.take_gesture(); }
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            );
        }
        layer
    }

    pub(super) fn reference_properties(
        &mut self,
        mut body: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(item) = self
            .session
            .project()
            .reference
            .iter()
            .find(|r| Some(r.id) == self.reference)
            .cloned()
        else {
            return body;
        };
        let id = item.id;
        match &item.kind {
            ReferenceKind::Note { text } => {
                body = body.child(self.field_note(
                    &format!("reference-{id}-note"),
                    "Note",
                    text,
                    "Reference note",
                    move |s, text, cx| {
                        s.execute(
                            Command::UpdateReferenceItem {
                                item_id: id,
                                rect: None,
                                text: Some(text.to_owned()),
                                url: None,
                                title: None,
                                color: None,
                            },
                            cx,
                        );
                    },
                    window,
                    cx,
                ));
            }
            ReferenceKind::Link { url, title } => {
                body = body.child(self.field_labeled_text(
                    property_fields::LabeledText {
                        key: &format!("reference-{id}-url"),
                        label: "Address",
                        value: Some(url.as_str()),
                        placeholder: "https://example.com",
                    },
                    move |s, text, cx| {
                        let url = text.trim();
                        if !desegnos_core::limits::valid_http_url(url) {
                            s.error =
                                Some("Enter an http or https address without credentials.".into());
                            cx.notify();
                            return;
                        }
                        s.execute(
                            Command::UpdateReferenceItem {
                                item_id: id,
                                rect: None,
                                text: None,
                                url: Some(url.to_owned()),
                                title: None,
                                color: None,
                            },
                            cx,
                        );
                    },
                    window,
                    cx,
                ));
                body = body.child(self.field_labeled_text(
                    property_fields::LabeledText {
                        key: &format!("reference-{id}-title"),
                        label: "Title",
                        value: Some(title.as_str()),
                        placeholder: "Title",
                    },
                    move |s, text, cx| {
                        s.execute(
                            Command::UpdateReferenceItem {
                                item_id: id,
                                rect: None,
                                text: None,
                                url: None,
                                title: Some(text.to_owned()),
                                color: None,
                            },
                            cx,
                        );
                    },
                    window,
                    cx,
                ));
            }
            ReferenceKind::Swatch { color } => {
                let swatch = self.colour_field_preview(
                    &format!("reference-{id}-color"),
                    "Colour",
                    Some(color.as_str()),
                    false,
                    "#ffffff",
                    false,
                    "reference-colour",
                    move |s, value, _, cx| {
                        let value = value.unwrap_or_else(|| "#ffffff".into());
                        s.execute(
                            Command::UpdateReferenceItem {
                                item_id: id,
                                rect: None,
                                text: None,
                                url: None,
                                title: None,
                                color: Some(value),
                            },
                            cx,
                        );
                    },
                    move |s, value| {
                        let value = value.unwrap_or_else(|| "#ffffff".into());
                        let project = s.session.project();
                        project
                            .apply(
                                project.revision,
                                Command::UpdateReferenceItem {
                                    item_id: id,
                                    rect: None,
                                    text: None,
                                    url: None,
                                    title: None,
                                    color: Some(value),
                                },
                            )
                            .ok()
                    },
                    window,
                    cx,
                );
                body = body.child(crate::ui::property_row("Colour", None, swatch, px(124.), cx));
            }
            ReferenceKind::Image { name, .. } => {
                let t = crate::theme::tokens(cx);
                body = body.child(
                    div()
                        .w_full()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .gap(px(crate::theme::SPACE_3))
                        .child(
                            div()
                                .text_size(px(crate::theme::TEXT_XS))
                                .font_weight(crate::theme::WEIGHT_REGULAR)
                                .text_color(t.muted)
                                .child("Picture"),
                        )
                        .child(
                            div()
                                .h(px(crate::theme::CONTROL_MD))
                                .w_full()
                                .min_w(px(0.))
                                .flex()
                                .items_center()
                                .px(px(crate::theme::SPACE_4))
                                .rounded(px(crate::theme::RADIUS_SM))
                                .border_1()
                                .border_color(t.border)
                                .bg(t.surface_raised)
                                .text_size(px(crate::theme::TEXT_SM))
                                .text_color(t.text)
                                .truncate()
                                .child(name.clone()),
                        ),
                );
            }
            _ => {}
        }
        body.child(self.button(
            "remove-reference",
            "Remove",
            move |s, _, cx| {
                s.execute(Command::RemoveReferenceItems { ids: vec![id] }, cx);
                s.reference = None;
            },
            cx,
        ))
    }

    pub(super) fn pointer_properties(
        &mut self,
        mut body: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(pointer) = self
            .session
            .project()
            .pointers
            .iter()
            .find(|p| Some(p.id) == self.pointer)
            .cloned()
        else {
            return body;
        };
        let id = pointer.id;
        let broken = pointer.is_broken(self.session.project());
        body = self.pointer_endpoints(body, &pointer, window, cx);
        if let Some(overlay)=self.pointer_overlay_controls(&pointer,window,cx){body=body.child(overlay);}
        if let Some(scroll)=self.pointer_scroll_controls(&pointer,window,cx){body=body.child(scroll);}
        if let Some(goto)=self.pointer_go_to_page_controls(&pointer,cx){body=body.child(goto);}
        body = body.child(self.field_note(
            &format!("pointer-comment-{id}"),
            "Comment",
            &pointer.comment,
            "What should this pointer do?",
            move |s, text, cx| {
                s.execute(
                    Command::UpdatePointer {
                        pointer_id: id,
                        from: None,
                        to: None,
                        comment: Some(text.to_owned()),
                        kind: None,
                    },
                    cx,
                );
            },
            window,
            cx,
        ));
        if pointer.has_builtin_web_action(){return body;}
        let note = if broken {
            None
        } else {
            match self.workspace["pointerStates"]
                .as_array()
                .and_then(|states| states.iter().find(|state| state["id"] == json!(id)))
                .and_then(|state| state["state"].as_str())
            {
                Some("needsGenerating") => Some("Needs generating."),
                Some("needsExporting") => Some("Needs exporting. The next export rebuilds its code."),
                Some("wired") => Some("Wired to its generated code."),
                _ => None,
            }
        };
        if let Some(note) = note {
            body = body.child(
                div()
                    .text_size(px(crate::theme::TEXT_SM))
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(note),
            );
        }
        let send_label = if pointer.comment.trim().is_empty() {
            "Ask AI"
        } else {
            "Send request"
        };
        let send_btn = crate::ui::primary_button("pointer-send-request", send_label, cx);
        let send_btn = if broken || self.inline_request_busy() {
            crate::ui::disabled(send_btn)
        } else {
            send_btn.on_click(cx.listener(move |s, _, window, cx| {
                s.request_pointer(id, window, cx);
            }))
        };
        body = body.child(send_btn);
        body
    }

    fn size_add_open(&self) -> bool {
        self.cache
            .get("boundary-size-add")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    fn set_size_add(&mut self, open: bool, cx: &mut Context<Self>) {
        self.cache.insert("boundary-size-add".into(), json!(open));
        cx.notify();
    }

    fn toggle_size_add(&mut self, cx: &mut Context<Self>) {
        let open = !self.size_add_open();
        self.set_size_add(open, cx);
    }

    fn add_page_size(
        &mut self,
        page_id: Uuid,
        label: String,
        width: u32,
        height: u32,
        preset: bool,
        cx: &mut Context<Self>,
    ) {
        let Ok(page) = self.session.project().page(page_id) else {
            return;
        };
        let Some(last) = page.sizes.last() else {
            return;
        };
        let existing = if preset {
            page.sizes
                .iter()
                .skip(1)
                .find(|candidate| candidate.width == width)
                .map(|candidate| candidate.id)
        } else {
            None
        };
        if let Some(existing) = existing {
            self.select_boundary_size(page_id, existing, cx);
            return;
        }
        let size = desegnos_core::PageSize::new_document(
            Uuid::new_v4(), label, width, height, last.kind,
            last.x + last.width as f64 + desegnos_core::TEMPLATE_GAP as f64, last.y,
        );
        let (size, moves) =
            super::boundary_layout::place_added(self.session.project(), page_id, &size);
        self.execute(
            Command::AddPageSize {
                page_id,
                size: size.clone(),
                moves,
                reference: vec![],
            },
            cx,
        );
        self.select_boundary_size(page_id, size.id, cx);
    }

    pub(super) fn duplicate_page_size(&mut self, page_id: Uuid, source_size_id: Uuid, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        let project = self.session.project();
        let Ok(page) = project.page(page_id) else { return };
        if page.sizes.len() >= desegnos_core::limits::MAX_PAGE_SIZES {
            self.set_notice("This page has the maximum number of layouts.", false, cx);
            return;
        }
        let Some(source) = page.size(source_size_id) else { return };
        let Some(last) = page.sizes.last() else { return };
        let id = Uuid::new_v4();
        let mut size = super::boundary_layout::geometry(source);
        size.id = id;
        size.label = format!("{} copy", source.label.chars().take(55).collect::<String>());
        size.x = last.x + f64::from(last.width) + f64::from(desegnos_core::TEMPLATE_GAP);
        size.y = last.y;
        let (size, moves) = super::boundary_layout::place_added(project, page_id, &size);
        self.execute(
            Command::DuplicatePageSize {
                page_id,
                source_size_id,
                size,
                moves,
                reference: vec![],
            },
            cx,
        );
        self.select_boundary_size(page_id, id, cx);
    }

    pub(super) fn duplicate_slide(&mut self, page_id: Uuid, source_size_id: Uuid, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        let project = self.session.project();
        if project.pages.len() >= desegnos_core::limits::MAX_PAGES {
            self.set_notice("This project has the maximum number of slides.", false, cx);
            return;
        }
        let Ok(page) = project.page(page_id) else { return };
        if page.output != desegnos_core::OutputType::Slide {
            return;
        }
        let Some(source) = page.size(source_size_id).or_else(|| page.sizes.first()) else {
            return;
        };
        let new_page_id = Uuid::new_v4();
        let new_size_id = Uuid::new_v4();
        let base_name = page.name.trim();
        let mut copy_num = 1usize;
        let name = loop {
            let candidate = if copy_num == 1 {
                format!("{} copy", base_name.chars().take(55).collect::<String>())
            } else {
                format!("{} copy {copy_num}", base_name.chars().take(48).collect::<String>())
            };
            if !project.pages.iter().any(|p| p.name == candidate) {
                break candidate;
            }
            copy_num += 1;
        };
        let short = &new_page_id.simple().to_string()[..8];
        let path = format!("/slide-{short}");
        let mut size = super::boundary_layout::geometry(source);
        size.id = new_size_id;
        size.x = source.x + f64::from(source.width) + f64::from(desegnos_core::TEMPLATE_GAP);
        size.y = source.y;
        let (placed_size, moves) = super::boundary_layout::place_added(project, new_page_id, &size);
        let dest_page = desegnos_core::Page {
            id: new_page_id,
            name,
            path,
            output: desegnos_core::OutputType::Slide,
            included: page.included,
            background: page.background.clone(),
            appearance: page.appearance,
            sizes: vec![desegnos_core::PageSize::new_document(
                new_size_id,
                placed_size.label,
                placed_size.width,
                placed_size.height,
                placed_size.kind,
                placed_size.x,
                placed_size.y,
            )]
            .into(),
        };
        self.execute(
            Command::DuplicateSlide {
                source_page_id: page_id,
                source_size_id: source.id,
                page: dest_page,
                moves,
                reference: vec![],
            },
            cx,
        );
        self.select_boundary_size(new_page_id, new_size_id, cx);
    }

    pub(super) fn select_boundary_size(
        &mut self,
        page_id: Uuid,
        size_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        self.select_boundary(page_id, size_id);
        cx.notify();
    }

    fn boundary_kind_select(
        &mut self,
        key: &str,
        value: &str,
        choose: impl Fn(&mut AppView, &str, &mut Context<AppView>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (state, fresh) = self.fields.labelled_choice(
            key,
            vec![
                crate::widgets::ChoiceOption {
                    label: "Grow".into(),
                    value: "page".into(),
                },
                crate::widgets::ChoiceOption {
                    label: "Fixed".into(),
                    value: "screen".into(),
                },
            ],
            value,
            window,
            cx,
        );
        if fresh {
            cx.subscribe_in(
                &state,
                window,
                move |s, _, event, _, cx| {
                    if let gpui_component::select::SelectEvent::Confirm(Some(value)) = event {
                        choose(s, value, cx);
                    }
                },
            )
            .detach();
        }
        div()
            .flex_none()
            .child(crate::ui::props_select(&state, Some(px(72.)), cx))
    }

    #[allow(clippy::too_many_arguments)]
    fn update_page_size(
        &mut self,
        page_id: Uuid,
        size_id: Uuid,
        label: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
        kind: Option<BoundaryKind>,
        cx: &mut Context<Self>,
    ) {
        let Ok(page) = self.session.project().page(page_id) else {
            return;
        };
        let Some(mut resized) = page.size(size_id).map(super::boundary_layout::geometry) else {
            return;
        };
        let unchanged = label.as_ref().is_none_or(|label| &resized.label == label)
            && width.is_none_or(|width| resized.width == width)
            && height.is_none_or(|height| resized.height == height)
            && kind.is_none_or(|kind| resized.kind == kind);
        if unchanged {
            return;
        }
        let changes_label = label.is_some();
        if let Some(label) = label {
            resized.label = label;
        }
        if let Some(width) = width {
            resized.width = width;
        }
        if let Some(height) = height {
            resized.height = height;
        }
        if let Some(kind) = kind {
            resized.kind = kind;
        }
        let (moves, reference) =
            super::boundary_layout::place(self.session.project(), page_id, &resized);
        self.execute(
            Command::UpdatePageSize {
                page_id,
                size_id,
                label: changes_label.then(|| resized.label.clone()),
                width: width.is_some().then_some(resized.width),
                height: height.is_some().then_some(resized.height),
                kind,
                moves,
                reference,
            },
            cx,
        );
    }

    pub(super) fn boundary_properties(
        &mut self,
        mut body: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected_boundaries = self.selected_boundaries();
        if selected_boundaries.len() > 1 {
            let t = crate::theme::tokens(cx);
            let mut slide_page_ids = Vec::new();
            let mut seen_pages = BTreeSet::new();
            let mut all_slides = true;
            for &(p_id, _) in &selected_boundaries {
                if let Ok(p) = self.session.project().page(p_id) {
                    if p.output != desegnos_core::OutputType::Slide {
                        all_slides = false;
                    } else if seen_pages.insert(p_id) {
                        slide_page_ids.push(p_id);
                    }
                }
            }
            let title_text = if all_slides && slide_page_ids.len() > 1 {
                format!("{} slides", slide_page_ids.len())
            } else {
                format!("{} boundaries", selected_boundaries.len())
            };
            body = body.child(
                div()
                    .w_full()
                    .text_size(px(crate::theme::TEXT_SM))
                    .font_weight(crate::theme::WEIGHT_BOLD)
                    .child(title_text),
            );
            if all_slides && !slide_page_ids.is_empty() {
                if let Some(section) = self.slide_behaviour_section(&slide_page_ids, None, window, cx) {
                    body = body.child(self.property_section("props-slide-behaviour", "Behaviour", section, cx));
                }
            }
            let to_delete = selected_boundaries.clone();
            let delete_label = if all_slides { "Delete slides" } else { "Delete boundaries" };
            body = body.child(
                div().w_full().flex().child(
                    crate::ui::dock_action("boundary-delete-multi", delete_label, cx)
                        .text_color(t.danger)
                        .border_color(rgba(0x00000000))
                        .bg(rgba(0x00000000))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.delete_boundaries(&to_delete, cx);
                        })),
                ),
            );
            return body;
        }
        let Some((page_id, size_id)) = self.boundary else {
            return body;
        };
        let Ok(page) = self.session.project().page(page_id) else {
            return body;
        };
        let page = super::boundary_layout::page_geometry(page);
        let Some(size) = page.size(size_id).map(super::boundary_layout::geometry) else {
            return body;
        };
        let t = crate::theme::tokens(cx);
        let kind_word = match page.output {
            desegnos_core::OutputType::Slide => "Slide",
            desegnos_core::OutputType::Image => "Image",
            desegnos_core::OutputType::Webpage => "Page",
        };
        body = body.child(
            div()
                .w_full()
                .text_size(px(crate::theme::TEXT_SM))
                .font_weight(crate::theme::WEIGHT_BOLD)
                .child(kind_word.to_owned()),
        );
        let name_now = page.name.clone();
        body = body.child(self.field_text(
            &format!("boundary-name-{page_id}"),
            Some(&page.name),
            "Name",
            move |s, text, cx| {
                let name = text.trim();
                if name.is_empty() || name == name_now {
                    return;
                }
                s.invoke(
                    "__page",
                    json!({"pageId": page_id, "values": {"name": name}}),
                    cx,
                );
            },
            window,
            cx,
        ));
        if page.output == desegnos_core::OutputType::Webpage {
            let state = self.property_state(
                &format!("boundary-path-{page_id}"),
                &page.path,
                "/path",
                FieldMode::Single,
                true,
                Rc::new(move |s, text, cx| {
                    let path = text.trim();
                    if !path.starts_with('/') {
                        return;
                    }
                    s.invoke(
                        "__page",
                        json!({"pageId": page_id, "values": {"path": path}}),
                        cx,
                    );
                }),
                Some(property_fields::FieldRule::new(
                    |text| text.trim().starts_with('/'),
                    "Start the path with /.",
                )),
                window,
                cx,
            );
            let hint = self.constraint_hint(&format!("boundary-path-{page_id}"), cx);
            body = body.child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .child(crate::ui::property_row(
                        "URL",
                        None,
                        crate::ui::field_input(&state, cx),
                        px(124.),
                        cx,
                    ))
                    .children(hint),
            );
        }
        let source = desegnos_core::PointerSource::Boundary {
            page_id,
            size_id: None,
        };
        let note = self.behaviour_note(&source, cx);
        if page.output == desegnos_core::OutputType::Slide {
            if let Some(section) = self.slide_behaviour_section(&[page_id], note, window, cx) {
                body = body.child(self.property_section("props-slide-behaviour", "Behaviour", section, cx));
            }
        } else if let Some(note) = note {
            body = body.child(self.property_section("props-behaviour", "Behaviour", note, cx));
        }
        let (preview_min, preview_max) = page.sizes.iter().fold(
            (size.width, size.width),
            |(min, max), linked| (min.min(linked.width), max.max(linked.width)),
        );
        let preview = self.responsive_width(
            div()
                .id("boundary-preview-body")
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_3)),
            &page,
            &size,
            window,
            cx,
        );
        if page.output == desegnos_core::OutputType::Webpage && preview_min < preview_max {
            body = body.child(self.property_section(
                "boundary-preview",
                "Responsive preview",
                div().w_full().child(preview),
                cx,
            ));
        }

        let boundary_colour=self.session.project().styles.page_backgrounds.get(&page_id)
            .and_then(|id|self.session.project().styles.colour_value(*id,self.palette_dark_for_page(page_id,cx)))
            .unwrap_or(&page.background).to_owned();
        let colour = self.colour_field_preview(
            &format!("boundary-background-{page_id}"),
            "Background",
            (boundary_colour != "transparent").then_some(boundary_colour.as_str()),
            false,
            "#ffffff",
            true,
            "boundary-background",
            move |s, value, pinned_id, cx| {
                let value = value.unwrap_or_else(|| "transparent".into());
                s.execute(
                    Command::SetPageBackground {
                        page_id,
                        background: value,
                        style_id: pinned_id,
                    },
                    cx,
                );
            },
            move |s, value| {
                let value = value.unwrap_or_else(|| "transparent".into());
                let project = s.session.project();
                project
                    .apply(
                        project.revision,
                        Command::SetPageBackground {
                            page_id,
                            background: value,
                            style_id: None,
                        },
                    )
                    .ok()
            },
            window,
            cx,
        );
        let current = super::property_colour::colour_hex(&boundary_colour);
        let mut swatches = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_2));
        for (index, (preset, name)) in [
            (0xffffff_u32, "White"),
            (0xf7f7f5, "Off-white"),
            (0xe9e9e9, "Light grey"),
            (0x1f1f1f, "Dark grey"),
            (0x121212, "Near-black"),
            (0x000000, "Black"),
        ]
        .into_iter()
        .enumerate()
        {
            let hex = format!("#{preset:06x}");
            let selected = current.as_deref() == Some(hex.as_str());
            swatches = swatches.child(
                div()
                    .id(SharedString::from(format!("boundary-background-{index}")))
                    .flex_none()
                    .w(px(crate::theme::PROPS_FIELD))
                    .h(px(crate::theme::PROPS_FIELD))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_2()
                    .border_color(if selected { t.accent } else { t.border })
                    .bg(rgb(preset))
                    .cursor_pointer()
                    .tooltip(crate::ui::tip(name))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.execute(
                            Command::SetPageBackground {
                                page_id,
                                background: hex.clone(),
                                style_id: None,
                            },
                            cx,
                        );
                    })),
            );
        }
        let appearance_now = match page.appearance {
            Some(desegnos_core::Appearance::Light) => "light",
            Some(desegnos_core::Appearance::Dark) => "dark",
            None => "auto",
        };
        let mode_choice = self.field_choice(
            &format!("boundary-appearance-{page_id}"),
            "Mode",
            Some(appearance_now),
            &[("auto", "Auto"), ("light", "Light"), ("dark", "Dark")],
            move |s, value, cx| {
                let appearance = match value {
                    "light" => Some(desegnos_core::Appearance::Light),
                    "dark" => Some(desegnos_core::Appearance::Dark),
                    _ => None,
                };
                s.execute(
                    Command::SetPageAppearance {
                        page_id,
                        appearance,
                    },
                    cx,
                );
            },
            cx,
        );
        body = body.child(self.property_section(
            "boundary-background",
            "Background",
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::PROPS_ROW))
                .child(colour)
                .child(swatches)
                .child(mode_choice),
            cx,
        ));

        let base_id = page.base_size_id();
        let web_presets = [
            desegnos_core::SizePreset::Phone,
            desegnos_core::SizePreset::Tablet,
            desegnos_core::SizePreset::Desktop,
        ]
        .map(|preset| preset.dimensions(0, 0));
        let output_presets: Vec<(String, u32, u32)> = match page.output {
            desegnos_core::OutputType::Slide => vec![
                ("16:9".to_owned(), 1920, 1080),
                ("4:3".to_owned(), 1024, 768),
            ],
            desegnos_core::OutputType::Image => vec![
                ("Square".to_owned(), 1080, 1080),
                ("Portrait".to_owned(), 1080, 1350),
                ("Story".to_owned(), 1080, 1920),
                ("Landscape".to_owned(), 1200, 630),
            ],
            desegnos_core::OutputType::Webpage => web_presets.to_vec(),
        };
        let fixed_presets = page.output != desegnos_core::OutputType::Webpage;
        let mut sizes = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(crate::theme::PROPS_ROW));
        for linked in page.sizes.clone() {
            let linked_id = linked.id;
            let size_name = if fixed_presets {
                output_presets
                    .iter()
                    .find(|(_, width, height)| *width == linked.width && *height == linked.height)
                    .map_or_else(
                        || format!("{} × {}", linked.width, linked.height),
                        |(label, _, _)| label.clone(),
                    )
            } else {
                linked.label.clone()
            };
            let label = size_name;
            let label_row = div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(t.text)
                .child(label.clone());
            let mut head = div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .child(label_row);
            if !fixed_presets {
                head = head.child(self.boundary_kind_select(
                    &format!("boundary-kind-{linked_id}"),
                    if linked.kind == BoundaryKind::Page {
                        "page"
                    } else {
                        "screen"
                    },
                    move |s, value, cx| {
                        let kind = if value == "page" {
                            BoundaryKind::Page
                        } else {
                            BoundaryKind::Screen
                        };
                        s.update_page_size(page_id, linked_id, None, None, None, Some(kind), cx);
                    },
                    window,
                    cx,
                ));
            }
            if page.sizes.len() > 1 {
                let name = label;
                head = head.child(
                    crate::ui::icon_button_sm(
                        SharedString::from(format!("boundary-remove-size-{linked_id}")),
                        "trash",
                        cx,
                    )
                    .tooltip(crate::ui::tip(format!("Remove {name} size")))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.execute(
                            Command::RemovePageSize {
                                page_id,
                                size_id: linked_id,
                            },
                            cx,
                        );
                        s.boundary = None;
                        cx.notify();
                    })),
                );
            }
            let mut pair = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::PROPS_ROW));
            pair = pair.child(self.field_number(
                &format!("boundary-width-{linked_id}"),
                property_fields::NumberFieldPrefix::Label("Width", None),
                Some("px"),
                Some(f64::from(linked.width)),
                "Width",
                move |s, text, cx| {
                    let Ok(value) = text.trim().parse::<f64>() else {
                        return;
                    };
                    let width = value.round();
                    let (low, high) = (1., f64::from(desegnos_core::limits::MAX_VIEWPORT_SIDE));
                    if !(low..=high).contains(&width) {
                        return;
                    }
                    s.update_page_size(
                        page_id,
                        linked_id,
                        None,
                        Some(width as u32),
                        None,
                        None,
                        cx,
                    );
                },
                property_fields::FieldRule::whole(
                    1.,
                    f64::from(desegnos_core::limits::MAX_VIEWPORT_SIDE),
                ),
                window,
                cx,
            ));
            pair = pair.child(self.field_number(
                &format!("boundary-height-{linked_id}"),
                property_fields::NumberFieldPrefix::Label("Height", None),
                Some("px"),
                Some(f64::from(linked.height)),
                "Height",
                move |s, text, cx| {
                    let Ok(value) = text.trim().parse::<f64>() else {
                        return;
                    };
                    let height = value.round();
                    let (low, high) = (1., f64::from(desegnos_core::limits::MAX_VIEWPORT_SIDE));
                    if !(low..=high).contains(&height) {
                        return;
                    }
                    s.update_page_size(
                        page_id,
                        linked_id,
                        None,
                        None,
                        Some(height as u32),
                        None,
                        cx,
                    );
                },
                property_fields::FieldRule::whole(
                    1.,
                    f64::from(desegnos_core::limits::MAX_VIEWPORT_SIDE),
                ),
                window,
                cx,
            ));
            sizes = sizes.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(crate::theme::SPACE_2))
                    .child(head)
                    .child(pair),
            );
        }
        if size_id != base_id {
            let base_label = page.base_size().label.clone();
            let target_label = size.label.clone();
            sizes = sizes.child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .gap(px(crate::theme::SPACE_2))
                    .child(
                        crate::ui::dock_action(
                            "boundary-adapt-size",
                            format!("Replace from {base_label}"),
                            cx,
                        )
                        .tooltip(crate::ui::tip(
                            "Copy layers and code verbatim from the base layout",
                        ))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.execute(
                                Command::AdaptLayout {
                                    page_id,
                                    source_size_id: base_id,
                                    size_id,
                                },
                                cx,
                            );
                        })),
                    )
                    .child(
                        crate::ui::dock_action(
                            "boundary-ai-adapt-size",
                            format!("Adapt from {} with AI", page.base_size().label),
                            cx,
                        )
                        .tooltip(crate::ui::tip(
                            "Open an AI request to adapt the base layout for this width",
                        ))
                        .on_click(cx.listener(move |s, _, window, cx| {
                            let targets = vec![desegnos_core::RequestTarget::Boundary {
                                page: page_id,
                                size: Some(size_id),
                            }];
                            s.request_draft = Some(RequestDraft {
                                targets: targets.clone(),
                                area: None,
                            });
                            s.cache.insert("request-targets".into(), json!(targets));
                            s.cache.remove("request-area");
                            let prompt = format!("Adapt {base_label} to {target_label}");
                            let input = s.fields.state(
                                "request-draft",
                                &prompt,
                                FieldMode::Multiline,
                                window,
                                cx,
                            );
                            input.update(cx, |input, cx| {
                                input.set_value(&prompt, window, cx);
                                input.focus(window, cx);
                            });
                            cx.notify();
                        })),
                    ),
            );
        }
        if page.output == desegnos_core::OutputType::Slide && page.sizes.len() == 1 {
            if self.session.project().pages.len() < desegnos_core::limits::MAX_PAGES {
                sizes = sizes.child(div().w_full().flex().child(
                    crate::ui::dock_action("boundary-duplicate-slide", "Duplicate slide", cx)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.duplicate_slide(page_id, size_id, cx);
                        })),
                ));
            }
        } else if page.sizes.len() < desegnos_core::limits::MAX_PAGE_SIZES {
            sizes = sizes.child(div().w_full().flex().child(
                crate::ui::dock_action("boundary-duplicate-size", "Duplicate layout", cx)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.duplicate_page_size(page_id, size_id, cx);
                    })),
            ));
        }
        let selected_label = size.label.to_ascii_lowercase();
        let selected_width = size.width;
        let selected_height = size.height;
        let mut presets = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_2));
        for (label, width, height) in output_presets {
            let button = crate::ui::dock_action(
                SharedString::from(format!("boundary-preset-{label}")),
                label.clone(),
                cx,
            )
            .tooltip(crate::ui::tip(format!("{width} × {height}")))
            .when(
                if fixed_presets {
                    selected_width == width && selected_height == height
                } else {
                    selected_label == label.to_ascii_lowercase() || selected_width == width
                },
                |button| crate::ui::active(button, cx),
            );
            let existing = if fixed_presets {
                Some(size_id)
            } else {
                page.sizes
                    .iter()
                    .find(|candidate| {
                        candidate.label.eq_ignore_ascii_case(&label) || candidate.width == width
                    })
                    .map(|candidate| candidate.id)
            };
            presets = presets.child(button.on_click(cx.listener(move |s, _, _, cx| {
                match (fixed_presets, existing) {
                    (true, Some(active)) => s.update_page_size(
                        page_id,
                        active,
                        Some(label.clone()),
                        Some(width),
                        Some(height),
                        None,
                        cx,
                    ),
                    (true, None) => {}
                    (false, Some(id)) => s.select_boundary_size(page_id, id, cx),
                    (false, None) => s.add_page_size(page_id, label.clone(), width, height, true, cx),
                }
            })));
        }
        sizes = sizes.child(presets);
        let adding = self.size_add_open();
        if adding {
            if !fixed_presets {
                let mut add_presets = div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(crate::theme::SPACE_2));
                for (label, width, height) in web_presets {
                    add_presets = add_presets.child(
                        crate::ui::dock_action(
                            SharedString::from(format!("boundary-add-size-{label}")),
                            format!("Add {label}"),
                            cx,
                        )
                        .flex_auto()
                        .tooltip(crate::ui::tip(format!("{width} × {height}")))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.add_page_size(page_id, label.clone(), width, height, true, cx);
                            s.set_size_add(false, cx);
                        })),
                    );
                }
                sizes = sizes.child(add_presets);
            }
            let width_key = format!("custom-size-width-{size_id}");
            let height_key = format!("custom-size-height-{size_id}");
            let width_state = self
                .fields
                .state(&width_key, "1280", FieldMode::Single, window, cx);
            let height_state = self
                .fields
                .state(&height_key, "800", FieldMode::Single, window, cx);
            let whole = |text: &str| {
                text.trim().parse::<u32>().ok().is_some_and(|value| {
                    (1..=desegnos_core::limits::MAX_VIEWPORT_SIDE).contains(&value)
                })
            };
            let custom_valid = whole(&self.fields.value(&width_key, cx))
                && whole(&self.fields.value(&height_key, cx));
            let mut custom = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::PROPS_ROW))
                .child(crate::ui::property_row(
                    "Width",
                    None,
                    crate::ui::prefixed_field(
                        SharedString::from(format!("field-{width_key}")),
                        "",
                        Some("px"),
                        &width_state,
                        false,
                        None,
                        cx,
                    ),
                    px(124.),
                    cx,
                ))
                .child(crate::ui::property_row(
                    "Height",
                    None,
                    crate::ui::prefixed_field(
                        SharedString::from(format!("field-{height_key}")),
                        "",
                        Some("px"),
                        &height_state,
                        false,
                        None,
                        cx,
                    ),
                    px(124.),
                    cx,
                ));
            let add = crate::ui::dock_action("boundary-add-custom-size", "Add", cx)
                .flex_none()
                .tooltip(crate::ui::tip("Add custom size"));
            custom = custom.child(if custom_valid {
                add.on_click(cx.listener(move |s, _, _, cx| {
                    let (Some(width), Some(height)) = (
                        s.fields.value(&width_key, cx).trim().parse::<u32>().ok(),
                        s.fields.value(&height_key, cx).trim().parse::<u32>().ok(),
                    ) else {
                        s.error = Some("Enter whole pixel dimensions.".into());
                        cx.notify();
                        return;
                    };
                    s.add_page_size(
                        page_id,
                        desegnos_core::size_label(width).to_owned(),
                        width,
                        height,
                        false,
                        cx,
                    );
                }))
            } else {
                crate::ui::disabled(add)
            });
            sizes = sizes.child(custom);
        }
        body = body.child(self.property_section_add(
            "boundary-sizes",
            "Sizes",
            property_fields::SectionAdd {
                label: if fixed_presets {
                    "Add custom size"
                } else {
                    "Add a layout"
                },
                expanded: adding,
                action: Self::toggle_size_add,
            },
            sizes,
            cx,
        ));

        body = body.child(div().w_full().flex().child(
            crate::ui::dock_action(
                "boundary-delete",
                if page.sizes.len() > 1 {
                    "Delete layout".to_owned()
                } else {
                    format!("Delete {}", kind_word.to_lowercase())
                },
                cx,
            )
            .text_color(t.danger)
            .border_color(rgba(0x00000000))
            .bg(rgba(0x00000000))
            .on_click(cx.listener(move |s, _, _, cx| s.delete_boundary(page_id, size_id, cx))),
        ));
        body
    }

    pub(super) fn pick_image(&mut self, cx: &mut Context<Self>) {
        self.choose_image(None, cx);
    }
    pub(super) fn replace_image(&mut self, cx: &mut Context<Self>) {
        let target = self.selected.filter(|_| {
            self.hit()
                .is_some_and(|h| h.element.kind == ElementKind::Image)
        });
        if target.is_some() {
            self.choose_image(target, cx);
        }
    }
    fn choose_image(&mut self, replacement: Option<(Uuid, Uuid, Uuid)>, cx: &mut Context<Self>) {
        self.flush_properties(cx);
        let project = self.session.project().id;
        let session_id = self.workspace["history"]["sessionId"].clone();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a picture".into()),
        });
        cx.spawn(async move |app, cx| {
            let Ok(Ok(Some(paths))) = picker.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let source_path = super::files::display_user_path(&path);
            let result = cx
                .background_executor()
                .spawn(async move { super::files::read_picture(&path) })
                .await;
            let _ = app.update(cx, |s, cx| {
                if s.session.project().id != project
                    || s.workspace["history"]["sessionId"] != session_id
                {
                    return;
                }
                match result {
                    Ok((uri, width, height)) => {
                        if let Some((page, id, size)) = replacement {
                            s.execute(
                                Command::UpdateElements {
                                    page_id: page,
                                    patches: vec![ElementPatch {
                                        id,
                                        size_id: Some(size),
                                        picture_data_uri: Some(uri),
                                        image_source: Some(Some(source_path)),
                                        ..Default::default()
                                    }],
                                },
                                cx,
                            );
                        } else {
                            s.place_image(uri, width, height, Some(source_path), cx);
                        }
                    }
                    Err(e) => {
                        s.error = Some(format!("Couldn't open that picture: {e}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
    pub(super) fn place_image(
        &mut self,
        uri: String,
        width: u32,
        height: u32,
        source_path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some((page, size)) = self.boundary_target(|project| project.pages.first()) else {
            self.error = Some("Add a boundary before placing a picture.".into());
            cx.notify();
            return;
        };
        let scale = (480. / width.max(1) as f64).min(1.);
        let mut element = empty_element(
            ElementKind::Image,
            Rect {
                x: 40.,
                y: 40.,
                width: width.max(1) as f64 * scale,
                height: height.max(1) as f64 * scale,
            },
        );
        element.meta.image_source = source_path;
        let page_ref = self.session.project().page(page).ok();
        let element = Self::for_background(element, page_ref);
        let element = self.with_picked_colours(
            element,
            page_ref.map(|page| page.background.as_str()),
        );
        let id = element.id;
        let index = self.insertion_index(page, size);
        self.execute(
            Command::InsertElements {
                page_id: page,
                parent_id: None,
                index,
                elements: vec![element],
                picture_data_uri: Some(uri),
                size_id: Some(size),
            },
            cx,
        );
        self.selected = Some((page, id, size));
        self.additional.clear();
        self.selected_items.clear();
    }
}
