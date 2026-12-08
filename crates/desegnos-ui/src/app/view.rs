use super::*;

const MINIMAP_WIDTH: f64 = 180.;
const MINIMAP_HEIGHT: f64 = 120.;
#[cfg(target_os = "linux")]
pub(super) fn minimap_clip(right: i32, bottom: i32) -> [i32; 4] {
    // Keep the native map and its shadow above the canvas.
    [right - 20 - MINIMAP_WIDTH as i32, bottom - 20 - MINIMAP_HEIGHT as i32,
     MINIMAP_WIDTH as i32 + 16, MINIMAP_HEIGHT as i32 + 16]
}

const MINIMAP_PADDING: f64 = 8.;
/// Content this close to the viewport edge still counts as fitting.
const MINIMAP_FIT_TOLERANCE: f64 = 1.;
const MIN_ZOOM: f64 = 0.001;
const MAX_ZOOM: f64 = 4.;
/// React's FIT_PADDING: room kept on every edge of the canvas area when choosing a fit zoom.
pub(super) const FIT_PADDING: f64 = 48.;
/// Fitting never magnifies past 100%, however small the content is.
pub(super) const FIT_MAX_ZOOM: f64 = 1.;
/// The reference app's canvas starts after its tool strip's 8px, 44px and 6px.
const FIT_LEFT: f64 = crate::theme::SPACE_4 as f64 + 44. + crate::theme::SPACE_3 as f64;

fn zoom_from_slider(value: f64) -> f64 {
    let fraction = (value / 1000.).clamp(0., 1.);
    (MIN_ZOOM * (MAX_ZOOM / MIN_ZOOM).powf(fraction) * 1e6).round() / 1e6
}

fn slider_from_zoom(zoom: f64) -> f32 {
    let bounded = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    (1000. * (bounded / MIN_ZOOM).ln() / (MAX_ZOOM / MIN_ZOOM).ln()).round() as f32
}

/// The status bar's zoom rail keeps React's 84px range and 16px thumb, sized in pixels so the
/// component library's 12px rem cannot shrink the thumb.
const ZOOM_RAIL_WIDTH: f32 = 84.;
const ZOOM_RAIL_HEIGHT: f32 = 20.;
const ZOOM_TRACK_HEIGHT: f32 = 4.5;
const ZOOM_THUMB: f32 = 16.;

/// React's range keeps its thumb inside the rail, so its centre runs from half a thumb in.
fn zoom_rail_fraction(position: Point<Pixels>, bounds: Bounds<Pixels>) -> f32 {
    let travel = (f32::from(bounds.size.width) - ZOOM_THUMB).max(1.);
    ((f32::from(position.x - bounds.left()) - ZOOM_THUMB / 2.) / travel).clamp(0., 1.)
}

/// Dragging the zoom rail; it has no drag preview of its own.
struct ZoomDrag;
impl Render for ZoomDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

fn union(rects: impl IntoIterator<Item = Rect>) -> Option<Rect> {
    transform::bounds_rects(rects)
}

impl AppView {
    /// The canvas viewport in window pixels, beside the tool strip and the dock.
    pub(super) fn canvas_view(&self, window: &Window) -> (f64, f64) {
        (
            (f64::from(window.viewport_size().width) - LEFT - self.right_inset()).max(100.),
            (f64::from(window.viewport_size().height) - TOP - 24.).max(100.),
        )
    }
    /// Shared activation for the canvas's first-page action: click, Enter and Space all come
    /// here, and the guard drops activations that are already queued.
    pub(super) fn activate_add_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.native_busy || !layers::first_run_blank(self.session.project()) {
            return;
        }
        self.add_boundary(Some(window), cx);
        window.focus(&self.focus);
    }
    fn canvas_centre(&self, window: &Window) -> (f64, f64) {
        let (width, height) = self.canvas_view(window);
        (LEFT + width / 2., TOP + height / 2.)
    }
    /// The canvas surface's box in window pixels: the canvas bed less the floating tool strip,
    /// which is the box React's fitCamera frames within.
    pub(super) fn surface_box(&self, window: &Window) -> (f64, f64, f64, f64) {
        let (view_width, height) = self.canvas_view(window);
        // GPUI's tool strip floats over the canvas bed `render` lays down from x = 0.
        let left = if self.panels_hidden { 0. } else { FIT_LEFT };
        (LEFT + left, TOP, (view_width - left).max(1.), height)
    }
    /// React's fitCamera: the padding only shrinks the zoom, so the framed bounds are centred
    /// in the viewport rather than anchored to a corner. Same margins, same clamping.
    pub(super) fn fit_camera_in(
        &self,
        viewport: (f64, f64, f64, f64),
        bounds: Rect,
        padding: f64,
        max_zoom: f64,
    ) -> [f64; 3] {
        let (x, y, width, height) = viewport;
        let zoom = ((width - padding * 2.).max(1.) / bounds.width.max(1.))
            .min((height - padding * 2.).max(1.) / bounds.height.max(1.))
            .clamp(MIN_ZOOM, max_zoom);
        [
            x + width / 2. - bounds.width * zoom / 2. - bounds.x * zoom,
            y + height / 2. - bounds.height * zoom / 2. - bounds.y * zoom,
            zoom,
        ]
    }
    pub(super) fn fit_camera(&self, window: &Window, bounds: Rect) -> [f64; 3] {
        self.fit_camera_in(self.surface_box(window), bounds, FIT_PADDING, FIT_MAX_ZOOM)
    }
    pub(super) fn zoom_step(&mut self, action: &str, window: &Window) {
        const LEVELS: [f64; 10] = [0.1, 0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 3., 4.];
        let before = self.camera[2];
        let after = match action {
            "zoomIn" => LEVELS
                .into_iter()
                .find(|z| *z > before + 0.0001)
                .unwrap_or(4.),
            "zoomOut" => LEVELS
                .into_iter()
                .rev()
                .find(|z| *z < before - 0.0001)
                .unwrap_or(0.1),
            _ => 1.,
        };
        self.zoom_to(after, window);
    }
    /// Zoom around the canvas centre, as the zoom slider and the zoom keys do.
    pub(super) fn zoom_to(&mut self, zoom: f64, window: &Window) {
        let before = self.camera[2];
        let after = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let (x, y) = self.canvas_centre(window);
        self.camera[0] = x - (x - self.camera[0]) * after / before;
        self.camera[1] = y - (y - self.camera[1]) * after / before;
        self.camera[2] = after;
    }
    /// Frame a world rectangle as the zoom rectangle does: React fits it with no padding and
    /// no 100% cap, still centred in the surface.
    pub(super) fn fit_rect(&mut self, rect: Rect, window: &Window) {
        self.camera = self.fit_camera_in(self.surface_box(window), rect, 0., MAX_ZOOM);
    }
    /// The dashed rectangle of a zoom drag, in canvas pixels.
    pub(super) fn zoom_rect(&self) -> Option<(f64, f64, f64, f64)> {
        let drag = self.drag.as_ref().filter(|d| d.zoom)?;
        if drag.dx.abs() < 2. && drag.dy.abs() < 2. {
            return None;
        }
        Some((
            f64::from(drag.start.x) - LEFT + drag.dx.min(0.),
            f64::from(drag.start.y) - TOP + drag.dy.min(0.),
            drag.dx.abs(),
            drag.dy.abs(),
        ))
    }
    /// Zooming with Z: a drag frames the rectangle, a plain click steps in (Alt steps out).
    pub(super) fn finish_zoom(&mut self, drag: &Drag, window: &Window) {
        let wide = drag.dx.abs() >= 4. && drag.dy.abs() >= 4.;
        if wide {
            let rect = Rect {
                x: (f64::from(drag.start.x) - drag.camera[0]) / drag.camera[2],
                y: (f64::from(drag.start.y) - drag.camera[1]) / drag.camera[2],
                width: drag.dx.abs() / drag.camera[2],
                height: drag.dy.abs() / drag.camera[2],
            };
            let rect = Rect {
                x: if drag.dx < 0. {
                    rect.x - rect.width
                } else {
                    rect.x
                },
                y: if drag.dy < 0. {
                    rect.y - rect.height
                } else {
                    rect.y
                },
                ..rect
            };
            self.fit_rect(rect, window);
            return;
        }
        let before = self.camera[2];
        let after = if drag.modifiers.alt {
            [0.1, 0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 3., 4.]
                .into_iter()
                .rev()
                .find(|z| *z < before - 0.0001)
                .unwrap_or(MIN_ZOOM)
        } else {
            [0.1, 0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 3., 4.]
                .into_iter()
                .find(|z| *z > before + 0.0001)
                .unwrap_or(MAX_ZOOM)
        };
        let x = f64::from(drag.start.x);
        let y = f64::from(drag.start.y);
        self.camera = [
            x - (x - drag.camera[0]) * after / before,
            y - (y - drag.camera[1]) * after / before,
            after,
        ];
    }
    /// The width of the open surface column, which sits between the canvas and the dock.
    pub(super) fn side_panel_width(&self) -> f64 {
        match self.panel {
            Some(panel) if !matches!(panel, "menu" | "ai" | "history" | "export") => 400.,
            _ => 0.,
        }
    }
    /// The dock keeps its own width whether or not a surface is open beside it.
    pub(super) fn dock_width(&self) -> f64 {
        if self.panels_hidden {
            0.
        } else if self.dock_layout.properties_collapsed && self.dock_layout.layers_collapsed {
            36.
        } else {
            self.dock_layout.dock_width
        }
    }
    /// Where the surface column's right edge sits: the dock's left edge, or the window on Home.
    pub(super) fn panel_right(&self) -> f64 {
        if self.home { 0. } else { self.dock_width() }
    }
    pub(super) fn right_inset(&self) -> f64 {
        self.dock_width() + self.side_panel_width()
    }
    pub(super) fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "space" => self.hold_pan = false,
            "z" => self.hold_zoom = false,
            _ => {}
        }
        cx.notify();
    }
    pub(super) fn save_view(&mut self, key: &str, cx: &mut Context<Self>) {
        let slot = key.parse::<usize>().ok().filter(|i| (1..=9).contains(i));
        let name = slot.map(|i| format!("View {i}")).unwrap_or_else(|| {
            let index = (1..)
                .find(|i| {
                    !self
                        .session
                        .project()
                        .views
                        .iter()
                        .any(|v| v.name == format!("View {i}"))
                })
                .expect("an unused view name");
            format!("View {index}")
        });
        let [screen_x, screen_y, zoom] = self.camera;
        let (x, y) = (screen_x - LEFT, screen_y - TOP);
        if let Some(view) = self.session.project().views.iter().find(|v| v.name == name) {
            self.execute(
                Command::UpdateNamedView {
                    view_id: view.id,
                    name: None,
                    x: Some(x),
                    y: Some(y),
                    zoom: Some(zoom),
                },
                cx,
            );
        } else {
            self.execute(Command::AddNamedView { name, x, y, zoom }, cx);
        }
    }
    pub(super) fn go_to_view(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(slot) = key.parse::<usize>().ok().filter(|i| (1..=9).contains(i)) else {
            self.show_panel("views", cx);
            return;
        };
        if let Some(view) = self
            .session
            .project()
            .views
            .iter()
            .find(|v| v.name == format!("View {slot}"))
        {
            self.camera = [view.x + LEFT, view.y + TOP, view.zoom];
            cx.notify();
        }
    }
    pub(super) fn views_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        for view in self.session.project().views.clone() {
            let id = view.id;
            content = content
                .child(self.fields.input(
                    &format!("view-name-{id}"),
                    "Name",
                    view.name,
                    FieldMode::Single,
                    window,
                    cx,
                ))
                .child(self.button(
                    &format!("view-go-{id}"),
                    "Go to view",
                    move |s, _, cx| {
                        s.camera = [view.x + LEFT, view.y + TOP, view.zoom];
                        s.panel = None;
                        cx.notify();
                    },
                    cx,
                ))
                .child(self.button(
                    &format!("view-rename-{id}"),
                    "Rename",
                    move |s, _, cx| {
                        let name = s.fields.value(&format!("view-name-{id}"), cx);
                        s.execute(
                            Command::UpdateNamedView {
                                view_id: id,
                                name: Some(name),
                                x: None,
                                y: None,
                                zoom: None,
                            },
                            cx,
                        );
                    },
                    cx,
                ))
                .child(self.button(
                    &format!("view-remove-{id}"),
                    "Delete",
                    move |s, _, cx| s.execute(Command::RemoveNamedView { view_id: id }, cx),
                    cx,
                ));
        }
        content.child(self.button(
            "save-current-view",
            "Save current view",
            |s, _, cx| s.save_view("", cx),
            cx,
        ))
    }

    /// Pointers whose instruction clashes with another, or whose generated code drifted.
    fn clash_pointers(&self) -> Vec<Uuid> {
        self.workspace["pointerStates"]
            .as_array()
            .map(|states| {
                states
                    .iter()
                    .filter(|state| {
                        matches!(
                            state["state"].as_str(),
                            Some("contradicts" | "broken" | "codeChanged")
                        )
                    })
                    .filter_map(|state| serde_json::from_value(state["id"].clone()).ok())
                    .collect()
            })
            .unwrap_or_default()
    }
    fn select_next_clash(&mut self, cx: &mut Context<Self>) {
        let ids = self.clash_pointers();
        if ids.is_empty() {
            return;
        }
        let current = self
            .selected_items
            .iter()
            .find_map(|item| match item {
                CanvasItem::Pointer(id) => Some(*id),
                _ => None,
            })
            .filter(|_| self.selected_items.len() == 1 && self.selection().is_empty());
        let index = current
            .and_then(|id| ids.iter().position(|candidate| *candidate == id))
            .map(|index| index + 1)
            .unwrap_or(0);
        let next = ids[index % ids.len()];
        self.selected = None;
        self.additional.clear();
        self.boundary = None;
        self.reference = None;
        self.selected_items.clear();
        self.selected_items.insert(CanvasItem::Pointer(next));
        self.pointer = Some(next);
        cx.notify();
    }
    fn selection_count(&self) -> usize {
        self.selection_layer_count()
            + self
                .selected_items
                .iter()
                .filter(|item| !matches!(item, CanvasItem::Pointer(_) | CanvasItem::Request(_)))
                .count()
            + usize::from(self.reference.is_some() && self.selected_items.is_empty())
            + usize::from(self.pointer.is_some() && self.selected_items.is_empty())
    }
    fn status_button(
        &self,
        id: &'static str,
        label: String,
        width: Option<f32>,
        align_end: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let mut button = div()
            .id(id)
            .h(px(20.))
            .min_h(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .px(px(crate::theme::SPACE_2))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(rgba(0x00000000))
            .bg(rgba(0x00000000))
            .text_size(px(crate::theme::TEXT_XS))
            .font_weight(FontWeight::NORMAL)
            .text_color(t.muted)
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
            .active(move |d| d.bg(t.surface_sunken))
            .child(label)
            .on_click(cx.listener(move |s, _, w, cx| action(s, w, cx)));
        if let Some(width) = width {
            button = button.min_w(px(width));
        }
        if align_end {
            button = button.justify_end();
        }
        button
    }
    fn status_chip(
        &self,
        id: &'static str,
        tone: u32,
        label: String,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let tone = match tone {
            1 => crate::ui::ChipTone::Warning,
            2 => crate::ui::ChipTone::Success,
            3 => crate::ui::ChipTone::Info,
            _ => crate::ui::ChipTone::Neutral,
        };
        crate::ui::chip(id, label, tone, cx)
    }

    pub(super) fn render_status(&mut self, cx: &mut Context<Self>) -> Div {
        let t = crate::theme::tokens(cx);
        let zoom = self.camera[2];
        let count = self.selection_count();
        let mut left = div()
            .flex()
            .items_baseline()
            .gap(px(crate::theme::SPACE_4))
            .min_w(px(0.))
            .flex_1()
            .overflow_hidden()
            .whitespace_nowrap();
        if count > 1 {
            left = left.child(div().child(format!("{count} selected")));
        }
        if let Some(bounds) = self.selection_bounds().or_else(|| {
            self.boundary.and_then(|(page, size)| {
                self.session
                    .project()
                    .page(page)
                    .ok()
                    .and_then(|p| p.size(size))
                    .map(|s| Rect {
                        x: s.x,
                        y: s.y,
                        width: s.width as f64,
                        height: s.height as f64,
                    })
            })
        }) {
            left = left.child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(crate::theme::SPACE_4))
                    .text_color(t.text)
                    .child(format!(
                        "{} × {}",
                        bounds.width.round() as i64,
                        bounds.height.round() as i64
                    ))
                    .child(div().text_color(t.muted).child(format!(
                        "X {} · Y {}",
                        bounds.x.round() as i64,
                        bounds.y.round() as i64
                    ))),
            );
        }
        let mut actions = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .flex_wrap()
            .gap(px(crate::theme::SPACE_2))
            .ml_auto();
        let clashes = self.clash_pointers();
        if !clashes.is_empty() {
            let label = format!(
                "{} clash{}",
                clashes.len(),
                if clashes.len() == 1 { "" } else { "es" }
            );
            let chip = self
                .status_chip("status-clashes", 1, label, cx)
                .cursor_pointer()
                .tooltip(crate::ui::tip("Select the next pointer clash"))
                .on_click(cx.listener(|s, _, _, cx| s.select_next_clash(cx)));
            actions = actions.child(chip);
        }
        let zoom_rail = {
            let fraction = slider_from_zoom(zoom) / 1000.;
            let travel = fraction * (ZOOM_RAIL_WIDTH - ZOOM_THUMB);
            let rail_bounds = Rc::new(Cell::new(Bounds::default()));
            div()
                .id("status-zoom-rail")
                .relative()
                .flex_none()
                .w(px(ZOOM_RAIL_WIDTH))
                .h(px(ZOOM_RAIL_HEIGHT))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener({
                        let rail_bounds = rail_bounds.clone();
                        move |s, e: &MouseDownEvent, window, cx| {
                            let bounds = rail_bounds.get();
                            let x = f32::from(e.position.x - bounds.left());
                            // Pressing the thumb keeps its value; pressing the rail jumps there.
                            if (x - (travel + ZOOM_THUMB / 2.)).abs() > ZOOM_THUMB / 2. {
                                let fraction = zoom_rail_fraction(e.position, bounds);
                                s.zoom_to(zoom_from_slider(f64::from(fraction) * 1000.), window);
                                cx.notify();
                            }
                        }
                    }),
                )
                .on_drag(ZoomDrag, |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.new(|_| ZoomDrag)
                })
                .on_drag_move::<ZoomDrag>(cx.listener(
                    |s, e: &DragMoveEvent<ZoomDrag>, window, cx| {
                        let fraction = zoom_rail_fraction(e.event.position, e.bounds);
                        s.zoom_to(zoom_from_slider(f64::from(fraction) * 1000.), window);
                        cx.notify();
                    },
                ))
                .child(
                    gpui::canvas(
                        {
                            let bounds = rail_bounds;
                            move |painted: Bounds<Pixels>, _, _| bounds.set(painted)
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
                .child(
                    div()
                        .absolute()
                        .top(px((ZOOM_RAIL_HEIGHT - ZOOM_TRACK_HEIGHT) / 2.))
                        .left_0()
                        .w_full()
                        .h(px(ZOOM_TRACK_HEIGHT))
                        .rounded_full()
                        .bg(Hsla::from(t.accent).opacity(0.2)),
                )
                .child(
                    div()
                        .absolute()
                        .top(px((ZOOM_RAIL_HEIGHT - ZOOM_TRACK_HEIGHT) / 2.))
                        .left_0()
                        .w(px(travel + ZOOM_THUMB / 2.))
                        .h(px(ZOOM_TRACK_HEIGHT))
                        .rounded_full()
                        .bg(t.accent),
                )
                .child(
                    div()
                        .absolute()
                        .top(px((ZOOM_RAIL_HEIGHT - ZOOM_THUMB) / 2.))
                        .left(px(travel))
                        .size(px(ZOOM_THUMB))
                        .rounded_full()
                        .border_1()
                        .border_color(t.border)
                        .bg(rgb(0xffffff)),
                )
        };
        let zoom_group = div()
            .flex()
            .items_center()
            .flex_none()
            .gap(px(crate::theme::SPACE_1))
            .child(
                self.status_button(
                    "status-fit",
                    "Fit".into(),
                    None,
                    false,
                    |s, w, cx| {
                        s.fit(w);
                        cx.notify();
                    },
                    cx,
                )
                .tooltip(crate::ui::tip(format!(
                    "Fit all boundaries · {}",
                    super::actions::shortcut_label("fitAll")
                ))),
            )
            .child(zoom_rail)
            .child(
                self.status_button(
                    "status-zoom",
                    format!("{}%", (zoom * 100.).round()),
                    Some(44.),
                    true,
                    |s, w, cx| {
                        s.zoom_step("zoomReset", w);
                        cx.notify();
                    },
                    cx,
                )
                .tooltip(crate::ui::tip(format!(
                    "Zoom to 100% · {}",
                    super::actions::shortcut_label("zoomReset")
                ))),
            );
        actions = actions.child(zoom_group);
        let grid = self.session.project().grid_settings;
        let unit = match grid.unit {
            desegnos_core::GridUnit::Percent => "%",
            _ => " px",
        };
        let grid_label = format!(
            "{}{} grid{}",
            grid.spacing,
            unit,
            if grid.snap { " · Snap" } else { "" }
        );
        actions = actions.child(
            self.status_button(
                "status-grid",
                grid_label,
                None,
                false,
                |s, _, cx| s.show_panel("grid", cx),
                cx,
            )
            .tooltip(crate::ui::tip("Grid settings")),
        );
        let (tone, label) =
            if self.native_busy || !self.pending.is_empty() || !self.native_queue.is_empty() {
                (3, "Saving locally…")
            } else if self.workspace["dirty"] == true {
                (1, "Unsaved")
            } else {
                (2, "Saved")
            };
        actions = actions.child(self.status_chip("status-save", tone, label.into(), cx));
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .w_full()
            .h(px(crate::theme::STATUS_BAR_HEIGHT))
            .min_h(px(crate::theme::STATUS_BAR_HEIGHT))
            .px(px(crate::theme::SPACE_5))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(crate::theme::SPACE_5))
            .overflow_hidden()
            .bg(t.surface)
            .border_t_1()
            .border_color(t.border_soft)
            .text_size(px(crate::theme::TEXT_XS))
            .text_color(t.muted)
            .child(left)
            .child(actions)
    }

    /// Boundaries and reference items: everything the overview draws besides the viewport box.
    fn minimap_rects(&self) -> Vec<Rect> {
        let project = self.canvas_project();
        project
            .pages
            .iter()
            .flat_map(|page| {
                page.sizes.iter().map(|size| Rect {
                    x: size.x,
                    y: size.y,
                    width: size.width as f64,
                    height: size.height as f64,
                })
            })
            .chain(project.reference.iter().map(|item| item.rect))
            .collect()
    }
    /// True when the whole canvas already fits on screen, so the overview adds nothing.
    fn content_fits_viewport(&self, view_width: f64, view_height: f64) -> bool {
        let Some(content) = union(self.minimap_rects()) else {
            return true;
        };
        let [x, y, zoom] = self.camera;
        let viewport = Rect {
            x: (LEFT - x) / zoom,
            y: (TOP - y) / zoom,
            width: view_width / zoom,
            height: view_height / zoom,
        };
        content.x >= viewport.x - MINIMAP_FIT_TOLERANCE
            && content.y >= viewport.y - MINIMAP_FIT_TOLERANCE
            && content.x + content.width <= viewport.x + viewport.width + MINIMAP_FIT_TOLERANCE
            && content.y + content.height <= viewport.y + viewport.height + MINIMAP_FIT_TOLERANCE
    }
    /// The overview hides itself while the whole canvas fits; the shortcut can force it on or off.
    pub(super) fn minimap_visible(&self, window: &Window) -> bool {
        let (view_width, view_height) = self.canvas_view(window);
        view_width >= 1.
            && match self.minimap_preference {
                "on" => true,
                "off" => false,
                _ => !self.content_fits_viewport(view_width, view_height),
            }
    }
    /// The overview map: boundaries and reference items under the viewport box.
    pub(super) fn render_minimap(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let project = self.canvas_project();
        let rects = self.minimap_rects();
        let [x, y, zoom] = self.camera;
        let (view_width, view_height) = self.canvas_view(window);
        let viewport_world = Rect {
            x: (LEFT - x) / zoom,
            y: (TOP - y) / zoom,
            width: view_width / zoom,
            height: view_height / zoom,
        };
        let world = union(rects.iter().copied()).unwrap_or(viewport_world);
        let scale = ((MINIMAP_WIDTH - MINIMAP_PADDING * 2.) / world.width.max(1.))
            .min((MINIMAP_HEIGHT - MINIMAP_PADDING * 2.) / world.height.max(1.));
        let origin_x = (MINIMAP_WIDTH - world.width * scale) / 2. - world.x * scale;
        let origin_y = (MINIMAP_HEIGHT - world.height * scale) / 2. - world.y * scale;
        let place = move |rect: Rect| {
            (
                (rect.x * scale + origin_x) as f32,
                (rect.y * scale + origin_y) as f32,
                (rect.width * scale) as f32,
                (rect.height * scale) as f32,
            )
        };
        let left =
            f64::from(window.viewport_size().width) - self.right_inset() - 12. - MINIMAP_WIDTH;
        let top = f64::from(window.viewport_size().height) - 24. - 12. - MINIMAP_HEIGHT;
        let mut map = div()
            .id("minimap")
            .absolute()
            .left(px(left as f32))
            .top(px(top as f32))
            .w(px(MINIMAP_WIDTH as f32))
            .h(px(MINIMAP_HEIGHT as f32))
            .overflow_hidden()
            .rounded(px(8.))
            .border_1()
            .border_color(t.border)
            .bg(t.surface)
            .shadow_md()
            .cursor_pointer();
        for page in &project.pages {
            for size in &page.sizes {
                let (x, y, width, height) = place(Rect {
                    x: size.x,
                    y: size.y,
                    width: size.width as f64,
                    height: size.height as f64,
                });
                map = map.child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(width.max(1.5)))
                        .h(px(height.max(1.5)))
                        .bg(t.minimap_page)
                        .border(px(0.75))
                        .border_color(t.border),
                );
            }
        }
        for item in &project.reference {
            let (x, y, width, height) = place(item.rect);
            map = map.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width.max(1.)))
                    .h(px(height.max(1.)))
                    .bg(t.minimap_reference),
            );
        }
        let (x, y, width, height) = place(viewport_world);
        map = map
            .child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width.max(2.)))
                    .h(px(height.max(2.)))
                    .rounded(px(1.))
                    .bg(t.accent_mix_14)
                    .border(px(1.25))
                    .border_color(t.accent),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    s.minimap_drag = true;
                    s.minimap_move_to(
                        f64::from(e.position.x - px(left as f32)),
                        f64::from(e.position.y - px(top as f32)),
                        w,
                    );
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, w, cx| {
                if !s.minimap_drag {
                    return;
                }
                s.minimap_move_to(
                    f64::from(e.position.x - px(left as f32)),
                    f64::from(e.position.y - px(top as f32)),
                    w,
                );
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.minimap_drag = false;
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    s.minimap_drag = false;
                    cx.notify();
                }),
            )
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation()));
        map
    }
    /// Centre the view on a point given in minimap pixels.
    fn minimap_move_to(&mut self, x: f64, y: f64, window: &Window) {
        let rects = self.minimap_rects();
        let [camera_x, camera_y, zoom] = self.camera;
        let (view_width, view_height) = self.canvas_view(window);
        let viewport_world = Rect {
            x: (LEFT - camera_x) / zoom,
            y: (TOP - camera_y) / zoom,
            width: view_width / zoom,
            height: view_height / zoom,
        };
        let world = union(rects).unwrap_or(viewport_world);
        let scale = ((MINIMAP_WIDTH - MINIMAP_PADDING * 2.) / world.width.max(1.))
            .min((MINIMAP_HEIGHT - MINIMAP_PADDING * 2.) / world.height.max(1.));
        let origin_x = (MINIMAP_WIDTH - world.width * scale) / 2. - world.x * scale;
        let origin_y = (MINIMAP_HEIGHT - world.height * scale) / 2. - world.y * scale;
        let point = ((x - origin_x) / scale, (y - origin_y) / scale);
        self.camera[0] = LEFT + view_width / 2. - point.0 * zoom;
        self.camera[1] = TOP + view_height / 2. - point.1 * zoom;
    }
}

#[cfg(test)]
mod tests {
    use super::{slider_from_zoom, zoom_from_slider};

    #[test]
    fn the_zoom_slider_maps_the_camera_zoom_logarithmically() {
        assert_eq!(zoom_from_slider(0.), 0.001);
        assert_eq!(zoom_from_slider(1000.), 4.);
        assert!((zoom_from_slider(500.) - 0.063246).abs() < 1e-6);
        assert_eq!(slider_from_zoom(1.), 833.);
        assert_eq!(slider_from_zoom(4.), 1000.);
        for value in [0., 250., 500., 700., 1000.] {
            let round_trip = slider_from_zoom(zoom_from_slider(value));
            assert!((round_trip - value as f32).abs() <= 1.5);
        }
    }
}
