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

impl AppView {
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
        let project = self.session.project();
        let visible = project.show_grid;
        let settings = project.grid_settings;
        content = content.child(
            crate::ui::check_row("grid-visible", "Show grid", visible, cx).on_click(cx.listener(
                move |s, _, _, cx| s.execute(Command::SetGrid { enabled: !visible }, cx),
            )),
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
            match settings.unit {
                GridUnit::Pixels => "pixels",
                GridUnit::Percent => "percent",
            },
            window,
            cx,
        );
        if fresh {
            cx.subscribe_in(&unit_state, window, move |s, _, event, _, cx| {
                let SelectEvent::Confirm(Some(value)) = event else {
                    return;
                };
                let unit = if value == "percent" {
                    GridUnit::Percent
                } else {
                    GridUnit::Pixels
                };
                let Ok(spacing) = s.fields.value("grid-spacing", cx).parse::<f64>() else {
                    s.error = Some("Enter valid grid spacing.".into());
                    cx.notify();
                    return;
                };
                s.execute(
                    Command::SetGridSettings {
                        settings: GridSettings {
                            spacing,
                            unit,
                            ..settings
                        },
                    },
                    cx,
                );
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
                                settings.unit,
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
            crate::ui::check_row(
                "grid-snap",
                "Snap requests to the grid",
                settings.snap,
                cx,
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                s.execute(
                    Command::SetGridSettings {
                        settings: GridSettings {
                            snap: !settings.snap,
                            ..settings
                        },
                    },
                    cx,
                )
            })),
        );
        content.child(
            div().flex().justify_start().child(
                crate::ui::primary_button("apply-grid", "Save grid settings", cx).on_click(
                    cx.listener(move |s, _, _, cx| {
                        let Ok(spacing) = s.fields.value("grid-spacing", cx).parse::<f64>() else {
                            s.error = Some("Enter valid grid spacing.".into());
                            cx.notify();
                            return;
                        };
                        s.execute(
                            Command::SetGridSettings {
                                settings: GridSettings {
                                    spacing,
                                    ..settings
                                },
                            },
                            cx,
                        );
                    }),
                ),
            ),
        )
    }

    pub(super) fn render_grid(&self) -> impl IntoElement {
        let camera = self.camera;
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
                let dot_colour = crate::theme::tokens(cx).canvas_dot;
                let (width, height) = (f64::from(bounds.size.width), f64::from(bounds.size.height));
                let [x, y, z] = camera;
                let (mut columns, mut rows) = (Vec::new(), Vec::new());
                for (axis, spacing, origin, offset, extent) in [
                    (&mut columns, gx, ox, x - LEFT, width),
                    (&mut rows, gy, oy, y - TOP, height),
                ] {
                    let step = spacing * z;
                    if step < 4. {
                        continue;
                    }
                    let mut position = (offset + origin * z).rem_euclid(step);
                    while position <= extent {
                        axis.push(position as f32);
                        position += step;
                    }
                }
                // `radial-gradient(circle at 1px 1px, var(--canvas-dot) 1px, transparent 1.5px)`:
                // a 1px-radius dot on every intersection.
                const RADIUS: f32 = 1.;
                for &column in &columns {
                    for &row in &rows {
                        let dot = Bounds::new(
                            point(
                                bounds.origin.x + px(column - RADIUS),
                                bounds.origin.y + px(row - RADIUS),
                            ),
                            size(px(RADIUS * 2.), px(RADIUS * 2.)),
                        );
                        window.paint_quad(gpui::fill(dot, dot_colour).corner_radii(px(RADIUS)));
                    }
                }
            },
        )
        .absolute()
        .size_full()
    }
}
