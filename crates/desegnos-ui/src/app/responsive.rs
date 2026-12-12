use super::*;
use gpui_component::slider::{Slider, SliderEvent, SliderState};

pub(super) struct WidthSlider {
    size: Uuid,
    min: u32,
    max: u32,
    state: Entity<SliderState>,
}

pub(super) fn preview(
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
    width: u32,
) -> Option<Project> {
    let page = project.page(page_id).ok()?;
    page.size(size_id)?;
    // Last layout wins when widths tie, as in the public responsive export.
    let source = page.sizes.iter().filter(|size| size.width <= width)
        .max_by_key(|size| size.width)
        .or_else(|| page.sizes.iter().rev().min_by_key(|size| size.width))?;
    let mut result = project.clone();
    let target = result.pages.iter_mut().find(|page| page.id == page_id)?.size_mut(size_id)?;
    if source.id != size_id {
        *target = desegnos_core::copy_into_layout(project, page_id, source.id, size_id).ok()?;
    }
    target.width = width;
    Some(result)
}

impl AppView {
    pub(super) fn responsive_width(
        &mut self,
        body: Stateful<Div>,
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
        if state.read(cx).value().start() != shown as f32 {
            state.update(cx, |s, cx| s.set_value(shown as f32, window, cx));
        }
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
    fn independent_width_preview_reads_mobile_without_replacing_desktop_artwork() {
        let mut project = Project::untitled(
            "Width preview".into(),
            Appearance::Light,
            CanvasTemplate::Website,
        ).unwrap();
        let page = &mut project.pages[0];
        let page_id = page.id;
        let desktop = page.sizes[0].id;
        let desktop_width = page.sizes[0].width;
        let mobile = page.sizes.iter().min_by_key(|size| size.width).unwrap().id;
        let desktop_node = empty_element(ElementKind::Box, Rect {
            x: 63., y: 12., width: 200., height: 50.,
        });
        let mobile_node = empty_element(ElementKind::Text, Rect {
            x: 7., y: 9., width: 90., height: 40.,
        });
        page.size_mut(desktop).unwrap().elements.push(desktop_node.clone());
        page.size_mut(mobile).unwrap().elements.push(mobile_node.clone());
        let original = project.clone();
        let shown = preview(&project, page_id, desktop, 390).unwrap();
        let page = shown.page(page_id).unwrap();
        let crop = page.size(desktop).unwrap();
        assert_eq!(crop.width, 390);
        assert_eq!(shown.revision, project.revision);
        assert_eq!(crop.elements[0].rect, mobile_node.rect);
        assert_eq!(crop.elements[0].kind, mobile_node.kind);
        assert_ne!(crop.elements[0].id, mobile_node.id);
        assert_eq!(page.size(mobile), original.page(page_id).unwrap().size(mobile));
        let original_mobile = desegnos_core::canvas_snapshot(&project, page_id, mobile).unwrap();
        let shown_mobile = desegnos_core::canvas_snapshot(&shown, page_id, mobile).unwrap();
        assert_eq!((original_mobile.svg, original_mobile.bounds), (shown_mobile.svg, shown_mobile.bounds));
        let full = preview(&project, page_id, desktop, desktop_width).unwrap();
        assert_eq!(full.page(page_id).unwrap().size(desktop).unwrap().elements[0], desktop_node);
        assert_eq!(project, original);
        assert_eq!(project.page(page_id).unwrap().size(desktop).unwrap().elements[0], desktop_node);
    }
}
