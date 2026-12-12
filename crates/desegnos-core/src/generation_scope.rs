use crate::model::Project;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
pub(crate) struct RequestScope {
    pub(crate) original_routes: Vec<(Uuid, String, String)>,
    pub(crate) request_text: String,
    pub(crate) behaviour_page: Option<Uuid>,
    pub(crate) allowed: BTreeSet<Uuid>,
    pub(crate) boundary_pages: BTreeSet<Uuid>,
    pub(crate) root_target_pages: BTreeSet<Uuid>,
    pub(crate) target_sizes: BTreeMap<Uuid, BTreeSet<Uuid>>,
    pub(crate) area: Option<crate::model::RequestArea>,
}

pub(crate) fn scope_for(
    project: &Project,
    request: Option<&crate::model::PendingRequest>,
    anchor_page: Option<Uuid>,
) -> RequestScope {
    let mut allowed = BTreeSet::new();
    let mut boundary_pages = BTreeSet::new();
    let mut root_target_pages = BTreeSet::new();
    let mut target_sizes = BTreeMap::<Uuid, BTreeSet<Uuid>>::new();
    if let Some(request) = request {
        for target in &request.targets {
            match target {
                crate::model::RequestTarget::Element { page, size, id } => {
                    let size = (*size).or_else(|| project.element_with_size(*id).map(|(_, layout, _)| layout.id));
                    if let Some(size) = size {
                        target_sizes.entry(*page).or_default().insert(size);
                    }
                    let (elements, pages) = project.editable_element_ids(*page, *id);
                    allowed.extend(elements);
                    boundary_pages.extend(pages);
                    if project
                        .pages
                        .iter()
                        .find(|item| item.id == *page)
                        .is_some_and(|item| {
                            let roots = if project.schema_version < 15 { Some(&item.elements) }
                                else { size.and_then(|id| item.size(id)).map(|layout| &layout.elements) };
                            roots.is_some_and(|roots| roots.iter().any(|el| el.id == *id))
                        })
                    {
                        root_target_pages.insert(*page);
                    }
                }
                crate::model::RequestTarget::Boundary { page, size } => {
                    boundary_pages.insert(*page);
                    if let Some(page) = project.pages.iter().find(|item| item.id == *page) {
                        let size = size.unwrap_or_else(|| page.base_size_id());
                        target_sizes.entry(page.id).or_default().insert(size);
                        let roots = if project.schema_version < 15 { Some(&page.elements) }
                            else { page.size(size).map(|layout| &layout.elements) };
                        for element in roots.into_iter().flatten() {
                            allowed.extend(project.element_subtree_ids(element.id));
                            let (_, pages) = project.editable_element_ids(page.id, element.id);
                            boundary_pages.extend(pages);
                        }
                    }
                }
                crate::model::RequestTarget::Pointer { id } => {
                    if let Some(pointer) = project
                        .pointers
                        .iter()
                        .find(|pointer| pointer.id == *id)
                        .filter(|pointer| crate::pointers::pointer_grants_change(pointer))
                    {
                        match &pointer.to {
                            crate::model::PointerTarget::Element {
                                page_id,
                                element_id,
                                size_id,
                            } => {
                                allowed.extend(project.element_subtree_ids(*element_id));
                                if let Some(id) = (*size_id).or_else(|| project.element_with_size(*element_id).map(|(_, size, _)| size.id)) {
                                    target_sizes.entry(*page_id).or_default().insert(id);
                                }
                                let (_, pages) =
                                    project.editable_element_ids(*page_id, *element_id);
                                boundary_pages.extend(pages);
                            }
                            crate::model::PointerTarget::Boundary { page_id, size_id } => {
                                boundary_pages.insert(*page_id);
                                if let Some(id) = (*size_id).or_else(|| project.page(*page_id).ok().map(|page| page.base_size_id())) {
                                    target_sizes.entry(*page_id).or_default().insert(id);
                                }
                            }
                            crate::model::PointerTarget::Reference { .. }
                            | crate::model::PointerTarget::Url { .. } => {}
                        }
                    }
                }
                crate::model::RequestTarget::Reference { .. } => {}
            }
        }
    } else if let Some(page_id) = anchor_page {
        boundary_pages.insert(page_id);
    }
    let mut request_pages = BTreeSet::new();
    if let Some(request) = request {
        request_pages.extend(request.targets.iter().filter_map(|target| target.page()));
        request_pages.extend(request.area.as_ref().and_then(|area| area.page));
        if let Some(area) = request.area.as_ref() && let Some(page) = area.page {
            if let Some(size) = area.size.or_else(|| project.page(page).ok().map(|page| page.base_size_id())) {
                target_sizes.entry(page).or_default().insert(size);
            }
        }
    } else {
        request_pages.extend(anchor_page);
    }
    RequestScope {
        original_routes: project
            .pages
            .iter()
            .map(|page| (page.id, page.name.clone(), page.path.clone()))
            .collect(),
        request_text: request
            .map(|request| request.text.clone())
            .unwrap_or_default(),
        behaviour_page: if request_pages.len() == 1 {
            request_pages.first().copied()
        } else {
            None
        },
        allowed,
        boundary_pages,
        root_target_pages,
        target_sizes,
        area: request.and_then(|request| request.area.clone()),
    }
}

fn shape_contains(shape: &crate::model::RequestShape, point: crate::model::RequestPoint) -> bool {
    match shape {
        crate::model::RequestShape::Rect { rect } => {
            point.x >= rect.x
                && point.x <= rect.x + rect.width
                && point.y >= rect.y
                && point.y <= rect.y + rect.height
        }
        crate::model::RequestShape::Ellipse { rect } => {
            let rx = rect.width / 2.0;
            let ry = rect.height / 2.0;
            if rx <= 0.0 || ry <= 0.0 {
                return false;
            }
            let dx = (point.x - (rect.x + rx)) / rx;
            let dy = (point.y - (rect.y + ry)) / ry;
            dx * dx + dy * dy <= 1.0
        }
        crate::model::RequestShape::Polygon { points }
        | crate::model::RequestShape::Freehand { points } => {
            let mut inside = false;
            let mut previous = points.last().expect("a shape has points");
            for current in points {
                let on_edge = point_segment_distance(point, previous, current) <= 0.5;
                if on_edge {
                    return true;
                }
                if (current.y > point.y) != (previous.y > point.y) {
                    let x = (previous.x - current.x) * (point.y - current.y)
                        / (previous.y - current.y)
                        + current.x;
                    if point.x < x {
                        inside = !inside;
                    }
                }
                previous = current;
            }
            inside
        }
    }
}

fn point_segment_distance(
    point: crate::model::RequestPoint,
    start: &crate::model::RequestPoint,
    end: &crate::model::RequestPoint,
) -> f64 {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let length = dx * dx + dy * dy;
    if length == 0.0 {
        return ((point.x - start.x).powi(2) + (point.y - start.y).powi(2)).sqrt();
    }
    let t = (((point.x - start.x) * dx + (point.y - start.y) * dy) / length).clamp(0.0, 1.0);
    ((point.x - (start.x + t * dx)).powi(2) + (point.y - (start.y + t * dy)).powi(2)).sqrt()
}

pub(crate) fn area_allows(area: &crate::model::RequestArea, rect: &crate::model::Rect) -> bool {
    let corners = [
        (rect.x, rect.y),
        (rect.x + rect.width, rect.y),
        (rect.x + rect.width, rect.y + rect.height),
        (rect.x, rect.y + rect.height),
        (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0),
    ];
    corners
        .iter()
        .all(|(x, y)| shape_contains(&area.shape, crate::model::RequestPoint { x: *x, y: *y }))
}
