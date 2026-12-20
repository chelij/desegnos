use desegnos_core::{
    Element, Project, Rect, canvas_layout_bounds, default_layer_name_base, resolve_layout_elements,
};
use serde_json::{Value, json};
use std::{collections::{BTreeMap, BTreeSet}, fmt::Write};
use uuid::Uuid;

/// For a new page-root layer, a wholly separate box is usually a mistaken
/// origin. Keep partial overlaps (badges, glows, etc.) and leave existing
/// layers and explicitly page-wide placements alone.
pub(super) fn anchor_new_root(mut rect: Rect, area: Rect) -> Rect {
    if !overlaps(rect, area) {
        rect.x = area.x;
        rect.y = area.y;
    }
    rect
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width
        && a.y < b.y + b.height && b.y < a.y + a.height
}

type Tracked = BTreeMap<Uuid, Rect>;
type Outside<T> = Vec<(T, Rect)>;
#[cfg(any(target_os = "linux", test))]
type Authored = BTreeMap<String, Vec<Rect>>;

fn new_outside(
    before: &Tracked, after: &Tracked, area: Rect, allowed: &BTreeSet<Uuid>,
) -> impl Iterator<Item = (Uuid, Rect)> {
    after.iter().filter_map(move |(&id, &rect)| {
        (!overlaps(rect, area) && !allowed.contains(&id)
            && before.get(&id).is_none_or(|&prior| overlaps(prior, area))).then_some((id, rect))
    })
}

#[cfg(any(target_os = "linux", test))]
fn new_authored_outside(before: &Authored, after: &Authored, area: Rect) -> Outside<String> {
    let here = |r: Rect| overlaps(r, area);
    let unchanged = |a: Rect, b: Rect| {
        [(a.x,b.x),(a.y,b.y),(a.width,b.width),(a.height,b.height)]
            .into_iter().all(|(a,b)| (a-b).abs() < 1.)
    };
    let mut issues = Vec::new();
    for (key, current) in after {
        let mut prior = before.get(key).into_iter().flatten().copied()
            .filter(|r| !here(*r)).collect::<Vec<_>>();
        let mut unmatched = Vec::new();
        for rect in current.iter().copied().filter(|r| !here(*r)) {
            if let Some(index) = prior.iter().position(|&old| unchanged(old, rect)) {
                prior.swap_remove(index);
            } else {
                unmatched.push(rect);
            }
        }
        // Same-signature existing artwork can reflow elsewhere on the page.
        // Count net new outside instances after matching unchanged boxes.
        issues.extend(unmatched.into_iter().skip(prior.len()).map(|rect| (key.clone(), rect)));
    }
    issues
}

fn model_bounds(project: &Project, (page, layout): super::Layout) -> Result<Tracked, String> {
    let page = project.page(page).map_err(|error| error.to_string())?;
    let size = page.size(layout).ok_or("The requested layout is unavailable.")?;
    Ok(canvas_layout_bounds(project, page, size, &resolve_layout_elements(project, page, layout)))
}

pub(super) struct PlacementReview {
    area: Rect,
    allowed: BTreeSet<Uuid>,
    #[cfg(target_os = "linux")]
    browser_baseline: Option<(Tracked, Authored)>,
    last: Option<(usize, Result<(), String>)>,
}

impl PlacementReview {
    pub(super) fn new(area: Rect) -> Self {
        Self {
            area, allowed: BTreeSet::new(),
            #[cfg(target_os = "linux")]
            browser_baseline: None,
            last: None,
        }
    }

    pub(super) fn permit_outside(&mut self, id: Uuid) {
        self.allowed.insert(id);
    }

    pub(super) async fn recheck_live(
        &self, app: &crate::host::AppHandle, live: &Project, merged: &Project, layout: super::Layout,
    ) -> Result<(), String> {
        let mut review = Self::new(self.area);
        review.allowed.clone_from(&self.allowed);
        review.measure(app, live, merged, layout).await
    }

    pub(super) async fn check(
        &mut self, app: &crate::host::AppHandle, original: &Project, staged: &Project,
        layout: super::Layout, edit: usize,
    ) -> Result<(), String> {
        if let Some((_, result)) = self.last.as_ref().filter(|(checked, _)| *checked == edit) {
            return result.clone();
        }
        let result = self.measure(app, original, staged, layout).await;
        self.last = Some((edit, result.clone()));
        result
    }

    async fn measure(
        &mut self, app: &crate::host::AppHandle, original: &Project, staged: &Project,
        layout: super::Layout,
    ) -> Result<(), String> {
        let authored = staged.page(layout.0).ok()
            .and_then(|page| page.size(layout.1)).is_some_and(|size| size.code.is_some());
        let (tracked, authored_outside): (Outside<Uuid>, Outside<String>) = if authored {
            #[cfg(target_os = "linux")]
            {
                let no_geometry = |error: String| format!("Could not verify the requested area in the browser: {error}");
                if self.browser_baseline.is_none() {
                    let baseline = crate::canvas_capture::preview_geometry(app.clone(), original.clone(), layout.0, layout.1)
                        .await.map_err(no_geometry)?;
                    self.browser_baseline = Some((baseline.tracked, baseline.authored));
                }
                let (before, authored_before) = self.browser_baseline.as_ref().expect("captured above");
                let now = crate::canvas_capture::preview_geometry(app.clone(), staged.clone(), layout.0, layout.1)
                    .await.map_err(no_geometry)?;
                (new_outside(before, &now.tracked, self.area, &self.allowed).collect::<Vec<_>>(),
                    new_authored_outside(authored_before, &now.authored, self.area))
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = app;
                return Err("This build couldn’t verify browser placement for a drawn or selected area.".into());
            }
        } else {
            let before = model_bounds(original, layout)?;
            let after = model_bounds(staged, layout)?;
            (new_outside(&before, &after, self.area, &self.allowed).collect::<Vec<_>>(), Vec::new())
        };
        let mut rows = tracked.into_iter().map(|(id, rect)| {
            let display = staged.element_with_size(id).and_then(|(_, _, element)| element.name.as_deref())
                .map_or_else(|| id.to_string(), str::to_owned);
            (display, rect)
        }).chain(authored_outside);
        let Some((label, rect)) = rows.next() else { return Ok(()) };
        let count = 1 + rows.count();
        let area = self.area;
        Err(format!(
            "New or moved artwork landed outside the requested area. {} (x={:.1}, y={:.1}); request x={:.1}, y={:.1}, width={:.1}, height={:.1}{}.",
            label, rect.x, rect.y, area.x, area.y, area.width, area.height,
            if count > 1 { format!("; {} more outside", count - 1) } else { String::new() },
        ))
    }
}

pub(super) fn target_region_context(
    project: &Project,
    area_rect: Option<Rect>,
    element_ids: &[Uuid],
) -> Option<String> {
    let mut note = String::new();
    if let Some(area) = area_rect {
        let _ = writeln!(
            note,
            "Requested target area (page-local px): x={}, y={}, width={}, height={}",
            area.x, area.y, area.width, area.height
        );
    }
    if !element_ids.is_empty() {
        let bounds = selected_targets(project, element_ids);
        if !bounds.is_empty() {
            let _ = write!(
                note,
                "Selected target bounds (page-local px):\n{}",
                json!(bounds)
            );
        }
    }
    (!note.is_empty()).then_some(note)
}

fn selected_targets(project: &Project, ids: &[Uuid]) -> Vec<Value> {
    // Resolve each owning artboard once; its bounds are in page-local pixels.
    let mut pages = BTreeMap::<(Uuid, Uuid), Vec<Uuid>>::new();
    for id in ids {
        if let Some((page, layout, _)) = project.element_with_size(*id) {
            let targets = pages.entry((page.id, layout.id)).or_default();
            if !targets.contains(id) {
                targets.push(*id);
            }
        }
    }
    let mut response = Vec::new();
    for ((page_id, size_id), ids) in pages {
        let Ok(page) = project.page(page_id) else {
            continue;
        };
        let Some(size) = page.size(size_id) else { continue };
        let elements = resolve_layout_elements(project, page, size.id);
        let bounds = canvas_layout_bounds(project, page, size, &elements);
        for id in ids {
            let Some((element, rect)) = find_target(&elements, id, [0., 0.], &bounds) else {
                continue;
            };
            response.push(json!({
                "id": element.id, "pageId": page_id, "sizeId": size.id,
                "name": element.name.as_deref().unwrap_or_else(|| default_layer_name_base(&element.kind)),
                "kind": element.kind.label().to_ascii_lowercase(),
                "x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height,
            }));
        }
    }
    response
}

fn find_target<'a>(
    elements: &'a [Element],
    id: Uuid,
    origin: [f64; 2],
    bounds: &BTreeMap<Uuid, Rect>,
) -> Option<(&'a Element, Rect)> {
    elements.iter().find_map(|element| {
        // The renderer omits nonpainted layers. Their authored frame is still an
        // anchor if selected from Layers, and is relative to the parent.
        let rect = bounds.get(&element.id).copied().unwrap_or(Rect {
            x: origin[0] + element.rect.x,
            y: origin[1] + element.rect.y,
            ..element.rect
        });
        if element.id == id {
            Some((element, rect))
        } else {
            find_target(&element.children, id, [rect.x, rect.y], bounds)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::target_region_context;
    use desegnos_core::{
        Appearance, ElementKind, ElementLayout, Project, Rect, Viewport,
        empty_element,
    };
    use serde_json::{Value, json};
    use uuid::Uuid;

    #[test]
    fn placement_finds_newly_disjoint_artwork_without_clipping_overflow() {
        let area = Rect { x: 30., y: 70., width: 210., height: 120. };
        let original = Rect { x: 32., y: 72., width: 80., height: 42. };
        let escaped = Rect { x: 750., y: 400., ..original };
        let badge = Rect { x: 220., y: 65., ..original };
        let moved = Uuid::new_v4();
        let existing = Uuid::new_v4();
        let added = Uuid::new_v4();
        let allowed = Uuid::new_v4();
        let before = [(moved, original), (existing, escaped)].into_iter().collect();
        let after = [(moved, escaped), (existing, escaped), (added, badge), (allowed, escaped)]
            .into_iter().collect();
        assert_eq!(super::new_outside(&before, &after, area, &[allowed].into_iter().collect())
            .collect::<Vec<_>>(), vec![(moved, escaped)]);
        let before = [("card".into(), vec![original, escaped])].into_iter().collect();
        let after = [("card".into(), vec![badge, escaped, Rect {x: 1000., ..escaped}])].into_iter().collect();
        assert_eq!(super::new_authored_outside(&before, &after, area),
            vec![("card".into(), Rect {x: 1000., ..escaped})]);
    }

    #[test]
    fn only_disjoint_new_roots_are_reanchored() {
        let area = Rect { x: 340., y: 220., width: 150., height: 85. };
        let origin = Rect { x: 0., y: 0., width: 70., height: 40. };
        assert_eq!(super::anchor_new_root(origin, area), Rect {
            x: 340., y: 220., ..origin
        });
        let overlapping_badge = Rect { x: 390., y: 200., ..origin };
        assert_eq!(super::anchor_new_root(overlapping_badge, area), overlapping_badge);
        let off_area = Rect { x: 510., y: 250., ..origin };
        assert_eq!(super::anchor_new_root(off_area, area), Rect {
            x: 340., y: 220., ..origin
        });
    }

    #[test]
    fn turn_zero_uses_drawn_bounds_verbatim_and_resolves_selected_frames_in_the_target_size() {
        let mut project = Project::new(
            "Offset page".into(),
            Viewport {
                width: 1440,
                height: 900,
            },
            Appearance::Light,
        )
        .unwrap();
        let page = &mut project.pages[0];
        let page_id = page.id;
        let mut smaller = page.base_size().clone();
        smaller.id = Uuid::new_v4();
        smaller.width = 740;
        smaller.x = -740.;
        smaller.y = 310.;
        let size_id = smaller.id;
        page.sizes.push(smaller);

        let mut group = empty_element(
            ElementKind::Group,
            Rect {
                x: 100.,
                y: 80.,
                width: 280.,
                height: 220.,
            },
        );
        group.layout = ElementLayout::Free;
        let mut child = empty_element(
            ElementKind::Box,
            Rect {
                x: 33.5,
                y: 26.,
                width: 96.,
                height: 40.,
            },
        );
        child.name = Some("Badge dock".into());
        let child_id = child.id;
        group.children.push(child);
        page.size_mut(size_id).unwrap().elements = vec![group].into();

        let area = Rect {
            x: 226.5,
            y: 144.25,
            width: 190.,
            height: 105.5,
        };
        let text = target_region_context(&project, Some(area), &[child_id]).unwrap();
        let (drawn, rest) = text.split_once('\n').unwrap();
        assert_eq!(
            drawn,
            "Requested target area (page-local px): x=226.5, y=144.25, width=190, height=105.5"
        );
        let selected = rest
            .strip_prefix("Selected target bounds (page-local px):\n")
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(selected).unwrap(),
            json!([{
                "id":child_id, "pageId":page_id, "sizeId":size_id, "name":"Badge dock", "kind":"box",
                "x":133.5, "y":106., "width":96., "height":40.,
            }])
        );
    }
}
