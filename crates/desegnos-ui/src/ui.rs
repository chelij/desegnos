//! Shared controls matching the React app's CSS classes in `src/styles.css` and
//! `src/ui.css`. Screens compose these instead of restyling each control.

use crate::{
    icons::icon,
    theme::{
        CONTROL_MD, CONTROL_SM, ICON_MD, PROPS_FIELD, RADIUS_PILL, RADIUS_SM, SPACE_1, SPACE_2,
        SPACE_3, SPACE_4, SPACE_5, TEXT_SM, TEXT_XS, WEIGHT_MEDIUM, WEIGHT_SEMIBOLD, tokens,
    },
    widgets::{ChoiceOption, ChoiceState},
};
use gpui::{
    prelude::*,
    *,
};
use gpui_component::{
    Sizable as _,
    input::{Input, InputState},
    select::{SearchableVec, Select},
};

/// `color-mix(in srgb, color 10%, transparent)` for tinted hover fills.
fn alpha(color: Rgba, a: f32) -> Rgba {
    Rgba { a, ..color }
}

/// A hover tooltip, matching the `title` attribute React puts on every control.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |window, cx| gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}

fn control(id: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    div()
        .id(id.into())
        .h(px(CONTROL_MD))
        .min_h(px(CONTROL_MD))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(SPACE_3))
        .px(px(SPACE_5))
        .border_1()
        .border_color(t.border)
        .rounded(px(RADIUS_SM))
        .bg(t.surface_raised)
        .text_color(t.text)
        .text_size(px(TEXT_SM))
        .font_weight(WEIGHT_MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
}

fn hoverable(control: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    control
        .hover(move |d| d.bg(t.surface_muted))
        .active(move |d| d.bg(t.surface_sunken))
}

/// The default bordered button.
pub fn button(id: impl Into<SharedString>, label: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    hoverable(control(id, cx), cx).child(label.into())
}

/// A bordered button carrying an icon before its label.
pub fn labeled_icon(
    id: impl Into<SharedString>,
    name: &str,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    hoverable(control(id, cx), cx)
        .px(px(SPACE_5))
        .child(icon(name, ICON_MD, t.text))
        .child(
            div()
                .font_weight(WEIGHT_MEDIUM)
                .child(label.into()),
        )
}

/// The square `/button.icon-button` control.
pub fn icon_button(id: impl Into<SharedString>, name: &str, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    tinted_icon_button(id, name, t.text, cx)
}

/// An icon button whose glyph stays muted until the button is hovered.
pub fn tinted_icon_button(
    id: impl Into<SharedString>,
    name: &str,
    color: Rgba,
    cx: &App,
) -> Stateful<Div> {
    hoverable(control(id, cx), cx)
        .w(px(CONTROL_MD))
        .flex_none()
        .px(px(0.))
        .child(icon(name, ICON_MD, color))
}

/// The small `icon-button sm` used inside project tabs.
pub fn icon_button_sm(id: impl Into<SharedString>, name: &str, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    hoverable(control(id, cx), cx)
        .w(px(CONTROL_SM))
        .h(px(CONTROL_SM))
        .min_h(px(CONTROL_SM))
        .flex_none()
        .px(px(0.))
        .child(icon(name, 12., t.text))
}

/// `button.primary`, the blue Generate action.
pub fn primary_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    control(id, cx)
        .border_color(t.accent_strong)
        .bg(t.accent_strong)
        .text_color(t.accent_on)
        .font_weight(WEIGHT_SEMIBOLD)
        .hover(move |d| {
            d.bg(t.accent_strong_hover)
                .border_color(t.accent_strong_hover)
        })
        .active(move |d| {
            d.bg(t.accent_strong_press)
                .border_color(t.accent_strong_press)
        })
        .child(label.into())
}

/// `button.subtle`: no border or background until hovered.
pub fn ghost_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    control(id, cx)
        .border_color(t.surface_raised)
        .bg(t.surface_raised)
        .hover(move |d| d.bg(t.surface_muted))
        .child(label.into())
}

/// A borderless icon action used inside list rows, `.start-recent-actions button`.
pub fn icon_action(
    id: impl Into<SharedString>,
    name: &str,
    size: f32,
    color: Rgba,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    div()
        .id(id.into())
        .w(px(28.))
        .min_w(px(28.))
        .h(px(28.))
        .min_h(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(rgba(0x00000000))
        .bg(rgba(0x00000000))
        .cursor_pointer()
        .hover(move |d| {
            d.bg(t.surface_raised)
                .border_color(t.surface_raised)
                .text_color(t.text)
        })
        .active(move |d| d.bg(t.surface_sunken))
        .child(icon(name, size, color))
}

/// `button.icon-button.active` / `aria-pressed="true"`.
pub fn active(control: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    control.bg(t.selected).border_color(t.accent)
}

/// `button:disabled`.
pub fn disabled(control: Stateful<Div>) -> Stateful<Div> {
    control.opacity(0.4).cursor_default()
}

/// A field with an inline prefix label, as used for `X`, `Y`, `W` and `H`.
pub fn prefixed_field(
    key: impl Into<SharedString>,
    prefix: impl Into<SharedString>,
    unit: Option<&str>,
    state: &Entity<InputState>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let mut row = div()
        .id(key.into())
        .h(px(CONTROL_MD - 2.))
        .min_h(px(CONTROL_MD - 2.))
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(SPACE_2))
        .px(px(SPACE_3))
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(t.border)
        .bg(t.surface_raised)
        .hover(move |d| d.border_color(t.text))
        .child(
            div()
                .flex_none()
                .min_w(px(10.))
                .text_size(px(TEXT_XS))
                .text_color(t.muted)
                .child(prefix.into()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(Input::new(state).appearance(false).h(px(CONTROL_SM - 2.))),
        );
    if let Some(unit) = unit {
        row = row.child(
            div()
                .flex_none()
                .text_size(px(TEXT_XS))
                .text_color(t.muted)
                .child(unit.to_owned()),
        );
    }
    row
}

/// A `.props-num` whose inline prefix is an icon, as stroke width and radius use.
pub fn prefixed_icon_field(
    key: impl Into<SharedString>,
    name: &str,
    unit: Option<&str>,
    state: &Entity<InputState>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let mut row = div()
        .id(key.into())
        .h(px(PROPS_FIELD))
        .min_h(px(PROPS_FIELD))
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(SPACE_2))
        .px(px(SPACE_3))
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(t.border)
        .bg(t.surface_raised)
        .hover(move |d| d.border_color(t.text))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(icon(name, 12., t.muted)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(Input::new(state).appearance(false).h(px(CONTROL_SM - 2.))),
        );
    if let Some(unit) = unit {
        row = row.child(
            div()
                .flex_none()
                .text_size(px(TEXT_XS))
                .text_color(t.muted)
                .child(unit.to_owned()),
        );
    }
    row
}

/// `.dock-section-head`: an 18px row holding a muted 11px title and an 18px chevron toggle.
pub fn section_header(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    open: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let chevron = if open {
        icon("chevron-down", 12., t.muted)
    } else {
        icon("chevron-right", 12., t.muted)
    };
    div()
        .id(id.into())
        .w_full()
        .min_h(px(18.))
        .flex()
        .items_center()
        .gap(px(SPACE_1))
        .cursor_pointer()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(px(TEXT_XS))
                .font_weight(WEIGHT_MEDIUM)
                .text_color(t.muted)
                .child(title.into()),
        )
        .child(
            div()
                .w(px(18.))
                .h(px(18.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(2.))
                .hover(move |d| d.bg(t.surface_muted))
                .child(chevron),
        )
}

/// A `button.icon-button.sm` as the dock panel headers use it: a bordered 24px square.
pub fn dock_icon_button(
    id: impl Into<SharedString>,
    name: &str,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    hoverable(control(id, cx), cx)
        .w(px(CONTROL_SM))
        .h(px(CONTROL_SM))
        .min_h(px(CONTROL_SM))
        .flex_none()
        .px(px(0.))
        .text_color(t.muted)
        .hover(move |d| d.text_color(t.text))
        .child(icon(name, ICON_MD, t.muted))
}

/// `.dock-action`: the compact 26px bordered button inside Properties and Layers.
pub fn dock_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    hoverable(control(id, cx), cx)
        .h(px(PROPS_FIELD))
        .min_h(px(PROPS_FIELD))
        .px(px(SPACE_4))
        .text_size(px(TEXT_XS))
        .child(label.into())
}

/// `.history-action`: a borderless accent link on the left of its row.
pub fn dock_link_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    div()
        .id(id.into())
        .flex()
        .items_center()
        .justify_start()
        .px(px(0.))
        .py(px(SPACE_1))
        .text_size(px(TEXT_XS))
        .font_weight(WEIGHT_MEDIUM)
        .text_color(t.accent_ink)
        .cursor_pointer()
        .hover(move |d| d.text_color(t.accent_strong_hover))
        .child(label.into())
}

/// `.dock-field` text input: a full-width 28px bordered field on the raised surface.
pub fn field_input(
    state: &Entity<InputState>,
    cx: &App,
) -> gpui_component::input::Input {
    let t = tokens(cx);
    Input::new(state)
        .small()
        .h(px(PROPS_FIELD))
        .w_full()
        .rounded(px(RADIUS_SM))
        .border_color(t.border)
        .bg(t.surface_raised)
        .text_size(px(TEXT_SM))
}

/// A bordered select sized like the property fields beside it.
pub fn props_select(
    state: &Entity<ChoiceState>,
    width: Option<Pixels>,
    cx: &App,
) -> Select<SearchableVec<ChoiceOption>> {
    let t = tokens(cx);
    let mut select = Select::new(state)
        .small()
        .h(px(PROPS_FIELD))
        .rounded(px(RADIUS_SM))
        .border_color(t.border)
        .bg(t.surface_raised)
        .text_size(px(TEXT_SM));
    if let Some(width) = width {
        select = select.w(width);
    }
    select
}

/// The compact sizing dropdown: a bordered caret with no value text, as `.props-grid select`
/// renders beside Width and Height.
pub fn props_caret(
    state: &Entity<ChoiceState>,
    width: Pixels,
    cx: &App,
) -> Select<SearchableVec<ChoiceOption>> {
    props_select(state, Some(width), cx).text_size(px(0.))
}

/// The `.segmented` track: one border around a row of mutually exclusive choices.
pub fn segmented_track(cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(1.))
        .p(px(1.))
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(t.border)
        .bg(t.control_track)
}

/// One `.segmented button`, raised and accent-inked while pressed.
pub fn segmented_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    selected: bool,
    height: f32,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let text = if selected {
        t.accent_ink
    } else {
        t.muted
    };
    let mut button = div()
        .id(id.into())
        .flex()
        .flex_1()
        .min_w(px(40.))
        .h(px(height))
        .min_h(px(height))
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(rgba(0x00000000))
        .bg(rgba(0x00000000))
        .px(px(SPACE_3))
        .text_size(px(TEXT_SM))
        .text_color(text)
        .whitespace_nowrap()
        .cursor_pointer();
    if selected {
        button = button
            .bg(t.surface_raised)
            .border_color(t.border)
            .font_weight(WEIGHT_SEMIBOLD)
            .shadow(t.shadow_1());
    } else {
        button = button.hover(move |d| d.bg(alpha(t.surface_raised, 0.6)).text_color(t.text));
    }
    button.child(label.into())
}

/// `.history-inline button`: a 24px primary action.
pub fn primary_small(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    control(id, cx)
        .h(px(CONTROL_SM))
        .min_h(px(CONTROL_SM))
        .px(px(SPACE_4))
        .text_size(px(TEXT_XS))
        .border_color(t.accent_strong)
        .bg(t.accent_strong)
        .text_color(t.accent_on)
        .font_weight(WEIGHT_SEMIBOLD)
        .hover(move |d| {
            d.bg(t.accent_strong_hover)
                .border_color(t.accent_strong_hover)
        })
        .active(move |d| {
            d.bg(t.accent_strong_press)
                .border_color(t.accent_strong_press)
        })
        .child(label.into())
}

/// `.history-inline button.danger`: a 24px danger action.
pub fn danger_small(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    control(id, cx)
        .h(px(CONTROL_SM))
        .min_h(px(CONTROL_SM))
        .px(px(SPACE_4))
        .text_size(px(TEXT_XS))
        .text_color(t.danger)
        .hover(move |d| d.border_color(t.danger))
        .child(label.into())
}

#[derive(Clone, Copy)]
pub enum ChipTone {
    Neutral,
    Success,
    Warning,
    Info,
}

/// `.status-chip`, the pill in the status bar.
pub fn chip(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    tone: ChipTone,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let (background, border, text) = match tone {
        ChipTone::Neutral => (t.surface_muted, t.border_soft, t.muted),
        ChipTone::Success => (t.success_tint, t.notice_success_border, t.success),
        ChipTone::Warning => (t.warning_tint, t.notice_warning_border, t.warning),
        ChipTone::Info => (t.accent_tint, t.accent_mix_32, t.accent_ink),
    };
    div()
        .id(id.into())
        .h(px(20.))
        .min_h(px(20.))
        .flex()
        .items_center()
        .gap(px(SPACE_1))
        .px(px(SPACE_4))
        .rounded(px(RADIUS_PILL))
        .border_1()
        .border_color(border)
        .bg(background)
        .text_size(px(TEXT_XS))
        .font_weight(WEIGHT_MEDIUM)
        .text_color(text)
        .whitespace_nowrap()
        .child(label.into())
}

