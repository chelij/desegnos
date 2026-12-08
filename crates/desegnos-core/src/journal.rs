use crate::{
    Command,
    element_edit::{ElementPatch, SizeTarget, apply_sized_patch},
    elements::{
        Element, ElementKind, ElementLayout, ElementMeta, ElementOverride, ElementStyle,
        SizingMode,
    },
    model::{Project, Rect},
    validation::ensure,
};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub(crate) struct ReversibleChange {
    pub(crate) page_id: Uuid,
    pub(crate) index: usize,
    pub(crate) before: Element,
    pub(crate) after: Element,
}

fn prepare_change(
    project: &Project,
    command: &Command,
    fixed_only: bool,
) -> Option<(Uuid, usize, Element, Element)> {
    match command {
        Command::MoveElements { moves } => {
            let [movement] = moves.as_slice() else {
                return None;
            };
            if movement.to_parent_id.is_some() || movement.all_sizes {
                return None;
            }
            let page = project.page(movement.to_page_id).ok()?;
            if fixed_only && page.sizes.len() != 1 {
                return None;
            }
            if movement
                .size_id
                .is_some_and(|size_id| size_id != page.base_size_id())
            {
                return None;
            }
            let index = page
                .elements
                .iter()
                .position(|element| element.id == movement.id)?;
            if movement.index != index {
                return None;
            }
            let before = page.elements.get(index)?.clone();
            crate::elements::validate_element_rect(&movement.rect).ok()?;
            let mut after = before.clone();
            after.rect = movement.rect;
            Some((page.id, index, before, after))
        }
        Command::UpdateElements { .. } | Command::TransformCanvas { .. } => {
            let (page_id, patches) = command.geometry_patches()?;
            let [patch] = patches else {
                return None;
            };
            prepare_patch(project, page_id, patch, fixed_only)
        }
        _ => None,
    }
}

fn prepare_patch(
    project: &Project,
    page_id: Uuid,
    patch: &ElementPatch,
    fixed_only: bool,
) -> Option<(Uuid, usize, Element, Element)> {
    if !rect_only_patch(patch) {
        return None;
    }
    let page = project.page(page_id).ok()?;
    if fixed_only && page.sizes.len() != 1 {
        return None;
    }
    if patch
        .size_id
        .is_some_and(|size_id| size_id != page.base_size_id())
        || patch.all_sizes
    {
        return None;
    }
    let index = page.elements.iter().position(|element| element.id == patch.id)?;
    let before = page.elements.get(index)?.clone();
    let mut after = before.clone();
    apply_sized_patch(&mut after, patch.clone(), SizeTarget::Base).ok()?;
    Some((page.id, index, before, after))
}

impl ReversibleChange {
    pub(crate) fn plan(project: &Project, command: &Command) -> Option<Self> {
        let (page_id, index, before, after) = prepare_change(project, command, true)?;
        let page = project.page(page_id).ok()?;
        if !ordinary_fixed_box(project, page, &before) {
            return None;
        }
        Some(Self {
            page_id,
            index,
            before,
            after,
        })
    }

    pub(crate) fn changes_geometry(&self) -> bool {
        rect_bits(self.before.rect) != rect_bits(self.after.rect)
    }

    pub(crate) fn apply(&self, project: &mut Project, forward: bool) -> crate::Result<()> {
        let (expected, target) = if forward {
            (&self.before, &self.after)
        } else {
            (&self.after, &self.before)
        };
        let page = project.page_mut(self.page_id)?;
        let slot = page.elements.get_mut(self.index).ok_or_else(|| {
            crate::Error("The layer order changed before the history step could be applied.".into())
        })?;
        ensure(
            slot.id == expected.id,
            "The layer order changed before the history step could be applied.",
        )?;
        *slot = target.clone();
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ResponsiveChange {
    page_id: Uuid,
    changes: Vec<LayerChange>,
    before_heights: Vec<u32>,
    after_heights: Vec<u32>,
    layouts: usize,
}

#[derive(Debug, Clone)]
struct LayerChange {
    index: usize,
    before: Element,
    after: Element,
}

#[derive(Debug, Clone)]
pub(crate) struct ResponsivePlan {
    page_id: Uuid,
    index: usize,
    before: Element,
    after: Element,
    before_heights: Vec<u32>,
    layouts: usize,
}

impl ResponsivePlan {
    pub(crate) fn plan(project: &Project, command: &Command) -> Option<Self> {
        let (page_id, index, before, after) = prepare_change(project, command, false)?;
        let page = project.page(page_id).ok()?;
        let layouts = page
            .sizes
            .iter()
            .filter(|size| size.width < page.base_size().width)
            .count();
        let narrower = |id| page.size(id).is_some_and(|size| size.width < page.base_size().width);
        if layouts == 0
            || before.rect == after.rect
            || !project.linked.is_empty()
            || page.elements.iter().any(|element| {
                element.id != before.id
                    && (intersects(element.rect, before.rect) || intersects(element.rect, after.rect))
            })
            || !plain_responsive_roots(&page.elements)
            || !page.elements.iter().all(|element| {
                element.overrides.iter().all(|(&id, over)| over.automatic && narrower(id))
            })
        {
            return None;
        }
        if !only_referenced_content(project) {
            return None;
        }
        Some(Self {
            page_id,
            index,
            before,
            after,
            before_heights: page.sizes.iter().map(|size| size.height).collect(),
            layouts,
        })
    }

    pub(crate) fn commit(
        self,
        project: &mut Project,
        previous_revision: u64,
        revision: u64,
        delta_page: Option<Uuid>,
    ) -> crate::Result<(ResponsiveChange, Option<crate::GeometryDelta>)> {
        let page = project.page(self.page_id)?;
        ensure(
            page.elements
                .get(self.index)
                .is_some_and(|element| element.id == self.before.id),
            "The layer order changed before the edit could be applied.",
        )?;
        let old_overrides: Vec<BTreeMap<Uuid, ElementOverride>>;
        {
            let Project { pages, .. } = &mut *project;
            let page = pages
                .iter_mut()
                .find(|page| page.id == self.page_id)
                .ok_or_else(|| crate::Error("This page no longer exists.".into()))?;
            old_overrides = page
                .elements
                .iter_mut()
                .map(|element| std::mem::take(&mut element.overrides))
                .collect();
            page.elements[self.index].rect = self.after.rect;
        }
        project.revision = revision;
        let after_heights = match Self::adapt_page(project, self.page_id) {
            Ok(heights) => heights,
            Err(error) => {
                Self::restore(project, self.page_id, self.index, &self.before, &self.before_heights, &old_overrides);
                project.revision = previous_revision;
                return Err(error);
            }
        };
        let mut changes = Vec::new();
        {
            let page = project.page(self.page_id)?;
            for (index, old) in old_overrides.into_iter().enumerate() {
                let current = &page.elements[index];
                let moved = index == self.index
                    && rect_bits(self.before.rect) != rect_bits(current.rect);
                let overrides = !same_overrides(&old, &current.overrides);
                if moved || overrides {
                    let after = current.clone();
                    let mut before = after.clone();
                    before.overrides = old;
                    if index == self.index {
                        before.rect = self.before.rect;
                    }
                    changes.push(LayerChange {
                        index,
                        before,
                        after,
                    });
                }
            }
        }
        let validation = (|| -> crate::Result<()> {
            let page = project.page(self.page_id)?;
            let sizes: BTreeSet<Uuid> = page.sizes.iter().map(|size| size.id).collect();
            for size in &page.sizes {
                size.validate()?;
            }
            for change in &changes {
                ensure(
                    change.after.overrides.keys().all(|size| sizes.contains(size)),
                    "A size override names a size this boundary does not have.",
                )?;
                change.after.validate(project)?;
            }
            Ok(())
        })();
        if let Err(error) = validation {
            Self::restore_changes(project, self.page_id, &changes, &self.before_heights);
            project.revision = previous_revision;
            return Err(error);
        }
        let page = project.page(self.page_id)?;
        let delta = if delta_page == Some(self.page_id) && self.before_heights == after_heights {
            let limit = (page.elements.len() / 4).clamp(1, 64);
            (changes.len() <= limit).then(|| {
                crate::GeometryDelta::from_changes(
                    project.id,
                    previous_revision,
                    revision,
                    self.page_id,
                    changes
                        .iter()
                        .map(|change| (change.index, change.after.clone()))
                        .collect(),
                )
            })
        } else {
            None
        };
        Ok((
            ResponsiveChange {
                page_id: self.page_id,
                changes,
                before_heights: self.before_heights,
                after_heights,
                layouts: self.layouts,
            },
            delta,
        ))
    }

    fn adapt_page(project: &mut Project, page_id: Uuid) -> crate::Result<Vec<u32>> {
        let Project { pages, styles, .. } = &mut *project;
        let page = pages
            .iter_mut()
            .find(|page| page.id == page_id)
            .ok_or_else(|| crate::Error("This page no longer exists.".into()))?;
        crate::adapt::adapt_narrower_sizes(page, styles)?;
        Ok(page.sizes.iter().map(|size| size.height).collect())
    }

    fn restore(
        project: &mut Project,
        page_id: Uuid,
        index: usize,
        before: &Element,
        heights: &[u32],
        old_overrides: &[BTreeMap<Uuid, ElementOverride>],
    ) {
        let Ok(page) = project.page_mut(page_id) else {
            return;
        };
        if let Some(slot) = page.elements.get_mut(index) {
            slot.rect = before.rect;
        }
        for (element, old) in page.elements.iter_mut().zip(old_overrides) {
            element.overrides = old.clone();
        }
        for (size, height) in page.sizes.iter_mut().zip(heights) {
            size.height = *height;
        }
    }

    fn restore_changes(
        project: &mut Project,
        page_id: Uuid,
        changes: &[LayerChange],
        heights: &[u32],
    ) {
        let Ok(page) = project.page_mut(page_id) else {
            return;
        };
        for change in changes {
            if let Some(slot) = page.elements.get_mut(change.index) {
                *slot = change.before.clone();
            }
        }
        for (size, height) in page.sizes.iter_mut().zip(heights) {
            size.height = *height;
        }
    }
}

impl ResponsiveChange {
    pub(crate) fn page_id(&self) -> Uuid {
        self.page_id
    }

    pub(crate) fn geometry_delta(
        &self,
        project_id: Uuid,
        previous_revision: u64,
        revision: u64,
        forward: bool,
        limit: usize,
    ) -> Option<crate::GeometryDelta> {
        if self.before_heights != self.after_heights || self.changes.len() > limit {
            return None;
        }
        Some(crate::GeometryDelta::from_changes(
            project_id,
            previous_revision,
            revision,
            self.page_id,
            self.changes
                .iter()
                .map(|change| {
                    (
                        change.index,
                        if forward {
                            change.after.clone()
                        } else {
                            change.before.clone()
                        },
                    )
                })
                .collect(),
        ))
    }

    pub(crate) fn apply(&self, project: &mut Project, forward: bool) -> crate::Result<()> {
        let page = project.page_mut(self.page_id)?;
        ensure(
            page.sizes.len() == self.before_heights.len()
                && page.sizes.len() == self.after_heights.len(),
            "The boundary sizes changed before this history step could be applied.",
        )?;
        ensure(
            self.changes.iter().all(|change| {
                page.elements.get(change.index).is_some_and(|slot| {
                    slot.id == change.before.id && slot.id == change.after.id
                })
            }),
            "The layer order changed before the history step could be applied.",
        )?;
        for change in &self.changes {
            let target = if forward { &change.after } else { &change.before };
            page.elements[change.index] = target.clone();
        }
        let heights = if forward {
            &self.after_heights
        } else {
            &self.before_heights
        };
        for (size, height) in page.sizes.iter_mut().zip(heights) {
            size.height = *height;
        }
        Ok(())
    }

    pub(crate) fn layouts(&self) -> usize {
        self.layouts
    }

    pub(crate) fn changed_layers(&self) -> usize {
        self.changes.len()
    }
}

fn intersects(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width
        && a.y < b.y + b.height && b.y < a.y + a.height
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

fn same_overrides(
    a: &BTreeMap<Uuid, ElementOverride>,
    b: &BTreeMap<Uuid, ElementOverride>,
) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|((a_key, a), (b_key, b))| {
            a_key == b_key
                && a == b
                && a.rect.map(rect_bits) == b.rect.map(rect_bits)
                && a.layout.as_ref().and_then(layout_bits)
                    == b.layout.as_ref().and_then(layout_bits)
                && a.style
                    .as_ref()
                    .and_then(|style| style.sizing.min_width)
                    .map(f64::to_bits)
                    == b.style
                        .as_ref()
                        .and_then(|style| style.sizing.min_width)
                        .map(f64::to_bits)
                && a.style
                    .as_ref()
                    .map(|style| style.text_style.size.to_bits())
                    == b.style
                        .as_ref()
                        .map(|style| style.text_style.size.to_bits())
        })
}

fn plain_responsive_roots(elements: &[Element]) -> bool {
    elements.iter().all(|element| {
        matches!(
            element.kind,
            ElementKind::Box | ElementKind::Ellipse | ElementKind::Line
        ) && element.link.is_none()
            && element.children.is_empty()
            && element.text.is_empty()
            && element.image.is_none()
            && element.url.is_none()
            && element.meta == ElementMeta::default()
            && element.layout.is_free()
            && element.style.sizing.width == SizingMode::Fixed
            && element.style.sizing.height == SizingMode::Fixed
    })
}

pub(crate) fn rect_only_patch(patch: &ElementPatch) -> bool {
    let ElementPatch {
        id: _,
        rect,
        rotation,
        style,
        text,
        image,
        url,
        layout,
        visible,
        locked,
        name,
        linked_name,
        input_type,
        options,
        language,
        source,
        picture_data_uri,
        size_id: _,
        all_sizes: _,
        dismissed,
    } = patch;
    rect.is_some()
        && rotation.is_none()
        && style.is_none()
        && text.is_none()
        && image.is_none()
        && url.is_none()
        && layout.is_none()
        && visible.is_none()
        && locked.is_none()
        && name.is_none()
        && linked_name.is_none()
        && input_type.is_none()
        && options.is_none()
        && language.is_none()
        && source.is_none()
        && picture_data_uri.is_none()
        && dismissed.is_none()
}

fn ordinary_fixed_box(project: &Project, page: &crate::model::Page, element: &Element) -> bool {
    let fixed = |sizing: &crate::elements::ElementSizing| {
        sizing.width == SizingMode::Fixed && sizing.height == SizingMode::Fixed
    };
    if page.sizes.len() != 1
        || !project.linked.is_empty()
        || element.kind != ElementKind::Box
        || element.link.is_some()
        || !element.children.is_empty()
        || !element.text.is_empty()
        || element.image.is_some()
        || element.url.is_some()
        || !element.overrides.is_empty()
        || element.meta != ElementMeta::default()
        || !element.layout.is_free()
        || !fixed(&element.style.sizing)
    {
        return false;
    }
    only_referenced_content(project)
}

fn only_referenced_content(project: &Project) -> bool {
    if project.pages.iter().any(|page| has_fit(&page.elements)) {
        return false;
    }
    let used = project.referenced_picture_ids();
    project.pictures.keys().all(|id| used.contains(id))
        && project.imported_identity.as_ref().is_none_or(|identity| {
            identity.assets.iter().all(|asset| used.contains(&asset.id))
                && identity.photos.iter().all(|photo| used.contains(&photo.id))
        })
}

fn has_fit(elements: &[Element]) -> bool {
    fn fits(style: &ElementStyle) -> bool {
        style.sizing.width == SizingMode::Fit || style.sizing.height == SizingMode::Fit
    }
    elements.iter().any(|element| {
        fits(&element.style)
            || element
                .overrides
                .values()
                .any(|over| over.style.as_ref().is_some_and(fits))
            || has_fit(&element.children)
    })
}
