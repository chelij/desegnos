use super::*;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Draft {
    id: Uuid,
    dx: f64,
    dy: f64,
    width: Option<f64>,
    height: Option<f64>,
    order: Option<usize>,
    matrix: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    compose: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    copy: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children_to_move: Vec<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct TintPreview {
    pub(super) id: Uuid,
    pub(super) matrix: Option<String>,
    pub(super) filter: String,
}

#[derive(PartialEq, Serialize)]
pub(super) struct Overlay {
    pub(super) draft: Vec<Draft>,
    pub(super) preview_css: Option<String>,
    pub(super) tint_preview: Vec<TintPreview>,
}

impl AppView {
    pub(super) fn web_overlay(&self, target: (Uuid, Uuid)) -> Overlay {
        let draft = if self.input_router.artwork_drag().is_some() {
            self.artwork_web_draft(target)
                .into_iter()
                .map(|(id, matrix, compose)| Draft {
                    id,
                    dx: 0.,
                    dy: 0.,
                    width: None,
                    height: None,
                    order: None,
                    matrix: Some(matrix),
                    compose,
                    copy: false,
                    children_to_move: vec![],
                })
                .collect()
        } else if self.input_router.select_rotate_drag().is_some() {
            self.select_rotate_web_draft(target)
                .into_iter()
                .map(|(id, matrix)| Draft {
                    id,
                    dx: 0.,
                    dy: 0.,
                    width: None,
                    height: None,
                    order: None,
                    matrix: Some(matrix),
                    compose: true,
                    copy: false,
                    children_to_move: vec![],
                })
                .collect()
        } else {
            self.input_router
                .canvas_drag()
                .filter(|d| {
                    !d.pan && !d.marquee && d.item.is_none() && d.dx.abs() + d.dy.abs() > 2.
                })
                .map_or_else(Vec::new, |drag| self.web_draft(target, drag))
        };
        let mut preview_css = self
            .web_preview_css
            .as_ref()
            .filter(|(layout, _)| *layout == target)
            .map(|(_, css)| css.clone());
        if !self.cef_inline_editing()
            && let Some((page, id, size)) = self.inline_text
            && (page, size) == target
        {
            let hide = format!(
                "[data-d=\"{id}\"],[data-desegnos-id=\"{id}\"],[data-d=\"{id}\"] *,[data-desegnos-id=\"{id}\"] *{{color:transparent!important;-webkit-text-fill-color:transparent!important;text-shadow:none!important;user-select:none!important;-webkit-user-select:none!important;}}[data-d=\"{id}\"]::selection,[data-desegnos-id=\"{id}\"]::selection,[data-d=\"{id}\"] *::selection,[data-desegnos-id=\"{id}\"] *::selection{{background:transparent!important;color:transparent!important;-webkit-text-fill-color:transparent!important;}}"
            );
            match &mut preview_css {
                Some(css) => {
                    css.push('\n');
                    css.push_str(&hide);
                }
                None => preview_css = Some(hide),
            }
        }
        let tint_preview = self.web_tint_preview.iter()
            .filter(|(layout, _)| *layout == target)
            .map(|(_, tint)| tint.clone()).collect();
        Overlay { draft, preview_css, tint_preview }
    }

    fn web_draft(&self, (page, size): (Uuid, Uuid), drag: &Drag) -> Vec<Draft> {
        if drag.modifiers.alt && drag.resize.is_none() && drag.document_copy.is_some() {
            let (world_delta, _) = self.drag_translation(drag);
            let Some((plan, origins, _)) = self.active_document_drag_copy(drag, world_delta) else {
                return vec![];
            };
            if !drag.origins.first().is_some_and(|o| (o.page, o.size) == (page, size)) {
                return vec![];
            }
            return plan
                .motion_pairs()
                .iter()
                .filter_map(|&(source_id, copy_id)| {
                    let &(_, quad) = origins.iter().find(|&&(cid, _)| cid == copy_id)?;
                    let (dx, dy) = quad.parent_delta_for_world(world_delta)?;
                    Some(Draft {
                        id: source_id,
                        dx,
                        dy,
                        width: None,
                        height: None,
                        order: None,
                        matrix: None,
                        compose: false,
                        copy: true,
                        children_to_move: vec![],
                    })
                })
                .collect();
        }
        let commands = self.gesture_commands(drag, false);
        let [command] = commands.as_slice() else {
            return vec![];
        };
        match command {
            Command::PlaceDocumentLayers { page_id, size_id, placements }
                if (*page_id, *size_id) == (page, size) =>
            {
                placements.iter().map(|change| Draft {
                    id: change.id,
                    dx: change.after.x - change.before.x,
                    dy: change.after.y - change.before.y,
                    width: drag.resize.map(|_| change.after.width),
                    height: drag.resize.map(|_| change.after.height),
                    order: None,
                    matrix: None,
                    compose: false,
                    copy: false,
                    children_to_move: vec![],
                }).collect()
            }
            Command::TransformCanvas { elements, .. } => {
                let Some((_, patches)) = elements.iter().find(|(id, _)| *id == page) else {
                    return vec![];
                };
                let mut originals = BTreeMap::new();
                fn collect(elements: &[Element], rects: &mut BTreeMap<Uuid, Rect>) {
                    for element in elements {
                        rects.insert(element.id, element.rect);
                        collect(&element.children, rects);
                    }
                }
                for hit in drag
                    .origins
                    .iter()
                    .filter(|hit| hit.page == page && hit.size == size)
                {
                    collect(std::slice::from_ref(&hit.element), &mut originals);
                }
                patches
                    .iter()
                    .filter(|patch| patch.size_id == Some(size))
                    .filter_map(|patch| {
                        let rect = patch.rect?;
                        let original = originals.get(&patch.id)?;
                        fn child_ids(children: &[Element], ids: &mut Vec<Uuid>) {
                            for child in children {
                                ids.push(child.id);
                                child_ids(&child.children, ids);
                            }
                        }
                        let mut children_to_move = vec![];
                        if drag.resize.is_none()
                            && let Some(root) = drag.origins.iter().find(|hit| hit.element.id == patch.id)
                        {
                            child_ids(&root.element.children, &mut children_to_move);
                        }
                        Some(Draft {
                            id: patch.id,
                            dx: rect.x - original.x,
                            dy: rect.y - original.y,
                            width: drag.resize.map(|_| rect.width),
                            height: drag.resize.map(|_| rect.height),
                            order: None,
                            matrix: None,
                            compose: false,
                            copy: false,
                            children_to_move,
                        })
                    })
                    .collect()
            }
            Command::MoveElements { moves } => {
                let [movement] = moves.as_slice() else {
                    return vec![];
                };
                let project = self.session.project();
                if movement.to_page_id != page || movement.size_id != Some(size) {
                    return vec![];
                }
                let Some((_, parent)) = movement.to_parent_id.and_then(|id| project.element(id))
                else {
                    return vec![];
                };
                let mut siblings: Vec<_> = parent
                    .children
                    .iter()
                    .map(|element| element.id)
                    .filter(|id| *id != movement.id)
                    .collect();
                siblings.insert(movement.index.min(siblings.len()), movement.id);
                siblings
                    .into_iter()
                    .enumerate()
                    .map(|(index, id)| Draft {
                        id,
                        dx: 0.,
                        dy: 0.,
                        width: None,
                        height: None,
                        order: Some(index),
                        matrix: None,
                        compose: false,
                        copy: false,
                        children_to_move: vec![],
                    })
                    .collect()
            }
            _ => vec![],
        }
    }
}
