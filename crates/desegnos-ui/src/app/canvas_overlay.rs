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
    matrix: Option<[f64; 6]>,
}

pub(super) struct Overlay {
    pub(super) draft: Vec<Draft>,
    pub(super) preview_css: Option<String>,
}

impl AppView {
    pub(super) fn web_overlay(&self, target: (Uuid, Uuid)) -> Overlay {
        let draft = if self.tool == "transform" {
            self.artwork_web_draft(target)
                .into_iter()
                .map(|(id, matrix)| Draft {
                    id,
                    dx: 0.,
                    dy: 0.,
                    width: None,
                    height: None,
                    order: None,
                    matrix: Some(matrix),
                })
                .collect()
        } else {
            self.drag
                .as_ref()
                .filter(|d| {
                    !d.pan && !d.marquee && d.item.is_none() && d.dx.abs() + d.dy.abs() > 2.
                })
                .map_or_else(Vec::new, |drag| self.web_draft(target, drag))
        };
        Overlay {
            draft,
            preview_css: self.web_preview_css.as_ref()
                .filter(|(layout, _)| *layout == target)
                .map(|(_, css)| css.clone()),
        }
    }

    fn web_draft(&self, (page, size): (Uuid, Uuid), drag: &Drag) -> Vec<Draft> {
        let commands = self.gesture_commands(drag, false);
        let [command] = commands.as_slice() else {
            return vec![];
        };
        match command {
            Command::TransformCanvas { elements, .. } => {
                let Some((_, patches)) = elements.iter().find(|(id, _)| *id == page) else {
                    return vec![];
                };
                // The gesture froze the size-specific authored rectangles on pointer down.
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
                        Some(Draft {
                            id: patch.id,
                            dx: rect.x - original.x,
                            dy: rect.y - original.y,
                            width: drag.resize.map(|_| rect.width),
                            height: drag.resize.map(|_| rect.height),
                            order: None,
                            matrix: None,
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
                    })
                    .collect()
            }
            _ => vec![],
        }
    }
}
