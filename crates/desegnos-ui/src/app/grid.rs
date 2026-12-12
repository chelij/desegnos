use super::*;
use crate::{icons::icon, widgets::ChoiceOption};
use desegnos_core::{GridKind, GridSettings, GridUnit};
use gpui_component::{
    input::{Input, InputState},
    select::{Select, SelectEvent},
};

fn spacing_bounds(unit: GridUnit) -> (f64, f64) {
    match unit {
        GridUnit::Pixels => (
            desegnos_core::limits::GRID_PIXEL_MIN,
            desegnos_core::limits::GRID_PIXEL_MAX,
        ),
        GridUnit::Percent => (
            desegnos_core::limits::GRID_PERCENT_MIN,
            desegnos_core::limits::GRID_PERCENT_MAX,
        ),
    }
}

fn number_field(
    id: &'static str,
    state: &Entity<InputState>,
    unit: GridUnit,
    cx: &App,
) -> Stateful<Div> {
    let t = crate::theme::tokens(cx);
    div()
        .id(id)
        .h(px(crate::theme::CONTROL_MD))
        .min_h(px(crate::theme::CONTROL_MD))
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .pl(px(crate::theme::SPACE_4))
        .pr(px(crate::theme::SPACE_1))
        .rounded(px(crate::theme::RADIUS_SM))
        .border_1()
        .border_color(t.border)
        .bg(t.surface_raised)
        .hover(move |d| d.border_color(t.text))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(Input::new(state).appearance(false).h(px(crate::theme::CONTROL_SM - 2.))),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(step_button(
                    "grid-spacing-step-up",
                    true,
                    state,
                    unit,
                    cx,
                ))
                .child(step_button(
                    "grid-spacing-step-down",
                    false,
                    state,
                    unit,
                    cx,
                )),
        )
        .on_scroll_wheel({
            let state = state.clone();
            move |e: &ScrollWheelEvent, window, cx| {
                if !state.read(cx).focus_handle(cx).is_focused(window) {
                    return;
                }
                let dy = f64::from(e.delta.pixel_delta(px(16.)).y);
                if dy.abs() < 0.01 {
                    return;
                }
                cx.stop_propagation();
                let dir = if dy > 0. { 1. } else { -1. };
                let step = if e.modifiers.shift { 10. } else { 1. };
                let (min, max) = spacing_bounds(unit);
                state.update(cx, |input, cx| {
                    let text = input.value().trim().to_owned();
                    let current = text.parse::<f64>().unwrap_or(min);
                    let next = (current + dir * step).round().clamp(min, max);
                    let next = super::property_fields::shown_number(next);
                    if next != text {
                        input.set_value(next, window, cx);
                    }
                });
            }
        })
}

fn step_button(
    id: &'static str,
    up: bool,
    state: &Entity<InputState>,
    unit: GridUnit,
    cx: &App,
) -> Stateful<Div> {
    let t = crate::theme::tokens(cx);
    let arrow = icon("chevron-down", 8., t.muted);
    let state = state.clone();
    div()
        .id(id)
        .w(px(16.))
        .h(px(11.))
        .min_h(px(11.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(crate::theme::RADIUS_XS))
        .cursor_pointer()
        .hover(move |d| d.bg(t.surface_muted))
        .child(if up {
            arrow
                .with_transformation(Transformation::rotate(radians(std::f32::consts::PI)))
                .into_any_element()
        } else {
            arrow.into_any_element()
        })
        .on_click(move |_, window, cx| {
            let (min, max) = spacing_bounds(unit);
            state.update(cx, |input, cx| {
                let text = input.value().trim().to_owned();
                let current = text.parse::<f64>().unwrap_or(min);
                let next = (if up { current + 1. } else { current - 1. }).clamp(min, max);
                let next = super::property_fields::shown_number(next);
                if next != text {
                    input.set_value(next, window, cx);
                }
            });
        })
}

fn parse_grid_colour(hex: &str, default_alpha: u8) -> Option<[u8; 4]> {
    let norm = super::property_colour::colour_hex(hex)?;
    let digits = norm.strip_prefix('#')?;
    let r = u8::from_str_radix(&digits[0..2], 16).ok()?;
    let g = u8::from_str_radix(&digits[2..4], 16).ok()?;
    let b = u8::from_str_radix(&digits[4..6], 16).ok()?;
    let a = if digits.len() == 8 {
        u8::from_str_radix(&digits[6..8], 16).ok()?
    } else {
        default_alpha
    };
    Some([r, g, b, a])
}

#[derive(Clone)]
pub(super) struct GridDraft {
    visible: bool,
    unit: GridUnit,
    kind: GridKind,
    color: Option<String>,
    snap: bool,
    snap_grid: bool,
    snap_elements: bool,
    snap_guides: bool,
    snap_page: bool,
}

impl AppView {
    pub(super) fn reset_grid_draft(&mut self) {
        self.fields.reset("grid-spacing");
        self.fields.reset("grid-unit");
        self.fields.reset("grid-kind");
        self.fields.reset("grid-color");
        self.grid_draft = None;
    }
    pub(super) fn grid_axes(&self, size: Option<Uuid>) -> (f64, f64, f64, f64) {
        let project = self.session.project();
        let spacing = project.grid_settings.spacing;
        let boundary = project
            .pages
            .iter()
            .flat_map(|p| &p.sizes)
            .find(|s| Some(s.id) == size)
            .or_else(|| {
                project
                    .pages
                    .iter()
                    .find(|p| p.id == project.home_page_id)
                    .and_then(|p| p.sizes.first())
            });
        if project.grid_settings.unit == GridUnit::Percent
            && let Some(s) = boundary
        {
            (
                s.width as f64 * spacing / 100.,
                s.height as f64 * spacing / 100.,
                s.x,
                s.y,
            )
        } else {
            (spacing, spacing, 0., 0.)
        }
    }
    pub(super) fn grid_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let settings = self.session.project().grid_settings.clone();
        let shown = self.session.project().show_grid;
        let draft = self
            .grid_draft
            .get_or_insert_with(|| GridDraft {
                visible: shown,
                unit: settings.unit,
                kind: settings.kind,
                color: settings.color.clone(),
                snap: settings.snap,
                snap_grid: settings.snap_grid,
                snap_elements: settings.snap_elements,
                snap_guides: settings.snap_guides,
                snap_page: settings.snap_page,
            })
            .clone();
        content = content.child(
            crate::ui::check_row("grid-visible", "Show grid", draft.visible, cx).on_click(
                cx.listener(move |s, _, _, cx| {
                    if let Some(draft) = s.grid_draft.as_mut() {
                        draft.visible = !draft.visible;
                        cx.notify();
                    }
                }),
            ),
        );
        let (kind_state, kind_fresh) = self.fields.labelled_choice(
            "grid-kind",
            vec![
                ChoiceOption {
                    label: "Dots".into(),
                    value: "dots".into(),
                },
                ChoiceOption {
                    label: "Lines".into(),
                    value: "lines".into(),
                },
                ChoiceOption {
                    label: "Crosses".into(),
                    value: "crosses".into(),
                },
            ],
            match draft.kind {
                GridKind::Dots => "dots",
                GridKind::Lines => "lines",
                GridKind::Crosses => "crosses",
            },
            window,
            cx,
        );
        if kind_fresh {
            cx.subscribe_in(&kind_state, window, move |s, _, event, _, cx| {
                let SelectEvent::Confirm(Some(value)) = event else {
                    return;
                };
                if let Some(draft) = s.grid_draft.as_mut() {
                    draft.kind = match value.as_str() {
                        "lines" => GridKind::Lines,
                        "crosses" => GridKind::Crosses,
                        _ => GridKind::Dots,
                    };
                    cx.notify();
                }
            })
            .detach();
        }
        let kind_select = Select::new(&kind_state)
            .small()
            .w_full()
            .h(px(crate::theme::CONTROL_MD))
            .min_h(px(crate::theme::CONTROL_MD))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_color(t.border)
            .bg(t.surface_raised)
            .text_size(px(crate::theme::TEXT_SM));
        let spacing = self.fields.state(
            "grid-spacing",
            settings.spacing.to_string(),
            FieldMode::Single,
            window,
            cx,
        );
        let (unit_state, fresh) = self.fields.labelled_choice(
            "grid-unit",
            vec![
                ChoiceOption {
                    label: "Pixels".into(),
                    value: "pixels".into(),
                },
                ChoiceOption {
                    label: "Percent".into(),
                    value: "percent".into(),
                },
            ],
            match draft.unit {
                GridUnit::Pixels => "pixels",
                GridUnit::Percent => "percent",
            },
            window,
            cx,
        );
        if fresh {
            let spacing = spacing.clone();
            cx.subscribe_in(&unit_state, window, move |s, _, event, window, cx| {
                let SelectEvent::Confirm(Some(value)) = event else {
                    return;
                };
                let unit = if value == "percent" {
                    GridUnit::Percent
                } else {
                    GridUnit::Pixels
                };
                let Some(draft) = s.grid_draft.as_mut() else {
                    return;
                };
                draft.unit = unit;
                let (min, max) = spacing_bounds(unit);
                let text = spacing.read(cx).value().trim().to_owned();
                if let Ok(current) = text.parse::<f64>() {
                    let next = super::property_fields::shown_number(current.clamp(min, max));
                    if next != text {
                        spacing.update(cx, |input, cx| input.set_value(next, window, cx));
                    }
                }
                cx.notify();
            })
            .detach();
        }
        let unit_select = Select::new(&unit_state)
            .small()
            .w_full()
            .h(px(crate::theme::CONTROL_MD))
            .min_h(px(crate::theme::CONTROL_MD))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_color(t.border)
            .bg(t.surface_raised)
            .text_size(px(crate::theme::TEXT_SM));
        content = content.child(
            div()
                .w_full()
                .flex()
                .items_end()
                .gap(px(crate::theme::SPACE_4))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(crate::ui::labeled("grid-kind-label", "Grid type", kind_select)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(crate::ui::labeled(
                            "grid-spacing-label",
                            "Grid size",
                            number_field(
                                "grid-spacing-input",
                                &spacing,
                                draft.unit,
                                cx,
                            ),
                        )),
                )
                .child(
                    div()
                        .w(px(96.))
                        .flex_none()
                        .child(crate::ui::labeled("grid-unit-label", "Unit", unit_select)),
                ),
        );
        let color_input = self.fields.state(
            "grid-color",
            draft.color.clone().unwrap_or_default(),
            FieldMode::Single,
            window,
            cx,
        );
        const SWATCHES: [(&str, Option<&str>, u32); 7] = [
            ("Default", None, 0x6b7280),
            ("Slate", Some("#64748b"), 0x64748b),
            ("Blue", Some("#3b82f6"), 0x3b82f6),
            ("Pink", Some("#ec4899"), 0xec4899),
            ("Amber", Some("#f59e0b"), 0xf59e0b),
            ("Mint", Some("#10b981"), 0x10b981),
            ("Light", Some("#e2e8f0"), 0xe2e8f0),
        ];
        let mut swatches = div().flex().items_center().gap(px(6.));
        for (idx, (label, hex_opt, preview_rgb)) in SWATCHES.into_iter().enumerate() {
            let active = draft.color.as_deref() == hex_opt;
            let color_input = color_input.clone();
            let hex_owned = hex_opt.map(str::to_owned);
            swatches = swatches.child(
                div()
                    .id(("grid-swatch", idx))
                    .w(px(20.))
                    .h(px(20.))
                    .rounded(px(crate::theme::RADIUS_SM))
                    .border_1()
                    .border_color(if active { t.accent } else { t.border })
                    .bg(rgb(preview_rgb))
                    .cursor_pointer()
                    .tooltip(crate::ui::tip(label))
                    .on_click(cx.listener(move |s, _, window, cx| {
                        if let Some(draft) = s.grid_draft.as_mut() {
                            draft.color = hex_owned.clone();
                        }
                        let text = hex_owned.clone().unwrap_or_default();
                        color_input.update(cx, |input, cx| input.set_value(text, window, cx));
                        cx.notify();
                    })),
            );
        }
        content = content.child(crate::ui::labeled(
            "grid-color-label",
            "Grid colour",
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(crate::theme::SPACE_4))
                .child(swatches)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(crate::ui::field_input(&color_input, cx)),
                ),
        ));
        content = content.child(div().h(px(1.)).w_full().bg(t.border));
        content = content.child(
            crate::ui::check_row("grid-snap", "Enable snapping", draft.snap, cx).on_click(
                cx.listener(move |s, _, _, cx| {
                    if let Some(draft) = s.grid_draft.as_mut() {
                        draft.snap = !draft.snap;
                        cx.notify();
                    }
                }),
            ),
        );
        let mut snap_types = div()
            .pl(px(crate::theme::SPACE_5))
            .flex()
            .flex_col()
            .gap(px(crate::theme::SPACE_3))
            .when(!draft.snap, |d| d.opacity(0.45));
        for (id, label, checked, toggle) in [
            (
                "snap-type-grid",
                "Snap to grid",
                draft.snap_grid,
                (|d: &mut GridDraft| d.snap_grid = !d.snap_grid) as fn(&mut GridDraft),
            ),
            (
                "snap-type-elements",
                "Snap to elements",
                draft.snap_elements,
                (|d: &mut GridDraft| d.snap_elements = !d.snap_elements) as fn(&mut GridDraft),
            ),
            (
                "snap-type-guides",
                "Snap to guides",
                draft.snap_guides,
                (|d: &mut GridDraft| d.snap_guides = !d.snap_guides) as fn(&mut GridDraft),
            ),
            (
                "snap-type-page",
                "Snap to page edges & center",
                draft.snap_page,
                (|d: &mut GridDraft| d.snap_page = !d.snap_page) as fn(&mut GridDraft),
            ),
        ] {
            let row = crate::ui::check_row(id, label, checked, cx);
            snap_types = snap_types.child(if draft.snap {
                row.on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(draft) = s.grid_draft.as_mut() {
                        toggle(draft);
                        cx.notify();
                    }
                }))
            } else {
                row
            });
        }
        content = content.child(snap_types);
        let spacing_valid = {
            let (min, max) = spacing_bounds(draft.unit);
            self.fields
                .value("grid-spacing", cx)
                .trim()
                .parse::<f64>()
                .is_ok_and(|value| (min..=max).contains(&value))
        };
        let color_text = self.fields.value("grid-color", cx).trim().to_owned();
        let color_valid = color_text.is_empty() || parse_grid_colour(&color_text, 0x66).is_some();
        let project = self.session.project().id;
        let busy = self
            .pending
            .iter()
            .any(|pending| pending.project.is_none_or(|id| id == project))
            || self
                .native_queue
                .iter()
                .any(|(_, _, queued)| queued.is_none_or(|id| id == project));
        let saving = self
            .pending
            .iter()
            .any(|pending| pending.command == "edit_project")
            || self
                .native_queue
                .iter()
                .any(|(name, _, _)| name == "edit_project");
        let save = crate::ui::primary_button("apply-grid", "Save snap settings", cx);
        let save = if spacing_valid && color_valid && !busy && !saving {
            save.on_click(cx.listener(move |s, _, _, cx| {
                let Some(draft) = s.grid_draft.clone() else {
                    return;
                };
                let spacing = s.fields.value("grid-spacing", cx).trim().parse::<f64>();
                let Ok(spacing) = spacing else {
                    s.error = Some("Enter valid grid spacing.".into());
                    cx.notify();
                    return;
                };
                let (min, max) = spacing_bounds(draft.unit);
                if !(min..=max).contains(&spacing) {
                    s.error = Some("Enter valid grid spacing.".into());
                    cx.notify();
                    return;
                }
                let raw_color = s.fields.value("grid-color", cx).trim().to_owned();
                let color = if raw_color.is_empty() {
                    None
                } else if let Some(norm) = super::property_colour::colour_hex(&raw_color) {
                    Some(norm)
                } else {
                    s.error = Some("Enter a valid hex colour (e.g. #64748b).".into());
                    cx.notify();
                    return;
                };
                if draft.visible != s.session.project().show_grid {
                    s.execute(Command::SetGrid { enabled: draft.visible }, cx);
                }
                s.cache.insert("grid-save".into(), json!(true));
                s.execute(
                    Command::SetGridSettings {
                        settings: GridSettings {
                            spacing,
                            unit: draft.unit,
                            snap: draft.snap,
                            kind: draft.kind,
                            color,
                            snap_grid: draft.snap_grid,
                            snap_elements: draft.snap_elements,
                            snap_guides: draft.snap_guides,
                            snap_page: draft.snap_page,
                        },
                    },
                    cx,
                );
            }))
        } else {
            crate::ui::disabled(save)
        };
        content.child(div().flex().justify_start().child(save))
    }

    pub(super) fn render_grid(&self) -> impl IntoElement {
        let camera = self.camera;
        let cache = self.grid_image.clone();
        let (gx, gy, ox, oy) = self.grid_axes(
            self.selected
                .map(|(_, _, s)| s)
                .or(self.boundary.map(|(_, s)| s)),
        );
        let visible = self.session.project().show_grid && self.play.is_none();
        let grid_kind = self.session.project().grid_settings.kind;
        let custom_color = self.session.project().grid_settings.color.clone();
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                if !visible {
                    return;
                }
                let [x, y, z] = camera;
                let (step_x, step_y) = (gx * z, gy * z);
                if step_x < 4. || step_y < 4. {
                    return;
                }
                let scale = window.scale_factor();
                let factor = f64::from(scale);
                let default_colour = crate::theme::tokens(cx).canvas_dot;
                let default_alpha = (default_colour.a * 255.).round().max(96.) as u8;
                let colour = custom_color
                    .as_deref()
                    .and_then(|hex| parse_grid_colour(hex, default_alpha))
                    .unwrap_or([
                        (default_colour.r * 255.).round() as u8,
                        (default_colour.g * 255.).round() as u8,
                        (default_colour.b * 255.).round() as u8,
                        (default_colour.a * 255.).round() as u8,
                    ]);
                let (width, height) = (f64::from(bounds.size.width), f64::from(bounds.size.height));
                let key = GridKey {
                    step_x: (step_x * factor) as f32,
                    step_y: (step_y * factor) as f32,
                    width: (width * factor).ceil() as u32,
                    height: (height * factor).ceil() as u32,
                    colour,
                    scale,
                    kind: grid_kind,
                };
                let mut cached = cache.borrow_mut();
                if cached.as_ref().map(|grid| &grid.key) != Some(&key) {
                    if let Some(old) = cached.take() {
                        let _ = window.drop_image(old.image);
                    }
                    *cached = Some(GridImage::new(key));
                }
                let Some(grid) = cached.as_ref() else {
                    return;
                };
                let bitmap = grid.image.size(0);
                let image = grid.image.clone();
                drop(cached);
                let phase_x = (x - LEFT + ox * z).rem_euclid(step_x);
                let phase_y = (y - TOP + oy * z).rem_euclid(step_y);
                let target = Bounds::new(
                    point(
                        bounds.origin.x + px((phase_x - step_x) as f32),
                        bounds.origin.y + px((phase_y - step_y) as f32),
                    ),
                    size(
                        px(bitmap.width.0 as f32 / scale),
                        px(bitmap.height.0 as f32 / scale),
                    ),
                );
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    let _ = window.paint_image(target, Corners::default(), image, 0, false);
                });
            },
        )
        .absolute()
        .size_full()
    }
}

pub(super) struct GridImage {
    key: GridKey,
    image: Arc<gpui::RenderImage>,
}

impl GridImage {
    pub(super) fn retire(self, window: &mut Window) {
        let _ = window.drop_image(self.image);
    }

    fn new(key: GridKey) -> Self {
        let frame = key.rasterise();
        Self {
            image: Arc::new(gpui::RenderImage::new([frame])),
            key,
        }
    }
}

#[derive(PartialEq)]
struct GridKey {
    step_x: f32,
    step_y: f32,
    width: u32,
    height: u32,
    colour: [u8; 4],
    scale: f32,
    kind: GridKind,
}

impl GridKey {
    fn rasterise(&self) -> image::Frame {
        const RADIUS: f32 = 1.;
        const FADE: f32 = 1.5;
        let [r, g, b, a] = self.colour;
        let reach = (FADE * self.scale).ceil() as i32;
        let (step_x, step_y) = (self.step_x.max(1.), self.step_y.max(1.));
        let (width, height) = (
            self.width as i32 + step_x.ceil() as i32 + reach + 2,
            self.height as i32 + step_y.ceil() as i32 + reach + 2,
        );
        if self.kind == GridKind::Lines {
            let mut bitmap = image::RgbaImage::new(width as u32, height as u32);
            let px_val = image::Rgba([b, g, r, a]);
            let mut x = 0.;
            while x < width as f32 {
                let cx = x.round() as i32;
                if cx >= 0 && cx < width {
                    for ay in 0..height {
                        bitmap.put_pixel(cx as u32, ay as u32, px_val);
                    }
                }
                x += step_x;
            }
            let mut y = 0.;
            while y < height as f32 {
                let cy = y.round() as i32;
                if cy >= 0 && cy < height {
                    for ax in 0..width {
                        bitmap.put_pixel(ax as u32, cy as u32, px_val);
                    }
                }
                y += step_y;
            }
            return image::Frame::new(bitmap);
        }
        if self.kind == GridKind::Crosses {
            let mut bitmap = image::RgbaImage::new(width as u32, height as u32);
            let px_val = image::Rgba([b, g, r, a]);
            let arm = (3. * self.scale).round().max(2.) as i32;
            let mut y = 0.;
            while y < height as f32 {
                let cy = y.round() as i32;
                let mut x = 0.;
                while x < width as f32 {
                    let cx = x.round() as i32;
                    for d in -arm..=arm {
                        let ax = cx + d;
                        if ax >= 0 && ax < width && cy >= 0 && cy < height {
                            bitmap.put_pixel(ax as u32, cy as u32, px_val);
                        }
                        let ay = cy + d;
                        if cx >= 0 && cx < width && ay >= 0 && ay < height {
                            bitmap.put_pixel(cx as u32, ay as u32, px_val);
                        }
                    }
                    x += step_x;
                }
                y += step_y;
            }
            return image::Frame::new(bitmap);
        }
        let span = (2 * reach + 1) as usize;
        let mut dot = Vec::with_capacity(span * span);
        for index in 0..span * span {
            let (dx, dy) = ((index % span) as i32 - reach, (index / span) as i32 - reach);
            let distance = (dx as f32).hypot(dy as f32) / self.scale;
            let coverage = ((FADE - distance) / (FADE - RADIUS)).clamp(0., 1.);
            dot.push([b, g, r, (f32::from(a) * coverage).round() as u8]);
        }
        let mut bitmap = image::RgbaImage::new(width as u32, height as u32);
        let active_rows = dot
            .chunks_exact(span)
            .enumerate()
            .filter(|(_, row)| row.iter().any(|pixel| pixel[3] > 0))
            .collect::<Vec<_>>();
        let Some((first, _)) = active_rows.first() else {
            return image::Frame::new(bitmap);
        };
        let spread = (active_rows.last().unwrap().0 - first) as i32;
        let mut centers = Vec::new();
        let mut y = 0.;
        while y < height as f32 {
            centers.push(y.round() as i32);
            y += step_y;
        }
        if centers.windows(2).all(|pair| pair[1] - pair[0] > spread) {
            let stride = width as usize * 4;
            let mut strip = vec![0; stride * active_rows.len()];
            let mut x = 0.;
            while x < width as f32 {
                let cx = x.round() as i32;
                for (row_idx, (_, row)) in active_rows.iter().enumerate() {
                    for (dx, pixel) in row.iter().enumerate() {
                        let ax = cx + dx as i32 - reach;
                        if pixel[3] > 0 && ax >= 0 && ax < width {
                            let start = row_idx * stride + ax as usize * 4;
                            strip[start..][..4].copy_from_slice(pixel);
                        }
                    }
                }
                x += step_x;
            }
            let bytes: &mut [u8] = bitmap.as_mut();
            for cy in centers {
                for (row_idx, (dy, _)) in active_rows.iter().enumerate() {
                    let ay = cy + *dy as i32 - reach;
                    if ay >= 0 && ay < height {
                        let target = ay as usize * stride;
                        let source = row_idx * stride;
                        bytes[target..][..stride].copy_from_slice(&strip[source..][..stride]);
                    }
                }
            }
            return image::Frame::new(bitmap);
        }
        let mut y = 0.;
        while y < height as f32 {
            let mut x = 0.;
            while x < width as f32 {
                let (cx, cy) = (x.round() as i32, y.round() as i32);
                for (index, pixel) in dot.iter().enumerate() {
                    let (ax, ay) = (
                        cx + (index % span) as i32 - reach,
                        cy + (index / span) as i32 - reach,
                    );
                    if pixel[3] > 0 && ax >= 0 && ay >= 0 && ax < width && ay < height {
                        bitmap.put_pixel(ax as u32, ay as u32, image::Rgba(*pixel));
                    }
                }
                x += step_x;
            }
            y += step_y;
        }
        image::Frame::new(bitmap)
    }
}

#[cfg(test)]
mod tests {
    use super::GridKey;

    impl GridKey {
        fn legacy_rasterise(&self) -> image::Frame {
            const RADIUS: f32 = 1.;
            const FADE: f32 = 1.5;
            let [r, g, b, a] = self.colour;
            let reach = (FADE * self.scale).ceil() as i32;
            let (step_x, step_y) = (self.step_x.max(1.), self.step_y.max(1.));
            let (width, height) = (
                self.width as i32 + step_x.ceil() as i32 + reach + 2,
                self.height as i32 + step_y.ceil() as i32 + reach + 2,
            );
            let span = (2 * reach + 1) as usize;
            let mut dot = Vec::with_capacity(span * span);
            for index in 0..span * span {
                let (dx, dy) = ((index % span) as i32 - reach, (index / span) as i32 - reach);
                let distance = (dx as f32).hypot(dy as f32) / self.scale;
                let coverage = ((FADE - distance) / (FADE - RADIUS)).clamp(0., 1.);
                dot.push([b, g, r, (f32::from(a) * coverage).round() as u8]);
            }
            let mut bitmap = image::RgbaImage::new(width as u32, height as u32);
            let mut y = 0.;
            while y < height as f32 {
                let mut x = 0.;
                while x < width as f32 {
                    let (cx, cy) = (x.round() as i32, y.round() as i32);
                    for (index, pixel) in dot.iter().enumerate() {
                        let (ax, ay) = (
                            cx + (index % span) as i32 - reach,
                            cy + (index / span) as i32 - reach,
                        );
                        if pixel[3] > 0 && ax >= 0 && ay >= 0 && ax < width && ay < height {
                            bitmap.put_pixel(ax as u32, ay as u32, image::Rgba(*pixel));
                        }
                    }
                    x += step_x;
                }
                y += step_y;
            }
            image::Frame::new(bitmap)
        }
    }

    #[test]
    fn grid_rows_match_legacy_raster_at_fractional_steps_and_edges() {
        for (step_x, step_y, scale, alpha) in [
            (4.013, 4.19, 1., 255),
            (9.163, 7.351, 1.25, 173),
            (2.053, 1.22, 2., 211),
            (4.04, 7.23, 1.5, 0),
        ] {
            for (width, height) in [(1, 2), (31, 71), (191, 107)] {
                let grid = GridKey {
                    step_x,
                    step_y,
                    width,
                    height,
                    colour: [57, 88, 121, alpha],
                    scale,
                    kind: super::GridKind::Dots,
                };
                assert_eq!(
                    grid.rasterise().buffer(),
                    grid.legacy_rasterise().buffer()
                );
            }
        }
    }
}
