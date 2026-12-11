use super::*;
use serde::Serialize;

#[derive(Default)]
pub(super) struct Guides {
    by_project: BTreeMap<Uuid, Vec<(usize, f64)>>,
    drag: Option<(Uuid, usize, usize)>,
}

impl Guides {
    pub(super) fn lines(&self, project: Uuid) -> &[(usize, f64)] {
        self.by_project.get(&project).map_or(&[], Vec::as_slice)
    }

    pub(super) fn active(&self) -> bool {
        self.drag.is_some()
    }

    pub(super) fn grab(
        &mut self,
        project: Uuid,
        world: [f64; 2],
        ruler: Option<usize>,
        tolerance: f64,
    ) -> bool {
        let existing = self
            .lines(project)
            .iter()
            .enumerate()
            .find(|(_, (axis, at))| {
                ruler.is_none_or(|ruler| ruler == *axis) && (world[*axis] - at).abs() <= tolerance
            })
            .map(|(index, &(axis, _))| (index, axis));
        let Some((index, axis)) = existing.or_else(|| {
            let axis = ruler?;
            let lines = self.by_project.entry(project).or_default();
            let index = lines.len();
            lines.push((axis, world[axis]));
            Some((index, axis))
        }) else {
            return false;
        };
        self.drag = Some((project, index, axis));
        true
    }

    pub(super) fn update(&mut self, world: [f64; 2], release: bool, remove: bool) {
        if let Some((project, index, axis)) = self.drag {
            let lines = self.by_project.get_mut(&project).expect("active guide");
            if release {
                self.drag = None;
                if remove {
                    lines.remove(index);
                    return;
                }
            }
            lines[index].1 = world[axis];
        }
    }
}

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

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct OverlayGrid {
    kind: &'static str,
    step_x: f64,
    step_y: f64,
    origin_x: f64,
    origin_y: f64,
    color: String,
}

#[derive(Clone, PartialEq, Serialize)]
pub(super) struct Overlay {
    pub(super) selection: Option<Rect>,
    artwork: Option<[(f64, f64); 4]>,
    hover: Option<Rect>,
    drop_target: Option<Rect>,
    marquee: Option<Rect>,
    snap: [Option<f64>; 2],
    guides: Vec<(usize, f64)>,
    grid: Option<OverlayGrid>,
    scrim: u8,
    ruler: i32,
    ruler_background: &'static str,
    ruler_ink: &'static str,
    pub(super) draft: Vec<Draft>,
    pub(super) preview_css: Option<String>,
}

impl AppView {
    pub(super) fn web_overlay(
        &self,
        target: (Uuid, Uuid),
        [left, top]: [f64; 2],
        artwork: Rect,
        scale: f64,
        cx: &Context<Self>,
    ) -> Overlay {
        let [x, y, zoom] = self.camera;
        let coordinate = |axis, at| {
            let local = if axis == 0 {
                x - left + at * zoom
            } else {
                y - top + at * zoom
            };
            local * scale
        };
        let local = |rect: Rect| Rect {
            x: coordinate(0, rect.x),
            y: coordinate(1, rect.y),
            width: rect.width * zoom * scale,
            height: rect.height * zoom * scale,
        };
        let belongs = |hit: &Hit| (hit.page, hit.size) == target;
        let hover = self
            .hovered_layer
            .and_then(|(page, id, size)| {
                self.hits.iter().find(|h| {
                    (page, size) == target && belongs(h) && h.element.id == id && h.painted
                })
            })
            .map(|h| local(h.rect));
        let drag = self.drag.as_ref();
        let moving = drag
            .filter(|d| !d.pan && !d.marquee && d.item.is_none() && d.dx.abs() + d.dy.abs() > 2.);
        let (draft, selection, artwork_outline) = if self.tool == "transform" {
            let draft = self.artwork_web_draft(target).into_iter().map(|(id, matrix)| Draft {
                id, dx:0., dy:0., width:None, height:None, order:None, matrix:Some(matrix),
            }).collect();
            let artwork = self.artwork_outline(target)
                .map(|corners| corners.map(|(x, y)| (coordinate(0, x), coordinate(1, y))));
            (draft, None, artwork)
        } else {
            let draft = moving.map_or_else(Vec::new, |drag| self.web_draft(target, drag));
            let selection = transform::bounds_rects(self.selection().iter()
                .filter(|hit| belongs(hit) && hit.editable).map(|hit| hit.rect)).map(local);
            (draft, selection, None)
        };
        let snap = moving.map_or([None, None], |d| {
            let guides = self.drag_guides(d);
            [
                guides[0].map(|at| coordinate(0, at)),
                guides[1].map(|at| coordinate(1, at)),
            ]
        });
        let marquee = drag.filter(|d| d.marquee || d.zoom).map(|d| Rect {
            x: (f64::from(d.start.x) - left + d.dx.min(0.)) * scale,
            y: (f64::from(d.start.y) - top + d.dy.min(0.)) * scale,
            width: d.dx.abs() * scale,
            height: d.dy.abs() * scale,
        });
        let dark = gpui_component::Theme::global(cx).mode == gpui_component::ThemeMode::Dark;
        // GPUI draws the selected boundary outside the embedded artwork.
        let drop_target = moving
            .filter(|drag| drag.resize.is_none())
            .and_then(|drag| self.drag_target(drag))
            .map(|(page, size)| (page, size.id));
        let grid_settings = &self.session.project().grid_settings;
        let grid = if self.session.project().show_grid {
            let (gx, gy, ox, oy) = self.grid_axes(Some(target.1));
            let step_x = gx * zoom * scale;
            let step_y = gy * zoom * scale;
            (step_x >= 4. && step_y >= 4.).then(|| OverlayGrid {
                kind: match grid_settings.kind {
                    desegnos_core::GridKind::Dots => "dots",
                    desegnos_core::GridKind::Lines => "lines",
                    desegnos_core::GridKind::Crosses => "crosses",
                },
                step_x,
                step_y,
                origin_x: coordinate(0, ox),
                origin_y: coordinate(1, oy),
                color: grid_settings
                    .color
                    .clone()
                    .unwrap_or_else(|| if dark { "#ffffff26".into() } else { "#0000001f".into() }),
            })
        } else {
            None
        };
        let mut guides: Vec<(usize, f64)> = self
            .canvas_guides
            .lines(self.session.project().id)
            .iter()
            .map(|&(axis, at)| (axis, coordinate(axis, at)))
            .collect();
        for g in &self.user_guides {
            let axis = usize::from(g.horizontal);
            guides.push((axis, coordinate(axis, g.position)));
        }
        Overlay {
            selection,
            artwork: artwork_outline,
            hover: if drag.is_some() || self.tool == "transform" { None } else { hover },
            drop_target: (drop_target == Some(target)).then_some(Rect {
                x: (artwork.x - left) * scale,
                y: (artwork.y - top) * scale,
                width: artwork.width * scale,
                height: artwork.height * scale,
            }),
            marquee,
            snap,
            guides,
            grid,
            scrim: self.canvas_scrim(),
            ruler: 0,
            ruler_background: if dark { "#272727" } else { "#f1f1f1" },
            ruler_ink: if dark { "#ddd" } else { "#444" },
            draft,
            preview_css: self.web_preview_css.clone(),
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
