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

/// Only include document hooks from the explicitly owning layout.
fn include_document_layers(layout: &crate::PageSize, allowed: &mut BTreeSet<Uuid>) {
    if let Some(index) = layout.document_source().and_then(|code| code.layer_index().ok()) {
        allowed.extend(index.document_order().iter().copied());
    }
}

pub(crate) fn scope_for(
    project: &Project,
    request: Option<&crate::model::PendingRequest>,
    anchor_page: Option<Uuid>,
) -> RequestScope {
    let mode = project.generation_mode;
    let mut allowed = BTreeSet::new();
    let mut boundary_pages = BTreeSet::new();
    let mut root_target_pages = BTreeSet::new();
    let mut target_sizes = BTreeMap::<Uuid, BTreeSet<Uuid>>::new();
    if mode == crate::model::GenerationMode::Global {
        for page in &project.pages {
            boundary_pages.insert(page.id);
            root_target_pages.insert(page.id);
            for layout in &page.sizes {
                target_sizes.entry(page.id).or_default().insert(layout.id);
                include_document_layers(layout, &mut allowed);
                for element in layout.elements() {
                    allowed.extend(project.element_subtree_ids(element.id));
                }
            }
        }
    } else if let Some(request) = request {
        for target in &request.targets {
            match target {
                crate::model::RequestTarget::Element { page, size, id } => {
                    let size = (*size).or_else(|| project.layout_owner(*id)
                        .and_then(|(owner, size)| (owner == *page).then_some(size)));
                    if let Some(size) = size {
                        target_sizes.entry(*page).or_default().insert(size);
                    }
                    if mode == crate::model::GenerationMode::Element {
                        if let Some(size) = size {
                            allowed.extend(project.element_subtree_ids_in_layout(*page, size, *id));
                        }
                    } else {
                        let (elements, pages) = project.editable_element_ids(*page, *id);
                        allowed.extend(elements);
                        boundary_pages.extend(pages);
                    }
                    if project
                        .pages
                        .iter()
                        .find(|item| item.id == *page)
                        .is_some_and(|item| {
                            size.and_then(|id| item.size(id))
                                .is_some_and(|layout| layout.elements().iter().any(|el| el.id == *id))
                        })
                    {
                        root_target_pages.insert(*page);
                    }
                }
                crate::model::RequestTarget::Boundary { page, size } => {
                    if mode != crate::model::GenerationMode::Element {
                        boundary_pages.insert(*page);
                        if let Some(page) = project.pages.iter().find(|item| item.id == *page) {
                            let size = size.unwrap_or_else(|| page.base_size_id());
                            target_sizes.entry(page.id).or_default().insert(size);
                            for element in page.size(size).into_iter().flat_map(|layout| layout.elements()) {
                                allowed.extend(project.element_subtree_ids(element.id));
                                let (_, pages) = project.editable_element_ids(page.id, element.id);
                                boundary_pages.extend(pages);
                            }
                        }
                    }
                }
                crate::model::RequestTarget::Pointer { id } => {
                    if mode != crate::model::GenerationMode::Element
                        && let Some(pointer) = project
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
                                if let Some(id) = (*size_id).or_else(|| project.layout_owner(*element_id)
                                    .and_then(|(owner, size)| (owner == *page_id).then_some(size))) {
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
        if mode == crate::model::GenerationMode::Page {
            for (page_id, sizes) in &target_sizes {
                boundary_pages.insert(*page_id);
                if let Ok(page) = project.page(*page_id) {
                    for size_id in sizes {
                        if let Some(layout) = page.size(*size_id) {
                            include_document_layers(layout, &mut allowed);
                            for element in layout.elements() {
                                allowed.extend(project.element_subtree_ids(element.id));
                            }
                        }
                    }
                }
            }
        }
    } else if let Some(page_id) = anchor_page {
        if mode != crate::model::GenerationMode::Element {
            boundary_pages.insert(page_id);
            if let Ok(page) = project.page(page_id) {
                let size = page.base_size_id();
                target_sizes.entry(page_id).or_default().insert(size);
                if let Some(layout) = page.size(size) {
                    include_document_layers(layout, &mut allowed);
                }
                for element in page.size(size).into_iter().flat_map(|layout| layout.elements()) {
                    allowed.extend(project.element_subtree_ids(element.id));
                }
            }
        }
    }
    let mut request_pages = BTreeSet::new();
    if let Some(request) = request {
        request_pages.extend(request.targets.iter().filter_map(|target| target.page()));
        request_pages.extend(request.area.as_ref().and_then(|area| area.page));
        if mode != crate::model::GenerationMode::Element
            && let Some(area) = request.area.as_ref()
            && let Some(page) = area.page
            && let Some(size) = area.size.or_else(|| {
                project.page(page).ok().map(|page| page.base_size_id())
            })
        {
            target_sizes.entry(page).or_default().insert(size);
            if mode == crate::model::GenerationMode::Page {
                boundary_pages.insert(page);
                if let Ok(p) = project.page(page)
                    && let Some(layout) = p.size(size)
                {
                    include_document_layers(layout, &mut allowed);
                    for element in layout.elements() {
                        allowed.extend(project.element_subtree_ids(element.id));
                    }
                }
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
        // Drawn areas guide placement in the prompt; scope enforcement is controlled
        // by Global / Page / Element rather than blocking movement outside the drawn rect.
        area: None,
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

fn css_top_level_blocks(css: &str) -> Vec<(String, String)> {
    let mut blocks = Vec::new();
    let bytes = css.as_bytes();
    let mut i = 0;
    let mut start = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'{' {
            let header = css[start..i].trim().to_owned();
            let mut depth = 1usize;
            let body_start = i;
            i += 1;
            while i < bytes.len() && depth > 0 {
                match bytes[i] {
                    b'{' => depth += 1,
                    b'}' => depth -= 1,
                    b'"' | b'\'' => {
                        let q = bytes[i];
                        i += 1;
                        while i < bytes.len() && bytes[i] != q {
                            if bytes[i] == b'\\' {
                                i += 1;
                            }
                            i += 1;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            let full = css[body_start..i].trim().to_owned();
            if !header.is_empty() {
                blocks.push((header, full));
            }
            start = i;
            continue;
        }
        i += 1;
    }
    blocks
}

fn selector_contains_class(selector: &str, class: &str) -> bool {
    let needle = format!(".{class}");
    let bytes = selector.as_bytes();
    let mut pos = 0;
    while let Some(found) = selector[pos..].find(&needle) {
        let end = pos + found + needle.len();
        let next_ok = bytes
            .get(end)
            .is_none_or(|b| !(b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_'));
        if next_ok {
            return true;
        }
        pos += found + 1;
    }
    false
}

/// Enforce Element Request scope on HTML, CSS, and JS patches: reject edits that
/// modify, remove, or insert unrelated elements or modify rules/scripts for them.
pub fn validate_element_scope_code_patch(
    before: &crate::PageCode,
    after: &crate::PageCode,
    allowed: &BTreeSet<Uuid>,
) -> std::result::Result<(), String> {
    let before_doc = dom_query::Document::from(before.html.as_str());
    let mut allowed_classes: BTreeSet<String> = BTreeSet::new();
    let mut unrelated_classes: BTreeSet<String> = BTreeSet::new();
    let mut unrelated_ids: BTreeSet<String> = BTreeSet::new();
    let mut allowed_id_strings: BTreeSet<String> = BTreeSet::new();
    for id in allowed {
        allowed_id_strings.insert(id.to_string());
    }

    let node_id = |node: &dom_query::Selection| -> Option<Uuid> {
        node.attr("data-d")
            .or_else(|| node.attr("data-desegnos-id"))
            .and_then(|v| Uuid::parse_str(v.trim()).ok())
    };
    let node_classes = |node: &dom_query::Selection| -> Vec<String> {
        node.attr("class")
            .map(|c| c.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default()
    };

    let mut before_unrelated_html: BTreeMap<Uuid, String> = BTreeMap::new();
    for node in before_doc.select("[data-d],[data-desegnos-id]").iter() {
        let Some(id) = node_id(&node) else { continue };
        let has_allowed_descendant = node
            .select("[data-d],[data-desegnos-id]")
            .iter()
            .skip(1)
            .any(|child| node_id(&child).is_some_and(|cid| allowed.contains(&cid)));
        if allowed.contains(&id) {
            for cls in node_classes(&node) {
                allowed_classes.insert(cls);
            }
        } else {
            unrelated_ids.insert(id.to_string());
            for cls in node_classes(&node) {
                unrelated_classes.insert(cls);
            }
            if !has_allowed_descendant {
                before_unrelated_html.insert(id, node.html().to_string());
            }
        }
    }
    for cls in &allowed_classes {
        unrelated_classes.remove(cls);
    }

    if after.html != before.html {
        let after_doc = dom_query::Document::from(after.html.as_str());
        for (id, expected_html) in &before_unrelated_html {
            let selector = format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#);
            let found = after_doc.select(&selector);
            if found.length() == 0 || found.first().html().as_ref() != expected_html.as_str() {
                return Err("Element Request cannot modify or remove unrelated HTML elements.".into());
            }
        }
        for node in after_doc.select("[data-d],[data-desegnos-id]").iter() {
            let Some(id) = node_id(&node) else { continue };
            if allowed.contains(&id) || before_unrelated_html.contains_key(&id) {
                continue;
            }
            let existed_before = before_doc
                .select(&format!(r#"[data-d="{id}"],[data-desegnos-id="{id}"]"#))
                .length()
                > 0;
            if existed_before {
                continue;
            }
            let mut inside_allowed = false;
            let mut cur = node.parent();
            while cur.length() > 0 {
                if node_id(&cur).is_some_and(|pid| allowed.contains(&pid)) {
                    inside_allowed = true;
                    break;
                }
                cur = cur.parent();
            }
            if !inside_allowed {
                return Err("Element Request cannot insert new HTML elements outside the targeted element.".into());
            }
        }
    }

    if after.css != before.css {
        let before_blocks = css_top_level_blocks(&before.css);
        let after_blocks = css_top_level_blocks(&after.css);
        let before_set: BTreeSet<(String, String)> = before_blocks.iter().cloned().collect();
        let after_set: BTreeSet<(String, String)> = after_blocks.iter().cloned().collect();
        for (header, _) in before_set.symmetric_difference(&after_set) {
            let trimmed = header.trim();
            if trimmed.starts_with("@keyframes") {
                continue;
            }
            if unrelated_ids.iter().any(|uid| trimmed.contains(uid))
                || unrelated_classes.iter().any(|cls| selector_contains_class(trimmed, cls))
            {
                return Err("Element Request cannot modify CSS rules for unrelated elements.".into());
            }
            let targets_allowed = allowed_id_strings.iter().any(|aid| trimmed.contains(aid))
                || allowed_classes.iter().any(|cls| selector_contains_class(trimmed, cls));
            if !targets_allowed {
                return Err("Element Request CSS changes must target only the selected element.".into());
            }
        }
    }

    if after.js != before.js {
        if unrelated_ids.iter().any(|uid| {
            after.js.contains(uid) && !before.js.contains(uid)
                || before.js.contains(uid) && !after.js.contains(uid)
        }) {
            return Err("Element Request cannot modify scripts for unrelated elements.".into());
        }
        if !allowed_id_strings.iter().any(|aid| after.js.contains(aid)) {
            return Err("Element Request JS changes must target only the selected element.".into());
        }
    }
    Ok(())
}
