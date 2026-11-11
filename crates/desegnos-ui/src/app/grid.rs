use super::*;
use desegnos_core::{GridSettings, GridUnit};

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
        let mut units = div()
            .flex()
            .gap(px(1.))
            .p(px(1.))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(t.border)
            .bg(t.control_track);
        for (unit, label) in [
            (GridUnit::Pixels, "Pixels"),
            (GridUnit::Percent, "Percent"),
        ] {
            let selected = settings.unit == unit;
            let cell = div()
                .id(SharedString::from(format!("grid-unit-{unit:?}")))
                .flex_1()
                .h(px(crate::theme::CONTROL_MD - 4.))
                .min_h(px(crate::theme::CONTROL_MD - 4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(if selected { t.border } else { rgba(0x00000000) })
                .bg(if selected {
                    t.surface_raised
                } else {
                    rgba(0x00000000)
                })
                .text_size(px(crate::theme::TEXT_SM))
                .font_weight(if selected {
                    crate::theme::WEIGHT_SEMIBOLD
                } else {
                    crate::theme::WEIGHT_MEDIUM
                })
                .text_color(if selected { t.accent_ink } else { t.muted })
                .whitespace_nowrap()
                .cursor_pointer()
                .hover(move |d| d.text_color(t.text))
                .child(label)
                .on_click(cx.listener(move |s, _, _, cx| {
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
                }));
            units = units.child(cell);
        }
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
                            crate::ui::field("grid-spacing-input", &spacing, cx),
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(crate::ui::labeled("grid-unit-label", "Unit", units)),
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
