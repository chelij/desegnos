use super::*;
use desegnos_core::{ElementMove, PendingRequest, ReferenceItem, RequestArea};

type SiblingSelection<'a> = ((Uuid, Uuid, Option<Uuid>), &'a [Element], BTreeSet<Uuid>);

impl AppView {
    fn sibling_selection(&self) -> impl Iterator<Item = SiblingSelection<'_>> {
        let mut groups = BTreeMap::<_, BTreeSet<Uuid>>::new();
        for hit in self.selection().into_iter().filter(|hit| hit.editable) {
            groups
                .entry((hit.page, hit.size, hit.parent))
                .or_default()
                .insert(hit.element.id);
        }
        let project = self.session.project();
        groups.into_iter().filter_map(move |(key @ (page, size, parent), picked)| {
            let layout = project.page(page).ok()?.size(size)?;
            let siblings = if let Some(id) = parent {
                let (_, element) = project.element(id)?;
                if element.link.is_some() {
                    return None;
                }
                &element.children
            } else {
                &layout.elements[..]
            };
            Some((key, siblings, picked))
        })
    }

    pub(super) fn reorder_selection(&mut self, operation: &str, cx: &mut Context<Self>) {
        let mut moves = vec![];
        for ((page, size, parent), siblings, picked) in self.sibling_selection() {
            let mut order: Vec<_> = siblings.iter().collect();
            match operation {
                "front" => order.sort_by_key(|e| picked.contains(&e.id)),
                "back" => order.sort_by_key(|e| !picked.contains(&e.id)),
                "forward" => {
                    for i in (0..order.len().saturating_sub(1)).rev() {
                        if picked.contains(&order[i].id) && !picked.contains(&order[i + 1].id) {
                            order.swap(i, i + 1);
                        }
                    }
                }
                _ => {
                    for i in 1..order.len() {
                        if picked.contains(&order[i].id) && !picked.contains(&order[i - 1].id) {
                            order.swap(i - 1, i);
                        }
                    }
                }
            }
            if order.iter().zip(siblings).all(|(a, b)| a.id == b.id) {
                continue;
            }
            for (index, element) in order.into_iter().enumerate() {
                if picked.contains(&element.id) {
                    moves.push(ElementMove {
                        id: element.id,
                        to_page_id: page,
                        to_parent_id: parent,
                        index,
                        rect: element.rect,
                        size_id: Some(size),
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
        if items.iter().all(|item| matches!(item, EditItem::Element(_))) {
            let moves: Vec<_> = items.iter().filter_map(|item| {
                let EditItem::Element(hit) = item else { return None };
                hit.editable.then_some(ElementMove {
                    id: hit.element.id,
                    to_page_id: hit.page,
                    to_parent_id: hit.parent,
                    index: hit.index,
                    rect: hit.element.rect,
                    size_id: Some(hit.size),
                })
            }).collect();
            if !moves.is_empty() {
                // Apply each keypress relative to the latest native geometry.
                self.execute_edit_commands(vec![Command::NudgeElements { moves, dx, dy }], cx);
            }
            return;
        }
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
            if let Some((page, size)) = self.boundary {
                self.delete_boundary(page, size, cx);
            }
            return;
        }
        if !ids.is_empty()
            || !reference_ids.is_empty()
            || !pointer_ids.is_empty()
            || !request_ids.is_empty()
        {
            if self.panel == Some("insert") {
                self.panel = None;
            }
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
            self.clear_selection();
        }
    }
    pub(super) fn edit_selection(&mut self, operation: &str, cx: &mut Context<Self>) {
        let selection = self.selection();
        let ids = selection.iter().map(|h| h.element.id).collect::<Vec<_>>();
        let Some(first) = selection.first() else {
            return;
        };
        match operation {
            "group" if selection.iter().all(|h| h.page == first.page) => {
                self.execute(Command::GroupElements { page_id: first.page, ids }, cx);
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
            | "distributeVertical"
            | "matchWidth"
            | "matchHeight" => self.arrange_selection(operation, cx),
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
    fn grouped_hit(
        &self,
        page: Uuid,
        size: Uuid,
        parent: Option<Uuid>,
        grouped: &BTreeSet<Uuid>,
    ) -> Option<(Uuid, Uuid, Uuid)> {
        self.hits
            .iter()
            .find(|hit| {
                hit.page == page
                    && hit.size == size
                    && parent.is_none_or(|parent| hit.element.id == parent)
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
        let Some((page, id, size)) = self.grouped_hit(page, size, None, &grouped) else {
            return;
        };
        self.selected = Some((page, id, size));
        self.additional.clear();
        self.boundary = Some((page, size));
        self.reference = None;
        self.pointer = None;
    }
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
        self.grouped_hit(first.page, first.size, Some(parent), &grouped)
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
        } else if operation == "matchWidth" || operation == "matchHeight" {
            let rects = movable.iter().map(|item| item.rect()).collect::<Vec<_>>();
            let reference_index = self
                .selected
                .and_then(|target| {
                    movable.iter().position(|item| {
                        matches!(
                            item,
                            EditItem::Element(hit)
                                if (hit.page, hit.element.id, hit.size) == target
                        )
                    })
                })
                .unwrap_or(0);
            for (index, target) in
                transform::matched_size_rects(&rects, reference_index, operation == "matchWidth")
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
        Some(size.rect())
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
                let dw = target.width - hit.rect.width;
                let dh = target.height - hit.rect.height;
                let next = Rect {
                    x: hit.element.rect.x + dx,
                    y: hit.element.rect.y + dy,
                    width: (hit.element.rect.width + dw).max(1.),
                    height: (hit.element.rect.height + dh).max(1.),
                };
                let patch = if dw.abs() > 1e-6 || dh.abs() > 1e-6 {
                    transform::resized_layer(hit, next)
                } else {
                    ElementPatch {
                        id: hit.element.id,
                        rect: Some(next),
                        size_id: Some(hit.size),
                        ..Default::default()
                    }
                };
                pages.entry(hit.page).or_default().push(patch);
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
        self.execute_validated_edits(commands, true, None, cx);
        true
    }

    pub(super) fn execute_validated_edits(
        &mut self,
        commands: Vec<Command>,
        history_boundary: bool,
        release: Option<Uuid>,
        cx: &mut Context<Self>,
    ) {
        let steps = commands.len();
        if history_boundary {
            self.invoke("end_history_step", json!({}), cx);
        }
        self.grouping = steps > 1;
        for (index, command) in commands.into_iter().enumerate() {
            let release = if index + 1 == steps { release } else { None };
            self.execute_with_release(command, release, cx);
        }
        self.grouping = false;
        if steps > 1 {
            self.history_group = steps;
            self.redo_group = 0;
        }
    }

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
