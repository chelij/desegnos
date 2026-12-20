use super::view::{FIT_MAX_ZOOM, FIT_PADDING};
use super::*;
use desegnos_core::{PlayAction, PointerSource};
struct MasterOverlayCache {
    key: (Uuid, Uuid, u64, u32),
    image: Arc<RenderImage>,
}

pub(super) struct Play {
    pub boundary: Uuid,
    pub size: Uuid,
    pub hidden: BTreeMap<Uuid, bool>,
    pub swaps: BTreeMap<Uuid, Uuid>,
    pub camera: [f64; 3],
    pub notes_open: bool,
    master_cache: Option<MasterOverlayCache>,
}

fn strip_svg_background_rect(svg: &str) -> String {
    const PREFIX: &str = "<rect width=\"100%\" height=\"100%\" fill=\"";
    let Some(start) = svg.find(PREFIX) else {
        return svg.to_owned();
    };
    let Some(rel_end) = svg[start..].find("/>") else {
        return svg.to_owned();
    };
    let end = start + rel_end + 2;
    let mut out = String::with_capacity(svg.len() - (end - start));
    out.push_str(&svg[..start]);
    out.push_str(&svg[end..]);
    out
}

fn slide_number_badge_text(project: &Project, active_page: Uuid) -> Option<String> {
    if !project.styles.slide_deck.show_slide_numbers {
        return None;
    }
    let slides: Vec<Uuid> = project
        .pages
        .iter()
        .filter(|page| page.output == OutputType::Slide)
        .map(|page| page.id)
        .collect();
    let index = slides.iter().position(|&id| id == active_page)?;
    Some(format!("{} / {}", index + 1, slides.len()))
}

fn master_slide_for_page(project: &Project, page_id: Uuid) -> Option<Uuid> {
    let active_page = project.page(page_id).ok()?;
    if active_page.output != OutputType::Slide {
        return None;
    }
    let master_id = project.styles.slide_deck.master_page_id?;
    if master_id == page_id {
        return None;
    }
    project
        .pages
        .iter()
        .find(|p| p.id == master_id && p.output == OutputType::Slide)
        .map(|p| p.id)
}

fn find(elements: &[Element], id: Uuid) -> Option<&Element> {
    for e in elements {
        if e.id == id {
            return Some(e);
        }
        if let Some(e) = find(&e.children, id) {
            return Some(e);
        }
    }
    None
}
fn may_supply_swap_source(
    project: &Project,
    elements: &[Element],
    needed: &BTreeSet<Uuid>,
) -> bool {
    elements.iter().any(|element| {
        needed.contains(&element.id)
            || match element.link.and_then(|id| project.linked.get(&id)) {
                Some(definition) => {
                    !definition.master.children.is_empty()
                        && needed
                            .iter()
                            .any(|id| id.as_bytes()[..12] == element.id.as_bytes()[..12])
                }
                None => may_supply_swap_source(project, &element.children, needed),
            }
    })
}

fn needed_swap_sources(
    elements: &[Element],
    swaps: &BTreeMap<Uuid, Uuid>,
    needed: &mut BTreeSet<Uuid>,
) {
    for element in elements {
        if let Some(source) = swaps.get(&element.id) {
            needed.insert(*source);
        }
        needed_swap_sources(&element.children, swaps, needed);
    }
}

fn swap_sources(project: &Project, mut needed: BTreeSet<Uuid>) -> BTreeMap<Uuid, Element> {
    let mut sources = BTreeMap::new();
    for page in &project.pages {
        if needed.is_empty() {
            break;
        }
        for size in &page.sizes {
            if needed.is_empty() {
                break;
            }
            if !may_supply_swap_source(project, &size.elements, &needed) {
                continue;
            }
            let elements = desegnos_core::resolve_layout_elements(project, page, size.id);
            needed.retain(|id| match find(&elements, *id) {
                Some(source) => {
                    sources.insert(*id, source.clone());
                    false
                }
                None => true,
            });
        }
    }
    sources
}

fn set_visibility(play: &mut Play, element: Uuid, hidden: bool) -> bool {
    if play.hidden.get(&element) == Some(&hidden) {
        return false;
    }
    play.hidden.insert(element, hidden);
    true
}

fn apply_play(elements: &mut [Element], sources: &BTreeMap<Uuid, Element>, play: &Play) {
    fn synthetic(elements: &mut [Element], target: Uuid) {
        for (index, e) in elements.iter_mut().enumerate() {
            let digest = desegnos_core::digest(format!("play:{target}:{index}").as_bytes());
            e.id = Uuid::parse_str(&digest[..32]).expect("digest id");
            synthetic(&mut e.children, e.id);
        }
    }

    for e in elements {
        if let Some(hidden) = play.hidden.get(&e.id) {
            e.visible = !*hidden;
        }
        if let Some(source) = play.swaps.get(&e.id).and_then(|id| sources.get(id)) {
            e.text = source.text.clone();
            e.image = source.image;
            e.url = source.url.clone();
            e.kind = source.kind.clone();
            e.style = source.style.clone();
            e.children = source.children.clone();
            synthetic(&mut e.children, e.id);
            continue;
        }
        apply_play(&mut e.children, sources, play);
    }
}

impl AppView {
    pub(super) fn presenting(&self) -> bool {
        self.play.is_some()
            && !self.session.project().pages.is_empty()
            && self
                .session
                .project()
                .pages
                .iter()
                .all(|p| p.output == desegnos_core::OutputType::Slide)
    }
    pub(super) fn toggle_play(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cache.remove("playing-preview").is_some() {
            self.web = None;
        self.close_preview_cef();
            self.preview_url = None;
            self.invoke("close_preview", json!({}), cx);
            return;
        }
        if let Some(mut play) = self.play.take() {
            if let Some(cache) = play.master_cache.take() {
                let _ = window.drop_image(cache.image);
            }
            self.camera = play.camera;
            self.refresh();
            cx.notify();
            return;
        }
        let target = self.boundary_target(|project| {
            project
                .pages
                .iter()
                .find(|p| p.id == project.home_page_id)
                .or_else(|| project.pages.first())
        });
        self.web = None;
        self.close_preview_cef();
        self.preview_url = None;
        self.invoke("close_preview", json!({}), cx);
        let Some((boundary, size)) = target else {
            return;
        };
        self.flush_properties(cx);
        let needs_browser = self
            .session
            .project()
            .page(boundary)
            .is_ok_and(|page| page.output == desegnos_core::OutputType::Webpage)
            && self.session.project().pointers.iter().any(|p| {
                if !matches!(p.from,PointerSource::Element{page_id,..}|PointerSource::Boundary{page_id,..} if page_id==boundary) || p.kind != desegnos_core::PointerKind::Change {
                    return false;
                }
                let self_target = match (&p.from, &p.to) {
                    (
                        PointerSource::Element {
                            page_id: a,
                            element_id: x,
                            ..
                        },
                        desegnos_core::PointerTarget::Element {
                            page_id: b,
                            element_id: y,
                            ..
                        },
                    ) => a == b && x == y,
                    (
                        PointerSource::Boundary { page_id: a, .. },
                        desegnos_core::PointerTarget::Boundary { page_id: b, .. },
                    ) => a == b,
                    _ => false,
                };
                self_target || p.play.is_none()
            });
        if needs_browser {
            self.boundary = Some((boundary, size));
            self.preview(window, cx);
            self.cache.insert("playing-preview".into(), json!(true));
            return;
        }
        self.play = Some(Play {
            boundary,
            size,
            hidden: BTreeMap::new(),
            swaps: BTreeMap::new(),
            camera: self.camera,
            notes_open: false,
            master_cache: None,
        });
        self.selected = None;
        self.additional.clear();
        self.selected_items.clear();
        self.fit_play(window);
        self.refresh();
        cx.notify();
    }
    fn fit_play(&mut self, window: &Window) {
        let Some(play) = &self.play else { return };
        let Some(size) = self
            .session
            .project()
            .page(play.boundary)
            .ok()
            .and_then(|p| p.size(play.size))
        else {
            return;
        };
        let viewport = if self.presenting() {
            (
                0.,
                0.,
                f64::from(window.viewport_size().width),
                f64::from(window.viewport_size().height),
            )
        } else {
            self.surface_box(window)
        };
        self.camera = self.fit_camera_in(
            viewport,
            size.rect(),
            FIT_PADDING,
            FIT_MAX_ZOOM,
        );
    }
    pub(super) fn slide(&mut self, delta: isize, window: &Window, cx: &mut Context<Self>) {
        let Some(play) = &mut self.play else { return };
        let pages = &self.session.project().pages;
        if let Some(index) = pages.iter().position(|p| p.id == play.boundary) {
            let target =
                (index as isize + delta).clamp(0, pages.len().saturating_sub(1) as isize) as usize;
            if let Some(size) = pages[target].sizes.first() {
                play.boundary = pages[target].id;
                play.size = size.id;
                self.fit_play(window);
                self.refresh();
                cx.notify();
            }
        }
    }
    pub(super) fn play_elements(&self, project: &Project, page: Uuid, elements: &mut [Element]) {
        let Some(play) = self.play.as_ref().filter(|p| p.boundary == page) else {
            return;
        };
        let mut needed = BTreeSet::new();
        if !play.swaps.is_empty() {
            needed_swap_sources(elements, &play.swaps, &mut needed);
        }
        let sources = swap_sources(project, needed);
        apply_play(elements, &sources, play);
    }
    pub(super) fn play_click(
        &mut self,
        position: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(play) = &self.play else { return };
        let page = play.boundary;
        let size = play.size;
        let (x, y) = transform::camera_world(self.camera, position);
        let Some(hit) = self.hits.iter().rev().find(|h| {
            h.page == page
                && h.size == size
                && h.painted
                && h.contains_world((x, y))
        }) else {
            return;
        };
        let mut chain = vec![hit.clone()];
        let mut parent = hit.parent;
        while let Some(id) = parent {
            let Some(h) = self
                .hits
                .iter()
                .find(|h| h.page == page && h.size == size && h.element.id == id)
            else {
                break;
            };
            chain.push(h.clone());
            parent = h.parent;
        }
        let action=chain.iter().find_map(|h|self.session.project().pointers.iter().find(|p|matches!(p.from,PointerSource::Element{page_id,element_id,..}if page_id==page&&element_id==h.element.id)&&p.play.is_some()).and_then(|p|p.play.clone()));
        let action = action.or_else(|| {
            chain
                .iter()
                .filter(|h| {
                    matches!(
                        h.element.kind,
                        ElementKind::Box
                            | ElementKind::Text
                            | ElementKind::Button
                            | ElementKind::Link
                    )
                })
                .find_map(|h| {
                    h.element
                        .url
                        .as_ref()
                        .and_then(|url| {
                            self.session.project().pages.iter().find(|p| &p.path == url)
                        })
                        .map(|p| PlayAction::GoTo { boundary: p.id })
                })
        });
        let Some(action) = action else { return };
        let play = self.play.as_mut().unwrap();
        let changed = match action {
            PlayAction::GoTo { boundary } => {
                if let Some(size) = self
                    .session
                    .project()
                    .page(boundary)
                    .ok()
                    .and_then(|p| p.sizes.first())
                {
                    play.boundary = boundary;
                    play.size = size.id;
                }
                self.fit_play(window);
                true
            }
            PlayAction::Show { element } => set_visibility(play, element, false),
            PlayAction::Hide { element } => set_visibility(play, element, true),
            PlayAction::Toggle { element } => {
                let hidden = !play.hidden.get(&element).copied().unwrap_or(false);
                set_visibility(play, element, hidden)
            }
            PlayAction::Swap {
                element,
                with_element,
            } => {
                play.swaps.insert(element, with_element);
                true
            }
        };
        if changed {
            self.refresh();
            cx.notify();
        }
    }
    pub(super) fn render_play_pill(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let play = self.play.as_ref()?;
        let page = self.session.project().page(play.boundary).ok()?;
        let size = page.size(play.size)?;
        let t = crate::theme::tokens(cx);
        let (width, _) = self.canvas_view(window);
        Some(
            div()
                .absolute()
                .top(px(TOP as f32 + 10.))
                .left(px(LEFT as f32))
                .w(px(width as f32))
                .flex()
                .justify_center()
                .child(
                    div()
                        .h(px(crate::theme::CONTROL_MD))
                        .min_h(px(crate::theme::CONTROL_MD))
                        .pl(px(crate::theme::SPACE_5))
                        .pr(px(crate::theme::SPACE_1))
                        .flex()
                        .items_center()
                        .gap(px(crate::theme::SPACE_3))
                        .rounded(px(crate::theme::RADIUS_PILL))
                        .border_1()
                        .border_color(t.accent_border)
                        .bg(t.accent_tint)
                        .text_color(t.text)
                        .text_size(px(crate::theme::TEXT_XS))
                        .font_weight(crate::theme::WEIGHT_MEDIUM)
                        .whitespace_nowrap()
                        .shadow(t.shadow_1())
                        .child(
                            div()
                                .min_w(px(0.))
                                .truncate()
                                .child(format!("Playing {} · {}", page.name, size.label)),
                        )
                        .child(
                            div()
                                .id("stop-play-pill")
                                .h(px(20.))
                                .min_h(px(20.))
                                .px(px(crate::theme::SPACE_3))
                                .flex()
                                .items_center()
                                .rounded(px(crate::theme::RADIUS_PILL))
                                .border_1()
                                .border_color(t.accent)
                                .bg(t.surface_raised)
                                .text_color(t.accent_ink)
                                .text_size(px(crate::theme::TEXT_XS))
                                .cursor_pointer()
                                .hover(move |d| d.bg(t.selected))
                                .child("Stop")
                                .on_click(cx.listener(|s, _, w, cx| s.toggle_play(w, cx))),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn toggle_presenter_notes(&mut self) {
        if let Some(play) = &mut self.play {
            play.notes_open = !play.notes_open;
        }
    }

    fn master_slide_overlay(
        &mut self,
        window: &mut Window,
        zoom: f64,
    ) -> Option<(Arc<RenderImage>, Rect)> {
        let (active_page, active_size) = self.play.as_ref().map(|p| (p.boundary, p.size))?;
        let project = self.session.project();
        let master_id = master_slide_for_page(project, active_page)?;
        let master_page = project.page(master_id).ok()?;
        let master_size = master_page.sizes.first()?;
        let active_rect = project.page(active_page).ok()?.size(active_size)?.rect();
        let raster_scale = (zoom * f64::from(window.scale_factor())).clamp(0.25, 4.0);
        let scale_bucket = (raster_scale * 100.0).round() as u32;
        let key = (master_id, master_size.id, project.revision, scale_bucket);
        if let Some(image) = self
            .play
            .as_ref()
            .and_then(|p| p.master_cache.as_ref())
            .filter(|c| c.key == key)
            .map(|c| c.image.clone())
        {
            return Some((image, active_rect));
        }
        let master_svg = self
            .surfaces
            .iter()
            .find(|s| s.page == master_id && s.size == master_size.id)
            .map(|s| s.svg.as_ref().to_owned())
            .or_else(|| {
                let elements =
                    desegnos_core::resolve_layout_elements(project, master_page, master_size.id);
                if elements.is_empty() {
                    return None;
                }
                desegnos_core::canvas_snapshot_for_elements_borrowed(
                    project,
                    master_id,
                    master_size.id,
                    &elements,
                )
                .ok()
                .map(|snap| snap.svg)
            })?;
        let overlay_svg = strip_svg_background_rect(&master_svg);
        let image = super::canvas_tiles::raster_svg_region(
            &overlay_svg,
            Rect {
                x: 0.,
                y: 0.,
                width: f64::from(master_size.width),
                height: f64::from(master_size.height),
            },
            raster_scale,
        )?;
        if let Some(play) = &mut self.play {
            if let Some(old) = play.master_cache.replace(MasterOverlayCache {
                key,
                image: image.clone(),
            }) {
                let _ = window.drop_image(old.image);
            }
        }
        Some((image, active_rect))
    }

    pub(super) fn render_presentation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.fit_play(window);
        let (w, h) = (
            f64::from(window.viewport_size().width),
            f64::from(window.viewport_size().height),
        );
        let [x, y, z] = self.camera;
        let mut root = div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(0x111111))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, w, cx| s.play_click(e.position, w, cx)),
            );
        let tiles = self.visible_tiles_in(
            Rect {
                x: 0.,
                y: 0.,
                width: w,
                height: h,
            },
            window,
            cx,
            None,
        );
        let master_overlay = self.master_slide_overlay(window, z);
        root = root.child(super::canvas_tiles::paint_canvas_layers(
            tiles,
            [None, None],
            master_overlay,
            [x, y],
            z,
        ));

        let active_play = self
            .play
            .as_ref()
            .map(|p| (p.boundary, p.size, p.notes_open));
        if let Some((active_page, active_size, notes_open)) = active_play {
            let project = self.session.project();
            if let Some(badge_text) = slide_number_badge_text(project, active_page) {
                let (right_edge, bottom_edge) = project
                    .page(active_page)
                    .ok()
                    .and_then(|page| page.size(active_size))
                    .map(|size| {
                        let rect = size.rect();
                        let right = (w - (x + (rect.x + rect.width) * z)).max(0.) + 16.;
                        let bottom = (h - (y + (rect.y + rect.height) * z)).max(0.) + 16.;
                        (right, bottom)
                    })
                    .unwrap_or((16., 56.));
                root = root.child(
                    div()
                        .absolute()
                        .right(px(right_edge as f32))
                        .bottom(px(bottom_edge as f32))
                        .px(px(crate::theme::SPACE_3))
                        .py(px(crate::theme::SPACE_1))
                        .rounded(px(crate::theme::RADIUS_SM))
                        .bg(rgba(0x181818cc))
                        .text_color(rgb(0xf0f0f0))
                        .text_size(px(crate::theme::TEXT_XS))
                        .font_weight(crate::theme::WEIGHT_MEDIUM)
                        .whitespace_nowrap()
                        .child(badge_text),
                );
            }
            if notes_open {
                let note = project
                    .styles
                    .slide_deck
                    .presenter_notes
                    .get(&active_page)
                    .map(|text| text.trim())
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned);
                root = root.child(
                    div()
                        .absolute()
                        .bottom(px(56.))
                        .left_0()
                        .w_full()
                        .flex()
                        .justify_center()
                        .px(px(crate::theme::SPACE_5))
                        .child(
                            div()
                                .w_full()
                                .max_w(px(640.))
                                .max_h(px(200.))
                                .flex()
                                .flex_col()
                                .overflow_hidden()
                                .rounded(px(crate::theme::RADIUS_MD))
                                .border_1()
                                .border_color(rgb(0x383838))
                                .bg(rgb(0x1c1c1c))
                                .text_color(rgb(0xf0f0f0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .px(px(crate::theme::SPACE_4))
                                        .py(px(crate::theme::SPACE_2))
                                        .border_b_1()
                                        .border_color(rgb(0x2e2e2e))
                                        .child(
                                            div()
                                                .text_size(px(crate::theme::TEXT_XS))
                                                .font_weight(crate::theme::WEIGHT_SEMIBOLD)
                                                .text_color(rgb(0xc8c8c8))
                                                .child("Presenter notes"),
                                        )
                                        .child(
                                            div()
                                                .id("close-presenter-notes")
                                                .px(px(crate::theme::SPACE_2))
                                                .py(px(2.))
                                                .rounded(px(crate::theme::RADIUS_XS))
                                                .text_size(px(crate::theme::TEXT_XS))
                                                .text_color(rgb(0xb0b0b0))
                                                .cursor_pointer()
                                                .hover(|d| d.bg(rgb(0x2e2e2e)).text_color(rgb(0xffffff)))
                                                .child("Hide")
                                                .on_click(cx.listener(|s, _, _, cx| {
                                                    s.toggle_presenter_notes();
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("presenter-notes-scroll")
                                        .flex_1()
                                        .min_h(px(0.))
                                        .overflow_y_scroll()
                                        .px(px(crate::theme::SPACE_4))
                                        .py(px(crate::theme::SPACE_3))
                                        .text_size(px(crate::theme::TEXT_SM))
                                        .text_color(if note.is_some() {
                                            rgb(0xf0f0f0)
                                        } else {
                                            rgb(0x8c8c8c)
                                        })
                                        .child(note.unwrap_or_else(|| {
                                            "No presenter notes for this slide.".into()
                                        })),
                                ),
                        ),
                );
            }
        }

        let notes_label = if self.play.as_ref().is_some_and(|p| p.notes_open) {
            "Hide notes"
        } else {
            "Notes"
        };
        let controls = div()
            .absolute()
            .bottom(px(8.))
            .left_0()
            .w_full()
            .flex()
            .justify_center()
            .child(
                div()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_5))
                    .px(px(crate::theme::SPACE_4))
                    .py(px(crate::theme::SPACE_2))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .bg(rgb(0x242424))
                    .text_color(rgb(0xffffff))
                    .child(self.button(
                        "previous-slide",
                        "Previous",
                        |s, w, cx| s.slide(-1, w, cx),
                        cx,
                    ))
                    .child(self.button("next-slide", "Next", |s, w, cx| s.slide(1, w, cx), cx))
                    .child(self.button(
                        "toggle-presenter-notes",
                        notes_label,
                        |s, _, cx| {
                            s.toggle_presenter_notes();
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(self.button(
                        "stop-presentation",
                        "Stop",
                        |s, w, cx| s.toggle_play(w, cx),
                        cx,
                    )),
            );
        root.child(controls)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Play, apply_play, find, may_supply_swap_source, needed_swap_sources, set_visibility,
        swap_sources,
    };
    use desegnos_core::{
        Appearance, CanvasTemplate, Element, ElementKind, LinkedDefinition, Project, Rect,
        empty_element, nested_element_id, resolve_layout_elements,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use uuid::Uuid;

    fn layer(id: u128, text: &str) -> Element {
        let mut element = empty_element(
            ElementKind::Box,
            Rect {
                x: 0.,
                y: 0.,
                width: 80.,
                height: 60.,
            },
        );
        element.id = Uuid::from_u128(id);
        element.text = text.into();
        element
    }

    fn scan_and_apply(elements: &mut [Element], all: &[Element], play: &Play) {
        for element in elements {
            if let Some(hidden) = play.hidden.get(&element.id) {
                element.visible = !*hidden;
            }
            if let Some(source) = play.swaps.get(&element.id).and_then(|id| find(all, *id)) {
                element.text = source.text.clone();
                element.image = source.image;
                element.url = source.url.clone();
                element.kind = source.kind.clone();
                element.style = source.style.clone();
                element.children = source.children.clone();
                fn synthetic(children: &mut [Element], target: Uuid) {
                    for (index, child) in children.iter_mut().enumerate() {
                        let digest =
                            desegnos_core::digest(format!("play:{target}:{index}").as_bytes());
                        child.id = Uuid::parse_str(&digest[..32]).expect("digest id");
                        synthetic(&mut child.children, child.id);
                    }
                }
                synthetic(&mut element.children, element.id);
            } else {
                scan_and_apply(&mut element.children, all, play);
            }
        }
    }

    #[test]
    fn selective_swap_lookup_finds_layers_in_other_layouts_and_linked_children() {
        let mut project = Project::untitled(
            "Swap fixture".into(), Appearance::Light, CanvasTemplate::Website,
        ).unwrap();
        let page = project.pages[0].id;
        let size = project.pages[0].sizes[0].id;
        let link = Uuid::new_v4();
        let mut link_root = layer(0x1a5abe1300184cc0bc4f2b33ff226137, "linked raw root");
        link_root.link = Some(link);
        let mut master = layer(3, "linked definition root");
        let mut first = layer(4, "nested first");
        first.children.push(layer(5, "nested descendant"));
        master.children.push(first);
        project.linked.insert(
            link,
            LinkedDefinition {
                id: link,
                name: "fixture".into(),
                master,
            },
        );
        let nested = nested_element_id(link_root.id, &[0]);
        let missing = Uuid::from_u128(6);
        let direct = layer(7, "Phone artwork");
        project.pages[0].sizes[2].elements = vec![link_root.clone(), direct.clone()].into();
        assert!(!may_supply_swap_source(
            &project, &project.pages[0].sizes[2].elements, &BTreeSet::from([missing]),
        ));
        let mut display = vec![
            layer(7, "target A"),
            layer(8, "target B"),
            layer(9, "missing source target"),
        ];
        display[2]
            .children
            .push(layer(10, "still walked when missing"));
        let play = Play {
            boundary: page,
            size,
            camera: [0.; 3],
            hidden: BTreeMap::from([(display[0].id, true), (display[2].children[0].id, true)]),
            swaps: BTreeMap::from([
                (display[0].id, nested),
                (display[1].id, direct.id),
                (display[2].id, missing),
                (nested, direct.id),
                (Uuid::from_u128(91), Uuid::from_u128(92)),
            ]),
            notes_open: false,
            master_cache: None,
        };
        let mut needed = BTreeSet::new();
        needed_swap_sources(&display, &play.swaps, &mut needed);
        assert_eq!(needed, BTreeSet::from([nested, direct.id, missing]));
        let found = swap_sources(&project, needed);
        assert_eq!(found.len(), 2);
        assert_eq!(found[&nested].text, "nested first");
        assert_eq!(found[&direct.id].text, "Phone artwork");
        let all = project.pages.iter()
            .flat_map(|page| page.sizes.iter()
                .flat_map(|size| resolve_layout_elements(&project, page, size.id)))
            .collect::<Vec<_>>();
        let mut expected = display.clone();
        scan_and_apply(&mut expected, &all, &play);
        apply_play(&mut display, &found, &play);
        assert_eq!(display, expected);
        assert_ne!(
            display[0].children[0].id,
            nested_element_id(link_root.id, &[0, 0])
        );
        assert!(!display[0].visible);
        assert!(!display[2].children[0].visible);
    }

    #[test]
    fn first_show_overrides_authored_invisibility_and_repeats_are_no_ops() {
        let mut play = Play {
            boundary: Uuid::nil(),
            size: Uuid::nil(),
            camera: [0.; 3],
            hidden: BTreeMap::new(),
            swaps: BTreeMap::new(),
            notes_open: false,
            master_cache: None,
        };
        let mut element = layer(42, "authored hidden");
        element.visible = false;
        assert!(set_visibility(&mut play, element.id, false));
        assert_eq!(play.hidden.get(&element.id), Some(&false));
        apply_play(std::slice::from_mut(&mut element), &BTreeMap::new(), &play);
        assert!(element.visible);
        for _ in 0..200 {
            assert!(!set_visibility(&mut play, element.id, false));
        }
        assert_eq!(play.hidden.get(&element.id), Some(&false));
        apply_play(std::slice::from_mut(&mut element), &BTreeMap::new(), &play);
        assert!(element.visible);
    }

    #[test]
    fn master_svg_background_stripping_and_slide_number_badge() {
        let svg = "<svg viewBox=\"0 0 1920 1080\"><rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/><rect x=\"10\" y=\"10\" width=\"50\" height=\"50\" fill=\"#000\"/></svg>";
        let stripped = super::strip_svg_background_rect(svg);
        assert!(!stripped.contains("width=\"100%\" height=\"100%\""));
        assert!(stripped.contains("x=\"10\" y=\"10\""));

        let mut project =
            Project::untitled("Deck".into(), Appearance::Light, CanvasTemplate::SlideDeck).unwrap();
        let first = project.pages[0].id;
        assert_eq!(super::slide_number_badge_text(&project, first), None);
        project.styles.slide_deck.show_slide_numbers = true;
        assert_eq!(
            super::slide_number_badge_text(&project, first).as_deref(),
            Some("1 / 3")
        );
    }

    #[test]
    fn master_slide_overlay_applies_only_to_non_master_slide_pages_in_mixed_project() {
        let mut project =
            Project::untitled("Mixed Deck".into(), Appearance::Light, CanvasTemplate::SlideDeck)
                .unwrap();
        let master_slide_id = project.pages[0].id;
        let second_slide_id = project.pages[1].id;

        let mut web_page = project.pages[0].clone();
        web_page.id = Uuid::new_v4();
        web_page.name = "Landing".into();
        web_page.output = desegnos_core::OutputType::Webpage;
        let web_page_id = web_page.id;

        let mut image_page = project.pages[0].clone();
        image_page.id = Uuid::new_v4();
        image_page.name = "Poster".into();
        image_page.output = desegnos_core::OutputType::Image;
        let image_page_id = image_page.id;

        project.pages.push(web_page);
        project.pages.push(image_page);
        project.styles.slide_deck.master_page_id = Some(master_slide_id);

        assert_eq!(super::master_slide_for_page(&project, master_slide_id), None);
        assert_eq!(
            super::master_slide_for_page(&project, second_slide_id),
            Some(master_slide_id)
        );
        assert_eq!(super::master_slide_for_page(&project, web_page_id), None);
        assert_eq!(super::master_slide_for_page(&project, image_page_id), None);

        // Non-slide master page id never applies even to Slide pages.
        project.styles.slide_deck.master_page_id = Some(web_page_id);
        assert_eq!(super::master_slide_for_page(&project, second_slide_id), None);
    }
}
