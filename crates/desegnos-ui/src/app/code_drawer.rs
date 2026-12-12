use super::code_targets::{self, Tab, Targets};
use super::*;
use gpui_component::input::{Input, InputEvent, InputState, RopeExt as _};

#[path = "code_drawer_format.rs"]
mod formatting;

pub(super) const DEFAULT_WIDTH: f64 = 480.;
const MIN_WIDTH: f64 = 260.;
const MAX_WIDTH: f64 = 840.;
const CANVAS_RESERVE: f64 = 200.;
const EDITOR_SHORTCUTS: &str = "DesegnosCode > Input";
const HIGHLIGHT_QUIET: Duration = Duration::from_millis(40);

gpui::actions!(desegnos_code, [Apply]);

pub(crate) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-enter", Apply, Some(EDITOR_SHORTCUTS)),
        KeyBinding::new(
            "ctrl-home",
            gpui_component::input::MoveToStart,
            Some(EDITOR_SHORTCUTS),
        ),
        KeyBinding::new(
            "ctrl-end",
            gpui_component::input::MoveToEnd,
            Some(EDITOR_SHORTCUTS),
        ),
        KeyBinding::new(
            "ctrl-shift-z",
            gpui_component::input::Redo,
            Some(EDITOR_SHORTCUTS),
        ),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-enter", Apply, Some(EDITOR_SHORTCUTS)),
        KeyBinding::new(
            "ctrl-z",
            gpui_component::input::Undo,
            Some(EDITOR_SHORTCUTS),
        ),
        #[cfg(target_os = "macos")]
        KeyBinding::new(
            "ctrl-f",
            gpui_component::input::Search,
            Some(EDITOR_SHORTCUTS),
        ),
    ]);
}

pub(super) fn dock_width_for_split(window: f64, dock: f64) -> f64 {
    dock.min((window - LEFT - MIN_WIDTH - CANVAS_RESERVE).max(200.))
}

pub(super) fn split_width(window: f64, dock: f64, preferred: f64) -> f64 {
    let max = (window - LEFT - dock - CANVAS_RESERVE).clamp(0., MAX_WIDTH);
    preferred.clamp(MIN_WIDTH.min(max), max)
}

struct Editor {
    input: Entity<InputState>,
    focus: FocusHandle,
    source: String,
    baseline: SharedString,
    dirty: bool,
    conflict: bool,
    range: Option<std::ops::Range<usize>>,
    _subscriptions: [Subscription; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct DomScope {
    pub session: Uuid,
    pub artboard: (Uuid, Uuid),
    pub revision: u64,
}

#[derive(Default)]
pub(super) struct State {
    pub open: bool,
    tab: Tab,
    layout: Option<(Uuid, Uuid, Uuid)>, // project, page, size
    revision: Option<u64>,
    editors: BTreeMap<Tab, Editor>,
    saved_drafts: BTreeMap<(Uuid, Uuid, Uuid), BTreeMap<Tab, Editor>>,
    focus_next: bool,
    task: Option<Task<()>>,
    targets: Targets,
    pub dom_scope: Option<DomScope>,
    pub request: u64,
    pub dom_rects: Vec<Rect>, // local to the iframe's unscaled artboard
}

impl State {
    pub fn clear_dom(&mut self) {
        self.request = self.request.wrapping_add(1);
        self.dom_rects.clear();
        self.dom_scope = None;
    }

    fn clear_highlights(&mut self) -> bool {
        let changed = !self.targets.is_empty() || !self.dom_rects.is_empty();
        self.targets = Targets::default();
        self.task.take();
        self.clear_dom();
        changed
    }
}

impl AppView {
    pub(super) fn code_for_layout(&self, page_id: Uuid, size_id: Uuid) -> desegnos_core::PageCode {
        let project = self.session.project();
        if let Ok(page) = project.page(page_id)
            && let Some(code) = page.size(size_id).and_then(|size| size.code.as_ref())
        {
            return code.clone();
        }
        desegnos_core::generate_layout_code(project, page_id, size_id).unwrap_or_default()
    }

    fn code_boundary(&self) -> Option<(Uuid, &desegnos_core::PageSize)> {
        let (page, layout) = self.active_layout_in(self.session.project())?;
        Some((page.id, layout))
    }

    pub(super) fn code_is_docked(&self) -> bool {
        self.code.open
            && !self.home
            && !self.presenting()
            && !self.session.project().pages.is_empty()
    }

    pub(super) fn code_split_width(&self, window_width: f64) -> f64 {
        if self.code_is_docked() {
            split_width(
                window_width,
                self.dock_width(window_width),
                self.dock_layout.code_width,
            )
        } else {
            0.
        }
    }

    pub(super) fn toggle_code_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let width = f64::from(window.viewport_size().width);
        let before = self.right_inset(width);
        self.code.open = !self.code.open;
        self.code.focus_next = self.code.open;
        if !self.code.open {
            self.code.clear_highlights();
            window.focus(&self.focus);
        }
        self.camera[0] += (before - self.right_inset(width)) / 2.;
        // When an artboard already fits, don't leave it clipped behind the
        // tools after opening Code from a fit-to-all view. At high zoom, keep
        // the current world point centred instead of zooming the user out.
        if self.code.open
            && let Some((_, size)) = self.code_boundary()
        {
            let rect = size.rect();
            let (left, _, view_width, _) = self.surface_box(window);
            let zoom = self.camera[2];
            let page_left = self.camera[0] + rect.x * zoom;
            let page_width = rect.width * zoom;
            if page_width <= view_width
                && (page_left < left || page_left + page_width > left + view_width)
            {
                self.camera[0] = left + (view_width - page_width) / 2. - rect.x * zoom;
            }
        }
        cx.notify();
    }

    pub(super) fn resize_code_pane(&mut self, w: f64, x: f64, offset: f64) {
        let before = self.code_split_width(w);
        let dock = self.dock_width(w);
        self.dock_layout.code_width = split_width(w, dock, w - dock - x + offset).max(MIN_WIDTH);
        self.camera[0] += (before - self.code_split_width(w)) / 2.;
    }

    pub(super) fn code_has_focus(&self, window: &Window, cx: &App) -> bool {
        self.code.open
            && self.code.editors.get(&self.code.tab).is_some_and(|editor| {
                editor.focus.is_focused(window) || editor.focus.contains_focused(window, cx)
            })
    }

    fn code_editing(&self, window: &Window) -> bool {
        self.code.open
            && self
                .code
                .editors
                .get(&self.code.tab)
                .is_some_and(|editor| editor.focus.is_focused(window))
    }

    fn code_input_changed(
        &mut self,
        tab: Tab,
        input: Entity<InputState>,
        content_changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.code.open || self.code.tab != tab {
            return;
        }
        let Some(editor) = self
            .code
            .editors
            .get_mut(&tab)
            .filter(|editor| editor.input == input)
        else {
            return;
        };
        if content_changed {
            let dirty = input.read(cx).text() != editor.baseline.as_ref();
            if std::mem::replace(&mut editor.dirty, dirty) != dirty {
                cx.notify();
            }
        }
        if !window.is_window_active() || !editor.focus.is_focused(window) {
            editor.range = None;
            if self.code.clear_highlights() {
                cx.notify();
            }
            return;
        }
        let range = input.update(cx, |field, cx| {
            let range = field.selected_text_range(true, window, cx)?.range;
            let text = field.text();
            Some(text.offset_utf16_to_offset(range.start)..text.offset_utf16_to_offset(range.end))
        });
        if !content_changed && editor.range == range {
            return;
        }
        editor.range = range.clone();
        self.code.task.take();
        let Some(range) = range else { return };
        let source = input.read(cx).text().clone();
        let timer = cx.background_executor().timer(HIGHLIGHT_QUIET);
        let background = cx.background_executor().clone();
        self.code.task = Some(cx.spawn_in(window, async move |app, cx| {
            timer.await;
            let targets = background
                .spawn(async move { code_targets::targets(tab, &source.to_string(), range) })
                .await;
            let _ = app.update_in(cx, |app, window, cx| {
                if app.code.open
                    && app.code.tab == tab
                    && window.is_window_active()
                    && app.code.editors.get(&tab).is_some_and(|editor| {
                        editor.input == input && editor.focus.is_focused(window)
                    })
                    && app.code.targets != targets
                {
                    app.code.targets = targets;
                    app.code.clear_dom();
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn refresh_code_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.code.editors.get(&self.code.tab) {
            self.code_input_changed(self.code.tab, editor.input.clone(), false, window, cx);
        }
    }

    fn code_editor(
        &mut self,
        tab: Tab,
        source: String,
        baseline: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Editor {
        code_targets::register_languages();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .code_editor(tab.language_name())
                .soft_wrap(false)
                .line_number(true)
                .searchable(true)
                .default_value(baseline.clone())
        });
        let focus = input.focus_handle(cx);
        let changes = cx.subscribe_in(&input, window, move |view, input, event, window, cx| {
            view.code_input_changed(
                tab,
                input.clone(),
                matches!(event, InputEvent::Change),
                window,
                cx,
            );
        });
        let cursor = cx.observe_in(&input, window, move |view, input, window, cx| {
            view.code_input_changed(tab, input, false, window, cx);
        });
        Editor {
            input,
            focus,
            source,
            baseline,
            _subscriptions: [changes, cursor],
            range: None,
            dirty: false,
            conflict: false,
        }
    }

    fn prepare_code_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Uuid> {
        let (page, size) = self.code_boundary().map(|(page, size)| (page, size.id))?;
        let project = self.session.project();
        let key = (project.id, page, size);
        let revision = project.revision;
        if self.code.layout != Some(key) {
            self.code.focus_next |= self.code_has_focus(window, cx);
            if let Some(previous) = self.code.layout.replace(key) {
                let mut dirty = std::mem::take(&mut self.code.editors);
                dirty.retain(|_, editor| editor.dirty);
                if !dirty.is_empty() {
                    self.code.saved_drafts.insert(previous, dirty);
                }
            }
            self.code.saved_drafts.retain(|&(project_id, page, size), _| {
                project_id == project.id
                    && project.page(page).is_ok_and(|page| page.size(size).is_some())
            });
            self.code.revision = None;
            self.code.editors = self.code.saved_drafts.remove(&key).unwrap_or_default();
            self.code.clear_highlights();
        }
        let tab = self.code.tab;
        let reload = !self.code.editors.contains_key(&tab);
        if reload || self.code.revision != Some(revision) {
            let code = self.code_for_layout(page, size);
            let shown: Vec<_> = self
                .code
                .editors
                .keys()
                .copied()
                .chain(reload.then_some(tab))
                .collect();
            for tab in shown {
                let source = match tab {
                    Tab::Html => &code.html,
                    Tab::Css => &code.css,
                    Tab::Js => &code.js,
                };
                let existing = self.code.editors.get_mut(&tab);
                if let Some(editor) = existing {
                    if editor.source == *source {
                        editor.conflict = false;
                        continue;
                    }
                    if editor.input.read(cx).text() == source.as_str() {
                        editor.source.clone_from(source);
                        editor.baseline = source.clone().into();
                        editor.dirty = false;
                        editor.conflict = false;
                        continue;
                    }
                    if editor.dirty {
                        editor.conflict = true;
                        continue;
                    }
                    self.code.focus_next |= self.code.tab == tab && editor.focus.is_focused(window);
                }
                let baseline =
                    SharedString::from(formatting::display_source(tab.key(), source).into_owned());
                let editor = self.code_editor(tab, source.clone(), baseline, window, cx);
                self.code.editors.insert(tab, editor);
            }
            self.code.revision = Some(revision);
        }
        if std::mem::take(&mut self.code.focus_next) {
            let focus = self.code.editors.get(&tab)?.focus.clone();
            window.defer(cx, move |window, _| window.focus(&focus));
        }
        Some(page)
    }

    fn apply_code(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self
            .code
            .editors
            .get(&self.code.tab)
            .filter(|e| e.dirty && !e.conflict && !self.native_busy)
        else {
            return;
        };
        let Some((project, page, size)) = self.code.layout else {
            return;
        };
        if self.session.project().id != project || self.code_artboard() != Some((page, size)) {
            return;
        }
        let mut code = self.code_for_layout(page, size);
        let field = match self.code.tab {
            Tab::Html => &mut code.html,
            Tab::Css => &mut code.css,
            Tab::Js => &mut code.js,
        };
        if *field == editor.source {
            *field = editor.input.read(cx).text().to_string();
            self.execute(
                Command::SetLayoutCode {
                    page_id: page,
                    size_id: size,
                    code,
                },
                cx,
            );
        }
    }

    fn format_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.code.tab;
        let Some(editor) = self.code.editors.get(&tab) else {
            return;
        };
        editor.input.update(cx, |input, cx| {
            let source = input.text().to_string();
            if let std::borrow::Cow::Owned(formatted) =
                formatting::display_source(tab.key(), &source)
                && formatted != source
            {
                let end = input.text().offset_to_offset_utf16(input.text().len());
                input.replace_text_in_range(Some(0..end), &formatted, window, cx);
            }
            input.focus(window, cx);
        });
    }

    fn code_artboard(&self) -> Option<(Uuid, Uuid)> {
        let (page, boundary) = self.code_boundary()?;
        (self.code.layout == Some((self.session.project().id, page, boundary.id)))
            .then_some((page, boundary.id))
    }

    pub(super) fn code_selectors(&self, artboard: (Uuid, Uuid)) -> BTreeSet<String> {
        let mut selectors = self.code.targets.selectors.clone();
        let mut missing = self.code.targets.ids.clone();
        if missing.is_empty() {
            return selectors;
        }
        for hit in &self.hits {
            if (hit.page, hit.size) == artboard && hit.painted {
                missing.remove(&hit.element.id);
                if missing.is_empty() {
                    break;
                }
            }
        }
        selectors.extend(missing.into_iter().map(code_targets::id_selector));
        selectors
    }

    pub(super) fn code_highlight_rects(&self, window: &Window) -> Vec<Rect> {
        if self.code.targets.is_empty()
            || !window.is_window_active()
            || !self.code_editing(window)
            || self.preview_open()
        {
            return vec![];
        }
        let Some(artboard) = self.code_artboard() else {
            return vec![];
        };
        let ids = &self.code.targets.ids;
        let mut rects = Vec::new();
        if !ids.is_empty() {
            rects.extend(
                self.hits
                    .iter()
                    .filter(|h| {
                        (h.page, h.size) == artboard && h.painted && ids.contains(&h.element.id)
                    })
                    .map(|h| h.rect),
            );
        }
        if self
            .code
            .dom_scope
            .is_some_and(|scope| scope.artboard == artboard)
            && let Some(world) = self
                .canvas_project()
                .page(artboard.0)
                .ok()
                .and_then(|page| page.sizes.iter().find(|s| s.id == artboard.1))
                .map(|size| size.rect())
        {
            rects.extend(self.code.dom_rects.iter().map(|r| Rect {
                x: r.x + world.x,
                y: r.y + world.y,
                ..*r
            }));
        }
        let (left, top, right, bottom) = self.canvas_bounds.get();
        let [x, y, zoom] = self.camera;
        rects.retain(|r| {
            x + r.x * zoom < right
                && x + (r.x + r.width) * zoom > left
                && y + r.y * zoom < bottom
                && y + (r.y + r.height) * zoom > top
        });
        rects
    }

    pub(super) fn wants_code_dom(&self, window: &Window) -> bool {
        self.code_artboard().is_some()
            && !self.code.targets.is_empty()
            && self.code_editing(window)
            && window.is_window_active()
            && !self.preview_open()
    }

    pub(super) fn render_code_drawer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let window_width = f64::from(window.viewport_size().width);
        let width = self.code_split_width(window_width) as f32;
        if width <= 0. {
            return None;
        }
        self.prepare_code_editor(window, cx)?;
        let tab = self.code.tab;
        let editor = self.code.editors.get(&tab)?;
        let (input, dirty, conflict) = (editor.input.clone(), editor.dirty, editor.conflict);
        let t = crate::theme::tokens(cx);

        let mut tabs = div().flex().items_center().gap(px(2.)).flex_shrink_0();
        for (id, label, name) in [
            (Tab::Html, "HTML", "code-tab-html"),
            (Tab::Css, "CSS", "code-tab-css"),
            (Tab::Js, "JS", "code-tab-js"),
        ] {
            let active = tab == id;
            let modified = self.code.editors.get(&id).is_some_and(|e| e.dirty);
            tabs = tabs.child(
                div()
                    .id(name)
                    .h(px(26.))
                    .px(px(if width < 340. { 5. } else { 9. }))
                    .flex()
                    .gap(px(4.))
                    .items_center()
                    .rounded(px(crate::theme::RADIUS_SM))
                    .text_size(px(crate::theme::TEXT_XS))
                    .font_weight(if active {
                        crate::theme::WEIGHT_MEDIUM
                    } else {
                        crate::theme::WEIGHT_REGULAR
                    })
                    .bg(if active {
                        t.surface_raised
                    } else {
                        rgba(0x00000000)
                    })
                    .text_color(if active { t.text } else { t.muted })
                    .cursor_pointer()
                    .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.code.tab = id;
                        if let Some(editor) = s.code.editors.get_mut(&id) {
                            editor.range = None;
                        }
                        s.code.clear_highlights();
                        s.code.focus_next = true;
                        cx.notify();
                    }))
                    .child(label)
                    .when(modified, |d| {
                        d.child(div().size(px(4.)).rounded_full().bg(t.muted))
                    }),
            );
        }

        let selected = self.hit().map(|hit| {
            let name = hit.element.name.as_deref().unwrap_or_default().trim();
            if name.is_empty() {
                hit.element.id.to_string()
            } else {
                name.to_owned()
            }
        });
        let apply = crate::ui::primary_button("code-drawer-apply", "Apply", cx)
            .h(px(26.))
            .px(px(8.))
            .tooltip(crate::ui::tip(if cfg!(target_os = "macos") {
                "Apply (⌘↵)"
            } else {
                "Apply (Ctrl+Enter)"
            }));
        let apply = if dirty && !conflict && !self.native_busy {
            apply.on_click(cx.listener(|s, _, _, cx| s.apply_code(cx)))
        } else {
            crate::ui::disabled(apply)
        };
        let header = div()
            .h(px(38.))
            .w_full()
            .flex_shrink_0()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .border_b_1()
            .border_color(t.border)
            .child(tabs)
            .child(div().flex_1().min_w(px(0.)).when_some(
                selected.filter(|_| width >= 375.),
                |d, label| {
                    d.child(
                        div()
                            .max_w_full()
                            .overflow_hidden()
                            .truncate()
                            .px(px(6.))
                            .rounded(px(crate::theme::RADIUS_SM))
                            .bg(t.surface_raised)
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child(label),
                    )
                },
            ))
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(3.))
                    .child(
                        crate::ui::ghost_button("code-format", "Format", cx)
                            .h(px(26.))
                            .px(px(6.))
                            .on_click(cx.listener(|s, _, window, cx| s.format_code(window, cx))),
                    )
                    .child(apply)
                    .child(
                        crate::ui::close_button("code-drawer-close", cx)
                            .tooltip(crate::ui::tip("Close Code"))
                            .on_click(
                                cx.listener(|s, _, window, cx| s.toggle_code_pane(window, cx)),
                            ),
                    ),
            );
        let dragging = matches!(self.dock_drag, Some(dock::Resize::Code { .. }));
        let splitter = div()
            .id("code-pane-splitter")
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(7.))
            .cursor(CursorStyle::ResizeLeftRight)
            .bg(if dragging {
                Hsla::from(t.focus).alpha(0.32)
            } else {
                rgba(0x00000000).into()
            })
            .hover(move |d| d.bg(Hsla::from(t.focus).alpha(0.22)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, window, cx| {
                    let w = f64::from(window.viewport_size().width);
                    let edge = w - s.right_inset(w);
                    s.dock_drag = Some(dock::Resize::Code {
                        offset: f64::from(e.position.x) - edge,
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            );
        Some(
            div()
                .absolute()
                .right(px(self.dock_width(window_width) as f32))
                .top(px(TOP as f32))
                .bottom(px(crate::theme::STATUS_BAR_HEIGHT))
                .w(px(width))
                .flex()
                .flex_col()
                .bg(t.surface)
                .border_l_1()
                .border_color(t.border)
                .overflow_hidden()
                .key_context("DesegnosCode")
                .on_action(cx.listener(|s, _: &Apply, window, cx| {
                    if s.code_editing(window) {
                        s.apply_code(cx);
                    }
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .child(header)
                .when(conflict, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.))
                            .border_b_1()
                            .border_color(t.border)
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.muted)
                            .child("Source changed on the canvas.")
                            .child(
                                crate::ui::ghost_button("code-reload", "Reload", cx).on_click(
                                    cx.listener(|s, _, _, cx| {
                                        s.code.editors.remove(&s.code.tab);
                                        s.code.clear_highlights();
                                        s.code.focus_next = true;
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                })
                .child(
                    div().flex_1().min_h(px(0.)).px(px(8.)).py(px(4.)).child(
                        Input::new(&input)
                            .appearance(false)
                            .size_full()
                            .font_family(crate::theme::FONT_MONO)
                            .text_size(px(crate::theme::TEXT_SM)),
                    ),
                )
                .child(splitter),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{CANVAS_RESERVE, EDITOR_SHORTCUTS, LEFT, dock_width_for_split, split_width};
    use gpui::{KeyBindingContextPredicate, KeyContext};

    #[test]
    fn code_shortcuts_match_nested_input_but_not_other_inputs() {
        let shortcuts = KeyBindingContextPredicate::parse(EDITOR_SHORTCUTS).unwrap();
        let code = KeyContext::parse("DesegnosCode").unwrap();
        let input = KeyContext::parse("Input").unwrap();
        assert_eq!(shortcuts.depth_of(&[code, input.clone()]), Some(2));
        assert_eq!(shortcuts.depth_of(&[input]), None);
    }

    #[test]
    fn splits_the_available_viewport_without_covering_the_canvas_or_dock() {
        assert_eq!(dock_width_for_split(760., 600.), 300.);
        assert_eq!(
            split_width(760., dock_width_for_split(760., 600.), 480.),
            260.
        );
        for (window, dock, want, used) in [
            (1380., 264., 480., 480.),
            (1200., 264., 90., 260.),
            (1800., 264., 1200., 840.),
            (760., 264., 480., 296.),
            (600., 264., 480., 136.),
            (450., 264., 480., 0.),
        ] {
            let got = split_width(window, dock, want);
            assert_eq!(got, used);
            let space = window - LEFT - dock;
            assert!(space - got >= CANVAS_RESERVE.min(space));
        }
    }
}
