use crate::{Command, Element, ElementPatch, Project, Rect, Result, validation::ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GeometryDelta {
    pub project_id: Uuid,
    pub previous_revision: u64,
    pub revision: u64,
    pub page_id: Uuid,
    pub size_id: Uuid,
    pub changes: Vec<GeometryChange>,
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
}

impl GeometryChange {
    fn element(index: usize, element: Element) -> Self {
        Self {
            index,
            element: Some(element),
            id: None,
            rect: None,
        }
    }

    fn layout_rect(index: usize, id: Uuid, rect: Rect) -> Self {
        Self {
            index,
            element: None,
            id: Some(id),
            rect: Some(rect),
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
    !patches.is_empty() && patches.iter().all(rect_only_patch)
}

pub(crate) fn rect_only_patch(patch: &ElementPatch) -> bool {
    let ElementPatch {
        id: _,
        rect,
        document_before,
        document_style_containers,
        rotation,
        style,
        text,
        image,
        url,
        layout,
        visible,
        locked,
        aspect_ratio_locked,
        name,
        linked_name,
        input_type,
        options,
        language,
        source,
        path,
        picture_data_uri,
        image_source,
        size_id: _,
    } = patch;
    rect.is_some() && document_before.is_none() && document_style_containers.is_none()
        && rotation.is_none()
        && style.is_none()
        && text.is_none()
        && image.is_none()
        && url.is_none()
        && layout.is_none()
        && visible.is_none()
        && locked.is_none()
        && aspect_ratio_locked.is_none()
        && name.is_none()
        && linked_name.is_none()
        && input_type.is_none()
        && options.is_none()
        && language.is_none()
        && path.is_none()
        && source.is_none()
        && picture_data_uri.is_none()
        && image_source.is_none()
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
            size_id: size,
            changes: rects
                .into_iter()
                .map(|(index, id, rect)| GeometryChange::layout_rect(index, id, rect))
                .collect(),
        }
    }

    pub fn has_changes(&self) -> bool {
        !self.changes.is_empty()
    }

    pub(crate) fn between(page_id: Uuid, before: &Project, after: &Project) -> Option<Self> {
        if before.revision.checked_add(1) != Some(after.revision)
            || !same_non_page_content(before, after)
            || before.pages.len() != after.pages.len()
        {
            return None;
        }
        let mut affected = None;
        for (old, new) in before.pages.iter().zip(&after.pages) {
            if old.id != new.id
                || old.name != new.name
                || old.path != new.path
                || old.included != new.included
                || old.output != new.output
                || old.background != new.background
                || old.appearance != new.appearance
                || old.sizes.len() != new.sizes.len()
            {
                return None;
            }
            for (old_size, new_size) in old.sizes.iter().zip(&new.sizes) {
                if old_size.id != new_size.id
                    || old_size.label != new_size.label
                    || old_size.kind != new_size.kind
                    || old_size.width != new_size.width
                    || old_size.height != new_size.height
                    || old_size.x.to_bits() != new_size.x.to_bits()
                    || old_size.y.to_bits() != new_size.y.to_bits()
                    || old_size.code() != new_size.code()
                {
                    return None;
                }
                if old_size.elements().ptr_eq(&new_size.elements()) {
                    continue;
                }
                if old_size.elements().len() != new_size.elements().len() {
                    return None;
                }
                let limit = (old_size.elements().len() / 4).clamp(1, 64);
                let mut changes = Vec::new();
                for (index, (a, b)) in old_size.elements().iter().zip(new_size.elements()).enumerate()
                {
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
            size_id,
            changes,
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
        } = self;
        ensure(
            project.id == project_id
                && project.revision == previous_revision
                && project.revision.checked_add(1) == Some(revision),
            "The project changed before the geometry update could be applied.",
        )?;
        let roots = &project
            .page(page_id)?
            .size(size_id)
            .ok_or_else(|| crate::Error("The layout no longer exists.".into()))?
            .elements();
        let mut previous_index = None;
        let mut replacement_ids = BTreeSet::new();
        let mut replacement_count = 0;
        for change in &changes {
            let compatible = roots.get(change.index).is_some_and(|old| {
                match (&change.element, change.id, change.rect) {
                    (Some(new), None, None) => {
                        same_layout_tree(old, new)
                            && crate::elements::validate_elements(
                                std::slice::from_ref(new),
                                project,
                                &mut replacement_ids,
                                &mut replacement_count,
                            )
                            .is_ok()
                    }
                    (None, Some(id), Some(rect)) => {
                        old.id == id
                            && crate::elements::validate_element_rect(&rect).is_ok()
                            && old
                                .style
                                .artwork_transform
                                .is_none_or(|m| m.fits(rect.width, rect.height))
                    }
                    _ => false,
                }
            });
            ensure(
                previous_index.is_none_or(|index| index < change.index) && compatible,
                "The layout or layer order changed before the geometry update could be applied.",
            )?;
            previous_index = Some(change.index);
        }
        let roots = project.edit_roots_mut(page_id, Some(size_id), [])?;
        for change in changes {
            if let Some(element) = change.element {
                roots[change.index] = element;
            } else {
                roots[change.index].rect = change.rect.expect("validated layout change");
            }
        }
        project.revision = revision;
        Ok(())
    }
}

fn same_layout_tree(a: &Element, b: &Element) -> bool {
    a.id == b.id
        && a.link == b.link
        && crate::elements::validate_element_rect(&b.rect).is_ok()
        && a.children.len() == b.children.len()
        && a.children
            .iter()
            .zip(&b.children)
            .all(|(a, b)| same_layout_tree(a, b))
}

fn rect_bits(rect: Rect) -> [u64; 4] {
    [rect.x, rect.y, rect.width, rect.height].map(f64::to_bits)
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
        ruler_guides,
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
        document_layer_notes,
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
        && ruler_guides == &b.ruler_guides
        && generation_mode == &b.generation_mode
        && home_page_id == &b.home_page_id
        && brief == &b.brief
        && imported_identity == &b.imported_identity
        && pictures.len() == b.pictures.len()
        && pictures
            .iter()
            .zip(&b.pictures)
            .all(|((a_id, a), (b_id, b))| a_id == b_id && (a.ptr_eq(b) || a == b))
        && reference == &b.reference
        && pointers == &b.pointers
        && linked == &b.linked
        && linked.values().zip(b.linked.values()).all(|(a, b)| {
            same_geometry(
                std::slice::from_ref(&a.master),
                std::slice::from_ref(&b.master),
            )
        })
        && document_layer_notes == &b.document_layer_notes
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
        rect_bits(a.rect) == rect_bits(b.rect) && same_geometry(&a.children, &b.children)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, ArtworkTransform, CanvasTemplate, ElementKind, Project, Rect};

    #[test]
    fn geometry_delta_rejects_synthetic_rect_violating_artwork_transform() {
        let mut project = Project::untitled(
            "DeltaPerspective".into(),
            Appearance::Light,
            CanvasTemplate::Website,
        )
        .unwrap();
        let page_id = project.home_page_id;
        let size_id = project.page(page_id).unwrap().base_size_id();
        let mut el = crate::empty_element(
            ElementKind::Box,
            Rect {
                x: 10.0,
                y: 10.0,
                width: 100.0,
                height: 100.0,
            },
        );
        // Perspective matrix valid at 100x100 (1 - 0.01*100/2 = 0.5 >= 0.15),
        // but invalid at width = 300 (1 - 0.01*300/2 = -0.5 < 0.15).
        let matrix = ArtworkTransform::Perspective([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, -0.01, 0.0, 1.0]);
        assert!(matrix.fits(100.0, 100.0));
        assert!(!matrix.fits(300.0, 100.0));
        el.style.artwork_transform = Some(matrix);
        let id = el.id;
        project.pages[0].sizes[0].legacy_elements_mut().push(el);
        project.validate().unwrap();

        let delta = GeometryDelta {
            project_id: project.id,
            previous_revision: project.revision,
            revision: project.revision + 1,
            page_id,
            size_id,
            changes: vec![GeometryChange::layout_rect(
                0,
                id,
                Rect {
                    x: 10.0,
                    y: 10.0,
                    width: 300.0,
                    height: 100.0,
                },
            )],
        };

        let before = project.clone();
        assert!(
            delta.apply(&mut project).is_err(),
            "compact geometry delta must reject a synthetic rect that violates artwork_transform"
        );
        assert_eq!(project, before);
    }
}
