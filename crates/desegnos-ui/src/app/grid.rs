use super::*;
use crate::{icons::icon, widgets::ChoiceOption};
use desegnos_core::{GridSettings, GridUnit};
use gpui_component::{
    input::{Input, InputState},
    select::{Select, SelectEvent},
};

/// The spacing range each unit allows, as the dialog form's `min` and `max` are.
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

/// `input[type="number"]` in a dialog: the field plus its stepper on the trailing edge.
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
}

/// One half of a number input's stepper: a small arrow that nudges the value by one step.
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

/// The grid settings form's draft. Every control edits it, so nothing reaches the project
/// until `Save grid settings` is pressed, and a surface closed without saving drops it.
#[derive(Clone, Copy)]
pub(super) struct GridDraft {
    visible: bool,
    unit: GridUnit,
    snap: bool,
}

impl AppView {
    /// React's `GridForm` mounts a fresh draft from the project's settings each time the
    /// surface opens, so a draft the surface was closed on never survives to the next open.
    pub(super) fn reset_grid_draft(&mut self) {
        self.fields.reset("grid-spacing");
        self.fields.reset("grid-unit");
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
        let settings = self.session.project().grid_settings;
        let shown = self.session.project().show_grid;
        let draft = *self.grid_draft.get_or_insert(GridDraft {
            visible: shown,
            unit: settings.unit,
            snap: settings.snap,
        });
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
                // The form keeps the draft spacing inside the range the new unit allows.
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
                .gap(px(crate::theme::SPACE_5))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(crate::ui::labeled(
                            "grid-spacing-label",
                            "Grid spacing",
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
                        .flex_1()
                        .min_w(px(0.))
                        .child(crate::ui::labeled("grid-unit-label", "Unit", unit_select)),
                ),
        );
        content = content.child(
            crate::ui::check_row("grid-snap", "Snap requests to the grid", draft.snap, cx)
                .on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(draft) = s.grid_draft.as_mut() {
                        draft.snap = !draft.snap;
                        cx.notify();
                    }
                })),
        );
        // React disables the submit button while the draft spacing is outside the unit's
        // range, while the project is busy with pending changes, and while the save it
        // started is still in flight, so the button goes dim and inert instead of failing
        // on click or queueing a second save.
        let spacing_valid = {
            let (min, max) = spacing_bounds(draft.unit);
            self.fields
                .value("grid-spacing", cx)
                .trim()
                .parse::<f64>()
                .is_ok_and(|value| (min..=max).contains(&value))
        };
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
        let save = crate::ui::primary_button("apply-grid", "Save grid settings", cx);
        let save = if spacing_valid && !busy && !saving {
            save.on_click(cx.listener(move |s, _, _, cx| {
                let Some(draft) = s.grid_draft else {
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
                if draft.visible != s.session.project().show_grid {
                    s.execute(Command::SetGrid { enabled: draft.visible }, cx);
                }
                // React closes the surface once this save lands, so mark the save the
                // form started; the dock's own grid writes must leave the surface alone.
                s.cache.insert("grid-save".into(), json!(true));
                s.execute(
                    Command::SetGridSettings {
                        settings: GridSettings {
                            spacing,
                            unit: draft.unit,
                            snap: draft.snap,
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
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                if !visible {
                    return;
                }
                let [x, y, z] = camera;
                let (step_x, step_y) = (gx * z, gy * z);
                // Dots closer together than 4px are noise.
                if step_x < 4. || step_y < 4. {
                    return;
                }
                let scale = window.scale_factor();
                let factor = f64::from(scale);
                let colour = crate::theme::tokens(cx).canvas_dot;
                let (width, height) = (f64::from(bounds.size.width), f64::from(bounds.size.height));
                let key = GridKey {
                    step_x: (step_x * factor) as f32,
                    step_y: (step_y * factor) as f32,
                    width: (width * factor).ceil() as u32,
                    height: (height * factor).ceil() as u32,
                    colour: [
                        (colour.r * 255.).round() as u8,
                        (colour.g * 255.).round() as u8,
                        (colour.b * 255.).round() as u8,
                        (colour.a * 255.).round() as u8,
                    ],
                    scale,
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
                // The bitmap holds one grid step more than the canvas on every side, so
                // shifting it back by that step plus the pan phase keeps every edge covered.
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

/// The dot grid's bitmap, with the values it was rasterised for.
pub(super) struct GridImage {
    key: GridKey,
    image: Arc<gpui::RenderImage>,
}

impl GridImage {
    fn new(key: GridKey) -> Self {
        let frame = key.rasterise();
        Self {
            image: Arc::new(gpui::RenderImage::new([frame])),
            key,
        }
    }
}

/// What changes the grid's pixels: the canvas' size and scale, so the bitmap is exactly the
/// area it covers, the step each axis is drawn at, and the dot's colour.
#[derive(PartialEq)]
struct GridKey {
    step_x: f32,
    step_y: f32,
    width: u32,
    height: u32,
    colour: [u8; 4],
    scale: f32,
}

impl GridKey {
    /// The pattern as an RGBA bitmap, one grid step larger than the canvas on each side so
    /// the pan phase can shift it without uncovering an edge. `RenderImage` reads BGRA, so
    /// the red and blue channels swap on the way in.
    fn rasterise(&self) -> image::Frame {
        // `radial-gradient(circle at 1px 1px, var(--canvas-dot) 1px, transparent 1.5px)`:
        // a dot solid out to a 1px radius, fading to nothing at 1.5px, in logical pixels.
        const RADIUS: f32 = 1.;
        const FADE: f32 = 1.5;
        let [r, g, b, a] = self.colour;
        let reach = (FADE * self.scale).ceil() as i32;
        let (step_x, step_y) = (self.step_x.max(1.), self.step_y.max(1.));
        let (width, height) = (
            self.width as i32 + step_x.ceil() as i32 + reach + 2,
            self.height as i32 + step_y.ceil() as i32 + reach + 2,
        );
        // One dot's coverage depends only on the offset from its centre, so it is built
        // once per colour and scale and stamped onto the bitmap at every intersection.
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
