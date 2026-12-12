use crate::{
    Command, Element, ElementLayout, ElementOverride, ElementPatch, ElementStyle, Page, Project,
    Rect, Result, validation::ensure,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GeometryDelta {
    pub project_id: Uuid,
    pub previous_revision: u64,
    pub revision: u64,
    pub page_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_id: Option<Uuid>,
    pub changes: Vec<GeometryChange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dense: Option<DenseGeometryPage>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DenseGeometryPage {
    sizes: Vec<Uuid>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GeometryChange {
    index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    element: Option<Element>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rect: Option<Rect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    overrides: Vec<OverrideChange>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum OverrideChange {
    Rect { size_id: Uuid, rect: Option<Rect> },
    Replace {
        size_id: Uuid,
        replace: Option<ElementOverride>,
    },
}

impl OverrideChange {
    fn size_id(&self) -> Uuid {
        match self {
            Self::Rect { size_id, .. } | Self::Replace { size_id, .. } => *size_id,
        }
    }
}

impl GeometryChange {
    fn element(index: usize, element: Element) -> Self {
        Self {
            index,
            element: Some(element),
            id: None,
            rect: None,
            overrides: Vec::new(),
        }
    }

    fn root(index: usize, id: Uuid, overrides: Vec<OverrideChange>) -> Self {
        Self {
            index,
            element: None,
            id: Some(id),
            rect: None,
            overrides,
        }
    }

    fn layout_rect(index: usize, id: Uuid, rect: Rect) -> Self {
        Self {
            index,
            element: None,
            id: Some(id),
            rect: Some(rect),
            overrides: Vec::new(),
        }
    }
}

impl Command {
    pub(crate) fn geometry_patches(&self) -> Option<(Uuid, &[ElementPatch])> {
        match self {
            Self::UpdateElements { page_id, patches } => Some((*page_id, patches)),
            Self::TransformCanvas {
                elements,
                reference,
            } if reference.is_empty() => {
                let [(page, patches)] = elements.as_slice() else {
                    return None;
                };
                Some((*page, patches))
            }
            _ => None,
        }
    }

    pub fn geometry_page(&self) -> Option<Uuid> {
        if let Some((page, patches)) = self.geometry_patches() {
            return rectangles(patches).then_some(page);
        }
        let Self::MoveElements { moves } = self else {
            return None;
        };
        let page = moves.first()?.to_page_id;
        moves
            .iter()
            .all(|m| m.to_page_id == page && m.to_parent_id.is_none())
            .then_some(page)
    }
}

fn rectangles(patches: &[ElementPatch]) -> bool {
    !patches.is_empty() && patches.iter().all(crate::journal::rect_only_patch)
}

impl GeometryDelta {
    pub(crate) fn layout_rects(
        project_id: Uuid,
        previous_revision: u64,
        revision: u64,
        page_id: Uuid,
        size: Uuid,
        rects: impl IntoIterator<Item = (usize, Uuid, Rect)>,
    ) -> Self {
        Self {
            project_id,
            previous_revision,
            revision,
            page_id,
            size_id: Some(size),
            changes: rects.into_iter().map(|(index, id, rect)| GeometryChange::layout_rect(index, id, rect)).collect(),
            dense: None,
        }
    }

    pub(crate) fn single(
        project_id: Uuid,
        previous_revision: u64,
        revision: u64,
        page_id: Uuid,
        index: Option<usize>,
        element: Element,
    ) -> Self {
        let changes: Vec<GeometryChange> = index
            .map(|index| GeometryChange::element(index, element))
            .into_iter()
            .collect();
        Self {
            project_id,
            previous_revision,
            revision,
            page_id,
            size_id: None,
            changes,
            dense: None,
        }
    }

    pub(crate) fn from_changes(
        project_id: Uuid,
        previous_revision: u64,
        revision: u64,
        page_id: Uuid,
        changes: Vec<(usize, Element)>,
    ) -> Self {
        Self {
            project_id,
            previous_revision,
            revision,
            page_id,
            size_id: None,
            changes: changes
                .into_iter()
                .map(|(index, element)| GeometryChange::element(index, element))
                .collect(),
            dense: None,
        }
    }

    pub fn has_changes(&self) -> bool {
        !self.changes.is_empty() || self.dense.is_some()
    }

    pub(crate) fn is_dense(&self) -> bool {
        self.dense.is_some()
    }

    pub(crate) fn between(page_id: Uuid, before: &Project, after: &Project) -> Option<Self> {
        if before.revision.checked_add(1) != Some(after.revision)
            || !same_non_page_content(before, after)
            || before.pages.len() != after.pages.len()
        {
            return None;
        }
        if before.independent_layouts() {
            return Self::between_layouts(page_id, before, after);
        }
        let mut changes = None;
        let mut dense = None;
        for (old, new) in before.pages.iter().zip(&after.pages) {
            if old.id != page_id {
                if old != new || !same_geometry(&old.elements, &new.elements) {
                    return None;
                }
                continue;
            }
            let Page {
                id,
                name,
                path,
                included,
                output,
                sizes,
                background,
                appearance,
                elements,
                code,
            } = old;
            if id != &new.id
                || name != &new.name
                || path != &new.path
                || included != &new.included
                || output != &new.output
                || sizes != &new.sizes
                || background != &new.background
                || appearance != &new.appearance
                || code != &new.code
                || elements.len() != new.elements.len()
            {
                return None;
            }
            let limit = (elements.len() / 4).clamp(1, 64);
            let mut page_changes = Vec::new();
            let mut exceeds_sparse = false;
            for (index, (a, b)) in elements.iter().zip(&new.elements).enumerate() {
                if a.id != b.id {
                    return None;
                }
                if a != b || !same_geometry(std::slice::from_ref(a), std::slice::from_ref(b)) {
                    if page_changes.len() == limit {
                        exceeds_sparse = true;
                        break;
                    }
                    page_changes.push(GeometryChange::element(index, b.clone()));
                }
            }
            if exceeds_sparse {
                page_changes.clear();
                let mut fallback = 0;
                for (index, (a, b)) in elements.iter().zip(&new.elements).enumerate() {
                    if a.id != b.id {
                        return None;
                    }
                    if a == b && same_geometry(std::slice::from_ref(a), std::slice::from_ref(b)) {
                        continue;
                    }
                    if same_root_without_overrides(a, b) {
                        let overrides = override_changes(&a.overrides, &b.overrides);
                        if !overrides.is_empty() {
                            page_changes.push(GeometryChange::root(index, b.id, overrides));
                            continue;
                        }
                    }
                    fallback += 1;
                    if fallback > limit {
                        return None;
                    }
                    page_changes.push(GeometryChange::element(index, b.clone()));
                }
                dense = Some(DenseGeometryPage {
                    sizes: sizes.iter().map(|size| size.id).collect(),
                });
            }
            changes = Some(page_changes);
        }
        Some(Self {
            project_id: after.id,
            previous_revision: before.revision,
            revision: after.revision,
            page_id,
            size_id: None,
            changes: changes?,
            dense,
        })
    }

    fn between_layouts(page_id: Uuid, before: &Project, after: &Project) -> Option<Self> {
        let mut affected = None;
        for (old, new) in before.pages.iter().zip(&after.pages) {
            if old.id != new.id
                || old.name != new.name || old.path != new.path || old.included != new.included
                || old.output != new.output || old.background != new.background
                || old.appearance != new.appearance || old.code != new.code
                || old.elements != new.elements || old.sizes.len() != new.sizes.len()
            {
                return None;
            }
            for (old_size, new_size) in old.sizes.iter().zip(&new.sizes) {
                if old_size.id != new_size.id || old_size.label != new_size.label
                    || old_size.kind != new_size.kind || old_size.width != new_size.width
                    || old_size.height != new_size.height || old_size.x.to_bits() != new_size.x.to_bits()
                    || old_size.y.to_bits() != new_size.y.to_bits()
                    || old_size.code != new_size.code
                {
                    return None;
                }
                if old_size.elements.ptr_eq(&new_size.elements) {
                    continue;
                }
                if old_size.elements.len() != new_size.elements.len() {
                    return None;
                }
                let limit = (old_size.elements.len() / 4).clamp(1, 64);
                let mut changes = Vec::new();
                for (index, (a, b)) in old_size.elements.iter().zip(&new_size.elements).enumerate() {
                    if !same_layout_tree(a, b) {
                        return None;
                    }
                    if a != b || !same_geometry(std::slice::from_ref(a), std::slice::from_ref(b)) {
                        if changes.len() >= limit {
                            return None;
                        }
                        changes.push(GeometryChange::element(index, b.clone()));
                    }
                }
                if !changes.is_empty()
                    && (old.id != page_id || affected.replace((old_size.id, changes)).is_some())
                {
                    return None;
                }
            }
        }
        let (size_id, changes) = affected?;
        Some(Self {
            project_id: after.id,
            previous_revision: before.revision,
            revision: after.revision,
            page_id,
            size_id: Some(size_id),
            changes,
            dense: None,
        })
    }

    pub(crate) fn apply(self, project: &mut Project) -> Result<()> {
        let Self {
            project_id,
            previous_revision,
            revision,
            page_id,
            size_id,
            changes,
            dense,
        } = self;
        ensure(
            project.id == project_id
                && project.revision == previous_revision
                && project.revision.checked_add(1) == Some(revision),
            "The project changed before the geometry update could be applied.",
        )?;
        if project.independent_layouts() {
            let size = size_id.ok_or_else(|| crate::Error("The geometry update does not name its layout.".into()))?;
            ensure(dense.is_none(), "A layout geometry update cannot carry shared overrides.")?;
            let roots = &project.page(page_id)?.size(size)
                .ok_or_else(|| crate::Error("The layout no longer exists.".into()))?.elements;
            let mut previous_index = None;
            let mut replacement_ids = BTreeSet::new();
            let mut replacement_count = 0;
            for change in &changes {
                let compatible = roots.get(change.index).is_some_and(|old| {
                    match (&change.element, change.id, change.rect) {
                        (Some(new), None, None) => {
                            same_layout_tree(old, new)
                                && crate::elements::validate_elements(
                                    std::slice::from_ref(new), project, &BTreeSet::new(),
                                    &mut replacement_ids, &mut replacement_count,
                                ).is_ok()
                        }
                        (None, Some(id), Some(rect)) => old.id == id
                            && crate::elements::validate_element_rect(&rect).is_ok(),
                        _ => false,
                    }
                });
                ensure(
                    previous_index.is_none_or(|index| index < change.index)
                        && change.overrides.is_empty() && compatible,
                    "The layout or layer order changed before the geometry update could be applied.",
                )?;
                previous_index = Some(change.index);
            }
            let roots = project.edit_roots_mut(page_id, Some(size), [])?;
            for change in changes {
                if let Some(element) = change.element {
                    roots[change.index] = element;
                } else {
                    roots[change.index].rect = change.rect.expect("validated layout change");
                }
            }
            project.revision = revision;
            return Ok(());
        }
        ensure(size_id.is_none(), "This project does not have independent layouts.")?;
        let page = project.page_mut(page_id)?;
        if let Some(dense) = &dense {
            ensure(
                dense.sizes.len() == page.sizes.len()
                    && page
                        .sizes
                        .iter()
                        .zip(&dense.sizes)
                        .all(|(size, id)| size.id == *id),
                "The boundary sizes changed before the geometry update could be applied.",
            )?;
        }
        let mut previous_index = None;
        for change in &changes {
            ensure(change.rect.is_none(), "A legacy geometry update cannot carry a layout rectangle.")?;
            ensure(
                previous_index.is_none_or(|index| index < change.index),
                "The layer order changed before the geometry update could be applied.",
            )?;
            let Some(element) = page.elements.get(change.index) else {
                return Err(crate::Error(
                    "The layer order changed before the geometry update could be applied.".into(),
                ));
            };
            match (&change.element, change.id, change.overrides.as_slice()) {
                (Some(new), None, []) => ensure(
                    element.id == new.id,
                    "The layer order changed before the geometry update could be applied.",
                )?,
                (None, Some(id), overrides) if !overrides.is_empty() => {
                    ensure(
                        dense.is_some(),
                        "The geometry update mixes incompatible change records.",
                    )?;
                    ensure(
                        element.id == id,
                        "The layer order changed before the geometry update could be applied.",
                    )?;
                    let mut previous_size = None;
                    for over in overrides {
                        let size_id = over.size_id();
                        ensure(
                            previous_size.is_none_or(|previous| previous < size_id),
                            "The geometry update mixes incompatible change records.",
                        )?;
                        previous_size = Some(size_id);
                        ensure(
                            page.sizes.iter().any(|size| size.id == size_id),
                            "A size override names a size this boundary does not have.",
                        )?;
                        if !matches!(
                            over,
                            OverrideChange::Replace {
                                replace: Some(_),
                                ..
                            }
                        ) {
                            ensure(
                                element.overrides.contains_key(&size_id),
                                "The geometry update names an override that is no longer present.",
                            )?;
                        }
                    }
                }
                _ => {
                    return Err(crate::Error(
                        "The geometry update mixes incompatible change records.".into(),
                    ));
                }
            }
            previous_index = Some(change.index);
        }
        for change in changes {
            let Some(element) = page.elements.get_mut(change.index) else {
                return Err(crate::Error(
                    "The layer order changed before the geometry update could be applied.".into(),
                ));
            };
            if let Some(new) = change.element {
                *element = new;
                continue;
            }
            for over in change.overrides {
                match over {
                    OverrideChange::Rect { size_id, rect } => {
                        let Some(target) = element.overrides.get_mut(&size_id) else {
                            return Err(crate::Error(
                                "The geometry update names an override that is no longer present."
                                    .into(),
                            ));
                        };
                        target.rect = rect;
                    }
                    OverrideChange::Replace { size_id, replace } => match replace {
                        Some(value) => {
                            element.overrides.insert(size_id, value);
                        }
                        None => {
                            element.overrides.remove(&size_id);
                        }
                    },
                }
            }
        }
        project.revision = revision;
        Ok(())
    }
}

fn same_layout_tree(a: &Element, b: &Element) -> bool {
    a.id == b.id
        && a.link == b.link
        && b.overrides.is_empty()
        && crate::elements::validate_element_rect(&b.rect).is_ok()
        && a.children.len() == b.children.len()
        && a.children.iter().zip(&b.children).all(|(a, b)| same_layout_tree(a, b))
}

fn rect_bits(rect: Rect) -> [u64; 4] {
    [rect.x, rect.y, rect.width, rect.height].map(f64::to_bits)
}

fn layout_bits(layout: &ElementLayout) -> Option<[u64; 2]> {
    match layout {
        ElementLayout::Free => None,
        ElementLayout::Stack { gap, padding, .. }
        | ElementLayout::Grid { gap, padding, .. } => Some([gap.to_bits(), padding.to_bits()]),
    }
}

fn style_bits(style: &ElementStyle) -> Option<u64> {
    style.sizing.min_width.map(f64::to_bits)
}

fn same_root_without_overrides(a: &Element, b: &Element) -> bool {
    let Element {
        id,
        kind,
        name,
        link,
        rect,
        rotation,
        visible,
        locked,
        style,
        text,
        image,
        url,
        layout,
        overrides: _,
        children,
        meta,
    } = a;
    id == &b.id
        && kind == &b.kind
        && name == &b.name
        && link == &b.link
        && rect_bits(*rect) == rect_bits(b.rect)
        && rotation == &b.rotation
        && visible == &b.visible
        && locked == &b.locked
        && style == &b.style
        && style_bits(style) == style_bits(&b.style)
        && text == &b.text
        && image == &b.image
        && url == &b.url
        && layout == &b.layout
        && layout_bits(layout) == layout_bits(&b.layout)
        && children == &b.children
        && same_geometry(children, &b.children)
        && meta == &b.meta
}

fn same_override(a: &ElementOverride, b: &ElementOverride) -> bool {
    a == b
        && a.rect.map(rect_bits) == b.rect.map(rect_bits)
        && a.layout.as_ref().and_then(layout_bits) == b.layout.as_ref().and_then(layout_bits)
        && a.style.as_ref().and_then(style_bits) == b.style.as_ref().and_then(style_bits)
}

fn same_override_without_rect(a: &ElementOverride, b: &ElementOverride) -> bool {
    a.text == b.text
        && a.automatic == b.automatic
        && a.style == b.style
        && a.style.as_ref().and_then(style_bits) == b.style.as_ref().and_then(style_bits)
        && a.layout == b.layout
        && a.layout.as_ref().and_then(layout_bits) == b.layout.as_ref().and_then(layout_bits)
        && a.hidden == b.hidden
        && a.dismissed == b.dismissed
}

fn override_changes(
    before: &BTreeMap<Uuid, ElementOverride>,
    after: &BTreeMap<Uuid, ElementOverride>,
) -> Vec<OverrideChange> {
    let mut changes = Vec::new();
    for (size_id, old) in before {
        match after.get(size_id) {
            None => changes.push(OverrideChange::Replace {
                size_id: *size_id,
                replace: None,
            }),
            Some(new) if !same_override(old, new) => {
                changes.push(if same_override_without_rect(old, new) {
                    OverrideChange::Rect {
                        size_id: *size_id,
                        rect: new.rect,
                    }
                } else {
                    OverrideChange::Replace {
                        size_id: *size_id,
                        replace: Some(new.clone()),
                    }
                });
            }
            Some(_) => {}
        }
    }
    for (size_id, new) in after {
        if !before.contains_key(size_id) {
            changes.push(OverrideChange::Replace {
                size_id: *size_id,
                replace: Some(new.clone()),
            });
        }
    }
    changes.sort_by_key(OverrideChange::size_id);
    changes
}

fn same_non_page_content(a: &Project, b: &Project) -> bool {
    let Project {
        styles,
        schema_version,
        template,
        id,
        name,
        revision: _,
        appearance,
        show_grid,
        grid_settings,
        generation_mode,
        home_page_id,
        pages: _,
        brief,
        imported_identity,
        pictures,
        reference,
        pointers,
        linked,
        requests,
        views,
        decisions,
        exceptions,
        applied_job_ids,
        latest_generation,
        last_export,
    } = a;
    styles == &b.styles
        && schema_version == &b.schema_version
        && template == &b.template
        && id == &b.id
        && name == &b.name
        && appearance == &b.appearance
        && show_grid == &b.show_grid
        && grid_settings == &b.grid_settings
        && generation_mode == &b.generation_mode
        && home_page_id == &b.home_page_id
        && brief == &b.brief
        && imported_identity == &b.imported_identity
        && pictures.len() == b.pictures.len()
        && pictures
            .iter()
            .zip(&b.pictures)
            .all(|((a_id, a), (b_id, b))| a_id == b_id && (std::sync::Arc::ptr_eq(a, b) || a == b))
        && reference == &b.reference
        && pointers == &b.pointers
        && linked == &b.linked
        && linked.values().zip(b.linked.values()).all(|(a, b)| {
            same_geometry(
                std::slice::from_ref(&a.master),
                std::slice::from_ref(&b.master),
            )
        })
        && requests == &b.requests
        && views == &b.views
        && decisions == &b.decisions
        && exceptions == &b.exceptions
        && applied_job_ids == &b.applied_job_ids
        && latest_generation == &b.latest_generation
        && last_export == &b.last_export
}

fn same_geometry(a: &[Element], b: &[Element]) -> bool {
    a.iter().zip(b).all(|(a, b)| {
        rect_bits(a.rect) == rect_bits(b.rect)
            && a.overrides
                .values()
                .zip(b.overrides.values())
                .all(|(a, b)| {
                    a.rect.map(rect_bits) == b.rect.map(rect_bits)
                        && a.layout.as_ref().and_then(layout_bits)
                            == b.layout.as_ref().and_then(layout_bits)
                        && a.style.as_ref().and_then(style_bits)
                            == b.style.as_ref().and_then(style_bits)
                })
            && same_geometry(&a.children, &b.children)
    })
}
