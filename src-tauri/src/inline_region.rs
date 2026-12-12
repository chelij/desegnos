use desegnos_core::{
    Element, Project, Rect, canvas_layout_bounds, default_layer_name_base, resolve_for_size,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt::Write};
use uuid::Uuid;

pub(super) fn target_region_context(
    project: &Project,
    size_id: Option<Uuid>,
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
        let bounds = selected_targets(project, size_id, element_ids);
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

fn selected_targets(project: &Project, size_id: Option<Uuid>, ids: &[Uuid]) -> Vec<Value> {
    // Resolve each owning artboard once; its bounds are in page-local pixels.
    let mut pages = BTreeMap::<(Uuid, Uuid), Vec<Uuid>>::new();
    for id in ids {
        if let Some((page, layout, _)) = project.element_with_size(*id) {
            let layout = if project.schema_version < 15 {
                size_id.and_then(|id| page.size(id)).unwrap_or(layout)
            } else {
                layout
            };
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
        let elements = resolve_for_size(project, page, size.id);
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
        Appearance, ElementKind, ElementLayout, ElementOverride, Project, Rect, Viewport,
        empty_element,
    };
    use serde_json::{Value, json};
    use uuid::Uuid;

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
        project.schema_version = 14;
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
                x: 12.,
                y: 16.,
                width: 45.,
                height: 22.,
            },
        );
        child.name = Some("Badge dock".into());
        let child_id = child.id;
        child.overrides.insert(
            size_id,
            ElementOverride {
                rect: Some(Rect {
                    x: 33.5,
                    y: 26.,
                    width: 96.,
                    height: 40.,
                }),
                automatic: false,
                ..Default::default()
            },
        );
        group.children.push(child);
        page.elements = vec![group].into();

        let area = Rect {
            x: 226.5,
            y: 144.25,
            width: 190.,
            height: 105.5,
        };
        let text = target_region_context(&project, Some(size_id), Some(area), &[child_id]).unwrap();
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
