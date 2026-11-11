use super::*;

#[derive(Clone)]
enum Row {
    Page(Uuid, Uuid, String),
    Element(Box<Hit>),
    Reference(Uuid, String),
    Pointer(Uuid, String),
    Request(Uuid, String),
    Linked(Uuid, String),
}
#[derive(Clone)]
struct LayerDrag {
    project: Uuid,
    targets: Vec<(Uuid, Uuid, Uuid)>,
    label: String,
    position: Point<Pixels>,
}
impl Render for LayerDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pl(self.position.x).pt(self.position.y).child(
            div()
                .px_3()
                .py_2()
                .rounded_sm()
                .bg(rgb(0x0d99ff))
                .text_color(rgb(0xffffff))
                .child(self.label.clone()),
        )
    }
}

impl AppView {
    pub(super) fn linked_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let Some(id) = self
            .cache
            .get("linked-selection")
            .cloned()
            .and_then(|v| serde_json::from_value::<Uuid>(v).ok())
        else {
            return content;
        };
        let Some(definition) = self.session.project().linked.get(&id).cloned() else {
            return content;
        };
        let instances = self
            .hits
            .iter()
            .filter(|h| {
                self.session
                    .project()
                    .element(h.element.id)
                    .is_some_and(|(_, e)| e.link == Some(id))
            })
            .map(|h| h.element.id)
            .collect::<BTreeSet<_>>();
        content = content.child(self.fields.input(
            &format!("linked-name-{id}"),
            "Name",
            definition.name.clone(),
            FieldMode::Single,
            window,
            cx,
        ));
        if let Some(instance) = instances.first().copied() {
            content = content.child(self.button(
                "rename-linked",
                "Rename linked element",
                move |s, _, cx| {
                    let name = s.fields.value(&format!("linked-name-{id}"), cx);
                    let Some((page, _)) = s.session.project().element(instance) else {
                        return;
                    };
                    s.execute(
                        Command::UpdateElements {
                            page_id: page.id,
                            patches: vec![ElementPatch {
                                id: instance,
                                linked_name: Some(Some(name)),
                                ..Default::default()
                            }],
                        },
                        cx,
                    );
                },
                cx,
            ));
        }
        content = content
            .child(format!("{} copies", instances.len()))
            .child(self.button(
                "place-linked",
                "Place a copy",
                move |s, _, cx| {
                    let target = s
                        .boundary
                        .or_else(|| s.selected.map(|(p, _, z)| (p, z)))
                        .or_else(|| {
                            s.session
                                .project()
                                .pages
                                .first()
                                .and_then(|p| p.sizes.first().map(|z| (p.id, z.id)))
                        });
                    let Some((page, size)) = target else { return };
                    let mut element = empty_element(
                        ElementKind::Box,
                        Rect {
                            x: 40.,
                            y: 40.,
                            ..definition.master.rect
                        },
                    );
                    element.link = Some(id);
                    element.name = Some(definition.name.clone());
                    let index = s
                        .session
                        .project()
                        .page(page)
                        .map(|p| p.elements.len())
                        .unwrap_or(0);
                    s.execute(
                        Command::InsertElements {
                            page_id: page,
                            parent_id: None,
                            index,
                            elements: vec![element],
                            picture_data_uri: None,
                            size_id: Some(size),
                        },
                        cx,
                    );
                },
                cx,
            ));
        if instances.is_empty() {
            content = content.child(self.button(
                "remove-unused-linked",
                "Remove unused linked element",
                move |s, _, cx| {
                    s.execute(Command::RemoveLinkedDefinition { id }, cx);
                    s.panel = None;
                },
                cx,
            ));
        }
        content
    }
    pub(super) fn render_layers(&self, cx: &Context<Self>) -> Div {
        let mut rows = vec![];
        for page in &self.session.project().pages {
            let Some(size) = page.sizes.first() else {
                continue;
            };
            rows.push(Row::Page(page.id, size.id, page.name.clone()));
            for hit in self
                .hits
                .iter()
                .filter(|h| h.page == page.id && h.size == size.id)
            {
                let mut parent = hit.parent;
                let mut hidden = false;
                while let Some(id) = parent {
                    if self.collapsed_layers.contains(&id) {
                        hidden = true;
                        break;
                    }
                    parent = self
                        .hits
                        .iter()
                        .find(|h| h.page == hit.page && h.size == hit.size && h.element.id == id)
                        .and_then(|h| h.parent);
                }
                if !hidden {
                    rows.push(Row::Element(Box::new(hit.clone())));
                }
            }
        }
        for reference in &self.session.project().reference {
            let label = match &reference.kind {
                desegnos_core::ReferenceKind::Note { text } => text
                    .lines()
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Note")
                    .to_owned(),
                desegnos_core::ReferenceKind::Link { title, .. } => title.clone(),
                desegnos_core::ReferenceKind::Image { name, .. } => name.clone(),
                desegnos_core::ReferenceKind::Swatch { color } => color.clone(),
                desegnos_core::ReferenceKind::Element { element, .. } => element
                    .name
                    .clone()
                    .unwrap_or_else(|| element.kind.label().into()),
            };
            rows.push(Row::Reference(reference.id, label));
        }
        for pointer in &self.session.project().pointers {
            rows.push(Row::Pointer(
                pointer.id,
                if pointer.comment.is_empty() {
                    "Pointer".into()
                } else {
                    pointer.comment.lines().next().unwrap_or_default().into()
                },
            ));
        }
        for request in &self.session.project().requests {
            rows.push(Row::Request(
                request.id,
                request.text.lines().next().unwrap_or("Request").into(),
            ));
        }
        for (id, definition) in &self.session.project().linked {
            rows.push(Row::Linked(*id, definition.name.clone()));
        }
        let count = rows.len();
        let rows = Arc::new(rows);
        div()
            .flex_1()
            .min_h(px(80.))
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(chrome_color(0xd4d4d4, cx))
            .child(
                uniform_list(
                    "layers-virtual",
                    count,
                    cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| s.layer_row(rows[index].clone(), cx).into_any_element())
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1(),
            )
    }
    fn layer_row(&self, row: Row, cx: &Context<Self>) -> Stateful<Div> {
        let mut node = div()
            .id(SharedString::from(match &row {
                Row::Page(id, ..) => format!("page-{id}"),
                Row::Element(h) => format!("layer-{}", h.element.id),
                Row::Reference(id, ..) => format!("reference-{id}"),
                Row::Pointer(id, ..) => format!("pointer-{id}"),
                Row::Request(id, ..) => format!("request-{id}"),
                Row::Linked(id, ..) => format!("linked-{id}"),
            }))
            .h(px(32.))
            .w_full()
            .flex()
            .items_center()
            .px_2()
            .gap_1()
            .overflow_hidden()
            .cursor_pointer()
            .hover(|d| d.bg(chrome_color(0xe6e6e6, cx)));
        match row {
            Row::Page(page, size, name) => node
                .font_weight(FontWeight::BOLD)
                .child(name)
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.flush_properties(cx);
                    s.selected = None;
                    s.additional.clear();
                    s.selected_items.clear();
                    s.reference = None;
                    s.pointer = None;
                    s.boundary = Some((page, size));
                    w.focus(&s.focus);
                    cx.notify();
                }))
                .on_drop(cx.listener(move |s, drag: &LayerDrag, _, cx| {
                    s.drop_layer(drag, None, page, size, cx)
                })),
            Row::Element(hit) => {
                let target = (hit.page, hit.element.id, hit.size);
                let picked = self.selected == Some(target) || self.additional.contains(&target);
                let label = hit
                    .element
                    .name
                    .clone()
                    .unwrap_or_else(|| hit.element.kind.label().into());
                let id = hit.element.id;
                node = node
                    .pl(px((8 + hit.depth * 12) as f32))
                    .bg(chrome_color(if picked { 0xdbeefe } else { 0xf0f0f0 }, cx));
                if !hit.element.children.is_empty() {
                    node = node.child(self.button(
                        &format!("collapse-{id}"),
                        if self.collapsed_layers.contains(&id) {
                            "▸"
                        } else {
                            "▾"
                        },
                        move |s, _, cx| {
                            if !s.collapsed_layers.remove(&id) {
                                s.collapsed_layers.insert(id);
                            }
                            cx.notify();
                        },
                        cx,
                    ));
                }
                let payload = LayerDrag {
                    project: self.session.project().id,
                    targets: if picked {
                        self.selection()
                            .iter()
                            .map(|h| (h.page, h.element.id, h.size))
                            .collect()
                    } else {
                        vec![target]
                    },
                    label: label.clone(),
                    position: Point::default(),
                };
                let drop_target = hit.clone();
                node.child(
                    div()
                        .flex_1()
                        .truncate()
                        .text_color(chrome_color(
                            if hit.element.visible {
                                0x1e1e1e
                            } else {
                                0x999999
                            },
                            cx,
                        ))
                        .child(label),
                )
                .child(if hit.element.locked { "⌑" } else { "" })
                .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                    s.flush_properties(cx);
                    if e.modifiers().shift {
                        if s.selected == Some(target) {
                            s.selected = s.additional.pop_first();
                        } else if !s.additional.remove(&target) {
                            s.additional.insert(target);
                        }
                    } else {
                        s.selected = Some(target);
                        s.additional.clear();
                        s.selected_items.clear();
                    }
                    s.boundary = None;
                    s.reference = None;
                    s.pointer = None;
                    w.focus(&s.focus);
                    cx.notify();
                }))
                .on_drag(payload, |payload: &LayerDrag, position, _, cx| {
                    let mut payload = payload.clone();
                    payload.position = position;
                    cx.new(|_| payload)
                })
                .on_drop(cx.listener(move |s, drag: &LayerDrag, _, cx| {
                    s.drop_layer(
                        drag,
                        Some(&drop_target),
                        drop_target.page,
                        drop_target.size,
                        cx,
                    )
                }))
            }
            Row::Reference(id, label) => node
                .child("◇")
                .child(div().truncate().child(label))
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.flush_properties(cx);
                    s.selected = None;
                    s.additional.clear();
                    s.selected_items.clear();
                    s.boundary = None;
                    s.pointer = None;
                    s.reference = Some(id);
                    w.focus(&s.focus);
                    cx.notify();
                })),
            Row::Pointer(id, label) => node
                .child("↗")
                .child(div().truncate().child(label))
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.flush_properties(cx);
                    s.selected = None;
                    s.additional.clear();
                    s.selected_items.clear();
                    s.boundary = None;
                    s.reference = None;
                    s.pointer = Some(id);
                    w.focus(&s.focus);
                    cx.notify();
                })),
            Row::Request(id, label) => node
                .child("ƒ")
                .child(div().truncate().child(label))
                .on_click(cx.listener(move |s, _, _, cx| s.edit_request(id, cx))),
            Row::Linked(id, name) => {
                node.child("↔")
                    .child(name)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.cache.insert("linked-selection".into(), json!(id));
                        s.show_panel("linked", cx);
                    }))
            }
        }
    }
    fn drop_layer(
        &mut self,
        drag: &LayerDrag,
        target: Option<&Hit>,
        page: Uuid,
        size: Uuid,
        cx: &mut Context<Self>,
    ) {
        if drag.project != self.session.project().id {
            return;
        }
        let parent = target.and_then(|h| {
            if h.element.kind.holds_children() {
                Some(h.element.id)
            } else {
                h.parent
            }
        });
        let index = target
            .map(|h| {
                if h.element.kind.holds_children() {
                    h.element.children.len()
                } else {
                    h.index + 1
                }
            })
            .unwrap_or_else(|| {
                self.session
                    .project()
                    .page(page)
                    .map(|p| p.elements.len())
                    .unwrap_or_default()
            });
        let origin = parent
            .and_then(|id| {
                self.hits
                    .iter()
                    .find(|h| h.page == page && h.size == size && h.element.id == id)
                    .map(|h| (h.rect.x, h.rect.y))
            })
            .or_else(|| {
                self.session
                    .project()
                    .page(page)
                    .ok()
                    .and_then(|p| p.size(size))
                    .map(|s| (s.x, s.y))
            });
        let Some((x, y)) = origin else { return };
        let mut moves = vec![];
        for target in &drag.targets {
            let Some(hit) = self
                .hits
                .iter()
                .find(|h| (h.page, h.element.id, h.size) == *target)
            else {
                continue;
            };
            if parent == Some(hit.element.id) {
                continue;
            }
            let rect = if page == hit.page {
                Rect {
                    x: hit.rect.x - x,
                    y: hit.rect.y - y,
                    ..hit.element.rect
                }
            } else {
                hit.element.rect
            };
            moves.push(desegnos_core::ElementMove {
                id: hit.element.id,
                to_page_id: page,
                to_parent_id: parent,
                index: index + moves.len(),
                rect,
                size_id: Some(size),
                all_sizes: self.edit_all_sizes,
            });
        }
        if !moves.is_empty() {
            self.execute(Command::MoveElements { moves }, cx);
        }
    }
    pub(super) fn link_panel(
        &self,
        mut content: Stateful<Div>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let selection = self.selection();
        let ids = selection.iter().map(|h| h.element.id).collect::<Vec<_>>();
        content = content.child("Choose the content every linked copy will share.");
        for hit in selection {
            let source_id = hit.element.id;
            let ids = ids.clone();
            content = content.child(self.button(
                &format!("link-source-{source_id}"),
                &format!(
                        "Use {}",
                        hit.element
                            .name
                            .clone()
                            .unwrap_or_else(|| hit.element.kind.label().into())
                    ),
                move |s, _, cx| {
                    s.execute(
                        Command::LinkElements {
                            ids: ids.clone(),
                            source_id: Some(source_id),
                        },
                        cx,
                    );
                    s.panel = None;
                },
                cx,
            ));
        }
        content
    }
}
