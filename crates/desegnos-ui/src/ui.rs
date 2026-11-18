//! Shared controls matching the React app's CSS classes in `src/styles.css` and
//! `src/ui.css`. Screens compose these instead of restyling each control.

use crate::{
    icons::icon,
    theme::{
        CONTROL_MD, CONTROL_SM, ICON_MD, PROPS_FIELD, RADIUS_MD, RADIUS_PILL, RADIUS_SM, RADIUS_XS,
        SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_5, TEXT_MD, TEXT_SM, TEXT_XS, WEIGHT_MEDIUM,
        WEIGHT_SEMIBOLD, tokens, tracked,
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
use std::rc::Rc;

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

/// `button.danger`: the default control with a red label and red hover.
pub fn danger_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    control(id, cx)
        .text_color(t.danger)
        .hover(move |d| d.border_color(t.danger).bg(alpha(t.danger, 0.1)))
        .child(label.into())
}

/// A bordered button carrying an icon before its label.
///
/// `compact` drops the label and squares the control, the app bar's
/// `@media (max-width: 1100px)` rule from `src/shell.css`.
pub fn labeled_icon(
    id: impl Into<SharedString>,
    name: &str,
    label: impl Into<SharedString>,
    compact: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let button = hoverable(control(id, cx), cx).child(icon(name, ICON_MD, t.text));
    if compact {
        button.w(px(CONTROL_MD)).flex_none().px(px(0.))
    } else {
        button
            .px(px(SPACE_3))
            .child(div().font_weight(WEIGHT_MEDIUM).child(label.into()))
    }
}

/// The square `/button.icon-button` control.
pub fn icon_button(id: impl Into<SharedString>, name: &str, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    tinted_icon_button(id, name, t.text, cx)
}

/// An icon button whose glyph takes the text colour while the button is hovered.
pub fn tinted_icon_button(
    id: impl Into<SharedString>,
    name: &str,
    color: Rgba,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let id = id.into();
    let group = SharedString::from(format!("tinted-glyph-{id}"));
    hoverable(control(id, cx), cx)
        .group(group.clone())
        .w(px(CONTROL_MD))
        .flex_none()
        .px(px(0.))
        .child(icon(name, ICON_MD, color).group_hover(group, move |d| d.text_color(t.text)))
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

/// A borderless `Input` filling one row of the dock at `height` with 12px text.
///
/// `Input` has an inherent `h()` that only sizes multi-line fields and shadows `Styled::h`,
/// so a single-line field has to be sized through the style refinement instead.
fn row_input(state: &Entity<InputState>, height: f32, disabled: bool) -> Input {
    Styled::h(Input::new(state).appearance(false), px(height))
        .text_size(px(TEXT_SM))
        .disabled(disabled)
}

/// What pressing a number field's prefix starts: React's scrub drag.
pub type ScrubStart = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

/// React's `.props-num-prefix`: a label inside a field, scrubby when dragging changes the value.
fn prefix_label(prefix: impl IntoElement, scrub: Option<ScrubStart>, colours: (Rgba, Rgba)) -> Div {
    let (colour, hover) = colours;
    let label = div()
        .flex_none()
        .min_w(px(10.))
        .text_size(px(TEXT_XS))
        .text_color(colour)
        .child(prefix);
    match scrub {
        Some(scrub) => label
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(move |d| d.text_color(hover))
            .on_mouse_down(MouseButton::Left, move |e, window, cx| scrub(e, window, cx)),
        None => label,
    }
}

/// A field with an inline prefix label, as used for `X`, `Y`, `W` and `H`.
pub fn prefixed_field(
    key: impl Into<SharedString>,
    prefix: impl IntoElement,
    unit: Option<&str>,
    state: &Entity<InputState>,
    disabled: bool,
    scrub: Option<ScrubStart>,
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
        .child(prefix_label(prefix, scrub, (t.muted, t.text)))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(row_input(state, PROPS_FIELD - 2., disabled)),
        )
        .when(disabled, |row| row.opacity(0.4).cursor_default());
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
    disabled: bool,
    scrub: Option<ScrubStart>,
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
        .child(prefix_label(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(icon(name, 12., t.muted)),
            scrub,
            (t.muted, t.text),
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(row_input(state, PROPS_FIELD - 2., disabled)),
        )
        .when(disabled, |row| row.opacity(0.4).cursor_default());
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

/// `.dock-section-head`: an 18px row holding a muted 11px title, an optional '+' add
/// button and an 18px chevron toggle.
pub fn section_header(
    id: impl Into<SharedString>,
    title: impl Into<SharedString>,
    open: bool,
    add: Option<Stateful<Div>>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let chevron = if open {
        icon("chevron-down", 12., t.muted)
    } else {
        icon("chevron-right", 12., t.muted)
    };
    let mut head = div()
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
        );
    if let Some(add) = add {
        head = head.child(add);
    }
    head.child(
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

/// `.dock-section-add`: the 18px '+' beside a section title that opens its add row.
pub fn section_add_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    expanded: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    div()
        .id(id.into())
        .w(px(18.))
        .h(px(18.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(2.))
        .cursor_pointer()
        .hover(move |d| d.bg(t.surface_muted))
        .tooltip(tip(label))
        .child(icon("plus", 12., if expanded { t.text } else { t.muted }))
}

/// A `button.icon-button.sm` as the dock panel headers use it: a bordered 24px square.
pub fn dock_icon_button(
    id: impl Into<SharedString>,
    name: &str,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    control(id, cx)
        .w(px(CONTROL_SM))
        .h(px(CONTROL_SM))
        .min_h(px(CONTROL_SM))
        .flex_none()
        .px(px(0.))
        .text_color(t.muted)
        .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
        .active(move |d| d.bg(t.surface_sunken))
        .child(icon(name, ICON_MD, t.muted))
}

/// `button`: the 28px bordered button the dock actions use, 12px text and 12px inset.
pub fn dock_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    hoverable(control(id, cx), cx).child(label.into())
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
    Styled::h(Input::new(state).small(), px(CONTROL_MD))
        .w_full()
        .px(px(SPACE_4))
        .rounded(px(RADIUS_SM))
        .border_color(t.border)
        .bg(t.surface_raised)
        .text_size(px(TEXT_SM))
}

/// `select`: a bordered 28px select with 8px inset text.
pub fn props_select(
    state: &Entity<ChoiceState>,
    width: Option<Pixels>,
    cx: &App,
) -> Select<SearchableVec<ChoiceOption>> {
    let t = tokens(cx);
    let mut select = Select::new(state)
        .small()
        .h(px(CONTROL_MD))
        .px(px(SPACE_4))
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


/// `.close-button` in a surface header: 24px, no border or fill until it is hovered.
pub fn close_button(id: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    div()
        .id(id.into())
        .w(px(CONTROL_SM))
        .h(px(CONTROL_SM))
        .min_h(px(CONTROL_SM))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(rgba(0x00000000))
        .bg(rgba(0x00000000))
        .text_color(t.muted)
        .cursor_pointer()
        .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
        .child(icon("close", ICON_MD, t.muted))
}

/// `input.ai-switch`: the 36×20 pill toggle from `ui.css`.
pub fn switch(id: impl Into<SharedString>, on: bool, disabled: bool, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    let knob = div()
        .absolute()
        .top(px(2.))
        .left(px(if on { 18. } else { 2. }))
        .w(px(14.))
        .h(px(14.))
        .rounded_full()
        .bg(if on { t.accent_on } else { t.muted });
    let switch = div()
        .id(id.into())
        .relative()
        .flex_none()
        .w(px(36.))
        .h(px(20.))
        .min_h(px(20.))
        .rounded(px(RADIUS_PILL))
        .border_1()
        .border_color(if on { t.accent } else { t.border })
        .bg(if on { t.accent } else { t.surface_muted })
        .cursor_pointer()
        .child(knob);
    if disabled { switch.opacity(0.4).cursor_default() } else { switch }
}

/// A `label` with the 11px medium caption above its control.
pub fn labeled(id: impl Into<SharedString>, caption: impl Into<SharedString>, control: impl IntoElement) -> Stateful<Div> {
    div()
        .id(id.into())
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(SPACE_3))
        .child(
            div()
                .text_size(px(TEXT_XS))
                .font_weight(WEIGHT_MEDIUM)
                .child(caption.into()),
        )
        .child(control)
}

/// `.tabs button`: a 28px tab with a 2px accent underline when selected.
pub fn tab(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    div()
        .id(id.into())
        .h(px(CONTROL_MD))
        .min_h(px(CONTROL_MD))
        .flex()
        .items_center()
        .px(px(SPACE_4))
        .border_b_2()
        .border_color(if selected { t.accent } else { rgba(0x00000000) })
        .text_size(px(TEXT_SM))
        .font_weight(WEIGHT_MEDIUM)
        .text_color(if selected { t.accent_ink } else { t.muted })
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |d| d.bg(t.surface_muted).text_color(t.text))
        .child(label.into())
}

/// `input[type="checkbox"]`: a 14px box that fills with the accent when checked.
pub fn checkbox(checked: bool, cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .w(px(14.))
        .h(px(14.))
        .min_h(px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_XS))
        .border_1()
        .border_color(if checked { t.accent } else { t.border })
        .bg(if checked { t.accent } else { t.surface_raised })
        .child(if checked {
            icon("check", 10., t.accent_on).into_any_element()
        } else {
            div().into_any_element()
        })
}

/// `label.check-label`: a checkbox and its 12px caption in one clickable row.
pub fn check_row(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    checked: bool,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    div()
        .id(id.into())
        .flex()
        .items_center()
        .gap(px(SPACE_4))
        .text_size(px(TEXT_SM))
        .text_color(t.text)
        .cursor_pointer()
        .child(checkbox(checked, cx))
        .child(label.into())
}

/// `h3`: the 13px semibold section heading inside a surface.
pub fn h3(label: impl Into<SharedString>, cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .text_size(px(TEXT_MD))
        .font_weight(WEIGHT_SEMIBOLD)
        .text_color(t.text)
        .child(tracked(label, TEXT_MD, -0.015))
}

/// `.notes-section > h3` and `.style-guide h4`: an 11px semibold muted section label.
/// `src/ui.css` overrides `shell.css` here, so common shell labels use an effective `.02em`.
pub fn section_label(label: impl Into<SharedString>, cx: &App) -> Div {
    section_label_tracked(label, 0.02, cx)
}

/// A section label with explicit tracking, for labels whose final `ui.css` rule differs from
/// the common shell `.02em` (the shortcut help groups keep `.04em`).
pub fn section_label_tracked(
    label: impl Into<SharedString>,
    tracking_em: f32,
    cx: &App,
) -> Div {
    let t = tokens(cx);
    div()
        .text_size(px(TEXT_XS))
        .font_weight(WEIGHT_SEMIBOLD)
        .text_color(t.muted)
        .child(tracked(label, TEXT_XS, tracking_em))
}

/// `.badge`: the small outlined tag beside a record heading.
pub fn badge(label: impl Into<SharedString>, cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(RADIUS_XS))
        .border_1()
        .border_color(t.border)
        .text_size(px(TEXT_XS))
        .text_color(t.text)
        .child(label.into())
}

/// `.note-record`: a bordered card on the editor background.
pub fn card(child: impl IntoElement, cx: &App) -> Div {
    let t = tokens(cx);
    div()
        .w_full()
        .min_w(px(0.))
        .p(px(SPACE_5))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(t.border_soft)
        .bg(t.background)
        .child(child)
}
