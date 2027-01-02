use super::*;

pub(super) const RULER: f32 = 28.;

const MINIMAP_WIDTH: f64 = 180.;
const MINIMAP_HEIGHT: f64 = 120.;
const MINIMAP_PADDING: f64 = 8.;
const MINIMAP_FIT_TOLERANCE: f64 = 1.;
const MIN_ZOOM: f64 = 0.001;
const MAX_ZOOM: f64 = 10.;
pub(super) const FIT_PADDING: f64 = 48.;
pub(super) const FIT_MAX_ZOOM: f64 = 1.;
const FIT_LEFT: f64 = crate::theme::SPACE_4 as f64 + 44. + crate::theme::SPACE_3 as f64;

pub(super) const ZOOM_LEVELS: [f64; 13] = [
    0.1, 0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 3., 4., 6., 8., 10.,
];

pub(super) fn zoom_level(before: f64, up: bool, fallback: f64) -> f64 {
    let mut it = ZOOM_LEVELS.into_iter();
    if up {
        it.find(|z| *z > before + 0.0001).unwrap_or(fallback)
    } else {
        it.rev().find(|z| *z < before - 0.0001).unwrap_or(fallback)
    }
}

pub(super) fn zoom_anchor(camera: [f64; 3], target: &mut [f64; 3], x: f64, y: f64, after: f64) {
    target[0] = x - (x - camera[0]) * after / target[2];
    target[1] = y - (y - camera[1]) * after / target[2];
    target[2] = after;
}

pub(super) fn zoom_camera_for_wheel(camera: &mut [f64; 3], anchor: Point<Pixels>, dy: Pixels) -> bool {
    let (x, y, dy) = (f64::from(anchor.x), f64::from(anchor.y), f64::from(dy));
    if !x.is_finite() || !y.is_finite() || !dy.is_finite() {
        return false;
    }
    const MAX_STEP: f64 = 60.;
    let before = camera[2];
    let after = (before * (dy.clamp(-MAX_STEP, MAX_STEP) * 0.002).exp()).clamp(MIN_ZOOM, MAX_ZOOM);
    if after == before {
        return false;
    }
    zoom_anchor(*camera, camera, x, y, after);
    true
}

fn zoom_from_slider(value: f64) -> f64 {
    let fraction = (value / 1000.).clamp(0., 1.);
    (MIN_ZOOM * (MAX_ZOOM / MIN_ZOOM).powf(fraction) * 1e6).round() / 1e6
}

fn slider_from_zoom(zoom: f64) -> f32 {
    let bounded = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    (1000. * (bounded / MIN_ZOOM).ln() / (MAX_ZOOM / MIN_ZOOM).ln()).round() as f32
}

const ZOOM_RAIL_WIDTH: f32 = 84.;
const ZOOM_RAIL_HEIGHT: f32 = 20.;
const ZOOM_TRACK_HEIGHT: f32 = 4.5;
const ZOOM_THUMB: f32 = 16.;

fn zoom_rail_fraction(position: Point<Pixels>, bounds: Bounds<Pixels>) -> f32 {
    let travel = (f32::from(bounds.size.width) - ZOOM_THUMB).max(1.);
    ((f32::from(position.x - bounds.left()) - ZOOM_THUMB / 2.) / travel).clamp(0., 1.)
}

struct ZoomDrag;
impl Render for ZoomDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

fn union(rects: impl IntoIterator<Item = Rect>) -> Option<Rect> {
    transform::bounds_rects(rects)
}

fn minimap_layout(world: Rect) -> (f64, f64, f64) {
    let scale = ((MINIMAP_WIDTH - MINIMAP_PADDING * 2.) / world.width.max(1.))
        .min((MINIMAP_HEIGHT - MINIMAP_PADDING * 2.) / world.height.max(1.));
    (
        scale,
        (MINIMAP_WIDTH - world.width * scale) / 2. - world.x * scale,
        (MINIMAP_HEIGHT - world.height * scale) / 2. - world.y * scale,
    )
}

pub(super) fn scale_camera_for_resize(
    camera: [f64; 3],
    old_box: (f64, f64, f64, f64),
    new_box: (f64, f64, f64, f64),
) -> [f64; 3] {
    let (ox, oy, ow, oh) = old_box;
    let (nx, ny, nw, nh) = new_box;
    if ow < 1. || oh < 1. || nw < 1. || nh < 1. {
        return camera;
    }
    let sx = nw / ow;
    let sy = nh / oh;
    let ratio = if (nw - ow).abs() > 0.5 && (nh - oh).abs() <= 0.5 {
        sx
    } else if (nh - oh).abs() > 0.5 && (nw - ow).abs() <= 0.5 {
        sy
    } else {
        (sx * sy).sqrt()
    };
    let old_zoom = camera[2];
    let new_zoom = (old_zoom * ratio).clamp(MIN_ZOOM, MAX_ZOOM);
    let old_cx = ox + ow / 2.;
    let old_cy = oy + oh / 2.;
    let world_cx = (old_cx - camera[0]) / old_zoom;
    let world_cy = (old_cy - camera[1]) / old_zoom;
    let new_cx = nx + nw / 2.;
    let new_cy = ny + nh / 2.;
    [
        new_cx - world_cx * new_zoom,
        new_cy - world_cy * new_zoom,
        new_zoom,
    ]
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct StatusButtonColors {
    bg: gpui::Rgba,
    border: gpui::Rgba,
    text: gpui::Rgba,
    hover_bg: gpui::Rgba,
    hover_text: gpui::Rgba,
}

fn status_button_colors(
    active: bool,
    selected: gpui::Rgba,
    accent_ink: gpui::Rgba,
    accent_border: gpui::Rgba,
    muted: gpui::Rgba,
    text: gpui::Rgba,
    surface_muted: gpui::Rgba,
) -> StatusButtonColors {
    if active {
        StatusButtonColors {
            bg: selected,
            border: accent_border,
            text: accent_ink,
            hover_bg: selected,
            hover_text: accent_ink,
        }
    } else {
        StatusButtonColors {
            bg: rgba(0x00000000),
            border: rgba(0x00000000),
            text: muted,
            hover_bg: surface_muted,
            hover_text: text,
        }
    }
}

impl AppView {
    pub(super) fn surface_box_for(&self, window_width: f64, window_height: f64) -> (f64, f64, f64, f64) {
        let view_width = (window_width - LEFT - self.right_inset(window_width)).max(100.);
        let height = (window_height - TOP - 24.).max(100.);
        let left = if self.panels_hidden { 0. } else { FIT_LEFT };
        (LEFT + left, TOP, (view_width - left).max(1.), height)
    }
    pub(super) fn canvas_view(&self, window: &Window) -> (f64, f64) {
        let w = f64::from(window.viewport_size().width);
        (
            (w - LEFT - self.right_inset(w)).max(100.),
            (f64::from(window.viewport_size().height) - TOP - 24.).max(100.),
        )
    }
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
    pub(super) fn surface_box(&self, window: &Window) -> (f64, f64, f64, f64) {
        let (view_width, height) = self.canvas_view(window);
        let left = if self.panels_hidden { 0. } else { FIT_LEFT };
        (LEFT + left, TOP, (view_width - left).max(1.), height)
    }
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
        let before = self.camera[2];
        let after = match action {
            "zoomIn" => zoom_level(before, true, MAX_ZOOM),
            "zoomOut" => zoom_level(before, false, 0.1),
            _ => 1.,
        };
        self.zoom_to(after, window);
    }
    pub(super) fn zoom_to(&mut self, zoom: f64, window: &Window) {
        let after = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let (x, y) = self.canvas_centre(window);
        zoom_anchor(self.camera, &mut self.camera, x, y, after);
    }
    pub(super) fn fit_rect(&mut self, rect: Rect, window: &Window) {
        self.camera = self.fit_camera_in(self.surface_box(window), rect, 0., MAX_ZOOM);
    }
    pub(super) fn zoom_rect(&self) -> Option<(f64, f64, f64, f64)> {
        let drag = self.input_router.canvas_drag().filter(|d| d.zoom)?;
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
    pub(super) fn finish_zoom(&mut self, drag: &Drag, window: &Window) {
        let wide = drag.dx.abs() >= 4. && drag.dy.abs() >= 4.;
        if wide&&!drag.modifiers.alt {
            let (x, y) = transform::drag_world(drag, drag.start);
            let rect = Rect {
                x,
                y,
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
            zoom_level(before, false, MIN_ZOOM)
        } else {
            zoom_level(before, true, MAX_ZOOM)
        };
        let x = f64::from(drag.start.x);
        let y = f64::from(drag.start.y);
        zoom_anchor(drag.camera, &mut self.camera, x, y, after);
    }
    pub(super) fn dock_auto_collapsed(&self, width: f64) -> bool {
        if width <= 0. {
            return false;
        }
        const MIN_CANVAS_WIDTH: f64 = 580.;
        const MIN_OPEN_DOCK_WIDTH: f64 = 220.;
        let reserved_code = if self.code_is_docked() {
            self.dock_layout.code_width.max(240.)
        } else {
            0.
        };
        (width - reserved_code - MIN_OPEN_DOCK_WIDTH) < MIN_CANVAS_WIDTH
    }

    pub(super) fn dock_effectively_collapsed(&self, width: f64) -> bool {
        (self.dock_layout.properties_collapsed && self.dock_layout.layers_collapsed)
            || (self.dock_auto_collapsed(width) && !self.narrow_dock_expanded)
    }

    pub(super) fn dock_width(&self, width: f64) -> f64 {
        if self.panels_hidden {
            0.
        } else if self.dock_effectively_collapsed(width) {
            dock::COLLAPSED_DOCK_WIDTH
        } else {
            let base = if self.code_is_docked() {
                code_drawer::dock_width_for_split(width, self.dock_layout.dock_width)
            } else {
                self.dock_layout.dock_width
            };
            if width > 0. && width < 1024. {
                base.min((width * 0.34).clamp(220., 300.))
            } else {
                base
            }
        }
    }
    pub(super) fn panel_right(&self, width: f64) -> f64 {
        if self.home { 0. } else { self.dock_width(width) }
    }
    pub(super) fn right_inset(&self, width: f64) -> f64 {
        self.dock_width(width) + self.code_split_width(width)
    }
    pub(super) fn clear_camera_holds(&mut self, cx:&mut Context<Self>){
        if self.hold_pan||self.hold_zoom{
            self.hold_pan=false;
            self.hold_zoom=false;
            cx.notify();
        }
    }
    pub(super) fn reconcile_camera_holds_before_pointer_down(&mut self,cx:&mut Context<Self>){
        let mut changed=false;
        if self.hold_pan && actions::held_physical_key_down("holdPan")==Some(false){
            self.hold_pan=false;
            changed=true;
        }
        if self.hold_zoom && actions::held_physical_key_down("holdZoom")==Some(false){
            self.hold_zoom=false;
            changed=true;
        }
        if changed{cx.notify();}
    }
    pub(super) fn release_camera_hold(&mut self, event:&KeyUpEvent, _window:&mut Window,cx:&mut Context<Self>){
        let held_pan=self.hold_pan&&actions::action_released("holdPan",&event.keystroke);
        let held_zoom=self.hold_zoom&&actions::action_released("holdZoom",&event.keystroke);
        if held_pan{self.hold_pan=false;}
        if held_zoom{self.hold_zoom=false;}
        if held_pan||held_zoom{cx.stop_propagation();cx.notify();}
    }
    pub(super) fn key_up(&mut self, event: &KeyUpEvent, window: &mut Window, _cx: &mut Context<Self>) {
        self.cef_key(&event.keystroke,true,window);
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
    pub(super) fn rename_saved_view(&mut self, view_id: Uuid, name: String, cx: &mut Context<Self>) {
        self.execute(
            Command::UpdateNamedView {
                view_id,
                name: Some(name),
                x: None,
                y: None,
                zoom: None,
            },
            cx,
        );
    }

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
    pub(super) fn selection_count(&self) -> usize {
        self.selection_layer_count()
            + self
                .selected_items
                .iter()
                .filter(|item| !matches!(item, CanvasItem::Pointer(_) | CanvasItem::Request(_)))
                .count()
            + usize::from(self.reference.is_some() && self.selected_items.is_empty())
            + usize::from(self.pointer.is_some() && self.selected_items.is_empty())
    }
    pub(super) fn mcp_toggle_busy(&self) -> bool {
        self.pending.iter().any(|p| {
            matches!(
                p.command.as_str(),
                "set_mcp_enabled" | "rotate_mcp_token" | "get_mcp_settings"
            )
        }) || self.native_queue.iter().any(|(cmd, _, _)| {
            matches!(
                cmd.as_str(),
                "set_mcp_enabled" | "rotate_mcp_token" | "get_mcp_settings"
            )
        })
    }

    pub(super) fn toggle_mcp_enabled(&mut self, cx: &mut Context<Self>) {
        if self.mcp_toggle_busy() {
            return;
        }
        let Some(settings) = self.cache.get("mcp-settings") else {
            self.cache.remove("mcp-settings-error");
            self.invoke("get_mcp_settings", json!({}), cx);
            return;
        };
        let next_enabled = settings["running"] != true;
        self.cache.remove("mcp-settings-error");
        self.invoke("set_mcp_enabled", json!({ "enabled": next_enabled }), cx);
    }

    fn status_button(
        &mut self,
        id: &'static str,
        label: String,
        width: Option<f32>,
        align_end: bool,
        active: bool,
        disabled: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let handle = self
            .fields
            .segment_focus
            .entry(format!("status-btn:{id}"))
            .or_insert_with(|| cx.focus_handle());
        *handle = handle.clone().tab_stop(true);
        let handle = handle.clone();
        let colors = status_button_colors(
            active,
            t.selected,
            t.accent_ink,
            t.accent_border,
            t.muted,
            t.text,
            t.surface_muted,
        );
        let action = Rc::new(action);
        let click_action = action.clone();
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
            .border_color(colors.border)
            .bg(colors.bg)
            .text_size(px(crate::theme::TEXT_XS))
            .font_weight(if active {
                crate::theme::WEIGHT_MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(colors.text)
            .whitespace_nowrap()
            .track_focus(&handle)
            .tab_stop(true)
            .focus(move |s| s.border_color(t.accent))
            .child(label);
        if disabled {
            button = button.opacity(0.6).cursor_default();
        } else {
            button = button
                .cursor_pointer()
                .hover(move |d| d.bg(colors.hover_bg).text_color(colors.hover_text))
                .active(move |d| d.bg(t.surface_sunken))
                .on_click(cx.listener(move |s, _, w, cx| click_action(s, w, cx)))
                .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                    let mods = e.keystroke.modifiers;
                    if mods.control || mods.alt || mods.platform || mods.shift {
                        return;
                    }
                    let key = super::actions::normalized(&e.keystroke.key);
                    if matches!(key.as_str(), "enter" | "return" | "space") {
                        cx.stop_propagation();
                        action(s, w, cx);
                    }
                }));
        }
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
                    .font_family(crate::theme::FONT_MONO)
                    .text_color(t.text)
                    .child(
                        div()
                            .min_w(px(84.))
                            .child(format!(
                                "{} × {}",
                                bounds.width.round() as i64,
                                bounds.height.round() as i64
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(crate::theme::SPACE_3))
                            .text_color(t.muted)
                            .child(div().min_w(px(54.)).child(format!("X {}", bounds.x.round() as i64)))
                            .child(div().min_w(px(54.)).child(format!("Y {}", bounds.y.round() as i64))),
                    ),
            );
        }
        let mut actions = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(crate::theme::SPACE_2))
            .ml_auto();
        if self.paint_format {
            let chip = self
                .status_chip("status-paint-format", 3, "Paint format".into(), cx)
                .cursor_pointer()
                .focusable()
                .tab_stop(true)
                .focus(move |s| s.border_color(t.accent))
                .tooltip(crate::ui::tip("Click or press Esc to cancel Paint format"))
                .on_click(cx.listener(|s, _, window, cx| {
                    s.paint_format = false;
                    window.focus(&s.focus);
                    cx.notify();
                }));
            actions = actions.child(chip);
        }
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
                .focusable()
                .tab_stop(true)
                .focus(move |s| s.border_color(t.accent))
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
                        if !e.event.dragging()
                            || !window.is_window_active()
                            || crate::platform::x11_primary_button_down() == Some(false)
                        {
                            cx.stop_active_drag(window);
                            return;
                        }
                        let fraction = zoom_rail_fraction(e.event.position, e.bounds);
                        s.zoom_to(zoom_from_slider(f64::from(fraction) * 1000.), window);
                        cx.notify();
                        if super::property_fields::pointer_at_window_edge(
                            e.event.position,
                            window.viewport_size(),
                        ) {
                            cx.stop_active_drag(window);
                        }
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
                        .bg(t.border),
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
                        .bg(t.accent),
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
                    false,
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
                    Some(52.),
                    true,
                    false,
                    false,
                    |s, w, cx| {
                        s.zoom_step("zoomReset", w);
                        cx.notify();
                    },
                    cx,
                )
                .font_family(crate::theme::FONT_MONO)
                .tooltip(crate::ui::tip(format!(
                    "Zoom to 100% · {}",
                    super::actions::shortcut_label("zoomReset")
                ))),
            );
        actions = actions.child(zoom_group);
        let (grid_label, grid_snap, grid_tip) = {
            let grid = &self.session.project().grid_settings;
            let unit = match grid.unit {
                desegnos_core::GridUnit::Percent => "%",
                _ => " px",
            };
            let label = format!("{}{} grid", grid.spacing, unit);
            let tip = if grid.snap {
                "Snap on · Click for snap settings"
            } else {
                "Snap off · Click for snap settings"
            };
            (label, grid.snap, tip)
        };
        let code_open = self.code.open;
        let grid_active = self.panel == Some("grid") || grid_snap;
        actions = actions.child(
            self.status_button(
                "status-code",
                "Code".into(),
                None,
                false,
                code_open,
                false,
                Self::toggle_code_pane,
                cx,
            )
            .tooltip(crate::ui::tip("Toggle Code (HTML / CSS / JS)")),
        );
        actions = actions.child(
            self.status_button(
                "status-grid",
                grid_label,
                Some(66.),
                false,
                grid_active,
                false,
                |s, window, cx| {
                    if s.panel == Some("grid") {
                        s.panel = None;
                        window.focus(&s.focus);
                        cx.notify();
                    } else {
                        s.show_panel("grid", cx);
                    }
                },
                cx,
            )
            .tooltip(crate::ui::tip(grid_tip)),
        );
        let mcp_busy = self.mcp_toggle_busy();
        let mcp_loaded = self.cache.contains_key("mcp-settings");
        let mcp_running = self
            .cache
            .get("mcp-settings")
            .is_some_and(|v| v["running"] == true);
        let mcp_error = self
            .cache
            .get("mcp-settings")
            .and_then(|v| v["error"].as_str())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.cache
                    .get("mcp-settings-error")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
            })
            .map(str::to_owned);
        let mcp_label = if mcp_busy || (!mcp_loaded && mcp_error.is_none()) {
            "MCP…".to_owned()
        } else if mcp_running {
            "MCP On".to_owned()
        } else if mcp_error.is_some() {
            "MCP Error".to_owned()
        } else {
            "MCP Off".to_owned()
        };
        let mcp_tip = if mcp_busy || (!mcp_loaded && mcp_error.is_none()) {
            "Updating MCP server…".to_owned()
        } else if mcp_running {
            "MCP server on (click to turn off)".to_owned()
        } else if let Some(err) = mcp_error {
            format!("MCP server off: {err} (click to retry)")
        } else {
            "MCP server off (click to turn on)".to_owned()
        };
        actions = actions.child(
            self.status_button(
                "status-mcp",
                mcp_label,
                Some(58.),
                false,
                mcp_running && !mcp_busy,
                mcp_busy,
                |s, _, cx| s.toggle_mcp_enabled(cx),
                cx,
            )
            .tooltip(crate::ui::tip(mcp_tip)),
        );
        let saving_command = |command: &str| {
            matches!(
                command,
                "save_project_checked"
                    | "save_untitled_project"
                    | "save_project_copy"
                    | "resolve_save_conflict"
            )
        };
        let saving = self.pending.iter().any(|p| saving_command(&p.command))
            || self.native_queue.iter().any(|(cmd, _, _)| saving_command(cmd));
        let has_code_drafts = self.code.has_drafts(Some(self.session.project().id));
        let status_save = if saving {
            self.status_chip("status-save", 3, "Saving…".into(), cx)
                .w(px(68.))
                .justify_center()
                .into_any_element()
        } else if self.workspace["dirty"] == true || has_code_drafts {
            self.status_chip("status-save", 1, "Unsaved".into(), cx)
                .w(px(68.))
                .justify_center()
                .into_any_element()
        } else {
            div()
                .id("status-save")
                .w(px(68.))
                .h(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(rgba(0x00000000))
                .text_size(px(crate::theme::TEXT_XS))
                .text_color(t.muted)
                .child("Saved")
                .into_any_element()
        };
        actions = actions.child(status_save);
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

    fn minimap_world(&self) -> Option<Rect> {
        let project = self.canvas_project();
        let preview = self.display_project.is_some();
        if let Some(cached) = self.minimap_geometry.borrow().as_ref()
            && cached.cached_for(project, preview)
        {
            return cached.world;
        }
        let world = union(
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
                .chain(project.reference.iter().map(|item| item.rect)),
        );
        if !preview {
            *self.minimap_geometry.borrow_mut() = Some(MinimapGeometry {
                project: project.id,
                revision: project.revision,
                world,
            });
        }
        world
    }
    fn content_fits_viewport(&self, view_width: f64, view_height: f64) -> bool {
        let Some(content) = self.minimap_world() else {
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
    pub(super) fn minimap_visible(&self, window: &Window) -> bool {
        if self.preview_cef.is_some() {
            return false;
        }
        let (view_width, view_height) = self.canvas_view(window);
        view_width >= 1.
            && match self.minimap_preference {
                "on" => true,
                "off" => false,
                _ => !self.content_fits_viewport(view_width, view_height),
            }
    }
    pub(super) fn minimap_screen_rect(&self, window: &Window) -> Rect {
        let width = f64::from(window.viewport_size().width);
        Rect {
            x: width - self.right_inset(width) - 12. - MINIMAP_WIDTH,
            y: f64::from(window.viewport_size().height) - 24. - 12. - MINIMAP_HEIGHT,
            width: MINIMAP_WIDTH,
            height: MINIMAP_HEIGHT,
        }
    }
    pub(super) fn render_minimap(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let project = self.canvas_project();
        let [x, y, zoom] = self.camera;
        let (view_width, view_height) = self.canvas_view(window);
        let viewport_world = Rect {
            x: (LEFT - x) / zoom,
            y: (TOP - y) / zoom,
            width: view_width / zoom,
            height: view_height / zoom,
        };
        let world = self.minimap_world().unwrap_or(viewport_world);
        let (scale, origin_x, origin_y) = minimap_layout(world);
        let place = move |rect: Rect| {
            (
                (rect.x * scale + origin_x) as f32,
                (rect.y * scale + origin_y) as f32,
                (rect.width * scale) as f32,
                (rect.height * scale) as f32,
            )
        };
        let frame = self.minimap_screen_rect(window);
        let mut map = div()
            .id("minimap")
            .occlude()
            .absolute()
            .left(px(frame.x as f32))
            .top(px(frame.y as f32))
            .w(px(frame.width as f32))
            .h(px(frame.height as f32))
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
        let move_pointer = move |s: &mut Self,
                                 position: Point<Pixels>,
                                 window: &mut Window,
                                 cx: &mut Context<Self>| {
            s.minimap_move_to(
                f64::from(position.x - px(frame.x as f32)),
                f64::from(position.y - px(frame.y as f32)),
                world,
                window,
            );
            cx.stop_propagation();
            cx.notify();
        };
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
                    .bg(t.accent_fill_subtle)
                    .border(px(1.25))
                    .border_color(t.accent),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    s.start_gesture(
                        MouseButton::Left,
                        super::input_router::GestureKind::MinimapPan,
                    );
                    move_pointer(s, e.position, w, cx);
                }),
            )
            .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, w, cx| {
                if !s.input_router.is_minimap_pan() {
                    if s.play.is_some(){s.cef_cancel_play_pointer();cx.stop_propagation();}
                    return;
                }
                if !e.dragging() {
                    s.input_router.take_gesture();
                    cx.notify();
                    return;
                }
                move_pointer(s, e.position, w, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if s.input_router.is_minimap_pan() {
                        s.input_router.take_gesture();
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, cx| {
                    if s.input_router.is_minimap_pan() {
                        s.input_router.take_gesture();
                        cx.notify();
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation()));
        map
    }
    fn minimap_move_to(&mut self, x: f64, y: f64, world: Rect, window: &Window) {
        let [_camera_x, _camera_y, zoom] = self.camera;
        let (view_width, view_height) = self.canvas_view(window);
        let (scale, origin_x, origin_y) = minimap_layout(world);
        let point = ((x - origin_x) / scale, (y - origin_y) / scale);
        self.camera[0] = LEFT + view_width / 2. - point.0 * zoom;
        self.camera[1] = TOP + view_height / 2. - point.1 * zoom;
    }

    pub(super) fn render_rulers_and_guides(
        &self,
        mut canvas: Stateful<Div>,
        canvas_width: f64,
        canvas_height: f64,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let [cam_x, cam_y, zoom] = self.camera;
        let t = crate::theme::tokens(cx);
        let step = ruler_step(zoom);
        let guide_color = rgba(0x0ea5e9cc);

        let (origin_x, origin_y) = self
            .canvas_project()
            .pages
            .first()
            .map(|p| {
                let s = p.base_size();
                (s.x, s.y)
            })
            .unwrap_or((0., 0.));

        let ruler_inset = if self.show_rulers { RULER } else { 0. };
        let guides_locked = self.guides_locked();
        let selection = self.selection_bounds();
        let mut guide_grips = Vec::new();
        if self.show_guides {
            for guide in self.ruler_guides() {
                let id = guide.id;
                let horizontal = guide.horizontal;
                let (camera, origin, extent, cross_camera, cross_extent) = if horizontal {
                    (cam_y - TOP, origin_y, canvas_height, cam_x - LEFT, canvas_width)
                } else {
                    (cam_x - LEFT, origin_x, canvas_width, cam_y - TOP, canvas_height)
                };
                let pos = super::canvas_edit::snap_guide_position(origin, guide.position, 1.);
                let screen = (camera + pos * zoom).round();
                if screen < f64::from(ruler_inset) || screen > extent {
                    continue;
                }
                let screen = screen as f32;
                let segments = guide_line_segments(
                    f64::from(ruler_inset),
                    cross_extent,
                    horizontal,
                    pos,
                    selection,
                    cross_camera,
                    zoom,
                );
                let hit = div()
                    .id(SharedString::from(format!("guide-{id}")))
                    .absolute()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                            if s.can_grab_canvas_guide(e.position) {
                                s.grab_guide(id, horizontal, e.click_count, cx);
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|s, e: &MouseDownEvent, window, cx| {
                            s.open_ruler_menu(e.position, window, cx);
                        }),
                    );
                canvas = canvas.child(if horizontal {
                    hit.left(px(ruler_inset))
                        .right_0()
                        .top(px(screen - 3.))
                        .h(px(7.))
                        .when(self.guide_hover == Some(true), |d| d.cursor_row_resize())
                } else {
                    hit.top(px(ruler_inset))
                        .bottom_0()
                        .left(px(screen - 3.))
                        .w(px(7.))
                        .when(self.guide_hover == Some(false), |d| d.cursor_col_resize())
                });
                for (seg_start, seg_end) in segments {
                    let len = (seg_end - seg_start) as f32;
                    if len <= 0. {
                        continue;
                    }
                    let line = div().absolute().bg(guide_color);
                    canvas = canvas.child(if horizontal {
                        line.left(px(seg_start as f32))
                            .top(px(screen))
                            .w(px(len))
                            .h(px(1.))
                    } else {
                        line.left(px(screen))
                            .top(px(seg_start as f32))
                            .w(px(1.))
                            .h(px(len))
                    });
                }
                if self.show_rulers {
                    let grip = div()
                        .id(SharedString::from(format!("guide-grip-{id}")))
                        .absolute()
                        .flex()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                                if !s.guides_locked() {
                                    s.grab_guide(id, horizontal, e.click_count, cx);
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|s, e: &MouseDownEvent, window, cx| {
                                s.open_ruler_menu(e.position, window, cx);
                            }),
                        )
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
                    let tick = div().bg(guide_color);
                    guide_grips.push(if horizontal {
                        grip.left_0()
                            .top(px(screen - 3.))
                            .w(px(RULER))
                            .h(px(7.))
                            .items_center()
                            .when(!guides_locked, |d| d.cursor_row_resize())
                            .child(tick.w_full().h(px(1.)))
                    } else {
                        grip.top_0()
                            .left(px(screen - 3.))
                            .w(px(7.))
                            .h(px(RULER))
                            .justify_center()
                            .when(!guides_locked, |d| d.cursor_col_resize())
                            .child(tick.h_full().w(px(1.)))
                    });
                }
                if self
                    .input_router
                    .ruler_guide_drag()
                    .and_then(|guides| guides[usize::from(horizontal)])
                    .is_some_and(|guide| guide.id == id)
                {
                    let coordinate = (guide.position - origin).round() as i64;
                    let label = div()
                        .absolute()
                        .px(px(4.))
                        .h(px(16.))
                        .flex()
                        .items_center()
                        .bg(t.surface)
                        .text_color(t.text)
                        .text_size(px(11.))
                        .child(format!("{coordinate} px"));
                    canvas = canvas.child(if horizontal {
                        label.right(px(8.)).top(px(if screen >= ruler_inset + 16. {
                            screen - 16.
                        } else {
                            screen + 1.
                        }))
                    } else {
                        let label = label.top(px(ruler_inset + 8.));
                        if screen + 100. < canvas_width as f32 {
                            label.left(px(screen + 1.))
                        } else {
                            label.right(px(canvas_width as f32 - screen))
                        }
                    });
                }
            }
        }

        if !self.show_rulers {
            return canvas;
        }

        let mut top_ruler = div()
            .id("ruler-top")
            .occlude()
            .absolute()
            .left(px(RULER))
            .right_0()
            .top_0()
            .h(px(RULER))
            .overflow_hidden()
            .bg(t.surface)
            .border_b_1()
            .border_color(t.border)
            .cursor_row_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, _, cx| {
                    s.start_guide(e.position, true);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, e: &MouseDownEvent, window, cx| {
                    s.open_ruler_menu(e.position, window, cx);
                }),
            )
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        let rel_x0 = (f64::from(RULER) - (cam_x - LEFT)) / zoom - origin_x;
        let rel_x1 = (canvas_width - (cam_x - LEFT)) / zoom - origin_x;
        let mut rx = (rel_x0 / step).floor() * step;
        let mut ticks = 0;
        while rx <= rel_x1 && ticks < 80 {
            let sx = cam_x - LEFT + (origin_x + rx) * zoom - f64::from(RULER);
            if sx >= -20. && sx <= canvas_width {
                top_ruler = top_ruler.child(
                    div()
                        .absolute()
                        .left(px(sx as f32))
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_end()
                        .child(div().w(px(1.)).h(px(7.)).bg(t.border))
                        .child(
                            div()
                                .pl(px(crate::theme::SPACE_2))
                                .pb(px(crate::theme::SPACE_1))
                                .whitespace_nowrap()
                                .text_size(px(9.))
                                .text_color(t.muted)
                                .child(format_ruler_tick(rx, step)),
                        ),
                );
            }
            rx += step;
            ticks += 1;
        }

        let mut left_ruler = div()
            .id("ruler-left")
            .occlude()
            .absolute()
            .left_0()
            .top(px(RULER))
            .bottom_0()
            .w(px(RULER))
            .overflow_hidden()
            .bg(t.surface)
            .border_r_1()
            .border_color(t.border)
            .cursor_col_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, _, cx| {
                    s.start_guide(e.position, false);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, e: &MouseDownEvent, window, cx| {
                    s.open_ruler_menu(e.position, window, cx);
                }),
            )
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
        let rel_y0 = (f64::from(RULER) - (cam_y - TOP)) / zoom - origin_y;
        let rel_y1 = (canvas_height - (cam_y - TOP)) / zoom - origin_y;
        let mut ry = (rel_y0 / step).floor() * step;
        let mut vticks = 0;
        while ry <= rel_y1 && vticks < 80 {
            let sy = cam_y - TOP + (origin_y + ry) * zoom - f64::from(RULER);
            if sy >= -20. && sy <= canvas_height {
                left_ruler = left_ruler.child(
                    div()
                        .absolute()
                        .top(px(sy as f32))
                        .left_0()
                        .right_0()
                        .flex()
                        .flex_col()
                        .items_end()
                        .child(div().h(px(1.)).w(px(7.)).bg(t.border))
                        .child(
                            div()
                                .pr(px(2.))
                                .pt(px(1.))
                                .whitespace_nowrap()
                                .text_size(px(8.))
                                .text_color(t.muted)
                                .child(format_ruler_tick(ry, step)),
                        ),
                );
            }
            ry += step;
            vticks += 1;
        }

        let has_guides = self.ruler_guides().next().is_some();
        let corner = div()
            .id("ruler-corner")
            .occlude()
            .absolute()
            .left_0()
            .top_0()
            .w(px(RULER))
            .h(px(RULER))
            .bg(t.surface)
            .border_r_1()
            .border_b_1()
            .border_color(t.border)
            .flex()
            .items_center()
            .justify_center()
            .cursor_crosshair()
            .child(crate::icons::icon("plus", 12., t.muted))
            .tooltip(crate::ui::tip(if has_guides {
                "Drag to add both guides. Right-click to clear guides."
            } else {
                "Drag to add both guides."
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, _, cx| {
                    s.start_guide(e.position, false);
                    s.start_guide(e.position, true);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .when(has_guides, |c| {
                c.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|s, _, _, cx| {
                        s.clear_ruler_guides(cx);
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
            })
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation());

        canvas.child(top_ruler).child(left_ruler).children(guide_grips).child(corner)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MINIMAP_HEIGHT, MINIMAP_WIDTH, MinimapGeometry, minimap_layout, slider_from_zoom,
        zoom_from_slider,
    };
    use desegnos_core::{Appearance, CanvasTemplate, Project, Rect};

    #[test]
    fn wheel_zoom_keeps_its_anchor_and_caps_each_direction_at_a_notch() {
        use super::{point, px, zoom_camera_for_wheel};

        let original = [45., -12., 1.5];
        let anchor = point(px(315.), px(226.));
        let mut single = original;
        assert!(zoom_camera_for_wheel(&mut single, anchor, px(60.)));
        assert!((single[2] / original[2] - 0.12_f64.exp()).abs() < 1e-12);
        let mut spike = original;
        assert!(zoom_camera_for_wheel(&mut spike, anchor, px(1200.)));
        assert_eq!(spike, single);
        assert!(zoom_camera_for_wheel(&mut spike, anchor, px(-1200.)));
        for (restored, before) in spike.into_iter().zip(original) {
            assert!((restored - before).abs() < 1e-10);
        }
        let mut fractional = original;
        assert!(zoom_camera_for_wheel(&mut fractional, anchor, px(15.)));
        assert!((fractional[2] / original[2] - 0.03_f64.exp()).abs() < 1e-12);
        let anchor_x = 315.;
        assert!(((anchor_x - single[0]) / single[2] - (anchor_x - original[0]) / original[2]).abs() < 1e-10);
    }

    #[test]
    fn bad_wheel_values_and_zoom_limit_cannot_move_the_camera() {
        use super::{point, px, zoom_camera_for_wheel};

        let original = [0.625, -0.125, 10.];
        let mut camera = original;
        let focus = point(px(311.25), px(188.5));
        assert!(!zoom_camera_for_wheel(&mut camera, focus, px(1200.)));
        assert!(!zoom_camera_for_wheel(&mut camera, focus, px(0.)));
        assert!(!zoom_camera_for_wheel(&mut camera, focus, px(f32::NAN)));
        assert!(!zoom_camera_for_wheel(&mut camera, focus, px(f32::NEG_INFINITY)));
        assert!(!zoom_camera_for_wheel(&mut camera, point(px(f32::INFINITY), focus.y), px(-60.)));
        assert_eq!(camera, original);
    }

    #[test]
    fn preview_geometry_never_reuses_the_committed_cache() {
        let project =
            Project::untitled("Test".into(), Appearance::Light, CanvasTemplate::Website).unwrap();
        let geometry = MinimapGeometry {
            project: project.id,
            revision: project.revision,
            world: None,
        };
        assert!(geometry.cached_for(&project, false));
        assert!(!geometry.cached_for(&project, true));
    }

    #[test]
    fn scale_camera_for_resize_scales_and_reverses_cleanly() {
        let cam = [100., 50., 0.8];
        let full = (40., 40., 1600., 1000.);
        let half = (40., 40., 800., 1000.);
        let shrunk = super::scale_camera_for_resize(cam, full, half);
        assert!((shrunk[2] - 0.4).abs() < 1e-9);
        let restored = super::scale_camera_for_resize(shrunk, half, full);
        assert!((restored[0] - cam[0]).abs() < 1e-6);
        assert!((restored[1] - cam[1]).abs() < 1e-6);
        assert!((restored[2] - cam[2]).abs() < 1e-9);
    }

    #[test]
    fn minimap_layout_centres_fixed_content_independently_of_the_camera() {
        let world = Rect {
            x: -40.,
            y: 25.,
            width: 320.,
            height: 180.,
        };
        let layout = minimap_layout(world);
        assert_eq!(layout, minimap_layout(world));
        let centre = (
            (world.x + world.width / 2.) * layout.0 + layout.1,
            (world.y + world.height / 2.) * layout.0 + layout.2,
        );
        assert!((centre.0 - MINIMAP_WIDTH / 2.).abs() < 1e-9);
        assert!((centre.1 - MINIMAP_HEIGHT / 2.).abs() < 1e-9);
    }

    #[test]
    fn the_zoom_slider_maps_the_camera_zoom_logarithmically() {
        assert_eq!(zoom_from_slider(0.), 0.001);
        assert_eq!(zoom_from_slider(1000.), 10.);
        assert!((zoom_from_slider(500.) - 0.1).abs() < 1e-6);
        assert_eq!(slider_from_zoom(1.), 750.);
        assert_eq!(slider_from_zoom(10.), 1000.);
        for value in [0., 250., 500., 700., 1000.] {
            let round_trip = slider_from_zoom(zoom_from_slider(value));
            assert!((round_trip - value as f32).abs() <= 1.5);
        }
    }

    #[test]
    fn status_button_active_and_inactive_styles_are_distinct() {
        use super::{rgba, status_button_colors};

        let t = &crate::theme::LIGHT;
        let selected = t.selected;
        let accent_ink = t.accent_ink;
        let accent_border = t.accent_border;
        let muted = t.muted;
        let text = t.text;
        let surface_muted = t.surface_muted;

        let inactive = status_button_colors(
            false,
            selected,
            accent_ink,
            accent_border,
            muted,
            text,
            surface_muted,
        );
        let active = status_button_colors(
            true,
            selected,
            accent_ink,
            accent_border,
            muted,
            text,
            surface_muted,
        );

        assert_ne!(active, inactive);
        assert_eq!(inactive.bg, rgba(0x00000000));
        assert_eq!(inactive.border, rgba(0x00000000));
        assert_eq!(inactive.text, muted);
        assert_eq!(active.bg, selected);
        assert_eq!(active.border, accent_border);
        assert_eq!(active.text, accent_ink);
    }

    #[test]
    fn ruler_step_scales_cleanly_at_extreme_zoom() {
        for zoom in [0.005, 0.02, 0.05, 0.1, 0.25, 0.5, 1.0, 2.0, 8.0] {
            let step = super::ruler_step(zoom);
            let px_spacing = step * zoom;
            assert!(
                px_spacing >= 64.0,
                "zoom={zoom} step={step} produced cramped {px_spacing}px tick spacing"
            );
            assert!(
                px_spacing <= 200.0,
                "zoom={zoom} step={step} produced overly sparse {px_spacing}px tick spacing"
            );
        }
        assert_eq!(super::format_ruler_tick(0.0, 10000.0), "0");
        assert_eq!(super::format_ruler_tick(-20000.0, 10000.0), "-20k");
        assert_eq!(super::format_ruler_tick(500.0, 500.0), "500");
    }

    #[test]
    fn guide_line_segments_omits_exact_selected_edge_overlap_only() {
        let sel = Rect {
            x: 100.,
            y: 200.,
            width: 300.,
            height: 150.,
        };
        let segs = super::guide_line_segments(20., 800., false, 100., Some(sel), 50., 1.25);
        assert_eq!(segs, vec![(20., 300.), (488., 800.)]);
        let right = super::guide_line_segments(20., 800., false, 400., Some(sel), 50., 1.25);
        assert_eq!(right, vec![(20., 300.), (488., 800.)]);
        let horiz = super::guide_line_segments(20., 900., true, 200., Some(sel), 40., 1.0);
        assert_eq!(horiz, vec![(20., 140.), (440., 900.)]);
        let offset = super::guide_line_segments(20., 800., false, 101., Some(sel), 50., 1.25);
        assert_eq!(offset, vec![(20., 800.)]);
        let none = super::guide_line_segments(20., 800., false, 100., None, 50., 1.25);
        assert_eq!(none, vec![(20., 800.)]);
    }
}

fn guide_line_segments(
    start: f64,
    end: f64,
    horizontal: bool,
    guide_world: f64,
    selection: Option<Rect>,
    cross_camera: f64,
    zoom: f64,
) -> Vec<(f64, f64)> {
    if end <= start {
        return Vec::new();
    }
    let Some(bounds) = selection else {
        return vec![(start, end)];
    };
    let (edge_a, edge_b, span_start, span_end) = if horizontal {
        (bounds.y, bounds.y + bounds.height, bounds.x, bounds.x + bounds.width)
    } else {
        (bounds.x, bounds.x + bounds.width, bounds.y, bounds.y + bounds.height)
    };
    if (guide_world - edge_a).abs() > 1e-4 && (guide_world - edge_b).abs() > 1e-4 {
        return vec![(start, end)];
    }
    let cut_a = (cross_camera + span_start * zoom).floor().clamp(start, end);
    let cut_b = (cross_camera + span_end * zoom).ceil().clamp(start, end);
    let mut out = Vec::with_capacity(2);
    if cut_a > start {
        out.push((start, cut_a));
    }
    if end > cut_b {
        out.push((cut_b, end));
    }
    out
}

fn ruler_step(zoom: f64) -> f64 {
    let zoom = zoom.max(1e-4);
    let min_world = 64.0 / zoom;
    let exp = min_world.log10().floor();
    let base = 10f64.powf(exp);
    for mult in [1.0, 2.0, 5.0, 10.0] {
        let candidate = base * mult;
        if candidate >= min_world {
            return candidate.max(1.0);
        }
    }
    (base * 10.0).max(1.0)
}

fn format_ruler_tick(value: f64, step: f64) -> String {
    let value = if value.abs() < 0.5 { 0.0 } else { value };
    if step >= 10_000.0 && value != 0.0 && (value.abs() % 1000.0) < 0.5 {
        format!("{:.0}k", value / 1000.0)
    } else {
        format!("{value:.0}")
    }
}
