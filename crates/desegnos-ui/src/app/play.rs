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
        let target = self
            .boundary
            .or_else(|| self.selected.map(|(p, _, s)| (p, s)))
            .or_else(|| {
                self.session
                    .project()
                    .pages
                    .iter()
                    .find(|p| p.id == self.session.project().home_page_id)
                    .or_else(|| self.session.project().pages.first())
                    .and_then(|p| p.sizes.first().map(|s| (p.id, s.id)))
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
        // React frames a slide like "Fit all": the same 48px margin, centred, never past 100%,
        // in the whole window while presenting and in the canvas surface otherwise.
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
            Rect {
                x: size.x,
                y: size.y,
                width: size.width as f64,
                height: size.height as f64,
            },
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
        let all = project
            .pages
            .iter()
            .flat_map(|p| {
                p.sizes
                    .first()
                    .map(|s| desegnos_core::resolve_for_size(project, p, s.id))
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>();
        fn synthetic(elements: &mut [Element], target: Uuid) {
            for (index, e) in elements.iter_mut().enumerate() {
                let digest = desegnos_core::digest(format!("play:{target}:{index}").as_bytes());
                e.id = Uuid::parse_str(&digest[..32]).expect("digest id");
                synthetic(&mut e.children, e.id);
            }
        }
        fn walk(elements: &mut [Element], all: &[Element], play: &Play) {
            for e in elements {
                if let Some(hidden) = play.hidden.get(&e.id) {
                    e.visible = !*hidden;
                }
                if let Some(source) = play.swaps.get(&e.id).and_then(|id| find(all, *id)) {
                    e.text = source.text.clone();
                    e.image = source.image;
                    e.url = source.url.clone();
                    e.kind = source.kind.clone();
                    e.style = source.style.clone();
                    e.children = source.children.clone();
                    synthetic(&mut e.children, e.id);
                    continue;
                }
                walk(&mut e.children, all, play);
            }
        }
        walk(elements, &all, play);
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
        let x = (f64::from(position.x) - self.camera[0]) / self.camera[2];
        let y = (f64::from(position.y) - self.camera[1]) / self.camera[2];
        let Some(hit) = self.hits.iter().rev().find(|h| {
            h.page == page
                && h.size == size
                && h.painted
                && x >= h.rect.x
                && y >= h.rect.y
                && x <= h.rect.x + h.rect.width
                && y <= h.rect.y + h.rect.height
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
        match action {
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
            }
            PlayAction::Show { element } => {
                play.hidden.insert(element, false);
            }
            PlayAction::Hide { element } => {
                play.hidden.insert(element, true);
            }
            PlayAction::Toggle { element } => {
                let hidden = !play.hidden.get(&element).copied().unwrap_or(false);
                play.hidden.insert(element, hidden);
            }
            PlayAction::Swap {
                element,
                with_element,
            } => {
                play.swaps.insert(element, with_element);
            }
        }
        self.refresh();
        cx.notify();
    }
    /// `.play-pill`: the "Playing …" status with its Stop button, over the canvas.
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
        for (image, r) in self.visible_tiles_in(
            Rect {
                x: 0.,
                y: 0.,
                width: w,
                height: h,
            },
            window,
            None,
        ) {
            root = root.child(
                img(image)
                    .absolute()
                    .left(px((x + r.x * z) as f32))
                    .top(px((y + r.y * z) as f32))
                    .w(px((r.width * z) as f32))
                    .h(px((r.height * z) as f32)),
            );
        }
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
