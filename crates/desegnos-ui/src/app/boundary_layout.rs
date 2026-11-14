use super::*;
use desegnos_core::{CanvasPlacement, PageSize, ReferencePlacement};

/// The gap React's push-apart leaves between boundaries it separates.
const PUSH_GAP: f64 = 40.;

fn push(mover: &mut Rect, stayer: Rect, gap: f64) -> bool {
    let overlap_x = (mover.x + mover.width).min(stayer.x + stayer.width) - mover.x.max(stayer.x);
    let overlap_y = (mover.y + mover.height).min(stayer.y + stayer.height) - mover.y.max(stayer.y);
    if overlap_x <= -gap || overlap_y <= -gap {
        return false;
    }
    let dx = if mover.x + mover.width / 2. >= stayer.x + stayer.width / 2. {
        stayer.x + stayer.width + gap - mover.x
    } else {
        -(mover.x + mover.width - stayer.x + gap)
    };
    let dy = if mover.y + mover.height / 2. >= stayer.y + stayer.height / 2. {
        stayer.y + stayer.height + gap - mover.y
    } else {
        -(mover.y + mover.height - stayer.y + gap)
    };
    if dx.abs() <= dy.abs() {
        mover.x += dx;
    } else {
        mover.y += dy;
    }
    true
}

// React's canvas view draws a page-kind boundary at the height of its resolved content, so a
// short stored height still pushes sideways when the page has grown. Screens keep their exact
// height and clip, which is why only pages go through here.
fn content_height(elements: &[Element], minimum: f64) -> f64 {
    fn bottom(element: &Element) -> f64 {
        let own = element.rect.y + element.rect.height;
        let children = element
            .children
            .iter()
            .fold(0.0_f64, |value, child| value.max(element.rect.y + bottom(child)));
        own.max(children)
    }
    minimum.max(
        elements
            .iter()
            .fold(0.0_f64, |value, element| value.max(bottom(element)))
            .ceil(),
    )
}

fn row_height(project: &Project, page: &desegnos_core::Page, size: &PageSize) -> f64 {
    if size.kind == desegnos_core::BoundaryKind::Screen {
        (size.height as f64).max(1.)
    } else {
        let content = desegnos_core::resolve_for_size(project, page, size.id);
        content_height(&content, size.height as f64).clamp(1., 6000.)
    }
}

/// React's boundary rows: the home page first, then the other pages, with any size that has no
/// stored spot laid out left to right past the rightmost one.
fn rows(project: &Project) -> Vec<(Uuid, PageSize, Rect)> {
    let mut ordered = project
        .pages
        .iter()
        .filter(|page| page.id == project.home_page_id)
        .collect::<Vec<_>>();
    ordered.extend(
        project
            .pages
            .iter()
            .filter(|page| page.id != project.home_page_id),
    );
    let gap = desegnos_core::TEMPLATE_GAP as f64;
    let right = project
        .pages
        .iter()
        .flat_map(|page| &page.sizes)
        .filter(|size| size.x.is_finite() && size.y.is_finite())
        .map(|size| size.x + size.width as f64)
        .fold(f64::NEG_INFINITY, f64::max);
    let mut next = if right.is_finite() { right + gap } else { 0. };
    let mut result = vec![];
    for page in ordered {
        for size in &page.sizes {
            let width = size.width as f64;
            let height = row_height(project, page, size);
            let rect = if size.x.is_finite() && size.y.is_finite() {
                Rect {
                    x: size.x,
                    y: size.y,
                    width,
                    height,
                }
            } else {
                let rect = Rect {
                    x: next,
                    y: 0.,
                    width,
                    height,
                };
                next += width + gap;
                rect
            };
            result.push((page.id, size.clone(), rect));
        }
    }
    result
}

/// Every page boundary's rectangle, for aligning a drawn or moved boundary to its neighbours.
pub(super) fn boundary_rects(project: &Project) -> Vec<(Uuid, Rect)> {
    project
        .pages
        .iter()
        .flat_map(|page| {
            page.sizes.iter().map(|size| {
                (
                    size.id,
                    Rect {
                        x: size.x,
                        y: size.y,
                        width: size.width as f64,
                        height: size.height as f64,
                    },
                )
            })
        })
        .collect()
}

/// React's snapBoundaryRect options: the rectangle an unmatched axis keeps, the moving corner
/// of a draw, and whether Alt grows it from the press point.
pub(super) struct BoundarySnap {
    pub(super) exclude: Option<Uuid>,
    pub(super) fallback: Rect,
    pub(super) corner: Option<(bool, bool)>,
    pub(super) from_centre: bool,
}

/// React's snapBoundaryRect: match moving edges to other boundaries' edges before falling back
/// to the grid, one axis at a time. A match replaces that axis's fallback geometry.
pub(super) fn snap_boundary_rect(
    rect: Rect,
    boundaries: &[(Uuid, Rect)],
    threshold: f64,
    options: BoundarySnap,
) -> Rect {
    let mut result = options.fallback;
    for axis in 0..2 {
        let (start, length) = if axis == 0 {
            (rect.x, rect.width)
        } else {
            (rect.y, rect.height)
        };
        // A draw moves only the pressed corner; a move slides the whole rectangle.
        let direction = match options.corner {
            Some(corner) => {
                let high = if axis == 0 { corner.0 } else { corner.1 };
                if high { 1. } else { -1. }
            }
            None => 0.,
        };
        let moving = if direction == 0. {
            vec![0., 0.5, 1.]
        } else {
            vec![if direction > 0. { 1. } else { 0. }]
        };
        let mut best: Option<f64> = None;
        for (id, boundary) in boundaries {
            if options.exclude == Some(*id) {
                continue;
            }
            let (edge_start, edge_length) = if axis == 0 {
                (boundary.x, boundary.width)
            } else {
                (boundary.y, boundary.height)
            };
            for edge in [0., 0.5, 1.] {
                let value = edge_start + edge_length * edge;
                for moving_edge in &moving {
                    let offset = value - start - length * moving_edge;
                    let growth = offset * direction * if options.from_centre { 2. } else { 1. };
                    if length + growth < 1. {
                        continue;
                    }
                    if offset.abs() <= threshold
                        && best.is_none_or(|best| offset.abs() < best.abs())
                    {
                        best = Some(offset);
                    }
                }
            }
        }
        let Some(offset) = best else {
            continue;
        };
        if axis == 0 {
            result.x = rect.x;
            result.width = rect.width;
        } else {
            result.y = rect.y;
            result.height = rect.height;
        }
        if direction == 0. {
            if axis == 0 {
                result.x += offset;
            } else {
                result.y += offset;
            }
            continue;
        }
        let growth = direction * offset * if options.from_centre { 2. } else { 1. };
        if axis == 0 {
            result.width += growth;
        } else {
            result.height += growth;
        }
        if options.from_centre {
            if axis == 0 {
                result.x -= direction * offset;
            } else {
                result.y -= direction * offset;
            }
        } else if direction < 0. {
            if axis == 0 {
                result.x += offset;
            } else {
                result.y += offset;
            }
        }
    }
    result
}

/// React's push-apart: the anchored row stays put and each overlapping pair pushes the boundary
/// farther from it, so a new size never drifts away from its page.
fn separate(rects: &mut [Rect], anchor: usize, gap: f64) {
    let centre = |rect: &Rect| (rect.x + rect.width / 2., rect.y + rect.height / 2.);
    let (x, y) = centre(&rects[anchor]);
    let distances = rects
        .iter()
        .map(|rect| {
            let (cx, cy) = centre(rect);
            (cx - x).hypot(cy - y)
        })
        .collect::<Vec<_>>();
    for _ in 0..200 {
        let mut changed = false;
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let (mover, stayer) =
                    if i != anchor && (j == anchor || distances[i] > distances[j]) {
                        (i, j)
                    } else {
                        (j, i)
                    };
                let fixed = rects[stayer];
                changed = push(&mut rects[mover], fixed, gap) || changed;
            }
        }
        if !changed {
            break;
        }
    }
}

/// React's add-size placement: the new size keeps the spot right of its page's last size while
/// the neighbours it overlaps move out of the way. Reference material stays where it is, as
/// React sends no reference moves with an added size.
pub(super) fn place_added(
    project: &Project,
    page: Uuid,
    size: &PageSize,
) -> (PageSize, Vec<CanvasPlacement>) {
    let mut items = rows(project);
    let anchor = items.len();
    items.push((
        page,
        size.clone(),
        Rect {
            x: size.x,
            y: size.y,
            width: size.width as f64,
            height: size.height as f64,
        },
    ));
    let mut rects = items.iter().map(|(_, _, rect)| *rect).collect::<Vec<_>>();
    separate(&mut rects, anchor, PUSH_GAP);
    let mut moves = vec![];
    for (index, (page_id, existing, _)) in items.iter().enumerate() {
        if index == anchor {
            continue;
        }
        let Some(before) = project
            .pages
            .iter()
            .flat_map(|page| &page.sizes)
            .find(|candidate| candidate.id == existing.id)
        else {
            continue;
        };
        let rect = rects[index];
        if before.x != rect.x || before.y != rect.y {
            moves.push(CanvasPlacement {
                page_id: *page_id,
                size_id: existing.id,
                x: rect.x,
                y: rect.y,
                kind: existing.kind,
            });
        }
    }
    let rect = rects[anchor];
    (
        PageSize {
            x: rect.x,
            y: rect.y,
            ..size.clone()
        },
        moves,
    )
}

// Same placement policy as the existing canvas: keep the edited boundary anchored,
// push farther neighbours first, and move reference material out of their way.
pub(super) fn place(
    project: &Project,
    page: Uuid,
    size: &PageSize,
) -> (Vec<CanvasPlacement>, Vec<ReferencePlacement>) {
    let mut items = project
        .pages
        .iter()
        .flat_map(|p| p.sizes.iter().map(move |s| (p.id, s.clone())))
        .collect::<Vec<_>>();
    if let Some((_, existing)) = items.iter_mut().find(|(_, s)| s.id == size.id) {
        *existing = size.clone();
    } else {
        items.push((page, size.clone()));
    }
    let center = (
        size.x + size.width as f64 / 2.,
        size.y + size.height as f64 / 2.,
    );
    let ranks = items
        .iter()
        .enumerate()
        .map(|(i, (_, s))| {
            (
                s.id,
                (
                    if s.id == size.id {
                        -1.
                    } else {
                        (s.x + s.width as f64 / 2. - center.0)
                            .hypot(s.y + s.height as f64 / 2. - center.1)
                    },
                    i,
                ),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut rects = items
        .iter()
        .map(|(_, s)| Rect {
            x: s.x,
            y: s.y,
            width: s.width as f64,
            height: s.height as f64,
        })
        .collect::<Vec<_>>();
    for _ in 0..200 {
        let mut changed = false;
        for i in 0..items.len() {
            for j in i + 1..items.len() {
                let (a, b) = (ranks[&items[i].1.id], ranks[&items[j].1.id]);
                let (mover, stayer) = if a.0 > b.0 || (a.0 == b.0 && a.1 > b.1) {
                    (i, j)
                } else {
                    (j, i)
                };
                let fixed = rects[stayer];
                changed = push(&mut rects[mover], fixed, PUSH_GAP) || changed;
            }
        }
        if !changed {
            break;
        }
    }
    let placements = items
        .iter()
        .zip(&rects)
        .filter_map(|((page, s), r)| {
            let before = project
                .pages
                .iter()
                .flat_map(|p| &p.sizes)
                .find(|v| v.id == s.id)?;
            (before.x != r.x || before.y != r.y).then_some(CanvasPlacement {
                page_id: *page,
                size_id: s.id,
                x: r.x,
                y: r.y,
                kind: s.kind,
            })
        })
        .collect();
    let mut reference = vec![];
    for item in &project.reference {
        let mut r = item.rect;
        for _ in 0..200 {
            let mut changed = false;
            for boundary in &rects {
                changed = push(&mut r, *boundary, PUSH_GAP) || changed;
            }
            if !changed {
                break;
            }
        }
        if r.x != item.rect.x || r.y != item.rect.y {
            reference.push(ReferencePlacement {
                item_id: item.id,
                x: r.x,
                y: r.y,
            });
        }
    }
    (placements, reference)
}
