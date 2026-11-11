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
        let project = self.session.project();
        let visible = project.show_grid;
        let settings = project.grid_settings;
        content = content.child(self.button(
            "grid-visible",
            if visible {
                "✓ Show grid"
            } else {
                "Show grid"
            },
            move |s, _, cx| s.execute(Command::SetGrid { enabled: !visible }, cx),
            cx,
        ));
        content = content.child(self.button(
            "grid-snap",
            if settings.snap {
                "✓ Snap to grid"
            } else {
                "Snap to grid"
            },
            move |s, _, cx| {
                s.execute(
                    Command::SetGridSettings {
                        settings: GridSettings {
                            snap: !settings.snap,
                            ..settings
                        },
                    },
                    cx,
                )
            },
            cx,
        ));
        content = content.child(self.fields.input(
            "grid-spacing",
            "Spacing",
            settings.spacing.to_string(),
            FieldMode::Single,
            window,
            cx,
        ));
        for (unit, label) in [
            (GridUnit::Pixels, "Pixels"),
            (GridUnit::Percent, "Percent of boundary"),
        ] {
            let label = format!("{}{label}", if settings.unit == unit { "✓ " } else { "" });
            content = content.child(self.button(
                &format!("grid-unit-{unit:?}"),
                &label,
                move |s, _, cx| {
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
                },
                cx,
            ));
        }
        content.child(self.button(
            "apply-grid",
            "Apply spacing",
            move |s, _, cx| {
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
            },
            cx,
        ))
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
            move |bounds, _, window, _| {
                if !visible {
                    return;
                }
                let (width, height) = (f64::from(bounds.size.width), f64::from(bounds.size.height));
                let [x, y, z] = camera;
                let mut path = PathBuilder::stroke(px(1.));
                for (vertical, spacing, origin, offset, extent) in [
                    (true, gx, ox, x - LEFT, width),
                    (false, gy, oy, y - TOP, height),
                ] {
                    let step = spacing * z;
                    if step < 4. {
                        continue;
                    }
                    let first = (offset + origin * z).rem_euclid(step);
                    let mut position = first;
                    while position <= extent {
                        let (a, b) = if vertical {
                            (
                                point(bounds.origin.x + px(position as f32), bounds.origin.y),
                                point(
                                    bounds.origin.x + px(position as f32),
                                    bounds.origin.y + px(height as f32),
                                ),
                            )
                        } else {
                            (
                                point(bounds.origin.x, bounds.origin.y + px(position as f32)),
                                point(
                                    bounds.origin.x + px(width as f32),
                                    bounds.origin.y + px(position as f32),
                                ),
                            )
                        };
                        path.move_to(a);
                        path.line_to(b);
                        position += step;
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgba(0x80808030));
                }
            },
        )
        .absolute()
        .size_full()
    }
}
