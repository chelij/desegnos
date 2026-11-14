use super::*;
use desegnos_core::{
    BoundaryKind, PageSize, Pointer, PointerKind, PointerSource, PointerTarget, ReferenceKind,
};
use gpui_component::input::Input;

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
        match &item.kind {
            ReferenceKind::Note { text } => {
                let state = self.property_state(
                    &format!("reference-{id}-note"),
                    text,
                    "Reference note",
                    FieldMode::Multiline,
                    false,
                    Rc::new(move |s, text, cx| {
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
                    }),
                    None,
                    window,
                    cx,
                );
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
                                .child("Note"),
                        )
                        .child(
                            Input::new(&state)
                                .small()
                                .h(px(84.))
                                .w_full()
                                .rounded(px(crate::theme::RADIUS_SM))
                                .border_color(t.border)
                                .bg(t.surface_raised)
                                .text_size(px(crate::theme::TEXT_SM)),
                        ),
                );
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
                body = body.child(self.colour_field(
                    &format!("reference-{id}-color"),
                    "Colour",
                    Some(color.as_str()),
                    false,
                    "#ffffff",
                    false,
                    "reference-colour",
                    move |s, value, cx| {
                        let Some(value) = value else {
                            return;
                        };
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
                    window,
                    cx,
                ));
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
        let state = self.property_state(
            &format!("pointer-comment-{id}"),
            &pointer.comment,
            "What should this pointer do?",
            FieldMode::Multiline,
            false,
            Rc::new(move |s, text, cx| {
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
            }),
            None,
            window,
            cx,
        );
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
                        .child("Comment"),
                )
                .child(
                    Input::new(&state)
                        .small()
                        .h(px(84.))
                        .w_full()
                        .rounded(px(crate::theme::RADIUS_SM))
                        .border_color(t.border)
                        .bg(t.surface_raised)
                        .text_size(px(crate::theme::TEXT_SM)),
                ),
        );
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
        body
    }

    /// React keeps the Sizes add row closed until its header '+' is pressed.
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
        let Some(last) = page.sizes.last().cloned() else {
            return;
        };
        // A linked size of the same width already covers this preset: focus it instead of adding
        // a duplicate, as React does. The base size is never a match.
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
        let size = PageSize {
            id: Uuid::new_v4(),
            label,
            width,
            height,
            kind: last.kind,
            x: last.x + last.width as f64 + desegnos_core::TEMPLATE_GAP as f64,
            y: last.y,
        };
        // React anchors the new size beside its page's last size and pushes only the neighbours
        // it overlaps, using the same rows and gaps the canvas view draws.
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

    /// Selecting the size an add produced, as React focuses the new boundary once it exists.
    pub(super) fn select_boundary_size(
        &mut self,
        page_id: Uuid,
        size_id: Uuid,
        cx: &mut Context<Self>,
    ) {
        self.boundary = Some((page_id, size_id));
        self.selected = None;
        self.additional.clear();
        self.selected_items.clear();
        self.reference = None;
        self.pointer = None;
        cx.notify();
    }

    /// A linked size's height behaviour, keeping "Grow" or "Fixed" legible in the field.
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
        let t = crate::theme::tokens(cx);
        // People make pages, slides and images; "boundary" is the app's word, not theirs.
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
        // Slugs belong to web pages; slides and images ship with their own names.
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
                    .relative()
                    .w_full()
                    .child(crate::ui::prefixed_field(
                        SharedString::from(format!("field-boundary-path-{page_id}")),
                        "URL",
                        None,
                        &state,
                        false,
                        None,
                        cx,
                    ))
                    .children(hint),
            );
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
        if let Some(note) = self.behaviour_note(&source, cx) {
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

        let colour = self.colour_field(
            &format!("boundary-background-{page_id}"),
            "Background",
            Some(page.background.as_str()),
            false,
            "#ffffff",
            false,
            "boundary-background",
            move |s, value, cx| {
                let Some(value) = value else {
                    return;
                };
                s.invoke(
                    "__page",
                    json!({"pageId": page_id, "values": {"background": value}}),
                    cx,
                );
            },
            window,
            cx,
        );
        let current = super::property_colour::colour_hex(&page.background);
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
                        s.invoke(
                            "__page",
                            json!({"pageId": page_id, "values": {"background": hex.clone()}}),
                            cx,
                        );
                    })),
            );
        }
        body = body.child(self.property_section(
            "boundary-background",
            "Background",
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::PROPS_ROW))
                .child(colour)
                .child(swatches),
            cx,
        ));

        let base_id = page.base_size_id();
        let base_width = page.sizes.first().map_or(size.width, |first| first.width);
        // React offers a different preset list per output kind: web pages tune linked breakpoints,
        // while a slide or an image has one canvas size, so its presets retune that base size.
        let web_presets = [
            desegnos_core::SizePreset::Phone,
            desegnos_core::SizePreset::Tablet,
            desegnos_core::SizePreset::Desktop,
        ]
        .map(|preset| preset.dimensions(0, 0));
        let output_presets: Vec<(String, u32, u32)> = match page.output {
            // 16:9 is the slide deck template's size; 4:3 is React's second slide preset.
            desegnos_core::OutputType::Slide => vec![
                ("16:9".to_owned(), 1920, 1080),
                ("4:3".to_owned(), 1024, 768),
            ],
            // Square is the social image template's size; the rest are React's image presets.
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
            let is_base = linked_id == base_id;
            // Slides and images name a size by the preset it matches, else by its pixels.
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
            let label = if is_base {
                (page.sizes.len() > 1).then(|| "Base".to_owned())
            } else {
                Some(size_name)
            };
            let mut label_row = div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(if is_base { t.muted } else { t.text });
            if let Some(label) = &label {
                label_row = label_row.child(label.clone());
            }
            let mut head = div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .child(label_row);
            // React shows the height-behaviour select only for web pages; a slide or an image has
            // one fixed canvas size, so its sizes have no linked height behaviour to choose.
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
                        let Ok(page) = s.session.project().page(page_id) else {
                            return;
                        };
                        let Some(mut resized) = page.size(linked_id).cloned() else {
                            return;
                        };
                        if resized.kind == kind {
                            return;
                        }
                        resized.kind = kind;
                        let (moves, reference) =
                            super::boundary_layout::place(s.session.project(), page_id, &resized);
                        s.execute(
                            Command::UpdatePageSize {
                                page_id,
                                size_id: linked_id,
                                label: None,
                                width: None,
                                height: None,
                                kind: Some(kind),
                                moves,
                                reference,
                            },
                            cx,
                        );
                    },
                    window,
                    cx,
                ));
            }
            if !is_base {
                let name = label.clone().unwrap_or_else(|| linked.label.clone());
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
                .grid()
                .grid_cols(2)
                .gap(px(crate::theme::SPACE_2));
            pair = pair.child(self.field_number(
                &format!("boundary-width-{linked_id}"),
                "W",
                Some("px"),
                Some(f64::from(linked.width)),
                "W",
                move |s, text, cx| {
                    let Ok(value) = text.trim().parse::<f64>() else {
                        return;
                    };
                    let width = value.round();
                    let (low, high) = (1., f64::from(desegnos_core::limits::MAX_VIEWPORT_SIDE));
                    if !(low..=high).contains(&width) {
                        return;
                    }
                    let Ok(page) = s.session.project().page(page_id) else {
                        return;
                    };
                    let Some(mut resized) = page.size(linked_id).cloned() else {
                        return;
                    };
                    let width = width as u32;
                    if resized.width == width {
                        return;
                    }
                    resized.width = width;
                    let (moves, reference) =
                        super::boundary_layout::place(s.session.project(), page_id, &resized);
                    s.execute(
                        Command::UpdatePageSize {
                            page_id,
                            size_id: linked_id,
                            label: None,
                            width: Some(width),
                            height: None,
                            kind: None,
                            moves,
                            reference,
                        },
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
                "H",
                Some("px"),
                Some(f64::from(linked.height)),
                "H",
                move |s, text, cx| {
                    let Ok(value) = text.trim().parse::<f64>() else {
                        return;
                    };
                    let height = value.round();
                    let (low, high) = (1., f64::from(desegnos_core::limits::MAX_VIEWPORT_SIDE));
                    if !(low..=high).contains(&height) {
                        return;
                    }
                    let Ok(page) = s.session.project().page(page_id) else {
                        return;
                    };
                    let Some(mut resized) = page.size(linked_id).cloned() else {
                        return;
                    };
                    let height = height as u32;
                    if resized.height == height {
                        return;
                    }
                    resized.height = height;
                    let (moves, reference) =
                        super::boundary_layout::place(s.session.project(), page_id, &resized);
                    s.execute(
                        Command::UpdatePageSize {
                            page_id,
                            size_id: linked_id,
                            label: None,
                            width: None,
                            height: Some(height),
                            kind: None,
                            moves,
                            reference,
                        },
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
        if size.width < base_width {
            sizes = sizes.child(div().w_full().flex().child(
                crate::ui::dock_action("boundary-adapt-size", "Adapt layout", cx).on_click(
                    cx.listener(move |s, _, _, cx| {
                        s.execute(Command::AdaptSize { page_id, size_id }, cx);
                    }),
                ),
            ));
        }
        let selected_label = size.label.to_ascii_lowercase();
        let selected_width = size.width;
        let selected_height = size.height;
        let base = page.sizes.first().map(|size| size.id);
        let mut presets = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_2));
        for (label, width, height) in output_presets {
            let mut button = crate::ui::dock_action(
                SharedString::from(format!("boundary-preset-{label}")),
                label.clone(),
                cx,
            )
            .tooltip(crate::ui::tip(format!("{width} × {height}")));
            if fixed_presets {
                if selected_width == width && selected_height == height {
                    button = crate::ui::active(button, cx);
                }
                presets = presets.child(button.on_click(cx.listener(move |s, _, _, cx| {
                    let Some(base) = base else {
                        return;
                    };
                    let Ok(page) = s.session.project().page(page_id) else {
                        return;
                    };
                    let Some(mut resized) = page.size(base).cloned() else {
                        return;
                    };
                    if resized.width == width && resized.height == height && resized.label == label
                    {
                        return;
                    }
                    resized.label = label.clone();
                    resized.width = width;
                    resized.height = height;
                    let (moves, reference) =
                        super::boundary_layout::place(s.session.project(), page_id, &resized);
                    s.execute(
                        Command::UpdatePageSize {
                            page_id,
                            size_id: base,
                            label: Some(label.clone()),
                            width: Some(width),
                            height: Some(height),
                            kind: None,
                            moves,
                            reference,
                        },
                        cx,
                    );
                })));
                continue;
            }
            if selected_label == label.to_ascii_lowercase() || selected_width == width {
                button = crate::ui::active(button, cx);
            }
            // A linked size of the same width already covers this preset: focus it instead.
            let existing = page
                .sizes
                .iter()
                .find(|candidate| {
                    candidate.label.eq_ignore_ascii_case(&label) || candidate.width == width
                })
                .map(|candidate| candidate.id);
            presets = presets.child(button.on_click(cx.listener(move |s, _, _, cx| {
                match existing {
                    Some(existing) => s.select_boundary_size(page_id, existing, cx),
                    None => s.add_page_size(page_id, label.clone(), width, height, true, cx),
                }
            })));
        }
        sizes = sizes.child(presets);
        // React keeps the add row behind the header '+': pressing it reveals the preset buttons
        // and the custom size fields together.
        let adding = self.size_add_open();
        if adding {
            // Only web pages add linked breakpoints; slides and images already show their own
            // presets above, and React leaves this add row off their dock.
            if !fixed_presets {
                // The dock is narrower than three labels: grow the buttons to share their line and
                // let the row wrap instead of pushing the last one past the panel's edge.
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
            // Four digits and the 'px' unit need real width: thirds of the row truncated them.
            let mut custom = div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(crate::theme::SPACE_2))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(82.))
                        .child(crate::ui::prefixed_field(
                            SharedString::from(format!("field-{width_key}")),
                            "W",
                            Some("px"),
                            &width_state,
                            false,
                            None,
                            cx,
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(82.))
                        .child(crate::ui::prefixed_field(
                            SharedString::from(format!("field-{height_key}")),
                            "H",
                            Some("px"),
                            &height_state,
                            false,
                            None,
                            cx,
                        )),
                );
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
                    "Add a linked size"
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
                format!("Delete {}", kind_word.to_lowercase()),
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
        // A pasted picture follows the page it lands on and the colours picked in
        // Properties, as React's `placeElement` applies them.
        let page_ref = self.session.project().page(page).ok();
        let element = Self::for_background(element, page_ref);
        let element = self.with_picked_colours(
            element,
            page_ref.map(|page| page.background.as_str()),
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
