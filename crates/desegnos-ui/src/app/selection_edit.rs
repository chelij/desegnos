use super::*;
use desegnos_core::{ElementMove, PendingRequest, ReferenceItem, RequestArea};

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
    pub(super) fn nudge(&mut self, dx: f64, dy: f64, cx: &mut Context<Self>) {
        if dx == 0. && dy == 0. {
            return;
        }
        let items = self.top_level_edit_items();
        let mut pages = BTreeMap::new();
        let mut reference = vec![];
        let mut requests = vec![];
        for item in &items {
            if !item.movable() {
                continue;
            }
            let rect = item.rect();
            self.apply_edit_item(
                item,
                Rect {
                    x: rect.x + dx,
                    y: rect.y + dy,
                    ..rect
                },
                &mut pages,
                &mut reference,
                &mut requests,
            );
        }
        let commands = self.edit_commands(pages, reference, requests);
        self.execute_edit_commands(commands, cx);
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
            "ungroup" => self.ungroup_selection(cx),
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
    /// Ctrl+G leaves its new group selected, as React's group action does, so the next
    /// Ctrl+Shift+G can take it apart again. The group only exists once the edit lands.
    pub(super) fn select_group_after_edit(&mut self, page: Uuid, ids: &Value) {
        let Some(size) = self
            .selected
            .filter(|(selected, _, _)| *selected == page)
            .map(|(_, _, size)| size)
            .or_else(|| {
                self.additional
                    .iter()
                    .find(|(selected, _, _)| *selected == page)
                    .map(|(_, _, size)| *size)
            })
        else {
            return;
        };
        let grouped = ids
            .as_array()
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| id.as_str().and_then(|id| Uuid::parse_str(id).ok()))
                    .collect::<BTreeSet<_>>()
            })
            .unwrap_or_default();
        if grouped.is_empty() {
            return;
        }
        let group = self
            .hits
            .iter()
            .find(|hit| {
                hit.page == page
                    && hit.size == size
                    && hit.element.kind == ElementKind::Group
                    && hit.element.children.len() == grouped.len()
                    && hit
                        .element
                        .children
                        .iter()
                        .all(|child| grouped.contains(&child.id))
            })
            .map(|hit| (hit.page, hit.element.id, hit.size));
        if let Some((page, id, size)) = group {
            self.selected = Some((page, id, size));
            self.additional.clear();
            self.boundary = Some((page, size));
            self.reference = None;
            self.pointer = None;
        }
    }
    /// The group Ungroup acts on: a selected group, or the group whose children are all
    /// selected. Both end with its children selected, like React's ungroup action.
    pub(super) fn ungroup_target(&self) -> Option<(Uuid, Uuid, Uuid)> {
        let selection = self.selection();
        let first = selection.first()?;
        if selection
            .iter()
            .any(|hit| hit.page != first.page || hit.size != first.size)
        {
            return None;
        }
        if selection.len() == 1 && first.element.kind == ElementKind::Group {
            return Some((first.page, first.element.id, first.size));
        }
        let parent = first.parent?;
        if !selection.iter().all(|hit| hit.parent == Some(parent)) {
            return None;
        }
        let grouped = selection
            .iter()
            .map(|hit| hit.element.id)
            .collect::<BTreeSet<_>>();
        self.hits
            .iter()
            .find(|hit| {
                hit.page == first.page
                    && hit.size == first.size
                    && hit.element.id == parent
                    && hit.element.kind == ElementKind::Group
                    && hit.element.children.len() == grouped.len()
                    && hit
                        .element
                        .children
                        .iter()
                        .all(|child| grouped.contains(&child.id))
            })
            .map(|hit| (hit.page, hit.element.id, hit.size))
    }
    fn ungroup_selection(&mut self, cx: &mut Context<Self>) {
        let Some((page, id, size)) = self.ungroup_target() else {
            return;
        };
        let children = self
            .hits
            .iter()
            .find(|hit| hit.page == page && hit.size == size && hit.element.id == id)
            .map(|hit| {
                hit.element
                    .children
                    .iter()
                    .map(|child| child.id)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        self.execute(Command::UngroupElements { page_id: page, id }, cx);
        if let Some((first, rest)) = children.split_first() {
            self.selected = Some((page, *first, size));
            self.additional = rest.iter().map(|id| (page, *id, size)).collect();
            self.boundary = Some((page, size));
            self.reference = None;
            self.pointer = None;
        }
    }
    fn arrange_selection(&mut self, operation: &str, cx: &mut Context<Self>) {
        let items = self.top_level_edit_items();
        let movable = items
            .iter()
            .filter(|item| item.movable())
            .collect::<Vec<_>>();
        if movable.is_empty() {
            return;
        }
        let mut pages = BTreeMap::new();
        let mut reference = vec![];
        let mut requests = vec![];
        if operation.starts_with("distribute") {
            let rects = movable.iter().map(|item| item.rect()).collect::<Vec<_>>();
            for (index, target) in
                transform::distributed(&rects, operation == "distributeHorizontal")
            {
                self.apply_edit_item(
                    movable[index],
                    target,
                    &mut pages,
                    &mut reference,
                    &mut requests,
                );
            }
        } else {
            let bounds = transform::bounds_rects(items.iter().map(EditItem::rect));
            let target = if items.len() == 1 {
                self.container_for(&items[0])
                    .or(bounds)
                    .unwrap_or_else(|| items[0].rect())
            } else {
                let Some(bounds) = bounds else {
                    return;
                };
                bounds
            };
            for item in movable {
                let rect = transform::aligned_rect(item.rect(), target, operation);
                self.apply_edit_item(item, rect, &mut pages, &mut reference, &mut requests);
            }
        }
        let commands = self.edit_commands(pages, reference, requests);
        self.execute_edit_commands(commands, cx);
    }

    /// Every selected canvas item, as one editable set.
    fn selection_edit_items(&self) -> Vec<EditItem> {
        let mut items = self
            .selection()
            .into_iter()
            .map(|hit| EditItem::Element(Box::new(hit)))
            .collect::<Vec<_>>();
        items.extend(
            self.selected_references()
                .into_iter()
                .map(EditItem::Reference),
        );
        for item in &self.selected_items {
            match item {
                CanvasItem::Request(id) => {
                    if let Some(request) = self
                        .session
                        .project()
                        .requests
                        .iter()
                        .find(|request| request.id == *id && request.area.is_some())
                    {
                        items.push(EditItem::Request(request.clone()));
                    }
                }
                CanvasItem::Pointer(id) => {
                    if let Some(pointer) = self
                        .session
                        .project()
                        .pointers
                        .iter()
                        .find(|pointer| pointer.id == *id)
                        && let Some((from, to)) = self.pointer_points(pointer)
                    {
                        items.push(EditItem::Pointer(Rect {
                            x: from.x.min(to.x),
                            y: from.y.min(to.y),
                            width: (to.x - from.x).abs(),
                            height: (to.y - from.y).abs(),
                        }));
                    }
                }
                CanvasItem::Reference(_) => {}
            }
        }
        items
    }

    fn top_level_edit_items(&self) -> Vec<EditItem> {
        let items = self.selection_edit_items();
        let elements = items
            .iter()
            .filter_map(|item| match item {
                EditItem::Element(hit) => {
                    Some((hit.page, hit.size, hit.element.clone()))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        items
            .into_iter()
            .filter(|item| match item {
                EditItem::Element(hit) => !elements.iter().any(|(page, size, element)| {
                    *page == hit.page
                        && *size == hit.size
                        && element.id != hit.element.id
                        && transform::contains(element, hit.element.id)
                }),
                _ => true,
            })
            .collect()
    }

    fn container_for(&self, item: &EditItem) -> Option<Rect> {
        let (page, size) = match item {
            EditItem::Element(hit) => (hit.page, Some(hit.size)),
            EditItem::Request(request) => {
                let area = request.area.as_ref()?;
                (area.page?, area.size)
            }
            _ => return None,
        };
        let page = self.session.project().page(page).ok()?;
        let size = match size {
            Some(size) => page.size(size),
            None => page.sizes.first(),
        }?;
        Some(Rect {
            x: size.x,
            y: size.y,
            width: size.width as f64,
            height: size.height as f64,
        })
    }

    fn apply_edit_item(
        &self,
        item: &EditItem,
        target: Rect,
        pages: &mut BTreeMap<Uuid, Vec<ElementPatch>>,
        reference: &mut Vec<(Uuid, Rect)>,
        requests: &mut Vec<PendingRequest>,
    ) {
        match item {
            EditItem::Element(hit) => {
                if !hit.editable || target == hit.rect {
                    return;
                }
                let dx = target.x - hit.rect.x;
                let dy = target.y - hit.rect.y;
                pages.entry(hit.page).or_default().push(ElementPatch {
                    id: hit.element.id,
                    rect: Some(Rect {
                        x: hit.element.rect.x + dx,
                        y: hit.element.rect.y + dy,
                        ..hit.element.rect
                    }),
                    size_id: Some(hit.size),
                    ..Default::default()
                });
            }
            EditItem::Reference(item) => {
                if target != item.rect {
                    reference.push((item.id, target));
                }
            }
            EditItem::Request(request) => {
                let Some(area) = &request.area else {
                    return;
                };
                let before = area.shape.bounds();
                if target == before {
                    return;
                }
                let mut request = request.clone();
                request.area = Some(RequestArea {
                    shape: super::request_geometry::translated(
                        &area.shape,
                        target.x - before.x,
                        target.y - before.y,
                    ),
                    ..area.clone()
                });
                requests.push(request);
            }
            EditItem::Pointer(_) => {}
        }
    }

    fn edit_commands(
        &self,
        mut pages: BTreeMap<Uuid, Vec<ElementPatch>>,
        mut reference: Vec<(Uuid, Rect)>,
        requests: Vec<PendingRequest>,
    ) -> Vec<Command> {
        let mut commands = vec![];
        if !pages.is_empty() || !reference.is_empty() {
            commands.push(Command::TransformCanvas {
                elements: std::mem::take(&mut pages).into_iter().collect(),
                reference: std::mem::take(&mut reference),
            });
        }
        commands.extend(
            requests
                .into_iter()
                .map(|request| Command::UpdateRequest { request }),
        );
        commands
    }

    /// Queue a gesture's commands as one history step.
    pub(super) fn execute_edit_commands(
        &mut self,
        commands: Vec<Command>,
        cx: &mut Context<Self>,
    ) -> bool {
        if commands.is_empty() {
            return false;
        }
        let mut preview = self.session.project().clone();
        for command in &commands {
            match preview.apply(preview.revision, command.clone()) {
                Ok(next) => preview = next,
                Err(error) => {
                    self.error = Some(error.to_string());
                    cx.notify();
                    return false;
                }
            }
        }
        let steps = commands.len();
        // Clear any typing burst first so this gesture cannot merge into an earlier edit.
        self.invoke("end_history_step", json!({}), cx);
        if steps > 1 {
            // Every command is its own history step, so one gesture can undo exactly what it
            // queued. A single command keeps the normal history.
            self.grouping = true;
            for command in commands {
                self.execute(command, cx);
            }
            self.grouping = false;
            self.history_group = steps;
            self.redo_group = 0;
        } else if let Some(command) = commands.into_iter().next() {
            self.execute(command, cx);
        }
        true
    }

    /// Undo one gesture, however many host commands it queued.
    pub(super) fn undo(&mut self, cx: &mut Context<Self>) {
        let steps = self.history_group.max(1);
        let grouped = steps > 1;
        self.history_group = 0;
        self.redo_group = if grouped { steps } else { 0 };
        self.grouping = grouped;
        for _ in 0..steps {
            self.invoke("undo_project", json!({}), cx);
        }
        self.grouping = false;
    }

    /// Redo the same gesture as one action.
    pub(super) fn redo(&mut self, cx: &mut Context<Self>) {
        let steps = self.redo_group.max(1);
        let grouped = steps > 1;
        self.history_group = if grouped { steps } else { 0 };
        self.redo_group = 0;
        self.grouping = grouped;
        for _ in 0..steps {
            self.invoke("redo_project", json!({}), cx);
        }
        self.grouping = false;
    }
}

#[derive(Clone)]
enum EditItem {
    Element(Box<Hit>),
    Reference(ReferenceItem),
    Request(PendingRequest),
    Pointer(Rect),
}

impl EditItem {
    fn rect(&self) -> Rect {
        match self {
            Self::Element(hit) => hit.rect,
            Self::Reference(item) => item.rect,
            Self::Request(request) => request
                .area
                .as_ref()
                .map(|area| area.shape.bounds())
                .unwrap_or(Rect {
                    x: 0.,
                    y: 0.,
                    width: 1.,
                    height: 1.,
                }),
            Self::Pointer(rect) => *rect,
        }
    }
    fn movable(&self) -> bool {
        match self {
            Self::Element(hit) => hit.editable,
            Self::Pointer(_) => false,
            Self::Reference(_) | Self::Request(_) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::EditItem;
    use desegnos_core::{PendingRequest, Rect, ReferenceItem, ReferenceKind, RequestArea, RequestShape};

    fn request(rect: Rect) -> PendingRequest {
        PendingRequest {
            id: uuid::Uuid::new_v4(),
            text: "Move this".into(),
            attachments: vec![],
            targets: vec![],
            area: Some(RequestArea {
                page: None,
                size: None,
                shape: RequestShape::Rect { rect },
            }),
            requested_at: "2026-01-01T00:00:00Z".into(),
            boundary_retry_order: vec![],
        }
    }

    #[test]
    fn mixed_items_share_bounds_and_only_real_geometry_moves() {
        let reference = ReferenceItem {
            id: uuid::Uuid::new_v4(),
            rect: Rect {
                x: 0.,
                y: 0.,
                width: 10.,
                height: 10.,
            },
            kind: ReferenceKind::Note { text: "".into() },
        };
        let area = Rect {
            x: 50.,
            y: 20.,
            width: 20.,
            height: 20.,
        };
        let items = [
            EditItem::Reference(reference),
            EditItem::Request(request(area)),
            EditItem::Pointer(Rect {
                x: 10.,
                y: 40.,
                width: 0.,
                height: 0.,
            }),
        ];
        let bounds = super::transform::bounds_rects(items.iter().map(EditItem::rect)).unwrap();
        assert_eq!(
            (bounds.x, bounds.y, bounds.width, bounds.height),
            (0., 0., 70., 40.)
        );
        assert!(items[0].movable());
        assert!(items[1].movable());
        assert!(!items[2].movable(), "a pointer follows its endpoints");
        assert_eq!(items[1].rect(), area);
    }
}
