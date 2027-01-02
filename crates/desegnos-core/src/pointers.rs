use crate::{
    model::Page, model::Pointer, model::PointerSource, model::PointerTarget, model::Project,
    model::ReferenceKind,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use uuid::Uuid;

pub(crate) fn layer_trees(
    page: &Page,
    size_id: Option<Uuid>,
) -> impl Iterator<Item = &[crate::Element]> {
    page.sizes.iter()
        .filter(move |size| size_id.is_none_or(|id| id == size.id))
        .map(|size| size.elements().as_slice())
}

pub(crate) fn layer_on_page(
    page: &Page,
    size_id: Option<Uuid>,
    id: Uuid,
) -> Option<&crate::Element> {
    layer_trees(page, size_id).find_map(|roots| crate::elements::find_element(roots, id))
}

fn document_layer_on_page(
    page: &Page,
    size_id: Option<Uuid>,
    id: Uuid,
) -> Option<crate::LayerIndexEntry> {
    page.sizes.iter()
        .filter(|layout| size_id.is_none_or(|size| layout.id == size))
        .find_map(|layout| {
            document_pointer_index(layout)?.get(id).cloned()
        })
}

pub(crate) fn document_pointer_index(layout: &crate::PageSize) -> Option<std::sync::Arc<crate::LayerIndex>> {
    if !layout.elements().is_empty() {
        return None;
    }
    layout.code()?.layer_index().ok()
}

fn layer_label(page: &Page, size: Option<Uuid>, id: Uuid) -> Option<String> {
    layer_on_page(page, size, id).map(|layer| layer.label()).or_else(|| {
        document_layer_on_page(page, size, id).map(|layer| layer.name.unwrap_or(layer.tag))
    })
}

pub fn editor_layer_description(
    project: &Project, page_id: Option<Uuid>, size_id: Option<Uuid>, id: Uuid,
) -> Option<(Uuid, Uuid, String)> {
    let matches: Vec<(Uuid, Uuid, String)> = project
        .pages
        .iter()
        .filter(|page| page_id.is_none_or(|pid| pid == page.id))
        .flat_map(|page| page.sizes.iter().map(move |size| (page, size)))
        .filter(|(_, size)| size_id.is_none_or(|sid| sid == size.id))
        .filter_map(|(page, size)| {
            layer_label(page, Some(size.id), id)
                .or_else(|| {
                    if (page_id, size_id) != (Some(page.id), Some(size.id))
                        || size.id == page.base_size_id()
                    {
                        return None;
                    }
                    let alias = crate::legacy_layout_element_id(project.id, page.id, size.id, id);
                    layer_label(page, Some(size.id), alias)
                })
                .map(|label| (page.id, size.id, label))
        })
        .collect();
    let first = matches.first()?;
    if matches.len() == 1 {
        return Some(first.clone());
    }
    if size_id.is_none() && matches.iter().all(|(p, _, _)| *p == first.0) {
        let base_size = project.page(first.0).ok().map(|p| p.base_size_id());
        return matches
            .iter()
            .find(|(_, s, _)| Some(*s) == base_size)
            .or(Some(first))
            .cloned();
    }
    None
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PointerState {
    Unwired,
    NeedsGenerating,
    NeedsExporting,
    CodeChanged,
    Wired,
    Contradicts,
    Broken,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PointerStateView {
    pub id: Uuid,
    pub state: PointerState,
    pub clash_with: Vec<Uuid>,
}

pub fn pointer_needs_classifying(pointer: &Pointer) -> bool {
    !pointer.has_builtin_web_action() && !pointer.is_behaviour()
        && !pointer.comment.trim().is_empty()
        && pointer.play_comment != pointer.comment
}

pub fn pointer_context_value(project: &Project, pointer: &Pointer) -> serde_json::Value {
    serde_json::json!({
        "id": pointer.id,
        "from": pointer.from,
        "to": pointer.to,
        "comment": pointer.comment,
        "kind": pointer.kind,
        "target": pointer_target_value(project, &pointer.to, pointer.kind),
        "action": pointer.play,
    })
}

pub fn pointer_grants_change(pointer: &Pointer) -> bool {
    pointer.kind == crate::model::PointerKind::Change
}

pub fn pointer_target_description(
    project: &Project,
    target: &PointerTarget,
    kind: crate::model::PointerKind,
) -> String {
    let permission = match kind {
        crate::model::PointerKind::Change => "may be changed within this project",
        crate::model::PointerKind::Reference => "may be read as context, not changed",
    };
    match target {
        PointerTarget::Element {
            page_id,
            element_id,
            size_id,
        } => {
            let Some(page) = project.pages.iter().find(|page| page.id == *page_id) else {
                return "A layer on a page that no longer exists.".into();
            };
            let Some(label) = layer_label(page, *size_id, *element_id) else {
                return format!(
                    "A layer on {} ({}) that no longer exists.",
                    page.name, page.path
                );
            };
            format!(
                "layer \"{}\" on page {} ({}). The layer {permission}.",
                short(&label, 400),
                page.name,
                page.path
            )
        }
        PointerTarget::Boundary { page_id, .. } => project
            .pages
            .iter()
            .find(|page| page.id == *page_id)
            .map(|page| {
                format!(
                    "page {} ({}). Any of its layers {permission}.",
                    page.name, page.path
                )
            })
            .unwrap_or_else(|| "A page that no longer exists.".into()),
        PointerTarget::Reference { item_id } => project
            .reference
            .iter()
            .find(|item| item.id == *item_id)
            .map(|item| format!("reference item {} (read only).", reference_text(&item.kind)))
            .unwrap_or_else(|| "A reference item that no longer exists.".into()),
        PointerTarget::Url { url } => {
            format!("external URL {url} (read only).")
        }
    }
}

pub fn pointer_target_value(
    project: &Project,
    target: &PointerTarget,
    kind: crate::model::PointerKind,
) -> serde_json::Value {
    let editable = kind == crate::model::PointerKind::Change;
    match target {
        PointerTarget::Element {
            page_id,
            element_id,
            size_id,
        } => {
            let page = project.pages.iter().find(|page| page.id == *page_id);
            let label = page.and_then(|page| layer_label(page, *size_id, *element_id));
            serde_json::json!({
                "kind": "element",
                "pageId": page_id,
                "sizeId": size_id,
                "pageName": page.map(|page| page.name.clone()),
                "path": page.map(|page| page.path.clone()),
                "elementId": element_id,
                "label": label,
                "editable": editable,
            })
        }
        PointerTarget::Boundary { page_id, size_id } => {
            let page = project.pages.iter().find(|page| page.id == *page_id);
            serde_json::json!({
                "kind": "boundary",
                "pageId": page_id,
                "sizeId": size_id,
                "pageName": page.map(|page| page.name.clone()),
                "path": page.map(|page| page.path.clone()),
                "editable": editable,
            })
        }
        PointerTarget::Reference { item_id } => {
            let item = project.reference.iter().find(|item| item.id == *item_id);
            serde_json::json!({
                "kind": "reference",
                "itemId": item_id,
                "reference": item.map(|item| reference_text(&item.kind)),
                "editable": false,
            })
        }
        PointerTarget::Url { url } => serde_json::json!({
            "kind": "url",
            "url": url,
            "editable": false,
        }),
    }
}

pub fn reference_text(kind: &crate::model::ReferenceKind) -> String {
    match kind {
        crate::model::ReferenceKind::Element { element, .. } => {
            format!("reference layer \"{}\"", element.label())
        }
        crate::model::ReferenceKind::Note { text } => format!("note \"{}\"", short(text, 400)),
        crate::model::ReferenceKind::Link { url, title } => {
            if title.trim().is_empty() {
                format!("link {url}")
            } else {
                format!("link \"{}\" ({url})", short(title, 200))
            }
        }
        crate::model::ReferenceKind::Image { name, .. } => {
            format!("picture \"{}\"", short(name, 200))
        }
        crate::model::ReferenceKind::Swatch { color } => format!("colour {color}"),
    }
}

fn short(value: &str, limit: usize) -> String {
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if value.chars().count() <= limit {
        return value;
    }
    let mut short: String = value.chars().take(limit).collect();
    short.push('…');
    short
}

pub fn pointed_reference_ids(project: &Project, pointer: &Pointer) -> Vec<Uuid> {
    let mut ids = Vec::new();
    if let PointerTarget::Reference { item_id } = &pointer.to
        && project.reference.iter().any(|item| item.id == *item_id)
    {
        ids.push(*item_id);
    }
    ids
}

impl Project {
    pub fn editable_element_ids(
        &self,
        page_id: Uuid,
        element_id: Uuid,
    ) -> (BTreeSet<Uuid>, BTreeSet<Uuid>) {
        self.editable_element_ids_in_layout(page_id, None, element_id)
    }

    pub fn editable_element_ids_in_layout(
        &self,
        page_id: Uuid,
        explicit_size_id: Option<Uuid>,
        element_id: Uuid,
    ) -> (BTreeSet<Uuid>, BTreeSet<Uuid>) {
        let resolved_size = self.resolve_layer_layout(page_id, explicit_size_id, element_id);
        let mut elements = match resolved_size {
            Some(s) => self.element_subtree_ids_in_layout(page_id, s, element_id),
            None => self.element_subtree_ids(element_id),
        };
        let mut pages = BTreeSet::new();
        let layout = resolved_size.map(|s| (page_id, s));
        let within = |size: Option<Uuid>| {
            size.is_none_or(|size| layout.is_none_or(|(p, s)| (p, s) == (page_id, size)))
        };
        for pointer in &self.pointers {
            let source_matches = match &pointer.from {
                PointerSource::Element {
                    page_id: source_page_id,
                    element_id: source_element,
                    size_id,
                } => *source_page_id == page_id && within(*size_id) && elements.contains(source_element),
                PointerSource::Boundary {
                    page_id: source_page_id,
                    size_id,
                } => *source_page_id == page_id && within(*size_id),
            };
            if !source_matches || !pointer_grants_change(pointer) {
                continue;
            }
            match &pointer.to {
                PointerTarget::Element {
                    page_id: target_page,
                    element_id: target_element,
                    size_id,
                } => {
                    let Some(target_size) =
                        self.resolve_layer_layout(*target_page, *size_id, *target_element)
                    else {
                        continue;
                    };
                    if size_id.is_some_and(|explicit| explicit != target_size) {
                        continue;
                    }
                    elements.extend(self.element_subtree_ids_in_layout(
                        *target_page,
                        target_size,
                        *target_element,
                    ));
                    pages.insert(*target_page);
                }
                PointerTarget::Boundary { page_id: target_page, size_id } => {
                    pages.insert(*target_page);
                    if let Some(page) = self.pages.iter().find(|page| page.id == *target_page) {
                        let chosen = size_id
                            .or_else(|| {
                                layout
                                    .filter(|(source, _)| source == target_page)
                                    .map(|(_, size)| size)
                            })
                            .unwrap_or_else(|| page.base_size_id());
                        for roots in layer_trees(page, Some(chosen)) {
                            crate::elements::collect_ids(roots, &mut elements);
                        }
                        if let Some(doc_index) = page
                            .size(chosen)
                            .and_then(|s| s.document_source())
                            .and_then(|c| c.layer_index().ok())
                        {
                            elements.extend(doc_index.document_order().iter().copied());
                        }
                    }
                }
                PointerTarget::Reference { .. } | PointerTarget::Url { .. } => {}
            }
        }
        (elements, pages)
    }

    pub fn pointers_touching(&self, page_id: Uuid, element_id: Uuid) -> Vec<&Pointer> {
        let resolved_size = self.resolve_layer_layout(page_id, None, element_id);
        let ids = match resolved_size {
            Some(s) => self.element_subtree_ids_in_layout(page_id, s, element_id),
            None => self.element_subtree_ids(element_id),
        };
        let layout = self.layout_owner(element_id);
        self.pointers_touching_owned(page_id, layout, &ids)
    }

    pub fn pointers_touching_in_layout(&self, page_id: Uuid, size_id: Uuid, element_id: Uuid) -> Vec<&Pointer> {
        let ids = self.element_subtree_ids_in_layout(page_id, size_id, element_id);
        self.pointers_touching_owned(page_id, Some((page_id,size_id)), &ids)
    }

    fn pointers_touching_owned(&self, page_id: Uuid, layout: Option<(Uuid, Uuid)>, ids: &BTreeSet<Uuid>) -> Vec<&Pointer> {
        let within = |size: Option<Uuid>| {
            size.is_none_or(|size| layout.is_none_or(|(p, s)| (p, s) == (page_id, size)))
        };
        self.pointers
            .iter()
            .filter(|pointer| {
                let from_matches = match &pointer.from {
                    PointerSource::Element {
                        page_id: source_page,
                        element_id: source_element,
                        size_id,
                    } => *source_page == page_id && within(*size_id) && ids.contains(source_element),
                    PointerSource::Boundary {
                        page_id: source_page,
                        size_id,
                    } => *source_page == page_id && within(*size_id),
                };
                let to_matches = match &pointer.to {
                    PointerTarget::Element {
                        page_id: target_page,
                        element_id: target_element,
                        size_id,
                    } => *target_page == page_id && within(*size_id) && ids.contains(target_element),
                    PointerTarget::Boundary {
                        page_id: target_page,
                        size_id,
                    } => *target_page == page_id && within(*size_id),
                    PointerTarget::Reference { .. } | PointerTarget::Url { .. } => false,
                };
                from_matches || to_matches
            })
            .collect()
    }

    pub fn pointer_states(&self) -> Vec<PointerStateView> {
        self.pointer_states_with_fingerprints(&BTreeMap::new())
    }

    pub fn pointer_states_with_fingerprints(
        &self,
        current: &BTreeMap<Uuid, String>,
    ) -> Vec<PointerStateView> {
        if self.pointers.is_empty() {
            return Vec::new();
        }
        let exported = self.last_export.as_ref();
        let mut contradictory: BTreeMap<Uuid, Vec<Uuid>> = BTreeMap::new();
        if self.pointers.len() > 1 {
            let mut groups = HashMap::<_, Vec<_>>::new();
            for (index, pointer) in self.pointers.iter().enumerate() {
                let comment = pointer.comment.trim();
                if !comment.is_empty() && !pointer.has_builtin_web_action() {
                    groups
                        .entry((&pointer.from, pointer.is_behaviour()))
                        .or_default()
                        .push((index, comment));
                }
            }
            groups.retain(|_, group| group.windows(2).any(|pair| pair[0].1 != pair[1].1));
            for (index, first) in self.pointers.iter().enumerate() {
                let comment = first.comment.trim();
                if comment.is_empty() || first.has_builtin_web_action() {
                    continue;
                }
                let Some(group) = groups.get(&(&first.from, first.is_behaviour())) else {
                    continue;
                };
                let start = group.partition_point(|&(other, _)| other <= index);
                for &(other, other_comment) in &group[start..] {
                    if comment == other_comment {
                        continue;
                    }
                    let second = &self.pointers[other];
                    contradictory.entry(first.id).or_default().push(second.id);
                    contradictory.entry(second.id).or_default().push(first.id);
                }
            }
        }
        let mut endpoints = (self.pointers.len() >= 64
            && self.pages.iter().any(|page| {
                layer_trees(page, None).any(|roots| {
                    roots.len() >= 128 || roots.iter().any(|element| !element.children.is_empty())
                })
            }))
        .then(HashMap::new);
        self.pointers
            .iter()
            .map(|pointer| {
                let clash_with = contradictory.get(&pointer.id).cloned().unwrap_or_default();
                let wired = pointer
                    .wiring
                    .as_ref()
                    .is_some_and(|wiring| wiring.generated_comment == pointer.comment);
                let classified =
                    pointer.play_comment == pointer.comment && !pointer.comment.trim().is_empty();
                let recorded = exported.and_then(|record| record.pointers.get(&pointer.id));
                let code_changed = exported.is_some_and(|record| !record.destination.is_empty())
                    && recorded.is_some_and(|recorded| {
                        current
                            .get(&pointer.id)
                            .is_some_and(|fingerprint| fingerprint != &recorded.fingerprint)
                    });
                let needs_exporting = (pointer.is_behaviour() || exported.is_some()) && {
                    !pointer.comment.trim().is_empty()
                        && recorded.is_none_or(|recorded| recorded.comment != pointer.comment)
                };
                let broken = match &mut endpoints {
                    Some(endpoints) => pointer.is_broken_with(self, |page, size, id| {
                        indexed_element_missing(endpoints, page, size, id)
                    }),
                    None => pointer.is_broken(self),
                };
                let state = if broken {
                    PointerState::Broken
                } else if pointer.has_builtin_web_action() {
                    PointerState::Wired
                } else if !clash_with.is_empty() {
                    PointerState::Contradicts
                } else if code_changed {
                    PointerState::CodeChanged
                } else if needs_exporting {
                    PointerState::NeedsExporting
                } else if wired || classified || recorded.is_some() {
                    PointerState::Wired
                } else if pointer.comment.trim().is_empty() {
                    PointerState::Unwired
                } else {
                    PointerState::NeedsGenerating
                };
                PointerStateView {
                    id: pointer.id,
                    state,
                    clash_with,
                }
            })
            .collect()
    }
}

pub fn source_description(project: &Project, source: &PointerSource) -> String {
    match source {
        PointerSource::Element {
            page_id,
            element_id,
            size_id,
        } => {
            let page = project.pages.iter().find(|page| page.id == *page_id);
            let label = page.and_then(|page| layer_label(page, *size_id, *element_id));
            match (page, label) {
                (Some(page), Some(label)) => format!(
                    "layer \"{}\" on page {} ({})",
                    short(&label, 400),
                    page.name,
                    page.path
                ),
                (Some(page), None) => format!("a layer on page {} ({})", page.name, page.path),
                _ => "a layer that no longer exists".into(),
            }
        }
        PointerSource::Boundary { page_id, .. } => project
            .pages
            .iter()
            .find(|page| page.id == *page_id)
            .map(|page| format!("page boundary {} ({})", page.name, page.path))
            .unwrap_or_else(|| "a page boundary that no longer exists".into()),
    }
}

fn endpoint_missing(
    project: &Project,
    page_id: Uuid,
    element_id: Option<Uuid>,
    size_id: Option<Uuid>,
    element_missing: impl FnOnce(&Page, Option<Uuid>, Uuid) -> bool,
) -> bool {
    project
        .pages
        .iter()
        .find(|page| page.id == page_id)
        .is_none_or(|page| {
            size_id.is_some_and(|size| page.size(size).is_none())
                || element_id.is_some_and(|id| {
                    element_missing(page, size_id, id)
                        && (project.linked.is_empty()
                            || project.layout_owner(id).is_none_or(|(owner, size)| {
                                owner != page_id || size_id.is_some_and(|id| id != size)
                            }))
                })
        })
}

#[derive(Default)]
struct PageEndpoints {
    slow_lookups: usize,
    visited: usize,
    elements: Option<HashSet<Uuid>>,
}

fn indexed_element_missing(
    endpoints: &mut HashMap<(Uuid, Option<Uuid>), PageEndpoints>,
    page: &Page,
    size: Option<Uuid>,
    id: Uuid,
) -> bool {
    if document_layer_on_page(page, size, id).is_some() {
        return false;
    }
    let roots = || layer_trees(page, size);
    if roots().any(|roots| roots.iter().take(8).any(|element| element.id == id)) {
        return false;
    }
    let cached = endpoints.entry((page.id, size)).or_default();
    if cached.slow_lookups < 8 || cached.visited < 2048 {
        fn contains(elements: &[crate::Element], id: Uuid, visited: &mut usize) -> bool {
            elements.iter().any(|element| {
                *visited += 1;
                element.id == id || contains(&element.children, id, visited)
            })
        }
        cached.slow_lookups += 1;
        return !roots().any(|roots| contains(roots, id, &mut cached.visited));
    }
    let elements = cached.elements.get_or_insert_with(|| {
        fn collect(elements: &[crate::Element], ids: &mut HashSet<Uuid>) {
            for element in elements {
                ids.insert(element.id);
                collect(&element.children, ids);
            }
        }
        let mut ids = HashSet::new();
        for roots in roots() {
            collect(roots, &mut ids);
        }
        ids
    });
    !elements.contains(&id)
}

impl crate::model::Pointer {
    pub fn is_broken(&self, project: &Project) -> bool {
        self.is_broken_with(project, |page, size_id, id| {
            layer_on_page(page, size_id, id).is_none()
                && document_layer_on_page(page, size_id, id).is_none()
        })
    }
    fn is_broken_with(
        &self,
        project: &Project,
        mut element_missing: impl FnMut(&Page, Option<Uuid>, Uuid) -> bool,
    ) -> bool {
        let mut missing = |page, element, size| {
            endpoint_missing(project, page, element, size, &mut element_missing)
        };
        let source_missing = match &self.from {
            PointerSource::Element { page_id, element_id, size_id } => {
                missing(*page_id, Some(*element_id), *size_id)
            }
            PointerSource::Boundary { page_id, size_id } => missing(*page_id, None, *size_id),
        };
        source_missing || match &self.to {
            PointerTarget::Element { page_id, element_id, size_id } => {
                missing(*page_id, Some(*element_id), *size_id)
            }
            PointerTarget::Boundary { page_id, size_id } => missing(*page_id, None, *size_id),
            PointerTarget::Reference { item_id } => {
                !project.reference.iter().any(|item| item.id == *item_id)
            }
            PointerTarget::Url { url } => !project.reference.iter().any(
                |item| matches!(&item.kind, ReferenceKind::Link { url: card, .. } if card == url),
            ),
        }
    }
    pub fn play_action_for_layer(&self, page: Uuid, size: Uuid, layer: Uuid) -> Option<&crate::PlayAction> {
        if matches!(self.from, PointerSource::Element { page_id, element_id, size_id }
            if page_id == page && element_id == layer && size_id.is_none_or(|id| id == size))
        {
            self.play.as_ref()
        } else {
            None
        }
    }

    pub(crate) fn source_size(&self) -> Option<Uuid> {
        match self.from {
            PointerSource::Element { size_id, .. } | PointerSource::Boundary { size_id, .. } => size_id,
        }
    }

    pub(crate) fn target_size(&self) -> Option<Uuid> {
        match self.to {
            PointerTarget::Element { size_id, .. } | PointerTarget::Boundary { size_id, .. } => size_id,
            _ => None,
        }
    }

    pub(crate) fn source_endpoint(&self) -> (Uuid, Option<Uuid>) {
        match self.from {
            crate::model::PointerSource::Element {
                page_id,
                element_id,
                ..
            } => (page_id, Some(element_id)),
            crate::model::PointerSource::Boundary { page_id, .. } => (page_id, None),
        }
    }
    pub(crate) fn target_endpoint(&self) -> Option<(Uuid, Option<Uuid>)> {
        match self.to {
            crate::model::PointerTarget::Element {
                page_id,
                element_id,
                ..
            } => Some((page_id, Some(element_id))),
            crate::model::PointerTarget::Boundary { page_id, .. } => Some((page_id, None)),
            _ => None,
        }
    }
    pub(crate) fn hook_endpoints(&self) -> impl Iterator<Item = Uuid> {
        let (page, element) = self.source_endpoint();
        std::iter::once(element.unwrap_or(page)).chain(
            self.target_endpoint()
                .map(|(page, element)| element.unwrap_or(page)),
        )
    }
}

#[cfg(test)]
mod conflict_tests {
    use super::*;
    use crate::{Appearance, Viewport};

    fn project() -> Project {
        Project::new(
            "Pointer conflicts".into(),
            Viewport { width: 800, height: 600 },
            Appearance::Light,
        )
        .unwrap()
    }

    fn nested_scan(project: &Project) -> BTreeMap<Uuid, Vec<Uuid>> {
        let mut clashes = BTreeMap::<_, Vec<_>>::new();
        for (index, a) in project.pointers.iter().enumerate() {
            for b in &project.pointers[index + 1..] {
                if a.from == b.from
                    && a.is_behaviour() == b.is_behaviour()
                    && !a.comment.trim().is_empty()
                    && !b.comment.trim().is_empty()
                    && a.comment.trim() != b.comment.trim()
                {
                    clashes.entry(a.id).or_default().push(b.id);
                    clashes.entry(b.id).or_default().push(a.id);
                }
            }
        }
        clashes
    }

    #[test]
    fn grouped_conflicts_match_ordered_nested_scan() {
        let mut project = project();
        let page_id = project.pages[0].id;
        let mut seed = 19u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 32) as usize
        };
        for trial in 0..128usize {
            project.pointers = (0..trial)
                .map(|i| {
                    let page_id = if next() % 5 == 0 { Uuid::nil() } else { page_id };
                    let size_id = [None, None, Some(Uuid::from_u128(100))][next() % 3];
                    let from = if next() % 2 == 0 {
                        PointerSource::Boundary { page_id, size_id }
                    } else {
                        PointerSource::Element {
                            page_id,
                            size_id,
                            element_id: Uuid::from_u128((next() % 5) as u128 + 20),
                        }
                    };
                    let to = match &from {
                        PointerSource::Boundary { page_id, .. } if next() % 2 == 0 =>
                            PointerTarget::Boundary { page_id: *page_id, size_id: None },
                        PointerSource::Element { page_id, element_id, .. } if next() % 2 == 0 =>
                            PointerTarget::Element {
                                page_id: *page_id, element_id: *element_id, size_id: None
                            },
                        _ => PointerTarget::Url { url: "https://example.test/".into() },
                    };
                    Pointer {
                        id: Uuid::from_u128((i + 200) as u128),
                        from,
                        to,
                        comment: ["", "\t", "one", " one ", "two", "three"][next() % 6].into(),
                        kind: Default::default(),
                        wiring: None,
                        play: None,
                        play_comment: String::new(),
                    }
                })
                .collect();
            let expected = nested_scan(&project);
            for state in project.pointer_states() {
                assert_eq!(state.clash_with, expected.get(&state.id).cloned().unwrap_or_default());
            }
        }
    }

    #[test]
    fn indexed_pointer_endpoints_follow_the_current_project() {
        let mut project = project();
        let page = &mut project.pages[0];
        let page_id = page.id;
        let size_id = page.base_size_id();
        let elements: Vec<_> = (0..260)
            .map(|i| {
                let mut element = crate::empty_element(
                    crate::ElementKind::Box,
                    crate::Rect { x: 0., y: 0., width: 20., height: 20. },
                );
                element.id = Uuid::from_u128(1024 + i);
                element
            })
            .collect();
        let mut group = crate::empty_element(
            crate::ElementKind::Box,
            crate::Rect { x: 0., y: 0., width: 100., height: 100. },
        );
        group.children = elements;
        page.sizes[0].replace_legacy_elements(vec![group].into());
        let item_id = Uuid::from_u128(19);
        let url = "https://example.test/".to_owned();
        project.reference.push(crate::model::ReferenceItem {
            id: item_id,
            rect: crate::Rect { x: 0., y: 0., width: 20., height: 20. },
            kind: ReferenceKind::Link { url: url.clone(), title: "Synthetic".into() },
        });
        project.pointers = (0..130)
            .map(|i| Pointer {
                id: Uuid::from_u128(2000 + i),
                from: PointerSource::Element {
                    page_id, element_id: Uuid::from_u128(1154 + i), size_id: None,
                },
                to: match i % 3 {
                    0 => PointerTarget::Boundary { page_id, size_id: Some(size_id) },
                    1 => PointerTarget::Reference { item_id },
                    _ => PointerTarget::Url { url: url.clone() },
                },
                comment: String::new(), kind: Default::default(), wiring: None,
                play: None, play_comment: String::new(),
            })
            .collect();
        let check = |project: &Project| {
            let states = project.pointer_states();
            for (pointer, state) in project.pointers.iter().zip(&states) {
                assert_eq!(state.id, pointer.id);
                assert_eq!(state.state == PointerState::Broken, pointer.is_broken(project));
            }
            states.into_iter().filter(|view| view.state == PointerState::Broken).count()
        };
        assert_eq!(check(&project), 0);
        project.pages[0].sizes[0].legacy_elements_mut()[0].children.pop();
        assert_eq!(check(&project), 1);
        project.reference.clear();
        assert_eq!(check(&project), 87);
        project.pages[0].sizes.clear();
        assert_eq!(check(&project), 130);
    }

    #[test]
    fn qualified_pointer_endpoints_do_not_resolve_to_a_sibling_layout() {
        let mut project = Project::untitled(
            "Independent pointer endpoints".into(),
            Appearance::Light,
            crate::CanvasTemplate::Website,
        ).unwrap();
        let page = &mut project.pages[0];
        let (page_id, desktop, mobile) = (page.id, page.sizes[0].id, page.sizes[2].id);
        let layer = crate::empty_element(crate::ElementKind::Box, crate::Rect {
            x: 0., y: 0., width: 20., height: 20.,
        });
        let id = layer.id;
        page.sizes[2].legacy_elements_mut().push(layer);
        let mut pointer = Pointer {
            id: Uuid::new_v4(),
            from: PointerSource::Boundary { page_id, size_id: Some(mobile) },
            to: PointerTarget::Element { page_id, element_id: id, size_id: Some(mobile) },
            comment: "Mobile-only target".into(), kind: Default::default(), wiring: None,
            play: None, play_comment: String::new(),
        };
        assert!(!pointer.is_broken(&project));
        assert_eq!(pointer_target_value(&project, &pointer.to, pointer.kind)["label"], "Box");
        pointer.to = PointerTarget::Element { page_id, element_id: id, size_id: Some(desktop) };
        assert!(pointer.is_broken(&project));
        assert!(pointer_target_value(&project, &pointer.to, pointer.kind)["label"].is_null());
    }
}
