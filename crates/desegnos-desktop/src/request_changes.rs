use desegnos_core::{Element, Page, PageSize, Project, index_page_code};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};
use uuid::Uuid;

const MAX_LAYER_ROWS: usize = 48;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RequestChanges {
    layers: Vec<EditedLayer>,
    other_layers: usize,
    page_code: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EditedLayer {
    id: Uuid,
    page_id: Uuid,
    size_id: Uuid,
    name: String,
    layout: String,
    change: LayerChange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum LayerChange {
    Added,
    Changed,
    Removed,
}

#[derive(Default)]
struct ModelLayers<'a> {
    nodes: BTreeMap<Uuid, (&'a Element, Option<Uuid>)>,
    siblings: BTreeMap<Option<Uuid>, &'a [Element]>,
}

impl<'a> ModelLayers<'a> {
    fn add(&mut self, elements: &'a [Element], parent: Option<Uuid>) {
        self.siblings.insert(parent, elements);
        for element in elements {
            self.nodes.insert(element.id, (element, parent));
            if !element.children.is_empty() {
                self.add(&element.children, Some(element.id));
            }
        }
    }

    fn same_layer(a: &Element, b: &Element) -> bool {
        // Children have their own receipts, and request metadata isn't artwork.
        a.kind == b.kind
            && a.name == b.name
            && a.link == b.link
            && a.rect == b.rect
            && a.rotation == b.rotation
            && a.visible == b.visible
            && a.locked == b.locked
            && a.style == b.style
            && a.text == b.text
            && a.image == b.image
            && a.url == b.url
            && a.layout == b.layout
    }

    fn changes(&self, after: &Self) -> BTreeMap<Uuid, LayerChange> {
        let mut changes = BTreeMap::new();
        for (&id, (element, parent)) in &self.nodes {
            match after.nodes.get(&id) {
                None => {
                    changes.insert(id, LayerChange::Removed);
                }
                Some((next, next_parent))
                    if parent != next_parent || !Self::same_layer(element, next) =>
                {
                    changes.insert(id, LayerChange::Changed);
                }
                _ => {}
            }
        }
        for &id in after.nodes.keys() {
            if !self.nodes.contains_key(&id) {
                changes.insert(id, LayerChange::Added);
            }
        }
        // Compare only siblings that stayed in the same parent. Adding,
        // removing or reparenting another layer doesn't count as editing them.
        for (&parent, before) in &self.siblings {
            let Some(next) = after.siblings.get(&parent) else {
                continue;
            };
            let common = |rows: &[Element], other: &ModelLayers<'_>| {
                rows.iter()
                    .map(|element| element.id)
                    .filter(|id| {
                        other
                            .nodes
                            .get(id)
                            .is_some_and(|(_, owner)| *owner == parent)
                    })
                    .collect::<Vec<_>>()
            };
            for id in reordered(&common(before, after), &common(next, self)) {
                changes.entry(id).or_insert(LayerChange::Changed);
            }
        }
        changes
    }
}

// Leave the longest sequence of unchanged sibling order untouched. A move
// from the last to the first slot shouldn't claim every shifted layer.
fn reordered(old: &[Uuid], next: &[Uuid]) -> Vec<Uuid> {
    let position: BTreeMap<_, _> = old.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    let mut tails = Vec::<(usize, usize)>::new();
    let mut previous = vec![None; next.len()];
    for (index, id) in next.iter().enumerate() {
        let Some(&at) = position.get(id) else {
            continue;
        };
        let slot = tails.partition_point(|&(tail, _)| tail < at);
        previous[index] = slot.checked_sub(1).map(|prev| tails[prev].1);
        if let Some(tail) = tails.get_mut(slot) {
            *tail = (at, index);
        } else {
            tails.push((at, index));
        }
    }
    let mut unchanged = vec![false; next.len()];
    let mut cursor = tails.last().map(|&(_, index)| index);
    while let Some(index) = cursor {
        unchanged[index] = true;
        cursor = previous[index];
    }
    next.iter()
        .zip(unchanged)
        .filter_map(|(&id, same)| (!same).then_some(id))
        .collect()
}

fn short_label(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect()
}

impl RequestChanges {
    /// Capture what was actually accepted, relative to the live document just
    /// before the commit, not relative to the beginning of an AI request.
    pub(crate) fn between(before: &Project, after: &Project) -> Self {
        let layouts = |project: &Project| -> BTreeSet<(Uuid, Uuid)> {
            project
                .pages
                .iter()
                .flat_map(|page| page.sizes.iter().map(move |size| (page.id, size.id)))
                .collect()
        };
        let mut receipt = Self::default();
        for (page, size) in layouts(before).union(&layouts(after)).copied() {
            let a = before
                .page(page)
                .ok()
                .and_then(|page| page.size(size).map(|size| (page, size)));
            let b = after
                .page(page)
                .ok()
                .and_then(|page| page.size(size).map(|size| (page, size)));
            receipt.record_layout((before, a), (after, b));
        }
        receipt
    }

    fn record_layout(
        &mut self,
        (before, a): (&Project, Option<(&Page, &PageSize)>),
        (after, b): (&Project, Option<(&Page, &PageSize)>),
    ) {
        if let (Some((_, a)), Some((_, b))) = (a, b)
            && a.elements().ptr_eq(&b.elements())
            && a.code() == b.code()
        {
            return;
        }
        let mut left = ModelLayers::default();
        let mut right = ModelLayers::default();
        if let Some((_, size)) = a {
            left.add(&size.elements(), None);
        }
        if let Some((_, size)) = b {
            right.add(&size.elements(), None);
        }
        let mut changes = left.changes(&right);
        let mut labels = BTreeMap::new();
        if a.and_then(|(_, size)| size.code()) != b.and_then(|(_, size)| size.code())
        {
            self.page_code = true;
            // Compare saved code to the model-generated baseline when this
            // commit first materializes editable website code.
            fn source<'a>(
                project: &Project,
                entry: Option<(&Page, &'a PageSize)>,
            ) -> Option<Cow<'a, desegnos_core::PageCode>> {
                entry.and_then(|(page, size)| {
                    size.code().map(|source| source.as_ref()).map(Cow::Borrowed).or_else(|| {
                        desegnos_core::generate_layout_code(project, page.id, size.id)
                            .ok()
                            .map(Cow::Owned)
                    })
                })
            }
            if let (Some(old), Some(next), Some((page, _))) =
                (source(before, a), source(after, b), b.or(a))
            {
                let old_index = index_page_code(&old, page.output);
                let next_index = index_page_code(&next, page.output);
                let styled = desegnos_core::changed_layer_css(&old.css, &next.css)
                    .into_iter()
                    .collect::<BTreeSet<_>>();
                for key in old_index.elements.keys().chain(next_index.elements.keys()) {
                    let Ok(id) = Uuid::parse_str(key) else {
                        continue;
                    };
                    if changes.contains_key(&id) {
                        continue;
                    }
                    let previous = old_index.get(key);
                    let current = next_index.get(key);
                    let change = match (previous, current) {
                        // Only claim a change with direct evidence tied to
                        // a specific layer. General rules and JS still show
                        // up as page code, without guessing their effects.
                        (Some(a), Some(b))
                            if styled.contains(&id)
                                || a.base_css != b.base_css
                                || a.breakpoint_css != b.breakpoint_css
                                || a.parent_id != b.parent_id
                                || a.text_preview != b.text_preview
                                || old.html.get(a.html_span.0..a.html_span.1)
                                    != next.html.get(b.html_span.0..b.html_span.1) =>
                        {
                            LayerChange::Changed
                        }
                        (None, Some(_)) if !left.nodes.contains_key(&id) => LayerChange::Added,
                        (Some(_), None) if !right.nodes.contains_key(&id) => LayerChange::Removed,
                        (None, Some(_)) | (Some(_), None) => LayerChange::Changed,
                        _ => continue,
                    };
                    if let Some(element) = current.or(previous) {
                        let name = short_label(&element.text_preview);
                        labels.insert(
                            id,
                            if name.is_empty() {
                                format!("<{}>", short_label(&element.tag))
                            } else {
                                name
                            },
                        );
                    }
                    changes.insert(id, change);
                }
            }
        }
        for (id, change) in changes {
            if self.layers.len() == MAX_LAYER_ROWS {
                self.other_layers += 1;
                continue;
            }
            let (page, size) = if change == LayerChange::Removed {
                a.or(b)
            } else {
                b.or(a)
            }
            .expect("at least one layout contains the changed layer");
            let name = right
                .nodes
                .get(&id)
                .or_else(|| left.nodes.get(&id))
                .map(|(element, _)| short_label(&element.label()))
                .or_else(|| labels.remove(&id))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "Unnamed layer".into());
            self.layers.push(EditedLayer {
                id,
                page_id: page.id,
                size_id: size.id,
                name,
                layout: short_label(&format!("{} · {}", page.name, size.label)),
                change,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use desegnos_core::{Appearance, ElementKind, PageCode, Rect, Viewport, empty_element};

    fn layer(name: &str) -> Element {
        let mut layer = empty_element(
            ElementKind::Box,
            Rect {
                x: 20.,
                y: 20.,
                width: 40.,
                height: 40.,
            },
        );
        layer.name = Some(name.to_owned());
        layer
    }

    fn project(layers: Vec<Element>) -> Project {
        let mut project = Project::new(
            "Receipt".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Dark,
        )
        .unwrap();
        project.pages[0].sizes[0].replace_legacy_elements(layers.into());
        project
    }

    #[test]
    fn receipt_reports_only_accepted_changes_and_remembers_removed_names() {
        let unchanged = layer("Already manually edited");
        let removed = layer("Old footer");
        let changed = layer("Existing card");
        let added = layer("New banner");
        let before = project(vec![unchanged.clone(), removed.clone(), changed.clone()]);
        let mut committed = changed.clone();
        committed.style.fill = Some("#ff0022".into());
        let mut after = before.clone();
        after.pages[0].sizes[0].replace_legacy_elements(vec![added.clone(), unchanged, committed].into());
        let receipt = RequestChanges::between(&before, &after);
        let actual = receipt
            .layers
            .into_iter()
            .map(|layer| (layer.id, (layer.name, layer.change)))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            actual,
            BTreeMap::from([
                (removed.id, ("Old footer".into(), LayerChange::Removed)),
                (changed.id, ("Existing card".into(), LayerChange::Changed)),
                (added.id, ("New banner".into(), LayerChange::Added)),
            ])
        );
    }

    #[test]
    fn receipt_attributes_direct_css_but_does_not_guess_global_code_effects() {
        let layer = layer("Grid Sweep");
        let mut before = project(vec![layer.clone()]);
        let code = PageCode {
            html: format!("<div data-d=\"{}\"></div>", layer.id),
            ..Default::default()
        };
        before.pages[0].sizes[0].replace_file_code(Some((code.clone()).into()));
        let mut after = before.clone();
        after.pages[0].sizes[0].replace_file_code(Some((PageCode {
            css: "body{background:red}".into(),
            ..code.clone()
        }).into()));
        let global = RequestChanges::between(&before, &after);
        assert!(global.page_code);
        assert!(global.layers.is_empty());
        after.pages[0].sizes[0].replace_file_code(Some((PageCode {
            css: format!("[data-d=\"{}\"]::before{{background:red}}", layer.id),
            ..code
        }).into()));
        let scoped = RequestChanges::between(&before, &after);
        assert_eq!(scoped.layers.len(), 1);
        assert_eq!(scoped.layers[0].id, layer.id);
        assert_eq!(scoped.layers[0].change, LayerChange::Changed);
    }
}
