use super::*;

pub(super) fn preview(
    project: &Project,
    page_id: Uuid,
    size_id: Uuid,
    width: u32,
) -> Option<Project> {
    let page = project.page(page_id).ok()?;
    page.size(size_id)?;
    // Preview the same breakpoint as export. At an ambiguous width, prefer
    // the selected artboard (or the first) rather than silently hiding it.
    use std::cmp::Reverse;
    let source = page.sizes.iter().enumerate().filter(|(_, size)| size.width <= width)
        .max_by_key(|(index, size)| (size.width, size.id == size_id, Reverse(*index)))
        .or_else(|| page.sizes.iter().enumerate()
            .min_by_key(|(index, size)| (size.width, size.id != size_id, *index)))?.1;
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
        _window: &mut Window,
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
        let span = f64::from(max - min);
        let to_width = move |percent: f64| -> u32 {
            let clamped = percent.clamp(0., 100.) / 100.;
            min + (clamped * span).round() as u32
        };
        let committed_width = self
            .width_preview
            .filter(|(p, s, _)| *p == page.id && *s == size.id)
            .map(|(_, _, w)| w)
            .unwrap_or(size.width);
        let committed_pct = (f64::from(committed_width.saturating_sub(min)) / span * 100.).clamp(0., 100.);
        let shown = self
            .slider_value("responsive-width-slider")
            .map(to_width)
            .unwrap_or(committed_width);
        let (page_id, size_id) = (page.id, size.id);
        let slider = self.field_slider(
            "responsive-width-slider",
            Some(committed_pct),
            move |s: &mut AppView, percent, cx| {
                let width = to_width(percent);
                s.width_preview = Some((page_id, size_id, width));
                s.refresh();
                cx.notify();
            },
            move |s: &AppView, percent| {
                let width = to_width(percent);
                preview(s.session.project(), page_id, size_id, width).map(|project| (project, None))
            },
            cx,
        );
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
                    .text_color(crate::theme::tokens(cx).muted)
                    .child(format!("{shown} px")),
            );
        if self.width_preview.is_some() {
            heading = heading.child(self.button(
                "reset-width-preview",
                "Reset",
                |s, _, cx| {
                    s.width_preview = None;
                    s.refresh();
                    cx.notify();
                },
                cx,
            ));
        }
        body.child(heading).child(slider)
    }
}

#[cfg(test)]
mod tests {
    use super::preview;
    use desegnos_core::{Appearance, CanvasDocument, CanvasTemplate, ElementKind, PageCode, Project, Rect, empty_element};
    use uuid::Uuid;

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
        page.size_mut(desktop).unwrap().legacy_elements_mut().push(desktop_node.clone());
        page.size_mut(mobile).unwrap().legacy_elements_mut().push(mobile_node.clone());
        page.size_mut(mobile).unwrap().replace_file_code(Some((PageCode {
            html: "<!doctype html><html><body class=\"phone\">Phone artwork</body></html>".into(),
            css: "@media(max-width:500px){body.phone{background:purple}}".into(),
            js: "const device = 'phone';".into(),
        }).into()));
        let latest = Uuid::new_v4();
        let mut same_width = page.size(desktop).unwrap().clone();
        same_width.id = latest;
        same_width.replace_legacy_elements(Default::default());
        page.sizes.push(same_width);
        let original = project.clone();
        let shown = preview(&project, page_id, desktop, 390).unwrap();
        let page = shown.page(page_id).unwrap();
        let crop = page.size(desktop).unwrap();
        assert_eq!(crop.width, 390);
        assert_eq!(shown.revision, project.revision);
        assert_eq!(crop.elements()[0].rect, mobile_node.rect);
        assert_eq!(crop.elements()[0].kind, mobile_node.kind);
        assert_ne!(crop.elements()[0].id, mobile_node.id);
        assert_eq!(page.size(mobile), original.page(page_id).unwrap().size(mobile));
        let canvas = CanvasDocument::for_editor_layout(&shown, page_id, desktop).unwrap();
        assert!(canvas.html.contains("Phone artwork"));
        assert!(canvas.css.contains("@media(max-width:500px)"));
        let original_mobile = desegnos_core::canvas_snapshot(&project, page_id, mobile).unwrap();
        let shown_mobile = desegnos_core::canvas_snapshot(&shown, page_id, mobile).unwrap();
        assert_eq!((original_mobile.svg, original_mobile.bounds), (shown_mobile.svg, shown_mobile.bounds));
        let full = preview(&project, page_id, desktop, desktop_width).unwrap();
        assert_eq!(full.page(page_id).unwrap().size(desktop).unwrap().elements()[0], desktop_node);
        let other = preview(&project, page_id, latest, desktop_width).unwrap();
        assert!(other.page(page_id).unwrap().size(latest).unwrap().elements().is_empty());
        assert_eq!(project, original);
        assert_eq!(project.page(page_id).unwrap().size(desktop).unwrap().elements()[0], desktop_node);
    }
}
