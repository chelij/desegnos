use super::*;
use desegnos_core::{CanvasPlacement, PageSize, ReferencePlacement};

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
                changed = push(&mut rects[mover], fixed, 40.) || changed;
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
                changed = push(&mut r, *boundary, 40.) || changed;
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
