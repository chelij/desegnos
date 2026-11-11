use super::*;
use desegnos_core::{
    BoundaryKind, PageSize, Pointer, PointerKind, PointerSource, PointerTarget, ReferenceKind,
};

impl AppView {
    pub(super) fn pointer_points(
        &self,
        pointer: &Pointer,
    ) -> Option<(desegnos_core::RequestPoint, desegnos_core::RequestPoint)> {
        use desegnos_core::RequestPoint;
        let endpoint =
            |page: Uuid, size: Option<Uuid>, element: Option<Uuid>| -> Option<RequestPoint> {
                let r = if let Some(id) = element {
                    self.hits
                        .iter()
                        .find(|h| {
                            h.page == page && h.element.id == id && size.is_none_or(|s| s == h.size)
                        })
                        .map(|h| h.rect)
                } else {
                    self.canvas_project()
                        .page(page)
                        .ok()
                        .and_then(|p| p.sizes.iter().find(|s| size.is_none_or(|id| s.id == id)))
                        .map(|s| Rect {
                            x: s.x,
                            y: s.y,
                            width: s.width as f64,
                            height: s.height as f64,
                        })
                }?;
                Some(RequestPoint {
                    x: r.x + r.width / 2.,
                    y: r.y + r.height / 2.,
                })
            };
        let from = match pointer.from {
            PointerSource::Element {
                page_id,
                element_id,
                size_id,
            } => endpoint(page_id, size_id, Some(element_id)),
            PointerSource::Boundary { page_id, size_id } => endpoint(page_id, size_id, None),
        }?;
        let to = match &pointer.to {
            PointerTarget::Element {
                page_id,
                element_id,
                size_id,
            } => endpoint(*page_id, *size_id, Some(*element_id)),
            PointerTarget::Boundary { page_id, size_id } => endpoint(*page_id, *size_id, None),
            PointerTarget::Reference { item_id } => self
                .canvas_project()
                .reference
                .iter()
                .find(|r| r.id == *item_id)
                .map(|r| RequestPoint {
                    x: r.rect.x + r.rect.width / 2.,
                    y: r.rect.y + r.rect.height / 2.,
                }),
            PointerTarget::Url { .. } => Some(RequestPoint {
                x: from.x + 160. / self.camera[2],
                y: from.y + 80. / self.camera[2],
            }),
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
            .map(|(p, s)| (p, s.clone()))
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
        let x = (f64::from(e.position.x) - self.camera[0]) / self.camera[2];
        let y = (f64::from(e.position.y) - self.camera[1]) / self.camera[2];
        if self.tool == "select"
            && let Some((page, size_id)) = self.boundary
            && let Some(size) = self
                .session
                .project()
                .page(page)
                .ok()
                .and_then(|p| p.size(size_id))
                .cloned()
        {
            let edge = 8. / self.camera[2];
            if (x - size.x - size.width as f64).abs() < edge
                && (y - size.y - size.height as f64).abs() < edge
            {
                self.begin_item_drag(e, DragItem::BoundaryResize(page, size));
                return true;
            }
        }
        if matches!(self.tool, "boundary" | "note" | "request") {
            return false;
        }
        let hit = self
            .hits
            .iter()
            .rev()
            .find(|h| {
                h.painted
                    && x >= h.rect.x
                    && y >= h.rect.y
                    && x <= h.rect.x + h.rect.width
                    && y <= h.rect.y + h.rect.height
            })
            .cloned();
        let boundary = self.boundary_at(x, y);
        let reference = self
            .session
            .project()
            .reference
            .iter()
            .rev()
            .find(|r| {
                x >= r.rect.x
                    && y >= r.rect.y
                    && x <= r.rect.x + r.rect.width
                    && y <= r.rect.y + r.rect.height
            })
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
                    self.execute(
                        Command::AddPointer {
                            pointer: Pointer {
                                id,
                                from,
                                to,
                                comment: "".into(),
                                kind: PointerKind::Reference,
                                wiring: None,
                                play: None,
                                play_comment: String::new(),
                            },
                        },
                        cx,
                    );
                    self.pointer = Some(id);
                    self.selected = None;
                    self.tool = "select";
                }
            } else {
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
                if deferred_toggle && let Some(drag) = &mut self.drag {
                    drag.toggle_item = Some(CanvasItem::Reference(id));
                }
            }
            self.boundary = None;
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
    pub(super) fn render_canvas_items(&self, _: &mut Window, cx: &Context<Self>) -> Div {
        let [x, y, z] = self.camera;
        let mut layer = div().absolute().inset_0();
        for item in &self.canvas_project().reference {
            let r = item.rect;
            let mut node = div()
                .text_color(rgb(0x222222))
                .absolute()
                .left(px((x - LEFT + r.x * z) as f32))
                .top(px((y - TOP + r.y * z) as f32))
                .w(px((r.width * z) as f32))
                .h(px((r.height * z) as f32))
                .p_2()
                .overflow_hidden()
                .border_1()
                .border_color(rgb(if self.reference_selected(item.id) {
                    0x0d99ff
                } else {
                    0xd4d4d4
                }));
            node = match &item.kind {
                ReferenceKind::Note { text } => node.bg(rgb(0xfff5bf)).child(text.clone()),
                ReferenceKind::Link { url, title } => node
                    .bg(rgb(0xffffff))
                    .child(title.clone())
                    .child(url.clone()),
                ReferenceKind::Swatch { color: fill } => node.bg(color(fill)),
                ReferenceKind::Image { picture, .. } => {
                    if let Some((mime, bytes)) = self.canvas_project().picture_bytes(*picture) {
                        if let Some(format) = ImageFormat::from_mime_type(&mime) {
                            node.child(
                                img(Arc::new(Image::from_bytes(format, bytes)))
                                    .size_full()
                                    .object_fit(ObjectFit::Contain),
                            )
                        } else {
                            node
                        }
                    } else {
                        node
                    }
                }
                ReferenceKind::Element { .. } => node,
            };
            layer = layer.child(node);
        }
        let endpoint =
            |page: Uuid, size: Option<Uuid>, element: Option<Uuid>| -> Option<Point<Pixels>> {
                let r = if let Some(id) = element {
                    self.hits
                        .iter()
                        .find(|h| {
                            h.page == page && h.element.id == id && size.is_none_or(|s| s == h.size)
                        })
                        .map(|h| h.rect)
                } else {
                    self.session
                        .project()
                        .page(page)
                        .ok()
                        .and_then(|p| p.sizes.iter().find(|s| size.is_none_or(|id| s.id == id)))
                        .map(|s| Rect {
                            x: s.x,
                            y: s.y,
                            width: s.width as f64,
                            height: s.height as f64,
                        })
                }?;
                Some(point(
                    px((x + (r.x + r.width / 2.) * z) as f32),
                    px((y + (r.y + r.height / 2.) * z) as f32),
                ))
            };
        for pointer in &self.canvas_project().pointers {
            let from = match pointer.from {
                PointerSource::Element {
                    page_id,
                    element_id,
                    size_id,
                } => endpoint(page_id, size_id, Some(element_id)),
                PointerSource::Boundary { page_id, size_id } => endpoint(page_id, size_id, None),
            };
            let to = match &pointer.to {
                PointerTarget::Element {
                    page_id,
                    element_id,
                    size_id,
                } => endpoint(*page_id, *size_id, Some(*element_id)),
                PointerTarget::Boundary { page_id, size_id } => endpoint(*page_id, *size_id, None),
                PointerTarget::Reference { item_id } => self
                    .session
                    .project()
                    .reference
                    .iter()
                    .find(|r| r.id == *item_id)
                    .map(|r| {
                        point(
                            px((x + (r.rect.x + r.rect.width / 2.) * z) as f32),
                            px((y + (r.rect.y + r.rect.height / 2.) * z) as f32),
                        )
                    }),
                PointerTarget::Url { .. } => from.map(|p| point(p.x + px(160.), p.y + px(80.))),
            };
            let (Some(from), Some(to)) = (from, to) else {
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
            layer = layer.child(
                div()
                    .id(SharedString::from(format!("pointer-{id}")))
                    .absolute()
                    .left(px((f64::from(from.x + to.x) / 2. - LEFT) as f32))
                    .top(px((f64::from(from.y + to.y) / 2. - TOP) as f32))
                    .p_2()
                    .bg(rgb(0xf1eafa))
                    .text_color(rgb(0x3b2a5b))
                    .rounded_sm()
                    .cursor_pointer()
                    .child(if pointer.comment.is_empty() {
                        "Pointer".into()
                    } else {
                        pointer.comment.clone()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                            s.select_item(CanvasItem::Pointer(id), e.modifiers.shift);
                            s.drag = None;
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
        if let ReferenceKind::Note { text } = &item.kind {
            body = body
                .child(self.fields.input(
                    &format!("reference-{id}"),
                    "Note",
                    text.clone(),
                    FieldMode::Multiline,
                    window,
                    cx,
                ))
                .child(self.button(
                    "save-note",
                    "Save note",
                    move |s, _, cx| {
                        let text = s.fields.value(&format!("reference-{id}"), cx);
                        s.execute(
                            Command::UpdateReferenceItem {
                                item_id: id,
                                rect: None,
                                text: Some(text),
                                url: None,
                                title: None,
                                color: None,
                            },
                            cx,
                        );
                    },
                    cx,
                ));
        }
        for (field, label, value) in [
            ("x", "X", item.rect.x),
            ("y", "Y", item.rect.y),
            ("width", "Width", item.rect.width),
            ("height", "Height", item.rect.height),
        ] {
            body = body.child(self.fields.input(
                &format!("reference-{id}-{field}"),
                label,
                value.to_string(),
                FieldMode::Single,
                window,
                cx,
            ));
        }
        let editable = match &item.kind {
            ReferenceKind::Link { url, title } => vec![
                ("url", "Address", url.clone()),
                ("title", "Title", title.clone()),
            ],
            ReferenceKind::Swatch { color } => vec![("color", "Colour", color.clone())],
            _ => vec![],
        };
        for (field, label, value) in &editable {
            body = body.child(self.fields.input(
                &format!("reference-{id}-{field}"),
                label,
                value.clone(),
                FieldMode::Single,
                window,
                cx,
            ));
        }
        body = body.child(self.button(
            "apply-reference",
            "Apply",
            move |s, _, cx| {
                let values = ["x", "y", "width", "height"].map(|field| {
                    s.fields
                        .value(&format!("reference-{id}-{field}"), cx)
                        .parse::<f64>()
                        .ok()
                        .filter(|v| v.is_finite())
                });
                let [Some(x), Some(y), Some(width), Some(height)] = values else {
                    s.error = Some("Enter valid reference dimensions.".into());
                    cx.notify();
                    return;
                };
                let field = |name| {
                    editable
                        .iter()
                        .any(|(key, _, _)| *key == name)
                        .then(|| s.fields.value(&format!("reference-{id}-{name}"), cx))
                };
                s.execute(
                    Command::UpdateReferenceItem {
                        item_id: id,
                        rect: Some(Rect {
                            x,
                            y,
                            width,
                            height,
                        }),
                        text: None,
                        url: field("url"),
                        title: field("title"),
                        color: field("color"),
                    },
                    cx,
                );
            },
            cx,
        ));
        body.child(self.button(
            "remove-reference",
            "Delete reference",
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
        body = self.pointer_endpoints(body, &pointer, window, cx);
        body = body
            .child(self.fields.input(
                &format!("pointer-comment-{id}"),
                "Comment",
                pointer.comment,
                FieldMode::Multiline,
                window,
                cx,
            ))
            .child(self.button(
                "save-pointer",
                "Save comment",
                move |s, _, cx| {
                    let comment = s.fields.value(&format!("pointer-comment-{id}"), cx);
                    s.execute(
                        Command::UpdatePointer {
                            pointer_id: id,
                            from: None,
                            to: None,
                            comment: Some(comment),
                            kind: None,
                        },
                        cx,
                    );
                },
                cx,
            ));
        for (kind, label) in [
            (PointerKind::Reference, "Read only"),
            (PointerKind::Change, "May change"),
        ] {
            body = body.child(self.button(
                &format!("pointer-kind-{label}"),
                label,
                move |s, _, cx| {
                    s.execute(
                        Command::UpdatePointer {
                            pointer_id: id,
                            from: None,
                            to: None,
                            comment: None,
                            kind: Some(kind),
                        },
                        cx,
                    )
                },
                cx,
            ));
        }
        body.child(self.button(
            "remove-pointer",
            "Delete pointer",
            move |s, _, cx| {
                s.execute(Command::RemovePointers { ids: vec![id] }, cx);
                s.pointer = None;
            },
            cx,
        ))
    }

    pub(super) fn boundary_properties(
        &mut self,
        mut body: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some((page_id, size_id)) = self.boundary else {
            return body;
        };
        let Ok(page) = self.session.project().page(page_id) else {
            return body;
        };
        let page = page.clone();
        let Some(size) = page.size(size_id).cloned() else {
            return body;
        };
        body = self.responsive_width(body, &page, &size, window, cx);
        for (key, label, value) in [
            ("boundary-name", "Name", page.name.clone()),
            ("boundary-path", "Path", page.path.clone()),
            ("boundary-background", "Background", page.background.clone()),
            ("boundary-width", "Width", size.width.to_string()),
            ("boundary-height", "Height", size.height.to_string()),
        ] {
            body = body.child(self.fields.input(
                &format!("{key}-{size_id}"),
                label,
                value,
                FieldMode::Single,
                window,
                cx,
            ));
        }
        let request_text = self
            .boundary_request(page_id)
            .map(|request| request.text)
            .unwrap_or_default();
        body = body.child(self.request_box(
            &format!("boundary-request-{size_id}"),
            &request_text,
            move |s, text, cx| s.set_boundary_request(page_id, size_id, text, cx),
            window,
            cx,
        ));
        let source = desegnos_core::PointerSource::Boundary {
            page_id,
            size_id: None,
        };
        if let Some(note) = self.behaviour_note(&source, cx)
            && self.property_section_open("props-behaviour")
        {
            body = body.child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(chrome_color(0xe6e6e6, cx))
                    .child(note),
            );
        }
        body = body.child(self.button(
            "save-boundary",
            "Apply",
            move |s, _, cx| {
                let name = s.fields.value(&format!("boundary-name-{size_id}"), cx);
                let path = s.fields.value(&format!("boundary-path-{size_id}"), cx);
                let background = s
                    .fields
                    .value(&format!("boundary-background-{size_id}"), cx);
                let dimensions = s
                    .fields
                    .value(&format!("boundary-width-{size_id}"), cx)
                    .parse::<u32>()
                    .ok()
                    .zip(
                        s.fields
                            .value(&format!("boundary-height-{size_id}"), cx)
                            .parse::<u32>()
                            .ok(),
                    );
                let Some((width, height)) = dimensions else {
                    s.error = Some("Enter whole pixel dimensions.".into());
                    cx.notify();
                    return;
                };
                s.invoke("__page", json!({"pageId":page_id,"values":{"name":name,"path":path,"background":background}}), cx);
                let Some(mut resized) = s
                    .session
                    .project()
                    .page(page_id)
                    .ok()
                    .and_then(|p| p.size(size_id))
                    .cloned()
                else {
                    return;
                };
                resized.width = width;
                resized.height = height;
                let (moves, reference) =
                    super::boundary_layout::place(s.session.project(), page_id, &resized);
                s.execute(
                    Command::UpdatePageSize {
                        page_id,
                        size_id,
                        label: None,
                        width: Some(width),
                        height: Some(height),
                        kind: None,
                        moves,
                        reference,
                    },
                    cx,
                );
            },
            cx,
        ));
        let included = page.included;
        body = body.child(self.button(
            "boundary-included",
            if included {
                "✓ Include in export"
            } else {
                "Include in export"
            },
            move |s, _, cx| {
                s.invoke(
                    "__page",
                    json!({"pageId":page_id,"values":{"included":!included}}),
                    cx,
                );
            },
            cx,
        ));
        for (key, label, value) in [
            ("custom-size-label", "Linked size name", "Custom".to_owned()),
            ("custom-size-width", "Width", size.width.to_string()),
            ("custom-size-height", "Height", size.height.to_string()),
        ] {
            body = body.child(self.fields.input(
                &format!("{key}-{size_id}"),
                label,
                value,
                FieldMode::Single,
                window,
                cx,
            ));
        }
        body = body.child(self.button(
            "add-custom-size",
            "Add linked size",
            move |s, _, cx| {
                let width = s
                    .fields
                    .value(&format!("custom-size-width-{size_id}"), cx)
                    .parse::<u32>()
                    .ok();
                let height = s
                    .fields
                    .value(&format!("custom-size-height-{size_id}"), cx)
                    .parse::<u32>()
                    .ok();
                let (Some(width), Some(height)) = (width, height) else {
                    s.error = Some("Enter whole pixel dimensions.".into());
                    cx.notify();
                    return;
                };
                let Ok(page) = s.session.project().page(page_id) else {
                    return;
                };
                let size = PageSize {
                    id: Uuid::new_v4(),
                    label: s.fields.value(&format!("custom-size-label-{size_id}"), cx),
                    width,
                    height,
                    kind: BoundaryKind::Screen,
                    x: page
                        .sizes
                        .iter()
                        .map(|s| s.x + s.width as f64)
                        .fold(0., f64::max)
                        + desegnos_core::TEMPLATE_GAP as f64,
                    y: page.sizes.first().map_or(0., |s| s.y),
                };
                let (moves, reference) =
                    super::boundary_layout::place(s.session.project(), page_id, &size);
                s.execute(
                    Command::AddPageSize {
                        page_id,
                        size,
                        moves,
                        reference,
                    },
                    cx,
                );
            },
            cx,
        ));
        for linked in &self
            .session
            .project()
            .page(page_id)
            .map(|p| p.sizes.clone())
            .unwrap_or_default()
        {
            let id = linked.id;
            body = body.child(self.button(
                &format!("select-size-{id}"),
                &format!("{} · {} × {}", linked.label, linked.width, linked.height),
                move |s, _, cx| {
                    s.boundary = Some((page_id, id));
                    s.selected = None;
                    cx.notify();
                },
                cx,
            ));
        }
        for (width, height, label) in [
            (390, 844, "Add phone size"),
            (820, 1180, "Add tablet size"),
            (1440, 900, "Add desktop size"),
        ] {
            body = body.child(self.button(
                &format!("add-size-{width}"),
                label,
                move |s, _, cx| {
                    let Ok(page) = s.session.project().page(page_id) else {
                        return;
                    };
                    let x = page
                        .sizes
                        .iter()
                        .map(|v| v.x + v.width as f64)
                        .fold(f64::NEG_INFINITY, f64::max)
                        + desegnos_core::TEMPLATE_GAP as f64;
                    let y = page.sizes.first().map(|v| v.y).unwrap_or(0.);
                    let size = PageSize {
                        id: Uuid::new_v4(),
                        label: desegnos_core::size_label(width).into(),
                        width,
                        height,
                        kind: BoundaryKind::Screen,
                        x,
                        y,
                    };
                    let (moves, reference) =
                        super::boundary_layout::place(s.session.project(), page_id, &size);
                    s.execute(
                        Command::AddPageSize {
                            page_id,
                            size,
                            moves,
                            reference,
                        },
                        cx,
                    );
                },
                cx,
            ));
        }
        for (output, label) in [
            (desegnos_core::OutputType::Webpage, "Export as webpage"),
            (desegnos_core::OutputType::Slide, "Export as slide"),
            (desegnos_core::OutputType::Image, "Export as image"),
        ] {
            body = body.child(self.button(
                &format!("output-{label}"),
                label,
                move |s, _, cx| s.execute(Command::SetPageOutput { page_id, output }, cx),
                cx,
            ));
        }
        for (kind, label) in [
            (BoundaryKind::Page, "Growing page"),
            (BoundaryKind::Screen, "Fixed screen"),
        ] {
            body = body.child(self.button(
                &format!("boundary-kind-{label}"),
                label,
                move |s, _, cx| {
                    s.execute(
                        Command::UpdatePageSize {
                            page_id,
                            size_id,
                            label: None,
                            width: None,
                            height: None,
                            kind: Some(kind),
                            moves: vec![],
                            reference: vec![],
                        },
                        cx,
                    )
                },
                cx,
            ));
        }
        body = body.child(self.button(
            "adapt-size",
            "Adapt this size",
            move |s, _, cx| s.execute(Command::AdaptSize { page_id, size_id }, cx),
            cx,
        ));
        if self
            .session
            .project()
            .page(page_id)
            .is_ok_and(|p| p.base_size_id() != size_id)
        {
            body = body.child(self.button(
                "remove-size",
                "Remove linked size",
                move |s, _, cx| {
                    s.execute(Command::RemovePageSize { page_id, size_id }, cx);
                    s.boundary = None;
                },
                cx,
            ));
        }
        body.child(self.button(
            "delete-boundary",
            "Delete boundary",
            move |s, _, cx| {
                s.modal = Some(Modal::Confirm {
                    title: "Delete this boundary and its linked sizes?".into(),
                    command: "edit_project".into(),
                    args: json!({"command":Command::DeletePage{page_id}}),
                });
                cx.notify();
            },
            cx,
        ))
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
        let all_sizes = self.edit_all_sizes;
        let project = self.session.project().id;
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
            let result = cx
                .background_executor()
                .spawn(async move { super::files::read_picture(&path) })
                .await;
            let _ = app.update(cx, |s, cx| {
                if s.session.project().id != project {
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
                                        all_sizes,
                                        picture_data_uri: Some(uri),
                                        ..Default::default()
                                    }],
                                },
                                cx,
                            );
                        } else {
                            s.place_image(uri, width, height, cx);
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
        cx: &mut Context<Self>,
    ) {
        let target = self
            .boundary
            .or_else(|| self.selected.map(|(p, _, s)| (p, s)))
            .or_else(|| {
                self.session
                    .project()
                    .pages
                    .first()
                    .and_then(|p| p.sizes.first().map(|s| (p.id, s.id)))
            });
        let Some((page, size)) = target else {
            self.error = Some("Add a boundary before placing a picture.".into());
            cx.notify();
            return;
        };
        let scale = (480. / width.max(1) as f64).min(1.);
        let element = empty_element(
            ElementKind::Image,
            Rect {
                x: 40.,
                y: 40.,
                width: width.max(1) as f64 * scale,
                height: height.max(1) as f64 * scale,
            },
        );
        let id = element.id;
        let index = self
            .session
            .project()
            .page(page)
            .map(|p| p.elements.len())
            .unwrap_or(0);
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
