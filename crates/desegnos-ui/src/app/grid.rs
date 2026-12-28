use super::*;
use crate::{icons::icon, widgets::ChoiceOption};
use desegnos_core::{GridKind, GridSettings, GridUnit};
use gpui_component::{
    input::{Input, InputState},
    select::SelectEvent,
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

fn step_spacing(text: &str, delta: f64, unit: GridUnit, round: bool) -> Option<String> {
    let trimmed = text.trim();
    let (min, max) = spacing_bounds(unit);
    let current = trimmed.parse::<f64>().unwrap_or(min);
    let mut next = current + delta;
    if round {
        next = next.round();
    }
    let next = super::property_fields::shown_number(next.clamp(min, max));
    (next != trimmed).then_some(next)
}

fn step_guide_pos(text: &str, delta: f64) -> Option<String> {
    let trimmed = text.trim();
    let current = trimmed.parse::<f64>().ok().filter(|v| v.is_finite()).unwrap_or(0.);
    let next = super::property_fields::shown_number((current + delta).round());
    (next != trimmed).then_some(next)
}

fn number_field(
    id: &'static str,
    step_up_id: &'static str,
    step_down_id: &'static str,
    state: &Entity<InputState>,
    unit: GridUnit,
    cx: &Context<AppView>,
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
                    step_up_id,
                    true,
                    state,
                    unit,
                    cx,
                ))
                .child(step_button(
                    step_down_id,
                    false,
                    state,
                    unit,
                    cx,
                )),
        )
        .on_scroll_wheel(cx.listener({
            let state = state.clone();
            move |s, e: &ScrollWheelEvent, window, cx| {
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
                let mut changed = false;
                state.update(cx, |input, cx| {
                    if let Some(next) = step_spacing(input.value().as_str(), dir * step, unit, true) {
                        input.set_value(next, window, cx);
                        changed = true;
                    }
                });
                if changed {
                    s.commit_grid_settings(cx);
                }
            }
        }))
}

fn step_button(
    id: &'static str,
    up: bool,
    state: &Entity<InputState>,
    unit: GridUnit,
    cx: &Context<AppView>,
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
        .on_click(cx.listener(move |s, _, window, cx| {
            let mut changed = false;
            state.update(cx, |input, cx| {
                if let Some(next) =
                    step_spacing(input.value().as_str(), if up { 1. } else { -1. }, unit, false)
                {
                    input.set_value(next, window, cx);
                    changed = true;
                }
            });
            if changed {
                s.commit_grid_settings(cx);
            }
        }))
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
    project: Uuid,
    visible: bool,
    split_axes: bool,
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
        self.fields.reset("grid-spacing-y");
        self.fields.reset("grid-unit");
        self.fields.reset("grid-kind");
        self.fields.reset("grid-color");
        self.grid_draft = None;
    }
    pub(super) fn grid_axes(&self, size: Option<Uuid>) -> (f64, f64, f64, f64) {
        let project = self.session.project();
        let spacing_x = project.grid_settings.spacing;
        let spacing_y = project.grid_settings.effective_spacing_y();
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
                s.width as f64 * spacing_x / 100.,
                s.height as f64 * spacing_y / 100.,
                s.x,
                s.y,
            )
        } else {
            (spacing_x, spacing_y, 0., 0.)
        }
    }
    fn commit_grid_settings(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.grid_draft.clone() else {
            return;
        };
        let current_shown = self.session.project().show_grid;
        if draft.visible != current_shown {
            self.execute(Command::SetGrid { enabled: draft.visible }, cx);
        }
        let current = self.session.project().grid_settings.clone();
        let (min, max) = spacing_bounds(draft.unit);
        let spacing = self
            .fields
            .value("grid-spacing", cx)
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && (min..=max).contains(value))
            .unwrap_or_else(|| current.spacing.clamp(min, max));
        let spacing_y = if draft.split_axes {
            let parsed_y = self
                .fields
                .value("grid-spacing-y", cx)
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite() && (min..=max).contains(value))
                .unwrap_or_else(|| current.effective_spacing_y().clamp(min, max));
            Some(parsed_y)
        } else {
            None
        };
        let raw_color = self.fields.value("grid-color", cx).trim().to_owned();
        let color = if raw_color.is_empty() {
            None
        } else if let Some(norm) = super::property_colour::colour_hex(&raw_color) {
            Some(norm)
        } else {
            draft.color.clone()
        };
        let next = GridSettings {
            spacing,
            spacing_y,
            unit: draft.unit,
            snap: draft.snap,
            kind: draft.kind,
            color,
            snap_grid: draft.snap_grid,
            snap_elements: draft.snap_elements,
            snap_guides: draft.snap_guides,
            snap_page: draft.snap_page,
        };
        if next != current {
            self.execute(Command::SetGridSettings { settings: next }, cx);
        }
        cx.notify();
    }

    pub(super) fn grid_panel(
        &mut self,
        mut content: Stateful<Div>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = crate::theme::tokens(cx);
        let project_id = self.session.project().id;
        if self
            .grid_draft
            .as_ref()
            .is_some_and(|draft| draft.project != project_id)
        {
            self.reset_grid_draft();
        }
        let settings = self.session.project().grid_settings.clone();
        let shown = self.session.project().show_grid;
        let draft = self
            .grid_draft
            .get_or_insert_with(|| GridDraft {
                project: project_id,
                visible: shown,
                split_axes: settings.spacing_y.is_some(),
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
                    }
                    s.commit_grid_settings(cx);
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
                }
                s.commit_grid_settings(cx);
            })
            .detach();
        }
        let kind_select = crate::ui::select(&kind_state, None)
            .small()
            .w_full()
            .h(px(crate::theme::CONTROL_MD))
            .min_h(px(crate::theme::CONTROL_MD))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_color(t.border)
            .bg(t.surface_raised)
            .text_size(px(crate::theme::TEXT_SM));
        let spacing_fresh = !self.fields.contains("grid-spacing");
        let spacing = self.fields.state(
            "grid-spacing",
            settings.spacing.to_string(),
            FieldMode::Single,
            window,
            cx,
        );
        if spacing_fresh {
            cx.subscribe_in(&spacing, window, |s, _, event, _, cx| {
                match event {
                    gpui_component::input::InputEvent::Change => {
                        let Some(unit) = s.grid_draft.as_ref().map(|d| d.unit) else {
                            return;
                        };
                        let (min, max) = spacing_bounds(unit);
                        let valid = s
                            .fields
                            .value("grid-spacing", cx)
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .is_some_and(|value| value.is_finite() && (min..=max).contains(&value));
                        if valid {
                            s.commit_grid_settings(cx);
                        }
                    }
                    gpui_component::input::InputEvent::Blur
                    | gpui_component::input::InputEvent::PressEnter { .. } => {
                        s.commit_grid_settings(cx);
                    }
                    _ => {}
                }
            })
            .detach();
        }
        let spacing_y_fresh = !self.fields.contains("grid-spacing-y");
        let spacing_y = self.fields.state(
            "grid-spacing-y",
            settings.effective_spacing_y().to_string(),
            FieldMode::Single,
            window,
            cx,
        );
        if spacing_y_fresh {
            cx.subscribe_in(&spacing_y, window, |s, _, event, _, cx| {
                match event {
                    gpui_component::input::InputEvent::Change => {
                        let Some(unit) = s.grid_draft.as_ref().map(|d| d.unit) else {
                            return;
                        };
                        let (min, max) = spacing_bounds(unit);
                        let valid = s
                            .fields
                            .value("grid-spacing-y", cx)
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .is_some_and(|value| value.is_finite() && (min..=max).contains(&value));
                        if valid {
                            s.commit_grid_settings(cx);
                        }
                    }
                    gpui_component::input::InputEvent::Blur
                    | gpui_component::input::InputEvent::PressEnter { .. } => {
                        s.commit_grid_settings(cx);
                    }
                    _ => {}
                }
            })
            .detach();
        }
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
            let spacing_y = spacing_y.clone();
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
                for field in [&spacing, &spacing_y] {
                    let text = field.read(cx).value().trim().to_owned();
                    if let Ok(current) = text.parse::<f64>() {
                        let next = super::property_fields::shown_number(current.clamp(min, max));
                        if next != text {
                            field.update(cx, |input, cx| input.set_value(next, window, cx));
                        }
                    }
                }
                s.commit_grid_settings(cx);
            })
            .detach();
        }
        let unit_select = crate::ui::select(&unit_state, None)
            .small()
            .w_full()
            .h(px(crate::theme::CONTROL_MD))
            .min_h(px(crate::theme::CONTROL_MD))
            .rounded(px(crate::theme::RADIUS_SM))
            .border_color(t.border)
            .bg(t.surface_raised)
            .text_size(px(crate::theme::TEXT_SM));
        let split_axes = draft.split_axes;
        let spacing_clone = spacing.clone();
        let spacing_y_clone = spacing_y.clone();
        let split_toggle = div()
            .id("grid-spacing-split")
            .flex_none()
            .w(px(crate::theme::CONTROL_MD))
            .h(px(crate::theme::CONTROL_MD))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(crate::theme::RADIUS_SM))
            .border_1()
            .border_color(if split_axes { t.accent } else { t.border })
            .bg(if split_axes {
                t.selected
            } else {
                t.surface_raised
            })
            .cursor_pointer()
            .tooltip(crate::ui::tip(if split_axes {
                "Link X and Y grid sizes"
            } else {
                "Use different X and Y grid sizes"
            }))
            .hover(move |d| d.bg(t.surface_muted))
            .child(icon(
                if split_axes { "unlock" } else { "lock" },
                13.,
                if split_axes { t.accent_ink } else { t.muted },
            ))
            .on_click(cx.listener(move |s, _, window, cx| {
                let next_split = !split_axes;
                if let Some(draft) = s.grid_draft.as_mut() {
                    draft.split_axes = next_split;
                }
                if next_split {
                    let current_x = spacing_clone.read(cx).value().to_string();
                    spacing_y_clone.update(cx, |input, cx| input.set_value(current_x, window, cx));
                }
                s.commit_grid_settings(cx);
            }));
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
                        .w(px(104.))
                        .flex_none()
                        .child(crate::ui::labeled("grid-unit-label", "Unit", unit_select)),
                ),
        );
        let mut size_row = div()
            .w_full()
            .flex()
            .items_end()
            .gap(px(crate::theme::SPACE_3))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(crate::ui::labeled(
                        "grid-spacing-label",
                        if split_axes { "Grid X" } else { "Grid size" },
                        number_field(
                            "grid-spacing-input",
                            "grid-spacing-step-up",
                            "grid-spacing-step-down",
                            &spacing,
                            draft.unit,
                            cx,
                        ),
                    )),
            )
            .child(split_toggle);
        if split_axes {
            size_row = size_row.child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(crate::ui::labeled(
                        "grid-spacing-y-label",
                        "Grid Y",
                        number_field(
                            "grid-spacing-y-input",
                            "grid-spacing-y-step-up",
                            "grid-spacing-y-step-down",
                            &spacing_y,
                            draft.unit,
                            cx,
                        ),
                    )),
            );
        }
        content = content.child(size_row);
        let color_fresh = !self.fields.contains("grid-color");
        let color_input = self.fields.state(
            "grid-color",
            draft.color.clone().unwrap_or_default(),
            FieldMode::Single,
            window,
            cx,
        );
        if color_fresh {
            cx.subscribe_in(&color_input, window, |s, _, event, _, cx| {
                match event {
                    gpui_component::input::InputEvent::Change => {
                        let raw = s.fields.value("grid-color", cx).trim().to_owned();
                        if raw.is_empty() {
                            if let Some(draft) = s.grid_draft.as_mut() {
                                draft.color = None;
                            }
                            s.commit_grid_settings(cx);
                        } else if let Some(norm) = super::property_colour::colour_hex(&raw) {
                            if let Some(draft) = s.grid_draft.as_mut() {
                                draft.color = Some(norm);
                            }
                            s.commit_grid_settings(cx);
                        }
                    }
                    gpui_component::input::InputEvent::Blur
                    | gpui_component::input::InputEvent::PressEnter { .. } => {
                        s.commit_grid_settings(cx);
                    }
                    _ => {}
                }
            })
            .detach();
        }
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
                        s.commit_grid_settings(cx);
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
                    }
                    s.commit_grid_settings(cx);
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
                    }
                    s.commit_grid_settings(cx);
                }))
            } else {
                row
            });
        }
        content = content.child(snap_types);
        content = content.child(div().h(px(1.)).w_full().bg(t.border));
        content = content
            .child(
                crate::ui::check_row("show-rulers", "Show rulers", self.show_rulers, cx).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.show_rulers = !s.show_rulers;
                        cx.notify();
                    }),
                ),
            )
            .child(
                crate::ui::check_row("show-guides", "Show guides", self.show_guides, cx).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.show_guides = !s.show_guides;
                        cx.notify();
                    }),
                ),
            )
            .child(
                crate::ui::check_row("lock-guides", "Lock guides", self.guides_locked(), cx)
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.toggle_guides_locked(cx);
                    })),
            );
        let (origin_x, origin_y, default_x, default_y) = self
            .canvas_project()
            .pages
            .first()
            .map(|p| {
                let s = p.base_size();
                (
                    s.x,
                    s.y,
                    super::canvas_edit::snap_guide_position(s.x, s.x + f64::from(s.width) / 2., 1.),
                    super::canvas_edit::snap_guide_position(s.y, s.y + f64::from(s.height) / 2., 1.),
                )
            })
            .unwrap_or((0., 0., 0., 0.));
        let guides: Vec<desegnos_core::RulerGuide> = self.ruler_guides().copied().collect();
        let mut guide_actions = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(crate::theme::SPACE_2))
            .child(self.button(
                "add-vertical-guide",
                "+ Vertical",
                move |s, _, cx| s.add_ruler_guide(false, default_x, cx),
                cx,
            ))
            .child(self.button(
                "add-horizontal-guide",
                "+ Horizontal",
                move |s, _, cx| s.add_ruler_guide(true, default_y, cx),
                cx,
            ));
        if !guides.is_empty() {
            guide_actions = guide_actions.child(self.button(
                "clear-all-guides",
                "Clear all",
                |s, _, cx| s.clear_ruler_guides(cx),
                cx,
            ));
        }
        content = content.child(crate::ui::labeled("guides-label", "Guides", guide_actions));
        if !guides.is_empty() {
            let mut list = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(crate::theme::SPACE_2));
            for guide in guides {
                let id = guide.id;
                let horizontal = guide.horizontal;
                let origin = if horizontal { origin_y } else { origin_x };
                let relative = (guide.position - origin).round();
                let key = format!("guide-pos-{id}");
                let fresh = !self.fields.contains(&key);
                let input = self.fields.state(
                    &key,
                    super::property_fields::shown_number(relative),
                    FieldMode::Single,
                    window,
                    cx,
                );
                if fresh {
                    let input_clone = input.clone();
                    cx.subscribe_in(&input, window, move |s, _, event, window, cx| {
                        let commit = matches!(
                            event,
                            gpui_component::input::InputEvent::Blur
                                | gpui_component::input::InputEvent::PressEnter { .. }
                        );
                        if (commit || matches!(event, gpui_component::input::InputEvent::Change))
                            && let Ok(value) = input_clone.read(cx).value().trim().parse::<f64>()
                            && value.is_finite()
                        {
                            let rounded = value.round();
                            let rounded = if rounded == 0. { 0. } else { rounded };
                            if commit {
                                let shown = super::property_fields::shown_number(rounded);
                                if input_clone.read(cx).value().as_ref() != shown {
                                    input_clone.update(cx, |field, cx| {
                                        field.set_value(shown, window, cx)
                                    });
                                }
                            }
                            let current = s.ruler_guides().find(|g| g.id == id).copied();
                            if let Some(current) = current {
                                let (ox, oy) = s
                                    .canvas_project()
                                    .pages
                                    .first()
                                    .map(|p| {
                                        let b = p.base_size();
                                        (b.x, b.y)
                                    })
                                    .unwrap_or((0., 0.));
                                let origin = if current.horizontal { oy } else { ox };
                                let next_pos =
                                    super::canvas_edit::snap_guide_position(origin, origin + rounded, 1.);
                                if (next_pos - current.position).abs() > 0.01 {
                                    s.update_ruler_guide(id, current.horizontal, next_pos, cx);
                                }
                            }
                        }
                    })
                    .detach();
                } else if !input.focus_handle(cx).is_focused(window) {
                    let expected = super::property_fields::shown_number(relative);
                    if input.read(cx).value().as_ref() != expected {
                        input.update(cx, |field, cx| field.set_value(expected, window, cx));
                    }
                }
                let toggle_label = if horizontal { "H" } else { "V" };
                let position = guide.position;
                let row = div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(crate::theme::SPACE_2))
                    .child(
                        div()
                            .id(SharedString::from(format!("guide-axis-{id}")))
                            .w(px(28.))
                            .h(px(crate::theme::CONTROL_SM))
                            .rounded(px(crate::theme::RADIUS_SM))
                            .border_1()
                            .border_color(t.border)
                            .bg(t.surface_raised)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(crate::theme::TEXT_XS))
                            .text_color(t.text)
                            .cursor_pointer()
                            .tooltip(crate::ui::tip(if horizontal {
                                "Horizontal guide (click to switch to vertical)"
                            } else {
                                "Vertical guide (click to switch to horizontal)"
                            }))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.update_ruler_guide(id, !horizontal, position, cx);
                            }))
                            .child(toggle_label),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("guide-pos-wrap-{id}")))
                            .flex_1()
                            .min_w(px(0.))
                            .on_scroll_wheel(cx.listener({
                                let input = input.clone();
                                move |_, e: &ScrollWheelEvent, window, cx| {
                                    if !input.read(cx).focus_handle(cx).is_focused(window) {
                                        return;
                                    }
                                    let dy = f64::from(e.delta.pixel_delta(px(16.)).y);
                                    if dy.abs() < 0.01 {
                                        return;
                                    }
                                    cx.stop_propagation();
                                    let dir = if dy > 0. { 1. } else { -1. };
                                    let step = if e.modifiers.shift { 10. } else { 1. };
                                    input.update(cx, |field, cx| {
                                        if let Some(next) =
                                            step_guide_pos(field.value().as_str(), dir * step)
                                        {
                                            field.set_value(next, window, cx);
                                        }
                                    });
                                }
                            }))
                            .child(crate::ui::field_input(&input, cx)),
                    )
                    .child(
                        crate::ui::close_button_with_tip(
                            format!("guide-remove-{id}"),
                            "Remove guide",
                            cx,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.remove_ruler_guide(id, cx);
                        })),
                    );
                list = list.child(row);
            }
            content = content.child(list);
        }
        content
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
                if width <= 0. || height <= 0. {
                    return;
                }
                let phase_x = (x - LEFT + ox * z).rem_euclid(step_x);
                let phase_y = (y - TOP + oy * z).rem_euclid(step_y);
                let quad_colour = gpui::rgba(
                    (u32::from(colour[0]) << 24)
                        | (u32::from(colour[1]) << 16)
                        | (u32::from(colour[2]) << 8)
                        | u32::from(colour[3]),
                );

                if grid_kind == GridKind::Lines {
                    let bounds_left_phys = (f64::from(bounds.origin.x) * factor).floor() as i32;
                    let bounds_right_phys =
                        ((f64::from(bounds.origin.x) + width) * factor).ceil() as i32;
                    let bounds_top_phys = (f64::from(bounds.origin.y) * factor).floor() as i32;
                    let bounds_bottom_phys =
                        ((f64::from(bounds.origin.y) + height) * factor).ceil() as i32;
                    let origin_x_phys =
                        ((f64::from(bounds.origin.x) + phase_x - step_x) * factor).round() as i32;
                    let origin_y_phys =
                        ((f64::from(bounds.origin.y) + phase_y - step_y) * factor).round() as i32;
                    let horiz_ys = grid_line_positions(
                        origin_y_phys,
                        bounds_top_phys,
                        bounds_bottom_phys,
                        step_y * factor,
                    );
                    let vert_xs = grid_line_positions(
                        origin_x_phys,
                        bounds_left_phys,
                        bounds_right_phys,
                        step_x * factor,
                    );
                    let bands = vertical_line_bands(bounds_top_phys, bounds_bottom_phys, &horiz_ys);
                    let direct_quads =
                        horiz_ys.len().saturating_add(vert_xs.len().saturating_mul(bands.len()));
                    if direct_quads <= MAX_DIRECT_LINE_QUADS {
                        if let Some(old) = cache.borrow_mut().take() {
                            old.retire(window);
                        }
                        let quads = direct_line_quads_phys(
                            bounds_left_phys,
                            bounds_right_phys,
                            bounds_top_phys,
                            bounds_bottom_phys,
                            &vert_xs,
                            &horiz_ys,
                        );
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            for rect in quads {
                                window.paint_quad(gpui::fill(
                                    Bounds::new(
                                        point(
                                            px(rect.x as f32 / scale),
                                            px(rect.y as f32 / scale),
                                        ),
                                        size(
                                            px(rect.w as f32 / scale),
                                            px(rect.h as f32 / scale),
                                        ),
                                    ),
                                    quad_colour,
                                ));
                            }
                        });
                    } else {
                        let viewport_w_phys = (bounds_right_phys - bounds_left_phys).max(1) as u32;
                        let key = GridKey::for_line_strip(
                            viewport_w_phys,
                            step_x,
                            step_y,
                            colour,
                            scale,
                        );
                        let mut cached = cache.borrow_mut();
                        if cached.as_ref().map(|grid| &grid.key) != Some(&key) {
                            if let Some(old) = cached.take() {
                                old.retire(window);
                            }
                            *cached = Some(GridImage::new(key));
                        }
                        let Some(grid) = cached.as_ref() else {
                            return;
                        };
                        let chunks = grid.chunks.clone();
                        let strip_h = grid.key.strip_height();
                        drop(cached);
                        let full_w = (bounds_right_phys - bounds_left_phys).max(0);
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            if full_w > 0 {
                                for &hy in &horiz_ys {
                                    window.paint_quad(gpui::fill(
                                        Bounds::new(
                                            point(
                                                px(bounds_left_phys as f32 / scale),
                                                px(hy as f32 / scale),
                                            ),
                                            size(
                                                px(full_w as f32 / scale),
                                                px(1. / scale),
                                            ),
                                        ),
                                        quad_colour,
                                    ));
                                }
                            }
                            for &(band_top, band_bottom) in &bands {
                                let mut tile_y = band_top;
                                while tile_y < band_bottom {
                                    let clip_bottom = (tile_y + strip_h).min(band_bottom);
                                    let clip_bounds = Bounds::new(
                                        point(bounds.origin.x, px(tile_y as f32 / scale)),
                                        size(
                                            bounds.size.width,
                                            px((clip_bottom - tile_y).max(0) as f32 / scale),
                                        ),
                                    );
                                    window.with_content_mask(
                                        Some(ContentMask {
                                            bounds: clip_bounds,
                                        }),
                                        |window| {
                                            for (chunk_x, chunk_w, image) in &chunks {
                                                let target = physical_image_bounds(
                                                    origin_x_phys + *chunk_x,
                                                    tile_y,
                                                    *chunk_w,
                                                    strip_h,
                                                    scale,
                                                );
                                                let _ = window.paint_image(
                                                    target,
                                                    Corners::default(),
                                                    image.clone(),
                                                    0,
                                                    false,
                                                );
                                            }
                                        },
                                    );
                                    tile_y = clip_bottom;
                                }
                            }
                        });
                    }
                    return;
                }

                let cols = (width / step_x).ceil() as usize + 1;
                let rows = (height / step_y).ceil() as usize + 1;
                let direct_limit = match grid_kind {
                    GridKind::Crosses => MAX_DIRECT_CROSS_POINTS,
                    _ => MAX_DIRECT_DOT_POINTS,
                };
                let arm_phys = (3. * scale).round().max(2.) as i32;
                let crosses_overlap = grid_kind == GridKind::Crosses
                    && (step_x * factor <= f64::from(arm_phys * 2)
                        || step_y * factor <= f64::from(arm_phys * 2));
                if !crosses_overlap && cols.saturating_mul(rows) <= direct_limit {
                    if let Some(old) = cache.borrow_mut().take() {
                        old.retire(window);
                    }
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        if grid_kind == GridKind::Crosses {
                            let px_w = 1. / scale;
                            let arm = (3. * scale).round().max(2.) / scale;
                            let mut gy_pos = phase_y - step_y;
                            while gy_pos <= height + f64::from(arm) {
                                let cy = ((gy_pos * factor).round() / factor) as f32;
                                let mut gx_pos = phase_x - step_x;
                                while gx_pos <= width + f64::from(arm) {
                                    let cx = ((gx_pos * factor).round() / factor) as f32;
                                    window.paint_quad(gpui::fill(
                                        Bounds::new(
                                            point(bounds.origin.x + px(cx - arm), bounds.origin.y + px(cy)),
                                            size(px(arm * 2. + px_w), px(px_w)),
                                        ),
                                        quad_colour,
                                    ));
                                    window.paint_quad(gpui::fill(
                                        Bounds::new(
                                            point(bounds.origin.x + px(cx), bounds.origin.y + px(cy - arm)),
                                            size(px(px_w), px(arm)),
                                        ),
                                        quad_colour,
                                    ));
                                    window.paint_quad(gpui::fill(
                                        Bounds::new(
                                            point(bounds.origin.x + px(cx), bounds.origin.y + px(cy + px_w)),
                                            size(px(px_w), px(arm)),
                                        ),
                                        quad_colour,
                                    ));
                                    gx_pos += step_x;
                                }
                                gy_pos += step_y;
                            }
                        } else {
                            let radius = px(DOT_QUAD_RADIUS);
                            let diameter = radius * 2.;
                            let margin = f64::from(DOT_QUAD_RADIUS);
                            let mut gy_pos = phase_y - step_y;
                            while gy_pos <= height + margin {
                                let cy = ((gy_pos * factor).round() / factor) as f32;
                                let mut gx_pos = phase_x - step_x;
                                while gx_pos <= width + margin {
                                    let cx = ((gx_pos * factor).round() / factor) as f32;
                                    window.paint_quad(
                                        gpui::fill(
                                            Bounds::new(
                                                point(
                                                    bounds.origin.x + px(cx) - radius,
                                                    bounds.origin.y + px(cy) - radius,
                                                ),
                                                size(diameter, diameter),
                                            ),
                                            quad_colour,
                                        )
                                        .corner_radii(radius),
                                    );
                                    gx_pos += step_x;
                                }
                                gy_pos += step_y;
                            }
                        }
                    });
                    return;
                }

                let viewport_w_phys = (width * factor).ceil().max(1.) as u32;
                let viewport_h_phys = (height * factor).ceil().max(1.) as i32;
                let key = GridKey::for_strip(viewport_w_phys, step_x, colour, scale, grid_kind);
                let mut cached = cache.borrow_mut();
                if cached.as_ref().map(|grid| &grid.key) != Some(&key) {
                    if let Some(old) = cached.take() {
                        old.retire(window);
                    }
                    *cached = Some(GridImage::new(key));
                }
                let Some(grid) = cached.as_ref() else {
                    return;
                };
                let chunks = grid.chunks.clone();
                let strip_h = grid.key.strip_height();
                let pad = grid.key.pad();
                drop(cached);
                let origin_x_phys =
                    ((f64::from(bounds.origin.x) + phase_x - step_x) * factor).round() as i32;
                let origin_y_phys =
                    ((f64::from(bounds.origin.y) + phase_y - step_y) * factor).round() as i32;
                let bounds_top_phys = (f64::from(bounds.origin.y) * factor).floor() as i32;
                let bounds_bottom_phys = bounds_top_phys + viewport_h_phys;
                let row_placements = grid_row_placements(
                    origin_y_phys,
                    bounds_top_phys,
                    bounds_bottom_phys,
                    step_y * factor,
                    pad,
                    grid_kind == GridKind::Crosses,
                );
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    for row in row_placements {
                        let paint_row = |window: &mut Window| {
                            for (chunk_x, chunk_w, image) in &chunks {
                                let target = physical_image_bounds(
                                    origin_x_phys + *chunk_x,
                                    row.top_phys,
                                    *chunk_w,
                                    strip_h,
                                    scale,
                                );
                                let _ = window.paint_image(
                                    target,
                                    Corners::default(),
                                    image.clone(),
                                    0,
                                    false,
                                );
                            }
                        };
                        if let Some((clip_top, clip_bottom)) = row.clip_y_phys {
                            let clip_bounds = Bounds::new(
                                point(bounds.origin.x, px(clip_top as f32 / scale)),
                                size(
                                    bounds.size.width,
                                    px((clip_bottom - clip_top).max(0) as f32 / scale),
                                ),
                            );
                            window.with_content_mask(
                                Some(ContentMask {
                                    bounds: clip_bounds,
                                }),
                                |window| paint_row(window),
                            );
                        } else {
                            paint_row(window);
                        }
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
}

const MAX_DIRECT_DOT_POINTS: usize = 1536;
const MAX_DIRECT_CROSS_POINTS: usize = 1024;
const MAX_DIRECT_LINE_QUADS: usize = 4096;
const MAX_LINE_STRIP_HEIGHT: i32 = 64;
const DOT_QUAD_RADIUS: f32 = 1.25;
const MAX_TILE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PhysRect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

fn grid_line_positions(
    origin_phys: i32,
    bounds_start_phys: i32,
    bounds_end_phys: i32,
    step_phys: f64,
) -> Vec<i32> {
    let step_phys = step_phys.max(1.);
    let mut positions = Vec::new();
    let mut i = 0u32;
    loop {
        let pos = origin_phys + (f64::from(i) * step_phys).round() as i32;
        if pos >= bounds_end_phys {
            break;
        }
        if pos >= bounds_start_phys && positions.last().copied() != Some(pos) {
            positions.push(pos);
        }
        i += 1;
    }
    positions
}

fn vertical_line_bands(
    bounds_top_phys: i32,
    bounds_bottom_phys: i32,
    horiz_ys: &[i32],
) -> Vec<(i32, i32)> {
    let mut bands = Vec::with_capacity(horiz_ys.len() + 1);
    let mut cursor = bounds_top_phys;
    for &hy in horiz_ys {
        if hy > cursor {
            bands.push((cursor, hy));
        }
        cursor = cursor.max(hy + 1);
    }
    if bounds_bottom_phys > cursor {
        bands.push((cursor, bounds_bottom_phys));
    }
    bands
}

fn direct_line_quads_phys(
    bounds_left_phys: i32,
    bounds_right_phys: i32,
    bounds_top_phys: i32,
    bounds_bottom_phys: i32,
    vert_xs: &[i32],
    horiz_ys: &[i32],
) -> Vec<PhysRect> {
    let bands = vertical_line_bands(bounds_top_phys, bounds_bottom_phys, horiz_ys);
    let mut quads = Vec::with_capacity(horiz_ys.len() + vert_xs.len().saturating_mul(bands.len()));
    let full_w = bounds_right_phys - bounds_left_phys;
    if full_w > 0 {
        for &hy in horiz_ys {
            quads.push(PhysRect {
                x: bounds_left_phys,
                y: hy,
                w: full_w,
                h: 1,
            });
        }
    }
    for &vx in vert_xs {
        for &(band_top, band_bottom) in &bands {
            quads.push(PhysRect {
                x: vx,
                y: band_top,
                w: 1,
                h: band_bottom - band_top,
            });
        }
    }
    quads
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GridRowPlacement {
    top_phys: i32,
    clip_y_phys: Option<(i32, i32)>,
}

fn physical_image_bounds(
    x_phys: i32,
    y_phys: i32,
    w_phys: i32,
    h_phys: i32,
    scale: f32,
) -> Bounds<Pixels> {
    // GPUI paint_image scales bounds by scale_factor and applies origin.floor() / size.ceil().
    // Bias origin by +0.25 dev px and size by -0.25 dev px so floor/ceil always recover
    // the exact integer physical rectangle (x_phys, y_phys, w_phys, h_phys) at fractional DPR.
    Bounds::new(
        point(
            px((x_phys as f32 + 0.25) / scale),
            px((y_phys as f32 + 0.25) / scale),
        ),
        size(
            px((w_phys as f32 - 0.25).max(0.25) / scale),
            px((h_phys as f32 - 0.25).max(0.25) / scale),
        ),
    )
}

fn grid_row_placements(
    origin_y_phys: i32,
    bounds_top_phys: i32,
    bounds_bottom_phys: i32,
    step_y_phys: f64,
    pad: i32,
    clip_overlaps: bool,
) -> Vec<GridRowPlacement> {
    let step_y_phys = step_y_phys.max(1.);
    let mut placements = Vec::new();
    let mut prev_bottom = i32::MIN;
    let mut iy = 0u32;
    loop {
        let cy_phys = origin_y_phys + (f64::from(iy) * step_y_phys).round() as i32;
        let top_phys = cy_phys - pad;
        let bottom_phys = cy_phys + pad + 1;
        if top_phys >= bounds_bottom_phys {
            break;
        }
        if bottom_phys > bounds_top_phys {
            let clip_y_phys = if clip_overlaps && top_phys < prev_bottom {
                let clip_top = prev_bottom.max(bounds_top_phys);
                let clip_bottom = bottom_phys.min(bounds_bottom_phys);
                if clip_top >= clip_bottom {
                    iy += 1;
                    continue;
                }
                Some((clip_top, clip_bottom))
            } else {
                None
            };
            placements.push(GridRowPlacement {
                top_phys,
                clip_y_phys,
            });
            prev_bottom = bottom_phys;
        }
        iy += 1;
    }
    placements
}

pub(super) struct GridImage {
    key: GridKey,
    chunks: Vec<(i32, i32, Arc<gpui::RenderImage>)>,
}

impl GridImage {
    pub(super) fn retire(self, window: &mut Window) {
        for (_, _, image) in self.chunks {
            let _ = window.drop_image(image);
        }
    }

    fn new(key: GridKey) -> Self {
        let chunks = key
            .chunks(MAX_TILE_BYTES)
            .into_iter()
            .map(|(chunk_x, chunk_w)| {
                let frame = key.rasterise_chunk(chunk_x, chunk_w);
                (chunk_x, chunk_w, Arc::new(gpui::RenderImage::new([frame])))
            })
            .collect();
        Self { chunks, key }
    }
}

#[derive(Debug, PartialEq)]
struct GridKey {
    step_x: f64,
    strip_width: i32,
    line_strip_h: i32,
    colour: [u8; 4],
    scale: f32,
    kind: GridKind,
}

impl GridKey {
    const DOT_RADIUS: f32 = 1.;
    const DOT_FADE: f32 = 1.5;

    fn for_strip(
        viewport_w_phys: u32,
        step_x_logical: f64,
        colour: [u8; 4],
        scale: f32,
        kind: GridKind,
    ) -> Self {
        let factor = f64::from(scale);
        let step_x = (step_x_logical * factor).max(1.);
        let mut key = Self {
            step_x,
            strip_width: 1,
            line_strip_h: 0,
            colour,
            scale,
            kind,
        };
        let pad = key.pad();
        key.strip_width =
            (viewport_w_phys as i32 + step_x.ceil() as i32 + pad + 2).max(1);
        key
    }

    fn for_line_strip(
        viewport_w_phys: u32,
        step_x_logical: f64,
        step_y_logical: f64,
        colour: [u8; 4],
        scale: f32,
    ) -> Self {
        let factor = f64::from(scale);
        let mut key = Self::for_strip(viewport_w_phys, step_x_logical, colour, scale, GridKind::Lines);
        key.line_strip_h = ((step_y_logical * factor).ceil() as i32).clamp(1, MAX_LINE_STRIP_HEIGHT);
        key
    }

    fn pad(&self) -> i32 {
        match self.kind {
            GridKind::Crosses => (3. * self.scale).round().max(2.) as i32,
            GridKind::Dots => (Self::DOT_FADE * self.scale).ceil() as i32,
            GridKind::Lines => 1,
        }
    }

    fn strip_height(&self) -> i32 {
        if self.kind == GridKind::Lines {
            self.line_strip_h.max(1)
        } else {
            2 * self.pad() + 1
        }
    }

    fn chunks(&self, max_bytes: usize) -> Vec<(i32, i32)> {
        let row_bytes = (self.strip_height() as usize).saturating_mul(4).max(4);
        let max_chunk_w = (max_bytes / row_bytes).max(1) as i32;
        let mut chunks = Vec::new();
        let mut x = 0;
        while x < self.strip_width {
            let w = (self.strip_width - x).min(max_chunk_w);
            chunks.push((x, w));
            x += w;
        }
        chunks
    }

    fn rasterise_chunk(&self, chunk_x: i32, chunk_w: i32) -> image::Frame {
        let [r, g, b, a] = self.colour;
        let pad = self.pad();
        let step_x = self.step_x.max(1.);
        let height = self.strip_height();
        let cy = pad;
        let first_ix = (((chunk_x - pad) as f64 / step_x).floor() as i64 - 1).max(0) as u32;
        if self.kind == GridKind::Lines {
            let mut bitmap = image::RgbaImage::new(chunk_w as u32, height as u32);
            let px_val = image::Rgba([b, g, r, a]);
            let mut ix = first_ix;
            loop {
                let cx_global = (f64::from(ix) * step_x).round() as i32;
                if cx_global >= chunk_x + chunk_w {
                    break;
                }
                if cx_global >= chunk_x {
                    let cx = (cx_global - chunk_x) as u32;
                    for y in 0..height as u32 {
                        bitmap.put_pixel(cx, y, px_val);
                    }
                }
                ix += 1;
            }
            return image::Frame::new(bitmap);
        }
        if self.kind == GridKind::Crosses {
            let mut bitmap = image::RgbaImage::new(chunk_w as u32, height as u32);
            let px_val = image::Rgba([b, g, r, a]);
            let arm = pad;
            let mut ix = first_ix;
            loop {
                let cx_global = (f64::from(ix) * step_x).round() as i32;
                if cx_global - arm >= chunk_x + chunk_w {
                    break;
                }
                if cx_global + arm >= chunk_x {
                    let cx = cx_global - chunk_x;
                    for d in -arm..=arm {
                        let ax = cx + d;
                        if ax >= 0 && ax < chunk_w {
                            bitmap.put_pixel(ax as u32, cy as u32, px_val);
                        }
                        let ay = cy + d;
                        if cx >= 0 && cx < chunk_w && ay >= 0 && ay < height {
                            bitmap.put_pixel(cx as u32, ay as u32, px_val);
                        }
                    }
                }
                ix += 1;
            }
            return image::Frame::new(bitmap);
        }

        let reach = pad;
        let span = (2 * reach + 1) as usize;
        let mut dot = Vec::with_capacity(span * span);
        for index in 0..span * span {
            let (dx, dy) = ((index % span) as i32 - reach, (index / span) as i32 - reach);
            let distance = (dx as f32).hypot(dy as f32) / self.scale;
            let coverage =
                ((Self::DOT_FADE - distance) / (Self::DOT_FADE - Self::DOT_RADIUS)).clamp(0., 1.);
            dot.push([b, g, r, (f32::from(a) * coverage).round() as u8]);
        }
        let mut bitmap = image::RgbaImage::new(chunk_w as u32, height as u32);
        let mut ix = first_ix;
        loop {
            let cx_global = (f64::from(ix) * step_x).round() as i32;
            if cx_global - reach >= chunk_x + chunk_w {
                break;
            }
            if cx_global + reach >= chunk_x {
                let cx = cx_global - chunk_x;
                for (index, pixel) in dot.iter().enumerate() {
                    if pixel[3] == 0 {
                        continue;
                    }
                    let ax = cx + (index % span) as i32 - reach;
                    let ay = cy + (index / span) as i32 - reach;
                    if ax >= 0 && ax < chunk_w && ay >= 0 && ay < height {
                        bitmap.put_pixel(ax as u32, ay as u32, image::Rgba(*pixel));
                    }
                }
            }
            ix += 1;
        }
        image::Frame::new(bitmap)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GridKey, GridKind, MAX_TILE_BYTES, direct_line_quads_phys, grid_line_positions,
        grid_row_placements, parse_grid_colour, physical_image_bounds, vertical_line_bands,
    };

    fn legacy_full_viewport_raster(
        width_phys: i32,
        height_phys: i32,
        origin_x_phys: i32,
        origin_y_phys: i32,
        step_x_phys: f64,
        step_y_phys: f64,
        colour: [u8; 4],
        scale: f32,
        kind: GridKind,
    ) -> image::RgbaImage {
        let [r, g, b, a] = colour;
        let mut canvas = image::RgbaImage::new(width_phys as u32, height_phys as u32);
        if kind == GridKind::Crosses {
            let arm = (3. * scale).round().max(2.) as i32;
            let px_val = image::Rgba([b, g, r, a]);
            let mut iy = 0u32;
            loop {
                let cy = origin_y_phys + (f64::from(iy) * step_y_phys).round() as i32;
                if cy - arm >= height_phys {
                    break;
                }
                let mut ix = 0u32;
                loop {
                    let cx = origin_x_phys + (f64::from(ix) * step_x_phys).round() as i32;
                    if cx - arm >= width_phys {
                        break;
                    }
                    for d in -arm..=arm {
                        let ax = cx + d;
                        if ax >= 0 && ax < width_phys && cy >= 0 && cy < height_phys {
                            canvas.put_pixel(ax as u32, cy as u32, px_val);
                        }
                        let ay = cy + d;
                        if cx >= 0 && cx < width_phys && ay >= 0 && ay < height_phys {
                            canvas.put_pixel(cx as u32, ay as u32, px_val);
                        }
                    }
                    ix += 1;
                }
                iy += 1;
            }
            return canvas;
        }
        let reach = (GridKey::DOT_FADE * scale).ceil() as i32;
        let span = (2 * reach + 1) as usize;
        let mut dot = Vec::with_capacity(span * span);
        for index in 0..span * span {
            let (dx, dy) = ((index % span) as i32 - reach, (index / span) as i32 - reach);
            let distance = (dx as f32).hypot(dy as f32) / scale;
            let coverage = ((GridKey::DOT_FADE - distance)
                / (GridKey::DOT_FADE - GridKey::DOT_RADIUS))
                .clamp(0., 1.);
            dot.push([b, g, r, (f32::from(a) * coverage).round() as u8]);
        }
        let mut iy = 0u32;
        loop {
            let cy = origin_y_phys + (f64::from(iy) * step_y_phys).round() as i32;
            if cy - reach >= height_phys {
                break;
            }
            let mut ix = 0u32;
            loop {
                let cx = origin_x_phys + (f64::from(ix) * step_x_phys).round() as i32;
                if cx - reach >= width_phys {
                    break;
                }
                for (index, pixel) in dot.iter().enumerate() {
                    if pixel[3] == 0 {
                        continue;
                    }
                    let ax = cx + (index % span) as i32 - reach;
                    let ay = cy + (index / span) as i32 - reach;
                    if ax >= 0 && ax < width_phys && ay >= 0 && ay < height_phys {
                        canvas.put_pixel(ax as u32, ay as u32, image::Rgba(*pixel));
                    }
                }
                ix += 1;
            }
            iy += 1;
        }
        canvas
    }

    fn blend_over(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
        if src[3] == 0 {
            return dst;
        }
        if dst[3] == 0 {
            return src;
        }
        let sa = f32::from(src[3]) / 255.;
        let da = f32::from(dst[3]) / 255.;
        let out_a = sa + da * (1. - sa);
        let mut out = [0u8; 4];
        for c in 0..3 {
            let sc = f32::from(src[c]) * sa;
            let dc = f32::from(dst[c]) * da;
            out[c] = ((sc + dc * (1. - sa)) / out_a).round().clamp(0., 255.) as u8;
        }
        out[3] = (out_a * 255.).round().clamp(0., 255.) as u8;
        out
    }

    fn compose_tiled_viewport(
        width_phys: i32,
        height_phys: i32,
        origin_x_phys: i32,
        origin_y_phys: i32,
        step_x_logical: f64,
        step_y_logical: f64,
        colour: [u8; 4],
        scale: f32,
        kind: GridKind,
        max_tile_bytes: usize,
    ) -> image::RgbaImage {
        let key = GridKey::for_strip(width_phys as u32, step_x_logical, colour, scale, kind);
        let strip_h = key.strip_height();
        let pad = key.pad();
        let chunks: Vec<(i32, i32, image::RgbaImage)> = key
            .chunks(max_tile_bytes)
            .into_iter()
            .map(|(cx, cw)| (cx, cw, key.rasterise_chunk(cx, cw).into_buffer()))
            .collect();
        let rows = grid_row_placements(
            origin_y_phys,
            0,
            height_phys,
            step_y_logical * f64::from(scale),
            pad,
            kind == GridKind::Crosses,
        );
        let mut out = image::RgbaImage::new(width_phys as u32, height_phys as u32);
        for row in rows {
            let (clip_top, clip_bottom) = row.clip_y_phys.unwrap_or((0, height_phys));
            for (chunk_x, chunk_w, buf) in &chunks {
                // Simulate GPUI window.rs:3179-3181 origin.floor() / size.ceil() after scaling.
                let bounds = physical_image_bounds(
                    origin_x_phys + *chunk_x,
                    row.top_phys,
                    *chunk_w,
                    strip_h,
                    scale,
                );
                let dst_x0 = (f32::from(bounds.origin.x) * scale).floor() as i32;
                let dst_y0 = (f32::from(bounds.origin.y) * scale).floor() as i32;
                let dst_w = (f32::from(bounds.size.width) * scale).ceil() as i32;
                let dst_h = (f32::from(bounds.size.height) * scale).ceil() as i32;
                assert_eq!((dst_x0, dst_y0, dst_w, dst_h), (origin_x_phys + *chunk_x, row.top_phys, *chunk_w, strip_h));
                for sy in 0..dst_h {
                    let dy = dst_y0 + sy;
                    if dy < clip_top || dy >= clip_bottom || dy < 0 || dy >= height_phys {
                        continue;
                    }
                    for sx in 0..dst_w {
                        let dx = dst_x0 + sx;
                        if dx < 0 || dx >= width_phys {
                            continue;
                        }
                        let src = buf.get_pixel(sx as u32, sy as u32).0;
                        let dst = out.get_pixel(dx as u32, dy as u32).0;
                        out.put_pixel(dx as u32, dy as u32, image::Rgba(blend_over(dst, src)));
                    }
                }
            }
        }
        out
    }

    #[test]
    fn composed_tiles_match_legacy_across_seams_at_fractional_dpr_and_overlapping_crosses() {
        // Repro 1 (DES-81 P2): 125% DPR, step 4.013, phase 0.4 — global dot 93 must land at x=462,
        // matching legacy raster across forced horizontal chunk seams and vertical row seams.
        let scale = 1.25_f32;
        let factor = f64::from(scale);
        let step = 4.013_f64;
        let phase = 0.4_f64;
        let width_phys = 640;
        let height_phys = 160;
        let origin_x_phys = ((phase - step) * factor).round() as i32;
        let origin_y_phys = ((phase - step) * factor).round() as i32;
        let colour = [57, 88, 121, 180];

        // Force multiple horizontal chunks (small byte cap) so dot 93 crosses chunk seams.
        let tiled_dots = compose_tiled_viewport(
            width_phys,
            height_phys,
            origin_x_phys,
            origin_y_phys,
            step,
            step,
            colour,
            scale,
            GridKind::Dots,
            4096,
        );
        let legacy_dots = legacy_full_viewport_raster(
            width_phys,
            height_phys,
            origin_x_phys,
            origin_y_phys,
            step * factor,
            step * factor,
            colour,
            scale,
            GridKind::Dots,
        );
        assert_eq!(tiled_dots, legacy_dots);
        // Verify global dot 93 center lands at x=462 (not drifted to 461).
        let dot93_x = origin_x_phys + (93.0 * step * factor).round() as i32;
        assert_eq!(dot93_x, 462);
        let row1_y = origin_y_phys + (1.0 * step * factor).round() as i32;
        assert_eq!(tiled_dots.get_pixel(462, row1_y as u32).0[3], 180);

        // Repro 2 (DES-81 P2): 1x DPR, 4 px pitch, semi-transparent crosses (alpha 96) —
        // adjacent cross arms overlap by 3 px horizontally and vertically, but composed tiles
        // must never double-blend seam pixels (alpha stays 96, never 156).
        let cross_colour = [100, 110, 120, 96];
        let tiled_crosses = compose_tiled_viewport(
            256,
            128,
            -4,
            -4,
            4.0,
            4.0,
            cross_colour,
            1.0,
            GridKind::Crosses,
            2048,
        );
        let legacy_crosses = legacy_full_viewport_raster(
            256,
            128,
            -4,
            -4,
            4.0,
            4.0,
            cross_colour,
            1.0,
            GridKind::Crosses,
        );
        assert_eq!(tiled_crosses, legacy_crosses);
        let max_alpha = tiled_crosses.pixels().map(|p| p.0[3]).max().unwrap_or(0);
        assert_eq!(max_alpha, 96);
    }

    #[test]
    fn grid_tile_stays_within_physical_byte_budget_across_zoom_and_hidpi() {
        for scale in [1.0_f32, 1.25, 1.5, 2.0, 3.0] {
            for viewport_w in [1920_u32, 3840, 7680] {
                for step in [4.0_f64, 7.5, 16.0, 24.3, 48.0] {
                    for kind in [GridKind::Dots, GridKind::Crosses] {
                        let key = GridKey::for_strip(
                            viewport_w,
                            step,
                            [100, 110, 120, 180],
                            scale,
                            kind,
                        );
                        let strip_h = key.strip_height() as usize;
                        let chunks = key.chunks(MAX_TILE_BYTES);
                        assert!(!chunks.is_empty());
                        let mut covered = 0;
                        for (chunk_x, chunk_w) in chunks {
                            assert_eq!(chunk_x, covered);
                            let bytes = (chunk_w as usize) * strip_h * 4;
                            assert!(
                                bytes <= MAX_TILE_BYTES,
                                "tile exceeded physical byte cap ({chunk_w}x{strip_h} = {bytes} > {MAX_TILE_BYTES}) for viewport={viewport_w} step={step} scale={scale}"
                            );
                            covered += chunk_w;
                        }
                        assert_eq!(covered, key.strip_width);
                    }
                }
            }
        }
    }

    #[test]
    fn translucent_grid_lines_never_double_blend_at_intersections() {
        let colour = parse_grid_colour("#ff000060", 96).expect("valid translucent hex");
        assert_eq!(colour, [255, 0, 0, 96]);
        let bg = [24u8, 38, 67, 255];
        let expected_single = blend_over(bg, colour);
        let double_blended = blend_over(expected_single, colour);
        assert_ne!(expected_single, double_blended);

        for (scale, step_x, step_y, phase_x, phase_y) in [
            (1.0_f32, 16.0_f64, 16.0_f64, 3.0_f64, 5.0_f64),
            (1.25_f32, 12.4_f64, 10.6_f64, 2.3_f64, 4.1_f64),
        ] {
            let factor = f64::from(scale);
            let width_phys = 128i32;
            let height_phys = 96i32;
            let origin_x_phys = ((phase_x - step_x) * factor).round() as i32;
            let origin_y_phys = ((phase_y - step_y) * factor).round() as i32;
            let vert_xs = grid_line_positions(origin_x_phys, 0, width_phys, step_x * factor);
            let horiz_ys = grid_line_positions(origin_y_phys, 0, height_phys, step_y * factor);
            assert!(vert_xs.len() >= 4 && horiz_ys.len() >= 4);

            // Legacy single-write mask composed once over the background.
            let mut legacy = image::RgbaImage::from_pixel(
                width_phys as u32,
                height_phys as u32,
                image::Rgba(bg),
            );
            for y in 0..height_phys {
                for x in 0..width_phys {
                    if vert_xs.contains(&x) || horiz_ys.contains(&y) {
                        legacy.put_pixel(x as u32, y as u32, image::Rgba(expected_single));
                    }
                }
            }

            // 1. Direct disjoint quads path.
            let mut direct = image::RgbaImage::from_pixel(
                width_phys as u32,
                height_phys as u32,
                image::Rgba(bg),
            );
            for quad in direct_line_quads_phys(0, width_phys, 0, height_phys, &vert_xs, &horiz_ys) {
                for dy in 0..quad.h {
                    for dx in 0..quad.w {
                        let px_x = (quad.x + dx) as u32;
                        let px_y = (quad.y + dy) as u32;
                        let dst = direct.get_pixel(px_x, px_y).0;
                        direct.put_pixel(px_x, px_y, image::Rgba(blend_over(dst, colour)));
                    }
                }
            }
            assert_eq!(direct, legacy);

            // 2. Dense tiled lines path (horizontal quads + clipped vertical-lines strip chunks).
            let mut tiled = image::RgbaImage::from_pixel(
                width_phys as u32,
                height_phys as u32,
                image::Rgba(bg),
            );
            for &hy in &horiz_ys {
                for x in 0..width_phys {
                    let dst = tiled.get_pixel(x as u32, hy as u32).0;
                    tiled.put_pixel(x as u32, hy as u32, image::Rgba(blend_over(dst, colour)));
                }
            }
            let key = GridKey::for_line_strip(width_phys as u32, step_x, step_y, colour, scale);
            let strip_h = key.strip_height();
            let chunks: Vec<(i32, i32, image::RgbaImage)> = key
                .chunks(2048)
                .into_iter()
                .map(|(cx, cw)| (cx, cw, key.rasterise_chunk(cx, cw).into_buffer()))
                .collect();
            for (band_top, band_bottom) in vertical_line_bands(0, height_phys, &horiz_ys) {
                let mut tile_y = band_top;
                while tile_y < band_bottom {
                    let clip_bottom = (tile_y + strip_h).min(band_bottom);
                    for (chunk_x, chunk_w, buf) in &chunks {
                        let bounds = physical_image_bounds(
                            origin_x_phys + *chunk_x,
                            tile_y,
                            *chunk_w,
                            strip_h,
                            scale,
                        );
                        let dst_x0 = (f32::from(bounds.origin.x) * scale).floor() as i32;
                        let dst_y0 = (f32::from(bounds.origin.y) * scale).floor() as i32;
                        let dst_w = (f32::from(bounds.size.width) * scale).ceil() as i32;
                        let dst_h = (f32::from(bounds.size.height) * scale).ceil() as i32;
                        assert_eq!(
                            (dst_x0, dst_y0, dst_w, dst_h),
                            (origin_x_phys + *chunk_x, tile_y, *chunk_w, strip_h)
                        );
                        for sy in 0..dst_h {
                            let dy = dst_y0 + sy;
                            if dy < tile_y || dy >= clip_bottom || dy < 0 || dy >= height_phys {
                                continue;
                            }
                            for sx in 0..dst_w {
                                let dx = dst_x0 + sx;
                                if dx < 0 || dx >= width_phys {
                                    continue;
                                }
                                let bgra = buf.get_pixel(sx as u32, sy as u32).0;
                                let src = [bgra[2], bgra[1], bgra[0], bgra[3]];
                                let dst = tiled.get_pixel(dx as u32, dy as u32).0;
                                tiled.put_pixel(
                                    dx as u32,
                                    dy as u32,
                                    image::Rgba(blend_over(dst, src)),
                                );
                            }
                        }
                    }
                    tile_y = clip_bottom;
                }
            }
            assert_eq!(tiled, legacy);

            // Spot-check arm pixels and intersection pixels explicitly.
            for &vx in &vert_xs {
                for &hy in &horiz_ys {
                    assert_eq!(direct.get_pixel(vx as u32, hy as u32).0, expected_single);
                    assert_eq!(tiled.get_pixel(vx as u32, hy as u32).0, expected_single);
                }
            }
        }
    }

    #[test]
    fn grid_spacing_step_updates_and_clamps_to_unit_bounds() {
        use desegnos_core::GridUnit;
        let (px_min, px_max) = super::spacing_bounds(GridUnit::Pixels);
        assert_eq!(
            super::step_spacing("16", 1., GridUnit::Pixels, false),
            Some("17".into())
        );
        assert_eq!(
            super::step_spacing("16", -10., GridUnit::Pixels, true),
            Some("6".into())
        );
        assert_eq!(
            super::step_spacing(&px_min.to_string(), -1., GridUnit::Pixels, false),
            None
        );
        assert_eq!(
            super::step_spacing(&px_max.to_string(), 10., GridUnit::Pixels, true),
            None
        );
        let (_, pct_max) = super::spacing_bounds(GridUnit::Percent);
        assert_eq!(
            super::step_spacing(&pct_max.to_string(), 1., GridUnit::Percent, false),
            None
        );
    }

    #[test]
    fn guide_pos_step_updates_positive_and_negative_values() {
        assert_eq!(super::step_guide_pos("120", 1.), Some("121".into()));
        assert_eq!(super::step_guide_pos("120", -10.), Some("110".into()));
        assert_eq!(super::step_guide_pos("0", -1.), Some("-1".into()));
        assert_eq!(super::step_guide_pos("-5", 1.), Some("-4".into()));
    }
}
