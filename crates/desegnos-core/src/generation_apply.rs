use crate::generation::{
    ElementDraft, ElementOperation, GeneratedImage, GenerationCandidate, GenerationResult,
    PointerClassification, RequestOutcome, RequestStatus, ValidationEvent, ValidationEventKind,
    out_of_scope, reject,
};
use crate::generation_scope::{RequestScope, area_allows, scope_for};
use crate::limits::MAX_EXPLANATION_CHARS;
use crate::{
    Error, Result, elements::Element, elements::ElementKind, elements::RequestRecord, model::Page,
    model::Project, model::Scope, requirements::RequirementsSnapshot, validation::ensure,
    validation::validate_text,
};
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use uuid::Uuid;
fn build_element(
    draft: &ElementDraft,
    generated: &BTreeMap<String, Uuid>,
    image_prompts: &BTreeMap<String, String>,
) -> Result<Element> {
    let requested_picture = draft
        .image_request
        .as_ref()
        .and_then(|key| generated.get(&key.to_lowercase()).copied());
    let mut placeholder_text = None;
    let mut kind = draft.kind.clone();
    if matches!(draft.kind, ElementKind::Image)
        && requested_picture.is_none()
        && draft.image.is_none()
    {
        let prompt = draft
            .image_request
            .as_ref()
            .and_then(|key| image_prompts.get(&key.to_lowercase()))
            .cloned()
            .unwrap_or_else(|| "Picture".into());
        placeholder_text = Some(prompt);
        kind = ElementKind::Box;
    }
    let mut element = Element {
        name: draft.name.clone(),
        rotation: draft.rotation,
        visible: draft.visible,
        locked: draft.locked,
        style: draft.style.clone(),
        text: placeholder_text
            .clone()
            .unwrap_or_else(|| draft.text.clone()),
        image: if matches!(draft.kind, ElementKind::Image) {
            requested_picture.or(draft.image)
        } else {
            None
        },
        url: draft.url.clone(),
        layout: draft.layout.clone(),
        ..crate::element_edit::empty_element(kind, draft.rect)
    };
    if placeholder_text.is_none() {
        for child in &draft.children {
            element
                .children
                .push(build_element(child, generated, image_prompts)?);
        }
    }
    Ok(element)
}

fn element_page_and_parent(
    project: &Project,
    id: Uuid,
) -> Option<(Uuid, Option<Uuid>, crate::model::Rect)> {
    let (page, layout, _) = project.element_with_size(id)?;
    let elements = crate::elements::resolve_layout_elements(project, page, layout.id);
    let bounds = crate::model::Rect { x: 0., y: 0., ..layout.rect() };
    find_parent_rect(&elements, id, None, bounds).map(|(parent, rect)| (page.id, parent, rect))
}

fn requested_size<'a>(
    page: &'a Page,
    scope: &RequestScope,
    specified: Option<Uuid>,
) -> Result<&'a crate::PageSize> {
    let targets = scope.target_sizes.get(&page.id);
    let chosen = match (specified, targets) {
        (Some(id), Some(targets)) if !targets.contains(&id) => {
            return Err(Error("The generation result targeted a different layout.".into()));
        }
        (Some(id), _) => id,
        (None, Some(targets)) if targets.len() > 1 => {
            return Err(Error("The generation result must name the layout it changes.".into()));
        }
        (None, Some(targets)) => targets.first().copied().unwrap_or_else(|| page.base_size_id()),
        (None, None) => page.base_size_id(),
    };
    page.size(chosen).ok_or_else(|| Error("The generation result targeted a missing layout.".into()))
}

fn find_parent_rect(
    elements: &[Element],
    id: Uuid,
    parent: Option<Uuid>,
    parent_rect: crate::model::Rect,
) -> Option<(Option<Uuid>, crate::model::Rect)> {
    for element in elements {
        if element.id == id {
            return Some((parent, parent_rect));
        }
        if let Some(found) = find_parent_rect(&element.children, id, Some(element.id), element.rect)
        {
            return Some(found);
        }
    }
    None
}

const FIT_TOLERANCE: f64 = 0.5;

fn fits(parent: &crate::model::Rect, child: &crate::model::Rect) -> bool {
    child.x >= -FIT_TOLERANCE
        && child.y >= -FIT_TOLERANCE
        && child.x + child.width <= parent.width + FIT_TOLERANCE
        && child.y + child.height <= parent.height + FIT_TOLERANCE
}

fn describe(name: Option<&str>, kind: &ElementKind, rect: &crate::model::Rect) -> String {
    let label = match name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("{name} ({})", kind.label()),
        None => kind.label().to_string(),
    };
    format!(
        "{label} at {},{} sized {}x{}",
        rect.x, rect.y, rect.width, rect.height
    )
}

fn describe_element(element: &Element) -> String {
    describe(element.name.as_deref(), &element.kind, &element.rect)
}

fn apply_operations(
    project: &mut Project,
    scope: &RequestScope,
    anchor: Option<Uuid>,
    operations: &[ElementOperation],
    candidate: &GenerationCandidate,
    generated: &BTreeMap<String, Uuid>,
) -> GenerationResult<BTreeSet<Uuid>> {
    apply_operations_with_sources(
        project,
        scope,
        anchor,
        operations,
        OperationImages {
            requests: &candidate.images,
            generated,
        },
        &mut Vec::new(),
    )
}

fn size_is_document(project: &Project, page: Uuid, size: Uuid) -> bool {
    project.page(page).ok().and_then(|page| page.size(size))
        .is_some_and(|layout| layout.document_source().is_some())
}

fn document_generation_owner(project: &Project, scope: &RequestScope, id: Uuid) -> Result<Option<(Uuid, Uuid)>> {
    let mut matches = scope.target_sizes.iter().flat_map(|(&page, sizes)| sizes.iter()
        .copied().map(move |size| (page, size)))
        .filter(|(page, size)| size_is_document(project, *page, *size)
            && !project.element_subtree_ids_in_layout(*page, *size, id).is_empty());
    let Some((page, size)) = matches.next() else {
        // Existing hook outside the assigned scope must not fall back to a
        // legacy writer or be mistaken for a missing editable model layer.
        if project.pages.iter().any(|p| p.sizes.iter().any(|s|
            crate::Project::document_layout_has_layer(s, id))) {
            return Err(Error("The document artwork belongs to a different layout.".into()));
        }
        return Ok(None);
    };
    ensure(matches.next().is_none(), "Choose the exact document layout for this layer.")?;
    let layout = project.page(page)?.size(size).expect("checked document owner");
    let index = layout.document_source().expect("checked document source").layer_index()?;
    ensure(!index.locked_by_ancestry(id), "A request cannot change locked document artwork.")?;
    ensure(crate::DocumentComponentIndex::for_layout(project, page, size)?.binding(id).is_none(),
        "Edit shared component artwork explicitly; this request cannot change other instances.")?;
    Ok(Some((page, size)))
}

pub(crate) struct OperationImages<'a> {
    pub(crate) requests: &'a [GeneratedImage],
    pub(crate) generated: &'a BTreeMap<String, Uuid>,
}

pub(crate) fn apply_operations_with_sources(
    project: &mut Project,
    scope: &RequestScope,
    anchor: Option<Uuid>,
    operations: &[ElementOperation],
    image_sources: OperationImages<'_>,
    behaviour_sources: &mut Vec<crate::model::PointerSource>,
) -> GenerationResult<BTreeSet<Uuid>> {
    let images: BTreeMap<String, String> = image_sources
        .requests
        .iter()
        .map(|image| (image.key.to_lowercase(), image.prompt.clone()))
        .collect();
    let mut touched = BTreeSet::new();
    for operation in operations {
        let mut operation = operation.clone();
        resolve_operation_links(&mut operation, project, scope);
        match &operation {
            ElementOperation::SetPage {
                page_id,
                name,
                path,
                background,
            } => {
                if !scope.boundary_pages.contains(page_id) {
                    return Err(out_of_scope(Some(*page_id), "The generation result changed a boundary outside its request."));
                }
                let page = project.page(*page_id)?;
                if let Some(path) = path {
                    crate::model::validate_path(path)?;
                    ensure(
                        !project.pages.iter().any(|page| {
                            page.id != *page_id && page.path.eq_ignore_ascii_case(path)
                        }),
                        "Two pages cannot use the same public path.",
                    )?;
                    if *page_id == project.home_page_id && page.path == "/" && path != "/" {
                        let text = scope.request_text.to_lowercase();
                        ensure(
                            text.contains(&path.to_lowercase())
                                && ["route", "path", "url"]
                                    .iter()
                                    .any(|word| text.contains(word)),
                            "The home page keeps / unless the request explicitly names its new route, path or URL.",
                        )?;
                    }
                }
                let page = project.page_mut(*page_id)?;
                if let Some(name) = name {
                    validate_text(name.trim(), "Page name", 120, true)?;
                    page.name = name.trim().into();
                }
                if let Some(path) = path {
                    page.path = path.clone();
                }
                if let Some(background) = background {
                    ensure(
                        crate::limits::is_hex_colour(background),
                        "Boundary background must be a hex colour.",
                    )?;
                    page.background = crate::model::normalized_swatch(background);
                }
            }
            ElementOperation::ReplaceChildren { children } => {
                let target = anchor
                    .filter(|id| scope.allowed.contains(id))
                    .ok_or_else(|| {
                        out_of_scope(anchor, "The generation result changed a layer outside its request.")
                    })?;
                let mut built = Vec::with_capacity(children.len());
                for child in children {
                    let element = build_element(child, image_sources.generated, &images)?;
                    built.push(element);
                }
                let parent_rect = project
                    .element(target)
                    .map(|(_, element)| element.rect)
                    .ok_or_else(|| Error("This layer no longer exists.".into()))?;
                for element in &built {
                    if !fits(&parent_rect, &element.rect) {
                        return Err(reject(
                            Some(target),
                            format!(
                                "A generated element must stay inside its frame: {} does not fit its {}x{} frame.",
                                describe_element(element),
                                parent_rect.width,
                                parent_rect.height
                            ),
                        ));
                    }
                }
                for element in &built {
                    crate::elements::collect_ids(std::slice::from_ref(element), &mut touched);
                }
                touched.insert(target);
                project
                    .editable_element_mut(target)
                    .expect("the target exists")
                    .children = built;
            }
            ElementOperation::SetBehaviour {
                element_id,
                behaviour,
            } => {
                let boundary = match element_id {
                    Some(id) if scope.boundary_pages.contains(id) => Some(*id),
                    None => scope.behaviour_page,
                    _ => None,
                };
                let (from, to) = if let Some(page_id) = boundary {
                    let page = project.page(page_id)?;
                    let size_id = Some(requested_size(page, scope, None)?.id);
                    (
                        crate::model::PointerSource::Boundary {
                            page_id,
                            size_id,
                        },
                        crate::model::PointerTarget::Boundary {
                            page_id,
                            size_id,
                        },
                    )
                } else if let Some(id) = element_id {
                    if !scope.allowed.contains(id) {
                        return Err(out_of_scope(Some(*id), "The generation result changed a layer outside its request."));
                    }
                    let (page, size) = document_generation_owner(project, scope, *id)?
                        .or_else(|| project.element_with_size(*id).map(|(page, size, _)| (page.id, size.id)))
                        .ok_or_else(|| Error("This layer no longer exists.".into()))?;
                    touched.insert(*id);
                    (
                        crate::model::PointerSource::Element {
                            page_id: page,
                            element_id: *id,
                            size_id: Some(size),
                        },
                        crate::model::PointerTarget::Element {
                            page_id: page,
                            element_id: *id,
                            size_id: Some(size),
                        },
                    )
                } else {
                    return Err(Error(
                        "A boundary behaviour needs a request in one boundary.".into(),
                    )
                    .into());
                };
                let existing = project
                    .pointers
                    .iter()
                    .position(|p| p.is_behaviour() && p.from == from);
                let seen = behaviour_sources.contains(&from);
                if !behaviour.is_empty() && !seen {
                    behaviour_sources.push(from.clone());
                }
                if behaviour.is_empty() {
                    if let Some(index) = existing {
                        project.pointers.remove(index);
                    }
                } else if let Some(index) = existing {
                    let comment = &mut project.pointers[index].comment;
                    if seen {
                        comment.push_str("\n\n");
                        comment.push_str(behaviour);
                    } else {
                        *comment = behaviour.clone();
                    }
                } else {
                    project.pointers.push(crate::model::Pointer {
                        id: Uuid::new_v4(),
                        from,
                        to,
                        comment: behaviour.clone(),
                        kind: crate::model::PointerKind::Change,
                        wiring: None,
                        play: None,
                        play_comment: String::new(),
                    });
                }
            }
            ElementOperation::Update { patches } => {
                for patch in patches {
                    if !scope.allowed.contains(&patch.element_id) {
                        return Err(out_of_scope(Some(patch.element_id), "The generation result changed a layer outside its request."));
                    }
                    if let Some((page, size)) = document_generation_owner(project, scope, patch.element_id)? {
                        ensure(patch.size_id.is_none_or(|id| id == size),
                            "The generation result changed a different layout.")?;
                        ensure(patch.rect.is_none(),
                            "Move document artwork through the measured canvas geometry tool.")?;
                        let mut edit = patch.clone().patch();
                        edit.size_id = Some(size);
                        project.update_elements(page, vec![edit])?;
                        touched.insert(patch.element_id);
                        continue;
                    }
                    let (page, layout, current) = project
                        .element_with_size(patch.element_id)
                        .ok_or_else(|| Error("This layer no longer exists.".into()))?;
                    ensure(
                        patch.size_id.is_none_or(|id| id == layout.id),
                        "The generation result changed a different layout.",
                    )?;
                    let (_, _, parent_rect) = element_page_and_parent(project, patch.element_id)
                        .ok_or_else(|| Error("This layer no longer exists.".into()))?;
                    if let Some(rect) = &patch.rect
                        && !fits(&parent_rect, rect)
                    {
                        return Err(reject(
                            Some(patch.element_id),
                            format!(
                                "A generated element must stay inside its parent: {} does not fit its {}x{} parent.",
                                describe(current.name.as_deref(), &current.kind, rect),
                                parent_rect.width,
                                parent_rect.height
                            ),
                        ));
                    }
                    let (page_id, layout_id) = (page.id, layout.id);
                    let mut edit = patch.clone().patch();
                    edit.size_id = Some(layout_id);
                    project.update_elements(page_id, vec![edit])?;
                    touched.insert(patch.element_id);
                }
            }
            ElementOperation::Insert {
                parent_id,
                index,
                element,
            } => {
                if !scope.allowed.contains(parent_id) {
                    return Err(out_of_scope(Some(*parent_id), "The generation result inserted outside its request."));
                }
                let parent_rect = project
                    .element(*parent_id)
                    .map(|(_, parent)| parent.rect)
                    .ok_or_else(|| Error("This box no longer exists.".into()))?;
                let built = build_element(element, image_sources.generated, &images)?;
                if !fits(&parent_rect, &built.rect) {
                    return Err(reject(
                        Some(*parent_id),
                        format!(
                            "A generated element must stay inside its parent: {} does not fit its {}x{} parent.",
                            describe_element(&built),
                            parent_rect.width,
                            parent_rect.height
                        ),
                    ));
                }
                let standalone = project.element_with_size(*parent_id)
                    .filter(|(_, _, parent)| parent.link.is_none())
                    .map(|(page, layout, parent)| (page.id, layout.id, parent.children.len()));
                crate::elements::collect_ids(std::slice::from_ref(&built), &mut touched);
                if let Some((page,size,count)) = standalone {
                    project.insert_visible_elements(
                        page, Some(*parent_id), index.unwrap_or(count), vec![built], None, Some(size),
                    )?;
                } else {
                    let parent = project.editable_element_mut(*parent_id)
                        .ok_or_else(|| Error("This box no longer exists.".into()))?;
                    ensure(parent.kind.holds_children(), "Only a box or group can hold elements.")?;
                    let at = index.unwrap_or(parent.children.len()).min(parent.children.len());
                    parent.children.insert(at,built);
                }
            }
            ElementOperation::Remove { element_id } => {
                if !scope.allowed.contains(element_id) {
                    return Err(out_of_scope(Some(*element_id), "The generation result removed a layer outside its request."));
                }
                if let Some((page, size)) = document_generation_owner(project, scope, *element_id)? {
                    // A root may not be removed if the request does not own
                    // every document descendant that deletion would take.
                    ensure(project.element_subtree_ids_in_layout(page, size, *element_id).is_subset(&scope.allowed),
                        "This document layer contains artwork outside the request.")?;
                    project.remove_document_layers(page, size, &[*element_id])?;
                } else {
                    ensure(project.remove_editable_element(*element_id), "This layer no longer exists.")?;
                }
            }
            ElementOperation::InsertInBoundary {
                page_id,
                size_id,
                behind,
                element,
            } => {
                let boundary = scope
                    .area
                    .as_ref()
                    .filter(|area| area.page == Some(*page_id))
                    .is_some()
                    || scope.boundary_pages.contains(page_id)
                    || scope.root_target_pages.contains(page_id);
                if !boundary {
                    return Err(out_of_scope(Some(*page_id), "The generation result inserted into a boundary outside its request."));
                }
                let page = project.page(*page_id)?;
                let output = page.output;
                let size = requested_size(page, scope, *size_id)?;
                let (layout_id, width, height) = (size.id, size.width, size.height);
                let built = build_element(element, image_sources.generated, &images)?;
                let right = built.rect.x + built.rect.width;
                let bottom = built.rect.y + built.rect.height;
                let outside_width =
                    built.rect.x < 0.0 || right > f64::from(width) + FIT_TOLERANCE;
                let outside_height = bottom > f64::from(height) + FIT_TOLERANCE;
                let grows = outside_height
                    && !outside_width
                    && built.rect.y >= 0.0
                    && output == crate::model::OutputType::Webpage;
                if outside_width || built.rect.y < 0.0 || (outside_height && !grows) {
                    return Err(reject(
                        None,
                        format!(
                            "A generated element must stay inside its boundary: {} does not fit its {}x{} boundary.",
                            describe_element(&built),
                            width,
                            height
                        ),
                    ));
                }
                if grows {
                    let height = bottom.ceil();
                    ensure(
                        height <= f64::from(crate::limits::MAX_VIEWPORT_SIDE),
                        format!(
                            "A generated element must stay inside its boundary: {} needs a boundary {} pixels high, and a boundary may be at most {} pixels high.",
                            describe_element(&built),
                            height,
                            crate::limits::MAX_VIEWPORT_SIDE
                        ),
                    )?;
                    let layout = project.page_mut(*page_id)?.size_mut(layout_id).expect("the size exists");
                    layout.height = height as u32;
                    if let Some(source) = layout.code() {
                        let mut edit = crate::DocTransaction::begin(source);
                        edit.edit_code(|code| {
                            crate::page_code::resize_generated_boundary(code,None,Some(height),None);
                            Ok(())
                        })?;
                        layout.install_document_source(edit.commit(source)?)?;
                    }
                }
                if let Some(area) = &scope.area
                    && !area_allows(area, &built.rect)
                {
                    return Err(reject(
                        None,
                        format!(
                            "A generated element must stay inside the request area: {} is outside it.",
                            describe_element(&built)
                        ),
                    ));
                }
                crate::elements::collect_ids(std::slice::from_ref(&built), &mut touched);
                let index = if *behind == Some(true) { 0 } else { usize::MAX };
                // The same visible insertion is needed for a compatibility
                // layout with authored HTML: a model-only addition won't paint.
                project.insert_visible_elements(*page_id, None, index, vec![built], None, Some(layout_id))?;
            }
            ElementOperation::AddReference { item } => {
                let area = scope
                    .area
                    .as_ref()
                    .filter(|area| area.page.is_none())
                    .ok_or_else(|| {
                        out_of_scope(None, "Reference items may only be added through an area outside every boundary.")
                    })?;
                if !area_allows(area, &item.rect) {
                    return Err(reject(
                        None,
                        format!(
                            "A generated reference item must stay inside the request area: the item at {},{} sized {}x{} is outside it.",
                            item.rect.x, item.rect.y, item.rect.width, item.rect.height
                        ),
                    ));
                }
                ensure(
                    !matches!(item.kind, crate::model::ReferenceKind::Image { .. }),
                    "A generated reference item cannot use picture bytes.",
                )?;
                project.add_reference_item(
                    crate::model::ReferenceItem {
                        id: Uuid::new_v4(),
                        rect: item.rect,
                        kind: item.kind.clone(),
                    },
                    None,
                )?;
            }
        }
    }
    Ok(touched)
}

fn record_request_history(
    project: &mut Project,
    ids: &BTreeSet<Uuid>,
    request: &crate::model::PendingRequest,
    outcome: &str,
    job_id: Uuid,
) {
    for id in ids {
        let document = project.layout_owner(*id).filter(|&(page,size)| size_is_document(project, page, size));
        let records = if let Some((_, size)) = document {
            &mut project.document_layer_notes.entry(size).or_default().entry(*id).or_default().requests
        } else if let Some(element) = project.element_mut(*id) {
            &mut element.meta.requests
        } else { continue; };
        if records.len() >= crate::limits::MAX_ELEMENT_REQUESTS {
            records.remove(0);
        }
        records.push(RequestRecord {
            id: Uuid::new_v4(),
            prompt: request.text.clone(),
            attachments: request.attachments.clone(),
            created_at: request.requested_at.clone(),
            outcome: Some(outcome.chars().take(MAX_EXPLANATION_CHARS).collect()),
            job_id: Some(job_id.to_string()),
        });
    }
}

pub(crate) fn pending_for<'a>(
    project: &'a Project,
    outcome: &RequestOutcome,
) -> Option<&'a crate::model::PendingRequest> {
    outcome
        .request_id
        .and_then(|id| project.requests.iter().find(|item| item.id == id))
        .or_else(|| {
            outcome.element_id.and_then(|id| {
                project.requests.iter().find(|item| {
                    item.targets.iter().any(|target| {
                        matches!(target,
                crate::model::RequestTarget::Element { id: target_id, .. } if *target_id == id)
                    })
                })
            })
        })
}

pub(crate) fn operation_kind(operation: &ElementOperation) -> &'static str {
    match operation {
        ElementOperation::SetPage { .. } => "setPage",
        ElementOperation::ReplaceChildren { .. } => "replaceChildren",
        ElementOperation::SetBehaviour { .. } => "setBehaviour",
        ElementOperation::Update { .. } => "update",
        ElementOperation::Insert { .. } => "insert",
        ElementOperation::Remove { .. } => "remove",
        ElementOperation::InsertInBoundary { .. } => "insertInBoundary",
        ElementOperation::AddReference { .. } => "addReference",
    }
}

pub(crate) fn untouched_boundaries(
    project: &Project,
    pending: &crate::model::PendingRequest,
    outcome: &RequestOutcome,
) -> Vec<Uuid> {
    let scope = scope_for(project, Some(pending), None);
    let owner = |id| project.element(id).map(|(page, _)| page.id);
    let mut received = BTreeSet::new();
    for operation in &outcome.operations {
        match operation {
            ElementOperation::SetPage { page_id, .. }
            | ElementOperation::InsertInBoundary { page_id, .. } => {
                received.insert(*page_id);
            }
            ElementOperation::SetBehaviour { element_id, .. } => {
                received.extend(
                    element_id
                        .and_then(|id| {
                            if scope.boundary_pages.contains(&id) {
                                Some(id)
                            } else {
                                owner(id)
                            }
                        })
                        .or_else(|| {
                            element_id
                                .is_none()
                                .then_some(scope.behaviour_page)
                                .flatten()
                        }),
                );
            }
            ElementOperation::ReplaceChildren { .. } => {
                received.extend(outcome.element_id.and_then(owner));
            }
            ElementOperation::Update { patches } => {
                received.extend(patches.iter().filter_map(|patch| owner(patch.element_id)));
            }
            ElementOperation::Insert { parent_id, .. } => {
                received.extend(owner(*parent_id));
            }
            ElementOperation::Remove { element_id } => {
                received.extend(owner(*element_id));
            }
            ElementOperation::AddReference { .. } => {}
        }
    }
    pending
        .targets
        .iter()
        .filter_map(|target| match target {
            crate::model::RequestTarget::Boundary { page, size }
                if !received.contains(page)
                    && project
                        .page(*page)
                        .is_ok_and(|page| size.and_then(|id| page.size(id)).unwrap_or_else(|| page.base_size()).elements().is_empty()) =>
            {
                Some(*page)
            }
            _ => None,
        })
        .collect()
}

pub(crate) fn boundary_coverage_message(
    project: &Project,
    pending: &crate::model::PendingRequest,
    untouched: &[Uuid],
) -> String {
    let names = untouched
        .iter()
        .filter_map(|id| project.page(*id).ok())
        .map(|page| page.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if pending.boundary_retry_order.is_empty() {
        format!(
            "No operations received for {names}. Kept a request for only these boundaries; Generate again to fill them."
        )
    } else {
        format!(
            "No operations received again for {names}. Stopped retrying these boundaries; the request was not completed."
        )
    }
}

pub(crate) fn normalize_raw_page_patches(
    value: &mut serde_json::Value,
    project: &Project,
    events: &mut Vec<ValidationEvent>,
) {
    use serde_json::{Value, json};
    let Some(outcomes) = value.get_mut("requests").and_then(Value::as_array_mut) else {
        return;
    };
    for outcome in outcomes {
        let id = |key| {
            outcome
                .get(key)
                .and_then(Value::as_str)
                .and_then(|value| Uuid::parse_str(value).ok())
        };
        let request_id = id("requestId");
        let anchor = id("elementId");
        let pending = project.requests.iter().find(|request| Some(request.id) == request_id)
            .or_else(|| anchor.and_then(|id| project.requests.iter().find(|request| request.targets.iter()
                .any(|target| matches!(target, crate::model::RequestTarget::Element { id: target, .. } if *target == id)))));
        let scope = scope_for(
            project,
            pending,
            anchor.and_then(|id| project.element(id).map(|(page, _)| page.id)),
        );
        let Some(operations) = outcome.get_mut("operations").and_then(Value::as_array_mut) else {
            continue;
        };
        let mut repaired = Vec::new();
        for mut operation in std::mem::take(operations) {
            if operation.get("kind").and_then(Value::as_str) != Some("update") {
                repaired.push(operation);
                continue;
            }
            let Some(patches) = operation.get_mut("patches").and_then(Value::as_array_mut) else {
                repaired.push(operation);
                continue;
            };
            let had_patches = !patches.is_empty();
            let mut layers = Vec::new();
            for patch in std::mem::take(patches) {
                let page_id = patch
                    .get("elementId")
                    .and_then(Value::as_str)
                    .and_then(|id| Uuid::parse_str(id).ok());
                let Some(page_id) = page_id.filter(|id| project.page(*id).is_ok()) else {
                    layers.push(patch);
                    continue;
                };
                let background = patch
                    .get("style")
                    .and_then(|style| style.get("fill"))
                    .and_then(Value::as_str)
                    .filter(|fill| crate::limits::is_hex_colour(fill));
                let recovered = background.is_some();
                repaired.push(json!({"kind":"setPage","pageId":page_id,"name":null,"path":null,"background":background}));
                if scope.boundary_pages.contains(&page_id) && recovered {
                    events.push(page_patch_event(project, page_id, true));
                }
            }
            *patches = layers;
            if !patches.is_empty() || !had_patches {
                repaired.push(operation);
            }
        }
        *operations = repaired;
    }
}

fn page_patch_event(project: &Project, page_id: Uuid, recovered: bool) -> ValidationEvent {
    ValidationEvent {
        kind: ValidationEventKind::PagePatch,
        disposition: if recovered { "warning" } else { "dropped" }.into(),
        element_id: None,
        message: format!(
            "{} {}. Other layer patch fields were ignored; use setPage for boundary properties.",
            if recovered {
                "Recovered the page background for"
            } else {
                "Skipped a layer patch on boundary"
            },
            project
                .page(page_id)
                .map(|page| page.name.as_str())
                .unwrap_or("page")
        ),
    }
}

pub(crate) fn apply_page_operations(
    project: &mut Project,
    original: &Project,
    candidate: &GenerationCandidate,
) -> GenerationResult<()> {
    for outcome in &candidate.requests {
        if outcome.status != RequestStatus::Implemented {
            continue;
        }
        let pending = pending_for(original, outcome);
        let anchor_page = outcome
            .element_id
            .and_then(|id| original.element(id).map(|(page, _)| page.id));
        let scope = scope_for(original, pending, anchor_page);
        let operations: Vec<_> = outcome
            .operations
            .iter()
            .filter(|operation| matches!(operation, ElementOperation::SetPage { .. }))
            .cloned()
            .collect();
        apply_operations(
            project,
            &scope,
            outcome.element_id,
            &operations,
            candidate,
            &BTreeMap::new(),
        )?;
    }
    Ok(())
}

fn resolve_operation_links(
    operation: &mut ElementOperation,
    project: &Project,
    scope: &RequestScope,
) {
    fn resolve(url: &mut Option<String>, project: &Project, scope: &RequestScope) {
        let Some(value) = url.as_deref().map(str::trim) else {
            return;
        };
        if value.is_empty() || value.contains(":") || value.starts_with("//") {
            return;
        }
        let key = value.trim_end_matches('/');
        let unique = |ids: Vec<Uuid>| {
            let ids: BTreeSet<_> = ids.into_iter().collect();
            if ids.len() == 1 {
                ids.first().copied()
            } else {
                None
            }
        };
        let current_path = unique(
            project
                .pages
                .iter()
                .filter(|page| page.path.trim_end_matches('/').eq_ignore_ascii_case(key))
                .map(|page| page.id)
                .collect(),
        );
        let names: Vec<_> = project
            .pages
            .iter()
            .filter(|page| page.name.eq_ignore_ascii_case(key.trim_start_matches('/')))
            .map(|page| page.id)
            .collect();
        if current_path.is_none() && names.len() > 1 {
            return;
        }
        let current_name = unique(names);
        let original = unique(
            scope
                .original_routes
                .iter()
                .filter(|(_, name, path)| {
                    path.trim_end_matches('/').eq_ignore_ascii_case(key)
                        || name.eq_ignore_ascii_case(key.trim_start_matches('/'))
                })
                .map(|(id, _, _)| *id)
                .collect(),
        );
        if let Some(page) = current_path
            .or(current_name)
            .or(original)
            .and_then(|id| project.page(id).ok())
        {
            *url = Some(page.path.clone());
        }
    }
    fn draft(element: &mut ElementDraft, project: &Project, scope: &RequestScope) {
        resolve(&mut element.url, project, scope);
        for child in &mut element.children {
            draft(child, project, scope);
        }
    }
    match operation {
        ElementOperation::ReplaceChildren { children } => {
            for child in children {
                draft(child, project, scope);
            }
        }
        ElementOperation::Insert { element, .. }
        | ElementOperation::InsertInBoundary { element, .. } => draft(element, project, scope),
        ElementOperation::Update { patches } => {
            for patch in patches {
                resolve(&mut patch.url, project, scope);
            }
        }
        _ => {}
    }
}

pub(crate) fn apply_request(
    project: &mut Project,
    original: &Project,
    page_id: Option<Uuid>,
    request: &RequestOutcome,
    candidate: &GenerationCandidate,
    generated: &BTreeMap<String, Uuid>,
) -> GenerationResult<()> {
    if !matches!(request.status, RequestStatus::Implemented) {
        return Ok(());
    }
    let pending = pending_for(original, request).cloned();
    let untouched = pending
        .as_ref()
        .map(|pending| untouched_boundaries(original, pending, request))
        .unwrap_or_default();
    let anchor_page = page_id.or_else(|| {
        request
            .element_id
            .and_then(|id| project.element(id).map(|(page, _)| page.id))
    });
    let scope = scope_for(original, pending.as_ref(), anchor_page);
    let operations: Vec<_> = request
        .operations
        .iter()
        .filter(|operation| !matches!(operation, ElementOperation::SetPage { .. }))
        .cloned()
        .collect();
    let touched = apply_operations(
        project,
        &scope,
        request.element_id,
        &operations,
        candidate,
        generated,
    )?;
    if let Some(pending) = &pending {
        let outcome = if request.explanation.trim().is_empty() {
            candidate.summary.clone()
        } else {
            request.explanation.clone()
        };
        let outcome = if untouched.is_empty() {
            outcome
        } else {
            format!(
                "{} {outcome}",
                boundary_coverage_message(project, pending, &untouched)
            )
        };
        record_request_history(project, &touched, pending, &outcome, candidate.job_id);
        project.requests.retain(|item| item.id != pending.id);
        if !untouched.is_empty() && pending.boundary_retry_order.is_empty() {
            let mut remaining = pending.clone();
            remaining.boundary_retry_order = pending.boundary_order();
            remaining.targets.retain(|target| {
                matches!(target,
                crate::model::RequestTarget::Boundary { page, .. } if untouched.contains(page))
            });
            remaining.area = None;
            project.requests.push(remaining);
        }
    }
    Ok(())
}

pub(crate) fn apply_pointer_classifications(
    project: &mut Project,
    classifications: &[PointerClassification],
) -> Result<()> {
    for classification in classifications {
        let pointer = project
            .pointers
            .iter_mut()
            .find(|pointer| pointer.id == classification.pointer_id)
            .ok_or_else(|| Error("This pointer no longer exists.".into()))?;
        if !crate::pointers::pointer_needs_classifying(pointer) {
            continue;
        }
        ensure(
            pointer.comment == classification.comment,
            "A pointer comment changed before this result was applied.",
        )?;
        pointer.play = classification.action.play_action();
        pointer.play_comment = classification.comment.clone();
    }
    Ok(())
}

pub fn apply_generation_output(
    project: &Project,
    snapshot: &RequirementsSnapshot,
    candidate: &GenerationCandidate,
    accepted_decision_indices: &[usize],
    generated_pictures: &BTreeMap<String, String>,
) -> Result<Project> {
    let mut candidate = candidate.clone();
    candidate.validate_reply_bounds()?;
    candidate.normalize(project, &mut Vec::new())?;
    candidate.validate(snapshot, project)?;
    let candidate = &candidate;
    let mut next = project.clone();
    next.store_snapshot_pictures(snapshot)?;
    next.revision = next
        .revision
        .checked_add(1)
        .ok_or_else(|| Error("Project revision limit reached.".into()))?;
    ensure(
        !next.applied_job_ids.contains(&candidate.job_id),
        "This generation job has already been applied.",
    )?;
    let mut generated = BTreeMap::new();
    for image in &candidate.images {
        let Some(uri) = generated_pictures.get(&image.key.to_lowercase()) else {
            continue;
        };
        let (picture, data) = crate::project_assets::store_picture_data(uri)?;
        next.pictures.insert(picture, data);
        generated.insert(image.key.to_lowercase(), picture);
    }
    apply_page_operations(&mut next, project, candidate)?;
    for request in &candidate.requests {
        if request.status != RequestStatus::Implemented {
            continue;
        }
        let page_id = request
            .request_id
            .and_then(|id| next.requests.iter().find(|pending| pending.id == id))
            .and_then(|pending| pending.targets.iter().find_map(|target| target.page()))
            .or_else(|| {
                request
                    .element_id
                    .and_then(|id| next.element(id).map(|(page, _)| page.id))
            });
        apply_request(&mut next, project, page_id, request, candidate, &generated)?;
    }
    apply_pointer_classifications(&mut next, &candidate.pointer_classifications)?;
    for index in accepted_decision_indices {
        let proposal = candidate
            .decision_proposals
            .get(*index)
            .ok_or_else(|| Error("An accepted decision is not in this result.".into()))?;
        if let Some(existing) = next.decisions.iter_mut().find(|decision| {
            decision.scope == proposal.scope
                && decision.topic.eq_ignore_ascii_case(proposal.topic.trim())
        }) {
            existing.value = proposal.value.trim().into();
            existing.accepted_at_revision = next.revision;
        } else {
            next.decisions.push(crate::model::Decision {
                id: Uuid::new_v4(),
                topic: proposal.topic.trim().into(),
                value: proposal.value.trim().into(),
                scope: proposal.scope.clone(),
                protected: false,
                accepted_at_revision: next.revision,
            });
        }
    }
    next.applied_job_ids.push(candidate.job_id);
    if let Some(dossier) = &mut next.latest_generation
        && dossier.job_id == candidate.job_id
    {
        dossier.application_status = crate::dossier::GenerationApplicationStatus::Applied;
        dossier.applied_at_revision = Some(next.revision);
        dossier.accepted_decision_indices = accepted_decision_indices.to_vec();
    }
    let mut used = crate::element_edit::used_default_names(&next);
    for page in &mut next.pages {
        for layout in &mut page.sizes {
            if let Some(roots)=layout.legacy_model_mut() {
                crate::element_edit::assign_default_names(roots, &mut used);
            }
        }
    }
    if !snapshot.licensed_images.is_empty() {
        next.prune_unreferenced_pictures();
    }
    if !next.document_layer_notes.is_empty() {
        next.prune_document_layer_notes();
    }
    next.validate()?;
    crate::text_layout::sync_layout_fit_rects(project, &mut next);
    next.validate()?;
    Ok(next)
}

impl Project {
    pub fn compatible_decision_proposals(
        &self,
        snapshot: &RequirementsSnapshot,
        candidate: &GenerationCandidate,
    ) -> Result<Vec<usize>> {
        candidate.validate(snapshot, self)?;
        let mut selected: Vec<usize> = Vec::new();
        for (index, proposal) in candidate.decision_proposals.iter().enumerate() {
            let compatible = |topic: &str, value: &str, scope: &Scope| {
                !same_topic(topic, &proposal.topic)
                    || !self.scopes_overlap(scope, &proposal.scope)
                    || value.trim() == proposal.value.trim()
            };
            if self
                .decisions
                .iter()
                .all(|existing| compatible(&existing.topic, &existing.value, &existing.scope))
                && selected.iter().all(|other| {
                    let other = &candidate.decision_proposals[*other];
                    compatible(&other.topic, &other.value, &other.scope)
                })
            {
                selected.push(index);
            }
        }
        Ok(selected)
    }

    fn scopes_overlap(&self, first: &Scope, second: &Scope) -> bool {
        match (first, second) {
            (Scope::Project, _) | (_, Scope::Project) => true,
            (Scope::Page(first), Scope::Page(second))
            | (Scope::Element(first), Scope::Element(second)) => first == second,
            (Scope::Page(page), Scope::Element(element))
            | (Scope::Element(element), Scope::Page(page)) => self
                .element(*element)
                .is_some_and(|(owner, _)| owner.id == *page),
        }
    }
}

fn same_topic(first: &str, second: &str) -> bool {
    first.trim().to_lowercase() == second.trim().to_lowercase()
}

#[cfg(test)]
mod document_scope_tests {
    use super::*;
    use crate::{Appearance, GenerationMode, PageCode, PendingRequest, Rect, RequestTarget, Viewport};

    #[test]
    fn adding_below_a_document_page_updates_its_rendered_height_not_other_layouts() {
        let mut project=Project::new("Grow document".into(),Viewport { width:900,height:650 },Appearance::Light).unwrap();
        project.generation_mode=GenerationMode::Page;
        let page=project.home_page_id;
        let size=project.pages[0].base_size_id();
        let mut other=project.pages[0].sizes[0].clone();
        other.id=Uuid::new_v4();
        other.width=390;
        project.pages[0].sizes.push(other);
        project=crate::prepare_document_projects(&project).unwrap();
        let untouched=project.pages[0].sizes[1].clone();
        let request=PendingRequest {
            id:Uuid::new_v4(),text:"Add footer".into(),attachments:vec![],
            targets:vec![RequestTarget::Boundary { page,size:Some(size) }],
            area:None,requested_at:"test".into(),boundary_retry_order:vec![],
        };
        let scope=scope_for(&project,Some(&request),Some(page));
        let element:ElementDraft=serde_json::from_value(serde_json::json!({
            "kind":"text","rect":{"x":35,"y":630,"width":210,"height":80},"text":"Visible footer"
        })).unwrap();
        apply_operations_with_sources(
            &mut project,&scope,None,&[ElementOperation::InsertInBoundary {
                page_id:page,size_id:Some(size),behind:None,element:Box::new(element),
            }],
            OperationImages { requests:&[],generated:&BTreeMap::new() },&mut vec![],
        ).unwrap();
        let layout=&project.pages[0].sizes[0];
        let code=layout.document_source().unwrap();
        assert_eq!(layout.height,710);
        assert!(code.css.contains("height:calc(710 * var(--desegnos-unit))"),"{}",code.css);
        assert!(code.html.contains("Visible footer"));
        assert_eq!(project.pages[0].sizes[1],untouched);
    }

    #[test]
    fn generation_in_legacy_authored_boundary_inserts_visible_source() {
        let mut project=Project::new("Old authored layout".into(),Viewport {
            width:900,height:650,
        },Appearance::Light).unwrap();
        project.generation_mode=GenerationMode::Page;
        let page=project.home_page_id;
        let size=project.pages[0].base_size_id();
        let prior=crate::empty_element(ElementKind::Box,Rect { x:30.,y:40.,width:150.,height:90. });
        let id=prior.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(prior);
        project.pages[0].sizes[0].replace_file_code(Some(PageCode {
            html:format!(r#"<main><section data-d="{id}" id="keep">Existing authored art</section></main>"#),
            css:"#keep{color:navy}".into(),
            js:"document.querySelector('#keep').onclick=()=>document.title='Keep'".into(),
        }.into()));
        let css=project.pages[0].sizes[0].code().unwrap().css.clone();
        let js=project.pages[0].sizes[0].code().unwrap().js.clone();
        let request=PendingRequest {
            id:Uuid::new_v4(),text:"Add one card".into(),attachments:vec![],
            targets:vec![RequestTarget::Boundary { page,size:Some(size) }],
            area:None,requested_at:"test".into(),boundary_retry_order:vec![],
        };
        let scope=scope_for(&project,Some(&request),Some(page));
        let element:ElementDraft=serde_json::from_value(serde_json::json!({
            "kind":"text","rect":{"x":205,"y":60,"width":180,"height":70},"text":"Rendered new copy"
        })).unwrap();
        let touched=apply_operations_with_sources(
            &mut project,&scope,None,&[ElementOperation::InsertInBoundary {
                page_id:page,size_id:Some(size),behind:None,element:Box::new(element),
            }],
            OperationImages { requests:&[],generated:&BTreeMap::new() },&mut vec![],
        ).unwrap();
        assert_eq!(touched.len(),1);
        let code=project.pages[0].sizes[0].code().unwrap();
        assert!(code.html.contains("Existing authored art") && code.html.contains("Rendered new copy"));
        assert_eq!(code.css.matches(&css).count(),1,"{}",code.css);
        assert_eq!(code.js,js);
        assert!(!code.html.contains("data-desegnos-model"));
        assert!(code.layer_index().unwrap().get(*touched.first().unwrap()).is_some());
        let child:ElementDraft=serde_json::from_value(serde_json::json!({
            "kind":"text","rect":{"x":9,"y":12,"width":112,"height":38},"text":"Visible nested copy"
        })).unwrap();
        let touched=apply_operations_with_sources(
            &mut project,&scope,Some(id),&[ElementOperation::Insert {
                parent_id:id,index:None,element:Box::new(child),
            }],
            OperationImages { requests:&[],generated:&BTreeMap::new() },&mut vec![],
        ).unwrap();
        let code=project.pages[0].sizes[0].code().unwrap();
        assert!(code.html.contains("Visible nested copy"));
        let index=code.layer_index().unwrap();
        assert_eq!(index.get(*touched.first().unwrap()).unwrap().parent,Some(id));
        assert_eq!(code.js,js);
    }

    #[test]
    fn document_generation_changes_only_its_owned_subtree_and_never_restores_model_artwork() {
        let mut project = Project::new("Scoped source".into(), Viewport { width: 900, height: 600 }, Appearance::Light).unwrap();
        project.generation_mode = GenerationMode::Element;
        let [root, child, sibling, phone_root] = std::array::from_fn(|_| Uuid::new_v4());
        let page = project.pages[0].id;
        let size = project.pages[0].base_size_id();
        let source = |html| PageCode { html, css: ".base{color:#274899}".into(), js: String::new() };
        project.pages[0].sizes[0].replace_file_code(Some(source(format!(
            r#"<main><section data-d="{root}"><button class="base" data-d="{child}">Edit me</button></section><p data-d="{sibling}">Keep desktop</p></main>"#
        )).into()));
        let mut phone = project.pages[0].sizes[0].clone();
        phone.id = Uuid::new_v4();
        phone.width = 390;
        phone.label = "Phone".into();
        phone.replace_file_code(Some(source(format!(r#"<main><p data-d="{phone_root}">Keep phone</p></main>"#)).into()));
        let unchanged = phone.clone();
        project.pages[0].sizes.push(phone);
        let request = PendingRequest {
            id: Uuid::new_v4(), text: "Change the button".into(), attachments: vec![],
            targets: vec![RequestTarget::Element { page, size: Some(size), id: root }],
            area: None, requested_at: "test".into(), boundary_retry_order: vec![],
        };
        let scope = scope_for(&project, Some(&request), Some(page));
        assert_eq!(scope.allowed, BTreeSet::from([root, child]));
        let update = |id, size_id, rect| ElementOperation::Update { patches: vec![
            serde_json::from_value(serde_json::json!({
                "elementId": id, "sizeId": size_id, "text": "Updated title", "rect": rect,
            })).unwrap(),
        ] };
        let run = |project: &mut Project, operation| apply_operations_with_sources(
            project, &scope, Some(root), &[operation],
            OperationImages { requests: &[], generated: &BTreeMap::new() }, &mut vec![],
        );
        for impossible in [
            update(sibling, Some(size), None::<Rect>),
            update(phone_root, Some(unchanged.id), None),
            update(child, Some(unchanged.id), None),
            update(child, Some(size), Some(Rect { x: 10., y: 14., width: 50., height: 50. })),
        ] {
            let before = project.clone();
            assert!(run(&mut project, impossible).is_err());
            assert_eq!(project, before);
        }
        let touched = run(&mut project, update(child, Some(size), None)).unwrap();
        assert!(touched.contains(&child));
        let result = project.page(page).unwrap().size(size).unwrap().document_source().unwrap();
        assert!(result.html.contains("Updated title") && result.html.contains("Keep desktop"));
        assert_eq!(project.page(page).unwrap().size(unchanged.id).unwrap(), &unchanged);
        assert!(project.has_only_document_layouts());
        record_request_history(&mut project, &touched, &request, "Updated", Uuid::new_v4());
        assert_eq!(project.document_layer_notes[&size][&child].requests[0].prompt, request.text);
        run(&mut project, ElementOperation::Remove { element_id: child }).unwrap();
        assert!(project.has_only_document_layouts());
        let result = project.page(page).unwrap().size(size).unwrap().document_source().unwrap();
        assert!(result.layer_index().unwrap().get(child).is_none());
        assert!(result.html.contains("Keep desktop"));
    }
}
