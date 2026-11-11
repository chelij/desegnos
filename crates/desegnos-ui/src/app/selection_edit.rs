use super::*;
use desegnos_core::ElementMove;

impl AppView {
    pub(super) fn reorder_selection(&mut self, operation: &str, cx: &mut Context<Self>) {
        let selection = self.selection();
        let mut groups: BTreeMap<(Uuid, Option<Uuid>, Uuid), Vec<Hit>> = BTreeMap::new();
        for hit in selection {
            groups
                .entry((hit.page, hit.parent, hit.size))
                .or_default()
                .push(hit);
        }
        let mut moves = vec![];
        for ((page, parent, size), selected) in groups {
            let Ok(page_view) = self.session.project().page(page) else {
                continue;
            };
            let resolved = desegnos_core::resolve_for_size(self.session.project(), page_view, size);
            fn children(elements: &[Element], id: Uuid) -> Option<&[Element]> {
                for e in elements {
                    if e.id == id {
                        return Some(&e.children);
                    }
                    if let Some(found) = children(&e.children, id) {
                        return Some(found);
                    }
                }
                None
            }
            let siblings = if let Some(id) = parent {
                let Some(children) = children(&resolved, id) else {
                    continue;
                };
                children
            } else {
                &resolved
            };
            let picked = selected
                .iter()
                .map(|h| h.element.id)
                .collect::<BTreeSet<_>>();
            let mut order = siblings.iter().map(|e| e.id).collect::<Vec<_>>();
            match operation {
                "front" => order.sort_by_key(|id| picked.contains(id)),
                "back" => order.sort_by_key(|id| !picked.contains(id)),
                "forward" => {
                    for i in (0..order.len().saturating_sub(1)).rev() {
                        if picked.contains(&order[i]) && !picked.contains(&order[i + 1]) {
                            order.swap(i, i + 1);
                        }
                    }
                }
                _ => {
                    for i in 1..order.len() {
                        if picked.contains(&order[i]) && !picked.contains(&order[i - 1]) {
                            order.swap(i - 1, i);
                        }
                    }
                }
            }
            for (index, id) in order.into_iter().enumerate() {
                if let Some(hit) = selected.iter().find(|h| h.element.id == id) {
                    moves.push(ElementMove {
                        id,
                        to_page_id: page,
                        to_parent_id: parent,
                        index,
                        rect: hit.element.rect,
                        size_id: Some(size),
                        all_sizes: self.edit_all_sizes,
                    });
                }
            }
        }
        if !moves.is_empty() {
            self.execute(Command::MoveElements { moves }, cx);
        }
    }
    pub(super) fn location(&self, hit: &Hit) -> Option<(Option<Uuid>, usize)> {
        Some((hit.parent, hit.index))
    }
    fn element_move(&self, hit: &Hit, rect: Rect) -> Option<ElementMove> {
        let (parent, index) = self.location(hit)?;
        Some(ElementMove {
            id: hit.element.id,
            to_page_id: hit.page,
            to_parent_id: parent,
            index,
            rect,
            size_id: Some(hit.size),
            all_sizes: false,
        })
    }
    pub(super) fn nudge(&mut self, dx: f64, dy: f64, cx: &mut Context<Self>) {
        let moves = self
            .selection()
            .iter()
            .filter(|h| h.editable)
            .filter_map(|h| self.element_move(h, h.element.rect))
            .collect::<Vec<_>>();
        if !moves.is_empty() {
            self.execute(Command::NudgeElements { moves, dx, dy }, cx);
        }
    }
    /// Delete removes the focused boundary when no layer, reference, pointer or request is selected.
    pub(super) fn delete_focused_boundary(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((page_id, size_id)) = self.boundary else {
            return false;
        };
        let Ok(page) = self.session.project().page(page_id) else {
            return false;
        };
        let remove_size = page.sizes.first().map(|size| size.id) != Some(size_id);
        self.execute(
            Command::DeleteItems {
                elements: vec![],
                reference_ids: vec![],
                pointer_ids: vec![],
                request_ids: vec![],
                page_ids: if remove_size { vec![] } else { vec![page_id] },
                size_ids: if remove_size {
                    vec![(page_id, size_id)]
                } else {
                    vec![]
                },
                linked_ids: vec![],
            },
            cx,
        );
        self.boundary = None;
        true
    }
    pub(super) fn delete_selection(&mut self, cx: &mut Context<Self>) {
        let mut items = self.selected_items.clone();
        if let Some(id) = self.reference {
            items.insert(CanvasItem::Reference(id));
        }
        if let Some(id) = self.pointer {
            items.insert(CanvasItem::Pointer(id));
        }
        let reference_ids = self
            .session
            .project()
            .reference
            .iter()
            .filter(|r| items.contains(&CanvasItem::Reference(r.id)))
            .map(|r| r.id)
            .collect::<Vec<_>>();
        let pointer_ids = self
            .session
            .project()
            .pointers
            .iter()
            .filter(|p| items.contains(&CanvasItem::Pointer(p.id)))
            .map(|p| p.id)
            .collect::<Vec<_>>();
        let request_ids = self
            .session
            .project()
            .requests
            .iter()
            .filter(|r| items.contains(&CanvasItem::Request(r.id)))
            .map(|r| r.id)
            .collect::<Vec<_>>();
        let ids = self
            .selection()
            .iter()
            .map(|h| (h.page, h.element.id))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        if ids.is_empty()
            && reference_ids.is_empty()
            && pointer_ids.is_empty()
            && request_ids.is_empty()
        {
            self.delete_focused_boundary(cx);
            return;
        }
        if !ids.is_empty()
            || !reference_ids.is_empty()
            || !pointer_ids.is_empty()
            || !request_ids.is_empty()
        {
            self.execute(
                Command::DeleteItems {
                    elements: ids,
                    reference_ids,
                    pointer_ids,
                    request_ids,
                    page_ids: vec![],
                    size_ids: vec![],
                    linked_ids: vec![],
                },
                cx,
            );
            self.selected = None;
            self.reference = None;
            self.pointer = None;
            self.additional.clear();
            self.selected_items.clear();
        }
    }
    pub(super) fn edit_selection(&mut self, operation: &str, cx: &mut Context<Self>) {
        let selection = self.selection();
        let ids = selection.iter().map(|h| h.element.id).collect::<Vec<_>>();
        let Some(first) = selection.first() else {
            return;
        };
        match operation {
            "group" | "stack" if selection.iter().all(|h| h.page == first.page) => {
                self.execute(
                    if operation == "group" {
                        Command::GroupElements {
                            page_id: first.page,
                            ids,
                        }
                    } else {
                        Command::StackElements {
                            page_id: first.page,
                            ids,
                        }
                    },
                    cx,
                );
            }
            "ungroup" => {
                for h in selection {
                    if h.element.kind == ElementKind::Group {
                        self.execute(
                            Command::UngroupElements {
                                page_id: h.page,
                                id: h.element.id,
                            },
                            cx,
                        );
                    }
                }
            }
            "link" => self.show_panel("link", cx),
            "unlink" => self.execute(Command::UnlinkElements { ids }, cx),
            "alignLeft"
            | "alignCentre"
            | "alignRight"
            | "alignTop"
            | "alignMiddle"
            | "alignBottom"
            | "distributeHorizontal"
            | "distributeVertical" => self.arrange_selection(operation, cx),
            _ => {
                let mut pages: BTreeMap<Uuid, Vec<ElementPatch>> = BTreeMap::new();
                for hit in selection {
                    let mut patch = ElementPatch {
                        id: hit.element.id,
                        size_id: Some(hit.size),
                        ..Default::default()
                    };
                    let mut style = hit.element.style.clone();
                    match operation {
                        "toggleHidden" => patch.visible = Some(!hit.element.visible),
                        "toggleLocked" => patch.locked = Some(!hit.element.locked),
                        "flipHorizontal" => {
                            style.flip_x = !style.flip_x;
                            patch.style = Some(style);
                        }
                        "flipVertical" => {
                            style.flip_y = !style.flip_y;
                            patch.style = Some(style);
                        }
                        "bold" => {
                            style.text_style.weight = if style.text_style.weight >= 600 {
                                400
                            } else {
                                700
                            };
                            patch.style = Some(style);
                        }
                        "italic" => {
                            style.text_style.italic = !style.text_style.italic;
                            patch.style = Some(style);
                        }
                        "fontSizeUp" | "fontSizeDown" => {
                            style.text_style.size = (style.text_style.size
                                + if operation == "fontSizeUp" { 1. } else { -1. })
                            .clamp(1., 512.);
                            patch.style = Some(style);
                        }
                        op if op.starts_with("opacity") => {
                            let Ok(opacity) = op[7..].parse::<f64>() else {
                                continue;
                            };
                            style.opacity = opacity / 100.;
                            patch.style = Some(style);
                        }
                        _ => continue,
                    }
                    pages.entry(hit.page).or_default().push(patch);
                }
                for (page_id, patches) in pages {
                    self.execute(Command::UpdateElements { page_id, patches }, cx);
                }
            }
        }
    }
    fn arrange_selection(&mut self, operation: &str, cx: &mut Context<Self>) {
        let mut groups: BTreeMap<(Uuid, Uuid), Vec<Hit>> = BTreeMap::new();
        for h in self.selection() {
            groups.entry((h.page, h.size)).or_default().push(h);
        }
        let mut moves = vec![];
        for ((page, size), mut hits) in groups {
            let horizontal = operation == "distributeHorizontal";
            if operation.starts_with("distribute") {
                if hits.len() < 3 {
                    continue;
                }
                hits.sort_by(|a, b| {
                    if horizontal {
                        a.rect.x.total_cmp(&b.rect.x)
                    } else {
                        a.rect.y.total_cmp(&b.rect.y)
                    }
                });
                let last = hits.last().unwrap();
                let start = if horizontal {
                    hits[0].rect.x
                } else {
                    hits[0].rect.y
                };
                let end = if horizontal {
                    last.rect.x + last.rect.width
                } else {
                    last.rect.y + last.rect.height
                };
                let length = hits
                    .iter()
                    .map(|h| {
                        if horizontal {
                            h.rect.width
                        } else {
                            h.rect.height
                        }
                    })
                    .sum::<f64>();
                let gap = (end - start - length) / (hits.len() - 1) as f64;
                let mut cursor = start;
                for h in hits {
                    let mut rect = h.element.rect;
                    if horizontal {
                        rect.x += cursor - h.rect.x;
                        cursor += h.rect.width + gap;
                    } else {
                        rect.y += cursor - h.rect.y;
                        cursor += h.rect.height + gap;
                    }
                    if let Some(m) = self.element_move(&h, rect) {
                        moves.push(m);
                    }
                }
                continue;
            }
            let bounds = if hits.len() == 1 {
                let Some(size) = self
                    .session
                    .project()
                    .page(page)
                    .ok()
                    .and_then(|p| p.sizes.iter().find(|s| s.id == size))
                else {
                    continue;
                };
                Rect {
                    x: size.x,
                    y: size.y,
                    width: size.width as f64,
                    height: size.height as f64,
                }
            } else {
                let x = hits.iter().map(|h| h.rect.x).fold(f64::INFINITY, f64::min);
                let y = hits.iter().map(|h| h.rect.y).fold(f64::INFINITY, f64::min);
                Rect {
                    x,
                    y,
                    width: hits
                        .iter()
                        .map(|h| h.rect.x + h.rect.width)
                        .fold(f64::NEG_INFINITY, f64::max)
                        - x,
                    height: hits
                        .iter()
                        .map(|h| h.rect.y + h.rect.height)
                        .fold(f64::NEG_INFINITY, f64::max)
                        - y,
                }
            };
            for h in hits {
                let mut rect = h.element.rect;
                match operation {
                    "alignLeft" => rect.x += bounds.x - h.rect.x,
                    "alignCentre" => {
                        rect.x += bounds.x + (bounds.width - h.rect.width) / 2. - h.rect.x
                    }
                    "alignRight" => rect.x += bounds.x + bounds.width - h.rect.width - h.rect.x,
                    "alignTop" => rect.y += bounds.y - h.rect.y,
                    "alignMiddle" => {
                        rect.y += bounds.y + (bounds.height - h.rect.height) / 2. - h.rect.y
                    }
                    "alignBottom" => rect.y += bounds.y + bounds.height - h.rect.height - h.rect.y,
                    _ => {}
                }
                if let Some(m) = self.element_move(&h, rect) {
                    moves.push(m);
                }
            }
        }
        if !moves.is_empty() {
            self.execute(Command::MoveElements { moves }, cx);
        }
    }
}
