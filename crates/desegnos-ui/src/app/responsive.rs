use super::*;
use gpui_component::slider::{Slider, SliderEvent, SliderState};

pub(super) struct WidthSlider {
    size: Uuid,
    min: u32,
    max: u32,
    state: Entity<SliderState>,
}

// Match the website's breakpoint choice while keeping the project and its history intact.
pub(super) fn preview(
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
    width: u32,
) -> Option<Project> {
    let page = project.page(page_id).ok()?;
    page.size(size_id)?;
    let mut sizes = page.sizes.iter().collect::<Vec<_>>();
    sizes.sort_by_key(|s| (s.width, s.id));
    let source = sizes
        .iter()
        .rev()
        .find(|s| s.width <= width)
        .copied()
        .or_else(|| sizes.first().copied())?;
    let desired = desegnos_core::resolve_for_size(project, page, source.id);
    fn collect(elements: &[Element], map: &mut BTreeMap<Uuid, Element>) {
        for element in elements {
            map.insert(element.id, element.clone());
            collect(&element.children, map);
        }
    }
    let mut resolved = BTreeMap::new();
    collect(&desired, &mut resolved);
    fn override_tree(elements: &mut [Element], map: &BTreeMap<Uuid, Element>, size: Uuid) {
        for element in elements {
            element.link = None;
            if let Some(desired) = map.get(&element.id) {
                element.overrides.insert(
                    size,
                    desegnos_core::ElementOverride {
                        rect: Some(desired.rect),
                        style: Some(desired.style.clone()),
                        layout: Some(desired.layout.clone()),
                        hidden: !desired.visible,
                        text: Some(desired.text.clone()),
                        ..Default::default()
                    },
                );
            }
            override_tree(&mut element.children, map, size);
        }
    }
    let mut result = project.clone();
    let target = result.pages.iter_mut().find(|p| p.id == page_id)?;
    target.elements = page
        .elements
        .iter()
        .map(|e| desegnos_core::resolve_element(project, e))
        .collect();
    override_tree(&mut target.elements, &resolved, size_id);
    target.sizes.iter_mut().find(|s| s.id == size_id)?.width = width;
    Some(result)
}

impl AppView {
    pub(super) fn responsive_width(
        &mut self,
        mut body: Stateful<Div>,
        page: &desegnos_core::Page,
        size: &desegnos_core::PageSize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let min = page
            .sizes
            .iter()
            .map(|s| s.width)
            .min()
            .unwrap_or(size.width);
        let max = page
            .sizes
            .iter()
            .map(|s| s.width)
            .max()
            .unwrap_or(size.width);
        if page.output != desegnos_core::OutputType::Webpage || min == max {
            return body;
        }
        let shown = self
            .width_preview
            .filter(|(p, s, _)| *p == page.id && *s == size.id)
            .map(|(_, _, w)| w)
            .unwrap_or(size.width);
        if self
            .width_slider
            .as_ref()
            .is_none_or(|slider| slider.size != size.id || slider.min != min || slider.max != max)
        {
            let state = cx.new(|_| {
                SliderState::new()
                    .max(max as f32)
                    .min(min as f32)
                    .step(1.)
                    .default_value(shown as f32)
            });
            let (page_id, size_id) = (page.id, size.id);
            cx.subscribe(&state, move |s, _, event: &SliderEvent, cx| {
                let SliderEvent::Change(value) = event;
                s.width_preview = Some((page_id, size_id, value.start().round() as u32));
                s.refresh();
                cx.notify();
            })
            .detach();
            self.width_slider = Some(WidthSlider {
                size: size.id,
                min,
                max,
                state,
            });
        }
        let state = self.width_slider.as_ref().unwrap().state.clone();
        // Programmatic changes do not emit a user Change event.
        if state.read(cx).value().start() != shown as f32 {
            state.update(cx, |s, cx| s.set_value(shown as f32, window, cx));
        }
        // `boundary-preview-heading`: the label sits left, the pixel value right-aligned.
        let mut heading = div()
            .w_full()
            .min_h(px(crate::theme::CONTROL_MD))
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_3))
            .child(
                div()
                    .flex_none()
                    .text_size(px(crate::theme::TEXT_SM))
                    .child("Width"),
            )
            .child(
                div()
                    .ml_auto()
                    .text_size(px(crate::theme::TEXT_XS))
                    .child(format!("{shown} px")),
            );
        if self.width_preview.is_some() {
            heading = heading.child(self.button(
                "reset-width-preview",
                "Reset",
                |s, _, cx| {
                    s.width_preview = None;
                    s.width_slider = None;
                    s.refresh();
                    cx.notify();
                },
                cx,
            ));
        }
        body.child(heading)
            .child(Slider::new(&state).horizontal())
    }
}

#[cfg(test)]
mod tests {
    use super::preview;
    use desegnos_core::{Appearance, CanvasTemplate, ElementKind, Project, Rect, empty_element};

    #[test]
    fn preview_uses_the_website_breakpoint_without_mutating_saved_sizes_or_other_views() {
        let mut project = Project::untitled(
            "Width preview".into(),
            Appearance::Light,
            CanvasTemplate::Website,
        )
        .unwrap();
        project.pages[0].sizes.sort_by_key(|s| s.width);
        let page = &mut project.pages[0];
        let (small, large) = (
            page.sizes.first().unwrap().clone(),
            page.sizes.last().unwrap().clone(),
        );
        let mut element = empty_element(
            ElementKind::Box,
            Rect {
                x: 40.,
                y: 30.,
                width: 240.,
                height: 120.,
            },
        );
        let narrow = Rect {
            x: 10.,
            y: 20.,
            width: 100.,
            height: 80.,
        };
        element.overrides.insert(
            small.id,
            desegnos_core::ElementOverride {
                rect: Some(narrow),
                ..Default::default()
            },
        );
        let id = element.id;
        page.elements.push(element);
        let page_id = page.id;
        let original = project.clone();
        let width = small.width + 1;
        let shown = preview(&project, page_id, large.id, width).unwrap();
        assert_eq!(project, original);
        assert_eq!(shown.pages[0].size(large.id).unwrap().width, width);
        assert_eq!(shown.revision, project.revision);
        assert_eq!(
            desegnos_core::resolve_for_size(&shown, &shown.pages[0], large.id)[0].rect,
            narrow
        );
        assert_eq!(
            desegnos_core::resolve_for_size(&shown, &shown.pages[0], small.id)[0].id,
            id
        );
        let original_view = desegnos_core::canvas_snapshot(&project, page_id, small.id).unwrap();
        let other_view = desegnos_core::canvas_snapshot(&shown, page_id, small.id).unwrap();
        assert_eq!(original_view.svg, other_view.svg);
        assert_eq!(original_view.bounds, other_view.bounds);
        let full = preview(&project, page_id, large.id, large.width).unwrap();
        assert_eq!(
            desegnos_core::resolve_for_size(&full, &full.pages[0], large.id)[0].rect,
            project.pages[0].elements[0].rect
        );
    }
}
