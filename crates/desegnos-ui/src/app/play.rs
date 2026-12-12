use super::view::{FIT_MAX_ZOOM, FIT_PADDING};
use super::*;
use desegnos_core::{PlayAction, PointerSource};
pub(super) struct Play {
    pub boundary: Uuid,
    pub size: Uuid,
    pub hidden: BTreeMap<Uuid, bool>,
    pub swaps: BTreeMap<Uuid, Uuid>,
    pub camera: [f64; 3],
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
            let roots = if project.schema_version > desegnos_core::LEGACY_LAYOUT_SCHEMA_VERSION {
                &size.elements
            } else {
                &page.elements
            };
            if !may_supply_swap_source(project, roots, &needed) {
                continue;
            }
            let elements = desegnos_core::resolve_for_size(project, page, size.id);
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
            self.preview_url = None;
            self.invoke("close_preview", json!({}), cx);
            return;
        }
        if let Some(play) = self.play.take() {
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
                        .border_color(t.accent_mix_40)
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
        root = root.child(super::canvas_tiles::paint_canvas_tiles(tiles, [x, y], z));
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
        Appearance, Element, ElementKind, ElementOverride, LinkedDefinition, Project, Rect,
        Viewport, empty_element, nested_element_id, resolve_for_size,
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

    fn legacy_apply(elements: &mut [Element], all: &[Element], play: &Play) {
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
                legacy_apply(&mut element.children, all, play);
            }
        }
    }

    #[test]
    fn selective_swap_lookup_matches_legacy_order_and_synthetic_children() {
        let mut project = Project::new(
            "Swap fixture".into(),
            Viewport {
                width: 1024,
                height: 768,
            },
            Appearance::Light,
        )
        .unwrap();
        let page = project.pages[0].clone();
        let mut source_page = page.clone();
        let mut duplicate_page = page.clone();
        let mut skipped_page = page.clone();
        skipped_page.sizes.clear();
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
        let mut shadow = layer(6, "unresolved raw child");
        let raw_only = shadow.id;
        shadow.link = Some(link);
        link_root.children.push(shadow);

        let mut direct = layer(7, "base");
        let size = source_page.sizes[0].id;
        direct.overrides.insert(
            size,
            ElementOverride {
                text: Some("first-size override".into()),
                ..Default::default()
            },
        );
        skipped_page.elements = vec![layer(direct.id.as_u128(), "no usable size")].into();
        source_page.elements = vec![link_root.clone(), direct.clone()].into();
        duplicate_page.elements = vec![
            layer(nested.as_u128(), "late raw duplicate"),
            layer(direct.id.as_u128(), "late duplicate"),
        ]
        .into();
        project.schema_version = desegnos_core::LEGACY_LAYOUT_SCHEMA_VERSION;
        project.pages = vec![skipped_page, source_page, duplicate_page];
        assert!(!may_supply_swap_source(
            &project,
            &project.pages[1].elements,
            &BTreeSet::from([raw_only]),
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
            boundary: page.id,
            size,
            camera: [0.; 3],
            hidden: BTreeMap::from([(display[0].id, true), (display[2].children[0].id, true)]),
            swaps: BTreeMap::from([
                (display[0].id, nested),
                (display[1].id, direct.id),
                (display[2].id, raw_only),
                (nested, direct.id),
                (Uuid::from_u128(91), Uuid::from_u128(92)),
            ]),
        };
        let mut needed = BTreeSet::new();
        needed_swap_sources(&display, &play.swaps, &mut needed);
        assert_eq!(needed, BTreeSet::from([nested, direct.id, raw_only]));
        let found = swap_sources(&project, needed);
        assert_eq!(found.len(), 2);
        assert_eq!(found[&nested].text, "nested first");
        assert_eq!(found[&direct.id].text, "first-size override");
        let all = project
            .pages
            .iter()
            .flat_map(|page| {
                page.sizes
                    .first()
                    .map(|size| resolve_for_size(&project, page, size.id))
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>();
        let mut expected = display.clone();
        legacy_apply(&mut expected, &all, &play);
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
}
