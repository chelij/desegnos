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
                    let size = project.resolve_layer_layout(*page, *size, *id).or(*size);
                    if let Some(size) = size {
                        target_sizes.entry(*page).or_default().insert(size);
                    }
                    if mode == crate::model::GenerationMode::Element {
                        if let Some(size) = size {
                            allowed.extend(project.element_subtree_ids_in_layout(*page, size, *id));
                        }
                    } else {
                        let (elements, pages) =
                            project.editable_element_ids_in_layout(*page, size, *id);
                        allowed.extend(elements);
                        boundary_pages.extend(pages);
                    }
                    if project
                        .pages
                        .iter()
                        .find(|item| item.id == *page)
                        .is_some_and(|item| {
                            size.and_then(|sid| item.size(sid)).is_some_and(|layout| {
                                layout.elements().iter().any(|el| el.id == *id)
                                    || layout
                                        .document_source()
                                        .and_then(|code| code.layer_index().ok())
                                        .is_some_and(|idx| idx.roots().contains(id))
                            })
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
                            if let Some(layout) = page.size(size) {
                                include_document_layers(layout, &mut allowed);
                                if let Some(doc_roots) = layout
                                    .document_source()
                                    .and_then(|c| c.layer_index().ok())
                                    .map(|idx| idx.roots().to_vec())
                                {
                                    for root_id in doc_roots {
                                        let (els, pgs) = project.editable_element_ids_in_layout(
                                            page.id,
                                            Some(size),
                                            root_id,
                                        );
                                        allowed.extend(els);
                                        boundary_pages.extend(pgs);
                                    }
                                }
                            }
                            for element in page.size(size).into_iter().flat_map(|layout| layout.elements()) {
                                allowed.extend(project.element_subtree_ids(element.id));
                                let (_, pages) =
                                    project.editable_element_ids_in_layout(page.id, Some(size), element.id);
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
                                let resolved_size = project.resolve_layer_layout(
                                    *page_id,
                                    *size_id,
                                    *element_id,
                                );
                                if let Some(sid) = resolved_size {
                                    allowed.extend(project.element_subtree_ids_in_layout(
                                        *page_id,
                                        sid,
                                        *element_id,
                                    ));
                                    target_sizes.entry(*page_id).or_default().insert(sid);
                                } else {
                                    allowed.extend(project.element_subtree_ids(*element_id));
                                }
                                let (els, pages) = project.editable_element_ids_in_layout(
                                    *page_id,
                                    resolved_size,
                                    *element_id,
                                );
                                allowed.extend(els);
                                boundary_pages.extend(pages);
                            }
                            crate::model::PointerTarget::Boundary { page_id, size_id } => {
                                boundary_pages.insert(*page_id);
                                if let Some(sid) = (*size_id).or_else(|| {
                                    project.page(*page_id).ok().map(|page| page.base_size_id())
                                }) {
                                    target_sizes.entry(*page_id).or_default().insert(sid);
                                    if let Ok(p) = project.page(*page_id)
                                        && let Some(layout) = p.size(sid)
                                    {
                                        include_document_layers(layout, &mut allowed);
                                        for element in layout.elements() {
                                            allowed.extend(project.element_subtree_ids(element.id));
                                        }
                                    }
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

fn collect_leaf_css_rules(
    css: &str,
    scope_prefix: Option<&str>,
    out: &mut Vec<(String, String)>,
) {
    for (header, full_block) in css_top_level_blocks(css) {
        let trimmed = header.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("@keyframes")
            || lower.starts_with("@-webkit-keyframes")
            || lower.starts_with("@font-face")
        {
            continue;
        }
        let inner = full_block
            .strip_prefix('{')
            .and_then(|s| s.strip_suffix('}'))
            .unwrap_or(full_block.as_str());
        if lower.starts_with("@media")
            || lower.starts_with("@container")
            || lower.starts_with("@supports")
            || lower.starts_with("@layer")
        {
            collect_leaf_css_rules(inner, scope_prefix, out);
            continue;
        }
        if lower.starts_with("@scope") {
            let next_scope = match scope_prefix {
                Some(prev) => format!("{prev} {trimmed}"),
                None => trimmed.to_owned(),
            };
            collect_leaf_css_rules(inner, Some(&next_scope), out);
            continue;
        }
        let effective_header = match scope_prefix {
            Some(scope) => format!("{scope} | {trimmed}"),
            None => trimmed.to_owned(),
        };
        out.push((effective_header, full_block));
    }
}

pub fn validate_element_scope_code_patch(
    before: &crate::PageCode,
    after: &crate::PageCode,
    allowed: &BTreeSet<Uuid>,
) -> std::result::Result<(), String> {
    let before_doc = dom_query::Document::from(before.html.as_str());
    let after_doc = dom_query::Document::from(after.html.as_str());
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
    let is_inside_allowed = |node: &dom_query::Selection| -> bool {
        let mut cur = node.clone();
        while cur.length() > 0 {
            if node_id(&cur).is_some_and(|pid| allowed.contains(&pid)) {
                return true;
            }
            cur = cur.parent();
        }
        false
    };

    let mut before_unrelated_html: BTreeMap<Uuid, String> = BTreeMap::new();
    for node in before_doc.select("[data-d],[data-desegnos-id]").iter() {
        let Some(id) = node_id(&node) else { continue };
        let has_allowed_descendant = node
            .select("[data-d],[data-desegnos-id]")
            .iter()
            .skip(1)
            .any(|child| node_id(&child).is_some_and(|cid| allowed.contains(&cid)));
        if allowed.contains(&id) || is_inside_allowed(&node) {
            allowed_id_strings.insert(id.to_string());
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
    for node in before_doc.select("[class]").iter() {
        if node.has_class("desegnos-page") || node.has_class("desegnos-viewport") {
            continue;
        }
        if is_inside_allowed(&node) {
            for cls in node_classes(&node) {
                allowed_classes.insert(cls);
            }
        } else {
            let contains_allowed = node
                .select("[data-d],[data-desegnos-id]")
                .iter()
                .any(|child| node_id(&child).is_some_and(|cid| allowed.contains(&cid)));
            if !contains_allowed {
                for cls in node_classes(&node) {
                    unrelated_classes.insert(cls);
                }
            }
        }
    }

    if after.html != before.html {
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
            if !is_inside_allowed(&node) {
                return Err("Element Request cannot insert new HTML elements outside the targeted element.".into());
            }
            allowed_id_strings.insert(id.to_string());
        }
    }

    for node in after_doc.select("[class]").iter() {
        if is_inside_allowed(&node) {
            for cls in node_classes(&node) {
                allowed_classes.insert(cls);
            }
        }
    }
    // Any class also used by unrelated elements outside the allowed subtree is shared, not exclusive!
    for shared_cls in &unrelated_classes {
        allowed_classes.remove(shared_cls);
    }

    if after.css != before.css {
        let mut before_rules = Vec::new();
        let mut after_rules = Vec::new();
        collect_leaf_css_rules(&before.css, None, &mut before_rules);
        collect_leaf_css_rules(&after.css, None, &mut after_rules);
        let before_set: BTreeSet<(String, String)> = before_rules.into_iter().collect();
        let after_set: BTreeSet<(String, String)> = after_rules.into_iter().collect();
        for (effective_header, _) in before_set.symmetric_difference(&after_set) {
            let (scope_part, selector_part) = effective_header
                .split_once(" | ")
                .map_or(("", effective_header.as_str()), |(sc, sel)| (sc, sel));
            if unrelated_ids
                .iter()
                .any(|uid| scope_part.contains(uid) || selector_part.contains(uid))
            {
                return Err("Element Request cannot modify CSS rules for unrelated elements.".into());
            }
            let scope_anchors_allowed = !scope_part.is_empty()
                && (allowed_id_strings.iter().any(|aid| scope_part.contains(aid))
                    || allowed_classes
                        .iter()
                        .any(|cls| selector_contains_class(scope_part, cls)));
            let branches = crate::css_ast::split_top_level_commas(selector_part);
            let branches = if branches.is_empty() {
                vec![selector_part]
            } else {
                branches
            };
            for branch in branches {
                let branch = branch.trim();
                if branch.is_empty() {
                    continue;
                }
                if unrelated_ids.iter().any(|uid| branch.contains(uid)) {
                    return Err("Element Request cannot modify CSS rules for unrelated elements.".into());
                }
                let branch_targets_exclusive_allowed = scope_anchors_allowed
                    || allowed_id_strings.iter().any(|aid| branch.contains(aid))
                    || allowed_classes
                        .iter()
                        .any(|cls| selector_contains_class(branch, cls));
                if !branch_targets_exclusive_allowed {
                    if unrelated_classes
                        .iter()
                        .any(|cls| selector_contains_class(branch, cls))
                    {
                        return Err("Element Request cannot modify shared CSS class rules used by unrelated elements. Scope the rule to the selected element or add a dedicated class.".into());
                    }
                    return Err("Element Request CSS changes must target only the selected element.".into());
                }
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

#[cfg(test)]
mod wave2_tests {
    use super::*;
    use crate::{
        Appearance, BoundaryKind, GenerationMode, PageCode, PageSize, PendingRequest, Pointer,
        PointerKind, PointerSource, PointerTarget, Project, RequestTarget, Viewport,
    };

    #[test]
    fn des383_element_scope_allows_new_children_and_media_but_blocks_shared_class_leak() {
        let card1 = Uuid::from_u128(0x3830_0001);
        let card2 = Uuid::from_u128(0x3830_0002);
        let badge_new = Uuid::from_u128(0x3830_0003);
        let before = PageCode {
            html: format!(
                r#"<main class="desegnos-page"><div data-d="{card1}" class="card"><h3>Pro</h3></div><div data-d="{card2}" class="card"><h3>Starter</h3></div></main>"#
            ),
            css: ".card { padding: 24px; background: #fff; }\n".into(),
            js: String::new(),
        };
        let allowed = BTreeSet::from([card1]);

        // 1. Mutating shared `.card` rule must be blocked so sibling card2 does not turn red
        let shared_leak = PageCode {
            html: before.html.clone(),
            css: ".card { padding: 24px; background: #fee2e2; }\n".into(),
            js: String::new(),
        };
        let err = validate_element_scope_code_patch(&before, &shared_leak, &allowed)
            .expect_err("mutating shared .card class must fail closed");
        assert!(err.contains("shared CSS class"), "unexpected err: {err}");

        // 2. Adding a dedicated `.card-featured` class, a new child `[data-d]` + `.pro-badge`, and `@media` must succeed!
        let valid_scoped = PageCode {
            html: format!(
                r#"<main class="desegnos-page"><div data-d="{card1}" class="card card-featured"><span data-d="{badge_new}" class="pro-badge">Popular</span><h3>Pro</h3></div><div data-d="{card2}" class="card"><h3>Starter</h3></div></main>"#
            ),
            css: format!(
                ".card {{ padding: 24px; background: #fff; }}\n.card-featured {{ background: #eff6ff; }}\n.pro-badge {{ font-size: 12px; }}\n@media (max-width: 768px) {{\n  .pro-badge {{ font-size: 11px; }}\n  [data-d=\"{badge_new}\"] {{ display: inline-flex; }}\n}}\n"
            ),
            js: String::new(),
        };
        validate_element_scope_code_patch(&before, &valid_scoped, &allowed)
            .expect("new child class, new child data-d, and @media must pass element scope");

        // 3. touched_element_ids_between must include newly stamped child badge_new for sidebar normalization
        let touched = crate::touched_element_ids_between(&before, &valid_scoped, Some(&allowed));
        assert!(touched.contains(&card1), "root target must be in touched");
        assert!(
            touched.contains(&badge_new),
            "new child inside allowed target must be normalized too"
        );
    }

    #[test]
    fn des399_same_id_responsive_layouts_preserve_pointer_and_request_scope() {
        let mut project = Project::new(
            "ResponsiveScope".into(),
            Viewport { width: 1440, height: 900 },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let _desktop_id = project.pages[0].base_size_id();
        let phone_id = Uuid::from_u128(0x3990_0099);
        let btn_id = Uuid::from_u128(0x3990_0001);
        let drawer_id = Uuid::from_u128(0x3990_0002);
        let drawer_link_id = Uuid::from_u128(0x3990_0003);

        let shared_html = format!(
            r#"<main class="desegnos-page"><button data-d="{btn_id}">Menu</button><aside data-d="{drawer_id}"><a data-d="{drawer_link_id}" href="/about">About</a></aside></main>"#
        );
        project.pages[0].sizes[0].replace_file_code(Some(
            PageCode {
                html: shared_html.clone(),
                css: String::new(),
                js: String::new(),
            }
            .into(),
        ));
        let mut phone = PageSize::new_document(
            phone_id,
            "Phone".into(),
            390,
            844,
            BoundaryKind::Page,
            1600.0,
            0.0,
        );
        phone.replace_file_code(Some(
            PageCode {
                html: shared_html,
                css: String::new(),
                js: String::new(),
            }
            .into(),
        ));
        project.pages[0].sizes.push(phone);
        project.pointers.push(Pointer {
            id: Uuid::from_u128(0x3990_00aa),
            from: PointerSource::Element {
                page_id,
                element_id: btn_id,
                size_id: Some(phone_id),
            },
            to: PointerTarget::Element {
                page_id,
                element_id: drawer_id,
                size_id: Some(phone_id),
            },
            comment: "Toggle mobile drawer".into(),
            kind: PointerKind::Change,
            wiring: None,
            play: None,
            play_comment: String::new(),
        });
        project.generation_mode = GenerationMode::Page;

        assert_eq!(project.element_subtree_ids(drawer_id).len(), 2);
        let (editable, _) = project.editable_element_ids_in_layout(page_id, Some(phone_id), btn_id);
        assert!(editable.contains(&btn_id));
        assert!(editable.contains(&drawer_id));
        assert!(editable.contains(&drawer_link_id));
        assert_eq!(
            project
                .pointers_touching_in_layout(page_id, phone_id, btn_id)
                .len(),
            1
        );
        assert_eq!(project.pointers_touching(page_id, btn_id).len(), 1);

        let boundary_req = PendingRequest {
            id: Uuid::from_u128(0x3990_00bb),
            text: "Polish spacing".into(),
            attachments: Vec::new(),
            targets: vec![RequestTarget::Boundary {
                page: page_id,
                size: Some(phone_id),
            }],
            area: None,
            requested_at: "2027-01-01T00:00:00Z".into(),
            boundary_retry_order: Vec::new(),
        };
        let scope = scope_for(&project, Some(&boundary_req), None);
        assert!(scope.allowed.contains(&btn_id));
        assert!(scope.allowed.contains(&drawer_id));
        assert!(scope.allowed.contains(&drawer_link_id));
        assert_eq!(
            scope.target_sizes.get(&page_id),
            Some(&BTreeSet::from([phone_id]))
        );
    }

    #[test]
    fn des390_authored_clipboard_detects_flow_vs_absolute_positioning() {
        let mut project = Project::new(
            "FlowClipboard".into(),
            Viewport { width: 1440, height: 900 },
            Appearance::Light,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.pages[0].base_size_id();
        let grid_id = Uuid::from_u128(0x3900_0001);
        let card_id = Uuid::from_u128(0x3900_0002);
        let badge_abs_id = Uuid::from_u128(0x3900_0003);
        project.pages[0].sizes[0].replace_file_code(Some(
            PageCode {
                html: format!(
                    r#"<main class="desegnos-page"><div data-d="{grid_id}" class="grid"><div data-d="{card_id}" class="card"><h3>Pro</h3></div></div><div data-d="{badge_abs_id}" class="floating-badge">New</div></main>"#
                ),
                css: r#".grid { display: grid; grid-template-columns: 1fr 1fr; gap: 24px; }
.card { position: relative; padding: 24px; }
.floating-badge { position: absolute; left: 40px; top: 40px; }"#
                    .into(),
                js: String::new(),
            }
            .into(),
        ));

        let card_bundle = project
            .capture_authored_copy(&[(page_id, size_id, card_id)])
            .unwrap()
            .unwrap();
        assert!(
            project.authored_clipboard_uses_flow_layout(&card_bundle),
            "Flex/Grid/normal-flow card must use 0-offset flow layout"
        );
        let (cmds, new_ids) = project
            .plan_authored_paste_at(&card_bundle, page_id, size_id, Some(grid_id), [0., 0.])
            .unwrap();
        let after = cmds
            .into_iter()
            .fold(project.clone(), |acc, cmd| acc.apply(acc.revision, cmd).unwrap());
        let after_css = &after.pages[0].sizes[0].document_source().unwrap().css;
        assert!(
            !after_css.contains(&format!("{}:not(", new_ids[0])) && !after_css.contains("translate:"),
            "flow duplicate with [0,0] offset must not inject translate: {after_css}"
        );

        let abs_bundle = project
            .capture_authored_copy(&[(page_id, size_id, badge_abs_id)])
            .unwrap()
            .unwrap();
        assert!(
            !project.authored_clipboard_uses_flow_layout(&abs_bundle),
            "position: absolute layer must remain out-of-flow so +16/+16 offset applies"
        );
    }
}
