//! Read-only isolation for the old shared tree. Modern model types do not own overrides.
use super::collect_ids;
#[cfg(feature = "legacy-layout-fixtures")]
use super::{
    LayoutIds, code_ids, materialize, non_element_ids, remap_project_targets,
};
#[cfg(feature = "legacy-layout-fixtures")]
use crate::{Project, ReferenceKind, model::SCHEMA_VERSION};
use crate::{
    Element, ElementLayout, ElementStyle, Error, LinkedDefinition, ProjectStyles, Rect,
    Result, elements::resolved_instance, limits, validation::ensure,
};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

type Overrides = BTreeMap<Uuid, BTreeMap<Uuid, Override>>;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Override {
    text: Option<String>,
    rect: Option<Rect>,
    style: Option<ElementStyle>,
    layout: Option<ElementLayout>,
    hidden: bool,
    dismissed: bool,
    // Saved packing provenance has no bearing on v14 rendering.
    #[serde(rename = "automatic")]
    _automatic: bool,
}

impl Override {
    fn validate(&self, element: &Element, styles: &ProjectStyles) -> Result<()> {
        if let Some(text) = &self.text {
            ensure(
                text.chars().count() <= limits::MAX_PROMPT_CHARS && !text.contains('\0'),
                "Element text is limited to 16,384 characters.",
            )?;
        }
        if let Some(rect) = &self.rect {
            crate::elements::validate_element_rect(rect)?;
        }
        if let Some(style) = &self.style {
            style.validate()?;
            styles.validate_references(&style.references)?;
        }
        if let Some(layout) = &self.layout {
            ensure(
                element.kind.holds_children(),
                "Only a box lays out its children.",
            )?;
            layout.validate()?;
        }
        ensure(
            !self.dismissed || self.hidden,
            "A dismissed element stays hidden in that size.",
        )
    }

    fn apply(&self, element: &mut Element) {
        if let Some(text) = &self.text {
            element.text = text.clone();
        }
        if let Some(rect) = self.rect {
            element.rect = rect;
        }
        if let Some(style) = &self.style {
            element.style = style.clone();
        }
        if let Some(layout) = &self.layout {
            element.layout = layout.clone();
        }
        element.visible &= !self.hidden;
    }
}

fn invalid() -> Error {
    Error("Invalid schema-v14 layout data. The original has not been changed.".into())
}

fn object(value: &mut Value) -> Result<&mut Map<String, Value>> {
    value.as_object_mut().ok_or_else(invalid)
}

fn take(value: &mut Value, key: &str) -> Result<Value> {
    Ok(object(value)?.remove(key).unwrap_or(Value::Null))
}

fn id(value: &Value) -> Result<Uuid> {
    value
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(invalid)
}

fn typed<T: serde::de::DeserializeOwned>(value: Value) -> Result<T> {
    serde_json::from_value(value)
        .map_err(|error| Error(format!("Invalid schema-v14 layout data: {error}")))
}

fn collect_overrides(node: &mut Value, out: &mut Overrides) -> Result<()> {
    let node_id = id(node)?;
    if let Some(raw) = object(node)?.remove("overrides") {
        let values: BTreeMap<Uuid, Override> = typed(raw)?;
        if !values.is_empty() {
            ensure(
                out.insert(node_id, values).is_none(),
                "Element identifiers must be unique.",
            )?;
        }
    }
    if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            collect_overrides(child, out)?;
        }
    }
    Ok(())
}

/// Take only legacy rendering data out of the JSON. Reuse strict modern serde
/// for all shared fields instead of duplicating Project, Page, or Element.
#[cfg(feature = "legacy-layout-fixtures")]
pub fn decode_v14_layouts(mut raw: Value) -> Result<Project> {
    ensure(
        raw.get("schemaVersion").and_then(Value::as_u64)
            == Some(u64::from(super::LEGACY_LAYOUT_SCHEMA_VERSION)),
        "Expected schema v14.",
    )?;
    let mut pages = BTreeMap::new();
    for page in raw
        .get_mut("pages")
        .and_then(Value::as_array_mut)
        .ok_or_else(invalid)?
    {
        let page_id = id(page)?;
        let mut out = Overrides::new();
        let mut elements = object(page)?
            .remove("elements")
            .unwrap_or_else(|| Value::Array(vec![]));
        for node in elements.as_array_mut().ok_or_else(invalid)? {
            collect_overrides(node, &mut out)?;
        }
        let code = take(page, "code")?;
        let sizes = page
            .get_mut("sizes")
            .and_then(Value::as_array_mut)
            .ok_or_else(invalid)?;
        ensure(
            !sizes.is_empty() && sizes.len() <= limits::MAX_PAGE_SIZES,
            "A legacy boundary must have a valid number of sizes.",
        )?;
        for size in &mut *sizes {
            ensure(
                size.get("elements")
                    .is_none_or(|value| value.as_array().is_some_and(Vec::is_empty))
                    && size.get("code").is_none_or(Value::is_null),
                "A schema-v14 boundary cannot already contain independent layout data.",
            )?;
        }
        object(&mut sizes[0])?.insert("elements".into(), elements);
        if !code.is_null() {
            object(&mut sizes[0])?.insert("code".into(), code);
        }
        ensure(
            pages.insert(page_id, out).is_none(),
            "Project identifiers must be unique.",
        )?;
    }
    let mut references = BTreeMap::new();
    if let Some(items) = raw.get_mut("reference").and_then(Value::as_array_mut) {
        for item in items {
            let item_id = id(item)?;
            let Some(kind) = item.get_mut("kind") else {
                continue;
            };
            if kind.get("kind").and_then(Value::as_str) == Some("element") {
                let selected: Option<Uuid> = typed(take(kind, "size")?)?;
                let mut out = Overrides::new();
                collect_overrides(kind.get_mut("element").ok_or_else(invalid)?, &mut out)?;
                ensure(
                    references.insert(item_id, (selected, out)).is_none(),
                    "Project identifiers must be unique.",
                )?;
            }
        }
    }
    if let Some(linked) = raw.get_mut("linked").and_then(Value::as_object_mut) {
        for definition in linked.values_mut() {
            let mut out = Overrides::new();
            collect_overrides(definition.get_mut("master").ok_or_else(invalid)?, &mut out)?;
            ensure(
                out.is_empty(),
                "Per-size overrides live on a copy, not on a linked element.",
            )?;
        }
    }
    raw["schemaVersion"] = SCHEMA_VERSION.into();
    let source: Project = typed(raw)?;
    migrate(source, &pages, &references)
}

#[cfg(feature = "legacy-layout-fixtures")]
fn validate_tree(
    nodes: &[Element],
    source: &Project,
    overrides: &Overrides,
    valid_sizes: Option<&BTreeSet<Uuid>>,
    ids: &mut BTreeSet<Uuid>,
    count: &mut usize,
    depth: usize,
) -> Result<()> {
    for node in nodes {
        ensure(
            depth <= limits::MAX_ELEMENT_DEPTH,
            "Legacy layers are nested too deeply.",
        )?;
        *count += 1;
        ensure(
            *count <= limits::MAX_ELEMENTS,
            "A legacy project contains too many layers.",
        )?;
        ensure(ids.insert(node.id), "Element identifiers must be unique.")?;
        node.validate(source)?;
        if let Some(values) = overrides.get(&node.id) {
            for (size, authored) in values {
                ensure(
                    valid_sizes.is_none_or(|sizes| sizes.contains(size)),
                    "A size override names a size this boundary does not have.",
                )?;
                authored.validate(node, &source.styles)?;
            }
        }
        validate_tree(
            &node.children,
            source,
            overrides,
            valid_sizes,
            ids,
            count,
            depth + 1,
        )?;
    }
    Ok(())
}

fn projected(
    links: &BTreeMap<Uuid, LinkedDefinition>,
    node: &Element,
    size: Option<Uuid>,
    overrides: &Overrides,
    styles: Option<&ProjectStyles>,
    on_synthetic: &mut impl FnMut(&mut [Element]),
) -> Element {
    let linked = node.link.and_then(|id| links.get(&id));
    let mut result = match linked {
        Some(master) => resolved_instance(node, master),
        None => node.clone(),
    };
    if let Some(authored) = size.and_then(|size| overrides.get(&node.id)?.get(&size)) {
        authored.apply(&mut result);
    }
    if let Some(styles) = styles {
        styles.resolve(&mut result.style);
    }
    if linked.is_some() {
        fn resolve_styles(styles: &ProjectStyles, nodes: &mut [Element]) {
            for node in nodes {
                styles.resolve(&mut node.style);
                resolve_styles(styles, &mut node.children);
            }
        }
        // Instance children are synthesised. A legacy override belongs to its
        // actual stored node, even if an old synthetic ID happens to match it.
        if let Some(styles) = styles {
            resolve_styles(styles, &mut result.children);
        }
        on_synthetic(&mut result.children);
    } else {
        result.children = node
            .children
            .iter()
            .map(|child| projected(links, child, size, overrides, styles, on_synthetic))
            .collect();
    }
    result
}

/// P2 allowed old reference overrides to survive a v14-to-v15 save. Convert
/// that reference exactly once, before decoding the strict Phase 3 model.
pub(super) fn freeze_v15_reference(
    kind: &mut Value,
    links: &BTreeMap<Uuid, LinkedDefinition>,
    styles: &ProjectStyles,
    project: Uuid,
    item: Uuid,
) -> Result<()> {
    let selected: Option<Uuid> = typed(take(kind, "size")?)?;
    let mut raw_element = take(kind, "element")?;
    let mut overrides = Overrides::new();
    collect_overrides(&mut raw_element, &mut overrides)?;
    let element: Element = typed(raw_element)?;
    fn validate(nodes: &[Element], styles: &ProjectStyles, overrides: &Overrides) -> Result<()> {
        for node in nodes {
            if let Some(authored) = overrides.get(&node.id) {
                for over in authored.values() {
                    over.validate(node, styles)?;
                }
            }
            validate(&node.children, styles, overrides)?;
        }
        Ok(())
    }
    validate(std::slice::from_ref(&element), styles, &overrides)?;
    let mut reserved = BTreeSet::new();
    collect_ids(std::slice::from_ref(&element), &mut reserved);
    let mut used = reserved.clone();
    let concrete = projected(
        links,
        &element,
        selected,
        &overrides,
        None,
        &mut |children| {
            remap_reference_children(children, project, item, &reserved, &mut used);
        },
    );
    kind["element"] = serde_json::to_value(concrete).map_err(|error| Error(error.to_string()))?;
    Ok(())
}

fn remap_reference_children(
    nodes: &mut [Element],
    project: Uuid,
    item: Uuid,
    reserved: &BTreeSet<Uuid>,
    used: &mut BTreeSet<Uuid>,
) {
    for node in nodes {
        // Legacy children derive only from the top 96 bits of their instance
        // ID, so a reference can otherwise duplicate a layout child. Reference
        // requests name the item, not these virtual IDs. Scope them to the item.
        node.id = (0..=u64::MAX)
            .map(|attempt| super::derived_id(project, item, Uuid::nil(), node.id, attempt))
            .find(|id| !reserved.contains(id) && used.insert(*id))
            .expect("one reference cannot exhaust the UUID space");
        remap_reference_children(&mut node.children, project, item, reserved, used);
    }
}

#[cfg(feature = "legacy-layout-fixtures")]
fn expanded_count(project: &Project, nodes: &[Element]) -> usize {
    fn tree_count(nodes: &[Element]) -> usize {
        nodes
            .iter()
            .map(|node| 1 + tree_count(&node.children))
            .sum()
    }
    nodes
        .iter()
        .map(|node| {
            node.link
                .and_then(|id| project.linked.get(&id))
                .map_or_else(
                    || 1 + expanded_count(project, &node.children),
                    |definition| tree_count(std::slice::from_ref(&definition.master)),
                )
        })
        .sum()
}

#[cfg(feature = "legacy-layout-fixtures")]
fn check_source(
    source: &Project,
    pages: &BTreeMap<Uuid, Overrides>,
    references: &BTreeMap<Uuid, (Option<Uuid>, Overrides)>,
) -> Result<()> {
    let mut non_roots = super::non_element_ids_without_references(source);
    let mut count = 0;
    let mut estimated = 0;
    for page in &source.pages {
        let sizes = page.sizes.iter().map(|size| size.id).collect();
        let roots = &page.base_size().elements();
        validate_tree(
            roots,
            source,
            &pages[&page.id],
            Some(&sizes),
            &mut non_roots,
            &mut count,
            1,
        )?;
        estimated += expanded_count(source, roots) * page.sizes.len();
    }
    for item in &source.reference {
        if let ReferenceKind::Element { element, .. } = &item.kind {
            let roots = std::slice::from_ref(element.as_ref());
            validate_tree(
                roots,
                source,
                &references[&item.id].1,
                None,
                &mut non_roots,
                &mut count,
                1,
            )?;
            estimated += expanded_count(source, roots);
        }
    }
    let limit = limits::MAX_ELEMENTS * limits::MAX_PAGE_SIZES;
    ensure(
        estimated <= limit,
        format!(
            "This project expands to {estimated} layers (limit {limit}). The original has not been changed."
        ),
    )
}

#[cfg(feature = "legacy-layout-fixtures")]
fn migrate(
    source: Project,
    pages: &BTreeMap<Uuid, Overrides>,
    references: &BTreeMap<Uuid, (Option<Uuid>, Overrides)>,
) -> Result<Project> {
    check_source(&source, pages, references)?;
    let mut next = source.clone();
    let fixed = non_element_ids(&source);
    let mut reserved = fixed.clone();
    for page in &source.pages {
        collect_ids(&page.base_size().elements(), &mut reserved);
        reserved.extend(code_ids(page.base_size().code().map(|source| source.as_ref())));
    }
    let mut used = fixed.clone();
    let mut maps = LayoutIds::new();
    let mut bases = BTreeMap::new();
    for (before, after) in source.pages.iter().zip(&mut next.pages) {
        let base = before.base_size();
        bases.insert(before.id, base.id);
        for size in &mut after.sizes {
            let roots = base
                .elements()
                .iter()
                .map(|node| {
                    projected(
                        &source.linked,
                        node,
                        Some(size.id),
                        &pages[&before.id],
                        Some(&source.styles),
                        &mut |_| {},
                    )
                })
                .collect();
            let ids = materialize(
                size,
                roots,
                base.code().map(|source| source.as_ref()),
                source.id,
                before.id,
                size.id == base.id,
                &mut used,
                &reserved,
                &fixed,
            );
            maps.insert((before.id, size.id), ids);
        }
    }
    for item in &mut next.reference {
        if let ReferenceKind::Element { element, .. } = &mut item.kind {
            let (selected, overrides) = &references[&item.id];
            let concrete = projected(
                &source.linked,
                element,
                *selected,
                overrides,
                None,
                &mut |children| {
                    remap_reference_children(children, source.id, item.id, &reserved, &mut used)
                },
            );
            **element = concrete;
        }
    }
    remap_project_targets(&mut next, &maps, &bases);
    next.validate()?;
    Ok(next)
}
