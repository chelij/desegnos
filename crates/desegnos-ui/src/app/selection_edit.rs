use super::*;
use desegnos_core::{ElementMove, PendingRequest, ReferenceItem, RequestArea};

type SiblingSelection<'a> = ((Uuid, Uuid, Option<Uuid>), &'a [Element], BTreeSet<Uuid>);

fn stack_order(mut order: Vec<Uuid>, picked: &BTreeSet<Uuid>, operation: &str) -> Vec<Uuid> {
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
    order
}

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
                &layout.elements()[..]
            };
            Some((key, siblings, picked))
        })
    }

    pub(super) fn reorder_selection(&mut self, operation: &str, cx: &mut Context<Self>) {
        let project = self.session.project();
        let mut document_picks = BTreeMap::<_, BTreeSet<_>>::new();
        let mut has_legacy_selection = false;
        for hit in self.selection().into_iter().filter(|hit| hit.editable) {
            let is_document = project.page(hit.page).ok().and_then(|page| page.size(hit.size))
                .and_then(|layout| layout.document_source()).is_some();
            if is_document {
                document_picks.entry((hit.page, hit.size, hit.parent)).or_default().insert(hit.element.id);
            } else {
                has_legacy_selection = true;
            }
        }
        if !document_picks.is_empty() {
            if has_legacy_selection {
                self.error = Some("Reorder document and legacy layers separately.".into());
                cx.notify();
                return;
            }
            let orders: Vec<_> = document_picks.into_iter().filter_map(|((page_id, size_id, parent), picked)| {
                let code = project.page(page_id).ok()?.size(size_id)?.document_source()?;
                let index = code.layer_index().ok()?;
                let dom_parent = match parent {
                    Some(p) if code.logical_groups().contains_key(&p) => index.get(p)?.parent,
                    other => other,
                };
                let before = match dom_parent {
                    Some(p) => index.get(p)?.children.clone(),
                    None => index.roots().to_vec(),
                };
                let mut expanded_picked = picked.clone();
                for &id in &picked {
                    if code.logical_groups().contains_key(&id)
                        && let Ok(sub) = index.editor_subtree(&[id])
                    {
                        for member in sub {
                            if before.contains(&member) {
                                expanded_picked.insert(member);
                            }
                        }
                    }
                }
                let after = stack_order(before.clone(), &expanded_picked, operation);
                (before != after).then(|| desegnos_core::DocumentSiblingOrder {
                    page_id, size_id, parent: dom_parent, before, after,
                    moving: expanded_picked.into_iter().collect(),
                })
            }).collect();
            if !orders.is_empty() {
                self.execute(Command::ReorderDocumentLayers { orders }, cx);
            }
            return;
        }
        let mut moves = vec![];
        for ((page, size, parent), siblings, picked) in self.sibling_selection() {
            let before: Vec<_> = siblings.iter().map(|element| element.id).collect();
            let after = stack_order(before.clone(), &picked, operation);
            if before == after { continue; }
            for (index, id) in after.into_iter().enumerate() {
                if picked.contains(&id) && let Some(element) = siblings.iter().find(|element| element.id == id) {
                    moves.push(ElementMove {
                        id, to_page_id: page, to_parent_id: parent, index,
                        rect: element.rect, size_id: Some(size),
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
    fn execute_nudge(&mut self, command: Command, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.nudge_interrupted, false) {
            self.invoke("end_history_step", json!({}), cx);
        }
        self.execute(command, cx);
    }

    pub(super) fn nudge(&mut self, dx: f64, dy: f64, cx: &mut Context<Self>) {
        if dx == 0. && dy == 0. {
            return;
        }
        let items = self.top_level_edit_items();
        if items.iter().all(|item| matches!(item, EditItem::Element(_))) {
            let hits: Vec<_> = items.iter().filter_map(|item| {
                let EditItem::Element(hit) = item else { return None };
                hit.editable.then(|| (**hit).clone())
            }).collect();
            if let Some(commands) = self.document_motion_commands(&hits, dx, dy) {
                if !commands.is_empty() {
                    self.execute_nudge(Command::EditBatch { commands, nudge: true }, cx);
                }
                return;
            }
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
                self.execute_nudge(Command::NudgeElements { moves, dx, dy }, cx);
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
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        let mut model_ids = BTreeSet::new();
        for hit in self.selection().iter().filter(|hit| !hit.element.locked) {
            if self.is_document_hit(hit) {
                groups.entry((hit.page, hit.size)).or_default().push(hit.element.id);
            } else {
                model_ids.insert((hit.page, hit.element.id));
            }
        }
        let ids = model_ids.into_iter().collect::<Vec<_>>();
        let mut commands = groups.into_iter().map(|((page_id, size_id), ids)|
            Command::RemoveDocumentLayers { page_id, size_id, ids },
        ).collect::<Vec<_>>();
        if self.selection().iter().any(|hit| hit.element.locked) {
            self.set_notice("Unlock selected layers before deleting them.", false, cx);
            return;
        }
        if commands.is_empty() && ids.is_empty()
            && reference_ids.is_empty()
            && pointer_ids.is_empty()
            && request_ids.is_empty()
        {
            if !self.additional_boundaries.is_empty() && self.selected_boundary.is_some() {
                let selected = self.selected_boundaries();
                self.delete_boundaries(&selected, cx);
            } else if let Some((page, size)) = self.boundary
                && self.selected_boundary == self.boundary
            {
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
            commands.push(Command::DeleteItems {
                    elements: ids,
                    reference_ids,
                    pointer_ids,
                    request_ids,
                    page_ids: vec![],
                    size_ids: vec![],
                    linked_ids: vec![],
                });
        }
        if self.execute_edit_commands(commands, cx) {
            self.clear_selection();
        }
    }
    pub(super) fn document_group_rects(
        &self, hits: &[Hit], parent: Option<Uuid>,
    ) -> Option<BTreeMap<Uuid, Rect>> {
        let first = hits.first()?;
        if !hits.iter().all(|hit| hit.page == first.page && hit.size == first.size
            && self.is_document_hit(hit) && hit.editable)
        {
            return None;
        }
        let artboard = (first.page, first.size);
        let origin = if let Some(parent_id) = parent {
            let quad = self.cef_canvas.live_quad(artboard, parent_id)?;
            if !quad.basis_exact || !quad.is_plain_identity_linear() { return None; }
            let rect = quad.aabb();
            let layout = self.session.project().page(first.page).ok()?.size(first.size)?;
            let code = layout.code()?;
            let width = f64::from(layout.width);
            let css_prop = |prop: &str| {
                desegnos_core::resolve_element_css_property_from_shared_code_for_width(
                    code, parent_id, prop, width,
                )
            };
            let is_positioned = css_prop("position").as_deref().is_some_and(|p| {
                matches!(p.trim(), "relative" | "absolute" | "fixed" | "sticky")
            });
            let is_transformed_or_containing = ["transform", "translate", "scale", "rotate", "filter", "backdrop-filter", "perspective"]
                .iter()
                .any(|p| {
                    css_prop(p).as_deref().is_some_and(|v| {
                        let t = v.trim();
                        !t.is_empty() && !t.eq_ignore_ascii_case("none")
                    })
                })
                || css_prop("contain").as_deref().is_some_and(|v| {
                    let low = v.to_ascii_lowercase();
                    low.contains("paint") || low.contains("layout") || low.contains("strict") || low.contains("content")
                })
                || css_prop("will-change").as_deref().is_some_and(|v| {
                    let low = v.to_ascii_lowercase();
                    low.contains("transform") || low.contains("filter") || low.contains("perspective")
                });
            if is_positioned || is_transformed_or_containing {
                let (left, top) = quad.inner_origin_offset?;
                (rect.x + left, rect.y + top)
            } else {
                quad.containing_origin.unwrap_or((layout.x, layout.y))
            }
        } else {
            let layout = self.session.project().page(first.page).ok()?.size(first.size)?;
            (layout.x, layout.y)
        };
        hits.iter().map(|hit| {
            let quad = self.cef_canvas.live_quad(artboard, hit.element.id)?;
            if !quad.basis_exact || !quad.is_plain_identity_linear() { return None; }
            let rect = quad.aabb();
            Some((hit.element.id, Rect { x: rect.x - origin.0, y: rect.y - origin.1, ..rect }))
        }).collect()
    }

    fn stack_document_rects(&self, hits: &[Hit]) -> Option<BTreeMap<Uuid, Rect>> {
        let first = hits.first()?;
        if !hits.iter().all(|h| {
            h.page == first.page && h.size == first.size && h.editable && self.is_document_hit(h)
        }) {
            return None;
        }
        let artboard = (first.page, first.size);
        let origin = self
            .cef_canvas
            .live_quad(artboard, first.element.id)?
            .containing_origin?;
        hits.iter()
            .map(|h| {
                let q = self.cef_canvas.live_quad(artboard, h.element.id)?;
                if !q.basis_exact
                    || !q.is_plain_identity_linear()
                    || q.containing_origin.is_none_or(|p| {
                        (p.0 - origin.0).abs() > 0.001 || (p.1 - origin.1).abs() > 0.001
                    })
                {
                    return None;
                }
                let aabb = q.aabb();
                Some((
                    h.element.id,
                    Rect {
                        x: aabb.x - origin.0,
                        y: aabb.y - origin.1,
                        width: q.local_size.0,
                        height: q.local_size.1,
                    },
                ))
            })
            .collect()
    }

    pub(super) fn group_document_selection(&mut self, hits: &[Hit], stack: bool, cx: &mut Context<Self>) -> bool {
        if !hits.iter().any(|hit| self.is_document_hit(hit)) {
            return false;
        }
        let Some(first) = hits.first() else { return true };
        if !stack && hits.len() < 2 {
            self.set_notice("Select at least two layers to group.", false, cx);
            return true;
        }
        if !hits.iter().all(|hit| hit.page == first.page && hit.size == first.size && self.is_document_hit(hit)) {
            self.set_notice("Select layers in the same layout before grouping.", false, cx);
            return true;
        }
        if !hits.iter().all(|hit| hit.parent == first.parent) {
            self.set_notice("Group only sibling layers inside the same parent.", false, cx);
            return true;
        }
        if hits.iter().any(|hit| !hit.editable || hit.element.locked || self.request_locks_layer(hit.page, hit.size, hit.element.id)) {
            self.set_notice("Unlock the selected layers before grouping them.", false, cx);
            return true;
        }
        let rects = if stack {
            let Some(rects) = self
                .stack_document_rects(hits)
                .or_else(|| self.document_group_rects(hits, first.parent))
            else {
                self.set_notice("Group visible sibling layers with untransformed bounds.", false, cx);
                return true;
            };
            rects
        } else {
            hits.iter()
                .map(|hit| (hit.element.id, Rect { x: 0., y: 0., width: 1., height: 1. }))
                .collect()
        };
        let group_id = Uuid::new_v4();
        let (page_id, size_id) = (first.page, first.size);
        if self.execute_edit_commands(vec![Command::StructureDocumentLayers {
            page_id, size_id, edit: desegnos_core::DocumentStructure::Group { group_id, rects, stack },
        }], cx) {
            self.replace_selected(Some((page_id, group_id, size_id)));
        }
        true
    }

    pub(super) fn selection_link_definitions(&self,hits:&[Hit])->Vec<Option<Uuid>>{
        let project=self.session.project();
        if project.linked.is_empty(){return vec![None;hits.len()]}
        hits.iter().map(|hit|{
            let mut node=self.hit_for_target((hit.page,hit.element.id,hit.size)).unwrap_or(hit);
            while node.element.link.is_none(){
                let Some(parent)=node.parent else{return None};
                let Some(next)=self.hit_for_target((hit.page,parent,hit.size)) else{
                    return desegnos_core::link_location_in_layout(project,hit.page,hit.size,hit.element.id)
                        .map(|location|location.definition)
                };
                node=next;
            }
            node.element.link
        }).collect()
    }

    fn unlink_selection(&mut self,selection:&[Hit],cx:&mut Context<Self>){
        let links=self.selection_link_definitions(selection);
        let mut groups=BTreeMap::<(Uuid,Uuid),Vec<Uuid>>::new();
        for (hit,link) in selection.iter().zip(links){
            if link.is_some(){
                if hit.element.locked||!hit.editable{
                    self.set_notice("Unlock the linked layer before detaching it.",false,cx);
                    return;
                }
                groups.entry((hit.page,hit.size)).or_default().push(hit.element.id);
            }
        }
        if groups.is_empty(){
            self.set_notice("Select a linked layer to unlink.",false,cx);
            return;
        }
        self.execute_edit_commands(groups.into_iter().map(|((page_id,size_id),ids)|
            Command::UnlinkLayoutLayers{page_id,size_id,ids}).collect(),cx);
    }

    pub(super) fn edit_selection(&mut self, operation: &str, cx: &mut Context<Self>) {
        let selection = self.selection();
        let ids = selection.iter().map(|h| h.element.id).collect::<Vec<_>>();
        let Some(first) = selection.first() else {
            return;
        };
        if operation == "group" && self.group_document_selection(&selection, false, cx) {
            return;
        }
        match operation {
            "group" if selection.iter().all(|h| h.page == first.page) => {
                self.execute(Command::GroupElements { page_id: first.page, ids }, cx);
            }
            "ungroup" => self.ungroup_selection(cx),
            "link" => {
                if let [hit] = selection.as_slice()
                    && self.is_document_hit(hit)
                {
                    let (page_id, size_id, id) = (hit.page, hit.size, hit.element.id);
                    self.link_single_document_layer(page_id, size_id, id, cx);
                } else {
                    self.show_panel("link", cx);
                }
            }
            "unlink" => self.unlink_selection(&selection,cx),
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
        if let Some(group) = selection.iter().find(|group| {
            group.element.kind == ElementKind::Group
                && selection.iter().all(|hit| hit.element.id == group.element.id
                    || transform::contains(&group.element, hit.element.id))
        }) {
            return Some((group.page, group.element.id, group.size));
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
    pub(super) fn ungroup_selection(&mut self, cx: &mut Context<Self>) {
        let Some((page, id, size)) = self.ungroup_target() else {
            return;
        };
        let mut children = self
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
        if let Some(group) = self.hit_for_target((page, id, size))
            && self.is_document_hit(group)
        {
            let logical = self.session.project().page(page).ok().and_then(|page| page.size(size))
                .and_then(|layout| layout.document_source()).is_some_and(|code| {
                    code.logical_groups().contains_key(&id)
                });
            let rects = if logical {
                if self.painted_logical_group_quad(group).is_some() {
                    children.insert(0, id);
                }
                BTreeMap::new()
            } else {
                let existing = children.iter().filter_map(|&child|
                    self.hit_for_target((page, child, size)).cloned()).collect::<Vec<_>>();
                let Some(rects) = self
                    .mask_document_rects(&existing, Some(id))
                    .or_else(|| self.document_group_rects(&existing, group.parent))
                    .filter(|rects| rects.len() == children.len())
                else {
                    self.set_notice("The current group bounds could not be measured.", false, cx);
                    return;
                };
                rects
            };
            if !self.execute_edit_commands(vec![Command::StructureDocumentLayers {
                page_id: page, size_id: size,
                edit: desegnos_core::DocumentStructure::Ungroup { group_id: id, rects },
            }], cx) {
                return;
            }
        } else {
            self.execute(Command::UngroupElements { page_id: page, id }, cx);
        }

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
                if self.is_document_hit(hit) {
                    if let Some(quad) = self.cef_canvas.live_quad((hit.page, hit.size), hit.element.id) {
                        if let Some((x, y)) = quad.parent_delta_for_world((dx, dy))
                            && (quad.is_plain_identity_linear() || (dw.abs() < 1e-6 && dh.abs() < 1e-6))
                        {
                            let before = quad.local_rect();
                            pages.entry(hit.page).or_default().push(ElementPatch {
                                id: hit.element.id, size_id: Some(hit.size), document_before: Some(before),
                                rect: Some(Rect { x, y, width: (before.width + dw).max(1.), height: (before.height + dh).max(1.) }),
                                ..Default::default()
                            });
                        }
                    } else if dw.abs() < 1e-6 && dh.abs() < 1e-6
                        && let Some(members) =
                            self.document_motion_origins(std::slice::from_ref(hit))
                    {
                        for member in members.iter() {
                            if let Some(quad) = self.cef_canvas.live_quad((member.page, member.size), member.element.id)
                                && let Some((x, y)) = quad.parent_delta_for_world((dx, dy))
                            {
                                let before = quad.local_rect();
                                pages.entry(member.page).or_default().push(ElementPatch {
                                    id: member.element.id, size_id: Some(member.size), document_before: Some(before),
                                    rect: Some(Rect { x, y, width: before.width, height: before.height }),
                                    ..Default::default()
                                });
                            }
                        }
                    }
                    return;
                }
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
        let command = match commands.as_slice() {
            [] => return,
            [_] => commands.into_iter().next().expect("single edit"),
            _ => Command::EditBatch { commands, nudge: false },
        };
        if history_boundary {
            self.invoke("end_history_step", json!({}), cx);
        }
        self.execute_with_release(command, release, cx);
    }

    pub(super) fn can_undo_action(&self) -> bool {
        if self.home || self.workspace["project"].is_null() {
            return false;
        }
        if self.input_router.has_active_gesture() { return false; }
        if self.draft_history_label(false).is_some() || self.history_trigger_local { return true; }
        let non_step_history_in_flight = self.pending.iter().any(|p| {
            Self::mutates_history(&p.command)
                && !matches!(p.command.as_str(), "undo_project" | "redo_project")
        }) || self.native_queue.iter().any(|(cmd, _, _)| {
            Self::mutates_history(cmd) && !matches!(cmd.as_str(), "undo_project" | "redo_project")
        });
        let undo_in_flight = self
            .pending
            .iter()
            .any(|p| p.command == "undo_project")
            || self
                .native_queue
                .iter()
                .any(|(cmd, _, _)| cmd == "undo_project");
        let redo_in_flight = self
            .pending
            .iter()
            .any(|p| p.command == "redo_project")
            || self
                .native_queue
                .iter()
                .any(|(cmd, _, _)| cmd == "redo_project");
        (self.workspace["canUndo"] == true || redo_in_flight || non_step_history_in_flight)
            && !undo_in_flight
    }

    pub(super) fn can_redo_action(&self) -> bool {
        if self.home || self.workspace["project"].is_null() {
            return false;
        }
        if self.input_router.has_active_gesture() { return false; }
        if self.draft_history_label(true).is_some() || self.history_trigger_local { return true; }
        let non_step_history_in_flight = self.pending.iter().any(|p| {
            Self::mutates_history(&p.command)
                && !matches!(p.command.as_str(), "undo_project" | "redo_project")
        }) || self.native_queue.iter().any(|(cmd, _, _)| {
            Self::mutates_history(cmd) && !matches!(cmd.as_str(), "undo_project" | "redo_project")
        });
        if non_step_history_in_flight {
            return false;
        }
        let undo_in_flight = self
            .pending
            .iter()
            .any(|p| p.command == "undo_project")
            || self
                .native_queue
                .iter()
                .any(|(cmd, _, _)| cmd == "undo_project");
        let redo_in_flight = self
            .pending
            .iter()
            .any(|p| p.command == "redo_project")
            || self
                .native_queue
                .iter()
                .any(|(cmd, _, _)| cmd == "redo_project");
        (self.workspace["canRedo"] == true || undo_in_flight) && !redo_in_flight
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
